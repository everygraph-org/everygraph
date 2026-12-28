// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The encodings of a page that are read in runs (`Encodings.md` of Apache Parquet): the
//! run-length and bit-packed hybrid of levels and dictionary indices ([`Hybrid`]), and
//! `DELTA_BINARY_PACKED` ([`Run`]), alone or as the lengths of byte arrays. Each keeps its
//! place in the page and gives the next values asked for, so that a page is decoded a step at
//! a time whatever it holds.
//!
//! The bytes are not trusted: every run lies inside its page, a delta run holds exactly the
//! values that its page declares, and nothing is allocated from a count that the page states.

use std::ops::Range;

use everygraph_core::{index, leb128, widen};

use super::{ParquetError, invalid};

/// The error of a damaged run of deltas, or of lengths that do not fit their page.
pub(super) fn bad_run() -> ParquetError {
    invalid("a delta-encoded run is damaged")
}

fn bad_levels() -> ParquetError {
    invalid("a page's levels or dictionary indices are damaged")
}

/// A place in a run-length and bit-packed hybrid: runs of one value, and groups of 8 values of
/// `width` bits each.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Hybrid {
    /// Where the next run starts, and where the last one ends at the most.
    at: usize,
    end: usize,
    width: u8,
    /// Values left in the current run.
    left: u64,
    /// The value of a run of one value; none in one whose values have bits of their own.
    value: Option<u32>,
    /// The bit where the next value of a bit-packed run starts.
    bit: u64,
}

impl Hybrid {
    /// The hybrid of values of `width` bits in `bytes` of a page.
    pub(super) fn new(bytes: Range<usize>, width: u8) -> Self {
        Self {
            at: bytes.start,
            end: bytes.end,
            width,
            ..Self::default()
        }
    }

    /// Dictionary indices in `bytes` of `page`: a byte for their width, then their hybrid.
    pub(super) fn indices(page: &[u8], bytes: Range<usize>) -> Result<Self, ParquetError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let width = page[bytes.start];
        if width > 32 {
            return Err(bad_levels());
        }
        Ok(Self::new(bytes.start + 1..bytes.end, width))
    }

    /// Calls `f` with the next `n` values: each with how many times it comes in a row.
    ///
    /// # Errors
    ///
    /// There are fewer, or `f` refuses one.
    pub(super) fn take(
        &mut self,
        page: &[u8],
        mut n: usize,
        mut f: impl FnMut(u32, usize) -> Result<(), ParquetError>,
    ) -> Result<(), ParquetError> {
        while n > 0 {
            if self.left == 0 {
                self.run(page)?;
                continue;
            }
            let run = usize::try_from(self.left).map_or(n, |left| left.min(n));
            match self.value {
                Some(value) => f(value, run)?,
                None => {
                    for _ in 0..run {
                        #[expect(clippy::cast_possible_truncation, reason = "at most 32 bits")]
                        let value = bits(page, self.bit, self.width) as u32;
                        self.bit += u64::from(self.width);
                        f(value, 1)?;
                    }
                }
            }
            self.left -= widen(run);
            n -= run;
        }
        Ok(())
    }

    /// Goes past the next `n` values, run by run.
    ///
    /// # Errors
    ///
    /// There are fewer.
    pub(super) fn pass(&mut self, page: &[u8], mut n: u64) -> Result<(), ParquetError> {
        while n > 0 {
            if self.left == 0 {
                self.run(page)?;
                continue;
            }
            let run = self.left.min(n);
            self.bit += run * u64::from(self.width);
            self.left -= run;
            n -= run;
        }
        Ok(())
    }

    /// Starts the next run, which lies inside the page.
    fn run(&mut self, page: &[u8]) -> Result<(), ParquetError> {
        let header = leb128::read(&page[..self.end], &mut self.at).map_err(|_| bad_levels())?;
        let start = self.at;
        let packed = header & 1 == 1;
        let count = header >> 1;
        let bytes = if packed {
            count.checked_mul(u64::from(self.width))
        } else {
            Some(u64::from(self.width.div_ceil(8)))
        };
        self.at = (bytes.and_then(|bytes| usize::try_from(bytes).ok()))
            .and_then(|bytes| start.checked_add(bytes))
            .filter(|&end| end <= self.end)
            .ok_or_else(bad_levels)?;
        if packed {
            self.left = count.checked_mul(8).ok_or_else(bad_levels)?;
            // Without a bit each is 0, however many the run says that there are.
            self.value = (self.width == 0).then_some(0);
            self.bit = widen(start) * 8;
        } else {
            self.left = count;
            let bytes = page[start..self.at].iter().rev();
            self.value = Some(bytes.fold(0, |value, &byte| value << 8 | u32::from(byte)));
        }
        Ok(())
    }
}

/// The rows of a page that have a value, of `rows` whose definition levels `levels` gives: 1
/// for a value, 0 for a null.
pub(super) fn present(page: &[u8], mut levels: Hybrid, rows: u32) -> Result<u32, ParquetError> {
    let mut present = 0;
    levels.take(page, index(u64::from(rows)), |level, run| {
        if level > 1 {
            return Err(bad_levels());
        }
        if level == 1 {
            present += widen(run);
        }
        Ok(())
    })?;
    u32::try_from(present).map_err(|_| bad_levels())
}

/// A place in a `DELTA_BINARY_PACKED` run of integers of 32 or 64 bits, whose sums wrap in
/// that width.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Run {
    /// The next byte to read: past the run once its values are read.
    pub(super) pos: usize,
    end: usize,
    /// 32 or 64.
    width: u8,
    /// Values not read yet.
    left: u64,
    /// Whether the next one is the first, which the header holds.
    fresh: bool,
    per_miniblock: u64,
    miniblocks: usize,
    last: i64,
    min_delta: i64,
    /// Where the bit widths of the miniblocks left in the block are.
    widths: (usize, usize),
    /// The current miniblock: the bit of its next value, their width, and the values left.
    bit: u64,
    bits: u8,
    packed: u64,
}

impl Run {
    /// The run of `values` integers of `width` bits at the start of `bytes` of `page`.
    pub(super) fn new(
        page: &[u8],
        bytes: Range<usize>,
        values: u32,
        width: u8,
    ) -> Result<Self, ParquetError> {
        let mut run = Self {
            pos: bytes.start,
            end: bytes.end,
            width,
            fresh: true,
            ..Self::default()
        };
        let block = run.varint(page)?;
        let miniblocks = run.varint(page)?;
        run.left = run.varint(page)?;
        run.last = run.integer(page)?;
        if run.left != u64::from(values) {
            return Err(invalid(
                "a delta-encoded run does not hold the values of its page",
            ));
        }
        if block == 0
            || !block.is_multiple_of(128)
            || miniblocks == 0
            || !block.is_multiple_of(miniblocks)
        {
            return Err(bad_run());
        }
        run.per_miniblock = block / miniblocks;
        if !run.per_miniblock.is_multiple_of(32) {
            return Err(bad_run());
        }
        run.miniblocks = usize::try_from(miniblocks).map_err(|_| bad_run())?;
        Ok(run)
    }

    /// The end of the run, past the values that are left.
    pub(super) fn passed(mut self, page: &[u8]) -> Result<usize, ParquetError> {
        let mut left = self.left.saturating_sub(u64::from(self.fresh));
        left = left.saturating_sub(self.packed);
        while left > 0 {
            self.miniblock(page)?;
            left = left.saturating_sub(self.per_miniblock);
        }
        Ok(self.pos)
    }

    fn varint(&mut self, page: &[u8]) -> Result<u64, ParquetError> {
        leb128::read(&page[..self.end], &mut self.pos).map_err(|_| bad_run())
    }

    /// A zigzag integer: a first value or the least delta of a block, within the run's width.
    fn integer(&mut self, page: &[u8]) -> Result<i64, ParquetError> {
        let v = zigzag(self.varint(page)?);
        if self.width == 32 && i32::try_from(v).is_err() {
            return Err(bad_run());
        }
        Ok(v)
    }

    /// Moves past `n` bytes, and returns where they start.
    fn pass(&mut self, n: usize) -> Result<usize, ParquetError> {
        let start = self.pos;
        self.pos = (start.checked_add(n))
            .filter(|&end| end <= self.end)
            .ok_or_else(bad_run)?;
        Ok(start)
    }

    /// Starts the next miniblock, and its block if it is the first of one.
    fn miniblock(&mut self, page: &[u8]) -> Result<(), ParquetError> {
        if self.widths.0 == self.widths.1 {
            self.min_delta = self.integer(page)?;
            let start = self.pass(self.miniblocks)?;
            self.widths = (start, self.pos);
        }
        self.bits = page[self.widths.0];
        self.widths.0 += 1;
        if self.bits > self.width {
            return Err(bad_run());
        }
        let bytes = (self.per_miniblock / 8)
            .checked_mul(u64::from(self.bits))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(bad_run)?;
        self.bit = 8 * widen(self.pass(bytes)?);
        self.packed = self.per_miniblock;
        Ok(())
    }

    /// The next value; there must be one.
    pub(super) fn next(&mut self, page: &[u8]) -> Result<i64, ParquetError> {
        if self.left == 0 {
            return Err(bad_run());
        }
        self.left -= 1;
        if std::mem::take(&mut self.fresh) {
            return Ok(self.last);
        }
        if self.packed == 0 {
            self.miniblock(page)?;
        }
        let delta = bits(page, self.bit, self.bits);
        self.bit += u64::from(self.bits);
        self.packed -= 1;
        let next = (self.last)
            .wrapping_add(self.min_delta)
            .wrapping_add(delta.cast_signed());
        self.last = if self.width == 32 {
            #[expect(clippy::cast_possible_truncation, reason = "the sums wrap at 32 bits")]
            let next = next as i32;
            i64::from(next)
        } else {
            next
        };
        Ok(self.last)
    }

    /// The next value as a length, which is not negative.
    pub(super) fn length(&mut self, page: &[u8]) -> Result<usize, ParquetError> {
        usize::try_from(self.next(page)?).map_err(|_| bad_run())
    }
}

#[expect(clippy::cast_possible_wrap, reason = "zigzag decoding")]
const fn zigzag(v: u64) -> i64 {
    (v >> 1) as i64 ^ -((v & 1) as i64)
}

/// The `width` bits, at most 64, at bit `at` of `bytes`, which hold them, least significant
/// first.
#[inline]
fn bits(bytes: &[u8], at: u64, width: u8) -> u64 {
    if width == 0 {
        return 0;
    }
    let (first, shift) = (index(at / 8), at % 8);
    let low = match bytes.get(first..first + 8) {
        Some(word) => u64::from_le_bytes(word.try_into().expect("8 bytes")),
        None => {
            let mut word = [0; 8];
            let rest = &bytes[first..];
            word[..rest.len()].copy_from_slice(rest);
            u64::from_le_bytes(word)
        }
    };
    let mut value = low >> shift;
    if shift + u64::from(width) > 64 {
        value |= u64::from(bytes[first + 8]) << (64 - shift);
    }
    value & (u64::MAX >> (64 - width))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `v` as a ULEB128 varint.
    fn varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(u8::try_from(v & 0x7f).unwrap() | 0x80);
            v >>= 7;
        }
        out.push(u8::try_from(v).unwrap());
    }

    fn zigzagged(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)).cast_unsigned()
    }

    /// A run of `values`, whose sums wrap at 64 bits: blocks of 128 values in 4 miniblocks.
    fn run(values: &[i64]) -> Vec<u8> {
        let mut out = Vec::new();
        varint(&mut out, 128);
        varint(&mut out, 4);
        varint(&mut out, widen(values.len()));
        varint(&mut out, zigzagged(values.first().copied().unwrap_or(0)));
        let deltas: Vec<i64> = values.windows(2).map(|w| w[1].wrapping_sub(w[0])).collect();
        for block in deltas.chunks(128) {
            let min = *block.iter().min().unwrap();
            varint(&mut out, zigzagged(min));
            let above = |delta: &i64| delta.wrapping_sub(min).cast_unsigned();
            let miniblocks: Vec<&[i64]> = block.chunks(32).collect();
            let width = |deltas: &&[i64]| {
                let most = deltas.iter().map(above).max().unwrap();
                u8::try_from(64 - most.leading_zeros()).unwrap()
            };
            let mut widths: Vec<u8> = miniblocks.iter().map(width).collect();
            widths.resize(4, 0);
            out.extend(&widths);
            for (deltas, width) in miniblocks.iter().zip(widths) {
                let mut bytes = vec![0_u8; 4 * usize::from(width)];
                for (i, delta) in deltas.iter().enumerate() {
                    for k in 0..usize::from(width) {
                        let bit = i * usize::from(width) + k;
                        bytes[bit / 8] |= u8::from(above(delta) >> k & 1 == 1) << (bit % 8);
                    }
                }
                out.extend(bytes);
            }
        }
        out
    }

    fn taken(mut hybrid: Hybrid, page: &[u8], steps: &[usize]) -> Result<Vec<u32>, ParquetError> {
        let mut out = Vec::new();
        for &n in steps {
            hybrid.take(page, n, |value, run| {
                out.extend(std::iter::repeat_n(value, run));
                Ok(())
            })?;
        }
        Ok(out)
    }

    #[test]
    fn a_hybrid_gives_its_values_whatever_the_steps() {
        // Width 2: a run of 3 of the value 2, then a bit-packed group 0, 1, 2, 3, 0, 0, 0, 0.
        let page = [2, 3 << 1, 2, (1 << 1) | 1, 0b1110_0100, 0];
        let hybrid = Hybrid::indices(&page, 0..6).unwrap();
        let want = [2, 2, 2, 0, 1, 2, 3, 0, 0, 0, 0];
        for steps in [&[11][..], &[1, 1, 1, 1, 7], &[5, 6], &[0, 2, 9]] {
            assert_eq!(taken(hybrid, &page, steps).unwrap(), want);
        }
        assert!(taken(hybrid, &page, &[12]).is_err());
        for passed in 0..=11 {
            let mut hybrid = hybrid;
            hybrid.pass(&page, passed).unwrap();
            let rest = index(passed)..;
            assert_eq!(
                taken(hybrid, &page, &[11 - rest.start]).unwrap(),
                want[rest]
            );
        }
        assert!({ hybrid }.pass(&page, 12).is_err());
        // 2^40 values without a bit, in one packed run.
        let mut none = vec![0];
        varint(&mut none, (1 << 38) | 1);
        let mut hybrid = Hybrid::indices(&none, 0..none.len()).unwrap();
        hybrid.pass(&none, (1 << 40) - 3).unwrap();
        let mut runs = Vec::new();
        let each = |value, run| {
            runs.push((value, run));
            Ok(())
        };
        hybrid.take(&none, 3, each).unwrap();
        assert_eq!(runs, [(0, 3)]);
        assert!(taken(Hybrid::indices(&page, 0..5).unwrap(), &page, &[11]).is_err());
        assert!(Hybrid::indices(&[33], 0..1).is_err());
        // A run of one value of more than a byte, and one that no page can hold.
        let wide = [17, 2 << 1, 0x01, 0x02, 0x01];
        let hybrid = Hybrid::indices(&wide, 0..5).unwrap();
        assert_eq!(taken(hybrid, &wide, &[2]).unwrap(), [0x1_0201; 2]);
        let endless = [8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
        let hybrid = Hybrid::indices(&endless, 0..11).unwrap();
        assert!(taken(hybrid, &endless, &[1]).is_err());
    }

    #[test]
    fn definition_levels_count_the_values_present() {
        // A run of 5 ones, a bit-packed group of 8 (0b0110_0101), a run of 3 zeros.
        let levels = [5 << 1, 1, (1 << 1) | 1, 0b0110_0101, 3 << 1, 0];
        let count = |rows| present(&levels, Hybrid::new(0..6, 1), rows);
        assert_eq!(count(16).unwrap(), 9);
        assert_eq!(count(7).unwrap(), 6);
        assert!(count(17).is_err());
        assert!(present(&[4 << 1, 2], Hybrid::new(0..2, 1), 4).is_err());
    }

    #[test]
    fn runs_decode_and_end_where_they_end() {
        let far = [0, i64::MAX, i64::MIN, 5, -1, i64::MIN + 1];
        for values in [
            vec![],
            vec![7],
            (0..300).map(|i| (i * i) % 97 - 40).collect::<Vec<i64>>(),
            far.repeat(50),
        ] {
            let mut bytes = run(&values);
            let end = bytes.len();
            bytes.extend([0xaa; 9]);
            let n = u32::try_from(values.len()).unwrap();
            let whole = Run::new(&bytes, 0..bytes.len(), n, 64).unwrap();
            let mut read = whole;
            for (i, value) in values.iter().enumerate() {
                assert_eq!(read.next(&bytes).unwrap(), *value);
                if i % 41 == 0 {
                    assert_eq!(read.passed(&bytes).unwrap(), end);
                }
            }
            assert!(read.next(&bytes).is_err());
            assert_eq!((read.pos, whole.passed(&bytes).unwrap()), (end, end));
            assert!(Run::new(&bytes, 0..bytes.len(), n + 1, 64).is_err());
            let cut = Run::new(&bytes, 0..end - 1, n, 64).and_then(|run| run.passed(&bytes));
            assert!(cut.is_err());
        }
    }

    #[test]
    fn a_run_of_32_bits_wraps_at_32_bits() {
        let read = |values: &[i64], width| {
            let bytes = run(values);
            let n = u32::try_from(values.len()).unwrap();
            let mut run = Run::new(&bytes, 0..bytes.len(), n, width)?;
            (0..n)
                .map(|_| run.next(&bytes))
                .collect::<Result<Vec<_>, _>>()
        };
        // 2^31 as a first value, and as a least delta; deltas of 33 bits.
        for values in [&[1 << 31][..], &[0, 1 << 31], &[0, 0, 1 << 32]] {
            assert_eq!(read(values, 64).unwrap(), values);
            assert!(read(values, 32).is_err());
        }
        let most = i64::from(i32::MAX);
        assert_eq!(read(&[0, most, 2 * most], 32).unwrap(), [0, most, -2]);
    }

    #[test]
    fn bits_are_read_at_any_place_and_width() {
        let bytes: Vec<u8> = (0..20_u8).map(|i| i.wrapping_mul(37) ^ 0x5a).collect();
        for at in 0..90 {
            for width in 0..=64_u8 {
                let want = (0..u64::from(width)).fold(0, |value, k| {
                    let bit = at + k;
                    value | u64::from(bytes[index(bit / 8)] >> (bit % 8) & 1) << k
                });
                if at + u64::from(width) <= 160 {
                    assert_eq!(bits(&bytes, at, width), want, "{width} bits at {at}");
                }
            }
        }
    }
}
