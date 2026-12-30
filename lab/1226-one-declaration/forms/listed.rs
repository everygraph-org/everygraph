// SPDX-License-Identifier: Apache-2.0 OR MIT

//! FORM 2: an enum of the terms with their purposes, and a `match` that gives each its passes and
//! its bytes. A term without a row does not compile, nor does a reservation without a term.

use super::super::needs::Passes;
use super::super::{DISTINCT_KEYS, HASH_FUNCTION, SKETCH_BYTES, SKETCHED_BASE};
use super::table::Pass;
use super::{buffers, entries, live};
use everygraph_core::stage::{Row, at_most, elastic, exactly};

/// An enum whose variants have names.
macro_rules! named {
    ($(#[$doc:meta])* $vis:vis enum $of:ident { $($one:ident = $name:expr),* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        $vis enum $of { $($one),* }

        impl $of {
            pub(super) const ALL: &'static [(Self, &'static str)] = &[$((Self::$one, $name)),*];
        }
    };
}

// count: 2 (enum and match)
named! {
    /// What the passes hold.
    pub(crate) enum Held {
        Workers = DISTINCT_KEYS,
        Spare = "sketch being merged",
        Merged = "samples being merged",
        Sample = "id dictionary sample",
        Buckets = "bucket buffers",
        Lists = "lists of the buckets",
        Function = HASH_FUNCTION,
        Unit = "id dictionary unit",
        Writers = "id dictionary write buffers",
        Bucket = "id dictionary order bucket",
        Range = "id dictionary scatter"
    }
}

/// What they hold as `held`, phase C in `buckets` buckets with `between` keys of the sample between
/// two, and phase D in `ranges` ranges of at most `range_keys` keys ([`Passes::split`]).
pub(super) fn term(
    held: Held,
    of: &Passes<'_>,
    [buckets, between, ranges, range_keys]: [u64; 4],
) -> Row {
    use Pass::{Merge, Place, Read, Solve, Sort};
    match held {
        Held::Workers => live(Read..=Merge, elastic(SKETCHED_BASE)),
        Held::Spare => live(Merge..=Merge, exactly(SKETCH_BYTES)),
        Held::Merged => live(Merge..=Merge, at_most(of.merged())),
        Held::Sample => live(Merge..=Place, exactly(of.sample_bytes())),
        Held::Buckets => live(Solve..=Solve, exactly(buffers(buckets))),
        Held::Lists => live(Solve..=Place, exactly(entries(buckets))),
        Held::Function => live(Solve.., at_most(of.function())),
        Held::Unit => live(Solve..=Solve, elastic(of.unit(buckets))),
        Held::Writers => live(
            Sort..=Place,
            at_most(buffers(ranges + 3) + entries(ranges + 3)),
        ),
        Held::Bucket => live(Sort..=Sort, elastic(of.bucket(between, ranges))),
        Held::Range => live(Place..=Place, elastic(of.range(range_keys))),
    }
}
// end
