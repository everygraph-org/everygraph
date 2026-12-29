// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Windows commits memory when it is allocated, not when it is touched (ADR 0002). An
//! array larger than the commit charge left to the process is refused by the ledger
//! before it is allocated, never by the operating system during a run: the probe reads
//! the limit of the process's job object, and a budget within it refuses the array. The
//! default budget (`docs/ux-contract.md` P-11) stays within what the job leaves.
//!
//! The test puts its own process in a job object with a limit on each process
//! (`tests/support/job.rs`); `tests/job_memory_limit.rs` holds the limit on the whole
//! job. Each test file is a process of its own, and this one holds one test.

#![cfg(windows)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code sizes its buffers directly"
)]

use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemoryError, MemoryProbe, NodeArray};
use everygraph_io::{PAGES, SystemMemoryProbe};
use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_PROCESS_MEMORY;

#[path = "support/job.rs"]
mod job;

#[test]
fn an_array_beyond_the_commit_limit_is_refused_by_the_ledger() {
    const LIMIT: usize = 512 << 20;
    job::limit_this_process(JOB_OBJECT_LIMIT_PROCESS_MEMORY, LIMIT);

    let machine = SystemMemoryProbe::new().probe().unwrap();
    assert_eq!(machine.limit, Some(LIMIT as u64));
    let free = machine.available();
    assert!(
        free < LIMIT as u64 && free > LIMIT as u64 / 2,
        "{machine:?}"
    );

    // The default budget is the share of the job's limit, or what the job leaves when that
    // is smaller: never the machine's memory.
    let default = machine.default_budget(4);
    let share = u64::try_from(u128::from(LIMIT as u64) * 4 / 5).unwrap();
    assert_eq!(default, share.min(free), "{machine:?}");

    // The limit is real: the system refuses a block of its size.
    let mut block: Vec<u8> = Vec::new();
    assert!(block.try_reserve_exact(LIMIT).is_err());

    // A budget of what the probe says is free: an array larger than the commit charge
    // left is refused by the ledger, before anything is allocated.
    let budget = Arc::new(Budget::new(free).with_pages(PAGES));
    let memory = Memory::from(Arc::clone(&budget));
    let len = usize::try_from(free / 8).unwrap() + 1;
    let refused = NodeArray::try_from_fn(&memory, "ranks", len, |_| 0_u64);
    assert!(
        matches!(refused, Err(MemoryError::Budget(_))),
        "{refused:?}"
    );
    assert_eq!(budget.peak(), 0);

    // An array the budget allows is committed by the system, and runs.
    let len = usize::try_from(free / 2 / 8).unwrap();
    let ranks = NodeArray::try_from_fn(&memory, "ranks", len, |i| i as u64).unwrap();
    assert_eq!(
        ranks.iter().sum::<u64>(),
        (len as u64) * (len as u64 - 1) / 2
    );
}
