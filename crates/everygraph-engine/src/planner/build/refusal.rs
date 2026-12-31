// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The refusal of a build: before any work, and at a checkpoint (P-13, P-14, P-22).

use super::{BuildPlan, INGEST};
use crate::planner::document::{between, free_for_none, largest, rounded};
use crate::planner::{
    Breakdown, Cause, Change, NamedBudget, Refusal, RefusedAt, Shortfall, StillNeeds, Way, WayNote,
};

/// P-13, P-22: the build `plan` does not fit its budget on any number of threads. `all` is
/// the build at the least it needs on the threads asked, and `one` at that on one thread.
/// `named` is what these budgets are at a checkpoint, and `None` before any work: a build
/// then has no bound, and they are the least it needs. The ways forward are the budget of
/// one thread, and the one of all when the two round apart and the machine has it (P-14);
/// before them a disk, where the scratch is held in memory (P-18). Once the identifiers are read
/// the lists are still to be counted: the ways are what is `enough` on one thread whatever they
/// are, `None` where types of node are to be read, and the least on one (P-22).
/// Only a [`NamedBudget::Exact`] budget is called the smallest, and only that refusal names
/// a smallest budget.
pub(super) fn refusal(
    plan: &BuildPlan,
    all: &BuildPlan,
    one: &BuildPlan,
    named: Option<NamedBudget>,
    enough: Option<u64>,
) -> Refusal {
    let machine = plan.machine.memory.map(|m| m.total());
    let fits_machine = |bytes| machine.is_none_or(|m| bytes <= m);
    let threads = all.threads.get();
    // The threads fell only where they had to: more need no less than one.
    let least = one.budget;
    let most = plan.all_need.unwrap_or(all.budget).max(least);
    let exact = named == Some(NamedBudget::Exact);
    let then = match named {
        None => StillNeeds::PerNode,
        // The others are of a graph that is open.
        Some(
            NamedBudget::Exact
            | NamedBudget::Opening
            | NamedBudget::Nodes
            | NamedBudget::Input
            | NamedBudget::FirstCount
            | NamedBudget::ThisRun
            // Its notes say it.
            | NamedBudget::Identifiers,
        ) => StillNeeds::Nothing,
        Some(NamedBudget::OutAdjacency) => StillNeeds::InAdjacency,
    };
    let gives = |threads: usize| match named {
        Some(NamedBudget::Exact) => WayNote::Smallest {
            counted: true,
            threads: Some(threads),
        },
        _ => WayNote::Least(Some(threads)),
    };
    let mut ways = Vec::new();
    if plan.input.sample.holds_scratch() {
        ways.push(Way {
            change: Change::ScratchOnDisk,
            note: WayNote::None,
            then: StillNeeds::Nothing,
            needs_bytes: None,
        });
    }
    if named == Some(NamedBudget::Identifiers) {
        let left = match enough {
            Some(_) => "the largest lists",
            None => "the next type of node",
        };
        ways.extend(between(least, enough, Some(left), &fits_machine));
    } else if !fits_machine(least) {
        ways.push(Way::machine(least, WayNote::None));
    } else if rounded(least) == rounded(most) {
        let (bytes, note) = if exact {
            let note = WayNote::Smallest {
                counted: true,
                threads: None,
            };
            (least, note)
        } else {
            (most, gives(threads))
        };
        ways.push(Way::budget(bytes, note).then(then));
    } else {
        ways.push(Way::budget(least, gives(1)).then(then));
        if fits_machine(most) {
            let note = if exact {
                WayNote::ForAll(threads)
            } else {
                WayNote::LeastForAll(threads)
            };
            ways.push(Way::budget(most, note));
        }
    }
    // Before any work the refusal says what all the threads need, and of what that is; at a
    // checkpoint what the build needs, whose threads had fallen to one.
    let before = named.is_none();
    let peak = all.peak_bytes();
    let parts = (all.stages.iter())
        .find(|s| before && s.bytes == peak)
        .map(|s| Breakdown::Holders(largest(s, true)));
    let shortfall = Shortfall {
        needs_bytes: if before { peak } else { least },
        threads: if before { threads } else { one.threads.get() },
        parts,
        named,
        at_most_bytes: enough,
        counting: None,
        on_disk: false,
        budget_bytes: plan.budget,
        elsewhere_bytes: None,
        free_bytes: free_for_none(plan.machine.memory, plan.budget, plan.budget_from),
        smallest_budget_bytes: exact.then_some(least),
        beyond_machine: !fits_machine(least),
        nodes: 0,
        bytes_each: 0,
    };
    Refusal::new(
        "InsufficientBudget",
        INGEST,
        Cause::Budget,
        Some(shortfall),
        machine,
        ways,
        if before {
            RefusedAt::Before
        } else {
            RefusedAt::Checkpoint
        },
    )
}
