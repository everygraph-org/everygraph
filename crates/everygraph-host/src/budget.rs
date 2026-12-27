// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The memory budget of a process, a command or a build where the user gave none
//! (`docs/ux-contract.md` P-11): the default from the machine's figures, and the ledger
//! with no limit where the system reports none. A call that the engine plans with no
//! budget asked takes the planner's own default (`planner::plan`, `planner::build`).

use everygraph_core::SystemMemory;
use everygraph_io::PAGES;

/// The limit of a ledger that has none: the process's, where the system reports no
/// memory figure and the user gave no budget. No sum of budgets can then be checked
/// against the machine, so each call takes the smallest budget that fits its plan
/// (P-11).
pub const NO_LIMIT: u64 = u64::MAX;

/// The budget `given`, else the default on `threads` threads of a machine whose memory
/// is `memory` (`SystemMemory::default_budget`); `None` where neither is known.
#[must_use]
pub fn given_or_default(
    given: Option<u64>,
    memory: Option<&SystemMemory>,
    threads: usize,
) -> Option<u64> {
    given.or_else(|| memory.map(|m| m.default_budget(threads)))
}

/// The budget that `given` is on a machine of `total` bytes, or `None` above them (P-16).
/// Linux cuts the limit of a control group down to whole pages, so a budget equal to the
/// limit as it was written is above `total` by less than a page: it is `total`.
#[must_use]
pub fn on_machine(given: u64, total: u64) -> Option<u64> {
    let above = given.saturating_sub(total);
    (above < PAGES.rounding().page).then(|| given.min(total))
}
