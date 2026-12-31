// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The integration tests of `everygraph-ingest`, one module a file, in one binary
//! (CONTRIBUTING.md, "Tests").
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code: files, threads, processes and the environment"
)]

mod any_case;
mod as_written;
mod build;
mod build_columns;
mod corpus;
mod crash;
mod dataset;
mod faults;
mod golden;
mod graph;
mod header;
mod missing;
mod native;
mod parquet;
mod read_back;
mod readings;
mod records;
mod resume;
mod retention;
mod separators;
mod spreadsheet;
#[path = "../support/mod.rs"]
mod support;
mod table;
mod text;
mod wide;
