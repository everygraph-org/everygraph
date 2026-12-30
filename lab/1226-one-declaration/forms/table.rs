// SPDX-License-Identifier: Apache-2.0 OR MIT

//! FORM 3 and 4, the one that the passes use: a macro takes the table, a line for each term, and
//! makes the enum by which the run asks for the memory of a term and the rows that the plan sums.
//! A line is all of a term, so that nothing of it can be forgotten, and the run has no memory but
//! that of a term.

use everygraph_core::stage;
use everygraph_core::stage::{at_most, elastic, exactly};

use super::super::needs::Passes;
use super::super::{DISTINCT_KEYS, HASH_FUNCTION, SKETCH_BYTES, SKETCHED_BASE};
use super::{buffers, entries};

use Pass::{Merge, Place, Read, Solve, Sort};

// count: 4 (table)
stage! {
    /// The passes that make the hashed form of the keys.
    pub(crate) enum Pass {
        Read = "keys read", Merge = "samples merged", Solve = "units solved",
        Sort = "keys sorted", Place = "ids placed",
    }

    /// What they hold, phase C in `buckets` buckets with `between` keys of the sample between two,
    /// and phase D in `ranges` ranges of at most `range_keys` keys ([`Passes::split`]).
    enum Held(of: &Passes<'_>, [buckets, between, ranges, range_keys]: [u64; 4]) {
        Workers = DISTINCT_KEYS, Read..=Merge => elastic(SKETCHED_BASE);
        Spare = "sketch being merged", Merge..=Merge => exactly(SKETCH_BYTES);
        Merged = "samples being merged", Merge..=Merge => at_most(of.merged());
        Sample = "id dictionary sample", Merge..=Place => exactly(of.sample_bytes());
        Buckets = "bucket buffers", Solve..=Solve => exactly(buffers(buckets));
        Lists = "lists of the buckets", Solve..=Place => exactly(entries(buckets));
        Function = HASH_FUNCTION, Solve.. => at_most(of.function()),
            Solve..=Solve => elastic(of.unit(buckets));
        Writers = "id dictionary write buffers",
            Sort..=Place => at_most(buffers(ranges + 3) + entries(ranges + 3));
        Bucket = "id dictionary order bucket", Sort..=Sort => elastic(of.bucket(between, ranges));
        Range = "id dictionary scatter", Place..=Place => elastic(of.range(range_keys));
    }
}
// end
