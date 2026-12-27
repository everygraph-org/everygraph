// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The frontier drivers.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{MemoryKind, NodeArray, Reservation, par};

use super::body::Stop;
use super::node::{Taker, as_nodes};
use super::reduce::add_all;
use super::{
    EdgeMap, Error, FRONTIER_GRAIN, Flow, ListAccess, Node, NodeList, NodeSet, PART_ENTRIES,
    RUN_ENTRIES, Reduce, Row, Slot, Source, Traversed, WAVE, Worker, give, ids, ix, one_segment,
    one_segment_mut, take,
};

/// The group of [`EdgeMap::frontier_set`] over a set of at most this many nodes: no larger,
/// so that a level of a few nodes fills a buffer of a few nodes.
const SMALL_GROUP: usize = 16;

/// Which nodes a task over a node set reads, and takes out of the set.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Take {
    /// Reads every node, and takes it.
    All,
    /// Reads the nodes of at most [`PART_ENTRIES`] entries, and takes them; leaves the
    /// others ([`EdgeMap::push_set`]).
    Short,
    /// Reads every node, and takes none.
    Nothing,
}

/// Groups of a frontier with long lists up to which their runs are cut on the calling
/// thread.
const CUT_ALONE: usize = 16;

/// The runs of a frontier ([`EdgeMap::frontier_with`]).
struct Cuts {
    /// Positions in the frontier, in order.
    runs: NodeArray<Range<usize>>,
    /// The number of runs of each group, in order.
    groups: Vec<usize>,
}

/// How the frontier drivers run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Runs in parallel, lists whole.
    Parallel,
    /// Runs and the parts of long lists in parallel.
    Parts,
    /// Runs on the calling thread, lists whole.
    Serial,
}

impl Mode {
    /// [`par::map_ranges`], or the same chunks in order on the calling thread.
    fn map_ranges<T: Send>(
        self,
        len: usize,
        grain: NonZeroUsize,
        f: impl Fn(Range<usize>) -> T + Send + Sync,
    ) -> Vec<T> {
        if self == Self::Serial {
            let g = grain.get();
            (0..len.div_ceil(g))
                .map(|i| f(i * g..((i + 1) * g).min(len)))
                .collect()
        } else {
            par::map_ranges(len, grain, f)
        }
    }
}

impl<'s, 'g, S: Source> EdgeMap<'s, 'g, S> {
    /// [`frontier_with`](Self::frontier_with) without scratch.
    ///
    /// # Errors
    ///
    /// As [`frontier_with`](Self::frontier_with).
    pub fn frontier<A, F>(
        &self,
        frontier: &[Node<'g>],
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, ()>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        F: Flow,
    {
        self.frontier_with(frontier, || (), body)
    }

    /// Calls `body(acc, row, worker)` for each node of `frontier`, with its list, decoded
    /// by random access. Returns the sum of the `acc` of each run, in frontier order
    /// (module documentation, "Frontiers"). A frontier of one run is done on the calling
    /// thread, so a level of a traversal with many small levels costs no fork-join.
    ///
    /// `frontier` should be increasing (a [`Frontier`]'s round, or a [`NodeList`] made by
    /// [`NodeSet::drain_into`]): then consecutive nodes are decoded together. That is
    /// needed for speed only: a frontier in any order is still read correctly and safely.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with).
    ///
    /// [`Frontier`]: super::Frontier
    pub fn frontier_with<A, W, F>(
        &self,
        frontier: &[Node<'g>],
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        self.drive(
            frontier,
            Mode::Parallel,
            &Mutex::new(Vec::new()),
            init,
            body,
        )
    }

    /// As [`frontier`](Self::frontier), over the nodes of `set`, which it empties; the set
    /// holds at most `most` nodes. The set is cut into tasks of `TASK_WORDS` marked
    /// words ([`NodeSet::drain_tasks`]); a task takes the nodes of its words, in
    /// increasing order, and reads their lists in groups of [`FRONTIER_GRAIN`], as
    /// `frontier` does. So no pass lists the set before the lists are read: a level of a
    /// traversal is one fork-join, and its listing is spread over the workers.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with): the set is then empty. Or the tasks do not fit
    /// in the budget ([`set_tasks_bytes`] at most): the set is then unchanged.
    ///
    /// [`set_tasks_bytes`]: super::set_tasks_bytes
    pub(crate) fn frontier_set<A, F>(
        &self,
        set: &mut NodeSet<'g>,
        most: u64,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, ()>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        F: Flow,
    {
        self.drive_set(set, most, Take::All, || (), body)
    }

    /// As [`frontier_set`](Self::frontier_set), with scratch, but a list of more than
    /// [`PART_ENTRIES`] entries is cut into parts at multiples of [`PART_ENTRIES`], and
    /// the parts run in parallel: so that a round of a few hubs runs on every thread. The
    /// tasks leave the nodes of such lists in the set; once they are done, those nodes
    /// are listed and read as one frontier, each list a run of its own, its parts a wave
    /// at a time (`drive`, [`Mode::Parts`]). Their values add after the tasks'. `body` is
    /// called once per part, with the part as `row.list` and the part's first entry as
    /// `row.first_entry`, and with scratch and random access of its own.
    ///
    /// A body may not assume that it is called once per node, that `row.list` is the
    /// whole list or its length the degree, or that its scratch holds what an earlier
    /// part of the same node left there. Its updates must commute (an atomic minimum,
    /// an atomic decrement), a write it makes once per node must give the same value
    /// from every part, and a value that another part of the same node changes may be
    /// read stale. k-core's peel and SSSP's relaxation are such bodies.
    ///
    /// # Errors
    ///
    /// As [`frontier_set`](Self::frontier_set), or the list of the long lists does not fit
    /// in the budget: the set is then empty.
    pub(crate) fn push_set<A, W, F>(
        &self,
        set: &mut NodeSet<'g>,
        most: u64,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        self.drive_set(set, most, Take::Short, init, body)
    }

    /// The sum of `body` over the nodes of `task`, a task of a cut set
    /// ([`NodeSet::cut`]), read as [`frontier_set`](Self::frontier_set) reads them; with
    /// `take`, the task takes them out of the set.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with); the task still takes all its nodes.
    pub(crate) fn frontier_task<A, F>(
        &self,
        task: Taker<'_, 'g>,
        take: bool,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, ()>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        F: Flow,
    {
        let take = if take { Take::All } else { Take::Nothing };
        let scratch = Mutex::new(Vec::new());
        self.task_lists::<FRONTIER_GRAIN, _, _, _>(task, take, &scratch, &|| (), &body)
            .0
    }

    /// [`frontier_set`](Self::frontier_set) and [`push_set`](Self::push_set). Every
    /// group of every task takes its scratch from one pool, so no more scratch exists at
    /// once than there are workers.
    fn drive_set<A, W, F>(
        &self,
        set: &mut NodeSet<'g>,
        most: u64,
        take: Take,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        let scratch = Mutex::new(Vec::new());
        let tasks = set.drain_tasks(
            most,
            |task| {
                // A group no longer than the set: a frontier of a few nodes fills no
                // buffer of `FRONTIER_GRAIN`.
                if most <= SMALL_GROUP as u64 {
                    self.task_lists::<SMALL_GROUP, _, _, _>(task, take, &scratch, &init, &body)
                } else {
                    self.task_lists::<FRONTIER_GRAIN, _, _, _>(task, take, &scratch, &init, &body)
                }
            },
            |a, b| Ok(a?.add(b?)),
        )?;
        let Some((sum, kept)) = tasks else {
            return Ok(A::ZERO);
        };
        let sum = sum.and_then(|sum| {
            if kept == 0 {
                return Ok(sum);
            }
            let mut long = NodeList::with_room(&self.memory, "edge-map long lists", 0)?;
            set.drain_into(&mut long)?;
            let long = self.drive(long.as_slice()?, Mode::Parts, &scratch, &init, &body)?;
            Ok(sum.add(long))
        });
        if sum.is_err() {
            set.clear();
        }
        sum
    }

    /// Reads the lists of the nodes of `task` that `take` reads, in groups of `N`
    /// ([`drive_set`](Self::drive_set)); returns their sum and the number of nodes left
    /// in the set. A body's error stops its task's reading, not the taking: the task's
    /// words end as `take` says. The other tasks still read all their lists, and the
    /// first error in task order is returned.
    fn task_lists<const N: usize, A, W, F>(
        &self,
        task: Taker<'_, 'g>,
        take: Take,
        scratch: &Mutex<Vec<W>>,
        init: &(impl Fn() -> W + Sync),
        body: &(impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync),
    ) -> (Result<A, Error>, u64)
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        let lists = |sum: Result<A, Error>, group: &[Node<'g>]| {
            sum.and_then(|s| Ok(s.add(self.drive(group, Mode::Parallel, scratch, init, body)?)))
        };
        let (mut group, mut len, mut sum) = (None, 0, Ok(A::ZERO));
        let kept = task.for_each(|v| {
            if take == Take::Short && ix(self.degree(v).into()) > PART_ENTRIES {
                return false;
            }
            let g = group.get_or_insert([v; N]);
            g[len] = v;
            len += 1;
            if len == N {
                sum = lists(std::mem::replace(&mut sum, Ok(A::ZERO)), &g[..]);
                len = 0;
            }
            take != Take::Nothing
        });
        let sum = match &group {
            Some(g) if len > 0 => lists(sum, &g[..len]),
            _ => sum,
        };
        (sum, kept)
    }

    /// As [`frontier_with`](Self::frontier_with), with the same value, but every run on
    /// the calling thread: for small frontiers whose kernel wants no fork-join and a
    /// memory peak that does not depend on the schedule.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with).
    pub fn frontier_serial_with<A, W, F>(
        &self,
        frontier: &[Node<'g>],
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        self.drive(frontier, Mode::Serial, &Mutex::new(Vec::new()), init, body)
    }

    /// The frontier drivers (module documentation, "Frontiers"). The drivers' own tasks
    /// that hold a reader slot run to their end and wait for no other task, so they take
    /// no more slots than there are workers. A body that forks may hold its slot while
    /// it waits, and its worker may then take a second one: k-core's exact count splits
    /// a hub's list inside its body, and the planner's two readers per k-core worker
    /// cover that depth. A run reads its lists and calls the body on each. A task per
    /// group cuts the group, and forks its runs if it has more than one: so a frontier
    /// whose groups are one run each forks as a plain map over its groups. In
    /// [`Mode::Parts`], a group with a long list waits until the others are done; then
    /// those groups are cut ([`cut`](Self::cut)), and a long list is a run of its own:
    /// it is copied out of a slot, which is given back, and its parts then take a slot
    /// each.
    fn drive<A, W, F>(
        &self,
        frontier: &[Node<'g>],
        mode: Mode,
        scratch: &Mutex<Vec<W>>,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        A: Reduce,
        W: Send,
        F: Flow,
    {
        let frontier = ids(frontier);
        let stop = Stop::default();
        // One call of the body with a worker's scratch and a slot's side reader, unless
        // a body broke; returns what the body read through `ListAccess::get`, and keeps its
        // error in `failed`.
        let call = |acc: &mut A,
                    row: Row<'_, 'g>,
                    w: &mut W,
                    side: &mut Option<S::Reader>,
                    failed: &mut Option<Error>| {
            let mut work = Traversed::ZERO;
            if stop.stopped::<F>() {
                return work;
            }
            let mut worker = Worker {
                scratch: w,
                lists: ListAccess {
                    reader: side,
                    work: &mut work,
                    plan: self,
                },
            };
            stop.check(body(acc, row, &mut worker), failed);
            work
        };
        // Tells the call's watch what a run read, or a part of the entries `list`.
        let read = |list: u64, result: &Result<(A, Traversed), Error>| {
            par::advance(result.as_ref().map_or(0, |(_, work)| list + work.entries));
        };
        // A run: lists read by one reader, each handed to the body whole.
        let run = |nodes: &[u32]| {
            let mut w = take(scratch, &init);
            let result = self.with_slot(|Slot { reader, side }| {
                if self.prefetch {
                    self.source.prefetch(nodes);
                }
                let (mut acc, mut failed) = (A::ZERO, None);
                let mut work = Traversed {
                    lists: nodes.len() as u64,
                    entries: 0,
                };
                self.source.lists(reader, nodes, |v, first_entry, list| {
                    // SAFETY: `v` is a node of the frontier (`Source`'s contract).
                    let node = unsafe { Node::new_unchecked(v) };
                    // SAFETY: the source hands out lists of its nodes only.
                    let list = unsafe { as_nodes(list) };
                    let row = Row {
                        node,
                        list,
                        first_entry,
                    };
                    let side_work = call(&mut acc, row, &mut w, side, &mut failed);
                    work.entries += list.len() as u64;
                    work = work.add(side_work);
                })?;
                failed.map_or(Ok((acc, work)), Err)
            });
            give(scratch, w);
            read(0, &result);
            result
        };
        // One part of a list that was copied out.
        let part = |node: Node<'g>, first_entry: u64, list: &[Node<'g>]| {
            let mut w = take(scratch, &init);
            let result = self.with_slot(|Slot { side, .. }| {
                let (mut acc, mut failed) = (A::ZERO, None);
                let row = Row {
                    node,
                    list,
                    first_entry,
                };
                let work = call(&mut acc, row, &mut w, side, &mut failed);
                failed.map_or(Ok((acc, work)), Err)
            });
            give(scratch, w);
            read(list.len() as u64, &result);
            result
        };
        let degree = |i: usize| ix(self.source.degree(frontier[i]).into());
        let long = |t: &Range<usize>| {
            mode == Mode::Parts && t.len() == 1 && degree(t.start) > PART_ENTRIES
        };
        let finish = |(acc, work): (A, Traversed)| {
            self.count(work);
            acc
        };
        // A task per group, as `par::map_ranges` cuts the frontier: it cuts its group, and
        // forks its runs if it has more than one; it holds no slot while it waits. In
        // `Mode::Parts`, a group with a long list waits for the waves below (`None`). On
        // the calling thread, the runs add as they end.
        let group = |i: usize| -> Option<Result<(A, Traversed), Error>> {
            let g = i * FRONTIER_GRAIN..((i + 1) * FRONTIER_GRAIN).min(frontier.len());
            let mut runs = self.group_runs(frontier, g, mode);
            let first = runs.next().expect("a group is at least one run");
            let Some(second) = runs.next() else {
                return (!long(&first)).then(|| run(&frontier[first]));
            };
            let runs = [first, second].into_iter().chain(runs);
            if mode == Mode::Serial {
                return Some(add_all(runs.map(|r| run(&frontier[r]))));
            }
            // A run holds at least one node, so a group has no more runs than nodes.
            let (mut cuts, mut count) = ([const { 0..0 }; FRONTIER_GRAIN], 0);
            for (cut, r) in cuts.iter_mut().zip(runs) {
                (*cut, count) = (r, count + 1);
            }
            let cuts = &cuts[..count];
            if cuts.iter().any(long) {
                return None;
            }
            Some(
                self.hold::<Result<(A, Traversed), Error>>(count)
                    .and_then(|_held| {
                        add_all(par::map_ranges(count, NonZeroUsize::MIN, |r| {
                            run(&frontier[cuts[r.start].clone()])
                        }))
                    }),
            )
        };
        let groups = frontier.len().div_ceil(FRONTIER_GRAIN).max(1);
        if mode == Mode::Serial {
            let mut total = <(A, Traversed)>::ZERO;
            for i in 0..groups {
                total = total.add(group(i).expect("lists whole: no group waits")?);
            }
            return Ok(finish(total));
        }
        if groups == 1 {
            if let Some(value) = group(0) {
                return Ok(finish(value?));
            }
        }
        let _held = self.hold::<Option<Result<(A, Traversed), Error>>>(groups)?;
        let done = par::map_ranges(groups, NonZeroUsize::MIN, |r| group(r.start));
        let waiting = done.iter().filter(|d| d.is_none()).count();
        if waiting == 0 {
            return Ok(finish(add_all(done.into_iter().flatten())?));
        }
        let _wait = self.hold::<usize>(waiting)?;
        let mut at = (0..groups).filter(|&i| done[i].is_none());
        let wait: Vec<usize> = (0..waiting)
            .map(|_| at.next().expect("a waiting group"))
            .collect();
        let cuts = self.cut(frontier, &wait)?;
        let runs = one_segment(&cuts.runs)?;
        let (acc, work) = {
            // A result per run, and the first error apart: the results stay small.
            let failed = Mutex::new(None);
            let keep = |r: Result<(A, Traversed), Error>| match r {
                Ok(x) => Some(x),
                Err(e) => {
                    let mut f = failed.lock().unwrap_or_else(PoisonError::into_inner);
                    f.get_or_insert(e);
                    None
                }
            };
            let _held = self.hold::<Option<(A, Traversed)>>(runs.len())?;
            let mut results: Vec<Option<(A, Traversed)>> = (0..runs.len()).map(|_| None).collect();
            let hubs: Vec<usize> = (0..runs.len()).filter(|&i| long(&runs[i])).collect();
            // The long lists, a wave at a time: copied out, then their parts in parallel,
            // those of the first wave with the other runs. A wave holds no more entries
            // than the longest of them, or `WAVE`, so the copies stay within one
            // reader's longest buffer.
            let most = hubs
                .iter()
                .map(|&h| degree(runs[h].start))
                .max()
                .unwrap_or(0)
                .max(WAVE);
            let (mut at, mut first) = (0, true);
            while first || at < hubs.len() {
                let (mut end, mut entries) = (at, 0);
                while end < hubs.len()
                    && (end == at || entries + degree(runs[hubs[end]].start) <= most)
                {
                    entries += degree(runs[hubs[end]].start);
                    end += 1;
                }
                let wave = &hubs[at..end];
                // The wave's lists in one buffer, each copied by a task of its own.
                let hub = |h: usize| frontier[runs[wave[h]].start];
                let mut ends = vec![0];
                for h in 0..wave.len() {
                    ends.push(ends[h] + ix(self.source.degree(hub(h)).into()));
                }
                let mut buffer = None;
                if let Some(&v) = wave.first() {
                    // SAFETY: a node of the frontier, to fill the buffer before the copies.
                    let any = unsafe { Node::new_unchecked(frontier[runs[v].start]) };
                    let buffer = buffer.insert(NodeArray::try_from_fn(
                        &self.memory,
                        "edge-map long lists",
                        ends[wave.len()],
                        |_| any,
                    )?);
                    par::for_each_range_mut(
                        one_segment_mut(buffer)?,
                        &ends,
                        NonZeroUsize::MIN,
                        |h, out| {
                            let copied = self.with_slot(|Slot { reader, .. }| {
                                self.source.lists(reader, &[hub(h)], |_, _, list| {
                                    // SAFETY: the source hands out lists of its nodes only.
                                    out.copy_from_slice(unsafe { as_nodes(list) });
                                })
                            });
                            if let Err(e) = copied {
                                keep(Err(e));
                            }
                        },
                    );
                }
                if let Some(e) = failed.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    return Err(e);
                }
                let buffer = buffer
                    .as_ref()
                    .map(one_segment)
                    .transpose()?
                    .unwrap_or_default();
                let copies: Vec<(u64, &[Node<'g>])> = (0..wave.len())
                    .map(|h| {
                        (
                            self.source.entry_offset(hub(h)),
                            &buffer[ends[h]..ends[h + 1]],
                        )
                    })
                    .collect();
                let pieces: Vec<(usize, Range<usize>)> = copies
                    .iter()
                    .enumerate()
                    .flat_map(|(h, (_, list))| {
                        (0..list.len())
                            .step_by(PART_ENTRIES)
                            .map(move |s| (h, s..(s + PART_ENTRIES).min(list.len())))
                    })
                    .collect();
                let others = if first { runs.len() } else { 0 };
                let _parts = self.hold::<Option<(A, Traversed)>>(others + pieces.len())?;
                let done = mode.map_ranges(others + pieces.len(), NonZeroUsize::MIN, |r| {
                    let Some((h, range)) = r.start.checked_sub(others).map(|p| &pieces[p]) else {
                        let t = &runs[r.start];
                        return if long(t) {
                            None
                        } else {
                            keep(run(&frontier[t.clone()]))
                        };
                    };
                    let (first_entry, list) = &copies[*h];
                    // SAFETY: a node of the frontier.
                    let node = unsafe { Node::new_unchecked(hub(*h)) };
                    keep(part(
                        node,
                        first_entry + range.start as u64,
                        &list[range.clone()],
                    ))
                });
                let mut done = done.into_iter();
                for (i, r) in done.by_ref().take(others).enumerate() {
                    results[i] = r;
                }
                for (h, (_, list)) in copies.iter().enumerate() {
                    let whole = Traversed {
                        lists: 1,
                        entries: list.len() as u64,
                    };
                    let mut sum = Some((A::ZERO, whole));
                    for next in done.by_ref().take(list.len().div_ceil(PART_ENTRIES)) {
                        sum = sum.zip(next).map(|(s, x)| s.add(x));
                    }
                    results[wave[h]] = sum;
                }
                (at, first) = (end, false);
            }
            if let Some(e) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
                return Err(e);
            }
            // Runs add in order within their group, the groups in order.
            let mut results = results.into_iter().map(|r| r.expect("every run is done"));
            let mut counts = cuts.groups.iter();
            let mut total = <(A, Traversed)>::ZERO;
            for value in done {
                let group = match value {
                    Some(value) => value?,
                    None => results
                        .by_ref()
                        .take(*counts.next().expect("a count per waiting group"))
                        .fold(<(A, Traversed)>::ZERO, Reduce::add),
                };
                total = total.add(group);
            }
            total
        };
        Ok(finish((acc, work)))
    }

    /// The runs of the nodes `g` of `frontier`, a group, as positions in the frontier. A
    /// run ends before the node that would take it past [`RUN_ENTRIES`] (a node counts
    /// its degree plus one), and holds at least one node; in [`Mode::Parts`], a node of
    /// more than [`PART_ENTRIES`] entries is a run of its own.
    fn group_runs<'a>(
        &'a self,
        frontier: &'a [u32],
        g: Range<usize>,
        mode: Mode,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let whole = mode != Mode::Parts && self.one_run(&frontier[g.clone()]);
        let (mut at, mut done) = (g.start, false);
        std::iter::from_fn(move || {
            if done {
                return None;
            }
            if whole {
                done = true;
                return Some(g.clone());
            }
            let (start, mut entries) = (at, 0);
            while at < g.end {
                let degree = ix(self.source.degree(frontier[at]).into());
                let long = mode == Mode::Parts && degree > PART_ENTRIES;
                if entries > 0 && (long || entries + degree + 1 > RUN_ENTRIES) {
                    break;
                }
                entries += degree + 1;
                at += 1;
                if long {
                    break;
                }
            }
            // An empty group is one empty run.
            done = at == g.end;
            Some(start..at)
        })
    }

    /// Whether `nodes` is increasing and the lists of the node range it spans hold no
    /// more than [`RUN_ENTRIES`] with one per node: then its exact cut is one run, found
    /// without a degree per node (a frontier of consecutive nodes, Leiden's).
    fn one_run(&self, nodes: &[u32]) -> bool {
        let (Some(&first), Some(&last)) = (nodes.first(), nodes.last()) else {
            return true;
        };
        if !nodes.windows(2).fold(true, |ok, w| ok & (w[0] < w[1])) {
            return false;
        }
        let span = self.source.entry_offset(last + 1) - self.source.entry_offset(first);
        span + nodes.len() as u64 <= RUN_ENTRIES as u64
    }

    /// A reservation for `count` values of `T`: the results of parallel tasks.
    fn hold<T>(&self, count: usize) -> Result<Reservation, Error> {
        let bytes = (count as u64).saturating_mul(size_of::<T>() as u64);
        Ok(self
            .memory
            .reserve("edge-map frontier results", MemoryKind::Anonymous, bytes)?)
    }

    /// The runs of the groups `wait` of `frontier` in [`Mode::Parts`], as ranges of
    /// positions in it, and the number of runs of each
    /// ([`group_runs`](Self::group_runs)). The runs are counted first, then written into
    /// memory of that size.
    fn cut(&self, frontier: &[u32], wait: &[usize]) -> Result<Cuts, Error> {
        // A few groups are cut on the calling thread: a fork costs more than their cuts.
        let how = if wait.len() <= CUT_ALONE {
            Mode::Serial
        } else {
            Mode::Parallel
        };
        let group = |i: usize| {
            let start = wait[i] * FRONTIER_GRAIN;
            start..(start + FRONTIER_GRAIN).min(frontier.len())
        };
        let groups = how.map_ranges(wait.len(), NonZeroUsize::MIN, |r| {
            self.group_runs(frontier, group(r.start), Mode::Parts)
                .count()
        });
        let count: usize = groups.iter().sum();
        // Each group's runs end where the index says: they are written where they go.
        let mut ends = NodeArray::try_from_fn(&self.memory, "edge-map run ends", count, |_| 0_u32)?;
        let at: Vec<usize> = std::iter::once(0)
            .chain(groups.iter().scan(0, |sum, &c| {
                *sum += c;
                Some(*sum)
            }))
            .collect();
        let fill = |g: usize, out: &mut [u32]| {
            let runs = self.group_runs(frontier, group(g), Mode::Parts);
            for (end, r) in out.iter_mut().zip(runs) {
                *end = u32::try_from(r.end).expect("a position in the frontier");
            }
        };
        let out = one_segment_mut(&mut ends)?;
        if how == Mode::Serial {
            for g in 0..groups.len() {
                fill(g, &mut out[at[g]..at[g + 1]]);
            }
        } else {
            par::for_each_range_mut(out, &at, NonZeroUsize::MIN, |g, out: &mut [u32]| {
                fill(g, out);
            });
        }
        let ends = one_segment(&ends)?;
        // A group's first run starts at the group; any other where the run before ends.
        let start = |i: usize| match at.binary_search(&i) {
            Ok(g) => group(g).start,
            Err(_) => ix(ends[i - 1].into()),
        };
        let runs = NodeArray::try_from_fn(&self.memory, "edge-map frontier runs", count, |i| {
            start(i)..ix(ends[i].into())
        })?;
        Ok(Cuts { runs, groups })
    }
}
