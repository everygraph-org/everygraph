// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The scan drivers.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{MemoryKind, par};

use super::body::Stop;
use super::node::as_nodes;
use super::{
    EdgeMap, Error, Flow, ListAccess, Node, PREFIX, Reduce, Row, Slot, Source, Split, Traversed,
    Worker, give, ix, ranges, span, take,
};

/// How much longer each piece of [`EdgeMap::scan_until`] after the first ends than the one
/// before: a piece decoded past the entry a body stops at is at most this many times
/// what it read.
const GROWTH: usize = 4;

/// Entries that the bodies of a task's rows read of other lists before the task says how
/// far it is.
const ROW_WORK: u64 = 1 << 16;

impl<'s, 'g, S: Source> EdgeMap<'s, 'g, S> {
    /// Runs `task` on every task in parallel, each with its part of `out` and of the
    /// blocks' partial values, and adds the partial values in block order. With
    /// `backward`, the tasks are handed out from the last.
    fn run<O, A>(
        &self,
        out: O,
        backward: bool,
        task: impl Fn(&[u32], O, &mut [A]) -> Result<(), Error> + Sync,
    ) -> Result<A, Error>
    where
        O: Split,
        A: Reduce,
    {
        let starts = self.block_starts()?;
        let blocks = ix(self.block_count().into());
        // An accumulator can be large (two `ExactSum`s are 1.2 KB), and a block holds at
        // most 64 nodes below 2^18 nodes, with at most `blocks(n)` blocks.
        let _held = self.memory.reserve(
            "edge-map partial values",
            MemoryKind::Anonymous,
            (blocks as u64).saturating_mul(size_of::<A>() as u64),
        )?;
        let mut partials: Vec<A> = (0..blocks).map(|_| A::ZERO).collect();
        let (mut out, mut rest) = (Some(out), partials.as_mut_slice());
        // Collected from an iterator of known length: no more room than the tasks.
        let mut pieces: Vec<_> = self
            .tasks
            .windows(2)
            .map(|t| {
                let whole = out.take().expect("the rest of the outputs");
                let (mine, others) = whole.split_at(ix((t[1].0 - t[0].0).into()));
                let (sums, more) =
                    std::mem::take(&mut rest).split_at_mut(ix((t[1].1 - t[0].1).into()));
                (out, rest) = (Some(others), more);
                let task = &starts[ix(t[0].1.into())..=ix(t[1].1.into())];
                (task, Some(mine), sums, Ok(()))
            })
            .collect();
        if backward {
            pieces.reverse();
        }
        par::for_each_chunk_mut(&mut pieces, NonZeroUsize::MIN, |_, chunk| {
            for (r, out, sums, result) in chunk.iter_mut() {
                *result = task(r, out.take().expect("one call each"), sums);
            }
        });
        if backward {
            pieces.reverse();
        }
        pieces.into_iter().try_for_each(|p| p.3)?;
        Ok(partials.into_iter().fold(A::ZERO, A::add))
    }

    /// [`scan_with`](Self::scan_with) without scratch.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with).
    pub fn scan<O, A, F>(
        &self,
        out: O,
        filter: impl Fn(Node<'g>) -> bool + Sync,
        body: impl Fn(&mut A, &mut O, usize, Row<'_, 'g>, &mut Worker<'_, 'g, S, ()>) -> F + Sync,
    ) -> Result<A, Error>
    where
        O: Split,
        A: Reduce,
        F: Flow,
    {
        self.scan_with(out, filter, || (), body)
    }

    /// Calls `body(acc, out, i, row, worker)` for every node with `filter(node)`, where
    /// `row` holds the node and its list, `out` is the task's part of the outputs, `i`
    /// the node's index in it, and `worker` the worker's scratch (made by `init`) and its
    /// random access. Returns the sum of the reduction blocks' `acc`. A body that can
    /// fail returns [`ControlFlow<Error>`] ([`Flow`]).
    ///
    /// `filter` is called once or twice per node: sources that decode or read (all but
    /// [`Raw`]) first check that it passes some node of a reduction block, and skip the
    /// block when it passes none. It may read state that the body changes, if the
    /// kernel's answer does not depend on when it sees the change.
    ///
    /// # Errors
    ///
    /// The lists could not be read or are corrupt, or a reader does not fit in the
    /// budget, or a body broke with an error. The outputs are then partly written.
    ///
    /// A scratch value is at most 16 KiB (module documentation, "Memory"): one that
    /// needs more holds it in a buffer of its own, reserved, as a `SegVec` does. This
    /// does not compile:
    ///
    /// ```compile_fail,E0080
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings, all};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// EdgeMap::with(&csr, &Memory::unlimited(), Settings::default(), |plan| {
    ///     plan.scan_with((), all, || [0_u8; 32 << 10], |_: &mut u64, (), _, _, _| ())
    /// });
    /// ```
    ///
    /// [`Raw`]: super::Raw
    pub fn scan_with<O, A, W, F>(
        &self,
        out: O,
        filter: impl Fn(Node<'g>) -> bool + Sync,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, &mut O, usize, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<A, Error>
    where
        O: Split,
        A: Reduce,
        W: Send,
        F: Flow,
    {
        self.scan_keep(out, filter, init, body).map(|(sum, _)| sum)
    }

    /// As [`scan_with`](Self::scan_with), and also returns the workers' scratch values,
    /// in no fixed order: about one per worker that ran a task, none if `W` has no size.
    /// A total that does not depend on the order of its parts ([`ExactSum`]) can be kept
    /// there, once per worker, instead of once per reduction block.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with).
    ///
    /// [`ExactSum`]: everygraph_core::ExactSum
    pub fn scan_keep<O, A, W, F>(
        &self,
        out: O,
        filter: impl Fn(Node<'g>) -> bool + Sync,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut A, &mut O, usize, Row<'_, 'g>, &mut Worker<'_, 'g, S, W>) -> F + Sync,
    ) -> Result<(A, Vec<W>), Error>
    where
        O: Split,
        A: Reduce,
        W: Send,
        F: Flow,
    {
        let scratch = Mutex::new(Vec::new());
        let stop = Stop::default();
        let backward = self.scans.fetch_add(1, Ordering::Relaxed) % 2 == 1 && self.alternate;
        self.run(out, backward, |starts, mut out, sums| {
            let task = span(starts);
            let (begin, end) = (self.at(task.start), self.at(task.end));
            let mut w = take(&scratch, &init);
            let result = self.with_slot(|Slot { reader, side }| {
                self.source.begin_task(reader, task.clone());
                let (mut lists, mut entries, mut work) = (0, 0, Traversed::default());
                let (mut failed, mut told, mut due) = (None, begin, ROW_WORK);
                for (b, sum) in ranges(starts).zip(sums) {
                    let mut acc = A::ZERO;
                    let filter = |v| {
                        // SAFETY: the source asks only about nodes of `b` (`Source`'s
                        // contract), which is within the plan's nodes.
                        filter(unsafe { Node::new_unchecked(v) })
                    };
                    self.source
                        .scan(reader, b, filter, |v, first_entry, list| {
                            if stop.stopped::<F>() {
                                return;
                            }
                            // SAFETY: `v` is in `b` (`Source`'s contract).
                            let node = unsafe { Node::new_unchecked(v) };
                            // SAFETY: the source hands out lists of its nodes only.
                            let list = unsafe { as_nodes(list) };
                            lists += 1;
                            entries += list.len() as u64;
                            let row = Row {
                                node,
                                list,
                                first_entry,
                            };
                            let mut worker = Worker {
                                scratch: &mut w,
                                lists: ListAccess {
                                    reader: &mut *side,
                                    work: &mut work,
                                    plan: self,
                                },
                            };
                            let i = ix((v - task.start).into());
                            stop.check(body(&mut acc, &mut out, i, row, &mut worker), &mut failed);
                            // A task of rows whose bodies read much says how far it is.
                            if work.entries >= due {
                                due = work.entries + ROW_WORK;
                                let now = first_entry + list.len() as u64;
                                par::advance(now - told);
                                told = now;
                            }
                        })?;
                    *sum = acc;
                }
                self.count(work.add(Traversed { lists, entries }));
                failed.map_or(Ok(told), Err)
            });
            give(&scratch, w);
            // All its entries, also those of the lists that its filter left out, so that a
            // scan counts as one pass, as in `scans`.
            par::advance(end - result.as_ref().map_or(end, |&told| told));
            result.map(|_| ())
        })
        .map(|sum| {
            let kept = scratch.into_inner().unwrap_or_else(PoisonError::into_inner);
            (sum, kept)
        })
    }

    /// Calls `body(acc, out, i, v, degree)` for every node `v`; as [`scan`](Self::scan)
    /// otherwise, without lists.
    ///
    /// # Errors
    ///
    /// None from the sources of this crate. The signature leaves room for a source that
    /// reads degrees from storage.
    pub fn vertices<O, A>(
        &self,
        out: O,
        body: impl Fn(&mut A, &mut O, usize, Node<'g>, u32) + Sync,
    ) -> Result<A, Error>
    where
        O: Split,
        A: Reduce,
    {
        self.run(out, false, |starts, mut out, sums| {
            let task = span(starts);
            for (b, sum) in ranges(starts).zip(sums) {
                let mut acc = A::ZERO;
                self.source.degrees(b, |v, d| {
                    // SAFETY: `v` is in `b` (`Source`'s contract), within the nodes.
                    let node = unsafe { Node::new_unchecked(v) };
                    body(&mut acc, &mut out, ix((v - task.start).into()), node, d);
                });
                *sum = acc;
            }
            Ok(())
        })
    }

    /// Calls `body(acc, out, i, row)` for every node with `filter(node)`, as
    /// [`scan`](Self::scan) does, but hands its list out in pieces, while `body` returns
    /// [`ControlFlow::Continue`]: the entries before [`PREFIX`], then those before
    /// `GROWTH × PREFIX`, `GROWTH² × PREFIX`, and so on. `row.list` is the piece and
    /// `row.first_entry` the piece's first entry. An empty list is one empty piece. The
    /// pieces are the same on every source.
    ///
    /// A compressed source decodes the first piece of each list in its batches, and each
    /// later piece, by random access, only when the body asks for it: for a body that
    /// stops early, as bottom-up BFS at the first parent.
    ///
    /// # Errors
    ///
    /// As [`scan_with`](Self::scan_with).
    pub fn scan_until<O, A>(
        &self,
        out: O,
        filter: impl Fn(Node<'g>) -> bool + Sync,
        body: impl Fn(&mut A, &mut O, usize, Row<'_, 'g>) -> ControlFlow<()> + Sync,
    ) -> Result<A, Error>
    where
        O: Split,
        A: Reduce,
    {
        let backward = self.scans.fetch_add(1, Ordering::Relaxed) % 2 == 1 && self.alternate;
        self.run(out, backward, |starts, mut out, sums| {
            let task = span(starts);
            let result = self.with_slot(|Slot { reader, side }| {
                self.source.begin_task(reader, task.clone());
                let (mut work, mut failed) = (Traversed::ZERO, None);
                for (b, sum) in ranges(starts).zip(sums) {
                    let mut acc = A::ZERO;
                    let filter = |v| {
                        // SAFETY: the source asks only about nodes of `b` (`Source`'s
                        // contract), which is within the plan's nodes.
                        filter(unsafe { Node::new_unchecked(v) })
                    };
                    let f = |v, first_entry, prefix: &[u32], degree: u32| {
                        if failed.is_some() {
                            return;
                        }
                        // SAFETY: `v` is in `b` (`Source`'s contract).
                        let node = unsafe { Node::new_unchecked(v) };
                        // SAFETY: the source hands out lists of its nodes only.
                        let have = unsafe { as_nodes(prefix) };
                        let degree = ix(degree.into());
                        let i = ix((v - task.start).into());
                        work.lists += 1;
                        let (mut at, mut prev) = (0, 0);
                        loop {
                            let to = degree.min(if at == 0 { PREFIX } else { at * GROWTH });
                            let piece = if to <= have.len() {
                                &have[at..to]
                            } else {
                                let side = match side {
                                    Some(r) => Ok(r),
                                    None => self.new_reader().map(|r| side.insert(r)),
                                };
                                match side.and_then(|r| self.source.list_part(r, v, (at, prev), to))
                                {
                                    // SAFETY: as above.
                                    Ok(part) => unsafe { as_nodes(part) },
                                    Err(e) => {
                                        failed = Some(e);
                                        return;
                                    }
                                }
                            };
                            work.entries += piece.len() as u64;
                            let row = Row {
                                node,
                                list: piece,
                                first_entry: first_entry + at as u64,
                            };
                            let stop = body(&mut acc, &mut out, i, row).is_break();
                            match piece.last() {
                                Some(last) if !stop && to < degree => (at, prev) = (to, last.get()),
                                _ => return,
                            }
                        }
                    };
                    self.source.scan_prefixes(reader, b, filter, PREFIX, f)?;
                    *sum = acc;
                }
                self.count(work);
                failed.map_or(Ok(()), Err)
            });
            par::advance(self.at(task.end) - self.at(task.start));
            result
        })
    }

    /// The entries before the list of node `v`.
    fn at(&self, v: u32) -> u64 {
        self.source.entry_offset(v)
    }
}
