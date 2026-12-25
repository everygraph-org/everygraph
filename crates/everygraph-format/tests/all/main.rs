// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The integration tests of `everygraph-format`, one module a file, in one binary
//! (CONTRIBUTING.md, "Tests").

mod columns;
mod container;
mod damage;
mod errors;
mod faults;
mod identity;
mod results;
mod stats;
mod stored;
mod stream;
mod summed;
#[path = "../support/mod.rs"]
mod support;
mod verify;
mod verify_columns;
