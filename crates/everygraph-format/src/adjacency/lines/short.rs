// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The node byte and the short lists (`docs/spec/eg-adjacency.md` § 1.1 and § 3).
//!
//! A list of 1 to 15 entries is stored as the differences of its entries from its node, all in
//! the fewest bytes that hold the first and the last of them. Its node byte gives the number of
//! entries and of bytes, so the line of a node says where each short list of the line is.
//!
//! This module has the encoder and the scalar reader. The scalar reader is the reference: every
//! kernel of `simd` returns what it returns.

use everygraph_core::{usize_of, widen};

/// Nodes of a line.
pub(super) const LINE_NODES: u32 = 48;
/// The same, as an index.
pub(in crate::adjacency) const LINE: usize = usize_of(LINE_NODES);
/// Entries of a short list, at most.
pub(in crate::adjacency) const SHORT: usize = 15;
/// The node byte of a long list.
pub(super) const LONG: u8 = 0x80;
/// The first node byte that no short list has.
pub(in crate::adjacency) const PAST_SHORT: u8 = 0x40;
/// Bytes of a short list, at most.
pub(in crate::adjacency) const SHORT_BYTES: usize = 4 * SHORT;

/// Whether a writer makes this node byte.
#[inline]
pub(super) fn is_node_byte(code: u8) -> bool {
    matches!(code, 0 | 0x04..PAST_SHORT | LONG)
}

/// The entries of a short list.
#[inline(always)]
pub(in crate::adjacency) fn entries(code: u8) -> usize {
    usize::from(code >> 2)
}

/// The bytes of each entry of a short list.
#[inline(always)]
pub(in crate::adjacency) fn width(code: u8) -> usize {
    usize::from(code & 3) + 1
}

/// The bytes that every entry of a short list of node `v` takes, from its first and its last.
pub(super) fn fewest(v: u32, first: u32, last: u32) -> usize {
    let from_v = |x: u32| i64::from(x) - i64::from(v);
    (1..4)
        .find(|w| {
            let half = 1_i64 << (8 * w - 1);
            -half <= from_v(first) && from_v(last) < half
        })
        .unwrap_or(4)
}

/// The bytes of each entry of `list`, a short list of node `v`: 1 when it is empty; the index of
/// the first entry that is not above the one before, if there is one.
pub(super) fn width_of(v: u32, list: &[u32]) -> Result<usize, usize> {
    if let Some(j) = list.windows(2).position(|w| w[0] >= w[1]) {
        return Err(j + 1);
    }
    let ends = list.first().zip(list.last());
    Ok(ends.map_or(1, |(&first, &last)| fewest(v, first, last)))
}

/// Appends the bytes of `list`, the short list of node `v`, to `out`, and returns its node byte.
/// Errors as [`width_of`].
pub(super) fn append(v: u32, list: &[u32], out: &mut Vec<u8>) -> Result<u8, usize> {
    let width = width_of(v, list)?;
    for x in list {
        out.extend_from_slice(&x.wrapping_sub(v).to_le_bytes()[..width]);
    }
    let code = list.len() << 2 | (width - 1);
    Ok(u8::try_from(code).expect("at most 15 entries"))
}

/// What a reader of short lists read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::adjacency) struct Read {
    /// Lists: up to the first that is not short.
    pub(in crate::adjacency) lists: usize,
    /// Entries of these lists.
    pub(in crate::adjacency) entries: usize,
    /// Their bytes.
    pub(in crate::adjacency) bytes: usize,
    /// Whether each list strictly increases.
    pub(in crate::adjacency) rises: bool,
}

/// Reads the short lists of `codes`, which are the lists of node `v` and of those after it, up
/// to the first long list: their bytes are at the start of `data`, their entries go to the start
/// of `out`, and where each list ends, counted from `base`, goes to the start of `ends`.
///
/// # Panics
///
/// If `data`, `out` or `ends` is too short.
#[inline(always)]
pub(in crate::adjacency) fn read(
    codes: &[u8],
    v: u32,
    mut data: &[u8],
    base: u64,
    out: &mut [u32],
    ends: &mut [u64],
) -> Read {
    let mut read = Read {
        lists: 0,
        entries: 0,
        bytes: 0,
        rises: true,
    };
    for (&code, v) in codes.iter().zip(v..) {
        if code >= PAST_SHORT {
            break;
        }
        let list = &mut out[read.entries..read.entries + entries(code)];
        let bytes;
        (bytes, data) = data.split_at(list.len() * width(code));
        read.rises &= match width(code) {
            1 => read_list::<1>(v, bytes, list),
            2 => read_list::<2>(v, bytes, list),
            3 => read_list::<3>(v, bytes, list),
            _ => read_list::<4>(v, bytes, list),
        };
        read.entries += list.len();
        read.bytes += bytes.len();
        ends[read.lists] = base + widen(read.entries);
        read.lists += 1;
    }
    read
}

/// Reads one list of `W` bytes an entry; whether it strictly increases.
#[inline(always)]
fn read_list<const W: usize>(v: u32, bytes: &[u8], out: &mut [u32]) -> bool {
    let mut rises = true;
    let mut before = None;
    for (x, stored) in out.iter_mut().zip(bytes.as_chunks::<W>().0) {
        let mut top = [0; 4];
        top[4 - W..].copy_from_slice(stored);
        let difference = i32::from_le_bytes(top) >> (8 * (4 - W));
        *x = v.wrapping_add_signed(difference);
        rises &= before.is_none_or(|b| b < *x);
        before = Some(*x);
    }
    rises
}

/// What the lists before a node of a line come to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::adjacency) struct Before {
    /// Entries of the short lists.
    pub(in crate::adjacency) entries: u32,
    /// Bytes of the short lists.
    pub(in crate::adjacency) bytes: u32,
    /// The number of long lists.
    pub(in crate::adjacency) longs: u32,
}

/// What the lists before node `i` of a line come to, from its node bytes. With eight node
/// bytes at a time, in 64-bit words: a node byte gives at most 15 entries and 60 bytes, so that
/// the sums of eight stay in a byte and in two halves.
#[inline]
pub(in crate::adjacency) fn before(codes: &[u8; LINE], i: usize) -> Before {
    const ONES: u64 = u64::MAX / 0xff;
    let mut sum = Before::default();
    let mut left = 8 * i;
    for word in codes.as_chunks::<8>().0 {
        if left == 0 {
            break;
        }
        let mut word = u64::from_le_bytes(*word);
        if left < 64 {
            word &= (1 << left) - 1;
        }
        left -= left.min(64);
        let long = word >> 7 & ONES;
        // 0 to 15 in each byte; 0 for a long list.
        let entries = word >> 2 & (15 * ONES);
        // The entries once for each byte of the width after the first: its two bits, spread.
        let once = entries & ((word & ONES) * 0xff);
        let twice = entries & ((word >> 1 & ONES) * 0xff);
        let bytes = entries + once + 2 * twice;
        let halves = (bytes & 0x00ff_00ff_00ff_00ff) + (bytes >> 8 & 0x00ff_00ff_00ff_00ff);
        sum.entries += top(entries.wrapping_mul(ONES), 8);
        sum.bytes += top(halves.wrapping_mul(0x0001_0001_0001_0001), 16);
        sum.longs += top(long.wrapping_mul(ONES), 8);
    }
    sum
}

/// The top `bits` bits of `word`.
#[inline(always)]
fn top(word: u64, bits: u32) -> u32 {
    u32::try_from(word >> (64 - bits)).expect("at most 32 bits")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adjacency::Decoder;
    use crate::adjacency::simd::{Kernel, with_kernel};

    /// A list of two entries at each distance from its node, wherever the node is, reads back
    /// with every kernel, in the fewest bytes that hold both distances with their signs.
    #[test]
    fn a_short_list_takes_the_fewest_bytes_that_hold_its_ends() {
        let ends = [
            0,
            1,
            127,
            128,
            129,
            1 << 15,
            1 << 23,
            (1 << 31) - 1,
            1 << 31,
            u32::MAX,
        ];
        for v in [0, 1, 300, 1 << 24, (1 << 31) - 1, 1 << 31, u32::MAX - 1] {
            for (far, off) in ends
                .iter()
                .flat_map(|&far| [(far, 0), (far, 1), (far, u32::MAX)])
            {
                for x in [
                    v.wrapping_add(far).wrapping_add(off),
                    v.wrapping_sub(far).wrapping_add(off),
                ] {
                    let list = if x < v { [x, v] } else { [v, x.max(v + 1)] };
                    let mut bytes = Vec::new();
                    let code = append(v, &list, &mut bytes).unwrap();
                    let fits = |w: usize| {
                        let half = 1_i128 << (8 * w - 1);
                        let difference = |x: u32| i128::from(x) - i128::from(v);
                        list.iter().all(|&x| (-half..half).contains(&difference(x)))
                    };
                    let want = (1..4).find(|&w| fits(w)).unwrap_or(4);
                    assert_eq!(
                        (entries(code), width(code), bytes.len()),
                        (2, want, 2 * want)
                    );
                    for decoder in Decoder::available() {
                        let (mut out, mut ends) = ([0; 6], [0]);
                        bytes.resize(2 * want + 16, 0xff);
                        let read = with_kernel!(decoder, |kernel| kernel.shorts(
                            &[code],
                            v,
                            &bytes,
                            7,
                            &mut out,
                            &mut ends
                        ));
                        let all = Read {
                            lists: 1,
                            entries: 2,
                            bytes: 2 * want,
                            rises: true,
                        };
                        assert_eq!((read, ends), (all, [9]), "{} {v} {x}", decoder.name());
                        assert_eq!(out[..2], list, "{} {v}", decoder.name());
                    }
                }
            }
        }
    }

    /// What the lists before a node come to, for node bytes of every kind and for a line that has
    /// the most of each: 48 lists of 15 entries of 4 bytes, and 48 long lists.
    #[test]
    fn every_kernel_adds_up_the_lists_before_a_node() {
        let mut mixed = [0; LINE];
        for (i, code) in mixed.iter_mut().enumerate() {
            *code = match i % 5 {
                0 => LONG,
                1 => 0,
                _ => u8::try_from(4 + i * 7 % 60).unwrap(),
            };
        }
        for codes in [
            [0; LINE],
            [0x3f; LINE],
            [LONG; LINE],
            [0x3c; LINE],
            [0x07; LINE],
            mixed,
        ] {
            for i in 0..=LINE {
                let mut want = Before::default();
                for &code in &codes[..i] {
                    if code == LONG {
                        want.longs += 1;
                    } else {
                        want.entries += u32::from(code >> 2);
                        want.bytes += u32::from(code >> 2) * (u32::from(code & 3) + 1);
                    }
                }
                assert_eq!(before(&codes, i), want, "the portable sum, node {i}");
                for decoder in Decoder::available() {
                    let got = with_kernel!(decoder, |kernel| kernel.before(&codes, i));
                    assert_eq!(got, want, "{} node {i}", decoder.name());
                }
            }
        }
    }

    /// Every list of a run that does not increase is told of, at each place in it, and what
    /// follows the run is not read.
    #[test]
    fn every_kernel_sees_an_entry_that_does_not_rise() {
        for d in 2..=u32::try_from(SHORT).unwrap() {
            for bad in 0..=d {
                let (mut codes, mut bytes) = (Vec::new(), Vec::new());
                for v in 5..8 {
                    let list: Vec<_> = (0..d).map(|j| v + 3 * j).collect();
                    codes.push(append(v, &list, &mut bytes).unwrap());
                }
                codes.push(LONG);
                let at = usize_of(d);
                if bad > 0 && bad < d {
                    // Entry `bad` of the second list is the one before it.
                    bytes[at + usize_of(bad)] = bytes[at + usize_of(bad) - 1];
                }
                // Room for a kernel to read whole registers.
                bytes.resize(bytes.len() + 16, 0xff);
                for decoder in Decoder::available() {
                    let (mut out, mut ends) = (vec![0; 3 * at + SHORT], [0; 4]);
                    let read = with_kernel!(decoder, |kernel| kernel
                        .shorts(&codes, 5, &bytes, 0, &mut out, &mut ends));
                    let rises = bad == 0 || bad == d;
                    let all = Read {
                        lists: 3,
                        entries: 3 * at,
                        bytes: 3 * at,
                        rises,
                    };
                    assert_eq!(read, all, "{} {d} {bad}", decoder.name());
                    assert_eq!(ends, [d, 2 * d, 3 * d, 0].map(u64::from));
                }
            }
        }
    }
}
