// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Triangles and clustering coefficients, as `docs/spec/graph-semantics.md` § 5.3
//! and § 5.4 define them, and the local clustering coefficient of LDBC Graphalytics on
//! a directed graph (specification § 2.3.5).
//!
//! Each pair `{u, v}` of the undirected projection is read once, from one of its ends, as
//! GAP's and GBBS's triangle counts do:
//!
//! - **By id.** Where a node has few neighbours, and no few nodes have many (`FLAT`), the
//!   lists are short in any order, and are read as they are: from each node, the nodes
//!   before it in its list. Nothing is made but the counts. It reads lists by random
//!   access, so only of a source in memory.
//! - **By degree.** Elsewhere the lists are oriented first: the forward list of a node
//!   holds its neighbours of higher rank, the rank being (degree, id). It then holds at
//!   most `√E` nodes, `E` the entries read: each of its nodes has at least as many entries
//!   as the list. The forward lists are a raw copy in the budget, built in two scans: one
//!   counts each list, one writes it. They hold ranks, sorted, as GAP's lists after it
//!   relabels the graph by degree.
//! - A node's own entry (a kept loop) is passed over: a loop is never a side of a triangle
//!   (§ 5). The operation declares the forward lists, or the counts by id, as a
//!   representation of the graph (`entry::FORWARD`), which a session keeps: a later count
//!   reads no edges.
//! - **Intersection.** Each triangle `v < u < w` in rank is found once, from `v`: `w`
//!   is in the forward list of `u`, and after `u` in that of `v`. The two are
//!   intersected by galloping through the longer one when it is more than `SKEW` times the
//!   other, else by a merge, in blocks of 4 nodes where both are long: the processor cannot
//!   guess which of two nodes is lower, and a block asks it a quarter as often. Ranks, not
//!   ids, take fewer instructions and cycles (`docs/FINDINGS.md`, "Constants of the
//!   code").
//! - **Counts per node.** The task of `v` counts its own triangles, and for each node of
//!   its forward list the triangles that list position takes part in; it then adds each
//!   to the node's counter, once per position. So a counter takes an atomic add per
//!   forward entry, not per triangle. The sums are integers, the same in any order
//!   (ADR 0014).
//!
//! On a directed graph, Graphalytics counts, for each node, the arcs among its
//! neighbours in either direction. The forward lists are then built from the out- and
//! in-lists merged, each entry with the number of arcs of its pair (1 or 2), and a
//! triangle adds to each corner the arcs of the opposite side.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use everygraph_core::{Memory, MemoryKind, NodeArray, SegVec, par, to_f64};

use crate::by_key;
use crate::edge_map::{
    Compressed, EdgeMap, Error, Raw, Reduce, Settings, Source, all, ids, ix, one_segment,
    one_segment_mut,
};
use crate::operation::Lent;

mod entry;
pub(crate) use entry::{DIRECTED, ENTRY};

/// A list more than this many times longer than the other is searched by galloping, not
/// merged. A merge reads `a + b` entries, a block of 4 at a time where both are long;
/// galloping makes about `a · log2(b / a)` probes, each a branch that the processor cannot
/// guess (`docs/FINDINGS.md`, "Constants of the code").
const SKEW: usize = 16;

/// Two lists of at least this many nodes each are compared in blocks of 4 nodes, shorter
/// ones node by node: there the blocks spare fewer wrong guesses than they cost
/// (`docs/FINDINGS.md`, "Constants of the code").
const BLOCKS: usize = 16;

/// The mean degree of the node of an entry, `Σ d² / Σ d`, at most, where triangles are
/// counted by id (`docs/FINDINGS.md`, "Constants of the code"). The two lists of a pair are
/// about that long, and a count by id decodes one of them again for each pair; a rank by
/// degree costs a copy of the pairs, and cuts the lists that a few long ones make. A count by
/// id decodes the list of a node at most once for each of its entries, so `Σ d²` bounds the
/// entries that it reads again: `FLAT` for each entry of the graph.
const FLAT: u64 = 8;

/// What the ledger calls the buffers that both ways of counting hold.
const COUNTS: &str = "triangle counts";
const NEIGHBOURS: &str = "triangle neighbours";
const SCRATCH: &str = "triangle scratch";

/// Nodes per chunk of the sums over all nodes.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// Triangles of an undirected graph, and its clustering coefficients.
#[derive(Debug)]
pub struct Triangles {
    /// The triangles through each node, `T(v)`.
    pub triangles: NodeArray<u64>,
    /// The local clustering coefficient of each node, `2 T(v) / (k'(k' − 1))`, 0 where
    /// `k' < 2`; `k'` its neighbours other than itself.
    pub clustering: NodeArray<f64>,
    /// The triangles of the graph.
    pub total: u64,
    /// `Σ T(v) / Σ k'(k' − 1)/2`, 0 without a connected triple.
    pub transitivity: f64,
}

/// Triangles of the undirected graph whose lists `plan` reads, symmetric, one entry per
/// pair, sorted by id.
///
/// The state, besides the result's two columns: the forward lists (`Forward`) until their
/// triangles are counted, and each node's neighbours (4 bytes) to the end; the ranks while
/// the lists are built (4); a counter per node (8); and per worker a count per entry of
/// the longest forward list (8). Where they are counted by id, no forward list and no rank.
/// The counted work of the entry and of its representation adds it up by stage.
///
/// # Errors
///
/// From the plan's source, or the state does not fit in the budget.
pub fn triangles<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    settings: Settings,
) -> Result<Triangles, Error> {
    let prepared = prepare(plan, memory, settings)?;
    coefficients(Lent::Alone(Box::new(prepared)), memory, settings)
}

/// The triangles of the undirected graph that was `prepared`, through each node and in all,
/// and its clustering coefficients.
fn coefficients(
    prepared: Lent<'_, Prepared>,
    memory: &Memory,
    settings: Settings,
) -> Result<Triangles, Error> {
    let column = |counts: &NodeArray<AtomicU64>| {
        let c = one_segment(counts)?;
        let count = |v: usize| c[v].load(Relaxed);
        Ok::<_, Error>(NodeArray::try_from_fn(memory, "triangles", c.len(), count)?)
    };
    let (of, from) = (Prepared::neighbours, Prepared::into_neighbours);
    let (triangles, total, neighbours) = match &*prepared {
        Prepared::Lists(forward) => {
            let (counts, total) = count(forward, memory, settings)?;
            // The lists are freed before the column is made.
            let neighbours = prepared.part(of, from);
            (column(&counts)?, total, neighbours)
        }
        Prepared::Counted(counts, total, _) => (column(counts)?, *total, prepared.part(of, from)),
    };
    let k = one_segment(&*neighbours)?;
    let t = one_segment(&triangles)?;
    let clustering = NodeArray::try_from_fn(memory, "clustering", k.len(), |v| {
        ratio((2 * t[v]).into(), pairs(k[v]).into())
    })?;
    let wedges: u128 = sum_chunks(memory, k.len(), |r| {
        k[r].iter().map(|&k| u128::from(pairs(k) / 2)).sum()
    })?;
    Ok(Triangles {
        triangles,
        clustering,
        total,
        transitivity: ratio(3 * u128::from(total), wedges),
    })
}

/// The local clustering coefficient of LDBC Graphalytics on the directed graph whose
/// out-lists `out` and in-lists `inn` read, each sorted by id: for each node, the arcs
/// among its neighbours in either direction, over `k'(k' − 1)`; 0 where `k' < 2`.
///
/// The state is that of [`triangles`] with a byte more per forward entry, the arcs of
/// its pair, and one result column.
///
/// # Errors
///
/// From the plans' sources, or the state does not fit in the budget.
pub fn directed_clustering<'s, 'g, S: Source>(
    out: &EdgeMap<'s, 'g, S>,
    inn: &EdgeMap<'s, 'g, S>,
    memory: &Memory,
    settings: Settings,
) -> Result<NodeArray<f64>, Error> {
    let forward = orient(out, Some(inn), memory, settings.batch_entries)?;
    let (counts, _) = count(&forward, memory, settings)?;
    let neighbours = forward.into_neighbours();
    let (c, k) = (one_segment(&counts)?, one_segment(&neighbours)?);
    Ok(NodeArray::try_from_fn(
        memory,
        "clustering",
        k.len(),
        |v| ratio(c[v].load(Relaxed).into(), pairs(k[v]).into()),
    )?)
}

/// `k (k − 1)`: the ordered pairs of `k` neighbours.
fn pairs(k: u32) -> u64 {
    u64::from(k) * u64::from(k.saturating_sub(1))
}

/// `a / b` of two counts below 2^120, rounded once; 0 when `a` is 0.
fn ratio(a: u128, b: u128) -> f64 {
    const EXACT: u128 = 1 << f64::MANTISSA_DIGITS;
    if a == 0 {
        return 0.0;
    }
    if let (Ok(x), Ok(y)) = (u64::try_from(a), u64::try_from(b))
        && a.max(b) <= EXACT
    {
        return to_f64(x) / to_f64(y);
    }
    // Long division, a byte at a time, until the quotient has two bits more than an `f64`
    // or more. The last bit then says whether anything is left, so the one conversion
    // rounds as it would the whole quotient.
    let (mut quotient, mut rest, mut unit) = (a / b, a % b, 1.0);
    while quotient < EXACT << 2 {
        rest <<= 8;
        quotient = (quotient << 8) | (rest / b);
        rest %= b;
        unit /= 256.0;
    }
    #[expect(clippy::cast_precision_loss, reason = "the one rounding")]
    let quotient = (quotient | u128::from(rest != 0)) as f64;
    quotient * unit
}

/// The sum of `f` over chunks of `0..len`, its partial sums reserved.
fn sum_chunks(
    memory: &Memory,
    len: usize,
    f: impl Fn(Range<usize>) -> u128 + Send + Sync,
) -> Result<u128, Error> {
    let chunks = len.div_ceil(GRAIN.get()) as u64;
    let _held = memory.reserve("triangle sums", MemoryKind::Anonymous, chunks * 16)?;
    Ok(par::map_ranges(len, GRAIN, f).into_iter().sum())
}

/// What a count of an undirected graph reads in place of its edges.
#[expect(clippy::large_enum_variant, reason = "one value a call")]
enum Prepared {
    /// Its forward lists.
    Lists(Forward),
    /// The triangles counted by id: those through each node and in all, and each node's
    /// neighbours other than itself.
    Counted(NodeArray<AtomicU64>, u64, NodeArray<u32>),
}

impl Prepared {
    /// The bytes it holds of its budget.
    fn reserved_bytes(&self) -> u64 {
        match self {
            Self::Lists(forward) => forward.reserved_bytes(),
            Self::Counted(counts, _, k) => counts.reserved_bytes() + k.reserved_bytes(),
        }
    }

    /// Each node's neighbours other than itself.
    fn neighbours(&self) -> &NodeArray<u32> {
        match self {
            Self::Lists(forward) => &forward.neighbours,
            Self::Counted(_, _, neighbours) => neighbours,
        }
    }

    /// [`neighbours`](Self::neighbours), the rest freed.
    fn into_neighbours(self) -> NodeArray<u32> {
        match self {
            Self::Lists(forward) => forward.into_neighbours(),
            Self::Counted(_, _, neighbours) => neighbours,
        }
    }
}

/// Reads the edges of the undirected graph of `plan`: counts by id where its degrees are
/// flat and its lists in memory, and orients them elsewhere.
fn prepare<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    settings: Settings,
) -> Result<Prepared, Error> {
    if plan.source().in_memory()
        && let Some(longest) = flat(plan)?
        && by_id_fits(plan, longest, settings.batch_entries)
    {
        return count_by_id(plan, longest, memory);
    }
    orient(plan, None, memory, settings.batch_entries).map(Prepared::Lists)
}

/// The squares of the degrees of some nodes, and the longest of their lists.
#[derive(Clone, Copy)]
struct Degrees(u64, u32);

impl Reduce for Degrees {
    const ZERO: Self = Self(0, 0);
    fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0), self.1.max(other.1))
    }
}

/// The longest list, where the mean degree of the node of an entry is at most [`FLAT`].
fn flat<S: Source>(plan: &EdgeMap<'_, '_, S>) -> Result<Option<u32>, Error> {
    let Degrees(squares, longest) = plan.vertices((), |sum: &mut Degrees, (), _, _, d| {
        *sum = sum.add(Degrees(u64::from(d) * u64::from(d), d));
    })?;
    Ok((squares <= FLAT * plan.source().entries()).then_some(longest))
}

/// Whether a count by id holds no more than the build of the forward lists may, which is
/// what a plan has room for: beside its counters and the neighbours, it holds for each
/// worker a second reader and a count for each entry of the longest list, and no rank, no
/// offset and no pair.
fn by_id_fits<S: Source>(plan: &EdgeMap<'_, '_, S>, longest: u32, batch: usize) -> bool {
    let (n, entries) = (plan.nodes(), plan.source().entries());
    let reader = if size_of::<S::Reader>() == 0 {
        0
    } else {
        Compressed::batch_bytes(n, entries, longest, batch)
    };
    let workers = par::sum_over_threads(|| Some(1)).unwrap_or(u64::MAX);
    let each = reader + 8 * u64::from(longest);
    workers.saturating_mul(each) <= 8 * u64::from(n) + 2 * entries
}

/// Counts the triangles of the undirected graph of `plan`, whose longest list has
/// `longest` entries, on its own lists: each from its node of highest id, `u < w < v`,
/// `w` and `u` in the list of `v` and `u` in that of `w`.
fn count_by_id<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    longest: u32,
    memory: &Memory,
) -> Result<Prepared, Error> {
    let n = ix(plan.nodes().into());
    let counts = NodeArray::try_from_fn(memory, COUNTS, n, |_| AtomicU64::new(0))?;
    let mut neighbours = NodeArray::try_from_fn(memory, NEIGHBOURS, n, |_| 0_u32)?;
    let counter = plan.per_node(one_segment(&counts)?)?;
    let total = plan.scan_with(
        one_segment_mut(&mut neighbours)?,
        all,
        || SegVec::new(memory, SCRATCH),
        |own: &mut u64, k: &mut &mut [u32], i, row, worker| {
            let (v, list) = (row.node, row.list);
            let before = list.iter().take_while(|&&u| u < v).count();
            let itself = list.get(before) == Some(&v);
            k[i] = u32::try_from(list.len() - usize::from(itself)).expect("a degree below 2^32");
            let list = &list[..before];
            if before < 2 {
                return ControlFlow::Continue(());
            }
            let found = positions(worker.scratch, ix(longest.into())).and_then(|cnt| {
                let mut mine = 0;
                for (j, &w) in list.iter().enumerate().skip(1) {
                    let lw = worker.lists.get(w)?.list;
                    let mut via_w = 0;
                    intersect(ids(&list[..j]), ids(lw), |i, _| {
                        cnt[i] += 1;
                        via_w += 1;
                    });
                    cnt[j] += via_w;
                    mine += via_w;
                }
                if mine > 0 {
                    for (&u, c) in list.iter().zip(cnt) {
                        add(&counter[u], std::mem::take(c));
                    }
                    add(&counter[v], mine);
                }
                *own += mine;
                Ok(())
            });
            found.map_or_else(ControlFlow::Break, ControlFlow::Continue)
        },
    )?;
    Ok(Prepared::Counted(counts, total, neighbours))
}

/// The worker's counts per position of a list, all zero between lists, `longest` of them.
fn positions(scratch: &mut SegVec<u64>, longest: usize) -> Result<&mut [u64], Error> {
    if scratch.len() < longest {
        scratch.try_resize(longest, 0)?;
    }
    one_segment_mut(scratch)
}

/// Adds `x` to a counter that all workers add to, if it changes it.
#[inline]
fn add(counter: &AtomicU64, x: u64) {
    if x > 0 {
        counter.fetch_add(x, Relaxed);
    }
}

/// The forward lists, by node id: for each node, the ranks of its neighbours of higher
/// rank, in increasing order, and, merged from both lists of a directed graph, the arcs of
/// each pair; with what a count needs of the graph besides, so that it reads no edges.
/// They hold 16 bytes a node, and 4 a pair or 5 with its arcs.
struct Forward {
    offsets: NodeArray<u64>,
    targets: NodeArray<u32>,
    arcs: Option<NodeArray<u8>>,
    /// The node of each rank.
    nodes: NodeArray<u32>,
    /// Each node's neighbours other than itself, `k'`.
    neighbours: NodeArray<u32>,
    /// The longest list.
    longest: u64,
}

impl Forward {
    /// The bytes it holds of its budget.
    fn reserved_bytes(&self) -> u64 {
        self.offsets.reserved_bytes()
            + self.targets.reserved_bytes()
            + self.arcs.as_ref().map_or(0, NodeArray::reserved_bytes)
            + self.nodes.reserved_bytes()
            + self.neighbours.reserved_bytes()
    }

    /// [`neighbours`](Self::neighbours), the rest freed.
    fn into_neighbours(self) -> NodeArray<u32> {
        self.neighbours
    }
}

/// The forward lists of the lists `out` reads, merged with those `inn` reads on a
/// directed graph. Readers decode in batches of about `batch` entries.
///
/// The rank orders nodes by degree, then id; the degree is the entries of the out-lists,
/// and of the in-lists when merged, at most `n`. A forward list holds ranks, sorted, so
/// that a triangle's third node is looked for only among the nodes of higher rank than
/// its second, as GAP does after it relabels the graph by degree.
fn orient<'s, 'g, S: Source>(
    out: &EdgeMap<'s, 'g, S>,
    inn: Option<&EdgeMap<'s, 'g, S>>,
    memory: &Memory,
    batch: usize,
) -> Result<Forward, Error> {
    let n = ix(out.nodes().into());
    let (ranked, nodes) = ranks(out, inn, memory)?;
    let (ranked, by_rank) = (one_segment(&ranked)?, one_segment(&nodes)?);
    let rank = |v: u32| ranked[ix(v.into())].load(Relaxed);
    let mut neighbours = NodeArray::try_from_fn(memory, NEIGHBOURS, n, |_| 0_u32)?;
    let mut offsets = NodeArray::try_from_fn(memory, "forward offsets", n + 1, |_| 0_u64)?;
    // The chunks are the scans' tasks, so that a stream reads each window once.
    let read = Read {
        out,
        inn,
        memory,
        batch,
        tasks: out.tasks(),
        starts: out.block_starts()?,
    };
    // The chunks' first nodes and the end.
    let ends = NodeArray::try_from_fn(memory, "triangle chunk ends", read.tasks.len(), |i| {
        u64::from(read.tasks[i].0)
    })?;
    let ends = one_segment(&ends)?;
    {
        let at = one_segment_mut(&mut offsets)?;
        let k = one_segment_mut(&mut neighbours)?;
        let rows = (&mut at[1..], k);
        read.by_nodes(rows, ends, |first, (at, k), v, row| {
            let i = ix((v - first).into());
            let own = rank(v);
            let (mut forward, mut all) = (0_u32, 0_u32);
            row.for_each(|u| {
                all += 1;
                forward += u32::from(own < rank(u));
            });
            (at[i], k[i]) = (forward.into(), all);
        })?;
    }
    // Each list's end within its chunk, then in all.
    let at = one_segment_mut(&mut offsets)?;
    let longest = AtomicU64::new(0);
    par::for_each_range_mut(&mut at[1..], ends, NonZeroUsize::MIN, |_, chunk| {
        let (mut sum, mut most) = (0, 0);
        for x in chunk {
            most = most.max(*x);
            sum += *x;
            *x = sum;
        }
        longest.fetch_max(most, Relaxed);
    });
    // Where each chunk's lists begin, and the end.
    let mut starts = NodeArray::try_from_fn(memory, "triangle chunk ends", ends.len(), |_| 0)?;
    let starts = one_segment_mut(&mut starts)?;
    for i in 1..ends.len() {
        starts[i] = starts[i - 1] + at[ix(ends[i])];
    }
    par::for_each_range_mut(&mut at[1..], ends, NonZeroUsize::MIN, |i, chunk| {
        for x in chunk {
            *x += starts[i];
        }
    });
    let (at, starts) = (&*at, &*starts);
    let entries = ix(at[n]);
    let mut targets = NodeArray::try_from_fn(memory, "forward lists", entries, |_| 0_u32)?;
    let fill = |first: u32, rows: &mut dyn Rows, v: u32, row: Neighbours<'_>| {
        let base = at[ix(first.into())];
        let list = ix(at[ix(v.into())] - base)..ix(at[ix(v.into()) + 1] - base);
        let (list, arcs) = rows.list(list);
        let (own, mut written) = (rank(v), 0);
        row.for_each(|u| {
            let u = rank(u);
            if own < u {
                if let Some(slot) = list.get_mut(written) {
                    *slot = u;
                }
                written += 1;
            }
        });
        debug_assert_eq!(written, list.len(), "the two scans of node {v} disagree");
        list.sort_unstable();
        for (a, &r) in arcs.iter_mut().zip(list.iter()) {
            *a = row.arcs(by_rank[ix(r.into())]);
        }
    };
    let arcs = if inn.is_some() {
        let mut arcs = NodeArray::try_from_fn(memory, "forward arcs", entries, |_| 0_u8)?;
        let rows = (one_segment_mut(&mut targets)?, one_segment_mut(&mut arcs)?);
        read.by_nodes(rows, starts, |f, r, v, row| fill(f, r, v, row))?;
        Some(arcs)
    } else {
        let rows = one_segment_mut(&mut targets)?;
        read.by_nodes(rows, starts, |f, r, v, row| fill(f, r, v, row))?;
        None
    };
    Ok(Forward {
        offsets,
        targets,
        arcs,
        nodes,
        neighbours,
        longest: longest.into_inner(),
    })
}

/// Each node's rank, and the node of each rank: by degree, then id. The degree is that of
/// `out`, plus that of `inn` when given, at most `n`.
///
/// A counting sort, in parallel, puts the nodes in order of the lower degrees ([`by_key`]).
/// The others are then sorted on the calling thread: there are few beside the entries.
fn ranks<'s, 'g, S: Source>(
    out: &EdgeMap<'s, 'g, S>,
    inn: Option<&EdgeMap<'s, 'g, S>>,
    memory: &Memory,
) -> Result<(NodeArray<AtomicU32>, NodeArray<u32>), Error> {
    let n = out.nodes();
    let len = ix(n.into());
    let mut degree = NodeArray::try_from_fn(memory, "triangle degrees", len, |_| 0_u32)?;
    let d = one_segment_mut(&mut degree)?;
    for plan in std::iter::once(out).chain(inn) {
        plan.vertices(&mut *d, |(): &mut (), d, i, _, x| {
            d[i] = d[i].saturating_add(x).min(n);
        })?;
    }
    let d = &*d;
    let mut nodes = NodeArray::try_from_fn(memory, "triangle rank nodes", len, |_| 0_u32)?;
    let by_rank = one_segment_mut(&mut nodes)?;
    let last = by_key::last_key(n);
    let key = |v: u32| Some(d[ix(v.into())].min(last));
    let starts = by_key::sort(memory, "triangle degree counts", n, key, by_rank)?;
    by_rank[starts[ix(last.into())]..].sort_unstable_by_key(|&v| (d[ix(v.into())], v));
    drop(degree);
    let rank = NodeArray::try_from_fn(memory, "triangle ranks", len, |_| AtomicU32::new(0))?;
    let r = one_segment(&rank)?;
    par::for_each_range(len, GRAIN, |ranks| {
        for (k, &v) in (0..n).skip(ranks.start).zip(&by_rank[ranks]) {
            r[ix(v.into())].store(k, Relaxed);
        }
    });
    Ok((rank, nodes))
}

/// Where a scan of [`orient`] writes the forward list of a node: entries `range` of its
/// chunk, and their arcs on a directed graph.
trait Rows {
    fn list(&mut self, range: Range<usize>) -> (&mut [u32], &mut [u8]);
}

impl Rows for &mut [u32] {
    fn list(&mut self, range: Range<usize>) -> (&mut [u32], &mut [u8]) {
        (&mut self[range], &mut [])
    }
}

impl Rows for (&mut [u32], &mut [u8]) {
    fn list(&mut self, range: Range<usize>) -> (&mut [u32], &mut [u8]) {
        (&mut self.0[range.clone()], &mut self.1[range])
    }
}

/// The lists [`orient`] reads, in chunks that are the tasks of `out`'s scans.
struct Read<'a, 'p, 's, 'g, S: Source> {
    out: &'p EdgeMap<'s, 'g, S>,
    inn: Option<&'p EdgeMap<'s, 'g, S>>,
    memory: &'a Memory,
    batch: usize,
    /// [`EdgeMap::tasks`] of `out`.
    tasks: &'p [(u32, u32)],
    /// [`EdgeMap::block_starts`] of `out`.
    starts: &'p [u32],
}

impl<S: Source> Read<'_, '_, '_, '_, S> {
    /// Calls `body(first, rows, v, neighbours)` for each node `v` of each chunk, the
    /// chunks in parallel, where `rows` is the part `ends[i]..ends[i + 1]` of `data`,
    /// `first` the chunk's first node and `neighbours` the neighbours of `v`. Each chunk
    /// reads with readers of its own, so a thread holds one at a time of each list.
    ///
    /// # Errors
    ///
    /// The first chunk's that failed: from the sources, or a reader does not fit.
    fn by_nodes<D: par::Columns, O: Copy + Sync>(
        &self,
        data: D,
        ends: &[O],
        body: impl Fn(u32, &mut D, u32, Neighbours<'_>) + Sync,
    ) -> Result<(), Error>
    where
        usize: TryFrom<O>,
    {
        let failed = Mutex::new(None);
        par::for_each_range_mut(data, ends, NonZeroUsize::MIN, |i, mut rows| {
            if let Err(e) = self.chunk(i, &mut rows, &body) {
                let mut first = failed.lock().unwrap_or_else(PoisonError::into_inner);
                if first.as_ref().is_none_or(|(j, _)| i < *j) {
                    *first = Some((i, e));
                }
            }
        });
        match failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
            Some((_, e)) => Err(e),
            None => Ok(()),
        }
    }

    /// [`by_nodes`](Self::by_nodes) on chunk `i`.
    fn chunk<D>(
        &self,
        i: usize,
        rows: &mut D,
        body: &impl Fn(u32, &mut D, u32, Neighbours<'_>),
    ) -> Result<(), Error> {
        let (t0, t1) = (self.tasks[i], self.tasks[i + 1]);
        let nodes = t0.0..t1.0;
        let lists = ix(self.out.block_nodes().into());
        let source = self.out.source();
        let mut reader = source.reader(self.memory, self.batch, lists)?;
        source.begin_task(&mut reader, nodes.clone());
        let mut back = match self.inn {
            Some(p) => Some((
                p.source(),
                p.source().reader(self.memory, self.batch, lists)?,
            )),
            None => None,
        };
        let mut failed = None;
        // A block at a time, as a scan reads its task: a decode batch holds one block's
        // lists at the most.
        for block in self.starts[ix(t0.1.into())..=ix(t1.1.into())].windows(2) {
            source.scan(
                &mut reader,
                block[0]..block[1],
                |_| true,
                |v, _, a| {
                    if failed.is_some() {
                        return;
                    }
                    let b = match &mut back {
                        Some((s, r)) => match s.list(r, v) {
                            Ok((_, b)) => b,
                            Err(e) => {
                                failed = Some(e);
                                return;
                            }
                        },
                        None => &[],
                    };
                    body(nodes.start, rows, v, Neighbours { v, a, b });
                },
            )?;
        }
        // A pass over both lists of a directed graph is one pass, as the entry counts it.
        par::advance(source.entry_offset(nodes.end) - source.entry_offset(nodes.start));
        failed.map_or(Ok(()), Err)
    }
}

/// The neighbours of a node `v` other than itself, each once, in id order: the union of
/// its lists `a` and `b`.
#[derive(Clone, Copy)]
struct Neighbours<'a> {
    v: u32,
    a: &'a [u32],
    b: &'a [u32],
}

impl Neighbours<'_> {
    /// Calls `f` on each.
    #[inline]
    fn for_each(self, mut f: impl FnMut(u32)) {
        let Self { v, mut a, mut b } = self;
        while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
            a = &a[usize::from(x <= y)..];
            b = &b[usize::from(y <= x)..];
            if x.min(y) != v {
                f(x.min(y));
            }
        }
        // `for_each`: a `for` over a chain asks at each step which part it is in.
        a.iter().chain(b).filter(|&&u| u != v).for_each(|&u| f(u));
    }

    /// The arcs between `v` and `u`, in either direction.
    fn arcs(self, u: u32) -> u8 {
        [self.a, self.b]
            .iter()
            .map(|list| u8::from(list.binary_search(&u).is_ok()))
            .sum()
    }
}

/// Counts the triangles of `forward`: per node, `T(v)`, or the arcs among its
/// neighbours on a directed graph; and the triangles of the graph.
fn count(
    forward: &Forward,
    memory: &Memory,
    settings: Settings,
) -> Result<(NodeArray<AtomicU64>, u64), Error> {
    let at = one_segment(&forward.offsets)?;
    let raw = Raw::new(at, one_segment(&forward.targets)?)?;
    let arcs = forward.arcs.as_ref().map(one_segment).transpose()?;
    let n = at.len() - 1;
    let counts = NodeArray::try_from_fn(memory, COUNTS, n, |_| AtomicU64::new(0))?;
    let longest = ix(forward.longest);
    let total = EdgeMap::with(&raw, memory, settings, |plan| {
        let counter = plan.per_node(one_segment(&counts)?)?;
        let nodes = plan.per_node(one_segment(&forward.nodes)?)?;
        let node = |rank| {
            let node = plan.node(nodes[rank]);
            node.ok_or(Error::Invalid("a rank without its node"))
        };
        let arc = |e: usize| arcs.map_or(1, |a| u64::from(a[e]));
        plan.scan_with(
            (),
            all,
            || SegVec::new(memory, SCRATCH),
            |own: &mut u64, (), _, row, worker| {
                let fv = row.list;
                if fv.len() < 2 {
                    return ControlFlow::Continue(());
                }
                let at_v = row.entries().start;
                // The entries of the other lists are told as they are read. A search of a
                // longer list for them takes a few steps an entry.
                par::worked(fv.len() as u64);
                let found = positions(worker.scratch, longest).and_then(|cnt| {
                    let mut mine = 0;
                    // The last node of the list has none after it.
                    for (k, &u) in fv[..fv.len() - 1].iter().enumerate() {
                        let fu = worker.lists.get(node(u)?)?;
                        let at_u = fu.entries().start;
                        let (vu, mut via_u) = (arc(at_v + k), 0);
                        // The third node ranks above `u`: it is after `u` in `v`'s list.
                        intersect(ids(&fv[k + 1..]), ids(fu.list), |j, q| {
                            let j = k + 1 + j;
                            mine += arc(at_u + q);
                            via_u += arc(at_v + j);
                            cnt[j] += vu;
                        });
                        cnt[k] += via_u;
                    }
                    if mine > 0 {
                        for (&u, c) in fv.iter().zip(cnt) {
                            add(&counter[node(u)?], std::mem::take(c));
                        }
                        add(&counter[row.node], mine);
                    }
                    // Undirected, every pair has one arc: `mine` counts the triangles
                    // found from `v`.
                    *own += mine;
                    Ok(())
                });
                found.map_or_else(ControlFlow::Break, ControlFlow::Continue)
            },
        )
    })?;
    Ok((counts, total))
}

/// Calls `found(j, q)` for each `a[j] == b[q]`, in order, of two lists sorted without
/// repeats.
fn intersect(a: &[u32], b: &[u32], mut found: impl FnMut(usize, usize)) {
    if a.len() > SKEW * b.len() {
        return gallop(b, a, |q, j| found(j, q));
    }
    if b.len() > SKEW * a.len() {
        return gallop(a, b, found);
    }
    let (mut j, mut q) = (0, 0);
    if a.len().min(b.len()) >= BLOCKS {
        // The block with the lower last node has no equal further on; no branch depends on
        // which it is.
        while let (Some(x), Some(y)) = (a[j..].first_chunk(), b[q..].first_chunk()) {
            let mut equal = common(x, y);
            while equal != 0 {
                let i = ix(equal.trailing_zeros().into());
                let below = y.iter().filter(|&&y| y < x[i]).count();
                found(j + i, q + below);
                equal &= equal - 1;
            }
            let (x, y) = (x[3], y[3]);
            j += 4 * usize::from(x <= y);
            q += 4 * usize::from(y <= x);
        }
    }
    // No branch depends on which is lower: it is as often one as the other.
    while let (Some(&x), Some(&y)) = (a.get(j), b.get(q)) {
        if x == y {
            found(j, q);
        }
        j += usize::from(x <= y);
        q += usize::from(y <= x);
    }
}

/// Bit `i` is set where `x[i]` is in `y`. The compiler makes of the two loops the compare
/// of a vector with the four rotations of another.
#[inline]
fn common(x: &[u32; 4], y: &[u32; 4]) -> u32 {
    let mut set = 0;
    for i in 0..4 {
        let mut equal = false;
        for turn in 0..4 {
            equal |= x[i] == y[(i + turn) % 4];
        }
        set |= u32::from(equal) << i;
    }
    set
}

/// [`intersect`] of a short list `a` with a long list `b`: each node of `a` is looked
/// for in `b` from where the last search ended, by steps that double, then bisection.
fn gallop(a: &[u32], b: &[u32], mut found: impl FnMut(usize, usize)) {
    let mut from = 0;
    for (j, &x) in a.iter().enumerate() {
        let mut step = 1;
        let mut hi = from;
        while hi < b.len() && b[hi] < x {
            from = hi + 1;
            hi += step;
            step *= 2;
        }
        let hi = hi.min(b.len());
        let q = from + b[from..hi].partition_point(|&y| y < x);
        if q == b.len() {
            return;
        }
        if b[q] == x {
            found(j, q);
            from = q + 1;
        } else {
            from = q;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use everygraph_core::Memory;
    use everygraph_oracle::rng::SplitMix64;
    use proptest::prelude::*;

    use super::{BLOCKS, SKEW, common, intersect, ranks, ratio};
    use crate::by_key::last_key;
    use crate::edge_map::{EdgeMap, Raw, Settings};

    /// Each quotient is that of the whole numbers, rounded once, as Python's `int / int`
    /// gives it. Those past 2^53 are one unit in the last place away when each number is
    /// rounded first.
    #[test]
    fn a_ratio_past_2_to_the_53_is_rounded_once() {
        const BORDER: u128 = 1 << 53;
        for (a, b, want) in [
            (0, 0, 0.0),
            (0, BORDER + 1, 0.0),
            (1, 3, 1.0 / 3.0),
            (BORDER, BORDER, 1.0),
            (BORDER + 1, BORDER + 1, 1.0),
            (BORDER - 2, BORDER, f64::from_bits(0x3fef_ffff_ffff_fffe)),
            (
                6_755_399_441_055_741,
                9_007_199_254_740_993,
                f64::from_bits(0x3fe7_ffff_ffff_fffc),
            ),
            (
                24_514_683_659_817_484_401,
                5_630_962_135_624_682_292_433,
                f64::from_bits(0x3f71_d507_951e_64fe),
            ),
            // A tie, but for what the long division leaves.
            (
                9_444_732_965_739_291_475_969,
                18_889_465_931_478_580_854_784,
                f64::from_bits(0x3fe0_0000_0000_0001),
            ),
        ] {
            assert_eq!(ratio(a, b).to_bits(), want.to_bits(), "{a} / {b}");
        }
    }

    /// `intersect` of `a` and `b` both ways round equals a plain merge.
    fn check(a: &[u32], b: &[u32]) {
        let mut want = Vec::new();
        let (mut j, mut q) = (0, 0);
        while j < a.len() && q < b.len() {
            if a[j] == b[q] {
                want.push((j, q));
            }
            let x = a[j];
            j += usize::from(x <= b[q]);
            q += usize::from(b[q] <= x);
        }
        let mut got = Vec::new();
        intersect(a, b, |j, q| got.push((j, q)));
        assert_eq!(got, want, "{a:?} in {b:?}");
        got.clear();
        intersect(b, a, |q, j| got.push((j, q)));
        assert_eq!(got, want, "{a:?} in {b:?}, swapped");
    }

    #[test]
    fn merge_and_galloping_find_the_same_pairs() {
        let long: Vec<u32> = (0..2000).map(|x| x * 3).collect();
        for short in [
            vec![],
            vec![0],
            vec![5997],
            vec![3, 5, 5994, 5997, 5999, 6000],
            (0..40).map(|x| x * 51).chain([5994, 5997]).collect(),
        ] {
            check(&short, &long);
        }
    }

    /// Every way to place 4 nodes of one block among those of another.
    #[test]
    fn a_block_finds_each_common_node() {
        let blocks: Vec<[u32; 4]> = (0_u32..1 << 7)
            .filter(|set| set.count_ones() == 4)
            .map(|set| {
                let mut nodes = (0..7).filter(|i| set >> i & 1 == 1);
                [(); 4].map(|()| nodes.next().unwrap())
            })
            .collect();
        for x in &blocks {
            for y in &blocks {
                let want: u32 = (0..4).map(|i| u32::from(y.contains(&x[i])) << i).sum();
                assert_eq!(common(x, y), want, "{x:?} in {y:?}");
            }
        }
    }

    /// The ranks are the order of degree, then id: with one block of the sort and with
    /// several, and with nodes on both sides of the last degree that has a bucket.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn ranks_follow_degree_then_id() {
        for (n, most) in [(1, 1), (3, 3), (5000, last_key(5000) + 3), (50_000, 40)] {
            let mut rng = SplitMix64::new(n.into());
            let degrees: Vec<u32> = (0..n)
                .map(|v| {
                    if v % 50 == 0 {
                        most - v % 3 % most
                    } else {
                        rng.below_u32(4.min(most))
                    }
                })
                .collect();
            let mut offsets = vec![0_u64];
            offsets.extend(degrees.iter().scan(0, |sum, &d| {
                *sum += u64::from(d);
                Some(*sum)
            }));
            let targets: Vec<u32> = degrees
                .iter()
                .flat_map(|&d| 0..d)
                .map(|u| u.min(n - 1))
                .collect();
            let csr = Raw::new(&offsets, &targets).unwrap();
            let memory = Memory::unlimited();
            let (rank, nodes) = EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                ranks(&plan, None, &memory).unwrap()
            });
            let mut want: Vec<u32> = (0..n).collect();
            want.sort_by_key(|&v| degrees[v as usize].min(n));
            assert!(nodes.iter().eq(&want), "{n} nodes");
            for (k, &v) in (0..n).zip(&want) {
                assert_eq!(rank[v as usize].load(super::Relaxed), k);
            }
        }
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(64))]

        /// Lists of like lengths, on both sides of the switch to blocks, that share from
        /// few of their nodes to nearly all.
        #[test]
        fn blocks_equal_a_merge(
            len in prop::sample::select(vec![1, BLOCKS - 1, BLOCKS, BLOCKS + 1, 100]),
            more in 0_usize..40,
            spread in 1_u32..12,
            seed: u64,
        ) {
            let mut rng = SplitMix64::new(seed);
            let mut list = |len: usize| {
                let mut x = 0;
                (0..len)
                    .map(|_| {
                        x += 1 + rng.below_u32(spread);
                        x
                    })
                    .collect::<Vec<_>>()
            };
            check(&list(len), &list(len + more));
        }

        /// Lists `skew` times longer than the other, around the switch to galloping and
        /// far past it, with both ends of the long list in the short one.
        #[test]
        fn galloping_equals_a_merge(
            skew in prop::sample::select(vec![1, SKEW - 1, SKEW, SKEW + 1, 1000]),
            len in 2_usize..=10,
            seed: u64,
        ) {
            let mut rng = SplitMix64::new(seed);
            let mut x = rng.below_u32(3);
            let long: Vec<u32> = (0..skew * len)
                .map(|_| {
                    x += 1 + rng.below_u32(3);
                    x
                })
                .collect();
            let last = long[long.len() - 1];
            let mut short = BTreeSet::from([long[0], last]);
            while short.len() < len {
                short.insert(rng.below_u32(last + 3));
            }
            check(&short.into_iter().collect::<Vec<_>>(), &long);
        }
    }
}
