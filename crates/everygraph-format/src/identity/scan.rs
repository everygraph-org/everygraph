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
use super::{GROUP, GROUPS_PER_TASK, MAX_READ, PURPOSE};
use crate::adjacency::{AdjacencyIndex, Decoder, InLists, InListsCounter, ListCounts, SLACK};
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

    /// Bytes `range` of the section, borrowed or read into `buf` (reserved in `held`).
    pub(crate) fn get<'b, A: Allocator>(
        &self,
        start: u64,
        end: u64,
        buf: &'b mut Vec<u8, A>,
        held: &mut Reservation,
    ) -> Result<&'b [u8], Stop>
    where
        'f: 'b,
    {
        if let Some(all) = self.mapped {
            return Ok(&all[small(start)..small(end)]);
        }
        lengthen(buf, small(end - start), held)?;
        self.source
            .read_at(self.offset + start, buf)
            .map_err(Stop::Read)?;
        Ok(buf)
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
    bytes.get(0, bytes.len, &mut buf, held)?;
    Ok(Cow::Owned(buf))
}

/// Makes `buf` `len` long, `held` (its own reservation) covering its capacity in whole
/// pages. A buffer that grows gets exactly `len`, in a new block made after the old one
/// is freed: every caller overwrites the whole buffer, so nothing is copied, and the two
/// blocks are never held together. A doubled capacity would be memory no reservation
/// holds, as large as the longest list (a hub's).
fn lengthen<T: Copy + Default, A: Allocator>(
    buf: &mut Vec<T, A>,
    len: usize,
    held: &mut Reservation,
) -> Result<(), Stop> {
    if len > buf.capacity() {
        let new = len as u64 * size_of::<T>() as u64;
        if new > MAX_READ {
            return Err(Stop::TooLarge(new));
        }
        let rounding = held.memory().pages().rounding();
        held.try_resize(held.bytes().max(rounding.block(new)))
            .map_err(Stop::Budget)?;
        buf.clear();
        buf.shrink_to_fit();
        buf.reserve_exact(len);
    }
    buf.resize(len, T::default());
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
    let decoder = Decoder::best();
    let per_task = par::map_ranges(starts.len() - 1, GROUPS_PER_TASK, |groups| {
        // From the budget's pages: a buffer as long as a hub's list goes back to the
        // system when the task ends, not to its thread's heap.
        // The reservations first: each is released after the buffer it covers is freed.
        let mut piece_held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
        let mut list_held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
        let pages = memory.pages().allocator();
        let (mut piece, mut list) = (Vec::new_in(pages), Vec::new_in(pages));
        let mut found = Scan::default();
        for g in groups {
            let group: Range<u32> = starts[g]..starts[g + 1];
            let mut leaf = digest.then(|| Leaf::new(counts.are_hashed()));
            let first = index.entry_offset(NodeId::new(group.start)).get();
            let mut next_count = counts.from(group.start, first)?;
            // A group holds about GROUP entries but for one long list, as a block of
            // the encoding does: its records are read at once.
            let range = index.data_range(group.clone());
            let bytes = data.get(range.start, range.end, &mut piece, &mut piece_held)?;
            for v in group {
                let d = index.degree(NodeId::new(v));
                if let Some(leaf) = &mut leaf {
                    leaf.degree(d);
                }
                if d == 0 {
                    continue;
                }
                // Room for the SIMD decoders' last group (the codec's `Batch` keeps it).
                let room = usize::try_from(d).map_or(usize::MAX, |d| d.saturating_add(SLACK));
                if list.len() < room {
                    lengthen(&mut list, room, &mut list_held)?;
                }
                let record = index.record_range(NodeId::new(v));
                let corrupt = || Stop::Bad(v, "its record does not decode");
                let rec = &bytes[small(record.start - range.start)..];
                let used = decoder
                    .list(rec, v, small(u64::from(d)), small(u64::from(d)), &mut list)
                    .map_err(|_| corrupt())?;
                if used as u64 != record.end - record.start {
                    return Err(corrupt());
                }
                let mut previous = None;
                for &t in &list[..small(u64::from(d))] {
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
                    found
                        .lists
                        .add_list(v, list[..small(u64::from(d))].iter().copied());
                }
            }
            if let Some(leaf) = leaf {
                found.leaves.push(leaf.finish());
            }
        }
        Ok(found)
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
    let mut counter = InListsCounter::new(memory, index.nodes()).map_err(|e| match e {
        MemoryError::Budget(b) => Stop::Budget(b),
        _ => Stop::TooLarge(8 * u64::from(index.nodes())),
    })?;
    // The reservations first: each is released after the buffer it covers is freed.
    let mut piece_held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    let mut list_held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    let pages = memory.pages().allocator();
    let (mut piece, mut list) = (Vec::new_in(pages), Vec::new_in(pages));
    let decoder = Decoder::best();
    let starts = group_starts(index);
    for group in starts.windows(2) {
        let range = index.data_range(group[0]..group[1]);
        let bytes = data.get(range.start, range.end, &mut piece, &mut piece_held)?;
        for v in group[0]..group[1] {
            let d = small(u64::from(index.degree(NodeId::new(v))));
            if d == 0 {
                continue;
            }
            if list.len() < d + SLACK {
                lengthen(&mut list, d + SLACK, &mut list_held)?;
            }
            let record = index.record_range(NodeId::new(v));
            decoder
                .list(
                    &bytes[small(record.start - range.start)..],
                    v,
                    d,
                    d,
                    &mut list,
                )
                .map_err(|_| Stop::Bad(v, "its record does not decode"))?;
            for &t in &list[..d] {
                // The data part is read again: a source that changed since the scan must
                // not reach the counter with a target outside it.
                if t >= index.nodes() {
                    return Err(Stop::Bad(v, "a neighbour is not below the number of nodes"));
                }
                counter.add(v, t);
            }
        }
    }
    Ok(counter.finish())
}
