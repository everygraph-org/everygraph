// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The on-disk formats of Everygraph.
//!
//! What lives here:
//!
//! - [`adjacency`]: the compressed adjacency codec (ADR 0004,
//!   `docs/spec/eg-adjacency.md`). An adjacency stores pairs, each neighbour once, and
//!   the events of repeated pairs in a `.events` section (ADR 0028); counts of its lists
//!   that a planner reads are in a `.stats` section.
//! - [`container`]: the `.eg` container (ADR 0007, `docs/spec/eg-container.md`):
//!   named, BLAKE3-hashed sections behind a table of contents, appended and committed
//!   by a crash-safe protocol over `everygraph_core::ByteSink`; and the results kept in
//!   it, found by the graph's identity and a cache key.
//! - [`columns`]: property columns (ADR 0009, `docs/spec/eg-columns.md`): each a
//!   complete Arrow IPC file in a section, beside a layout and statistics.
//! - [`identity`]: the logical digests of a graph: the graph identity results are keyed
//!   by, and one digest per property column, both independent of the encoding
//!   (`docs/spec/eg-container.md` § 6).
//! - [`verify`]: what `everygraph verify` checks: the container's rules, every section's
//!   hash and every adjacency's structure.
//!
//! The crate reads bytes it is given and never opens files, starts threads or reads the
//! clock, so it builds for wasm32; parallel work goes through `everygraph_core::par`.
//! `unsafe` is confined to the SIMD decoders (`adjacency::simd`); everything else is safe
//! code.

// The portability lints cannot be allowed away (see clippy.toml). `unsafe_code` is
// denied by the workspace and allowed in the one registered module.
#![forbid(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

pub mod adjacency;
pub mod columns;
pub mod container;
pub mod identity;
pub mod verify;

pub mod trial_blocks;
