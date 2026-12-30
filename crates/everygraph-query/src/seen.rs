// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The set of nodes a query has met: a hash table that grows with what it holds, or a
//! bit per node of the graph when that takes less memory than the largest table. A reader
//! keeps one from query to query, so that a query of the same size allocates nothing for
//! it. Bits are emptied where the last query set them. A table is emptied whole only when
//! it is no larger than this query's largest table; a larger one is given back, and a
//! table of the first size is made.

use everygraph_core::{Memory, SegVec, usize_of, widen};
use everygraph_kernels::edge_map::{Error, one_segment_mut};
use everygraph_kernels::operation::{Bytes, Holder};

const PURPOSE: &str = "query nodes met";
/// A slot that holds no node: ids are below the number of nodes, at most `u32::MAX`.
const EMPTY: u32 = u32::MAX;
/// The first table: 64 slots.
const FIRST_BITS: u32 = 6;

pub(crate) struct Seen {
    memory: Memory,
    mode: Mode,
}

enum Mode {
    /// No buffer: before the first query, and while one buffer replaces another.
    Empty,
    /// Open addressing with linear probing, at most half full.
    Table {
        slots: SegVec<u32>,
        bits: u32,
        len: usize,
    },
    /// A bit per node of a graph of `n` nodes, and the nodes set, to empty it.
    Bits {
        words: SegVec<u64>,
        n: u32,
        set: SegVec<u32>,
    },
}

/// The table's slot bits for `most` nodes: at most half full.
fn table_bits(most: usize) -> u32 {
    (2 * most.max(1))
        .next_power_of_two()
        .trailing_zeros()
        .max(FIRST_BITS)
}

/// Bytes of the largest table for `most` nodes, beside the one it grew from.
fn table_bytes(most: usize) -> u64 {
    let table = 4 * (1_u64 << table_bits(most));
    table + table / 2
}

/// Bytes of a bit per node of `n`, with the list of up to `most` nodes set.
fn bits_bytes(n: u32, most: usize) -> u64 {
    u64::from(n).div_ceil(64) * 8 + 4 * widen(most)
}

/// Whether a set of at most `most` of `n` nodes is bits: only when they take less memory
/// than the table (`docs/FINDINGS.md`, "Constants of the code").
fn as_bits(n: u32, most: usize) -> bool {
    bits_bytes(n, most) < table_bytes(most)
}

impl Seen {
    /// The most bytes a set of at most `most` of `n` nodes holds.
    fn bytes(n: u32, most: usize) -> u64 {
        if as_bits(n, most) {
            bits_bytes(n, most)
        } else {
            table_bytes(most)
        }
    }

    /// The holder of a set of at most `most` of `n` nodes.
    pub(crate) fn holder(n: u32, most: usize) -> Holder {
        Holder::upper("nodes met", Bytes::fixed(Self::bytes(n, most)))
    }

    /// A set that holds nothing yet.
    pub(crate) fn new(memory: &Memory) -> Self {
        Self {
            memory: memory.clone(),
            mode: Mode::Empty,
        }
    }

    /// Empties the set, for at most `most` of `n` nodes.
    pub(crate) fn begin(&mut self, n: u32, most: usize) -> Result<(), Error> {
        let bits = as_bits(n, most);
        match &mut self.mode {
            Mode::Bits { words, n: m, set } if bits && *m == n => {
                for &v in set.iter() {
                    words[usize_of(v / 64)] = 0;
                }
                set.clear();
            }
            Mode::Table {
                slots,
                bits: b,
                len,
            } if !bits && *b <= table_bits(most) => {
                one_segment_mut(slots)?.fill(EMPTY);
                *len = 0;
            }
            // The old buffers go first, so that the two are never held at once.
            _ if bits => {
                self.mode = Mode::Empty;
                let words = usize_of(n).div_ceil(64);
                self.mode = Mode::Bits {
                    words: filled(&self.memory, words, 0)?,
                    n,
                    set: SegVec::new(&self.memory, PURPOSE),
                };
            }
            _ => {
                self.mode = Mode::Empty;
                self.mode = Mode::Table {
                    slots: filled(&self.memory, 1 << FIRST_BITS, EMPTY)?,
                    bits: FIRST_BITS,
                    len: 0,
                };
            }
        }
        if let Mode::Bits { set, .. } = &mut self.mode {
            // Room for every node at once: a list that doubles would hold two buffers.
            set.try_reserve(most)?;
        }
        Ok(())
    }

    /// Adds `v`; whether it was not in the set.
    pub(crate) fn insert(&mut self, v: u32) -> Result<bool, Error> {
        match &mut self.mode {
            Mode::Bits { words, set, .. } => {
                let word = &mut words[usize_of(v / 64)];
                let bit = 1 << (v % 64);
                if *word & bit != 0 {
                    return Ok(false);
                }
                *word |= bit;
                set.try_push(v)?;
                Ok(true)
            }
            Mode::Table { slots, bits, len } => {
                if !place(one_segment_mut(slots)?, *bits, v) {
                    return Ok(false);
                }
                *len += 1;
                if 2 * *len > slots.len() {
                    let more = *bits + 1;
                    let mut grown = filled(&self.memory, 1 << more, EMPTY)?;
                    let table = one_segment_mut(&mut grown)?;
                    for &u in slots.iter().filter(|&&u| u != EMPTY) {
                        place(table, more, u);
                    }
                    *slots = grown;
                    *bits = more;
                }
                Ok(true)
            }
            Mode::Empty => unreachable!("a set takes nodes after `begin`"),
        }
    }
}

/// `len` elements, each `value`.
fn filled<T: Copy>(memory: &Memory, len: usize, value: T) -> Result<SegVec<T>, Error> {
    let mut all = SegVec::new(memory, PURPOSE);
    all.try_resize(len, value)?;
    Ok(all)
}

/// Puts `v` in the table of `2^bits` slots; whether it was not there.
fn place(table: &mut [u32], bits: u32, v: u32) -> bool {
    let mask = table.len() - 1;
    let hash = u64::from(v).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - bits);
    let mut at = usize::try_from(hash).unwrap_or(0) & mask;
    loop {
        match table[at] {
            EMPTY => {
                table[at] = v;
                return true;
            }
            u if u == v => return false,
            _ => at = (at + 1) & mask,
        }
    }
}
