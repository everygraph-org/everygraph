// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The process's part of the reserve is room for the heap that no ledger counts, not
//! memory the ledger tracks: heap that the command line holds outside its ledger shows in
//! `untracked_peak_bytes` also below the reserve. The ledger is the one the
//! command line makes (`planner::process_ledger`), the allocator is its allocator, and
//! the source of truth is a block of 1 MiB, which that allocator maps and counts exactly.
//! One test, on the only thread of the process ([`harness`]): the count is global.

#![forbid(unsafe_code)]

use everygraph_core::{Budget, MemoryAccountant, MemoryKind, untracked};
use everygraph_engine::planner;
use everygraph_io::{LARGE_BLOCK, PAGES};
use everygraph_memtest::harness;

/// The allocator of the command line.
#[global_allocator]
static HEAP: everygraph_io::Heap = everygraph_io::Heap;

const MIB: usize = 1 << 20;

fn main() {
    harness::main(
        stringify!(heap_outside_the_ledger_shows_below_the_process_reserve),
        heap_outside_the_ledger_shows_below_the_process_reserve,
    );
}

/// The most bytes beyond the ledger while a block of 1 MiB is held.
fn with_a_block() -> u64 {
    let measure = untracked::Measure::start();
    let block = std::hint::black_box(vec![1_u8; MIB]);
    let seen = measure.peak().expect("Heap counts");
    drop(block);
    seen
}

fn heap_outside_the_ledger_shows_below_the_process_reserve() {
    let root = planner::process_ledger(1 << 30, PAGES).expect("1 GiB holds the reserve");
    let call = Budget::within(&root, root.limit(), 0).expect("a budget that claims nothing");
    let outside = with_a_block();
    call.try_reserve("a block", MemoryKind::Anonymous, MIB as u64)
        .expect("the room");
    let covered = with_a_block();
    call.release("a block", MemoryKind::Anonymous, MIB as u64);
    assert!(
        outside >= MIB as u64,
        "{outside} bytes seen beyond the ledger, 1 MiB held outside it"
    );
    // The same block, reserved, is not beyond the ledger: the two differ by the block,
    // within what the allocator may leave uncounted on this thread.
    assert!(
        (outside - covered).abs_diff(MIB as u64) <= LARGE_BLOCK as u64,
        "{outside} bytes seen with the block outside the ledger, {covered} with it reserved"
    );
}
