// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The default budget (`docs/ux-contract.md` P-11) on stubbed operating-system figures.

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use everygraph_core::{FileBytes, SystemMemory, reserve};

const GIB: u64 = 1 << 30;

/// The share of P-11, written here a second time: four fifths.
fn share(total: u64) -> u64 {
    u64::try_from(u128::from(total) * 4 / 5).unwrap()
}

/// What the other processes leave of the `machine` bytes that are available, written here a
/// second time: all but 1 GiB, or half.
fn beside_the_others(machine: u64) -> u64 {
    machine.saturating_sub(GIB).max(machine.div_ceil(2))
}

/// The cases that define the default budget.
#[test]
fn the_default_budget_is_the_smallest_of_the_share_the_machine_and_the_limit() {
    // No limit, an idle machine: the share of the physical memory.
    let idle = SystemMemory::new(64 * GIB, 60 * GIB, None, None);
    assert_eq!(idle.default_budget(8), share(64 * GIB));
    // A control group's limit: the share of the limit, not of the machine.
    let scoped = SystemMemory::new(64 * GIB, 60 * GIB, Some(8 * GIB), Some(8 * GIB - 1));
    assert_eq!(scoped.default_budget(8), share(8 * GIB));
    // The group already uses most of its limit: all that the limit leaves.
    let used = SystemMemory::new(64 * GIB, 60 * GIB, Some(8 * GIB), Some(GIB));
    assert_eq!(used.default_budget(8), GIB);
    // Little memory available when the run starts: the default follows it, and leaves 1
    // GiB to the others.
    let busy = SystemMemory::new(64 * GIB, 3 * GIB, None, None);
    assert_eq!(busy.default_budget(8), 2 * GIB);
    // On a small machine half of what is available still works.
    let small = SystemMemory::new(2 * GIB, 700 << 20, None, None);
    assert_eq!(small.default_budget(4), 350 << 20);
    // A limit that leaves more than the machine has changes nothing.
    let both = SystemMemory::new(8 * GIB, 3 * GIB, Some(6 * GIB), Some(5 * GIB));
    assert_eq!(both.default_budget(8), 2 * GIB);
    // A limit above the machine does not raise the share.
    let loose = SystemMemory::new(64 * GIB, 60 * GIB, Some(128 * GIB), None);
    assert_eq!(loose.default_budget(8), share(64 * GIB));
    // Windows: a commit charge below the share bounds the default, and one above it
    // changes nothing.
    let committed = idle.with_commit(10 * GIB);
    assert_eq!(committed.available(), 10 * GIB);
    assert_eq!(committed.default_budget(8), 9 * GIB);
    assert_eq!(
        idle.with_commit(200 * GIB).default_budget(8),
        share(64 * GIB)
    );
    // Less available than the reserve: nothing, so that every plan is refused with the
    // budget it needs. More threads have a larger reserve.
    let r = reserve(8, FileBytes::NONE, 0);
    let little = |free| SystemMemory::new(64 * GIB, free, None, None);
    assert_eq!(little(r - 1).default_budget(8), 0);
    assert_eq!(little(r).default_budget(8), r / 2);
    assert_eq!(little(r).default_budget(9), 0);
}

/// Over a grid of figures: the default equals one of its three bounds and is above none;
/// it is 0 where less than the reserve is available; and it does not fall when a figure
/// rises or the threads fall. Returns how many figures it checked.
fn holds_its_bounds_on(sizes: &[u64]) -> u32 {
    let options = |extra: &[u64]| -> Vec<Option<u64>> {
        std::iter::once(None)
            .chain(extra.iter().copied().map(Some))
            .collect()
    };
    let optional = options(sizes);
    let mut checked = 0_u32;
    for &total in sizes {
        for &available in sizes {
            for &limit in &optional {
                for &left in &optional {
                    if limit.is_none() && left.is_some() {
                        continue;
                    }
                    for &commit in &optional {
                        for threads in [1, 4, 64] {
                            let of = |total, available, limit, left, commit: Option<u64>| {
                                let m = SystemMemory::new(total, available, limit, left);
                                commit.map_or(m, |c| m.with_commit(c))
                            };
                            let memory = of(total, available, limit, left, commit);
                            let budget = memory.default_budget(threads);
                            let may_use = limit.map_or(total, |l| l.min(total));
                            let machine = commit.map_or(available, |c| c.min(available));
                            let limited = left.or(limit).unwrap_or(u64::MAX);
                            let free = machine.min(limited);
                            assert_eq!(memory.available(), free, "{memory:?}");
                            let bound = share(may_use).min(beside_the_others(machine)).min(limited);
                            let r = reserve(threads, FileBytes::NONE, 0);
                            assert_eq!(budget, if free < r { 0 } else { bound }, "{memory:?}");
                            // A figure that rises never lowers the default.
                            let more = |x: u64| x.saturating_add(GIB);
                            for raised in [
                                of(more(total), available, limit, left, commit),
                                of(total, more(available), limit, left, commit),
                                of(total, available, limit.map(more), left, commit),
                                of(total, available, limit, left.map(more), commit),
                                of(total, available, limit, left, commit.map(more)),
                            ] {
                                assert!(
                                    raised.default_budget(threads) >= budget,
                                    "{memory:?} against {raised:?}"
                                );
                            }
                            assert!(memory.default_budget(threads + 1) <= budget);
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    checked
}

/// The ends and one middle value of each figure: every comparison of the rule, in a
/// grid small enough for Miri (about 5,000 figures).
#[test]
fn the_default_budget_holds_its_bounds_on_every_figure() {
    assert!(holds_its_bounds_on(&[0, 17 << 20, GIB, u64::MAX]) > 5_000);
}

/// Eight values of each figure (about 140,000 figures). The Miri jobs leave out tests
/// named `full_size`: this grid takes Miri more than its 20 minutes.
#[test]
fn the_default_budget_holds_its_bounds_on_every_figure_full_size() {
    let sizes = [0, 1, 17 << 20, 100 << 20, GIB, 7 * GIB, 64 * GIB, u64::MAX];
    assert!(holds_its_bounds_on(&sizes) > 100_000);
}
