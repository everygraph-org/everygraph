// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The lengths of a set of keys, as the model of the dictionary's passes takes them
//! (`build::hashed_least`): their count and bytes by bit length, so that the bytes of
//! the longest keys a pass can receive are bounded whatever their order. A
//! [`KeySketch`] gives them for the distinct keys of a whole input, as it is read.

use everygraph_core::widen;

use super::build::{above, below, ceil_sqrt, mean_at_most};

/// A key of `len` bytes is counted in bin `bit length of len`: 0 to 17 (65,536 bytes).
const BINS: usize = 18;

/// The keys of one bin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bin {
    keys: u64,
    bytes: u64,
    longest: u64,
}

/// The lengths of a set of keys, normalized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeyLengths {
    bins: [Bin; BINS],
}

fn bin(len: u64) -> usize {
    usize::try_from(u64::BITS - len.leading_zeros())
        .unwrap_or(BINS - 1)
        .min(BINS - 1)
}

/// `value × num / den`, rounded up.
fn ratio(value: u64, num: u64, den: u64) -> u64 {
    let r = (u128::from(value) * u128::from(num)).div_ceil(u128::from(den.max(1)));
    u64::try_from(r).unwrap_or(u64::MAX)
}

impl KeyLengths {
    /// `keys` keys of `len` bytes each.
    pub(crate) fn uniform(keys: u64, len: u64) -> Self {
        let mut lengths = Self::default();
        if keys > 0 {
            lengths.bins[bin(len)] = Bin {
                keys,
                bytes: keys * len,
                longest: len,
            };
        }
        lengths
    }

    /// Counts a key of `len` bytes.
    pub(crate) fn add(&mut self, len: u64) {
        let b = &mut self.bins[bin(len)];
        b.keys += 1;
        b.bytes += len;
        b.longest = b.longest.max(len);
    }

    /// Counts the keys of `other` too.
    pub(crate) fn merge(&mut self, other: &Self) {
        for (b, o) in self.bins.iter_mut().zip(&other.bins) {
            b.keys += o.keys;
            b.bytes += o.bytes;
            b.longest = b.longest.max(o.longest);
        }
    }

    pub(crate) fn keys(&self) -> u64 {
        self.bins.iter().map(|b| b.keys).sum()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bins.iter().map(|b| b.bytes).sum()
    }

    /// Bytes of a key on average, rounded up.
    pub(crate) fn mean(&self) -> u64 {
        self.bytes().div_ceil(self.keys().max(1))
    }

    /// The most bytes a key of bin `i` is taken to hold where the bin is not taken
    /// whole: the longest key read when the bin holds it, else the most of the bin. A
    /// bound that only grows as keys are added or made longer, as a key that leaves the
    /// bin for a longer one does not lower it.
    fn most(&self, i: usize) -> u64 {
        let top = self.bins.iter().map(|b| b.longest).max().unwrap_or(0);
        if i == BINS - 1 {
            top
        } else {
            top.min((1 << i) - 1)
        }
    }

    /// The most bytes `m` of the keys hold: those of the `m` longest. A bin taken in part
    /// gives at most [`most`](Self::most) a key, and its keys left hold at least its
    /// lowest length each. More keys, or longer ones, never give less.
    pub(crate) fn longest(&self, m: u64) -> u64 {
        let mut left = m;
        let mut bytes = 0;
        for (i, b) in self.bins.iter().enumerate().rev() {
            if left == 0 {
                break;
            }
            let taken = left.min(b.keys);
            bytes += if taken == b.keys {
                b.bytes
            } else {
                let lowest = (1_u64 << i) >> 1;
                let rest = b.bytes.saturating_sub((b.keys - taken) * lowest);
                (taken * self.most(i)).min(rest.max(taken * lowest))
            };
            left -= taken;
        }
        bytes
    }

    /// These lengths for `keys` keys: each bin's keys and bytes in proportion.
    pub(crate) fn scaled(&self, keys: u64) -> Self {
        let n = self.keys();
        let mut out = *self;
        if n == 0 || n == keys {
            return out;
        }
        for b in &mut out.bins {
            b.keys = ratio(b.keys, keys, n);
            b.bytes = ratio(b.bytes, keys, n);
        }
        out
    }

    /// The keys and the bytes of a share of the keys, each in it with probability
    /// `1 / d` (by its hash), four standard deviations above their mean: the bytes have
    /// a variance of at most `Σ len² (1/d) (1 − 1/d)`, and at most the longest keys of
    /// that count. The keys of a bin between its lowest length `l` and `c`, its
    /// [`most`](Self::most), hold at most `Σ len² ≤ c (bytes − keys l) + l bytes`.
    pub(crate) fn share(&self, d: u64) -> (u64, u64) {
        let (n, total) = (self.keys(), self.bytes());
        if d <= 1 {
            return (n, total);
        }
        let keys = above(n / d).min(n);
        let squares: u128 = self
            .bins
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let lowest = (1_u64 << i) >> 1;
                let above = b.bytes.saturating_sub(b.keys * lowest);
                u128::from(self.most(i)) * u128::from(above)
                    + u128::from(lowest) * u128::from(b.bytes)
            })
            .sum();
        let deviation = u64::try_from((squares * u128::from(d - 1)).isqrt() / u128::from(d) + 1)
            .unwrap_or(u64::MAX);
        let bytes = total
            .div_ceil(d)
            .saturating_add(deviation.saturating_mul(4))
            .saturating_add(self.longest(4));
        (keys, bytes.min(self.longest(keys)))
    }
}

/// Keys a [`KeySketch`] keeps: the distinct keys of the smallest hashes.
const SKETCH_KEYS: usize = 4096;
/// Entries a [`KeySketch`] takes before it sorts them in with the ones it keeps.
const SKETCH_PENDING: usize = 1024;
/// The low bits of a sketch's entry that hold the key's length.
const LENGTH: u64 = (1 << 17) - 1;
/// What a [`KeySketch`] holds: its entries and the lengths of the keys read.
pub(crate) const SKETCH_BYTES: u64 =
    ((SKETCH_KEYS + SKETCH_PENDING) * 8 + size_of::<KeyLengths>()) as u64;

/// The distinct keys of an input as it is read, and their lengths: the
/// [`SKETCH_KEYS`] keys of the smallest hashes (a "k minimum values" sketch, Bar-Yossef et
/// al., 2002), each a hash with its length in its low bits, and the count, bytes and
/// longest of every key read in each length bin. What it gives depends on the keys alone,
/// not on how they are spread over the sketches merged, nor on their order: the same at
/// any thread count and any budget.
///
/// Its figures beyond the keys it keeps are a likelihood bound: they hold four standard
/// deviations above for keys whose hashes are independent of how they were chosen. Keys
/// chosen against the hash can make them too low; [`agrees`](Self::agrees) checks them
/// against an independent sample, and the keys read bound them whatever the keys
/// ([`read`](Self::read)).
#[derive(Clone, Debug, Default)]
pub(crate) struct KeySketch {
    /// The entries kept, sorted and distinct, at most [`SKETCH_KEYS`], then the ones taken
    /// since, at most [`SKETCH_PENDING`].
    entries: Vec<u64>,
    /// The entries kept, at the front.
    kept: usize,
    /// Every key counted, as often as it was; on the heap, so that a worker's state stays
    /// small. None in an empty sketch, which counts nothing.
    read: Option<Box<KeyLengths>>,
}

impl KeySketch {
    /// An empty sketch, with room for every entry it takes.
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::with_capacity(SKETCH_KEYS + SKETCH_PENDING),
            kept: 0,
            read: Some(Box::default()),
        }
    }

    /// The entries it has room for.
    pub(crate) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    /// Counts a key of hash `hash` and `len` bytes. An entry is moved a bounded number of
    /// times whatever the order of the keys: entries taken wait until
    /// [`SKETCH_PENDING`] have come, then are sorted in.
    pub(crate) fn add(&mut self, hash: u64, len: u64) {
        if let Some(read) = &mut self.read {
            read.add(len);
        }
        let entry = hash & !LENGTH | len.min(LENGTH);
        let kept = &self.entries[..self.kept];
        if self.kept == SKETCH_KEYS && kept.last().is_some_and(|&l| entry >= l)
            || kept.binary_search(&entry).is_ok()
        {
            return;
        }
        self.entries.push(entry);
        if self.entries.len() == SKETCH_KEYS + SKETCH_PENDING {
            self.settle();
        }
    }

    /// Sorts the entries taken in with the ones kept: [`distinct`](Self::distinct) and
    /// [`agrees`](Self::agrees) read a settled sketch.
    pub(crate) fn settle(&mut self) {
        self.entries.sort_unstable();
        self.entries.dedup();
        self.entries.truncate(SKETCH_KEYS);
        self.kept = self.entries.len();
    }

    /// Counts the keys of `other` too, through `spare`, a buffer of [`SKETCH_KEYS`]
    /// entries.
    pub(crate) fn merge(&mut self, other: &mut Self, spare: &mut Vec<u64>) {
        self.settle();
        other.settle();
        spare.clear();
        let (mut a, mut b) = (
            self.entries.iter().peekable(),
            other.entries.iter().peekable(),
        );
        while spare.len() < SKETCH_KEYS {
            let next = match (a.peek(), b.peek()) {
                (Some(&&x), Some(&&y)) if x <= y => {
                    if x == y {
                        b.next();
                    }
                    a.next();
                    x
                }
                (_, Some(&&y)) => {
                    b.next();
                    y
                }
                (Some(&&x), None) => {
                    a.next();
                    x
                }
                (None, None) => break,
            };
            spare.push(next);
        }
        std::mem::swap(&mut self.entries, spare);
        self.kept = self.entries.len();
        if let (Some(read), Some(other)) = (&mut self.read, &other.read) {
            read.merge(other);
        }
    }

    /// Whether it kept every distinct key counted: its figures are then exact.
    pub(crate) fn kept_all(&self) -> bool {
        self.entries.len() < SKETCH_KEYS
    }

    /// Every key counted, as often as it was: a bound of the distinct keys and their
    /// lengths that holds whatever the keys.
    pub(crate) fn read(&self) -> KeyLengths {
        self.read.as_deref().copied().unwrap_or_default()
    }

    /// The distinct keys counted and their lengths: exact when the sketch kept all of
    /// them; else a likelihood bound, four standard deviations above. The count then
    /// follows from the largest hash kept: the keys expected below it are at most the
    /// mean that the `k` kept are four standard deviations below
    /// ([`mean_at_most`]), `(k + 4 √(k + 4) + 8) · 2^64 / h_k`. The keys of each bin
    /// take the same bound of those kept in it, as a share of the count: a bin with no
    /// key kept may hold 16 keys in 4,096. Their bytes are as many keys of the mean
    /// length kept in the bin, four standard deviations above, at most of its longest
    /// key. No figure is above the keys read.
    pub(crate) fn distinct(&self) -> (u64, KeyLengths) {
        debug_assert_eq!(self.kept, self.entries.len(), "a settled sketch");
        let read = self.read();
        let mut kept = KeyLengths::default();
        for &e in &self.entries {
            kept.add(e & LENGTH);
        }
        let Some(&last) = self.entries.get(SKETCH_KEYS - 1) else {
            return (widen(self.entries.len()), kept);
        };
        let k = widen(SKETCH_KEYS);
        let keys = u64::try_from(
            (u128::from(mean_at_most(k)) << 64) / u128::from((last & !LENGTH).max(1)),
        )
        .unwrap_or(u64::MAX)
        .min(read.keys());
        let mut lengths = KeyLengths::default();
        for (i, ((b, k_bin), read)) in lengths
            .bins
            .iter_mut()
            .zip(kept.bins)
            .zip(read.bins)
            .enumerate()
        {
            if read.keys == 0 {
                continue;
            }
            let count = ratio(keys, mean_at_most(k_bin.keys), k).min(read.keys);
            // The mean length kept, four standard deviations above: the lengths of a bin
            // lie within its range.
            let range = read.longest.saturating_sub((1 << i) >> 1);
            let bytes = if k_bin.keys > 0 {
                ratio(k_bin.bytes, count, k_bin.keys).saturating_add(ratio(
                    count,
                    2 * range,
                    ceil_sqrt(k_bin.keys),
                ))
            } else {
                u64::MAX
            };
            *b = Bin {
                keys: count,
                bytes: bytes
                    .min(count.saturating_mul(read.longest))
                    .min(read.bytes),
                longest: read.longest,
            };
        }
        (keys, lengths)
    }

    /// Whether the sketch agrees with `sampled`, the distinct keys whose hashes put them
    /// in a share of `1 / d` independent of the sketch's hashes: the hashes it keeps
    /// spread evenly below the largest, and the sample holds no more keys, nor keys or
    /// bytes of any bin, than [`distinct`](Self::distinct) gives for its share, four
    /// standard deviations above. Keys chosen so that the sketch counts too few fail it,
    /// unless they are chosen against the sample's hashes too. A sketch that kept every
    /// key agrees.
    pub(crate) fn agrees(&self, sampled: &KeyLengths, d: u64) -> bool {
        let (keys, lengths) = self.distinct();
        let Some(&last) = self.entries.get(SKETCH_KEYS - 1) else {
            return true;
        };
        // Below half the largest hash kept, half the others, as a binomial count.
        let half = (last & !LENGTH) / 2;
        let lower = widen(self.entries.partition_point(|&e| e & !LENGTH < half));
        let mean = widen(SKETCH_KEYS - 1) / 2;
        if !(below(mean)..=above(mean)).contains(&lower) || sampled.keys() > above(keys.div_ceil(d))
        {
            return false;
        }
        lengths
            .bins
            .iter()
            .zip(&sampled.bins)
            .enumerate()
            .all(|(i, (b, s))| {
                let mut one = KeyLengths::default();
                one.bins[i] = *b;
                let (keys, bytes) = one.share(d);
                s.keys <= keys && s.bytes <= bytes
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::hash::KeyHash;
    use super::*;

    #[test]
    fn the_longest_keys_bound_any_choice_of_that_many() {
        let mut lengths = KeyLengths::default();
        for len in [3, 5, 7, 500, 501, 9] {
            lengths.add(len);
        }
        assert_eq!(lengths.longest(2), 1001);
        assert_eq!(lengths.longest(3), 1001 + 9);
        assert_eq!(lengths.longest(6), lengths.bytes());
        assert_eq!(lengths.longest(60), lengths.bytes());
        // Within a bin, the longest key bounds the others.
        assert_eq!(lengths.longest(4), 1001 + 9 + 7);
        // A bin taken in part: its keys left hold at least its lowest length each (64
        // for 64 to 127 bytes, 4 for 4 to 7), so the ones taken hold no more than the
        // rest; and at most its longest key each, or the most of the bin (7).
        let mut lengths = KeyLengths::default();
        for len in [64, 64, 64, 100, 5, 6, 7] {
            lengths.add(len);
        }
        let longest: Vec<u64> = (0..=8).map(|m| lengths.longest(m)).collect();
        assert_eq!(longest, [0, 100, 164, 228, 292, 299, 306, 310, 310]);
        assert_eq!(lengths.mean(), 45);
    }

    #[test]
    fn a_share_of_keys_of_one_length_is_the_count_above_its_mean() {
        let lengths = KeyLengths::uniform(1 << 20, 8);
        let (keys, bytes) = lengths.share(1 << 10);
        assert_eq!(keys, above(1 << 10));
        // 8 × (1024 + 4 √1024 + 4), within the rounding of the deviation.
        assert!((8 * above(1 << 10)..8 * above(1 << 10) + 16).contains(&bytes));
        assert_eq!(lengths.share(1), (1 << 20, 8 << 20));
        // Two lengths: 4,000 keys of 100 bytes and 4,000 of 20, a share of 1 in 16. The
        // keys: 500 + 4 √500 + 4. The bytes: their mean, 30,000; four deviations of
        // 1,565, from `Σ len²` at most 100 × (400,000 − 4,000 × 64) + 64 × 400,000 for the
        // first and 31 × (80,000 − 4,000 × 16) + 16 × 80,000 for the second, times 15 / 16²;
        // and the four longest keys.
        let mut two = KeyLengths::uniform(4_000, 100);
        two.merge(&KeyLengths::uniform(4_000, 20));
        assert_eq!(two.share(16), (596, 30_000 + 4 * 1_565 + 400));
    }

    /// A hash for key `i`: the splitmix64 finalizer.
    fn hash(i: u64) -> u64 {
        let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The sketch of the keys `0..n` of lengths `len`, as `keep` keeps them, spread over
    /// four sketches, each key seen once or twice, one sketch taking its keys in
    /// decreasing order of their hashes; and the lengths of the keys kept whose
    /// independent hash puts them in a sample of 1 in 1,024.
    fn sketched(
        n: u64,
        len: impl Fn(u64) -> u64,
        keep: impl Fn(u64) -> bool,
    ) -> (KeySketch, KeyLengths) {
        let mut parts = [(); 4].map(|()| KeySketch::new());
        let mut last: Vec<u64> = (0..n).filter(|&i| i % 4 == 3 && keep(i)).collect();
        last.sort_unstable_by_key(|&i| std::cmp::Reverse(hash(i)));
        let others = (0..n).chain((0..n).step_by(3)).filter(|i| i % 4 != 3);
        for i in others.filter(|&i| keep(i)).chain(last) {
            parts[usize::try_from(i % 4).unwrap()].add(hash(i), len(i));
        }
        let mut sketch = KeySketch::new();
        let mut spare = Vec::with_capacity(SKETCH_KEYS);
        for part in parts.iter_mut().rev() {
            sketch.merge(part, &mut spare);
        }
        let mut sampled = KeyLengths::default();
        for i in (0..n).filter(|&i| keep(i) && hash(!i).trailing_zeros() >= 10) {
            sampled.add(len(i));
        }
        (sketch, sampled)
    }

    /// A sketch bounds the distinct keys of any input and their lengths, whatever the
    /// sketches its keys were spread over, however often each is seen and in whatever
    /// order: the count, the keys of each bin and the bytes of the longest keys are at
    /// least the input's, and exact while it keeps every key; the count is at most 15 %
    /// above, and no figure is above the keys read. It agrees with an independent
    /// sample. Inputs: a few short keys; many, with a few hundred keys of 500 bytes among
    /// them, also first, the order a phase-C bucket may take them in.
    #[test]
    fn a_sketch_bounds_the_distinct_keys_and_their_lengths() {
        for (n, long) in [
            (1_000, 0),
            (4_096, 300),
            (5_000, 300),
            (60_000, 300),
            (300_000, 700),
        ] {
            let len = |i: u64| if i < long { 500 } else { 6 + i % 9 };
            let mut exact = KeyLengths::default();
            for i in 0..n {
                exact.add(len(i));
            }
            let (sketch, sampled) = sketched(n, len, |_| true);
            let (keys, lengths) = sketch.distinct();
            assert!(sketch.agrees(&sampled, 1 << 10), "{n} keys");
            if n < widen(SKETCH_KEYS) {
                assert!(sketch.kept_all());
                assert_eq!((keys, lengths), (n, exact), "{n} keys");
                continue;
            }
            assert!((n..=n + n * 15 / 100).contains(&keys), "{n} keys: {keys}");
            for ((b, e), r) in lengths
                .bins
                .iter()
                .zip(&exact.bins)
                .zip(&sketch.read().bins)
            {
                assert!(
                    b.keys >= e.keys && b.longest == e.longest,
                    "{n} keys: {b:?} {e:?}"
                );
                assert!(
                    b.keys <= r.keys && b.bytes <= r.bytes,
                    "{n} keys: {b:?} {r:?}"
                );
            }
            for m in [1, long, long + 1, n / 1_000, n / 10] {
                assert!(
                    lengths.longest(m) >= exact.longest(m),
                    "{n} keys, {m} longest"
                );
            }
        }
    }

    /// Keys chosen against the sketch's hash make it count too few, and it disagrees
    /// with the sample: keys whose hash has its top bit set (the hashes kept crowd
    /// above half the largest; the sample holds more keys than the count allows), and
    /// one key in six of 1,000 bytes, those whose hash is in the lowest 1/32 left out
    /// (no long key is kept: the sample holds more of them than the sketch's bin).
    #[test]
    fn a_sketch_of_keys_chosen_against_its_hash_disagrees_with_its_sample() {
        let short = |i: u64| 6 + i % 9;
        let (sketch, sampled) = sketched(150_000, short, |i| hash(i) >> 63 == 1);
        assert!(sketch.distinct().0 < 10_000);
        assert!(!sketch.agrees(&sampled, 1 << 10));
        let len = |i: u64| if i.is_multiple_of(6) { 1_000 } else { short(i) };
        let hidden = |i: u64| !i.is_multiple_of(6) || hash(i) >> 59 != 0;
        let (sketch, sampled) = sketched(300_000, len, hidden);
        assert!(sketch.distinct().1.bins[bin(1_000)].keys < 2_000);
        assert!(!sketch.agrees(&sampled, 1 << 10));
    }

    /// A sketch bounds a bin it keeps few keys of, or none, under the dictionary's hash:
    /// 16,384 keys `n<p>_<i>`, 24 of them of 300 bytes, of which a sketch keeps 6 on
    /// average, each read twice, under 3,000 prefixes `p`. Under every prefix the count
    /// and each bin's keys and bytes are at least the input's; under some of them the
    /// sketch keeps no long key, where a bound of 4 keys in 4,096 for such a bin counts
    /// 17 of the 24.
    #[test]
    fn a_sketch_bounds_a_bin_it_keeps_no_key_of() {
        use std::io::Write;
        let (n, long) = (16_384_u64, 24);
        let mut none = 0;
        let mut key = Vec::new();
        for prefix in 0..3_000 {
            let mut sketch = KeySketch::new();
            let mut exact = KeyLengths::default();
            for i in 0..n {
                key.clear();
                write!(key, "n{prefix}_{i}").unwrap();
                if i.is_multiple_of(n / long) {
                    key.resize(300, b'x');
                }
                let (hash, len) = (KeyHash::of(&key, 0).hi, widen(key.len()));
                sketch.add(hash, len);
                sketch.add(hash, len);
                exact.add(len);
            }
            sketch.settle();
            let (keys, lengths) = sketch.distinct();
            assert!(keys >= n, "prefix {prefix}: {keys}");
            for (b, e) in lengths.bins.iter().zip(&exact.bins) {
                assert!(
                    b.keys >= e.keys && b.bytes >= e.bytes,
                    "prefix {prefix}: {b:?} {e:?}"
                );
            }
            none += u32::from(sketch.entries.iter().all(|e| e & LENGTH != 300));
        }
        assert!(none > 0);
    }

    /// Counts that follow hashes are taken four standard deviations above and below
    /// their mean at every mean, small ones too; and a mean is bounded from its count by
    /// the mean that count is four standard deviations below: a count of none, which a
    /// mean of 6 gives one time in 400, bounds the mean at 16.
    #[test]
    #[allow(clippy::cast_precision_loss, reason = "means below 2^20")]
    fn four_deviations_hold_at_small_means() {
        for mean in 0_u64..1 << 20 {
            let deviations = 4.0 * (mean as f64).sqrt() + 4.0;
            assert!(above(mean) as f64 >= mean as f64 + deviations, "{mean}");
            assert!(
                below(mean) as f64 <= (mean as f64 - deviations).max(0.0),
                "{mean}"
            );
            let most = mean_at_most(mean) as f64;
            assert!(most - 4.0 * most.sqrt() >= mean as f64, "{mean}");
        }
        assert_eq!(above(7), 7 + 4 * 3 + 4);
        assert_eq!((mean_at_most(0), mean_at_most(5)), (16, 5 + 4 * 3 + 8));
    }
}
