// SPDX-License-Identifier: Apache-2.0 OR MIT

//! FORM 1: constants for the purposes, and a list that names each with its passes and its bytes. A
//! constant that the list leaves out compiles, and only a ledger of the tests sees that it is
//! held.

use super::super::needs::Passes;
use super::super::{DISTINCT_KEYS, HASH_FUNCTION, SKETCH_BYTES, SKETCHED_BASE};
use super::table::Pass;
use super::{buffers, entries, live};
use everygraph_core::stage::{Row, at_most, elastic, exactly};

// count: 1 (constants and list)
/// What the passes hold is reserved under these, and `DISTINCT_KEYS` and `HASH_FUNCTION`.
const SPARE: &str = "id dictionary sketch";
const MERGED: &str = "id dictionary samples";
const SAMPLE: &str = "id dictionary sample";
const BUFFERS: &str = "id dictionary write buffers";
const LISTS: &str = "id dictionary lists of buckets";
const UNIT: &str = "id dictionary unit";
const BUCKET: &str = "id dictionary order bucket";
const RANGE: &str = "id dictionary scatter";

/// What the passes hold, phase C in `buckets` buckets with `between` keys of the sample between
/// two, and phase D in `ranges` ranges of at most `range_keys` keys ([`Passes::split`]).
pub(super) fn terms(
    of: &Passes<'_>,
    [buckets, between, ranges, range_keys]: [u64; 4],
) -> [(&'static str, Row); 11] {
    use Pass::{Merge, Place, Read, Solve, Sort};
    let writers = buffers(ranges + 3) + entries(ranges + 3);
    [
        (DISTINCT_KEYS, live(Read..=Merge, elastic(SKETCHED_BASE))),
        (SPARE, live(Merge..=Merge, exactly(SKETCH_BYTES))),
        (MERGED, live(Merge..=Merge, at_most(of.merged()))),
        (SAMPLE, live(Merge..=Place, exactly(of.sample_bytes()))),
        (BUFFERS, live(Solve..=Solve, exactly(buffers(buckets)))),
        (LISTS, live(Solve..=Place, exactly(entries(buckets)))),
        (HASH_FUNCTION, live(Solve.., at_most(of.function()))),
        (UNIT, live(Solve..=Solve, elastic(of.unit(buckets)))),
        (BUFFERS, live(Sort..=Place, at_most(writers))),
        (
            BUCKET,
            live(Sort..=Sort, elastic(of.bucket(between, ranges))),
        ),
        (RANGE, live(Place..=Place, elastic(of.range(range_keys)))),
    ]
}
// end
