// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The encoder for builds that do not hold the graph: the bytes [`encode`](super::encode)
//! writes, produced list by list in node order. The records go wherever the caller
//! writes them ([`append_record`]); the index keeps 12 bytes per node until the end
//! ([`IndexBuilder`]); the `.events` section is made from each entry's number of events
//! ([`encode_events`]).

use std::alloc::Allocator;
use std::cell::Cell;

use everygraph_core::{Held, Memory, MemoryError, MemoryKind, SegVec, index, usize_of, widen};

use super::ef::{self, EliasFano};
use super::encode::block_starts;
use super::index::AdjacencyIndex;
use super::stats::DegreeProfile;
use super::{EncodeError, svb};

const PURPOSE: &str = "adjacency index";

/// Magic of the `.events` section (`docs/spec/eg-adjacency.md` § 3.1).
pub(crate) const EVENTS_MAGIC: [u8; 8] = *b"EGADJEVT";
/// Version of the `.events` section.
pub(crate) const EVENTS_VERSION: u32 = 1;
/// Bytes of the header of the `.events` section.
pub(crate) const EVENTS_HEADER: usize = 32;

/// The most bytes the record of a list of `degree` entries takes: `⌈d/4⌉ + 4d`.
#[must_use]
pub fn record_bound(degree: u64) -> u64 {
    degree.div_ceil(4).saturating_add(degree.saturating_mul(4))
}

/// The bytes the record of `list`, the list of node `v`, takes: the length
/// [`encode`](super::encode) gives it, `⌈d/4⌉` control bytes and 1 to 4 bytes a word; 0
/// for an empty list. `None` if `list` is not strictly increasing.
#[must_use]
pub fn record_bytes(v: u32, list: &[u32]) -> Option<u64> {
    svb::record_len(v, list).ok().map(|len| len as u64)
}

/// Appends the record of the list of node `v` to `out` (`docs/spec/eg-adjacency.md`
/// § 1): the bytes [`encode`](super::encode) writes for it. Returns the list's length;
/// an empty list appends nothing. `out` grows as a `Vec` does, so a caller that keeps
/// within a budget gives it the capacity of [`record_bound`] first.
///
/// # Errors
///
/// [`EncodeError::NotIncreasing`] when the list is not strictly increasing (`out` is then
/// unchanged), and [`EncodeError::Offsets`] for a list of 2^32 entries or more.
pub fn append_record<I, A>(v: u32, list: I, out: &mut Vec<u8, A>) -> Result<u32, EncodeError>
where
    A: Allocator,
    I: IntoIterator<Item = u32>,
    I::IntoIter: ExactSizeIterator,
{
    let list = list.into_iter();
    let degree = u32::try_from(list.len())
        .map_err(|_| EncodeError::Offsets("a list has 2^32 entries or more"))?;
    svb::append_record(v, list, out).map_err(|_| EncodeError::NotIncreasing { node: v })?;
    Ok(degree)
}

/// The index of an adjacency whose records are written elsewhere, list by list, in node
/// order: it keeps each node's degree and the end of its record (12 bytes per node,
/// reserved when it is made) and writes the index bytes [`encode`](super::encode)
/// writes for the same lists.
#[derive(Debug)]
pub struct IndexBuilder {
    memory: Memory,
    nodes: u32,
    degrees: SegVec<u32>,
    /// The byte offset, in the data part, of the end of each node's record.
    record_ends: SegVec<u64>,
    entries: u64,
}

impl IndexBuilder {
    /// A builder for `nodes` lists.
    ///
    /// # Errors
    ///
    /// The degrees and record ends do not fit the budget or cannot be allocated.
    pub fn new(memory: &Memory, nodes: u32) -> Result<Self, MemoryError> {
        let n = usize::try_from(nodes).map_err(|_| MemoryError::AllocationFailed {
            purpose: PURPOSE,
            bytes: u64::MAX,
        })?;
        let mut degrees = SegVec::new(memory, PURPOSE);
        degrees.try_reserve(n)?;
        let mut record_ends = SegVec::new(memory, PURPOSE);
        record_ends.try_reserve(n)?;
        Ok(Self {
            memory: memory.clone(),
            nodes,
            degrees,
            record_ends,
            entries: 0,
        })
    }

    /// Records the next node's list: its length and the length of its record.
    ///
    /// # Errors
    ///
    /// [`EncodeError::Offsets`] for a node beyond the count given to
    /// [`new`](Self::new), or a record whose length cannot be that of its list
    /// (`docs/spec/eg-adjacency.md` § 5).
    pub fn push(&mut self, degree: u32, record_bytes: u64) -> Result<(), EncodeError> {
        let d = u64::from(degree);
        let possible = if d == 0 {
            record_bytes == 0
        } else {
            (d.div_ceil(4) + d..=record_bound(d)).contains(&record_bytes)
        };
        if !possible {
            return Err(EncodeError::Offsets(
                "a record length does not fit its degree",
            ));
        }
        if self.degrees.len() >= usize_of(self.nodes) {
            return Err(EncodeError::Offsets("more lists than nodes"));
        }
        let end = self
            .data_bytes()
            .checked_add(record_bytes)
            .ok_or(EncodeError::Offsets("the data part exceeds 2^64 bytes"))?;
        // Within the capacity `new` reserved: these pushes neither reserve nor allocate.
        if self.degrees.try_push(degree).is_err() || self.record_ends.try_push(end).is_err() {
            unreachable!("`new` reserved a place for each node");
        }
        self.entries += d;
        Ok(())
    }

    /// Bytes of the data part so far.
    #[must_use]
    pub fn data_bytes(&self) -> u64 {
        self.record_ends
            .len()
            .checked_sub(1)
            .map_or(0, |last| self.record_ends[last])
    }

    /// Entries so far.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// The degree counts of the lists pushed so far, for the `.stats` section
    /// (`docs/spec/eg-adjacency.md` § 3.3): one pass over the degrees held, called
    /// once every list is pushed.
    #[must_use]
    pub fn profile(&self) -> DegreeProfile {
        // `push` keeps the lists at most `nodes`.
        let nodes = u32::try_from(self.degrees.len()).unwrap_or(self.nodes);
        DegreeProfile::from_degrees(nodes, self.entries, |range| {
            range.map(|v| self.degrees[usize_of(v)])
        })
    }

    /// The index bytes, with flag bit 1 set when `events` (the adjacency has a
    /// `.events` section, [`encode_events`]), and the reservation that holds them. The
    /// index is built in memory: [`index_bytes_bound`] is reserved first, and what the
    /// bytes do not hold is given back at the end.
    ///
    /// # Errors
    ///
    /// [`EncodeError::Offsets`] when fewer lists than nodes were pushed,
    /// [`EncodeError::OutOfMemory`] when this target cannot hold the index (on a 32-bit
    /// target, a part whose bits a `usize` cannot count), and [`EncodeError::Budget`]
    /// when it does not fit the budget.
    pub fn finish(self, events: bool) -> Result<Held<Vec<u8>>, EncodeError> {
        let n = self.degrees.len();
        if n != usize_of(self.nodes) {
            return Err(EncodeError::Offsets("fewer lists than nodes"));
        }
        let (entries, data_bytes) = (self.entries, self.data_bytes());
        let bytes = index_room(u64::from(self.nodes), entries, data_bytes)?;
        let mut reservation = self
            .memory
            .reserve(PURPOSE, MemoryKind::Anonymous, bytes)
            .map_err(EncodeError::Budget)?;
        let oom = EncodeError::OutOfMemory { bytes };
        let ends = std::iter::once(0).chain(self.record_ends.iter().copied());
        let byte_offsets = EliasFano::from_values(n + 1, data_bytes, ends).ok_or(oom.clone())?;
        let mut sum = 0;
        let starts = std::iter::once(0).chain(self.degrees.iter().map(|&d| {
            sum += u64::from(d);
            sum
        }));
        let entry_offsets = EliasFano::from_values(n + 1, entries, starts).ok_or(oom)?;
        let blocks = block_starts(n, || self.degrees.iter().map(|&d| u64::from(d)));
        let index = AdjacencyIndex::from_parts(
            events,
            self.nodes,
            entries,
            data_bytes,
            blocks,
            byte_offsets,
            entry_offsets,
        );
        let out = index.write();
        drop(index);
        let _ = reservation.try_resize(widen(out.capacity()));
        Ok(Held::new(out, reservation))
    }
}

/// The most memory [`IndexBuilder::finish`] holds for `nodes` lists with `entries`
/// entries and `data_bytes` of records: both Elias–Fano sequences twice (built, then
/// written), their select samples (a `usize` each) and the block directory; `None` past
/// `u64`. A size: a target too small for the index gets it too, and `finish` refuses
/// there before it reserves.
///
/// The greedy block rule closes a block before a list that would take it past 2^16
/// entries, or at 2^16 nodes, so a block and the list after it hold more than 2^16
/// entries: there are at most `2 · entries / 2^16 + nodes / 2^16 + 1` blocks.
#[must_use]
pub fn index_bytes_bound(nodes: u64, entries: u64, data_bytes: u64) -> Option<u64> {
    let len = nodes.checked_add(1)?;
    let sequences = EliasFano::stored_bytes(len, data_bytes)?
        .checked_add(EliasFano::stored_bytes(len, entries)?)?;
    let samples = 2 * (len / 64 + 1) * widen(size_of::<usize>());
    let blocks = (2 * (entries >> 16) + (nodes >> 16) + 2).min(len);
    sequences
        .checked_mul(2)?
        .checked_add(samples + 32)?
        .checked_add(blocks.checked_mul(4 + 4 + 1)?)?
        .checked_add(widen(super::index::HEADER_BYTES) + 16)
}

/// [`index_bytes_bound`], or [`EncodeError::OutOfMemory`] when this target cannot hold
/// the index: on a 32-bit target, an Elias–Fano part whose bits a `usize` cannot count.
/// Asked before anything of the index is reserved.
pub(crate) fn index_room(nodes: u64, entries: u64, data_bytes: u64) -> Result<u64, EncodeError> {
    let bytes = index_bytes_bound(nodes, entries, data_bytes)
        .ok_or(EncodeError::OutOfMemory { bytes: u64::MAX })?;
    [data_bytes, entries]
        .into_iter()
        .all(|universe| ef::stored_words(nodes + 1, universe).is_some())
        .then_some(bytes)
        .ok_or(EncodeError::OutOfMemory { bytes })
}

/// Bytes of the `.events` section of an adjacency with `entries` entries and `events`
/// stored events, or `None` if they cannot be counted in a `u64`. A size: a target too
/// small for the section gets it too, and [`encode_events`] refuses there.
#[must_use]
pub fn events_section_bytes(entries: u64, events: u64) -> Option<u64> {
    EliasFano::stored_bytes(entries.checked_add(1)?, events)?.checked_add(widen(EVENTS_HEADER))
}

/// The `.events` section (`docs/spec/eg-adjacency.md` § 3.1) of an adjacency with
/// `entries` entries, from the number of stored events of each entry, in entry order;
/// they add up to `events`. Write it only when some entry has more than one event: a
/// section in which every entry has one is refused here, as readers refuse it.
///
/// The section is built in memory; [`events_section_bytes`] gives its size, twice of
/// which is held at the end.
///
/// # Errors
///
/// [`EncodeError::Offsets`] when `events` is not above `entries`, or `multiplicities` does
/// not yield `entries` values of at least 1 that add up to `events`;
/// [`EncodeError::OutOfMemory`] when the section cannot be allocated.
pub fn encode_events(
    entries: u64,
    events: u64,
    multiplicities: impl IntoIterator<Item = u64>,
) -> Result<Vec<u8>, EncodeError> {
    if events <= entries {
        return Err(EncodeError::Offsets(
            "a .events section needs more events than entries",
        ));
    }
    let bytes = events_section_bytes(entries, events)
        .ok_or(EncodeError::OutOfMemory { bytes: u64::MAX })?;
    let oom = EncodeError::OutOfMemory { bytes };
    let len = usize::try_from(entries)
        .ok()
        .and_then(|e| e.checked_add(1))
        .ok_or(oom.clone())?;
    let (count, sum, valid) = (Cell::new(0_u64), Cell::new(0_u64), Cell::new(true));
    let mut multiplicities = multiplicities.into_iter();
    let offsets = multiplicities.by_ref().map(|m| {
        count.set(count.get() + 1);
        let next = sum.get().checked_add(m).filter(|&s| m >= 1 && s <= events);
        valid.set(valid.get() && next.is_some());
        sum.set(next.unwrap_or(events));
        sum.get()
    });
    // Padded with `events`, so that a short iterator still makes a whole sequence
    // (and is refused below).
    let values = std::iter::once(0)
        .chain(offsets)
        .chain(std::iter::repeat(events));
    let sequence = EliasFano::unsampled(len, events, values).ok_or(oom.clone())?;
    let more = multiplicities.next().is_some();
    if more || !valid.get() || count.get() != entries || sum.get() != events {
        return Err(EncodeError::Offsets(
            "the multiplicities are not `entries` values of at least 1 adding up to `events`",
        ));
    }
    let mut out = Vec::new();
    // `unsampled` built the sequence, so the bits of each part count in a `usize`: on a
    // 32-bit target each part has fewer than 2^26 words, and the section at most
    // 2^30 + 16 bytes.
    out.try_reserve_exact(index(bytes)).map_err(|_| oom)?;
    out.extend_from_slice(&EVENTS_MAGIC);
    out.extend_from_slice(&EVENTS_VERSION.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&events.to_le_bytes());
    sequence.write(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{EncodeError, index_bytes_bound, index_room};

    /// An index with a part whose bits a `usize` cannot count is refused, with its size,
    /// before anything is reserved: a high part of 2^32 + 64 bits, of the byte offsets
    /// and of the entry offsets, and a low part of 2^32 bits. At the boundary, a high part
    /// of 2^32 - 64 bits (`nodes + 1` values and `data_bytes`) is accepted and one more
    /// bit is refused. Each fits a 64-bit target, and a small index fits both. Nothing is
    /// allocated.
    #[test]
    fn an_index_this_target_cannot_count_is_refused() {
        let past = cfg!(target_pointer_width = "32");
        let shapes = [
            ((1_u64 << 31) - 1, 0, (1_u64 << 31) + 64, past),
            ((1 << 31) - 1, (1 << 31) + 64, 0, past),
            ((1 << 27) - 1, 0, 1 << 59, past),
            ((1 << 31) - 1, 0, (1 << 31) - 64, false),
            ((1 << 31) - 1, 0, (1 << 31) - 63, past),
            (1 << 20, 1 << 24, 1 << 26, false),
        ];
        for (nodes, entries, data_bytes, refused) in shapes {
            let bytes = index_bytes_bound(nodes, entries, data_bytes).unwrap();
            let expected = if refused {
                Err(EncodeError::OutOfMemory { bytes })
            } else {
                Ok(bytes)
            };
            assert_eq!(index_room(nodes, entries, data_bytes), expected, "{nodes}");
        }
    }
}
