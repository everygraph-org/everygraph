// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The super level above the partition (ADR 0016; `design/DECISIONS.md`, "The map's
//! super level"). The rule that decides it is [`wanted`], and only it.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_kernels::edge_map::{Error, Settings, Source};

use super::SuperLevel;
use crate::aggregate::Members;
use crate::array::{Whole, array};
use crate::leiden::{Coarsening, Ledger, leiden_with};
use crate::{Communities, EdgeWeights, Options};

/// Resolutions tried, `2^-1` to `2^-16` (ADR 0016).
const TRIES: u32 = 16;

/// The smallest number of the `count` sizes `size(i)`, largest first, that add up to
/// 90% of their total or more.
pub(super) fn cover(
    memory: &Memory,
    count: usize,
    size: impl Fn(usize) -> u64 + Send + Sync,
) -> Result<u32, Error> {
    let mut sizes = array(memory, "cover sizes", count, size)?;
    sizes.whole_mut().sort_unstable_by_key(|&s| Reverse(s));
    let total: u64 = sizes.iter().sum();
    let mut held = 0;
    for (i, &s) in sizes.iter().enumerate() {
        if 10 * held >= 9 * total {
            return Ok(u32::try_from(i).expect("a count"));
        }
        held += s;
    }
    Ok(u32::try_from(count).expect("a count"))
}

/// Whether the map gets a super level, given the cover of the partition. A first map
/// gets one above `F − 1`; a rebuild keeps the previous decision while the cover stays
/// within `F − F/8 ..= F + F/8` (56 to 72 at `F = 64`). The band is a heuristic with
/// no prior art (ADR 0016).
pub(super) fn wanted(cover: u32, fan_out: u32, mode: SuperLevel) -> bool {
    match mode {
        SuperLevel::Always => true,
        SuperLevel::Never => false,
        SuperLevel::Auto { previous: None } => cover >= fan_out,
        SuperLevel::Auto {
            previous: Some(before),
        } => {
            if cover > fan_out + fan_out / 8 {
                true
            } else if cover < fan_out - fan_out / 8 {
                false
            } else {
                before
            }
        }
    }
}

/// The group of every community of the partition.
pub(super) struct Groups {
    /// The group of each community, `0..count`; any value for a community left out.
    pub(super) of: NodeArray<u32>,
    pub(super) count: u32,
    /// The resolution of the Leiden run that found them.
    pub(super) resolution: f64,
}

/// The super level of the communities `t` of the partition, those of `skip` left out:
/// [`coarse_leiden`] at resolution `2^-j` for `j` from 1, each community in the
/// community of that run that holds most of its nodes (the smallest on a tie), so the
/// levels nest. The first try whose groups cover 90% of the nodes with fewer than `F`
/// is kept. The tries stop when the cover no longer falls, or at `j = 16`; the try of
/// the smallest cover is then kept, the larger resolution on a tie.
#[allow(clippy::too_many_arguments)]
pub(super) fn groups<S: Source>(
    source: &S,
    memory: &Memory,
    settings: Settings,
    options: &Options,
    t: &Members,
    count: u32,
    skip: &[bool],
    fan_out: u32,
) -> Result<Groups, Error> {
    let mut resolution = 1.0;
    let mut best: Option<(u32, Groups)> = None;
    let mut last = u32::MAX;
    for _ in 0..TRIES {
        resolution /= 2.0;
        let found = coarse_leiden(source, memory, settings, options, resolution)?;
        let vote = vote(memory, t, count, found.membership.whole())?;
        drop(found);
        // Number the groups densely, in the order of their first community.
        let mut dense = array(memory, "super groups", t.ids.len(), |_| u32::MAX)?;
        let mut next = 0_u32;
        let mut of = array(memory, "super groups", count as usize, |_| 0_u32)?;
        let kept = |c: usize| vote[c] != u32::MAX && !skip[c];
        for c in (0..count as usize).filter(|&c| kept(c)) {
            let d = &mut dense[vote[c] as usize];
            if *d == u32::MAX {
                *d = next;
                next += 1;
            }
            of[c] = *d;
        }
        drop(dense);
        let mut nodes = array(memory, "super sizes", next as usize, |_| 0_u64)?;
        for c in (0..count).filter(|&c| kept(c as usize)) {
            nodes[of[c as usize] as usize] += t.of(c).len() as u64;
        }
        let cover = cover(memory, nodes.len(), |g| nodes[g])?;
        if best.as_ref().is_none_or(|b| cover < b.0) {
            let groups = Groups {
                of,
                count: next,
                resolution,
            };
            best = Some((cover, groups));
        }
        if cover < fan_out || cover >= last {
            break;
        }
        last = cover;
    }
    Ok(best.expect("one try").1)
}

/// The Leiden run of the super level: Leiden with `options` at `resolution` on the
/// whole graph, its levels coarsened while they shrink the graph by 1% or more, up to
/// 60 levels. The usual rule of [`leiden`](crate::leiden) stops early at a low
/// resolution on road networks: roadnet-ca at `2^-7` gave 122 groups to cover 90% of
/// the nodes against 16 (FINDINGS § M1-05).
///
/// # Errors
///
/// As [`leiden`](crate::leiden).
pub fn coarse_leiden<S: Source>(
    source: &S,
    memory: &Memory,
    settings: Settings,
    options: &Options,
    resolution: f64,
) -> Result<Communities, Error> {
    let run = Options {
        resolution,
        ..*options
    };
    leiden_with(
        source,
        EdgeWeights::Unit,
        &Ledger::of(memory),
        settings,
        &run,
        Coarsening::DEEP,
    )
}

/// For each community of `t`, the label of `found` that most of its nodes have, the
/// smallest on a tie; `u32::MAX` for an empty community.
fn vote(memory: &Memory, t: &Members, count: u32, found: &[u32]) -> Result<NodeArray<u32>, Error> {
    let mut labels = array(memory, "super votes", t.ids.len(), |i| {
        found[t.ids[i] as usize]
    })?;
    let mut out = array(memory, "super votes", count as usize, |_| u32::MAX)?;
    let votes = AtomicU32::from_mut_slice(out.whole_mut());
    par::for_each_range_mut(
        labels.whole_mut(),
        t.starts.whole(),
        NonZeroUsize::new(64).expect("non-zero"),
        |c, mine| {
            mine.sort_unstable();
            let mut best = (0, u32::MAX);
            let mut run = 0;
            for (i, &x) in mine.iter().enumerate() {
                run = if i > 0 && mine[i - 1] == x {
                    run + 1
                } else {
                    1
                };
                if run > best.0 {
                    best = (run, x);
                }
            }
            votes[c].store(best.1, Relaxed);
        },
    );
    Ok(out)
}
