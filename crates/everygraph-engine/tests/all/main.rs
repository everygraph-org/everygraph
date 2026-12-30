// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The integration tests of `everygraph-engine`, one module a file, in one binary
//! (CONTRIBUTING.md, "Tests").

mod hints;
mod loops;
mod queries;
mod run;
#[path = "../schema/mod.rs"]
mod schema;
mod weights;
