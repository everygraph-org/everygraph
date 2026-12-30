// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Portable foundations of Everygraph.
//!
//! Everything above this crate — formats, ingest, kernels, communities, the map — is
//! written against the few types defined here, so that the same code runs on a
//! workstation, out of core, and in a browser tab (ADR 0002). What lives here:
//!
//! - [`NodeId`] and [`EdgeOffset`]: 32-bit node ids, 64-bit offsets, and the checked
//!   conversions between them and `usize` (ADR 0003).
//! - [`ByteSource`]: positional, re-readable access to bytes, read in bounded chunks.
//!   [`MemorySource`] is the in-memory backend; files, mmap and HTTP ranges live in
//!   `everygraph-io`. [`Segments`] and [`SegmentReader`] cut a source into bounded,
//!   aligned chunks. [`ByteSink`] is its writable counterpart for formats updated in
//!   place (the `.eg` container): positional writes, a length and a durability barrier.
//!   [`ReadMode`] says how a graph's edges are read, and [`ReadModes`] is a part of a
//!   file that the engine streams in the read mode of its plan.
//! - [`Clock`]: the time of a call, which the caller gives the layers that cannot read a
//!   clock; `everygraph-io` has the native one.
//! - [`widen`], [`usize_of`], [`index`] and [`le`]: the integer conversions and the
//!   little-endian field readers that every format parser uses; [`leb128`], [`hex`],
//!   [`pad8`] and [`to_f64`], the other small helpers that several crates need.
//! - [`par`]: the only place where work is split across threads. It runs on rayon with
//!   the `parallel` feature and on the calling thread without it, with equal results.
//! - Memory accounting: [`Budget`] (the accountant), [`Memory`] (the handle kernels
//!   receive), [`Reservation`], and the containers that own both a buffer and its
//!   reservation: [`NodeArray`], the fixed-length array of per-node or per-entry
//!   state; [`SegVec`], a vector that grows; and [`ScratchPool`],
//!   per-thread scratch. Every large allocation goes through them, and a request that
//!   does not fit the budget is refused before anything is allocated (ADR 0035).
//!   [`NodeArray`] and [`SegVec`] apply the segment rule of ADR 0002
//!   ([`MAX_SEGMENT_BYTES`]): one segment on 64-bit targets, 1 GiB segments on wasm32.
//!   Their buffers come from the accountant's [`Pages`], which a native build
//!   points at an allocator that maps large blocks on their own pages. [`MemoryProbe`] is the
//!   interface through which the layers above read what the machine has, and
//!   [`Storage`] what holds a file; [`Sure`] is what was counted of a file, not estimated.
//! - Numerics that give the same bits on every platform (ADR 0014): [`math`], the
//!   pinned transcendentals and the canonical form of floats; [`ExactSum`], an exact
//!   accumulator for global scalars; [`rng`], the counter-based random numbers and
//!   their key schema.
//!
//! # The portability rule
//!
//! This crate does not open files, map memory, start threads, read the clock or the
//! environment, or call the operating system. No single tool can check that, so it is
//! checked in pieces. Each piece covers exactly what is written next to it:
//!
//! - **Named items of `std`.** `clippy.toml` in this crate lists the items that reach
//!   the file system, threads, the clock, the environment, the process, the network
//!   and the standard streams. They compile for `wasm32-unknown-unknown` and fail or
//!   panic there at run time. Using one is a clippy error, and the crate root forbids
//!   the lints, so an inner `allow` is an error too. The list is kept by hand: an item
//!   that is missing from it is not caught.
//! - **Conditional compilation.** Code that clippy does not compile is not linted, so
//!   `tools/check_core_portability.py` accepts only a fixed set of conditions (tests,
//!   the `parallel` feature, the pointer width), and each has its own lint run.
//! - **`std::os`.** It does not exist on `wasm32-unknown-unknown`; the build for that
//!   target, without default features, rejects it.
//! - **Dependencies.** Neither clippy nor the wasm32 build sees what a dependency does:
//!   a crate that walks directories builds for wasm32 without complaint. The same
//!   script compares the dependency tree with an allow-list.
//! - **`unsafe`** is denied, and allowed in one module, `node_array/fill.rs`, for one
//!   `set_len` (CONTRIBUTING.md, "`unsafe`"). `tools/check_core_portability.py` checks
//!   that no other file allows it and that the crate declares no foreign function, so
//!   it cannot make a system call of its own.
//!
//! Not checked: blocking. `Mutex::lock`, `Condvar::wait`, `Barrier::wait` and a channel
//! `recv` compile everywhere and must not be reached on a browser's main thread.

// `forbid`, not `deny`: an inner `#[allow]` of any of these is a compile error (E0453).
// `unsafe_code` is denied here, not forbidden, so that `node_array/fill.rs` alone can
// allow it. `tools/check_core_portability.py` checks that both lines stay.
#![forbid(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]
#![deny(unsafe_code)]

mod byte_sink;
mod byte_source;
mod clock;
mod exact_sum;
mod ids;
pub mod le;
pub mod leb128;
pub mod math;
mod memory;
mod node_array;
pub mod par;
mod read_mode;
pub mod rng;
mod scratch;
mod seg_vec;
mod segment;
mod storage;

pub use byte_sink::{ByteSink, WriteError};
pub use byte_source::{AccessHint, ByteSource, MemorySource, ReadError};
pub use clock::Clock;
pub use exact_sum::ExactSum;
pub use ids::{EdgeOffset, NodeId, NodeIdOverflow, OffsetOverflow};
pub use memory::{
    Budget, Claim, FileBytes, Held, InsufficientBudget, Kept, Memory, MemoryAccountant,
    MemoryError, MemoryKind, MemoryProbe, MemoryReport, PROCESS_ITSELF, PROCESS_RESERVE, Pages,
    PurposeUsage, Reservation, Rounding, SystemMemory, budget_for, ledger_within, page_tables,
    reserve, untracked,
};
pub use node_array::{MAX_SEGMENT_BYTES, NodeArray, Placement};
pub use read_mode::{NoDirect, ReadMode, ReadModes};
pub use scratch::ScratchPool;
pub use seg_vec::{MAX_ALLOCATION_BYTES, SegColumns, SegRows, SegVec};
pub use segment::{AlignedBuf, DEFAULT_SEGMENT_SIZE, SEGMENT_ALIGN, SegmentReader, Segments};
pub use storage::{Storage, Sure};

// Every conversion in this crate relies on these two facts: a `u32` always fits in a
// `usize`, and a `usize` always fits in a `u64`. A target where either is false must
// fail to compile rather than truncate.
const _: () = assert!(usize::BITS >= u32::BITS && usize::BITS <= u64::BITS);

/// Widens a length or index to the 64-bit type used for sizes that may be stored or
/// may describe something larger than memory.
#[must_use]
pub const fn widen(value: usize) -> u64 {
    value as u64
}

/// A `u32` (a node id, a count read from a file) as an index.
#[must_use]
pub const fn usize_of(value: u32) -> usize {
    value as usize
}

/// A `u64` as an index into something held in memory.
///
/// # Panics
///
/// If `value` does not fit in a `usize`, which only a 32-bit target allows: the caller
/// has already checked that `value` is a position in memory.
#[must_use]
pub fn index(value: u64) -> usize {
    usize::try_from(value).expect("an index into memory fits in usize")
}

/// The nearest `f64` to `value`: exact below 2^53. For counts in ratios and printed
/// figures.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "exact below 2^53, rounded above"
)]
pub const fn to_f64(value: u64) -> f64 {
    value as f64
}

/// The seconds of `ns` nanoseconds.
#[must_use]
pub const fn seconds(ns: u64) -> f64 {
    to_f64(ns) / 1e9
}

/// `n` rounded up to a multiple of 8.
#[must_use]
pub const fn pad8(n: usize) -> usize {
    n.div_ceil(8) * 8
}

/// The smallest page size of the supported platforms: 4 KiB.
pub const PAGE: usize = 4096;

/// `bytes` as lowercase hexadecimal digits, two per byte.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(2 * bytes.len());
    for b in bytes {
        let _infallible = write!(out, "{b:02x}");
    }
    out
}
