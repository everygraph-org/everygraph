// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The fuzz targets of `everygraph-ingest`: the readers of text, of Parquet and of the identifier
//! dictionary. `fuzz_targets/` holds the
//! libFuzzer binary and `examples/replay.rs` the replay outside libFuzzer
//! (CONTRIBUTING.md, "Fuzzing").

pub mod ids;
pub mod parquet;
pub mod text;

/// Every target of the package.
pub const TARGETS: [everygraph_fuzz_harness::Target; 3] =
    [text::TARGET, parquet::TARGET, ids::TARGET];
