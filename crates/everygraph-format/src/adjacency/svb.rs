// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adjacency records: Stream VByte (Lemire, Kurz and Rupp, 2018) of zigzag-coded first
//! neighbours and gaps (`docs/spec/eg-adjacency.md`, "Records").
//!
//! A record of `d ≥ 1` neighbours `x_0 < … < x_{d-1}` of node `v` codes the words
//! `w_0 = zigzag32(x_0 − v)` and `w_j = x_j − x_{j−1} − 1`, all in 32-bit wrapping
//! arithmetic, as ⌈d/4⌉ control bytes followed by the data bytes: word `j` takes
//! `1 + ((control[j / 4] >> 2·(j mod 4)) & 3)` little-endian bytes, the fewest that hold
//! it. Unused fields of the last control byte are zero.
//!
//! This module holds the encoder and the scalar decoder. The scalar decoder is the
//! reference: every SIMD decoder in `simd` must return exactly what it returns, for any
//! input, valid or not.

use super::Output;

/// Bytes the shortest code of `w` takes (1 to 4).
#[inline]
pub(super) fn word_len(w: u32) -> usize {
    // The fuzz canary (CONTRIBUTING.md, "Fuzzing"): an off-by-one that codes
    // 0x100 in one byte. Only a build with `--cfg everygraph_canary` has it, and the
    // round trip of the `adjacency` fuzz target must find it.
    #[cfg(everygraph_canary)]
    if w == 0x100 {
        return 1;
    }
    match w {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xff_ffff => 3,
        _ => 4,
    }
}

/// `zigzag32(x − v)`: the wrapping difference read as an `i32`, so any two ids give a
/// word, and ids close to `v` a small one.
#[inline]
pub(super) fn first_word(v: u32, x: u32) -> u32 {
    let d = x.wrapping_sub(v);
    (d << 1) ^ (0u32.wrapping_sub(d >> 31))
}

/// Inverse of [`first_word`].
#[inline]
pub(super) fn first_neighbour(v: u32, w: u32) -> u32 {
    v.wrapping_add((w >> 1) ^ 0u32.wrapping_sub(w & 1))
}

/// Appends the record of `list`, the list of node `v`, to `out`, or tells the index of the first
/// entry that is not above the one before it.
pub(super) fn append(
    v: u32,
    list: impl ExactSizeIterator<Item = u32>,
    out: &mut impl Output,
) -> Result<(), usize> {
    let mut control = out.len();
    out.zeros(list.len().div_ceil(4));
    let mut before = None;
    let (mut code, mut data, mut len) = (0, [0; 16], 0);
    for (j, x) in list.enumerate() {
        let word = match before {
            None => first_word(v, x),
            Some(b) if x > b => x - b - 1,
            Some(_) => return Err(j),
        };
        before = Some(x);
        let bytes = word_len(word);
        // At most three words of the group are before this one.
        data[len..len + 4].copy_from_slice(&word.to_le_bytes());
        len += bytes;
        code |= u8::try_from(bytes - 1).expect("1 to 4 bytes") << (2 * (j % 4));
        if j % 4 == 3 {
            out.set(control, code);
            out.put(&data[..len]);
            (control, code, len) = (control + 1, 0, 0);
        }
    }
    if len > 0 {
        out.set(control, code);
        out.put(&data[..len]);
    }
    Ok(())
}

/// Number of data bytes behind each control byte.
pub(super) static GROUP_LEN: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut c = 0;
    while c < 256 {
        // At most 16 (four 4-byte words): no truncation.
        #[expect(clippy::cast_possible_truncation, reason = "values are 4 to 16")]
        {
            t[c] = (4 + (c & 3) + ((c >> 2) & 3) + ((c >> 4) & 3) + ((c >> 6) & 3)) as u8;
        }
        c += 1;
    }
    t
};

/// The record is not what the index says (too short, or the wrong length).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Corrupt;

/// What every decoder does before its own loop.
///
/// `bytes` starts at the record and may run on past it (decoders read ahead within it,
/// never beyond); the record has `total ≥ 1` words, of which the first `k`, with
/// `1 ≤ k ≤ total`, are wanted. Returns the number of control bytes and the running
/// value before the first word, chosen so that adding `w_0 + 1` to it gives `x_0`.
/// Unused fields of the last control byte are written as zero and never read.
#[inline]
pub(super) fn prologue(
    bytes: &[u8],
    v: u32,
    total: usize,
    k: usize,
) -> Result<(usize, u32), Corrupt> {
    debug_assert!(1 <= k && k <= total);
    let groups = total.div_ceil(4);
    if bytes.len() < groups {
        return Err(Corrupt);
    }
    let w0 = read_word(bytes, groups, bytes[0] & 3)?;
    let x0 = first_neighbour(v, w0);
    Ok((groups, x0.wrapping_sub(w0).wrapping_sub(1)))
}

#[inline]
fn read_word(bytes: &[u8], at: usize, code: u8) -> Result<u32, Corrupt> {
    // Four bytes and a mask where they are there (no copy of a variable length).
    if let Some(&four) = bytes.get(at..).and_then(|b| b.first_chunk::<4>()) {
        let unused = 8 * (3 - u32::from(code));
        return Ok((u32::from_le_bytes(four) << unused) >> unused);
    }
    let src = bytes.get(at..at + usize::from(code) + 1).ok_or(Corrupt)?;
    Ok(src.iter().rev().fold(0, |w, &b| (w << 8) | u32::from(b)))
}

/// Decodes words `from..k` one at a time into `out[from - skip..k - skip]`, the data
/// of word `from` starting at byte `at`, after the running value `acc`. Returns the byte
/// just past the last word read. The SIMD decoders call this for what their loop leaves
/// over.
#[inline]
pub(super) fn tail(
    bytes: &[u8],
    (from, skip): (usize, usize),
    mut at: usize,
    mut acc: u32,
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    for j in from..k {
        let code = (bytes[j / 4] >> (2 * (j % 4))) & 3;
        let w = read_word(bytes, at, code)?;
        acc = acc.wrapping_add(w).wrapping_add(1);
        out[j - skip] = acc;
        at += usize::from(code) + 1;
    }
    Ok(at)
}

/// Where the data of word `from`, a multiple of four, starts in a record of `total`
/// words: after the control bytes and the data of the groups before it.
#[inline]
pub(super) fn data_start(bytes: &[u8], total: usize, from: usize) -> Result<usize, Corrupt> {
    debug_assert!(from.is_multiple_of(4) && from <= total);
    let groups = total.div_ceil(4);
    let control = bytes.get(..groups).ok_or(Corrupt)?;
    let before = control[..from / 4].iter();
    let at = groups
        + before
            .map(|&c| usize::from(GROUP_LEN[usize::from(c)]))
            .sum::<usize>();
    if at > bytes.len() {
        return Err(Corrupt);
    }
    Ok(at)
}

/// The scalar decoder: the first `k` neighbours of a record of `total` words into
/// `out[..k]`. Returns the record's byte length when `k == total` (a smaller number,
/// of no use, otherwise).
pub(super) fn decode(
    bytes: &[u8],
    v: u32,
    total: usize,
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    assert!(k <= out.len(), "output of {} words for {k}", out.len());
    let (groups, base) = prologue(bytes, v, total, k)?;
    tail(bytes, (0, 0), groups, base, k, out)
}

/// The scalar decoder from word `from` on: words `from..k` of a record of `total` words
/// into `out[..k - from]`, where `prev` is word `from − 1` as decoded and `from` is a
/// multiple of four with `4 ≤ from < k ≤ total`. Returns as [`decode`].
pub(super) fn resume(
    bytes: &[u8],
    total: usize,
    from: usize,
    prev: u32,
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    assert!(
        k - from <= out.len(),
        "output of {} words for {}",
        out.len(),
        k - from
    );
    let at = data_start(bytes, total, from)?;
    tail(bytes, (from, from), at, prev, k, out)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn record(v: u32, list: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        append(v, list.iter().copied(), &mut out).unwrap();
        out
    }

    #[test]
    fn zigzag_of_the_wrapping_difference_covers_every_pair() {
        for (v, x) in [
            (0, 0),
            (0, u32::MAX),
            (u32::MAX, 0),
            (5, 3),
            (3, 5),
            (1 << 31, 0),
        ] {
            assert_eq!(first_neighbour(v, first_word(v, x)), x, "v {v} x {x}");
        }
        assert_eq!(first_word(10, 10), 0);
        assert_eq!(first_word(10, 9), 1);
        assert_eq!(first_word(10, 11), 2);
        // The zigzag code of the 64-bit difference, wherever that fits 32 bits.
        let zigzag = |v: i64, x: i64| u32::try_from(((x - v) << 1) ^ ((x - v) >> 63)).unwrap();
        for (v, x) in [(0i64, 1i64), (100, 3), (1 << 30, 0), (0, (1 << 31) - 1)] {
            let (v32, x32) = (u32::try_from(v).unwrap(), u32::try_from(x).unwrap());
            assert_eq!(first_word(v32, x32), zigzag(v, x));
        }
    }

    /// The worked example of `docs/spec/eg-adjacency.md` § 1, byte for byte.
    #[test]
    fn the_example_of_the_specification() {
        let list = [3, 4, 300];
        let rec = record(5, &list);
        assert_eq!(rec, [0x10, 0x03, 0x00, 0x27, 0x01]);
        let mut out = [0; 3];
        assert_eq!(decode(&rec, 5, 3, 3, &mut out), Ok(5));
        assert_eq!(out, list);
    }

    #[test]
    fn group_lengths() {
        assert_eq!(GROUP_LEN[0], 4);
        assert_eq!(GROUP_LEN[0xff], 16);
        assert_eq!(GROUP_LEN[0b11_10_01_00], 10);
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(if cfg!(miri) { 8 } else { 512 }))]

        #[test]
        fn records_round_trip(v in any::<u32>(), mut list in proptest::collection::vec(any::<u32>(), 1..40)) {
            list.sort_unstable();
            list.dedup();
            let rec = record(v, &list);
            let len = rec.len();
            let d = list.len();
            let mut out = vec![0u32; d];
            prop_assert_eq!(decode(&rec, v, d, d, &mut out), Ok(len));
            prop_assert_eq!(&out, &list);
            for k in 1..d {
                let mut out = vec![0u32; k];
                decode(&rec, v, d, k, &mut out).unwrap();
                prop_assert_eq!(&out[..], &list[..k]);
            }
            // Any shorter slice is too short, the empty one and a cut control part too.
            for cut in 0..len {
                prop_assert_eq!(decode(&rec[..cut], v, d, d, &mut vec![0; d]), Err(Corrupt));
            }
        }

        #[test]
        fn unsorted_lists_are_refused(v in any::<u32>(), list in proptest::collection::vec(0u32..8, 2..10)) {
            let sorted = list.windows(2).all(|w| w[0] < w[1]);
            prop_assert_eq!(append(v, list.iter().copied(), &mut Vec::new()).is_ok(), sorted);
        }
    }
}
