// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the distinct-key pass spills, and how the phases read it back: the runs, their
//! records and the sample.

use std::io::Write;

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{ByteSource, Rounding, usize_of, widen};

use super::phases::Splitter;
use crate::ids::hash::{FINE, KeyHash, index};
use crate::ids::kind::MAX_KEY_BYTES;
use crate::ids::scratch::{Buf, Spill};
use crate::ids::{DictionaryError, IdOrder};

/// The index of no run: what the first run of a worker names as the run before it.
pub(super) const NO_RUN: u64 = u64::MAX;

/// What a worker spilled: its runs in one scratch file, their sampled records in
/// another. A pass makes two files a worker, however many keys it reads and however
/// often a table is spilled: the system holds memory for every file, which no ledger
/// counts.
pub(super) struct Spilled<W: Write> {
    pub(super) runs: Spill<W>,
    /// Where the index of the last run starts.
    pub(super) last: u64,
    /// The sampled records of each run: how many there are depends on how duplicate
    /// keys spread over runs, so they are not held in memory.
    pub(super) sample: Spill<W>,
}

/// The runs one worker spilled, one after the other in one scratch file. A run is its
/// records grouped by fine partition, then its index: `FINE + 1` `u64` offsets in the
/// file, where each partition starts and the last one ends, and the offset of the index
/// of the run before it ([`NO_RUN`] in the first). The indexes are kept in the scratch,
/// not in memory: what is held of the runs does not grow with them.
pub(super) struct Runs<S> {
    pub(super) source: S,
    /// Where the index of the last run starts.
    pub(super) last: u64,
}

impl<S: ByteSource> Runs<S> {
    /// Calls `f` with where fine partitions `a..b` are in each run, from the last run to
    /// the first: the offset and the length.
    pub(super) fn for_each_span(
        &self,
        a: usize,
        b: usize,
        mut f: impl FnMut(u64, u64) -> Result<(), DictionaryError>,
    ) -> Result<(), DictionaryError> {
        let mut index_at = self.last;
        while index_at != NO_RUN {
            let entry = |i: usize| -> Result<u64, DictionaryError> {
                let mut bytes = [0_u8; 8];
                self.source
                    .read_at(index_at + widen(i) * 8, &mut bytes)
                    .map_err(DictionaryError::ScratchRead)?;
                Ok(u64::from_le_bytes(bytes))
            };
            let (first, last, before) = (entry(a)?, entry(b)?, entry(FINE + 1)?);
            if last < first || last > index_at || (before != NO_RUN && before >= index_at) {
                return Err(DictionaryError::Corrupt("run index"));
            }
            f(first, last - first)?;
            index_at = before;
        }
        Ok(())
    }
}

/// Keys whose hash has its low `SAMPLE_BITS` bits zero, with their first position.
pub(super) struct Sample {
    pub(super) items: Buf<(KeyHash, u64, usize, usize)>,
    pub(super) arena: Buf<u8>,
}

impl Sample {
    fn key(&self, item: &(KeyHash, u64, usize, usize)) -> &[u8] {
        &self.arena[item.2..item.2 + item.3]
    }

    /// Sorts the items by the order value: the key, or the position then the key.
    pub(super) fn sort(&mut self, order: IdOrder) {
        let arena = &self.arena;
        let key = |item: &(KeyHash, u64, usize, usize)| &arena[item.2..item.2 + item.3];
        match order {
            IdOrder::SortedKey => self.items.sort_unstable_by(|a, b| key(a).cmp(key(b))),
            _ => self
                .items
                .sort_unstable_by(|a, b| (a.1, key(a)).cmp(&(b.1, key(b)))),
        }
    }

    /// `buckets - 1` order values that cut the sample, sorted, into `buckets` equal
    /// ranges.
    pub(super) fn splitters(&self, buckets: usize) -> Vec<Splitter<'_>> {
        let mut out: Vec<Splitter<'_>> = (1..buckets)
            .map(|b| {
                let item = &self.items[b * self.items.len() / buckets];
                Splitter {
                    pos: item.1,
                    key: self.key(item),
                }
            })
            .collect();
        out.dedup_by(|b, a| a.pos == b.pos && a.key == b.key);
        out
    }
}

/// Bytes a sample of `items` entries and `arena` key bytes holds, its two blocks as
/// `rounding` counts them.
pub(super) fn sample_bytes(items: u64, arena: u64, rounding: Rounding) -> u64 {
    rounding.block(items * widen(size_of::<(KeyHash, u64, usize, usize)>())) + rounding.block(arena)
}

/// Calls `f` with the hash, position and key of every record of `source` in
/// `start..start + len`, read through `window` (records of a run or of its sample).
pub(super) fn for_each_record(
    source: &dyn ByteSource,
    start: u64,
    len: u64,
    fixed: Option<usize>,
    window: &mut [u8],
    mut f: impl FnMut(KeyHash, u64, &[u8]) -> Result<(), DictionaryError>,
) -> Result<(), DictionaryError> {
    let truncated = || DictionaryError::Corrupt("truncated run");
    let end = start + len;
    let mut next = start;
    let mut have = 0_usize;
    let head = 24 + if fixed.is_none() { 4 } else { 0 };
    loop {
        let take = index((end - next).min(widen(window.len() - have)));
        source
            .read_at(next, &mut window[have..have + take])
            .map_err(DictionaryError::ScratchRead)?;
        next += widen(take);
        have += take;
        let mut at = 0;
        while have - at >= head {
            let r = &window[at..have];
            let key_len = fixed.unwrap_or_else(|| usize_of(u32_at(r, 24)));
            if key_len > MAX_KEY_BYTES {
                return Err(truncated());
            }
            if r.len() < head + key_len {
                break;
            }
            let hash = KeyHash {
                hi: u64_at(r, 0),
                lo: u64_at(r, 8),
            };
            f(hash, u64_at(r, 16), &r[head..head + key_len])?;
            at += head + key_len;
        }
        window.copy_within(at..have, 0);
        have -= at;
        if next == end {
            return if have == 0 { Ok(()) } else { Err(truncated()) };
        }
    }
}
