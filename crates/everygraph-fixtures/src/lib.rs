// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The test fixtures of Everygraph that need the format and I/O crates: [`stored`], one
//! adjacency in every storage the sources read, and lists encoded; [`mod@file`], a graph file as a build
//! writes it; [`command`], the words of a command that the program prints; [`counted`], a byte source that counts what is read from it; and, with the
//! feature `schema`, `schema`, the JSON schemas of the docs; [`tables`], tables as programs save
//! them.
//!
//! A development crate (`publish = false`). Graphs, corpora and random numbers come from
//! `everygraph-oracle`, which stays below the format and I/O crates: their own tests use
//! it, and its references must not depend on the code they check. A crate's
//! `tests/support` holds only what is its own (CONTRIBUTING.md, "Tests").

#![forbid(unsafe_code)]

pub mod command;
pub mod counted;
pub mod file;
#[cfg(feature = "schema")]
pub mod schema;
pub mod stored;
pub mod tables;

pub use counted::Counted;
pub use stored::{Stored, encoded};
