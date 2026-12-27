// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Leiden's reservations against the heap they cover, as the counting allocator sees
//! it: a rule that says fewer bytes than its buffers hold is memory outside the ledger.
//! Here, and not only in the no-OOM suite of `everygraph-memtest`, so that a mutant of
//! this crate meets it.
//!
//! Not run under Miri: the counting allocator's `unsafe` is checked in
//! `everygraph-memtest`.

#![cfg(not(miri))]
// The shared test support reads files and sizes plain vectors.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation
)]

mod support;

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_community::{Mode, Options, leiden};
use everygraph_core::{Memory, Pages};
use everygraph_kernels::edge_map::Settings;
use support::{Pairs, Plain, sparse_planted};

// The no-OOM suite's counting allocator and ledger, shared, as in `everygraph-format`'s
// `tests/heap.rs`: a global allocator needs `unsafe`, checked under Miri in
// `everygraph-memtest`.
#[path = "../../everygraph-memtest/src/counting.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod counting;
#[path = "../../everygraph-memtest/src/ledger.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod ledger;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// What a run may allocate without a reservation: small vectors of its control flow. A
/// frontier rule 4 B per id short is up to 256 KiB at 2^16 nodes.
const UNRESERVED: u64 = 8 << 10;

/// Hubs of 64, 128, … 32,768 and 40,000 neighbours among 60,000 nodes, by increasing
/// degree: a table that grew with its rows would grow for each, and the last has more keys
/// than a worker's table holds.
fn growing_hubs() -> Pairs {
    let (n, mut pairs) = sparse_planted(200, 300, 4, 1, 5);
    let degrees = (6..16).map(|bits| 1 << bits).chain([40_000]);
    for (hub, degree) in (0..).zip(degrees) {
        pairs.extend((0..degree).map(|i| (hub, 100 + i)));
    }
    (n, pairs)
}

/// The options of each run, by name: both modes, and the randomized refinement.
fn runs() -> Vec<(&'static str, Options)> {
    let of = |mode| Options {
        mode,
        ..Options::default()
    };
    vec![
        ("deterministic", of(Mode::Deterministic)),
        ("fast", of(Mode::Fast)),
        #[cfg(feature = "arms")]
        ("randomized", {
            let mut o = Options::default();
            o.arms.refinement = everygraph_community::Refinement::Randomized { theta: 0.01 };
            o
        }),
    ]
}

/// Leiden, in each mode, holds no heap beyond its reservations at any phase, on a graph
/// of 2^16 nodes, where the frontiers it filters (`level/schedule.rs`, `take`) are the
/// largest buffers sized by a rule of their own, and on one whose hubs ask for tables of
/// every size. In a scope of the counting allocator on a pool of one
/// thread, which counts only that pool's thread: Leiden starts no thread of its own,
/// and a thread outside the run that first allocates while a joining scope is open
/// would count in it.
#[test]
fn leiden_holds_no_heap_beyond_its_reservations() {
    let graphs = [sparse_planted(256, 256, 8, 2, 7), growing_hubs()];
    let graphs = graphs.map(|(n, pairs)| Plain::from_pairs(n, &pairs));
    counting::scope_of_pool(NonZeroUsize::MIN, || {
        for (graph, lists) in graphs.iter().enumerate() {
            let csr = lists.csr();
            for (name, options) in runs() {
                let ledger = Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
                let memory = Memory::from(Arc::clone(&ledger));
                counting::start();
                let communities = leiden(&csr, &memory, Settings::default(), &options).unwrap();
                for (phase, bytes) in counting::untracked_by_phase() {
                    assert!(
                        bytes <= UNRESERVED,
                        "graph {graph}, {name}: {bytes} B beyond the ledger in {phase:?}"
                    );
                }
                drop(communities);
            }
        }
    });
}
