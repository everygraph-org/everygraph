// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Finishing buckets: each node's items in one list, sorted, its pairs merged and
//! counted, and the list encoded (`docs/spec/eg-adjacency.md` § 1, § 3.1); then the
//! lists, the index and the events written in node order.

use std::io::{self, BufWriter, Write};
use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSink, ByteSource, Memory, MemoryKind, Reservation, SegColumns, index as to_usize, leb128,
    usize_of, widen,
};
use everygraph_format::adjacency::{ListCounts, ListWriter, list_bytes_bound};
use everygraph_format::container::SectionWriter;

use super::columns::{Item, Out, Stored};
use super::fill::{Chunked, Resident};
use super::layout::{Layout, finish_bytes, index_bytes};
use super::{BuildError, Duplicates, GraphOptions, ONE, buffer};
use crate::ids::{Buf, Scratch};

/// What the pairs of some buckets add up to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PairCounts {
    /// Pairs, kept loops included, each counted once (at its smaller end when
    /// undirected).
    pub(super) pairs: u64,
    /// Rows of a pair beyond its first, loops included, each counted once.
    pub(super) repeats: u64,
    /// Pairs of a node with itself.
    pub(super) loop_pairs: u64,
    /// Rows of those pairs.
    pub(super) loop_rows: u64,
    /// Entries of the adjacency (pairs at both ends when undirected).
    pub(super) entries: u64,
    /// Stored events of the adjacency: the items of an entry under `"events"`, else 1.
    pub(super) events: u64,
    /// The most items of one entry.
    pub(super) most: u64,
}

impl PairCounts {
    fn add(&mut self, other: &Self) {
        self.pairs += other.pairs;
        self.repeats += other.repeats;
        self.loop_pairs += other.loop_pairs;
        self.loop_rows += other.loop_rows;
        self.entries += other.entries;
        self.events += other.events;
        self.most = self.most.max(other.most);
    }
}

/// One finished bucket.
pub(super) struct BucketOut {
    /// Its lists, and the bytes they give of the data section.
    index: ListWriter,
    data: Buf<u8>,
    /// Stored events of each entry, under `"events"` when some entry has more than one.
    multiplicities: Option<Buf<u32>>,
    /// The values of each stored column, in entry or event order.
    columns: Vec<Buf<u64>>,
    counts: PairCounts,
    /// The counts of its lists for the `.stats` section.
    lists: ListCounts,
    /// What the buffers above hold, given back when they are written out; the index holds
    /// its own.
    _held: Reservation,
}

/// What the buffers of a bucket being finished are allocated as.
const PURPOSE: &str = "bucket being finished";

/// What the buckets being finished are reserved as.
const FINISHING: &str = "buckets being finished";

/// What a bucket is finished in, reserved before it is: its lists, and the reservation of its
/// other buffers.
type Room = (ListWriter, Reservation);

/// What a round holds for each of its buckets in its lists, beside the bucket's
/// buffers: its room, its offset and its result.
pub(super) const ROUND_ENTRY: u64 = widen(
    size_of::<Option<Room>>()
        + size_of::<u64>()
        + size_of::<Option<Result<BucketOut, BuildError>>>(),
);

/// How the lists of an adjacency are finished.
#[derive(Clone, Copy, Debug)]
pub(super) struct Finish<'c> {
    pub(super) graph: GraphOptions,
    /// The columns stored beside the lists.
    pub(super) columns: &'c [Out],
}

/// Finishes the bucket of the `nodes` nodes from `first`: `items` and `locals` are its
/// items and their local sources, in any order.
fn finish_bucket<T: Item>(
    first: u32,
    nodes: usize,
    items: &[T],
    locals: &[u16],
    how: Finish<'_>,
    (index, mut held): Room,
) -> Result<BucketOut, BuildError> {
    let graph = how.graph;
    let events = graph.duplicates == Duplicates::Events;
    let memory = held.memory();
    // The items in node order (a counting sort by local source).
    let mut starts: Buf<u32> = buffer(memory, nodes + 1, PURPOSE)?;
    starts.resize(nodes + 1, 0);
    for &l in locals {
        starts[usize::from(l) + 1] += 1;
    }
    for v in 0..nodes {
        starts[v + 1] += starts[v];
    }
    let mut ordered: Buf<T> = buffer(memory, items.len(), PURPOSE)?;
    ordered.resize(items.len(), T::default());
    {
        let mut next = starts.clone();
        for (&t, &l) in items.iter().zip(locals) {
            let at = &mut next[usize::from(l)];
            ordered[usize_of(*at)] = t;
            *at += 1;
        }
    }

    let n = items.len();
    let mut columns = Vec::with_capacity(how.columns.len());
    for _ in how.columns {
        columns.push(buffer(memory, n, PURPOSE)?);
    }
    let mut out = BucketOut {
        index,
        data: buffer(memory, to_usize(list_bytes_bound(widen(n))), PURPOSE)?,
        multiplicities: if events {
            Some(buffer(memory, n, PURPOSE)?)
        } else {
            None
        },
        columns,
        counts: PairCounts::default(),
        lists: ListCounts::default(),
        _held: Reservation::empty(held.memory(), held.purpose(), held.kind()),
    };
    debug_assert_eq!(
        widen(
            2 * starts.capacity() * size_of::<u32>()
                + ordered.capacity() * size_of::<T>()
                + out.data.capacity()
                + out.multiplicities.as_ref().map_or(0, Vec::capacity) * size_of::<u32>()
                + out.columns.iter().map(Vec::capacity).sum::<usize>() * size_of::<u64>()
        ),
        held.bytes(),
        "a bucket makes what its plan counts"
    );
    let mut counts = PairCounts::default();
    for local in 0..nodes {
        let v = first + u32::try_from(local).expect("buckets hold 2^16 nodes");
        let (s, e) = (usize_of(starts[local]), usize_of(starts[local + 1]));
        let run = &mut ordered[s..e];
        run.sort_unstable_by_key(|x| x.key(events));
        let (mut distinct, mut j) = (0, 0);
        while let Some(&item) = run.get(j) {
            let t = item.target();
            let same = |x: &T| x.target() == t;
            let mut k = j + 1;
            while run.get(k).is_some_and(same) {
                k += 1;
            }
            let m = widen(k - j);
            T::pair(&run[j..k], how.columns, &mut out.columns);
            // Each pair once, in place: what is overwritten is done with.
            run[distinct] = item;
            j = k;
            counts.pairs += u64::from(graph.directed || v <= t);
            if m > 1 {
                counts.most = counts.most.max(m);
                counts.repeats += if graph.directed || v <= t { m - 1 } else { 0 };
                if let Some(ms) = &mut out.multiplicities {
                    // Every entry before this one that is not there has one.
                    ms.resize(to_usize(counts.entries) + distinct, 1);
                    ms.push(
                        u32::try_from(m)
                            .map_err(|_| BuildError::TooLarge("a pair with 2^32 events or more"))?,
                    );
                }
            }
            if v == t {
                counts.loop_pairs += 1;
                counts.loop_rows += m;
            }
            distinct += 1;
        }
        counts.entries += widen(distinct);
        let targets = run[..distinct].iter().map(|x| x.target());
        out.lists.add_list(v, targets.clone());
        out.index.push(targets, &mut out.data)?;
    }
    counts.most = counts.most.max(u64::from(counts.entries > 0));
    counts.events = if events { widen(n) } else { counts.entries };
    // Only of a bucket in which a pair repeats.
    out.multiplicities = out
        .multiplicities
        .filter(|ms| !ms.is_empty())
        .map(|mut ms| {
            ms.resize(to_usize(counts.entries), 1);
            ms
        });
    out.counts = counts;
    // Freed before `held` shrinks to what the result keeps.
    drop((starts, ordered));
    // Each buffer from the pages holds whole pages.
    let rounding = held.memory().pages().rounding();
    let block = |bytes: usize| rounding.block(widen(bytes));
    let kept = block(out.data.capacity())
        + out
            .multiplicities
            .as_ref()
            .map_or(0, |m| block(m.capacity() * 4))
        + out
            .columns
            .iter()
            .map(|c| block(c.capacity() * 8))
            .sum::<u64>();
    let _ = held.try_resize(kept);
    out._held = held;
    Ok(out)
}

/// Finishes the buckets of round `round`, whose items are rows `base..` of `columns`
/// (`base` being the items before the round's first bucket, counted from the first
/// bucket the columns hold). Returns the buckets in order.
pub(super) fn finish_round<T: Item>(
    columns: &mut Resident<T>,
    held_from: u64,
    layout: &Layout,
    round: usize,
    how: Finish<'_>,
    memory: &Memory,
) -> Result<(Vec<BucketOut>, Reservation), BuildError> {
    let (first, end) = (layout.rounds[round], layout.rounds[round + 1]);
    // Every bucket's memory is reserved before any is finished, so that a refusal does
    // not depend on the schedule; each keeps what its result holds, and the round's
    // lists stay until its buckets are written.
    let lists_bytes = widen(end - first) * ROUND_ENTRY;
    let lists = memory.reserve(FINISHING, MemoryKind::Anonymous, lists_bytes)?;
    let (mut rooms, mut planned) = (Vec::<Option<Room>>::with_capacity(end - first), 0);
    for b in first..end {
        let items = layout.offsets[b + 1] - layout.offsets[b];
        let nodes = layout.starts[b + 1] - layout.starts[b];
        let mut index = ListWriter::new(memory, layout.starts[b])?;
        index.reserve(nodes, items)?;
        let bytes = finish_bytes(items, nodes.into(), layout.sizing.costs());
        planned += bytes;
        // Its other buffers: the round's lists and the index are reserved.
        let rest = bytes - ROUND_ENTRY - index_bytes(nodes.into(), items);
        let held = memory.reserve(FINISHING, MemoryKind::Anonymous, rest)?;
        rooms.push(Some((index, held)));
    }
    debug_assert_eq!(
        lists.bytes()
            + (rooms.iter().flatten())
                .map(|(index, held)| index.reserved_bytes() + held.bytes())
                .sum::<u64>(),
        planned,
        "a round reserves what its plan counts"
    );
    let rooms = Mutex::new(rooms);
    let offsets: Vec<u64> = layout.offsets[first..=end]
        .iter()
        .map(|o| o - held_from)
        .collect();
    let outs: Mutex<Vec<Option<Result<BucketOut, BuildError>>>> =
        Mutex::new((first..end).map(|_| None).collect());
    let pair = (&mut columns.targets, &mut columns.locals);
    pair.for_each_range_mut(&offsets, ONE, |i, (items, locals)| {
        let b = first + i;
        let nodes = usize_of(layout.starts[b + 1] - layout.starts[b]);
        let room = rooms.lock().unwrap_or_else(PoisonError::into_inner)[i]
            .take()
            .expect("one room per bucket");
        let out = finish_bucket(layout.starts[b], nodes, items, locals, how, room);
        outs.lock().unwrap_or_else(PoisonError::into_inner)[i] = Some(out);
    })?;
    let outs = outs
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|out| out.expect("every bucket was finished"))
        .collect::<Result<_, _>>()?;
    Ok((outs, lists))
}

/// The stored events of every entry, kept from the first bucket in which some pair
/// repeats: before it every entry has one, so a graph without repeated pairs writes
/// nothing. Coded as LEB128 in a scratch file.
pub(super) struct Multiplicities<W: Write> {
    ones: u64,
    out: Option<(BufWriter<W>, Reservation)>,
    memory: Memory,
}

/// Write buffer in front of the multiplicities file.
pub(super) const MULTIPLICITY_BUFFER: usize = 64 << 10;

impl<W: Write> Multiplicities<W> {
    pub(super) fn new(memory: &Memory) -> Self {
        Self {
            ones: 0,
            out: None,
            memory: memory.clone(),
        }
    }

    fn push<Sc: Scratch<Writer = W>>(
        &mut self,
        out: &BucketOut,
        scratch: &Sc,
    ) -> Result<(), BuildError> {
        if self.out.is_none() && out.multiplicities.is_some() {
            let buffer = u64::try_from(MULTIPLICITY_BUFFER).expect("64 KiB");
            let reservation =
                self.memory
                    .reserve("multiplicities buffer", MemoryKind::Anonymous, buffer)?;
            let file = scratch.create("multiplicities")?;
            let writer = BufWriter::with_capacity(MULTIPLICITY_BUFFER, file);
            self.out = Some((writer, reservation));
        }
        let Some((file, _)) = &mut self.out else {
            self.ones += out.counts.entries;
            return Ok(());
        };
        let mut code = [0_u8; leb128::MAX_BYTES];
        match &out.multiplicities {
            Some(ms) => {
                for &m in ms {
                    file.write_all(leb128::encode(u64::from(m), &mut code))?;
                }
            }
            None => {
                for _ in 0..out.counts.entries {
                    file.write_all(&[1])?;
                }
            }
        }
        Ok(())
    }

    /// The entries that come before the file, and the file; `None` when no pair
    /// repeats.
    pub(super) fn finish<Sc: Scratch<Writer = W>>(
        self,
        scratch: &Sc,
    ) -> io::Result<Option<(u64, Sc::Source)>> {
        let Some((file, _)) = self.out else {
            return Ok(None);
        };
        let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
        Ok(Some((self.ones, scratch.seal(file)?)))
    }
}

/// The multiplicities of [`Multiplicities::finish`] as a sequence: `ones` ones, then
/// the file. A read error ends it early and is kept in `error`.
pub(super) fn multiplicities<'a, R: ByteSource>(
    ones: u64,
    file: &'a R,
    memory: &Memory,
    error: &'a Mutex<Option<BuildError>>,
) -> Result<impl Iterator<Item = u64> + 'a, BuildError> {
    let mut reader = Chunked::new(file, memory)?;
    let coded = std::iter::from_fn(move || {
        let mut value = 0_u64;
        for shift in (0..35).step_by(7) {
            match reader.take(1) {
                Ok(Some(b)) => {
                    value |= u64::from(b[0] & 0x7f) << shift;
                    if b[0] & 0x80 == 0 {
                        return Some(value);
                    }
                }
                Ok(None) if shift == 0 => return None,
                Ok(None) => break,
                Err(e) => {
                    *error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                    return None;
                }
            }
        }
        *error.lock().unwrap_or_else(PoisonError::into_inner) = Some(BuildError::scratch_damaged(
            "the multiplicities file is damaged",
        ));
        None
    });
    Ok(std::iter::repeat_n(1, usize::try_from(ones).unwrap_or(usize::MAX)).chain(coded))
}

/// Where finished buckets go, in node order.
pub(super) struct Output<'w, K: ByteSink, W: Write> {
    pub(super) data: SectionWriter<'w, K>,
    pub(super) index: ListWriter,
    pub(super) multiplicities: Multiplicities<W>,
    pub(super) columns: Stored<W>,
    pub(super) counts: PairCounts,
    pub(super) lists: ListCounts,
}

impl<K: ByteSink, W: Write> Output<'_, K, W> {
    pub(super) fn take<Sc: Scratch<Writer = W>>(
        &mut self,
        out: BucketOut,
        scratch: &Sc,
    ) -> Result<(), BuildError> {
        self.multiplicities.push(&out, scratch)?;
        self.columns.push(&out.columns)?;
        self.counts.add(&out.counts);
        self.lists.add(out.lists);
        let data = &mut self.data;
        self.index
            .append(out.index, &out.data, |bytes| Ok(data.write(bytes)?))
    }
}
