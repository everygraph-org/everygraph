// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: the passes of the hashed form in three forms of a table of terms, and the
//! sizes that the plan and the passes both ask.

#[cfg(test)]
mod calls;
#[cfg(test)]
#[path = "../ledger.rs"]
mod ledger;
#[cfg(test)]
mod listed;
pub(super) mod table;
#[cfg(test)]
mod watched;

use everygraph_core::{MemoryAccountant, widen};

use super::needs::{Passes, hashed_resident, part_bits_range};
use super::phases::{
    BUCKET_LISTS, BUF, HASH, PART_LISTS, UNIT_ENTRY, bucket_bytes, located_header,
};
use super::{BUCKET_SMALL, READ_WINDOW, SAMPLE_BITS, above, mean_at_most};
use crate::ids::IdOrder;
use crate::ids::hash::FINE_BITS;
use crate::ids::mphf::Part;
use crate::ids::scratch::WRITE_BUFFER;
use crate::ids::table::KeyTable;

pub(super) use table::{Held, Pass};

/// The passes that run, each term in its memory.
pub(super) type Stage<'a> = everygraph_core::stage::Stage<Held, &'a dyn MemoryAccountant>;

// count: sizes that the plan and the run ask
/// The write buffers of `writers` files.
pub(super) fn buffers(writers: u64) -> u64 {
    writers * widen(WRITE_BUFFER)
}

/// Their entries in the lists of the passes.
pub(super) fn entries(writers: u64) -> u64 {
    writers * widen(BUCKET_SMALL)
}

/// The first id of each of `units` units, and the end.
pub(super) fn unit_bases(units: u64) -> u64 {
    (units + 1) * widen(size_of::<u32>())
}

/// What a task of phase B holds of a unit whose keys are known, beside their table: its `parts`
/// parts, `solved`, and their hashes, with the memory that solves the largest, or then the
/// records of its `buckets` buckets in their place; and the lists of both.
pub(super) fn unit_bytes(
    [hashes, solver, records, solved]: [u64; 4],
    parts: u64,
    buckets: u64,
) -> u64 {
    let lists = parts * (BUF + PART_LISTS) + buckets * BUCKET_LISTS;
    (hashes + solver).max(records) + solved + lists
}
// end

// count: sizes of the plan
impl Passes<'_> {
    /// The samples of the workers, read through a window and merged in a table.
    fn merged(&self) -> u64 {
        let (keys, bytes) = self.sampled;
        widen(READ_WINDOW) + KeyTable::bytes_for(keys, bytes).1
    }

    /// The parts that the sample gives the hash function, as bits: the fewest and the most.
    fn part_bits(&self) -> (u32, u32) {
        let any = || part_bits_range(self.lengths.keys());
        self.sample.bits().map_or_else(any, |bits| (bits, bits))
    }

    /// The hash function, and the first id of each unit.
    fn function(&self) -> u64 {
        let units = 1 << self.part_bits().1.min(FINE_BITS);
        hashed_resident(self.lengths.keys(), self.sample.bits()) + unit_bases(units)
    }

    /// A unit read, then its parts solved and its keys sent to `buckets` buckets. The fewer parts
    /// a smaller sample gives make the larger units.
    fn unit(&self, buckets: u64) -> u64 {
        let (lengths, rounding) = (self.lengths, self.rounding);
        let bits = self.part_bits().0;
        let (parts, units) = (1 << bits, 1 << bits.min(FINE_BITS));
        let all = lengths.keys();
        let ((keys, bytes), of_part) = if self.anywhere {
            ((all, lengths.bytes()), all)
        } else {
            (lengths.share(units), above(all / parts).min(all))
        };
        let (parts, of_part) = (parts / units, u32::try_from(of_part).unwrap_or(u32::MAX));
        let blocks = |count, bytes| bytes + rounding.most_of(count, bytes);
        let header = widen(located_header(IdOrder::FirstAppearance, None));
        let solving = [
            blocks(parts, keys * HASH),
            Part::solver_bytes(of_part, rounding),
            blocks(buckets + 1, keys * header + bytes),
            parts * Part::bytes_for(of_part),
        ];
        let solving = unit_bytes(solving, parts, buckets + 1) + widen(UNIT_ENTRY);
        let (table, growing) = KeyTable::bytes_for(keys, bytes);
        (widen(READ_WINDOW) + growing).max(table + solving)
    }

    /// A bucket of phase C, whose keys go to `ranges` ranges: those between two keys of the
    /// sample, 1,024 times the most the mean of `between` is.
    fn bucket(&self, between: u64, ranges: u64) -> u64 {
        let all = self.lengths.keys();
        let keys = if self.anywhere {
            all
        } else {
            (mean_at_most(between) << SAMPLE_BITS).min(all)
        };
        let bytes = self.lengths.longest(keys);
        let header = widen(located_header(IdOrder::FirstAppearance, None));
        let bucket = [keys * header + bytes, keys, bytes, keys];
        bucket_bytes(bucket, ranges, self.rounding)
    }
}
// end

#[cfg(test)]
fn live(
    passes: impl std::ops::RangeBounds<Pass>,
    bytes: everygraph_core::stage::Bytes,
) -> everygraph_core::stage::Row {
    everygraph_core::stage::Row::new(0, passes, bytes)
}

#[cfg(test)]
mod tests {
    use everygraph_core::Rounding;
    use everygraph_core::stage::Table;
    use proptest::prelude::*;

    use super::super::needs::{Passes, Sampled};
    use super::{calls, listed, table};
    use crate::ids::lengths::KeyLengths;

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

        /// Each form gives the number that the sums of `dev` give, in every task.
        #[test]
        fn lab_1226_three_forms_give_the_old_sums(
            lengths in lengths(),
            sample in sampled(),
            anywhere in any::<bool>(),
            rounding in roundings(),
            bits in 20.0_f64..30.0,
        ) {
            let passes = Passes::new(&lengths, sample, anywhere, rounding);
            let split = passes.split(bits.exp2() as u64);
            let old = passes.old_held(split);
            let table = table::Held::table(&passes, split);
            let least = |rows: Vec<_>| Table { rows, ..table.clone() }.least();
            prop_assert_eq!(table.least(), old);
            let called = calls::terms(&passes, split).map(|(_, row)| row);
            prop_assert_eq!(least(called.to_vec()), old);
            let listed = listed::Held::ALL.iter().map(|t| listed::term(t.0, &passes, split));
            prop_assert_eq!(least(listed.collect()), old);
        }
    }
}
