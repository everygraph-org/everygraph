// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Rows too wide for a worker's table, each built by every thread at once over one array
//! of sums that they share, indexed by community: the second phase of `TeraPart`'s
//! coarsening (Salwasser et al. 2024, § III-B, Algorithm 2). So a run holds a table a
//! thread and at most one array of the nodes, never an array a thread.
//!
//! A row is one list in local moving and in refinement, and the lists of the members of a
//! community in the quotient graph. It is cut into pieces of about [`PIECE`] entries, a
//! long list into several. A worker sums a piece in its own table first and then adds the
//! table to the shared array, so the threads do not all write the sum of the one community
//! that most entries name.
//!
//! A row lists its keys in the order its lists first name them, as a worker's table does:
//! the shared array keeps the first place that named each key, and that place writes it.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{Memory, NodeArray, SegVec, index, par, widen};
use everygraph_kernels::edge_map::{EdgeMap, Error, ListAccess, Node, Row, Source};

use crate::array::{Whole, array};
use crate::level::Weights;
use crate::table::{SumTable, Tables};

/// Entries per piece of a row (`docs/FINDINGS.md`, "Constants of the code").
const PIECE: NonZeroUsize = NonZeroUsize::new(1 << 13).expect("non-zero");

/// No place named the key.
const NOWHERE: u64 = u64::MAX;

/// The sums of a row by community: in a worker's table, or in the shared arrays.
pub(crate) trait Sums {
    /// Calls `f` on each key whose sum is above 0, once and in any order, for values that
    /// `merge` adds up, also in any order.
    fn fold<A: Default + Send>(
        &self,
        f: impl Fn(&mut A, u32, u64) + Sync,
        merge: impl Fn(A, A) -> A,
    ) -> Result<A, Error>;
}

impl Sums for SumTable {
    #[inline]
    fn fold<A: Default + Send>(
        &self,
        f: impl Fn(&mut A, u32, u64) + Sync,
        _: impl Fn(A, A) -> A,
    ) -> Result<A, Error> {
        let mut acc = A::default();
        for (key, sum) in self.entries() {
            if sum > 0 {
                f(&mut acc, key, sum);
            }
        }
        Ok(acc)
    }
}

/// Calls `f` on the row of each of `nodes`, increasing, in order, on the calling thread,
/// with random access to the other rows.
pub(crate) fn visit<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    nodes: &[Node<'g>],
    mut f: impl FnMut(Row<'_, 'g>, &mut ListAccess<'_, 'g, S>) -> Result<(), Error> + Send,
) -> Result<(), Error> {
    // The one worker of a serial driver takes `f` and keeps it from row to row.
    let f = Mutex::new(Some(&mut f));
    let take = || {
        let mut f = f.lock().unwrap_or_else(PoisonError::into_inner);
        f.take().expect("a serial driver has one worker")
    };
    plan.frontier_serial_with(nodes, take, |(): &mut (), row, worker| {
        match (worker.scratch)(row, &mut worker.lists) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }
    })
}

/// [`visit`] for a body that reads no other row and cannot fail.
pub(crate) fn lists<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    nodes: &[Node<'g>],
    mut f: impl FnMut(Row<'_, 'g>) + Send,
) -> Result<(), Error> {
    visit(plan, nodes, |row, _| {
        f(row);
        Ok(())
    })
}

/// The shared arrays, for keys below their length: zeros, and no places, between rows.
pub(crate) struct Shared {
    sums: NodeArray<AtomicU64>,
    /// The first place that named each key; empty when no caller asks for the order.
    places: NodeArray<AtomicU64>,
}

impl Shared {
    /// Arrays for keys below `keys`, with their places when the rows are `ordered`.
    pub(crate) fn new(memory: &Memory, keys: usize, ordered: bool) -> Result<Self, Error> {
        let places = if ordered { keys } else { 0 };
        Ok(Self {
            sums: array(memory, "shared sums", keys, |_| AtomicU64::new(0))?,
            places: array(memory, "shared places", places, |_| AtomicU64::new(NOWHERE))?,
        })
    }

    /// The arrays of `made`, for keys below `keys` and no places: made at the first row
    /// that needs them.
    pub(crate) fn once<'m>(
        made: &'m mut Option<Self>,
        memory: &Memory,
        keys: usize,
    ) -> Result<&'m Self, Error> {
        Ok(match made {
            Some(shared) => shared,
            none => none.insert(Self::new(memory, keys, false)?),
        })
    }

    /// Adds `table`, filled by piece `k`, and empties it; returns the keys that no place
    /// had named.
    fn add(&self, k: usize, table: &mut SumTable) -> usize {
        let (sums, places) = (self.sums.whole(), self.places.whole());
        let mut new = 0;
        for ((key, sum), at) in table.entries().zip(table.places()) {
            sums[key as usize].fetch_add(sum, Relaxed);
            if let Some(first) = places.get(key as usize) {
                new += usize::from(first.fetch_min(place(k, at), Relaxed) == NOWHERE);
            }
        }
        table.clear();
        new
    }
}

/// The place of entry `at` of piece `k`: they increase in the order of the row.
fn place(k: usize, at: u32) -> u64 {
    widen(k) << 32 | u64::from(at)
}

/// A piece of a row of many lists: the lists of `nodes`, or, of one long list, a part of
/// [`PIECE`] entries.
#[derive(Clone, Copy, Debug)]
struct Piece {
    nodes: (usize, usize),
    part: bool,
}

/// The lists of a row.
enum Lists<'a, 'g> {
    /// One, that its caller reads.
    One(Row<'a, 'g>),
    /// Those of some nodes, read for each step.
    Of(&'a [Node<'g>], SegVec<Piece>),
}

/// What a piece reads.
enum Read<'a, 'g> {
    Lists(&'a [Node<'g>]),
    Part(Row<'a, 'g>),
}

/// A row being built in the shared arrays: the weights of its lists, summed by the key of
/// each entry.
pub(crate) struct Wide<'a, 's, 'g, S: Source, K> {
    plan: &'a EdgeMap<'s, 'g, S>,
    w: Weights<'a>,
    tables: &'a Tables,
    shared: &'a Shared,
    lists: Lists<'a, 'g>,
    key: K,
}

/// Where the rows of a graph are built: its plan, its weights, and the tables and the
/// arrays that its workers share.
pub(crate) struct On<'a, 's, 'g, S: Source> {
    pub(crate) plan: &'a EdgeMap<'s, 'g, S>,
    pub(crate) w: Weights<'a>,
    pub(crate) tables: &'a Tables,
    pub(crate) shared: &'a Shared,
}

impl<'a, 's, 'g, S: Source> On<'a, 's, 'g, S> {
    /// The row of the list `row`; `key` gives the key of an entry, or leaves it out, and
    /// must not change while the row is built.
    pub(crate) fn list<K: Fn(Node<'g>) -> Option<u32> + Sync>(
        self,
        row: Row<'a, 'g>,
        key: K,
    ) -> Wide<'a, 's, 'g, S, K> {
        self.wide(Lists::One(row), key)
    }

    /// The row of the lists of `nodes`, as [`list`](Self::list).
    pub(crate) fn lists<K: Fn(Node<'g>) -> Option<u32> + Sync>(
        self,
        memory: &Memory,
        nodes: &'a [Node<'g>],
        key: K,
    ) -> Result<Wide<'a, 's, 'g, S, K>, Error> {
        let mut pieces = SegVec::new(memory, "wide row pieces");
        let (mut start, mut entries) = (0, 0);
        for (i, &v) in nodes.iter().enumerate() {
            let degree = index(u64::from(self.plan.degree(v)));
            let long = degree > PIECE.get();
            if start < i && (long || entries + degree > PIECE.get()) {
                pieces.try_push(Piece {
                    nodes: (start, i),
                    part: false,
                })?;
                (start, entries) = (i, 0);
            }
            if long {
                for _ in 0..degree.div_ceil(PIECE.get()) {
                    pieces.try_push(Piece {
                        nodes: (i, i + 1),
                        part: true,
                    })?;
                }
                start = i + 1;
            } else {
                entries += degree;
            }
        }
        if start < nodes.len() {
            pieces.try_push(Piece {
                nodes: (start, nodes.len()),
                part: false,
            })?;
        }
        Ok(self.wide(Lists::Of(nodes, pieces), key))
    }

    fn wide<K>(self, lists: Lists<'a, 'g>, key: K) -> Wide<'a, 's, 'g, S, K> {
        let Self {
            plan,
            w,
            tables,
            shared,
        } = self;
        Wide {
            plan,
            w,
            tables,
            shared,
            lists,
            key,
        }
    }
}

/// `f(k, part)` for each part of [`PIECE`] entries of `row`, in parallel, numbered from
/// `first`; the values in order.
fn parts<'g, T: Send>(
    row: &Row<'_, 'g>,
    first: usize,
    f: impl Fn(usize, &Read<'_, 'g>) -> Result<T, Error> + Sync,
) -> Vec<Result<T, Error>> {
    par::map_ranges(row.list.len(), PIECE, |r| {
        let part = Row {
            node: row.node,
            list: &row.list[r.clone()],
            first_entry: row.first_entry + widen(r.start),
        };
        f(first + r.start / PIECE, &Read::Part(part))
    })
}

impl<'g, S: Source, K: Fn(Node<'g>) -> Option<u32> + Sync> Wide<'_, '_, 'g, S, K> {
    /// `f(k, read)` for each piece `k`, in parallel; the values in the order of the pieces.
    /// The parts of a long list are read together, so the list is decoded once.
    fn each<T: Send>(
        &self,
        f: impl Fn(usize, &Read<'_, 'g>) -> Result<T, Error> + Sync,
    ) -> Result<Vec<T>, Error> {
        let (nodes, pieces) = match &self.lists {
            Lists::One(row) => return parts(row, 0, f).into_iter().collect(),
            Lists::Of(nodes, pieces) => (nodes, pieces.as_slice().expect("one segment")),
        };
        let done = par::map_ranges(pieces.len(), NonZeroUsize::MIN, |r| {
            let Piece { nodes: of, part } = pieces[r.start];
            (!part).then(|| f(r.start, &Read::Lists(&nodes[of.0..of.1])))
        });
        let (mut out, mut done) = (Vec::new(), done.into_iter());
        while let Some(piece) = done.next() {
            if let Some(value) = piece {
                out.push(value?);
                continue;
            }
            let (first, of) = (out.len(), pieces[out.len()].nodes);
            let mut values = Vec::new();
            lists(self.plan, &nodes[of.0..of.1], |row| {
                values = parts(&row, first, &f);
            })?;
            // The first of its parts was taken above.
            done.by_ref().take(values.len() - 1).for_each(drop);
            for value in values {
                out.push(value?);
            }
        }
        Ok(out)
    }

    /// Calls `f(at, key, x)` on each entry of `read` that has a key: its number in the
    /// piece, its key, its weight.
    fn entries(
        &self,
        read: &Read<'_, 'g>,
        mut f: impl FnMut(u32, u32, u64) + Send,
    ) -> Result<(), Error> {
        let mut at = 0;
        let mut row = |row: Row<'_, 'g>| {
            self.w.each(&row, |v, x| {
                if let Some(key) = (self.key)(v) {
                    f(at, key, x);
                }
                at += 1;
            });
        };
        match read {
            Read::Lists(nodes) => lists(self.plan, nodes, row),
            Read::Part(part) => {
                row(*part);
                Ok(())
            }
        }
    }

    /// Adds the row to the shared arrays, and returns its number of keys (0 when the
    /// arrays keep no places).
    pub(crate) fn sum(&self) -> Result<usize, Error> {
        let new = self.each(|k, read| {
            let mut lent = self.tables.lend();
            let table = lent.table()?;
            table.begin(PIECE.get());
            let mut new = 0;
            self.entries(read, |at, key, x| {
                if table.is_full() {
                    new += self.shared.add(k, table);
                }
                table.add_at(key, x, at);
            })?;
            Ok(new + self.shared.add(k, table))
        })?;
        Ok(new.into_iter().sum())
    }

    /// Writes the row, its keys in the order they were first named and each sum as `weight`
    /// makes it, and empties the shared arrays. `targets` and `weights` hold as many as
    /// [`sum`](Self::sum) returned.
    pub(crate) fn write<W: Send>(
        &self,
        targets: &mut [u32],
        weights: &mut [W],
        weight: impl Fn(u64) -> W + Sync,
    ) -> Result<(), Error> {
        let (sums, places) = (self.shared.sums.whole(), self.shared.places.whole());
        let first =
            |k: usize, at: u32, key: u32| places[key as usize].load(Relaxed) == place(k, at);
        let counts = self.each(|k, read| {
            let mut count = 0;
            self.entries(read, |at, key, _| {
                count += usize::from(first(k, at, key));
            })?;
            Ok(count)
        })?;
        let (mut targets, mut weights) = (targets, weights);
        let slices: Vec<_> = counts
            .iter()
            .map(|&n| {
                let (t, w);
                (t, targets) = std::mem::take(&mut targets).split_at_mut(n);
                (w, weights) = std::mem::take(&mut weights).split_at_mut(n);
                Mutex::new((t, w))
            })
            .collect();
        self.each(|k, read| {
            let (targets, weights) =
                std::mem::take(&mut *slices[k].lock().unwrap_or_else(PoisonError::into_inner));
            let mut i = 0;
            self.entries(read, |at, key, _| {
                if first(k, at, key) {
                    targets[i] = key;
                    weights[i] = weight(sums[key as usize].swap(0, Relaxed));
                    places[key as usize].store(NOWHERE, Relaxed);
                    i += 1;
                }
            })
        })?;
        Ok(())
    }

    /// Empties the shared arrays.
    pub(crate) fn forget(&self) -> Result<(), Error> {
        let (sums, places) = (self.shared.sums.whole(), self.shared.places.whole());
        self.each(|_, read| {
            self.entries(read, |_, key, _| {
                if places[key as usize].load(Relaxed) != NOWHERE {
                    places[key as usize].store(NOWHERE, Relaxed);
                    sums[key as usize].store(0, Relaxed);
                }
            })
        })?;
        Ok(())
    }
}

/// Each sum is taken once, which empties the shared arrays.
impl<'g, S: Source, K: Fn(Node<'g>) -> Option<u32> + Sync> Sums for Wide<'_, '_, 'g, S, K> {
    fn fold<A: Default + Send>(
        &self,
        f: impl Fn(&mut A, u32, u64) + Sync,
        merge: impl Fn(A, A) -> A,
    ) -> Result<A, Error> {
        let sums = self.shared.sums.whole();
        let values = self.each(|_, read| {
            let mut acc = A::default();
            self.entries(read, |_, key, _| {
                let cell = &sums[key as usize];
                // Read first: the entries of a key whose sum was taken only read its cell.
                if cell.load(Relaxed) > 0 {
                    let sum = cell.swap(0, Relaxed);
                    if sum > 0 {
                        f(&mut acc, key, sum);
                    }
                }
            })?;
            Ok(acc)
        })?;
        Ok(values.into_iter().reduce(merge).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use everygraph_kernels::edge_map::{Raw, Settings};

    use super::*;
    use crate::recorded::{cliques, hubs};

    /// The pieces of a row of many lists: no more than [`PIECE`] entries in each, so that
    /// one thread never holds a large row, and every list once, in order.
    #[test]
    fn a_large_row_is_cut_into_pieces_of_a_bounded_size() {
        for (offsets, targets) in [hubs(3, 36_000), cliques(&[700, 90, 80], 3, 5)] {
            let csr = Raw::new(&offsets, &targets).unwrap();
            let memory = Memory::unlimited();
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                let tables = Tables::new(&memory, plan.nodes(), csr.entries())?;
                let shared = Shared::new(&memory, 1, false)?;
                let on = On {
                    plan: &plan,
                    w: Weights::Unit,
                    tables: &tables,
                    shared: &shared,
                };
                let nodes: Vec<Node<'_>> = (0..plan.nodes()).filter_map(|v| plan.node(v)).collect();
                let row = on.lists(&memory, &nodes, |_| Some(0))?;
                let Lists::Of(_, pieces) = &row.lists else {
                    unreachable!("a row of many lists")
                };
                let pieces = pieces.as_slice().unwrap();
                let entries = |of: (usize, usize)| -> usize {
                    let of = nodes[of.0..of.1].iter();
                    of.map(|&v| index(u64::from(plan.degree(v)))).sum()
                };
                let (mut next, mut parts) = (0, 0);
                for piece in pieces {
                    if parts == 0 {
                        assert_eq!(piece.nodes.0, next, "the lists in order");
                        next = piece.nodes.1;
                        if piece.part {
                            parts = entries(piece.nodes).div_ceil(PIECE.get());
                            assert!(parts > 1 && piece.nodes.1 == piece.nodes.0 + 1);
                        } else {
                            assert!(entries(piece.nodes) <= PIECE.get());
                        }
                    }
                    parts = parts.saturating_sub(1);
                }
                assert_eq!((next, parts), (nodes.len(), 0));
                assert!(pieces.len() > 1);
                Ok::<_, Error>(())
            })
            .unwrap();
        }
    }
}
