// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Elias–Fano coding of a non-decreasing sequence of `u64`, as `docs/spec/eg-adjacency.md`
//! § 2 defines it. Own implementation, safe code only, so that it builds for wasm32 and
//! runs under Miri. Select samples (the position of every 64th one) are rebuilt in
//! memory, never stored.

use everygraph_core::le::u64_at;
use everygraph_core::{index, par, usize_of, widen};

use super::encode::zeroed;

/// The rules that a stored sequence breaks, as both of its readers say them.
pub(super) const LENGTH: &str = "Elias–Fano part has the wrong length";
const ONES: &str = "Elias–Fano high part has the wrong number of ones";

/// Ones between two select samples.
const SAMPLE: usize = 64;

/// The number of low bits for `len` values up to `universe` (`len ≥ 1`).
fn low_bits(len: u64, universe: u64) -> u32 {
    let quotient = universe / len.max(1);
    if quotient < 2 {
        0
    } else {
        63 - quotient.leading_zeros()
    }
}

/// Bits of the low and of the high part of a sequence, or `None` past `u64`.
fn part_bits(len: u64, universe: u64) -> Option<(u64, u64)> {
    let l = low_bits(len, universe);
    Some((
        len.checked_mul(u64::from(l))?,
        len.checked_add(universe >> l)?,
    ))
}

/// Words of the low and of the high part of a sequence, or `None` if they would not
/// fit in memory on this target: a position in a part is a `usize`, so the bits of its
/// whole words must count in one.
fn stored_words(len: u64, universe: u64) -> Option<(usize, usize)> {
    let (low, high) = part_bits(len, universe)?;
    let words = |bits: u64| {
        let words = bits.div_ceil(64);
        usize::try_from(words.checked_mul(64)?).ok()?;
        usize::try_from(words).ok()
    };
    Some((words(low)?, words(high)?))
}

/// An Elias–Fano sequence in memory.
#[derive(Clone, Debug)]
pub(super) struct EliasFano {
    len: usize,
    l: u32,
    /// The stored low words and one zero word, so that a value may straddle two words.
    low: Vec<u64>,
    /// The stored high words and one zero word.
    high: Vec<u64>,
    /// `samples[k]`: bit position in `high` of the one of value `k · SAMPLE`.
    samples: Vec<usize>,
}

impl EliasFano {
    /// The sequence of the `len` values that `values` yields, for a universe known in
    /// advance, so that the values need not be held in memory; `None` if the parts
    /// cannot be allocated. `values` must yield at least `len` values, non-decreasing
    /// and at most `universe`; they are not checked, and those beyond the first `len`
    /// are ignored.
    ///
    /// It has no select samples, which only reads use: it holds its stored words and two more,
    /// and is only [written](Self::write).
    ///
    /// # Panics
    ///
    /// Its reads ([`get_pair`](Self::get_pair), [`iter_from`](Self::iter_from)) panic.
    pub(super) fn from_values(
        len: usize,
        universe: u64,
        values: impl IntoIterator<Item = u64>,
    ) -> Option<Self> {
        let len64 = widen(len);
        let l = low_bits(len64, universe);
        let (low_words, high_words) = stored_words(len64, universe)?;
        let zeros = |words: usize| zeroed(words.checked_add(1)?).ok();
        let (mut low, mut high) = (zeros(low_words)?, zeros(high_words)?);
        let mask = low_mask(l);
        let mut bit = 0usize;
        for (i, x) in par::watched(values.into_iter().take(len)).enumerate() {
            if l > 0 {
                let (word, shift) = (bit / 64, bit % 64);
                let v = x & mask;
                low[word] |= v << shift;
                if shift + usize_of(l) > 64 {
                    low[word + 1] |= v >> (64 - shift);
                }
                bit += usize_of(l);
            }
            let h = index(x >> l) + i;
            high[h / 64] |= 1 << (h % 64);
        }
        Some(Self {
            len,
            l,
            low,
            high,
            samples: Vec::new(),
        })
    }

    /// Bytes [`write`](Self::write) produces for `len` values up to `universe`, or
    /// `None` past `u64`. A size, the same on every target: whether this target can
    /// hold the sequence is [`stored_words`]'s answer.
    pub(super) fn stored_bytes(len: u64, universe: u64) -> Option<u64> {
        let (low, high) = part_bits(len, universe)?;
        // Each part has at most 2^58 words.
        Some((low.div_ceil(64) + high.div_ceil(64)) * 8)
    }

    /// Reads a sequence of `len` values up to `universe` from exactly the bytes that
    /// [`write`](Self::write) produces. Checks the structure (bit counts, zero padding),
    /// not the values.
    pub(super) fn read(bytes: &[u8], len: u64, universe: u64) -> Result<Self, &'static str> {
        let (low_words, high_words) = stored_words(len, universe).ok_or("too large")?;
        if bytes.len() != (low_words + high_words) * 8 {
            return Err(LENGTH);
        }
        let l = low_bits(len, universe);
        // With the room for the last word made first: a push past `collect`'s exact
        // capacity would double it.
        let words = |b: &[u8]| -> Vec<u64> {
            let mut v = Vec::with_capacity(b.len() / 8 + 1);
            v.extend(
                b.chunks_exact(8)
                    .map(|c| u64::from_le_bytes(c.try_into().expect("chunks of 8"))),
            );
            v.push(0);
            v
        };
        let (low_bytes, high_bytes) = bytes.split_at(low_words * 8);
        let (low, high) = (words(low_bytes), words(high_bytes));
        let len_usize = index(len);
        let low_used = len * u64::from(l);
        let high_used = len + (universe >> l);
        if !tail_is_zero(&low, low_used) || !tail_is_zero(&high, high_used) {
            return Err("Elias–Fano padding bits are not zero");
        }
        let ones: u64 = high.iter().map(|w| u64::from(w.count_ones())).sum();
        if ones != len {
            return Err(ONES);
        }
        let samples = build_samples(&high, len_usize);
        Ok(Self {
            len: len_usize,
            l,
            low,
            high,
            samples,
        })
    }

    /// Appends the stored form: the low words, then the high words, little-endian.
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        for w in &self.low[..self.low.len() - 1] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        for w in &self.high[..self.high.len() - 1] {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }

    /// Values `i` and `i + 1`.
    ///
    /// # Panics
    ///
    /// If `i + 1 >= len`.
    pub(super) fn get_pair(&self, i: usize) -> (u64, u64) {
        let mut it = self.iter_from(i);
        let a = it.next();
        let b = it.next();
        a.zip(b).expect("Elias–Fano pair out of range")
    }

    /// The values from `i` on.
    pub(super) fn iter_from(&self, i: usize) -> Iter<'_> {
        if i >= self.len {
            return Iter {
                ef: self,
                i: self.len,
                word: 0,
                bits: 0,
            };
        }
        let p = self.select(i);
        Iter {
            ef: self,
            i,
            word: p / 64,
            bits: self.high[p / 64] & (u64::MAX << (p % 64)),
        }
    }

    #[inline(always)]
    fn value(&self, i: usize, one_at: usize) -> u64 {
        let high = widen(one_at - i) << self.l;
        if self.l == 0 {
            return high;
        }
        let bit = i * usize_of(self.l);
        let (word, shift) = (bit / 64, bit % 64);
        let pair = u128::from(self.low[word]) | (u128::from(self.low[word + 1]) << 64);
        // Truncation intended: the low `l < 64` bits of the shifted pair.
        #[expect(clippy::cast_possible_truncation, reason = "masked to l < 64 bits")]
        let low = (pair >> shift) as u64 & low_mask(self.l);
        high | low
    }

    /// Bit position of the one of value `i < len`.
    fn select(&self, i: usize) -> usize {
        debug_assert!(!self.samples.is_empty(), "a read of an unsampled sequence");
        let start = self.samples[i / SAMPLE];
        let mut rank = i % SAMPLE;
        let mut word = start / 64;
        let mut bits = self.high[word] & (u64::MAX << (start % 64));
        loop {
            let ones = usize_of(bits.count_ones());
            if rank < ones {
                return word * 64 + select_in_word(bits, rank);
            }
            rank -= ones;
            word += 1;
            bits = self.high[word];
        }
    }
}

/// Where the values of a stored sequence are, so that a few of them are read where they lie:
/// the bit position in the high part of the one of every `STEP`-th value.
#[derive(Debug)]
pub(super) struct Places(Vec<u64>);

/// Values between two places: a read passes over the ones of half as many, about 160 words at
/// the most, and the places of 10^9 values take 2 MB.
const STEP: u64 = 4096;

/// A stored sequence of `len` values up to `universe`, read in place.
#[derive(Clone, Copy, Debug)]
pub(super) struct InPlace<'a> {
    low: &'a [u8],
    high: &'a [u8],
    l: u32,
    len: u64,
}

impl<'a> InPlace<'a> {
    /// The sequence that `bytes` store; `None` when their length is not its own.
    pub(super) fn new(bytes: &'a [u8], len: u64, universe: u64) -> Option<Self> {
        let (low_words, high_words) = stored_words(len, universe)?;
        let (low, high) = bytes.split_at_checked(low_words * 8)?;
        (high.len() == high_words * 8).then_some(Self {
            low,
            high,
            l: low_bits(len, universe),
            len,
        })
    }

    /// Bytes of the places of `len` values.
    pub(super) const fn places_bytes(len: u64) -> u64 {
        8 * len.div_ceil(STEP)
    }

    /// The places, by one pass over the high part; the rule that it breaks when it does not have
    /// a one for each value.
    pub(super) fn places(&self) -> Result<Places, &'static str> {
        let mut places = Vec::new();
        let most = usize::try_from(self.len.div_ceil(STEP)).map_err(|_| "too large")?;
        places.try_reserve_exact(most).map_err(|_| "too large")?;
        let mut seen = 0_u64;
        for (word, bits) in (0..).zip(self.high.chunks_exact(8)) {
            let bits = u64_at(bits, 0);
            let ones = u64::from(bits.count_ones());
            let next = seen.next_multiple_of(STEP);
            if next < seen + ones && places.len() < most {
                places.push(word * 64 + widen(select_in_word(bits, index(next - seen))));
            }
            seen += ones;
        }
        if seen != self.len {
            return Err(ONES);
        }
        Ok(Places(places))
    }

    /// Writes the values from `first` on to `out`; `None` where the ones end before.
    pub(super) fn read(&self, places: &Places, first: u64, out: &mut [u64]) -> Option<()> {
        let place = *places.0.get(index(first / STEP))?;
        let word_at = |word: usize| Some(u64_at(self.high.get(word * 8..word * 8 + 8)?, 0));
        let mut word = index(place / 64);
        let mut bits = word_at(word)? & (u64::MAX << (place % 64));
        // The ones before the one of `first`.
        let mut before = usize_of(u32::try_from(first % STEP).ok()?);
        loop {
            let ones = usize_of(bits.count_ones());
            if before < ones {
                break;
            }
            before -= ones;
            word += 1;
            bits = word_at(word)?;
        }
        for _ in 0..before {
            bits &= bits - 1;
        }
        for (i, out) in (first..).zip(out) {
            while bits == 0 {
                word += 1;
                bits = word_at(word)?;
            }
            let one = widen(word) * 64 + u64::from(bits.trailing_zeros());
            bits &= bits - 1;
            *out = one.checked_sub(i)? << self.l | self.low(i)?;
        }
        Some(())
    }

    /// The low bits of value `i`.
    fn low(&self, i: u64) -> Option<u64> {
        if self.l == 0 {
            return Some(0);
        }
        let bit = i.checked_mul(self.l.into())?;
        let (word, shift) = (index(bit / 64) * 8, bit % 64);
        let this = u64_at(self.low.get(word..word + 8)?, 0) >> shift;
        let next = if shift + u64::from(self.l) > 64 {
            u64_at(self.low.get(word + 8..word + 16)?, 0) << (64 - shift)
        } else {
            0
        };
        Some((this | next) & low_mask(self.l))
    }
}

/// Sequential access; each value costs a few instructions.
#[derive(Clone, Debug)]
pub(super) struct Iter<'a> {
    ef: &'a EliasFano,
    i: usize,
    word: usize,
    bits: u64,
}

impl Iterator for Iter<'_> {
    type Item = u64;

    #[inline(always)]
    fn next(&mut self) -> Option<u64> {
        if self.i >= self.ef.len {
            return None;
        }
        while self.bits == 0 {
            self.word += 1;
            self.bits = self.ef.high[self.word];
        }
        let p = self.word * 64 + usize_of(self.bits.trailing_zeros());
        self.bits &= self.bits - 1;
        let v = self.ef.value(self.i, p);
        self.i += 1;
        Some(v)
    }
}

fn build_samples(high: &[u64], len: usize) -> Vec<usize> {
    let mut samples = Vec::with_capacity(len.div_ceil(SAMPLE));
    let mut seen = 0usize;
    for (word, &bits) in high.iter().enumerate() {
        let ones = usize_of(bits.count_ones());
        let mut next = seen.div_ceil(SAMPLE) * SAMPLE;
        while next < seen + ones {
            samples.push(word * 64 + select_in_word(bits, next - seen));
            next += SAMPLE;
        }
        seen += ones;
    }
    samples
}

/// Position of the one of rank `r` (from 0) in `w`, which has more than `r` ones.
fn select_in_word(w: u64, r: usize) -> usize {
    // Ones per byte, then their running sums: byte k of `running` counts bytes 0..=k.
    let mut x = w - ((w >> 1) & 0x5555_5555_5555_5555);
    x = (x & 0x3333_3333_3333_3333) + ((x >> 2) & 0x3333_3333_3333_3333);
    x = (x + (x >> 4)) & 0x0f0f_0f0f_0f0f_0f0f;
    let running = x.wrapping_mul(0x0101_0101_0101_0101);
    let byte_sum = |k: usize| usize::from(running.to_le_bytes()[k]);
    let mut k = 0;
    while k < 7 && byte_sum(k) <= r {
        k += 1;
    }
    let before = if k == 0 { 0 } else { byte_sum(k - 1) };
    let mut byte = w.to_le_bytes()[k];
    for _ in before..r {
        byte &= byte - 1;
    }
    8 * k + usize_of(byte.trailing_zeros())
}

/// True if the stored words of `words` hold no one from bit `used` on. Those bits are in
/// word `used / 64`: the last stored word, or the zero word after the stored words.
fn tail_is_zero(words: &[u64], used: u64) -> bool {
    words[index(used / 64)] >> (used % 64) == 0
}

fn low_mask(l: u32) -> u64 {
    if l == 0 { 0 } else { u64::MAX >> (64 - l) }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sequence() -> impl Strategy<Value = Vec<u64>> {
        // Steps from 0 to huge, so that l ranges from 0 to about 52.
        (
            proptest::collection::vec(0u64..4, 1..300),
            0u32..52,
            proptest::bool::ANY,
        )
            .prop_map(|(steps, scale, start_zero)| {
                let mut acc = if start_zero { 0 } else { 1u64 << scale };
                steps
                    .into_iter()
                    .map(|s| {
                        acc += s << scale;
                        acc
                    })
                    .collect()
            })
    }

    /// The stored bytes of `values`, their number and the last.
    fn written(values: &[u64]) -> (Vec<u8>, u64, u64) {
        let universe = *values.last().unwrap();
        let sequence = EliasFano::from_values(values.len(), universe, values.iter().copied());
        let mut bytes = Vec::new();
        sequence.unwrap().write(&mut bytes);
        (bytes, values.len() as u64, universe)
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(if cfg!(miri) { 4 } else { 256 }))]

        #[test]
        fn every_access_path_returns_the_values(values in sequence()) {
            let (bytes, len, universe) = written(&values);
            let ef = EliasFano::read(&bytes, len, universe).unwrap();
            prop_assert_eq!(ef.iter_from(0).collect::<Vec<_>>(), values.clone());
            for (i, &x) in values.iter().enumerate() {
                prop_assert_eq!(ef.iter_from(i).next(), Some(x));
                if i + 1 < values.len() {
                    prop_assert_eq!(ef.get_pair(i), (x, values[i + 1]));
                }
            }
            prop_assert_eq!(ef.iter_from(values.len()).next(), None);
        }

        #[test]
        fn read_rejects_every_single_bit_flip_or_accepts_a_valid_sequence(
            values in sequence(), flip in any::<prop::sample::Index>()
        ) {
            let (mut bytes, len, universe) = written(&values);
            if bytes.is_empty() {
                return Ok(());
            }
            let bit = flip.index(bytes.len() * 8);
            bytes[bit / 8] ^= 1 << (bit % 8);
            // A flipped low bit is a different, structurally valid sequence; a flipped
            // high or padding bit changes the count of ones or a padding bit.
            if let Ok(back) = EliasFano::read(&bytes, len, universe) {
                prop_assert_eq!(back.iter_from(0).count(), values.len());
            }
            prop_assert!(EliasFano::read(&bytes[..bytes.len() - 1], len, universe).is_err());
        }
    }

    /// Values that are read in place are those of the sequence, from any of them on, across
    /// words and across places; and a stored form with a one more or less has no places.
    #[test]
    fn values_are_read_in_place() {
        for (gap, len) in [
            (1, 9000),
            (2, 4096),
            (3, 4097),
            (700, 9001),
            (1 << 40, 5000),
        ] {
            let values: Vec<u64> = (0..len).map(|i| i * gap + (i * i) % gap).collect();
            let (mut bytes, len, universe) = written(&values);
            let sequence = InPlace::new(&bytes, len, universe).unwrap();
            let places = sequence.places().unwrap();
            assert_eq!(8 * places.0.len() as u64, InPlace::places_bytes(len));
            for first in [0, 1, 63, 64, 4095, 4096, 4097, 8192, len - 1] {
                let Some(expected @ [_, ..]) = values.get(index(first)..) else {
                    continue;
                };
                let mut read = vec![0; expected.len()];
                sequence.read(&places, first, &mut read).unwrap();
                assert_eq!(read, expected, "from {first} on, by {gap}");
                let mut past = vec![0; expected.len() + 1];
                assert_eq!(sequence.read(&places, first, &mut past), None);
            }
            assert!(InPlace::new(&bytes[8..], len, universe).is_none());
            let last = bytes.len() - 8;
            bytes[last] ^= 1;
            let sequence = InPlace::new(&bytes, len, universe).unwrap();
            assert_eq!(sequence.places().err(), Some(ONES));
        }
    }

    #[test]
    fn select_in_word_matches_the_slow_way() {
        for w in [1u64, 0x8000_0000_0000_0000, u64::MAX, 0xF0F0_0000_0101_8001] {
            let ones: Vec<usize> = (0..64).filter(|b| w >> b & 1 == 1).collect();
            for (r, &pos) in ones.iter().enumerate() {
                assert_eq!(select_in_word(w, r), pos, "w {w:#x} r {r}");
            }
        }
    }

    /// A part whose bits a `usize` cannot count is refused before anything is allocated,
    /// read or written: a high part of 2^32 + 64 bits, a low part of 2^32, and a high
    /// part of 2^32 − 1 bits, whose last word ends at bit 2^32. Each has fewer than 2^32
    /// words, and fits a 64-bit target; a part of 2^32 − 64 bits, low or high, fits
    /// both. The size of each is the same on every target.
    #[test]
    fn a_part_with_more_bits_than_a_usize_counts_is_refused() {
        let shapes = [
            (1_u64 << 31, (1_u64 << 31) + 64, (1_u64 << 29) + 8),
            (1 << 27, 1 << 59, (1 << 29) + (1 << 25)),
            (u64::from(u32::MAX), 0, 1 << 29),
        ];
        for (len, universe, bytes) in shapes {
            let fits = cfg!(target_pointer_width = "64");
            assert_eq!(stored_words(len, universe).is_some(), fits, "{len}");
            assert_eq!(EliasFano::stored_bytes(len, universe), Some(bytes));
            #[cfg(target_pointer_width = "32")]
            {
                assert_eq!(EliasFano::read(&[], len, universe).err(), Some("too large"));
                let none = std::iter::empty();
                assert!(EliasFano::from_values(index(len), universe, none).is_none());
            }
        }
        let words = (1 << 26) - 1;
        let high = u64::from(u32::MAX) - 63;
        assert_eq!(stored_words(high, 0), Some((0, words)));
        let low = (1 << 27) - 2;
        assert_eq!(stored_words(low, low << 32), Some((words, 1 << 22)));
    }

    #[test]
    fn low_bits_is_floor_log2_of_the_mean_gap() {
        assert_eq!(low_bits(1, 0), 0);
        assert_eq!(low_bits(10, 19), 0);
        assert_eq!(low_bits(10, 20), 1);
        assert_eq!(low_bits(10, 39), 1);
        assert_eq!(low_bits(10, 40), 2);
        assert_eq!(low_bits(1, u64::MAX), 63);
    }
}
