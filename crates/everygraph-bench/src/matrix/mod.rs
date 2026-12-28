// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validation matrix (ADR 0030): graph families × sizes × budgets ×
//! machine shapes × operations, the guarantees checked in every cell, and the regret,
//! steps and gaps recorded.
//!
//! | Part | What it does |
//! |---|---|
//! | [`cell`] | `matrix cell`: one operation at one budget, planned and run as the product runs it; `matrix sweep`: the estimates at budgets 1% apart and the planner's thresholds |
//! | [`throttle`] | the slow drive: a rate limiter and counter in the positional read path |
//! | [`report`] | `matrix report`: guarantees per cell, regret, step and gap tables |
//! | `reserve` | the reserve of a cell's plan with its terms, as the cell records it |
//!
//! `tools/matrix.py` runs a subset of `bench/matrix.toml` on any machine: it asks the
//! sweeps where the thresholds and budgets are, runs each cell in a process of its own under the
//! machine's memory limit, measures the process's peak as the operating system counts
//! it, and writes one row per run (`bench/README.md`, "The validation matrix").

pub mod cell;
pub mod report;
mod reserve;
pub mod throttle;
