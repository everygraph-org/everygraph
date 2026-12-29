// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The optional sorted index for prefix and range search: keys in sorted order,
//! front-coded in blocks of 16 (each key after a block's first is stored as the length
//! of the prefix it shares with the one before and the rest), with the id of each key.
//! Built from the key store on first use; held in memory.

use everygraph_core::{ByteSource, MemoryAccountant, NodeId, usize_of, widen};

use super::DictionaryError;
use super::dict::Dictionary;
use super::hash::index;
use super::scratch::Reservation;

const BLOCK: usize = 16;

/// A front-coded sorted index of the keys of a dictionary.
pub(crate) struct PrefixIndex<'a> {
    data: Vec<u8>,
    /// Offset in `data` of each block.
    blocks: Vec<u64>,
    /// Id of each key, in sorted order.
    ids: Vec<u32>,
    _memory: Reservation<'a>,
}

impl std::fmt::Debug for PrefixIndex<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrefixIndex")
            .field("keys", &self.ids.len())
            .finish_non_exhaustive()
    }
}

fn put_var(out: &mut Vec<u8>, mut x: u64) {
    while x >= 0x80 {
        out.push(u8::try_from(x & 0x7F).expect("masked") | 0x80);
        x >>= 7;
    }
    out.push(u8::try_from(x).expect("below 0x80"));
}

fn get_var(data: &[u8], at: &mut usize) -> usize {
    let mut x = 0_u64;
    let mut shift = 0;
    loop {
        let b = data[*at];
        *at += 1;
        x |= u64::from(b & 0x7F) << shift;
        if b < 0x80 {
            return index(x);
        }
        shift += 7;
    }
}

/// A piece of the front-coded form.
enum Piece<'k> {
    Var(u64),
    Bytes(&'k [u8]),
}

fn var_len(x: u64) -> usize {
    usize_of(x.max(1).ilog2() / 7 + 1)
}

/// Front-codes `keys` (sorted) in blocks of [`BLOCK`]: calls `put(starts_a_block, piece)`
/// for each piece in order, and returns the length of the encoding.
fn front_code<'k>(
    keys: impl Iterator<Item = &'k [u8]>,
    mut put: impl FnMut(bool, Piece<'k>),
) -> usize {
    let mut len = 0;
    let mut prev: &[u8] = &[];
    for (r, key) in keys.enumerate() {
        let shared = if r % BLOCK == 0 {
            put(true, Piece::Var(widen(key.len())));
            len += var_len(widen(key.len()));
            0
        } else {
            let shared = key.iter().zip(prev).take_while(|(a, b)| a == b).count();
            put(false, Piece::Var(widen(shared)));
            put(false, Piece::Var(widen(key.len() - shared)));
            len += var_len(widen(shared)) + var_len(widen(key.len() - shared));
            shared
        };
        put(false, Piece::Bytes(&key[shared..]));
        len += key.len() - shared;
        prev = key;
    }
    len
}

impl<'a> PrefixIndex<'a> {
    pub(crate) fn build<S: ByteSource>(
        dict: &Dictionary<'_, S>,
        accountant: &'a dyn MemoryAccountant,
    ) -> Result<Self, DictionaryError> {
        let n = dict.len();
        // The index is built in memory, in single arrays: its ids and spans (16 bytes per
        // key) and the keys must each fit one segment (ADR 0002). Only 32-bit targets have
        // a limit a dictionary can reach: 1 GiB, about 67 M keys.
        let limit = everygraph_core::MAX_SEGMENT_BYTES;
        let too_large = || {
            DictionaryError::Unsupported(
                "on this platform the prefix index holds at most 1 GiB of keys and 67 million keys",
            )
        };
        let spans_bytes = u64::from(n) * 16;
        let key_bytes = dict.key_bytes();
        if spans_bytes > limit || key_bytes > limit {
            return Err(too_large());
        }
        // Everything is reserved before it is allocated, each block in its pages: the spans
        // and the keys, then what stays.
        let rounding = accountant.pages().rounding();
        let mut memory = Reservation::new(
            accountant,
            "id dictionary prefix index",
            rounding.block(spans_bytes) + rounding.block(key_bytes),
        )?;
        let mut arena: Vec<u8> = Vec::with_capacity(index(key_bytes));
        let mut spans: Vec<(u64, u32, u32)> = Vec::with_capacity(index(u64::from(n)));
        for id in 0..n {
            let (source, at, len) = dict.key_place(id)?;
            let start = arena.len();
            if len > arena.capacity() - start {
                return Err(DictionaryError::Corrupt(
                    "the keys are longer than their sections",
                ));
            }
            arena.resize(start + len, 0);
            source.read_at(at, &mut arena[start..])?;
            spans.push((widen(start), u32::try_from(len).expect("short key"), id));
        }
        let k = |s: &(u64, u32, u32)| &arena[index(s.0)..index(s.0) + index(u64::from(s.1))];
        spans.sort_unstable_by(|a, b| k(a).cmp(k(b)));
        // What stays: the front-coded data, the block offsets, the ids.
        let data_len = front_code(spans.iter().map(k), |_, _| {});
        let block_count = spans.len().div_ceil(BLOCK);
        let kept = [data_len, block_count * 8, spans.len() * 4].map(|b| rounding.block(widen(b)));
        let kept = kept.iter().sum();
        memory.grow(kept)?;
        let mut data = Vec::with_capacity(data_len);
        let mut blocks = Vec::with_capacity(block_count);
        front_code(spans.iter().map(k), |head, piece| {
            if head {
                blocks.push(widen(data.len()));
            }
            match piece {
                Piece::Var(x) => put_var(&mut data, x),
                Piece::Bytes(b) => data.extend_from_slice(b),
            }
        });
        let ids: Vec<u32> = spans.iter().map(|s| s.2).collect();
        drop(spans);
        drop(arena);
        memory.shrink_to(kept);
        Ok(Self {
            data,
            blocks,
            ids,
            _memory: memory,
        })
    }

    fn head(&self, b: usize) -> &[u8] {
        let mut at = index(self.blocks[b]);
        let len = get_var(&self.data, &mut at);
        &self.data[at..at + len]
    }

    /// Ids of the keys that start with `prefix`, in key order, at most `limit`. The keys
    /// are not decoded: for each key in turn it knows how long a prefix the key shares
    /// with `prefix` and whether the key sorts before it, from the bytes the key shares
    /// with the one before and the rest.
    pub(crate) fn prefix(&self, prefix: &[u8], limit: usize) -> Vec<NodeId> {
        let mut out = Vec::new();
        if limit == 0 || self.blocks.is_empty() {
            return out;
        }
        // The last block whose head is <= prefix (or the first block).
        let (mut lo, mut hi) = (0, self.blocks.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.head(mid) <= prefix {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let common = |a: &[u8], b: &[u8]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
        // The bytes the key shares with `prefix`, and whether the key sorts before it.
        let (mut matched, mut before) = (0, true);
        for b in lo.saturating_sub(1)..self.blocks.len() {
            let mut at = index(self.blocks[b]);
            for r in b * BLOCK..((b + 1) * BLOCK).min(self.ids.len()) {
                let shared = if r % BLOCK == 0 {
                    0
                } else {
                    get_var(&self.data, &mut at)
                };
                let len = get_var(&self.data, &mut at);
                let rest = &self.data[at..at + len];
                at += len;
                // Sharing more than `matched` bytes with the key before, it compares with
                // `prefix` as that key did.
                if shared <= matched {
                    matched = shared + common(rest, &prefix[shared..]);
                    before = matched < prefix.len()
                        && rest
                            .get(matched - shared)
                            .is_none_or(|&c| c < prefix[matched]);
                }
                if matched == prefix.len() {
                    out.push(NodeId::new(self.ids[r]));
                    if out.len() == limit {
                        return out;
                    }
                } else if !before {
                    return out;
                }
            }
        }
        out
    }
}
