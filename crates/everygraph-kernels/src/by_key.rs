// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Nodes in order of a small key, by a counting sort in parallel.

use std::mem::size_of;
use std::num::NonZeroUsize;

use everygraph_core::{Memory, par};

use crate::edge_map::{Error, ix};

/// The most keys. The order is the same with any number, and the cost of this one is bounded
/// on every graph: the table is at most 6 bytes a node ([`table_bytes`]), and from `4 KEYS`
/// nodes on the caller itself sorts at most `E / KEYS` nodes by degree, or `n / KEYS`
/// components by size.
const KEYS: u32 = 512;

/// The most blocks of the sort, and the fewest nodes of one unless it is alone.
const BLOCKS: u32 = 1024;
const NODES: u32 = 1 << 14;

/// The last key of a sort that puts `sorted` nodes in order: a caller gives one key to all
/// the values beyond it, and sorts the nodes of that key itself.
pub(crate) fn last_key(sorted: u32) -> u32 {
    (sorted / 4).min(KEYS)
}

/// The nodes of a block, and the blocks.
fn blocks(n: u32) -> (usize, usize) {
    let grain = n.div_ceil(BLOCKS).max(NODES);
    (ix(grain.into()), ix(n.div_ceil(grain).into()))
}

/// Writes to `out` the nodes of `0..n` that `key` gives a key, at most the [`last_key`] of
/// their number, in order of key, then id. Returns where each key starts, and the end.
///
/// # Errors
///
/// The table of the sort ([`table_bytes`]) does not fit in the budget.
///
/// # Panics
///
/// If `out` is not as long as the nodes with a key are many.
pub(crate) fn sort(
    memory: &Memory,
    purpose: &'static str,
    n: u32,
    key: impl Fn(u32) -> Option<u32> + Sync + Send,
    out: &mut [u32],
) -> Result<Vec<usize>, Error> {
    let (grain, blocks) = blocks(n);
    let last = last_key(u32::try_from(out.len()).unwrap_or(u32::MAX));
    par::scatter(
        memory,
        purpose,
        blocks,
        NonZeroUsize::MIN.saturating_add(ix(last.into())),
        |b, sink| {
            for v in (0..n).skip(grain * b).take(grain) {
                if let Some(key) = key(v) {
                    sink.push(ix(key.into()), v);
                }
            }
            Ok(())
        },
        [out],
    )
}

/// What [`sort`] of `sorted` nodes of `0..n` holds of the budget: a count and a part of the
/// output for each block and key, and a list of parts for each block (`par::scatter`). At
/// most 6 bytes a node and 72.
pub(crate) fn table_bytes(n: u32, sorted: u32) -> u64 {
    type Part<'a> = &'a mut [u32];
    let blocks = blocks(n).1;
    let cells = blocks * (ix(last_key(sorted).into()) + 1);
    let cell = size_of::<usize>() + size_of::<Part<'_>>();
    let block = size_of::<Vec<(usize, Part<'_>)>>()
        + size_of::<(&mut [Part<'_>], &mut Vec<(usize, Part<'_>)>)>();
    (cells * cell + blocks * block) as u64
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;

    use super::*;

    /// Nodes below and above a block, some without a key: the order is that of a sort, and
    /// the ledger's peak is what the plan counts. Kills a block that starts at another node,
    /// and a table counted short.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn nodes_are_in_order_of_key_then_id() {
        for n in [0, 1, 3, 5000, 3 * NODES + 7] {
            let mut want: Vec<u32> = (0..n).filter(|v| v % 7 != 3).collect();
            let sorted = u32::try_from(want.len()).unwrap();
            let last = last_key(sorted);
            let key = |v: u32| (v % 7 != 3).then(|| (v.wrapping_mul(0x9e37_79b9) >> 16).min(last));
            want.sort_by_key(|&v| key(v));
            let budget = Arc::new(Budget::unlimited());
            let memory = Memory::from(budget.clone());
            let mut got: Vec<u32> = want.iter().map(|_| 0).collect();
            let starts = sort(&memory, "by key", n, key, &mut got).unwrap();
            assert_eq!(got, want, "{n} nodes");
            assert_eq!(budget.peak(), table_bytes(n, sorted), "{n} nodes");
            assert!(table_bytes(n, n) <= 6 * u64::from(n) + 72, "{n} nodes");
            for (k, at) in (0..=last).zip(starts.windows(2)) {
                assert!(got[at[0]..at[1]].iter().all(|&v| key(v) == Some(k)));
            }
        }
    }
}
