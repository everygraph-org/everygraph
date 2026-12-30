// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226, step B, on one stage: what the passes of the hashed form hold, each
//! thing once. The plan sums the terms over the passes in which they live, and the passes
//! reserve through the same functions: from what is there, where the plan has a bound of it.

use everygraph_core::{Rounding, widen};

use super::needs::{Passes, hashed_resident, part_bits_range};
use super::phases::{UNIT_ENTRY, bucket_bytes, located_header};
use super::{
    BUCKET_SMALL, HASH_FUNCTION, READ_WINDOW, SKETCH_BYTES, WORKER_BASE, above, mean_at_most,
};
use crate::ids::IdOrder;
use crate::ids::hash::{FINE_BITS, KeyHash};
use crate::ids::mphf::Part;
use crate::ids::scratch::{Buf, WRITE_BUFFER};
use crate::ids::table::KeyTable;

pub(super) const SAMPLE: &str = "id dictionary sample";
pub(super) const BUFFERS: &str = "id dictionary write buffers";
pub(super) const BUCKET: &str = "id dictionary order bucket";
const RANGE: &str = "id dictionary scatter";

/// The passes, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pass {
    /// The samples of the workers merged.
    Merge,
    /// Phase B, a unit read, then its keys solved and sent to their buckets.
    Read,
    Solve,
    /// Phase C.
    Sort,
    /// Phase D.
    Place,
}

use Pass::{Merge, Place, Read, Solve, Sort};
pub(super) const PASSES: [Pass; 5] = [Merge, Read, Solve, Sort, Place];
const FROM_UNITS: &[Pass] = &[Read, Solve, Sort, Place];

/// The run comes to `pass`: a ledger of the tests reads it.
pub(super) fn at(pass: Pass) {
    #[cfg(test)]
    NOW.store(pass as usize, std::sync::atomic::Ordering::SeqCst);
    let _ = pass;
}

#[cfg(test)]
static NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Something that the passes hold: what it is reserved under, its bytes, and when.
#[derive(Clone, Copy, Debug)]
pub(super) struct Term {
    pub(super) name: &'static str,
    pub(super) purpose: &'static str,
    pub(super) bytes: u64,
    pub(super) passes: &'static [Pass],
    /// More of it is taken while there is room: a round runs as many tasks as fit.
    pub(super) elastic: bool,
}

/// Blocks of memory, each rounded to its pages: those that are there, or any `count` of them
/// that take `bytes` bytes together.
#[derive(Clone, Copy, Debug)]
pub(super) enum Blocks<'a> {
    Each(&'a [u64]),
    Any { count: u64, bytes: u64 },
}

impl Blocks<'_> {
    fn bytes(self, rounding: Rounding) -> u64 {
        match self {
            Self::Each(blocks) => blocks.iter().map(|&b| rounding.block(b)).sum(),
            Self::Any { count, bytes } => bytes + rounding.most_of(count, bytes),
        }
    }
}

/// The write buffers of `writers` files, and their entries in the lists of the phases.
pub(super) fn buffers(writers: u64) -> u64 {
    writers * widen(WRITE_BUFFER)
}

pub(super) fn entries(writers: u64) -> u64 {
    writers * widen(BUCKET_SMALL)
}

/// The first id of each of `units` units, and the end.
pub(super) fn unit_bases(units: u64) -> u64 {
    (units + 1) * widen(size_of::<u32>())
}

/// What a task of phase B holds once the keys of its unit are known, beside their table: the
/// parts solved, and the hashes sorted by part with the solver's memory for the largest, or then
/// the records for phase C in their place; and the lists of both.
pub(super) struct Unit<'a> {
    pub(super) hashes: Blocks<'a>,
    pub(super) records: Blocks<'a>,
    /// The keys of the largest part.
    pub(super) largest: u32,
    /// The bytes of the parts.
    pub(super) solved: u64,
    pub(super) parts: u64,
    pub(super) buckets: u64,
}

impl Unit<'_> {
    pub(super) fn bytes(&self, rounding: Rounding) -> u64 {
        let buf = widen(size_of::<Buf<u8>>());
        let solving = self.hashes.bytes(rounding) + Part::solver_bytes(self.largest, rounding);
        // The size and the first id of each part; the size, the buffer and the count of each
        // bucket.
        let lists = self.parts * (buf + 4 + 4) + self.buckets * (8 + buf + 8);
        solving.max(self.records.bytes(rounding)) + self.solved + lists
    }
}

impl Passes<'_> {
    /// What the passes hold at the most with phase C in `buckets` buckets, `between` keys of the
    /// sample between two of them, and phase D in `ranges` ranges of at most `range_keys` keys
    /// ([`split`](Self::split)).
    pub(super) fn terms(&self, [buckets, between, ranges, range_keys]: [u64; 4]) -> [Term; 12] {
        let (lengths, rounding) = (self.lengths, self.rounding);
        let keys = lengths.keys();
        // The fewer parts a smaller sample gives make the larger units.
        let bits = self.sample.bits();
        let (fewest, most) = bits.map_or_else(|| part_bits_range(keys), |bits| (bits, bits));
        let (parts, units) = (1_u64 << fewest, 1_u64 << fewest.min(FINE_BITS));
        let (unit_keys, unit_bytes, part_keys, bucket_keys) = if self.anywhere {
            (keys, lengths.bytes(), keys, keys)
        } else {
            let (unit_keys, unit_bytes) = lengths.share(units);
            // The keys between two of the sample: 1,024 times the most the mean of that count is.
            let bucket_keys = mean_at_most(between) << super::SAMPLE_BITS;
            let part_keys = above(keys / parts).min(keys);
            (unit_keys, unit_bytes, part_keys, bucket_keys.min(keys))
        };
        let part_keys = u32::try_from(part_keys).unwrap_or(u32::MAX);
        let header = widen(located_header(IdOrder::FirstAppearance, None));
        let (table, growing) = KeyTable::bytes_for(unit_keys, unit_bytes);
        let unit = Unit {
            hashes: Blocks::Any {
                count: parts / units,
                bytes: unit_keys * widen(size_of::<KeyHash>()),
            },
            records: Blocks::Any {
                count: buckets + 1,
                bytes: unit_keys * header + unit_bytes,
            },
            largest: part_keys,
            solved: parts / units * Part::bytes_for(part_keys),
            parts: parts / units,
            buckets: buckets + 1,
        };
        let longest = lengths.longest(bucket_keys);
        let bucket = [
            bucket_keys * header + longest,
            bucket_keys,
            longest,
            bucket_keys,
        ];
        let merged = KeyTable::bytes_for(self.sampled.0, self.sampled.1).1;
        let window = widen(READ_WINDOW);
        let term = |name, purpose, bytes, passes| Term {
            name,
            purpose,
            bytes,
            passes,
            elastic: false,
        };
        let round = |name, purpose, bytes, passes| Term {
            name,
            purpose,
            bytes,
            passes,
            elastic: true,
        };
        [
            term(
                "a worker's base",
                super::DISTINCT_KEYS,
                WORKER_BASE,
                &[Merge],
            ),
            term("two sketches", SAMPLE, 2 * SKETCH_BYTES, &[Merge]),
            term("the samples merged", SAMPLE, window + merged, &[Merge]),
            term("the sample", SAMPLE, self.sample_bytes(), &PASSES),
            term(
                "the lists of the buckets",
                BUFFERS,
                entries(buckets),
                FROM_UNITS,
            ),
            term(
                "the buffers of the buckets",
                BUFFERS,
                buffers(buckets),
                &[Read, Solve],
            ),
            term(
                "the hash function",
                HASH_FUNCTION,
                hashed_resident(keys, bits) + unit_bases(1 << most.min(FINE_BITS)),
                FROM_UNITS,
            ),
            round("a unit read", HASH_FUNCTION, window + growing, &[Read]),
            round(
                "a unit solved",
                HASH_FUNCTION,
                table + unit.bytes(rounding) + widen(UNIT_ENTRY),
                &[Solve],
            ),
            term(
                "the writers of the ranges and the sections",
                BUFFERS,
                buffers(ranges + 3) + entries(ranges + 3),
                &[Sort, Place],
            ),
            round(
                "a bucket",
                BUCKET,
                bucket_bytes(bucket, ranges, rounding),
                &[Sort],
            ),
            round("a range", RANGE, self.range(range_keys), &[Place]),
        ]
    }

    /// The most the passes hold ([`terms`](Self::terms)).
    pub(super) fn most(&self, split: [u64; 4]) -> u64 {
        most(&self.terms(split))
    }
}

/// The most that `terms` hold in one of the passes.
pub(super) fn most(terms: &[Term]) -> u64 {
    let held = |pass| {
        terms
            .iter()
            .filter(move |t| t.passes.contains(&pass))
            .map(|t| t.bytes)
            .sum()
    };
    PASSES.map(held).into_iter().max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use everygraph_core::{Budget, InsufficientBudget, MemoryAccountant, MemoryKind, Pages};
    use proptest::prelude::*;

    use super::super::needs::Sampled;
    use super::super::{KeySource, build_set, lock};
    use super::*;
    use crate::ids::kind::{IdColumnType, Keys};
    use crate::ids::lengths::KeyLengths;
    use crate::ids::{Batches, BuildOptions, DictionaryError, MemoryScratch};

    fn lengths() -> impl Strategy<Value = KeyLengths> {
        let keys = prop_oneof![1_u64..300, 300_u64..100_000, 100_000_u64..3_000_000];
        let len = prop_oneof![1_u64..16, 16_u64..1_000, 1_000_u64..=65_536];
        proptest::collection::vec((keys, len), 1..5).prop_map(|groups| {
            let mut lengths = KeyLengths::default();
            for (keys, len) in groups {
                lengths.merge(&KeyLengths::uniform(keys, len));
            }
            lengths
        })
    }

    fn sampled() -> impl Strategy<Value = Sampled> {
        prop_oneof![
            Just(Sampled::Unknown),
            (0_u32..=16).prop_map(Sampled::Parts),
            (0_u64..4_000, 1_u64..3_000).prop_map(|(keys, key)| Sampled::Keys {
                keys,
                bytes: keys * key,
            })
        ]
    }

    fn roundings() -> impl Strategy<Value = Rounding> {
        prop_oneof![
            Just(Rounding::NONE),
            (12_u32..=16).prop_map(|bits| Rounding {
                from: 128 << 10,
                page: 1 << bits,
            }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        /// The terms hold what the sums beside them held, in every task.
        #[test]
        fn lab_1226_the_terms_are_the_sums(
            lengths in lengths(),
            sample in sampled(),
            anywhere in any::<bool>(),
            rounding in roundings(),
            bits in 20.0_f64..30.0,
        ) {
            let passes = Passes::new(&lengths, sample, anywhere, rounding);
            let split = passes.split(bits.exp2() as u64);
            prop_assert_eq!(passes.most(split), passes.held(split));
        }
    }

    /// Keys of a text column, each once, in chunks of 1,000.
    struct Names {
        keys: u64,
        len: usize,
    }

    impl Names {
        fn lengths(&self) -> KeyLengths {
            KeyLengths::uniform(self.keys, widen(self.len))
        }
    }

    impl KeySource for Names {
        fn column(&self) -> IdColumnType {
            IdColumnType::Utf8
        }

        fn chunks(&self) -> usize {
            usize::try_from(self.keys.div_ceil(1_000)).unwrap()
        }

        fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
            let first = widen(chunk) * 1_000;
            let count = (self.keys - first).min(1_000);
            // The digits first, so that the keys differ early.
            let key = |i: u64| format!("{:x<len$}", format!("{:09}", first + i), len = self.len);
            let text: String = (0..count).map(key).collect();
            let ends: Vec<_> = (1..=usize::try_from(count).unwrap())
                .map(|i| self.len * i)
                .collect();
            f(
                first,
                &[Keys::Bytes {
                    bytes: text.as_bytes(),
                    first: 0,
                    ends: &ends,
                }],
            )
        }
    }

    type Held = BTreeMap<&'static str, u64>;

    /// A budget that keeps what was held at each of its local peaks.
    struct Watch {
        budget: Budget,
        state: Mutex<(Held, bool, Vec<(Pass, Held)>, Pass)>,
    }

    impl MemoryAccountant for Watch {
        fn try_reserve(
            &self,
            purpose: &'static str,
            kind: MemoryKind,
            bytes: u64,
        ) -> Result<(), InsufficientBudget> {
            self.budget.try_reserve(purpose, kind, bytes)?;
            let mut state = lock(&self.state);
            let now = PASSES[NOW.load(std::sync::atomic::Ordering::SeqCst)];
            if state.3 != now {
                // What a pass ends with is in that pass.
                let (held, of) = (state.0.clone(), state.3);
                state.2.push((of, held));
                state.3 = now;
            }
            *state.0.entry(purpose).or_default() += bytes;
            state.1 |= bytes > 0;
            Ok(())
        }

        fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
            let mut state = lock(&self.state);
            if bytes > 0 && std::mem::take(&mut state.1) {
                let (held, of) = (state.0.clone(), state.3);
                state.2.push((of, held));
            }
            *state.0.get_mut(purpose).unwrap() -= bytes;
            self.budget.release(purpose, kind, bytes);
        }

        fn available(&self) -> u64 {
            self.budget.available()
        }

        fn pages(&self) -> Pages {
            self.budget.pages()
        }
    }

    /// What `pass` of `terms` does not hold of `held`, purpose by purpose.
    fn short(terms: &[Term], pass: Pass, held: &Held) -> Vec<(&'static str, u64)> {
        let declared = |purpose| -> u64 {
            let of = terms
                .iter()
                .filter(|t| t.purpose == purpose && t.passes.contains(&pass));
            of.map(|t| if t.elastic { u64::MAX } else { t.bytes })
                .fold(0, u64::saturating_add)
        };
        let over = held
            .iter()
            .map(|(&p, &b)| (p, b.saturating_sub(declared(p))));
        over.filter(|o| o.1 > 0).collect()
    }

    /// Each term left out of the plan in turn, for keys of a few counts and lengths: whether the
    /// least changes; whether a build in that least is refused; whether the ledger sees it.
    #[test]
    fn lab_1226_who_sees_a_term_of_the_passes() {
        let mut seen: BTreeMap<usize, (&str, [u32; 4])> = BTreeMap::new();
        for (keys, len) in [
            (1, 9),
            (100, 9),
            (100, 3_000),
            (1_000, 9),
            (1_000, 300),
            (4_000, 9),
            (4_000, 60),
            (4_000, 1_000),
        ] {
            let source = Names { keys, len };
            // What a build of these keys is told once they are read.
            let told = Mutex::new(None);
            struct Tells<'a>(&'a Names, &'a Mutex<Option<super::super::Collected>>);
            impl KeySource for Tells<'_> {
                fn column(&self) -> IdColumnType {
                    self.0.column()
                }
                fn chunks(&self) -> usize {
                    self.0.chunks()
                }
                fn collected(&self, keys: &super::super::Collected) -> Result<(), DictionaryError> {
                    *lock(self.1) = Some(*keys);
                    Ok(())
                }
                fn read_chunk(&self, c: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
                    self.0.read_chunk(c, f)
                }
            }
            let options = BuildOptions::default();
            let one = everygraph_core::par::with_threads(std::num::NonZeroUsize::MIN, || {
                build_set(
                    &Tells(&source, &told),
                    &options,
                    &Budget::unlimited(),
                    &MemoryScratch,
                )
                .map(|built| built.set.len())
            });
            assert_eq!(u64::from(one.unwrap().unwrap()), keys);
            let told = lock(&told).take().unwrap();
            let super::super::needs::Form::Hashed { sample } = told.form else {
                panic!()
            };
            let lengths = source.lengths();
            let passes = Passes::new(&lengths, sample, false, Rounding::NONE);
            let working = told.needs(Rounding::NONE).1;
            let least = passes.least();
            assert_eq!(working.building, least);
            let room = least.max(working.collecting);
            // The run in that room, watched.
            let run = |room: u64| {
                let watch = Watch {
                    budget: Budget::new(room),
                    state: Mutex::new((Held::new(), false, Vec::new(), Merge)),
                };
                let built = everygraph_core::par::with_threads(std::num::NonZeroUsize::MIN, || {
                    build_set(&source, &options, &watch, &MemoryScratch).map(|b| b.set.len())
                });
                (built.unwrap().is_ok(), lock(&watch.state).2.clone())
            };
            let (built, held) = run(room);
            let task = super::super::needs::task_bytes(room.saturating_sub(passes.sample_bytes()));
            let split = passes.split(task);
            let terms = passes.terms(split);
            // From the last flush on: the workers are over.
            let over = |h: &Held| {
                h.get("id dictionary distinct keys")
                    .is_some_and(|&b| b > WORKER_BASE)
            };
            let from = held.iter().rposition(|h| over(&h.1));
            let held = &held[from.map_or(0, |k| k + 1)..];
            let peak = held
                .iter()
                .map(|h| h.1.values().sum::<u64>())
                .max()
                .unwrap_or(0);
            let missing = |terms: &[Term]| {
                let of = held.iter().map(|(pass, h)| (*pass, short(terms, *pass, h)));
                of.filter(|m| !m.1.is_empty()).collect::<Vec<_>>()
            };
            let as_it_is = missing(&terms);
            println!(
                "{keys} keys of {len}: collecting {}, least {least}, split {split:?}, built {built}, \
                 peak {peak}, plan {}",
                working.collecting,
                most(&terms),
            );
            for missing in &as_it_is {
                println!("    not held: {missing:?}");
            }
            for (k, term) in terms.iter().enumerate() {
                let lacks: Vec<_> = terms
                    .iter()
                    .enumerate()
                    .filter(|t| t.0 != k)
                    .map(|t| *t.1)
                    .collect();
                let row = seen.entry(k).or_insert((term.name, [0; 4]));
                row.1[0] += 1;
                let lower = most(&lacks);
                row.1[1] += u32::from(lower < most(&terms));
                // The room that the wrong plan would name for these keys.
                if lower < most(&terms) {
                    row.1[2] += u32::from(!run(lower.max(working.collecting)).0);
                }
                row.1[3] += u32::from(missing(&lacks).len() > as_it_is.len());
            }
        }
        println!(
            "| term | inputs | the least changes | a build in it is refused | the ledger sees it |"
        );
        for (name, [all, least, refused, ledger]) in seen.values() {
            println!("| {name} | {all} | {least} | {refused} | {ledger} |");
        }
    }

    /// Between phases B and C the buffers of the buckets are held beside those of the ranges and
    /// the sections: whether a build in the least that the plan names has room for both.
    #[test]
    fn lab_1226_the_buffers_of_two_phases() {
        for (keys, len) in [
            (2_000_000, 9),
            (5_000_000, 9),
            (2_000_000, 60),
            (5_000_000, 60),
        ] {
            let source = Names { keys, len };
            let lengths = source.lengths();
            // The keys of the sample, by their hashes.
            let budget = Budget::unlimited();
            let one = std::num::NonZeroUsize::MIN;
            let told = Mutex::new(None);
            struct Tells<'a>(&'a Names, &'a Mutex<Option<super::super::Collected>>);
            impl KeySource for Tells<'_> {
                fn column(&self) -> IdColumnType {
                    self.0.column()
                }
                fn chunks(&self) -> usize {
                    self.0.chunks()
                }
                fn collected(&self, keys: &super::super::Collected) -> Result<(), DictionaryError> {
                    *lock(self.1) = Some(*keys);
                    Ok(())
                }
                fn read_chunk(&self, c: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
                    self.0.read_chunk(c, f)
                }
            }
            let options = BuildOptions::default();
            let build = |budget: &Budget| {
                let built = everygraph_core::par::with_threads(one, || {
                    build_set(&Tells(&source, &told), &options, budget, &MemoryScratch)
                        .map(|built| built.set.len())
                });
                built.unwrap()
            };
            assert!(build(&budget).is_ok());
            let told_of = lock(&told).take().unwrap();
            let super::super::needs::Form::Hashed { sample } = told_of.form else {
                panic!()
            };
            let passes = Passes::new(&lengths, sample, false, Rounding::NONE);
            let least = passes.least();
            let named = told_of.needs(Rounding::NONE).1;
            let split = passes.split(super::super::needs::task_bytes(
                least - passes.sample_bytes(),
            ));
            let small = Budget::new(least.max(named.collecting));
            let built = build(&small);
            let report = small.report().peak;
            println!(
                "{keys} keys of {len}: least of these lengths {least}, split {split:?}, buffers {} + {}:                  {built:?}, peak {report}",
                buffers(split[0]),
                buffers(split[2] + 3),
            );
            let at_named = Budget::new(named.building);
            println!(
                "    in the room named: {:?}, peak {}",
                build(&at_named),
                at_named.report().peak
            );
            if false {
                // The first room, by steps of 64 KiB, in which it ends.
                let mut room = least;
                while build(&Budget::new(room)).is_err() {
                    room += 64 << 10;
                }
                println!(
                    "    ends in {room}, {:.2} times the least",
                    room as f64 / least as f64
                );
            }
        }
    }

    /// Where the buffers of two phases together decide: the least the plan names, and the least
    /// room that holds them.
    #[test]
    fn lab_1226_where_the_buffers_decide() {
        use super::super::SAMPLE_BITS;
        use super::super::needs::task_bytes;
        println!(
            "keys, length: least of the passes, least with both buffers, the filling stage about"
        );
        for len in [4_u64, 9, 16, 24, 36, 60, 100, 200] {
            for keys in [
                300_000_u64,
                1_000_000,
                2_000_000,
                5_000_000,
                10_000_000,
                30_000_000,
                100_000_000,
            ] {
                let lengths = KeyLengths::uniform(keys, len);
                let sampled = keys >> SAMPLE_BITS;
                let sample = Sampled::Keys {
                    keys: sampled,
                    bytes: sampled * len,
                };
                let passes = Passes::new(&lengths, sample, false, Rounding::NONE);
                let least = passes.least();
                let both = |room: u64| {
                    let split =
                        passes.split(task_bytes(room.saturating_sub(passes.sample_bytes())));
                    passes.sample_bytes()
                        + entries(split[0])
                        + buffers(split[0])
                        + hashed_resident(keys, passes.sample.bits())
                        + buffers(split[2] + 3)
                };
                let mut room = 1 << 20;
                while both(room) > room {
                    room += 16 << 10;
                }
                let filling = keys * 4 + hashed_resident(keys, passes.sample.bits()) + 10_100_000;
                let mark = if room > least && room > filling {
                    "<== the whole build"
                } else if room > least {
                    "<-- the dictionary"
                } else {
                    ""
                };
                println!("{keys:>11} {len:>4}: {least:>11} {room:>11} {filling:>11} {mark}");
            }
        }
    }
}
