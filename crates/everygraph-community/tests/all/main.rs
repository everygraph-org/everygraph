// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The integration tests of `everygraph-community`, one module a file, in one binary
//! (CONTRIBUTING.md, "Tests").

mod hierarchy;
mod leiden;
mod map;
mod memory;
mod regions;
#[path = "../support/mod.rs"]
mod support;
mod weighted;
mod weights;
