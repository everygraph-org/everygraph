// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From input data to an analysis-ready graph. What lives here: the readers of
//! text ([`text`]) and of Parquet ([`parquet`]), which give their rows as columns ([`table`]),
//! the identifier dictionary ([`ids`]) and the graph build ([`build`]), which reads any such
//! table and writes the sections of a `.eg` graph: each adjacency as pairs and, when some
//! pair repeats, its `.events` section (ADR 0028). [`graph`] opens what the build
//! wrote. With the feature `native`, `native` makes a graph file from a file: a job
//! that keeps its finished phases in its scratch directory and continues from them
//! after a stop, the output's name, and a file never left half-written.

#![forbid(unsafe_code)]
// The portability lists of `clippy.toml` hold for the crate's own code; unit tests use
// files, threads and the clock.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::disallowed_macros,
        reason = "unit tests use files, threads and the clock"
    )
)]

pub mod build;
pub mod graph;
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub mod hooks;
pub mod ids;
#[cfg(feature = "native")]
#[allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the native job opens files and reads the environment; wasm32 builds leave out its feature"
)]
pub mod native;
pub mod parquet;
pub mod table;
pub mod text;
mod zstd;
