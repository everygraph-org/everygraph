// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Communities numbered by their smallest node, their members, and the quotient graph
//! (`docs/spec/graph-semantics.md` § 5.5, S6).
//!
//! The quotient has one node per community. Its entry between communities `a` and `b`
//! holds the sum of `A` over the pairs between them, and its diagonal entry the sum of
//! `A` inside `a`, kept loops included: twice the internal weight, as every loop is held
//! in this crate. So its total weight and the modularity of its singletons equal those
//! of the partition. A row lists its targets in the order its members' lists first name
//! them: a function of the input, so the quotient is the same array for every schedule.
//!
//! In-memory and member-ordered: a community's row is built from its members' lists, read
//! by random access. The communities are cut into tasks by the entries of their members'
//! lists. A row that a worker's table cannot hold, or whose lists are too many for one
//! task, is built by every thread together once the others are done ([`Shared`]).
//!
//! The rows are counted before the arrays are made at their exact size. Where the budget
//! has room for the rows twice, the count keeps them, encoded, and the arrays are decoded
//! from them ([`Kept`]); where it has not, they are built a second time.
//!
//! The partition does not depend on how a row is built, because every sum is an
//! integer and no step depends on the order of a list.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Mutex, PoisonError};

pub(crate) use everygraph_core::index as ix;
use everygraph_core::{
    Memory, MemoryError, MemoryKind, NodeArray, Reservation, SegVec, leb128, par, widen,
};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, Raw, Source};

use crate::array::{GRAIN, Whole, array, offsets};
use crate::level::{Strengths, Weights};
use crate::shared::{On, Shared, Wide, visit};
use crate::table::{Aside, SumTable, Tables, WHOLE};

/// Entries per task of a quotient graph's build, with one a member (`docs/FINDINGS.md`,
/// "Constants of the code"); a graph has at most [`TASKS`] tasks.
const TASK: u64 = 1 << 14;
const TASKS: u64 = 1 << 12;
/// Nodes per block when members are moved to their buckets.
const BLOCK: usize = 1 << 16;

/// `x`, a number of nodes or of communities, or the place of one.
fn id(x: usize) -> u32 {
    u32::try_from(x).expect("below the node count")
}

/// The node of id `v` of a plan.
pub(crate) fn node<'g, S: Source>(plan: &EdgeMap<'_, 'g, S>, v: u32) -> Node<'g> {
    plan.node(v).expect("a member is a node")
}

/// A member as [`Members`] holds it: its id, or its node in a plan.
pub(crate) trait Member: Copy + Ord + Send + Sync {
    fn at(self) -> usize;
}

impl Member for u32 {
    fn at(self) -> usize {
        self as usize
    }
}

impl Member for Node<'_> {
    fn at(self) -> usize {
        self.index()
    }
}

/// A partition with its communities numbered `0..count` in the order of their
/// smallest node.
#[derive(Debug)]
pub(crate) struct Dense {
    pub(crate) map: NodeArray<u32>,
    pub(crate) count: u32,
}

impl Dense {
    pub(crate) fn parts(&self) -> DenseRef<'_> {
        DenseRef {
            map: self.map.whole(),
            count: self.count,
        }
    }
}

/// A [`Dense`] partition borrowed: its map may be held by someone else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DenseRef<'a> {
    pub(crate) map: &'a [u32],
    pub(crate) count: u32,
}

/// Numbers the communities of `label` (values below the node count) by their smallest
/// node.
pub(crate) fn dense<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    label: impl Fn(Node<'g>) -> u32 + Sync,
) -> Result<Dense, Error> {
    let n = plan.nodes() as usize;
    let first = array(memory, "first members", n, |_| AtomicU32::new(u32::MAX))?;
    plan.vertices((), |(): &mut (), (), _, v, _| {
        first[label(v) as usize].fetch_min(v.get(), Relaxed);
    })?;
    let first_of = |v: Node<'g>| first[label(v) as usize].load(Relaxed);
    let rank = offsets(memory, "community ranks", n, |v| {
        let v = node(plan, u32::try_from(v).expect("a node id"));
        u64::from(first_of(v) == v.get())
    })?;
    let mut map = array(memory, "communities", n, |_| 0_u32)?;
    plan.vertices(map.whole_mut(), |(): &mut (), out, i, v, _| {
        out[i] = u32::try_from(rank[first_of(v) as usize]).expect("below the node count");
    })?;
    let count = u32::try_from(rank[n]).expect("below the node count");
    Ok(Dense { map, count })
}

/// The members of each community of a [`Dense`] partition: community `c` holds
/// `ids[starts[c]..starts[c + 1]]`, increasing.
#[derive(Debug)]
pub(crate) struct Members<M = u32> {
    pub(crate) ids: NodeArray<M>,
    pub(crate) starts: NodeArray<u64>,
}

impl<M: Member> Members<M> {
    /// The members of the communities of `d`, each as `member` makes it from its id.
    pub(crate) fn new(
        memory: &Memory,
        d: DenseRef<'_>,
        member: impl Fn(u32) -> M + Send + Sync,
    ) -> Result<Self, Error> {
        let (n, count) = (d.map.len(), d.count as usize);
        let sizes = array(memory, "community sizes", count, |_| AtomicU32::new(0))?;
        par::for_each_range(n, GRAIN, |r| {
            for v in r {
                sizes[d.map[v] as usize].fetch_add(1, Relaxed);
            }
        });
        let starts = offsets(memory, "members", count, |c| {
            u64::from(sizes[c].load(Relaxed))
        })?;
        drop(sizes);
        let mut ids = array(memory, "members", n, |_| member(0))?;
        let buckets = count.div_ceil(256).clamp(1, 1024);
        let per = count.div_ceil(buckets).max(1);
        let bounds = par::scatter(
            memory,
            "members",
            n.div_ceil(BLOCK),
            NonZeroUsize::new(buckets).expect("non-zero"),
            |b, sink| {
                let nodes = b * BLOCK..(b * BLOCK + BLOCK).min(n);
                for (v, &c) in nodes.clone().zip(&d.map[nodes]) {
                    let id = u32::try_from(v).expect("a node id");
                    sink.push(c as usize / per, member(id));
                }
                Ok::<(), Error>(())
            },
            [ids.whole_mut()],
        )?;
        par::for_each_range_mut(ids.whole_mut(), &bounds, NonZeroUsize::MIN, |_, s| {
            s.sort_unstable_by_key(|&v| (d.map[v.at()], v));
        });
        Ok(Self { ids, starts })
    }

    /// The members of community `c`.
    pub(crate) fn of(&self, c: u32) -> &[M] {
        self.of_all(c as usize..c as usize + 1)
    }

    /// The members of the communities `cs`, community by community.
    fn of_all(&self, cs: Range<usize>) -> &[M] {
        &self.ids.whole()[ix(self.starts[cs.start])..ix(self.starts[cs.end])]
    }
}

/// A weighted graph in memory: the quotient graph of a partition.
#[derive(Debug)]
pub(crate) struct Quotient {
    /// `nodes + 1` offsets into `targets`.
    pub(crate) offsets: NodeArray<u64>,
    /// Each node's neighbours.
    pub(crate) targets: NodeArray<u32>,
    /// The weight of each entry, in the units of `A` (twice the weight inside a
    /// community on the diagonal).
    weights: EntryWeights,
    /// 1 where the count kept its rows ([`Kept`]), 2 where they were built again after it.
    pub(crate) passes: u32,
}

/// The weights of the entries of a quotient graph: in 4 bytes each where those of the
/// graph below are [narrow](Weights::narrow), in 8 elsewhere.
#[derive(Debug)]
enum EntryWeights {
    Narrow(NodeArray<u32>),
    Wide(NodeArray<u64>),
}

/// A weight as [`EntryWeights`] holds it.
trait Weight: Copy + Send {
    fn of(sum: u64) -> Self;
}

impl Weight for u32 {
    #[inline]
    fn of(sum: u64) -> Self {
        Self::try_from(sum).expect("no more than the total weight of the graph")
    }
}

impl Weight for u64 {
    #[inline]
    fn of(sum: u64) -> Self {
        sum
    }
}

impl Quotient {
    /// The graph as a source of the edge-map framework; the arrays are checked again.
    pub(crate) fn csr(&self) -> Result<Raw<'_>, Error> {
        Raw::new(self.offsets.whole(), self.targets.whole())
    }

    /// The weights of its entries.
    pub(crate) fn weights(&self) -> Weights<'_> {
        match &self.weights {
            EntryWeights::Narrow(w) => Weights::Narrow(w.whole()),
            EntryWeights::Wide(w) => Weights::Entries(w.whole()),
        }
    }

    /// The entries of the row of community `c`.
    pub(crate) fn degree(&self, c: u32) -> u64 {
        self.offsets[c as usize + 1] - self.offsets[c as usize]
    }

    /// The entries of the row of community `c`: each neighbour with its weight.
    pub(crate) fn row(&self, c: usize) -> impl Iterator<Item = (u32, u64)> + '_ {
        let row = ix(self.offsets[c])..ix(self.offsets[c + 1]);
        let (narrow, wide): (&[u32], &[u64]) = match &self.weights {
            EntryWeights::Narrow(w) => (&w.whole()[row.clone()], &[]),
            EntryWeights::Wide(w) => (&[], &w.whole()[row.clone()]),
        };
        let weights = narrow.iter().map(|&x| x.into());
        let weights = weights.chain(wide.iter().copied());
        self.targets.whole()[row].iter().copied().zip(weights)
    }

    /// The strengths of its nodes: the sum of each row.
    fn strengths(&self, memory: &Memory) -> Result<Strengths, Error> {
        let count = self.offsets.len() - 1;
        let mut of = array(memory, "strengths", count, |_| 0_u64)?;
        let mut positive = array(memory, "positive entries", count, |_| 0_u32)?;
        let alone = AtomicU32::new(0);
        let blocks: Vec<usize> = (0..count.div_ceil(GRAIN.get()))
            .map(|b| b * GRAIN.get())
            .chain([count])
            .collect();
        par::for_each_range_mut(
            (of.whole_mut(), positive.whole_mut()),
            &blocks,
            NonZeroUsize::MIN,
            |b, (of, positive)| {
                let mut single = 0;
                for ((c, s), p) in (blocks[b]..).zip(of).zip(positive) {
                    let mut others = false;
                    for (t, x) in self.row(c) {
                        *s += x;
                        *p += u32::from(x > 0);
                        others |= x > 0 && t as usize != c;
                    }
                    single += u32::from(!others);
                }
                alone.fetch_add(single, Relaxed);
            },
        );
        let total = of.iter().sum();
        Ok(Strengths {
            of,
            total,
            alone: alone.into_inner(),
            mass: None,
            skew: None,
            entries: Some(positive),
        })
    }
}

/// The first error of a parallel step whose tasks return nothing.
#[derive(Default)]
pub(crate) struct Failed(Mutex<Option<Error>>);

impl Failed {
    pub(crate) fn keep(&self, result: Result<(), Error>) {
        if let Err(e) = result {
            let mut first = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            first.get_or_insert(e);
        }
    }

    pub(crate) fn end(self) -> Result<(), Error> {
        let first = self.0.into_inner();
        first
            .unwrap_or_else(PoisonError::into_inner)
            .map_or(Ok(()), Err)
    }
}

/// What a pass over the rows of a quotient graph finds.
struct Rows<'a> {
    /// The keys of each row.
    degree: NodeArray<u32>,
    /// The rows that no task built, and the arrays that every thread builds them in.
    aside: Aside<'a>,
    shared: Shared,
    /// The rows, when the pass kept them.
    kept: Option<Kept>,
}

/// The rows of a quotient graph beside its arrays.
struct Kept {
    /// Per task, its rows in order without those set aside: each key and its sum, in
    /// LEB128.
    tasks: Vec<SegVec<u8>>,
    /// The keys and the sums of each row set aside.
    aside: Vec<(NodeArray<u32>, NodeArray<u64>)>,
    /// The room of the arrays that they go to, until every row is counted.
    arrays: Mutex<Reservation>,
}

/// What `make` makes beside the rows `kept`; where the budget refuses it there, what it
/// makes without them. So the rows never take the room of a table, of a reader's buffer or
/// of an array that a build without them has.
fn or_without<T>(
    kept: &mut Option<Kept>,
    mut make: impl FnMut(&mut Option<Kept>) -> Result<T, Error>,
) -> Result<T, Error> {
    match make(kept) {
        Err(Error::Memory(_)) if kept.take().is_some() => make(kept),
        made => made,
    }
}

/// Adds the keys and the sums of `row` to `bytes`.
fn encode(row: &SumTable, bytes: &mut SegVec<u8>) -> Result<(), MemoryError> {
    let (mut part, mut len) = ([0; 1024], 0);
    for x in row.entries().flat_map(|(key, sum)| [key.into(), sum]) {
        if len + leb128::MAX_BYTES > part.len() {
            bytes.try_extend_from_slice(&part[..len])?;
            len = 0;
        }
        let place = part[len..].first_chunk_mut().expect("room for a value");
        len += leb128::encode(x, place).len();
    }
    bytes.try_extend_from_slice(&part[..len])
}

/// The build of the quotient graph of the partition `d`.
struct Build<'a, 's, 'g, S: Source> {
    plan: &'a EdgeMap<'s, 'g, S>,
    memory: &'a Memory,
    w: Weights<'a>,
    d: DenseRef<'a>,
    members: Members<Node<'g>>,
    /// The entries of the lists of the members of the communities before each.
    entries: NodeArray<u64>,
    /// The first community of each task, and their number.
    tasks: Vec<usize>,
    tables: &'a Tables,
}

impl<'a, 's, 'g, S: Source> Build<'a, 's, 'g, S> {
    fn new(
        plan: &'a EdgeMap<'s, 'g, S>,
        memory: &'a Memory,
        w: Weights<'a>,
        d: DenseRef<'a>,
        tables: &'a Tables,
    ) -> Result<Self, Error> {
        let members = Members::new(memory, d, |v| node(plan, v))?;
        let count = d.count as usize;
        let entries = offsets(memory, "community entries", count, |c| {
            let of = members.of_all(c..c + 1).iter();
            of.map(|&v| u64::from(plan.degree(v))).sum()
        })?;
        let tasks = cut(count, |c| work(members.starts[c], entries[c]));
        Ok(Self {
            plan,
            memory,
            w,
            d,
            members,
            entries,
            tasks,
            tables,
        })
    }

    /// The entries of the lists of the members of `c`.
    fn entries(&self, c: usize) -> u64 {
        self.entries[c + 1] - self.entries[c]
    }

    /// `row(c, table)` for each community of `cs` but those that `skip` names, in order,
    /// on the calling thread. A row that finds more keys than the table holds is set
    /// aside.
    fn rows(
        &self,
        cs: Range<usize>,
        skip: impl Fn(usize) -> bool + Sync,
        mut row: impl FnMut(usize, &SumTable) -> Result<(), Error> + Send,
    ) -> Result<(), Error> {
        let mut cs = cs.filter(|&c| !skip(c)).peekable();
        let Some(&first) = cs.peek() else {
            return Ok(());
        };
        let (map, mut lent) = (self.d.map, self.tables.lend());
        let table = lent.table()?;
        // One call of a driver, on the first member, reads the lists of them all.
        visit(self.plan, &self.members.of(id(first))[..1], |own, lists| {
            for c in cs.by_ref() {
                table.begin(ix(self.entries(c).min(self.d.count.into())));
                for &v in self.members.of(id(c)) {
                    let list = if v == own.node { own } else { lists.get(v)? };
                    self.w.each(&list, |v, x| table.add(map[v.index()], x));
                    if !table.fits() {
                        break;
                    }
                }
                if table.fits() {
                    row(c, table)?;
                } else {
                    self.tables.set_aside(id(c));
                }
            }
            Ok(())
        })
    }

    /// The row of `c`, for every thread to build.
    fn wide<'b>(
        &'b self,
        shared: &'b Shared,
        c: u32,
    ) -> Result<Wide<'b, 's, 'g, S, impl Fn(Node<'g>) -> Option<u32> + Sync + 'b>, Error> {
        let on = On {
            plan: self.plan,
            w: self.w,
            tables: self.tables,
            shared,
        };
        on.lists(self.memory, self.members.of(c), |v| {
            Some(self.d.map[v.index()])
        })
    }

    /// Whether the weights of the quotient graph take 4 bytes each.
    fn narrow(&self) -> bool {
        self.w
            .narrow(self.plan.nodes(), self.plan.source().entries())
    }

    /// The number of keys of each row, and, to `keep` them, the rows themselves: up to the
    /// first that has no room beside the others and the arrays that all of them go to.
    /// From there on none is kept.
    fn count(&self, keep: bool) -> Result<Rows<'a>, Error> {
        const ROWS: &str = "quotient rows";
        let count = self.d.count as usize;
        let mut degree = array(self.memory, "quotient degrees", count, |_| 0_u32)?;
        let degrees = AtomicU32::from_mut_slice(degree.whole_mut());
        let narrow = self.narrow();
        // Takes the room of the arrays of so many rows and entries.
        let room = |kept: &Kept, rows, entries| {
            let mut arrays = kept.arrays.lock().unwrap_or_else(PoisonError::into_inner);
            arrays.try_grow(arrays_for(rows, entries, narrow))
        };
        let none = Reservation::empty(self.memory, "quotient room", MemoryKind::Anonymous);
        let mut kept = keep.then(|| Kept {
            tasks: Vec::new(),
            aside: Vec::new(),
            arrays: Mutex::new(none),
        });
        kept = kept.filter(|kept| room(kept, widen(count), 0).is_ok());
        let long = |c: usize| self.entries(c) > WHOLE;
        let aside = or_without(&mut kept, |kept| {
            let full = AtomicBool::new(false);
            let tasks = par::map_ranges(self.tasks.len() - 1, NonZeroUsize::MIN, |t| {
                let cs = self.tasks[t.start]..self.tasks[t.end];
                for c in cs.clone().filter(|&c| long(c)) {
                    self.tables.set_aside(id(c));
                }
                let kept = || kept.as_ref().filter(|_| !full.load(Relaxed));
                let (mut bytes, mut keys) = (SegVec::new(self.memory, ROWS), 0);
                self.rows(cs, long, |c, table| {
                    degrees[c].store(id(table.len()), Relaxed);
                    keys += widen(table.len());
                    if kept().is_some() && encode(table, &mut bytes).is_err() {
                        full.store(true, Relaxed);
                    }
                    Ok(())
                })?;
                let held = kept().is_some_and(|kept| room(kept, 0, keys).is_ok());
                full.fetch_or(!held, Relaxed);
                Ok(held.then_some(bytes))
            });
            // Before any error is returned: a second count sets its own rows aside.
            let aside = self.tables.aside();
            // The errors first: a task without room must not hide that of a later one.
            let tasks = tasks.into_iter().collect::<Result<Vec<_>, Error>>()?;
            let tasks: Option<_> = tasks.into_iter().collect();
            *kept = (kept.take().zip(tasks)).map(|(kept, tasks)| Kept { tasks, ..kept });
            Ok(aside)
        })?;
        // No arrays where no row needs them.
        let keys = if aside.is_empty() { 0 } else { count };
        let shared = or_without(&mut kept, |kept| {
            let shared = Shared::new(self.memory, keys, true)?;
            for &c in aside.iter() {
                let row = self.wide(&shared, c)?;
                let keys = row.sum()?;
                degree[c as usize] = id(keys);
                let Some(kept) = kept else {
                    row.forget()?;
                    continue;
                };
                room(kept, 0, widen(keys)).map_err(MemoryError::from)?;
                let mut targets = array(self.memory, ROWS, keys, |_| 0)?;
                let mut sums = array(self.memory, ROWS, keys, |_| 0)?;
                row.write(targets.whole_mut(), sums.whole_mut(), |x| x)?;
                kept.aside.push((targets, sums));
            }
            Ok(shared)
        })?;
        if let Some(kept) = &mut kept {
            let arrays = kept.arrays.get_mut();
            arrays
                .unwrap_or_else(PoisonError::into_inner)
                .shrink(u64::MAX);
        }
        Ok(Rows {
            degree,
            aside,
            shared,
            kept,
        })
    }

    /// Writes `rows`, which start at `offsets`: from those kept, or each built again.
    fn write<W: Weight>(
        &self,
        rows: Rows<'_>,
        offsets: &[u64],
        targets: &mut [u32],
        weights: &mut [W],
    ) -> Result<(), Error> {
        let Rows {
            aside,
            shared,
            kept,
            ..
        } = rows;
        let kept = kept.as_ref();
        let ends: Vec<u64> = self.tasks.iter().map(|&c| offsets[c]).collect();
        let is_aside = |c: usize| aside.binary_search(&id(c)).is_ok();
        let out = (&mut targets[..], &mut weights[..]);
        let failed = Failed::default();
        par::for_each_range_mut(out, &ends, NonZeroUsize::MIN, |t, (targets, weights)| {
            let cs = self.tasks[t]..self.tasks[t + 1];
            let place = |c: usize| ix(offsets[c] - ends[t])..ix(offsets[c + 1] - ends[t]);
            if let Some(kept) = kept {
                let bytes = kept.tasks[t].as_slice();
                let bytes = bytes.expect("a task's rows are one segment");
                let mut at = 0;
                let mut next = || leb128::read(bytes, &mut at).expect("a value it wrote");
                for i in cs.filter(|&c| !is_aside(c)).flat_map(place) {
                    targets[i] = u32::try_from(next()).expect("a community");
                    weights[i] = W::of(next());
                }
                return;
            }
            let row = |c: usize, table: &SumTable| {
                let row = place(c);
                let out = targets[row.clone()].iter_mut().zip(&mut weights[row]);
                for ((t, x), (key, sum)) in out.zip(table.entries()) {
                    (*t, *x) = (key, W::of(sum));
                }
                Ok(())
            };
            failed.keep(self.rows(cs, is_aside, row));
        });
        failed.end()?;
        for (i, &c) in aside.iter().enumerate() {
            let at = ix(offsets[c as usize])..ix(offsets[c as usize + 1]);
            let (targets, weights) = (&mut targets[at.clone()], &mut weights[at]);
            if let Some(kept) = kept {
                let (keys, sums) = &kept.aside[i];
                targets.copy_from_slice(keys.whole());
                for (x, &sum) in weights.iter_mut().zip(sums.whole()) {
                    *x = W::of(sum);
                }
            } else {
                let row = self.wide(&shared, c)?;
                row.sum()?;
                row.write(targets, weights, W::of)?;
            }
        }
        Ok(())
    }
}

/// The work of the build of a quotient graph on `members` nodes whose lists have `entries`
/// entries.
pub(crate) fn work(members: u64, entries: u64) -> u64 {
    members + entries
}

/// The most tasks of a build of this [`work`], and the work of each.
pub(crate) fn tasks(work: u64) -> (u64, u64) {
    let task = TASK.max(work.div_ceil(TASKS));
    (work.div_ceil(task), task)
}

/// The first of the `count` items of each task, and `count`: a task ends before the item
/// that takes `before`, the work before each item, past a multiple of the work of a task.
fn cut(count: usize, before: impl Fn(usize) -> u64) -> Vec<usize> {
    let (tasks, task) = tasks(before(count));
    let mut starts = Vec::new();
    starts.push(0);
    for k in 1..tasks {
        let (mut low, mut high) = (*starts.last().expect("never empty"), count);
        while low < high {
            let mid = low.midpoint(high);
            if before(mid) < k * task {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if low < count && starts.last() != Some(&low) {
            starts.push(low);
        }
    }
    if count > 0 {
        starts.push(count);
    }
    starts
}

/// The bytes of the arrays of a quotient graph of `nodes` nodes and `entries` entries, its
/// weights [`narrow`](Weights::narrow) or not.
pub(crate) fn arrays_for(nodes: u64, entries: u64, narrow: bool) -> u64 {
    8 + 8 * nodes + (4 + if narrow { 4 } else { 8 }) * entries
}

/// The most bytes of a quotient graph of `nodes` nodes and `entries` entries, as a run
/// holds it: its arrays, its weights [`narrow`](Weights::narrow) or not, its strengths and
/// its nodes' starting communities; with the node counts of its communities when a run
/// needs them.
pub(crate) fn bytes_for(nodes: u64, entries: u64, narrow: bool, counts: bool) -> u64 {
    let per_node = 8 + 4 + 4 + if counts { 8 } else { 0 };
    arrays_for(nodes, entries, narrow) + per_node * nodes
}

/// What the run of a level says between the count of the rows of its quotient graph and
/// its arrays, from the graph's nodes and entries.
pub(crate) type Counted<'a> = &'a dyn Fn(u64, u64) -> Result<(), Error>;

/// The quotient graph of the partition `d` of the plan's graph, and its strengths.
pub(crate) fn quotient<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    w: Weights<'_>,
    d: DenseRef<'_>,
) -> Result<(Quotient, Strengths), Error> {
    let tables = Tables::new(memory, plan.nodes(), plan.source().entries())?;
    quotient_with(plan, memory, w, d, &tables, true, &|_, _| Ok(()))
}

/// [`quotient`] with the tables of its run, which calls `counted` before a byte of the
/// graph is reserved. `keep` is whether it may hold the graph's rows before that, so that
/// one pass builds them: it does where they fit.
pub(crate) fn quotient_with<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    w: Weights<'_>,
    d: DenseRef<'_>,
    tables: &Tables,
    keep: bool,
    counted: Counted<'_>,
) -> Result<(Quotient, Strengths), Error> {
    let count = d.count as usize;
    let build = Build::new(plan, memory, w, d, tables)?;
    let mut rows = build.count(keep)?;
    let degree = rows.degree.whole();
    let sums = par::map_ranges(count, GRAIN, |r| {
        degree[r].iter().map(|&d| u64::from(d)).sum::<u64>()
    });
    let entries: u64 = sums.iter().sum();
    counted(widen(count), entries)?;
    let len = ix(entries);
    // What `counted` says leaves out the rows kept, and may lower the room.
    let mut q = or_without(&mut rows.kept, |_| {
        const WEIGHTS: &str = "quotient weights";
        Ok(Quotient {
            offsets: offsets(memory, "quotient offsets", count, |c| degree[c].into())?,
            targets: array(memory, "quotient targets", len, |_| 0)?,
            weights: if build.narrow() {
                EntryWeights::Narrow(array(memory, WEIGHTS, len, |_| 0)?)
            } else {
                EntryWeights::Wide(array(memory, WEIGHTS, len, |_| 0)?)
            },
            passes: 2,
        })
    })?;
    if rows.kept.is_some() {
        q.passes = 1;
    }
    let (offsets, targets) = (q.offsets.whole(), q.targets.whole_mut());
    match &mut q.weights {
        EntryWeights::Narrow(w) => build.write(rows, offsets, targets, w.whole_mut()),
        EntryWeights::Wide(w) => build.write(rows, offsets, targets, w.whole_mut()),
    }?;
    drop(build);
    let strengths = q.strengths(memory)?;
    Ok((q, strengths))
}

#[cfg(test)]
mod tests;
