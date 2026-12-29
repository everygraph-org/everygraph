// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pass over the lists of an adjacency that checks them, hashes their groups and
//! counts them.

use std::alloc::Allocator;
use std::borrow::Cow;
use std::ops::Range;

use everygraph_core::rng::mix64;
use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryError, MemoryKind, NodeId, ReadError,
    Reservation, par,
};

use super::counts::Counts;
use super::hash::Leaf;
use super::{DECODED, GROUP, GROUPS_PER_TASK, LISTS, MAX_READ, PURPOSE};
use crate::adjacency::{
    Adjacency, AdjacencyIndex, Batch, DecodeError, InLists, InListsCounter, ListCounts,
};
use crate::container::Entry;
use crate::container::layout::small;

/// What one pass over the lists of an adjacency found.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scan {
    /// The counts of the lists for the `.stats` section.
    pub(crate) lists: ListCounts,
    /// The rows of the pairs: the sum of the multiplicities of the entries, modulo 2^64.
    pub(crate) rows: u64,
    /// The sum of `pair(v, t)` times its multiplicity over every entry `t` of the list
    /// of `v`.
    pub(crate) forward: u64,
    /// The sum of `pair(t, v)` over the same entries.
    pub(crate) backward: u64,
    /// The hash of each group, in order, when asked for.
    pub(crate) leaves: Vec<[u8; 32]>,
}

impl Scan {
    fn add(&mut self, other: Self) {
        self.lists.add(other.lists);
        self.rows = self.rows.wrapping_add(other.rows);
        self.forward = self.forward.wrapping_add(other.forward);
        self.backward = self.backward.wrapping_add(other.backward);
        self.leaves.extend(other.leaves);
    }
}

/// What a pass over the lists computes besides its checks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pass {
    /// The hash of each group (the graph identity's leaves).
    pub(crate) digest: bool,
    /// The counts of the lists and the sums of pair hashes of [`Scan`] (`verify`'s
    /// `.stats`, symmetry and transposition checks).
    pub(crate) sums: bool,
}

/// A 64-bit hash of the ordered pair `(u, v)`: the finalizer of `SplitMix64`, a
/// bijection, so two different pairs never share a hash. Damage makes the sums of
/// [`Scan`] of two different sets of pairs equal only by a 2^-64 accident; a file
/// crafted to make them collide can, which the section hashes do not prevent either.
fn pair(u: u32, v: u32) -> u64 {
    mix64((u64::from(u) << 32) | u64::from(v))
}

/// Why a scan stopped.
pub(crate) enum Stop {
    /// A list is wrong: at this node, this.
    Bad(u32, &'static str),
    /// The multiplicities of the pairs are wrong: at this node, this.
    BadCounts(u32, &'static str),
    /// A buffer does not fit in the memory budget.
    Budget(InsufficientBudget),
    /// A buffer of this many bytes would pass the limit on a single allocation.
    TooLarge(u64),
    /// The source failed.
    Read(ReadError),
}

impl From<MemoryError> for Stop {
    fn from(e: MemoryError) -> Self {
        match e {
            MemoryError::Budget(refused) => Self::Budget(refused),
            MemoryError::AllocationFailed { bytes, .. } => Self::TooLarge(bytes),
            _ => Self::TooLarge(u64::MAX),
        }
    }
}

/// The bytes of one section: borrowed when the source is in memory or mapped, read in
/// pieces otherwise.
pub(crate) struct Bytes<'f, S> {
    source: &'f S,
    pub(crate) mapped: Option<&'f [u8]>,
    offset: u64,
    pub(crate) len: u64,
}

impl<'f, S: ByteSource> Bytes<'f, S> {
    pub(crate) fn of(source: &'f S, entry: &Entry) -> Self {
        Self {
            source,
            mapped: source.slice(entry.offset..entry.offset.saturating_add(entry.len)),
            offset: entry.offset,
            len: entry.len,
        }
    }

    /// The bytes `ranges` of the section, borrowed or read into `buf`, one after the other
    /// (reserved in `held`).
    fn get<'b, A: Allocator>(
        &self,
        ranges: &[Range<u64>; 2],
        buf: &'b mut Vec<u8, A>,
        held: &mut Reservation,
    ) -> Result<[&'b [u8]; 2], Stop>
    where
        'f: 'b,
    {
        if let Some(all) = self.mapped {
            return Ok(ranges
                .each_ref()
                .map(|r| &all[small(r.start)..small(r.end)]));
        }
        let [first, second] = ranges.each_ref().map(|r| r.end - r.start);
        lengthen(buf, first + second, held)?;
        let (a, b) = buf.split_at_mut(small(first));
        for (range, out) in ranges.iter().zip([&mut *a, &mut *b]) {
            self.source
                .read_at(self.offset + range.start, out)
                .map_err(Stop::Read)?;
        }
        Ok([a, b])
    }
}

/// The bytes of the section `entry`, whole, borrowed or read into a buffer reserved in
/// `held`.
pub(crate) fn whole<'f, S: ByteSource>(
    source: &'f S,
    entry: &Entry,
    held: &mut Reservation,
) -> Result<Cow<'f, [u8]>, Stop> {
    let bytes = Bytes::of(source, entry);
    if let Some(all) = bytes.mapped {
        return Ok(Cow::Borrowed(all));
    }
    let mut buf = Vec::new();
    bytes.get(&[0..bytes.len, bytes.len..bytes.len], &mut buf, held)?;
    Ok(Cow::Owned(buf))
}

/// Makes `buf` `len` long, `held` (its own reservation) covering its capacity in whole
/// pages. A buffer that grows gets exactly `len`, in a new block made after the old one
/// is freed: every caller overwrites the whole buffer, so nothing is copied, and the two
/// blocks are never held together. A doubled capacity would be memory no reservation
/// holds, as large as the longest list (a hub's). A length above [`MAX_READ`], which the target
/// may not address, is refused.
fn lengthen<T: Copy + Default, A: Allocator>(
    buf: &mut Vec<T, A>,
    len: u64,
    held: &mut Reservation,
) -> Result<(), Stop> {
    if len > buf.capacity() as u64 {
        let new = len * size_of::<T>() as u64;
        if new > MAX_READ {
            return Err(Stop::TooLarge(new));
        }
        let rounding = held.memory().pages().rounding();
        held.try_resize(held.bytes().max(rounding.block(new)))
            .map_err(Stop::Budget)?;
        buf.clear();
        buf.shrink_to_fit();
        buf.reserve_exact(small(len));
    }
    buf.resize(small(len), T::default());
    Ok(())
}

/// Reads the lists of an adjacency, a group at a time.
///
/// Its buffers are from the budget's pages: one as long as a hub's list goes back to the system
/// when the reader is dropped, not to the heap of its thread. Each comes before its reservation,
/// so that it is freed first.
struct Lists<'a, S> {
    index: &'a AdjacencyIndex,
    data: &'a Bytes<'a, S>,
    piece: Vec<u8, &'static (dyn Allocator + Sync)>,
    piece_held: Reservation,
    batch: Batch,
    batch_held: Reservation,
}

impl<'a, S: ByteSource> Lists<'a, S> {
    fn new(index: &'a AdjacencyIndex, data: &'a Bytes<'a, S>, memory: &Memory) -> Self {
        let empty = || Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
        Self {
            index,
            data,
            piece: Vec::new_in(memory.pages().allocator()),
            piece_held: empty(),
            batch: Batch::new_in(memory.pages()),
            batch_held: empty(),
        }
    }

    /// Calls `f(v, list)` for each node `v` of `group`. The records of a group are read at once:
    /// it holds about [`GROUP`] entries but for one long list.
    fn each(
        &mut self,
        group: Range<u32>,
        mut f: impl FnMut(u32, &[u32]) -> Result<(), Stop>,
    ) -> Result<(), Stop> {
        let ranges = self.index.data_ranges(group.clone());
        let bytes = (self.data).get(&ranges, &mut self.piece, &mut self.piece_held)?;
        let lists = Adjacency::window(self.index, group.clone(), bytes).expect("their bytes");
        let (batch, held) = (&mut self.batch, &mut self.batch_held);
        let part = |v: u32| v..group.end.min(v.saturating_add(LISTS));
        room(
            batch,
            lists.room_for(group.start, usize::MAX, DECODED),
            part(group.start).len(),
            held,
        )?;
        let mut v = group.start;
        while v < group.end {
            let part = part(v);
            room(batch, lists.room_for(v, usize::MAX, DECODED), 0, held)?;
            v = lists
                .decode_nodes(part, DECODED, batch)
                .map_err(|e| match e {
                    DecodeError::Corrupt { first, .. } => {
                        Stop::Bad(first, "its list does not decode")
                    }
                    DecodeError::Damaged { section } => Stop::Read(ReadError::Damaged { section }),
                })?;
            batch
                .iter()
                .try_for_each(|list| f(list.node.get(), list.targets))?;
        }
        Ok(())
    }
}

/// Makes room in `batch` for `entries` entries and `lists` lists, `held` (its own reservation)
/// covering it, as [`lengthen`] does.
fn room(
    batch: &mut Batch,
    entries: usize,
    lists: usize,
    held: &mut Reservation,
) -> Result<(), Stop> {
    let had = batch.capacity();
    if entries > had.0 || lists > had.1 {
        let (entries, lists) = (entries.max(had.0), lists.max(had.1));
        let pages = held.memory().pages();
        let bytes = Batch::held_for(entries as u64, lists, pages.rounding());
        if bytes > MAX_READ {
            return Err(Stop::TooLarge(bytes));
        }
        held.try_resize(held.bytes().max(bytes))
            .map_err(Stop::Budget)?;
        *batch = Batch::new_in(pages);
        batch.reserve(entries, lists);
    }
    Ok(())
}

/// The groups of the lists of `index` (module docs), as the node each starts at, then
/// the node count.
pub(super) fn group_starts(index: &AdjacencyIndex) -> Vec<u32> {
    let nodes = index.nodes();
    let entry = |v: u32| index.entry_offset(NodeId::new(v)).get();
    // The first node at or after `from` whose list starts at entry `at` or later.
    let first_from = |from: u32, at: u64| {
        let (mut lo, mut hi) = (from, nodes);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if entry(mid) < at {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let mut starts = vec![0];
    let mut v = 0;
    while v < nodes {
        let run = entry(v) / u64::from(GROUP);
        let next_multiple = (v / GROUP + 1).saturating_mul(GROUP).min(nodes);
        let next_run = first_from(v + 1, (run + 1) * u64::from(GROUP));
        v = next_multiple.min(next_run);
        starts.push(v);
    }
    starts
}

/// Decodes every list of an adjacency, in parallel by groups, and checks it: every
/// neighbour below the node count, every list strictly increasing, the counts whole.
/// With `digest`, hashes each group too.
pub(crate) fn scan<S: ByteSource + Sync>(
    index: &AdjacencyIndex,
    data: &Bytes<'_, S>,
    counts: &Counts<'_, S>,
    memory: &Memory,
    Pass { digest, sums }: Pass,
) -> Result<(Scan, Reservation), Stop> {
    let nodes = index.nodes();
    // The group starts, and the leaves once: at most a group per GROUP nodes and per
    // GROUP entries, and one more.
    let groups = u64::from(nodes / GROUP) + index.entries() / u64::from(GROUP) + 2;
    let mut held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    held.try_grow(groups * (4 + if digest { 32 } else { 0 }))
        .map_err(Stop::Budget)?;
    let starts = group_starts(index);
    let per_task = par::map_ranges(starts.len() - 1, GROUPS_PER_TASK, |groups| {
        let mut lists = Lists::new(index, data, memory);
        let mut found = Scan::default();
        for g in groups {
            let group: Range<u32> = starts[g]..starts[g + 1];
            let mut leaf = digest.then(|| Leaf::new(counts.are_hashed()));
            let first = index.entry_offset(NodeId::new(group.start)).get();
            let mut next_count = counts.from(group.start, first)?;
            lists.each(group, |v, list| {
                if let Some(leaf) = &mut leaf {
                    leaf.degree(u32::try_from(list.len()).expect("a degree"));
                }
                let mut previous = None;
                for &t in list {
                    if t >= nodes {
                        return Err(Stop::Bad(v, "a neighbour is not below the number of nodes"));
                    }
                    if previous.is_some_and(|p| t <= p) {
                        return Err(Stop::Bad(v, "its list is not strictly increasing"));
                    }
                    previous = Some(t);
                    let m = next_count(v)?;
                    found.rows = found.rows.wrapping_add(m);
                    if let Some(leaf) = &mut leaf {
                        leaf.entry(t, m);
                    }
                    if sums {
                        found.forward = found.forward.wrapping_add(pair(v, t).wrapping_mul(m));
                        found.backward = found.backward.wrapping_add(pair(t, v).wrapping_mul(m));
                    }
                }
                if sums {
                    found.lists.add_list(v, list.iter().copied());
                }
                Ok(())
            })?;
            if let Some(leaf) = leaf {
                found.leaves.push(leaf.finish());
            }
        }
        Ok::<_, Stop>(found)
    });
    let mut all = Scan {
        leaves: Vec::with_capacity(if digest { starts.len() - 1 } else { 0 }),
        ..Scan::default()
    };
    for task in per_task {
        all.add(task?);
    }
    Ok((all, held))
}

/// The size of the in-lists of an adjacency ([`InListsCounter`]): its lists decoded
/// in node order, on one thread, since each in-list grows in that order.
pub(crate) fn in_lists<S: ByteSource>(
    index: &AdjacencyIndex,
    data: &Bytes<'_, S>,
    memory: &Memory,
) -> Result<InLists, Stop> {
    let mut counter = InListsCounter::new(memory, index.nodes())?;
    let mut lists = Lists::new(index, data, memory);
    for group in group_starts(index).windows(2) {
        lists.each(group[0]..group[1], |v, list| {
            // The data part is read again: a source that changed since the scan must not reach
            // the counter with a target outside it, nor twice with a pair.
            if list.last().is_some_and(|&t| t >= index.nodes()) || !list.is_sorted_by(|a, b| a < b)
            {
                return Err(Stop::Bad(v, "its list is not one that the scan found"));
            }
            list.iter().for_each(|&t| counter.add(v, t));
            Ok(())
        })?;
    }
    Ok(counter.finish())
}
