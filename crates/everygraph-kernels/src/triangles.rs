// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Triangles and clustering coefficients, as `docs/spec/graph-semantics.md` § 5.3
//! and § 5.4 define them, and the local clustering coefficient of LDBC Graphalytics on
//! a directed graph (specification § 2.3.5).
//!
//! The orientation is that of GAP's and GBBS's triangle counts:
//!
//! - **Orientation.** Each pair `{u, v}` of the undirected projection is kept once, in
//!   the forward list of its end of lower rank, the rank being (degree, id). A forward
//!   list then holds at most `√E` nodes, `E` the entries read: each of its nodes has at
//!   least as many entries as the list. The forward lists are a raw copy in the budget,
//!   built in two scans: one counts each list, one writes it. They hold ranks, sorted,
//!   as GAP's lists after it relabels the graph by degree. A node's own entry (a kept
//!   loop) is in no list: a loop is never a side of a triangle (§ 5). The operation
//!   declares them as a representation of the graph (`entry::FORWARD`), which a session
//!   keeps: a later count reads no edges.
//! - **Intersection.** Each triangle `v < u < w` in rank is found once, from `v`: `w`
//!   is in the forward list of `u`, and after `u` in that of `v`. The two are
//!   intersected by merge, or by galloping through the longer one when it is more than
//!   `SKEW` times the other. Ranks, not ids, take fewer instructions and cycles
//!   (FINDINGS § K).
//! - **Counts per node.** The task of `v` counts its own triangles, and for each node of
//!   its forward list the triangles that list position takes part in; it then adds each
//!   to the node's counter, once per position. So a counter takes an atomic add per
//!   forward entry, not per triangle. The sums are integers, the same in any order
//!   (DESIGN D14).
//!
//! On a directed graph, Graphalytics counts, for each node, the arcs among its
//! neighbours in either direction. The forward lists are then built from the out- and
//! in-lists merged, each entry with the number of arcs of its pair (1 or 2), and a
//! triangle adds to each corner the arcs of the opposite side.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use everygraph_core::{Memory, MemoryKind, NodeArray, SegVec, par, to_f64};

use crate::edge_map::{
    EdgeMap, Error, Raw, Settings, Source, all, ids, ix, one_segment, one_segment_mut,
};

mod entry;
pub(crate) use entry::{DIRECTED, ENTRY};

/// A list more than this many times longer than the other is searched by galloping, not
/// merged. A merge reads `a + b` entries; galloping makes about `c · a · log2(b / a)`
/// probes, each dearer than a step of the merge by a factor `c` that is not measured
/// (FINDINGS § K).
const SKEW: usize = 32;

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
/// the longest forward list (8). The counted work of the entry and of its representation
/// adds it up by stage.
///
/// # Errors
///
/// From the plan's source, or the state does not fit in the budget.
pub fn triangles<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    settings: Settings,
) -> Result<Triangles, Error> {
    let forward = orient(plan, None, memory, settings.batch_entries)?;
    let counted = count(&forward, memory, settings)?;
    coefficients(counted, &forward.into_neighbours(), memory)
}

/// The triangles of the undirected graph of these `neighbours`, `counts` through each node
/// and `total` in all, and its clustering coefficients.
fn coefficients(
    (counts, total): (NodeArray<AtomicU64>, u64),
    neighbours: &NodeArray<u32>,
    memory: &Memory,
) -> Result<Triangles, Error> {
    let c = one_segment(&counts)?;
    let triangles = NodeArray::try_from_fn(memory, "triangles", c.len(), |v| c[v].load(Relaxed))?;
    drop(counts);
    let k = one_segment(neighbours)?;
    let t = one_segment(&triangles)?;
    let clustering = NodeArray::try_from_fn(memory, "clustering", k.len(), |v| {
        ratio(2 * t[v], pairs(k[v]))
    })?;
    let wedges: u128 = sum_chunks(memory, k.len(), |r| {
        k[r].iter().map(|&k| u128::from(pairs(k) / 2)).sum()
    })?;
    #[expect(clippy::cast_precision_loss, reason = "one rounding of each sum")]
    let transitivity = if wedges == 0 {
        0.0
    } else {
        (3 * u128::from(total)) as f64 / wedges as f64
    };
    Ok(Triangles {
        triangles,
        clustering,
        total,
        transitivity,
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
        |v| ratio(c[v].load(Relaxed), pairs(k[v])),
    )?)
}

/// `k (k − 1)`: the ordered pairs of `k` neighbours.
fn pairs(k: u32) -> u64 {
    u64::from(k) * u64::from(k.saturating_sub(1))
}

/// `a / b`, 0 when `b` is 0: correctly rounded while both are below 2^53, which a
/// neighbourhood of fewer than 94 million nodes keeps.
fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { to_f64(a) / to_f64(b) }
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

    /// Each node's neighbours, the rest freed.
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
    let (rank, by_rank) = (one_segment(&ranked)?, one_segment(&nodes)?);
    let before = |a: u32, b: u32| rank[ix(a.into())] < rank[ix(b.into())];
    let mut neighbours = NodeArray::try_from_fn(memory, "triangle neighbours", n, |_| 0_u32)?;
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
    // The chunks' first nodes and the end, then where their forward lists begin and end.
    let mut ends = NodeArray::try_from_fn(memory, "triangle chunk ends", read.tasks.len(), |i| {
        u64::from(read.tasks[i].0)
    })?;
    {
        let at = one_segment_mut(&mut offsets)?;
        let k = one_segment_mut(&mut neighbours)?;
        let rows = (&mut at[1..], k);
        read.by_nodes(rows, one_segment(&ends)?, |first, (at, k), v, row| {
            let (mut forward, mut all) = (0_u64, 0_u32);
            for u in row {
                all += 1;
                forward += u64::from(before(v, u));
            }
            let i = ix((v - first).into());
            (at[i], k[i]) = (forward, all);
        })?;
    }
    let at = one_segment_mut(&mut offsets)?;
    let mut longest = 0;
    for v in par::watched(0..n) {
        longest = longest.max(at[v + 1]);
        at[v + 1] += at[v];
    }
    let at = &*at;
    let entries = ix(at[n]);
    let mut targets = NodeArray::try_from_fn(memory, "forward lists", entries, |_| 0_u32)?;
    for end in one_segment_mut(&mut ends)?.iter_mut() {
        *end = at[ix(*end)];
    }
    let ends = one_segment(&ends)?;
    let fill = |first: u32, rows: &mut dyn Rows, v: u32, row: Neighbours<'_>| {
        let base = at[ix(first.into())];
        let list = ix(at[ix(v.into())] - base)..ix(at[ix(v.into()) + 1] - base);
        let (out, inn) = (row.a, row.b);
        let (list, arcs) = rows.list(list);
        let mut higher = row.filter(|&u| before(v, u));
        let mut written = 0;
        for (slot, u) in list.iter_mut().zip(&mut higher) {
            *slot = rank[ix(u.into())];
            written += 1;
        }
        debug_assert!(
            written == list.len() && higher.next().is_none(),
            "the two scans of node {v} disagree"
        );
        list.sort_unstable();
        for (a, &r) in arcs.iter_mut().zip(list.iter()) {
            let u = by_rank[ix(r.into())];
            *a = u8::from(out.binary_search(&u).is_ok()) + u8::from(inn.binary_search(&u).is_ok());
        }
    };
    let arcs = if inn.is_some() {
        let mut arcs = NodeArray::try_from_fn(memory, "forward arcs", entries, |_| 0_u8)?;
        let rows = (one_segment_mut(&mut targets)?, one_segment_mut(&mut arcs)?);
        read.by_nodes(rows, ends, |f, r, v, row| fill(f, r, v, row))?;
        Some(arcs)
    } else {
        let rows = one_segment_mut(&mut targets)?;
        read.by_nodes(rows, ends, |f, r, v, row| fill(f, r, v, row))?;
        None
    };
    Ok(Forward {
        offsets,
        targets,
        arcs,
        nodes,
        neighbours,
        longest,
    })
}

/// Each node's rank, and the node of each rank: by degree, then id, a counting sort.
/// The degree is that of `out`, plus that of `inn` when given, at most `n`.
fn ranks<'s, 'g, S: Source>(
    out: &EdgeMap<'s, 'g, S>,
    inn: Option<&EdgeMap<'s, 'g, S>>,
    memory: &Memory,
) -> Result<(NodeArray<u32>, NodeArray<u32>), Error> {
    let n = out.nodes();
    let mut degree = NodeArray::try_from_fn(memory, "triangle degrees", ix(n.into()), |_| 0_u32)?;
    let d = one_segment_mut(&mut degree)?;
    for plan in std::iter::once(out).chain(inn) {
        plan.vertices(&mut *d, |(): &mut (), d, i, _, x| {
            d[i] = d[i].saturating_add(x).min(n);
        })?;
    }
    let len = ix(n.into());
    let mut first = NodeArray::try_from_fn(memory, "triangle degree counts", len + 1, |_| 0_u32)?;
    let f = one_segment_mut(&mut first)?;
    for &x in par::watched(&*d) {
        f[ix(x.into())] += 1;
    }
    let mut sum = 0;
    for x in par::watched(f.iter_mut()) {
        (*x, sum) = (sum, sum + *x);
    }
    let mut nodes = NodeArray::try_from_fn(memory, "triangle rank nodes", len, |_| 0_u32)?;
    let by_rank = one_segment_mut(&mut nodes)?;
    for (v, &x) in par::watched((0..n).zip(&*d)) {
        let next = &mut f[ix(x.into())];
        by_rank[ix((*next).into())] = v;
        *next += 1;
    }
    drop((degree, first));
    let mut rank = NodeArray::try_from_fn(memory, "triangle ranks", len, |_| 0_u32)?;
    let r = one_segment_mut(&mut rank)?;
    for (k, &v) in par::watched((0..n).zip(&*by_rank)) {
        r[ix(v.into())] = k;
    }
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
struct Neighbours<'a> {
    v: u32,
    a: &'a [u32],
    b: &'a [u32],
}

impl Iterator for Neighbours<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        loop {
            let u = match (self.a.first(), self.b.first()) {
                (None, None) => return None,
                (Some(&x), Some(&y)) if x == y => {
                    (self.a, self.b) = (&self.a[1..], &self.b[1..]);
                    x
                }
                (Some(&x), Some(&y)) if x < y => {
                    self.a = &self.a[1..];
                    x
                }
                (Some(&x), None) => {
                    self.a = &self.a[1..];
                    x
                }
                (_, Some(&y)) => {
                    self.b = &self.b[1..];
                    y
                }
            };
            if u != self.v {
                return Some(u);
            }
        }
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
    let counts = NodeArray::try_from_fn(memory, "triangle counts", n, |_| AtomicU64::new(0))?;
    let longest = ix(forward.longest);
    let total = EdgeMap::with(&raw, memory, settings, |plan| {
        let counter = plan.per_node(one_segment(&counts)?)?;
        let by_rank = plan.per_node(one_segment(&forward.nodes)?)?;
        let arc = |e: usize| arcs.map_or(1, |a| u64::from(a[e]));
        plan.scan_with(
            (),
            all,
            || SegVec::new(memory, "triangle scratch"),
            |own: &mut u64, (), _, row, worker| {
                let fv = row.list;
                if fv.len() < 2 {
                    return ControlFlow::Continue(());
                }
                let at_v = row.entries().start;
                let cnt = &mut *worker.scratch;
                if cnt.len() < longest {
                    if let Err(e) = cnt.try_resize(longest, 0_u64) {
                        return ControlFlow::Break(e.into());
                    }
                }
                let Some(cnt) = cnt.as_mut_slice() else {
                    return ControlFlow::Break(Error::Invalid("triangle scratch: one segment"));
                };
                let mut mine = 0;
                for (k, &u) in fv.iter().enumerate() {
                    let Some(u) = plan.node(by_rank[u]) else {
                        return ControlFlow::Break(Error::Invalid("a rank without its node"));
                    };
                    let fu = match worker.lists.get(u) {
                        Ok(r) => r,
                        Err(e) => return ControlFlow::Break(e),
                    };
                    let at_u = fu.entries().start;
                    let (vu, mut via_u) = (arc(at_v + k), 0);
                    // The third node ranks above `u`: it is after `u` in `v`'s list. The
                    // entries of `fu` are told as they are read.
                    par::worked((fv.len() - k) as u64);
                    intersect(ids(&fv[k + 1..]), ids(fu.list), |j, q| {
                        let j = k + 1 + j;
                        mine += arc(at_u + q);
                        via_u += arc(at_v + j);
                        cnt[j] += vu;
                    });
                    cnt[k] += via_u;
                }
                for (k, c) in cnt[..fv.len()].iter_mut().enumerate() {
                    if *c > 0 {
                        let Some(w) = plan.node(by_rank[fv[k]]) else {
                            return ControlFlow::Break(Error::Invalid("a rank without its node"));
                        };
                        counter[w].fetch_add(std::mem::take(c), Relaxed);
                    }
                }
                if mine > 0 {
                    counter[row.node].fetch_add(mine, Relaxed);
                }
                // Undirected, every pair has one arc: `mine` counts the triangles
                // found from `v`.
                *own += mine;
                ControlFlow::Continue(())
            },
        )
    })?;
    Ok((counts, total))
}

/// Calls `found(j, q)` for each `a[j] == b[q]`, in order, of two lists sorted without
/// repeats.
fn intersect(a: &[u32], b: &[u32], mut found: impl FnMut(usize, usize)) {
    if a.len() > SKEW * b.len() {
        gallop(b, a, |q, j| found(j, q));
    } else if b.len() > SKEW * a.len() {
        gallop(a, b, found);
    } else {
        let (mut j, mut q) = (0, 0);
        while j < a.len() && q < b.len() {
            match a[j].cmp(&b[q]) {
                std::cmp::Ordering::Less => j += 1,
                std::cmp::Ordering::Greater => q += 1,
                std::cmp::Ordering::Equal => {
                    found(j, q);
                    j += 1;
                    q += 1;
                }
            }
        }
    }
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

    use everygraph_oracle::rng::SplitMix64;
    use proptest::prelude::*;

    use super::{SKEW, intersect};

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

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(64))]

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
