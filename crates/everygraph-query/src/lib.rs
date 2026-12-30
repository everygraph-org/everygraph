// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Point queries and filtered views. The point queries: the neighbours of nodes, whether
//! two nodes are joined, their common neighbours, the edges between two node sets, and the
//! nodes within `k` hops of one node (`docs/api-sketch.md` § 3.2, ADR 0021).
//!
//! What lives here:
//!
//! - [`operations`]: the entry of each query in the registry (ADR 0032), by which the engine
//!   plans, admits and runs it, and the command line and Python offer it.
//! - [`QueryGraph`]: the lists a query reads — the out-adjacency, and the in-adjacency of a
//!   directed graph — from any [`Source`](everygraph_kernels::edge_map::Source) of the
//!   edge-map framework (the compressed lists, a raw copy, a stream), with the
//!   [`PairValues`](everygraph_kernels::operation::PairValues) that rows report. Every source gives the same rows.
//! - [`Reader`]: one per thread. It holds the decode buffers, and every query is a
//!   method of it. Many readers query one graph at once: the graph is read only.
//! - [`views`]: filtered views: predicates on node, pair and event columns, node sets and
//!   community membership, combined into a [`ViewSpec`] that one pass over the parent
//!   turns into an `edge_map::View`, held as a mask or materialized by the planner's
//!   rule. Every kernel runs on a view as on a graph.
//!
//! **Order and semantics.** Rows follow `docs/api-sketch.md` § 2.12; kept loops and
//! repeated pairs follow `docs/spec/graph-semantics.md` § 6. A batch takes a column of
//! nodes and returns one table in the order the nodes were given, `limit` applying to
//! each node. A query runs on the calling thread, in that order, and reads only the
//! graph: its rows do not depend on the thread count by construction. A cut by `limit`
//! gives the same rows on every run; a cut by `timeout` does not.
//!
//! **Cost.** A query reads only the lists it needs. `neighbors` and `khop` decode a
//! list only as far as they read it, in parts. A cut `neighbors` on a hub costs what
//! it returns. A cut `khop` also reads the entries of the nodes it met before, which
//! can be most of a hop's lists when its nodes are well joined. Rows that are ranked for a
//! caller that shows the first of them ([`EdgeRows::showing`]) are read all, and held few at a
//! time.
//!
//! **Memory.** An entry counts the most that its query holds, and the plan of the engine
//! admits it; every buffer is then held through the budget. The crate refuses nothing
//! itself.
//!
//! **Time.** The crate reads no clock (it builds for wasm32): a `timeout` is a
//! [`Deadline`](everygraph_kernels::operation::Deadline) that the caller implements.

// The portability and allocation lists in `clippy.toml` cannot be allowed away.
#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use everygraph_kernels::edge_map::{Compressed, Error};
use everygraph_kernels::operation::{Entry, QueryInput};

mod entries;
mod graph;
mod khop;
mod neighbors;
mod pairs;
mod rows;
mod seen;
pub mod views;

pub use graph::{QueryGraph, Reader};
pub use khop::Hops;
pub use pairs::Common;
pub use rows::EdgeRows;
pub use views::{ColumnView, Filtered, Predicate, Scalar, Test, Values, ViewSpec};

/// The queries, in the order the help lists them.
#[must_use]
pub fn operations() -> Vec<&'static Entry> {
    vec![
        &neighbors::NEIGHBORS,
        &khop::KHOP,
        &neighbors::HAS_EDGE,
        &pairs::COMMON_NEIGHBORS,
        &pairs::EDGES_BETWEEN,
    ]
}

impl<'a> QueryGraph<'a, Compressed<'a>> {
    /// The lists of a call.
    fn of(input: &QueryInput<'a>) -> Result<Self, Error> {
        let [out, inn] = input.pairs;
        let inn = input.inn.map(|lists| (lists, inn));
        Self::new((input.out, out), inn, input.directed)
    }
}

/// Which lists a query follows (`docs/api-sketch.md` § 2.4). On an undirected graph
/// every value means the same: all neighbours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    /// Out-neighbours.
    #[default]
    Out,
    /// In-neighbours: the in-adjacency.
    In,
    /// Both: the undirected projection.
    Both,
}

impl Direction {
    /// The one that a call names.
    fn named(name: &str) -> Self {
        match name {
            "in" => Self::In,
            "both" => Self::Both,
            _ => Self::Out,
        }
    }
}

/// The checked `limit` of a query, as a row count.
fn rows_of(limit: u64) -> Result<usize, Error> {
    if limit == 0 {
        return Err(Error::Invalid("limit must be at least 1"));
    }
    Ok(usize::try_from(limit).unwrap_or(usize::MAX))
}
