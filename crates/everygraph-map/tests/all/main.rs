// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The integration tests of `everygraph-map`: the layout, and one module a part of the
//! `.egmap` file (`docs/spec/egmap.md`), in one binary (CONTRIBUTING.md, "Tests").

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

mod arrays;
mod builder;
mod container;
// The generators of graphs of the community tests.
#[path = "../../../everygraph-community/tests/support/mod.rs"]
mod graphs;
mod layout;
mod metadata;
#[path = "../support/mod.rs"]
mod support;
mod tile;
mod views;
mod writer;

use std::fmt::Debug;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_map::egmap::{EgmapError, MapReader, Verified};

type Mem = MemorySource<Vec<u8>>;

/// A budget of 256 MiB: every test's `verify` runs under a limit, so the memory it
/// keeps per declared region is counted (§ 9).
fn bounded() -> Memory {
    Memory::from(Arc::new(Budget::new(256 << 20)))
}

fn open(file: Vec<u8>) -> Result<MapReader<Mem>, EgmapError> {
    MapReader::open(Mem::new(file))
}

fn verify(file: Vec<u8>) -> Result<Verified, EgmapError> {
    open(file)?.verify(&bounded())
}

/// Asserts that `result` is a refusal whose message holds `what`.
fn refused(result: Result<impl Debug, EgmapError>, what: &str) {
    match result {
        Err(EgmapError::Malformed(m)) if m.contains(what) => {}
        r => panic!("wanted a refusal for {what:?}: {r:?}"),
    }
}

fn read_array(reader: &MapReader<Mem>, name: &str) -> Vec<u8> {
    let s = reader.section(name).unwrap();
    (0..s.chunks())
        .flat_map(|i| reader.chunk(s, i).unwrap())
        .collect()
}
