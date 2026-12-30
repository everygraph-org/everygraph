// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The heap of the crate against what it reserves, as the counting allocator sees it.
//! Every reservation of a build covers the heap it is for: a sizing rule
//! that says fewer bytes than its buffers hold shows as heap beyond the ledger. The
//! heap a dictionary build uses stays within the budget its accountant was given
//! (spilled bytes go to files, so they are not on the heap). And the heap of the text
//! reader on zstd frames that declare a large window.
//!
//! This measures the heap as the program asks for it; the allocator's own retention on
//! top of it is in the reserve (`docs/ux-contract.md` P-21). The cases here are small
//! enough for CI; the large sizes run with `cargo test --release -p everygraph-ingest
//! --test heap_peak -- --ignored`.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code: files, processes and the environment"
)]

mod build;
mod dictionary;
mod parquet;
mod refusal;
#[path = "../support/mod.rs"]
mod support;
mod text;
mod zstd;

use std::num::NonZeroUsize;
use std::sync::{Mutex, MutexGuard, PoisonError};

// The no-OOM suite's counting allocator and ledger, shared: a global allocator needs
// `unsafe` (CONTRIBUTING.md, "`unsafe`"), checked under Miri in `everygraph-memtest`.
#[path = "../../../everygraph-memtest/src/counting.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod counting;
#[path = "../../../everygraph-memtest/src/ledger.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod ledger;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// Held over each whole test: under `cargo test` the tests of this binary run in one
/// process, and a thread another test starts, or the global pool its unscoped work
/// starts, while a scope is open counts in that scope.
static MEASURING: Mutex<()> = Mutex::new(());

/// [`MEASURING`], also after a test that failed while it held it.
fn alone() -> MutexGuard<'static, ()> {
    MEASURING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` in a scope of the counting allocator, where only its threads count, on a
/// pool of as many threads as rayon's global pool has by default.
///
/// What a test builds before it measures runs in a scope of its own too. Outside one it
/// would start rayon's global pool, and on a busy machine a thread of that pool that
/// first runs while the next scope is open counts in it, with some hundred bytes.
fn scope<R: Send>(test: impl FnOnce() -> R + Send) -> R {
    let threads = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    counting::scope(threads, test)
}
