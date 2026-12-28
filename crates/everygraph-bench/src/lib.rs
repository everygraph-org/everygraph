// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The library half of `everygraph-bench`: the dataset registry and fetcher
//! ([`datasets`]), the benchmark harness ([`harness`]), the
//! validation matrix ([`matrix`]) and the raw CSR inputs of the reference
//! tools ([`export`]). Other
//! tools (the correctness oracle) find datasets by name through
//! [`datasets`].

#![forbid(unsafe_code)]

pub mod datasets;
pub mod export;
pub mod harness;
pub mod matrix;
