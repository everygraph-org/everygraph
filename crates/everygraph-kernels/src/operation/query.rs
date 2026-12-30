// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a query runs: an operation that answers about the nodes it is given, from their
//! lists alone (ADR 0021). A kernel gets its lists as an edge map, whose plan walks every
//! node; a query gets them as the file has them, on the thread that calls it.

use std::fmt;

use everygraph_core::Memory;

use super::{Args, EntryValues, First, Output};
use crate::edge_map::{Compressed, Error};

/// What a query computes: its rows, from its lists.
pub type Query = fn(&Args, &QueryInput<'_>, &Memory) -> Result<Output, Error>;

/// The lists that a query reads, and what the file has for each of their entries.
#[derive(Clone, Copy)]
pub struct QueryInput<'a> {
    /// The out-lists; the lists of an undirected graph.
    pub out: &'a Compressed<'a>,
    /// The in-lists of a directed graph, when the call reads them.
    pub inn: Option<&'a Compressed<'a>>,
    /// Whether the graph is directed.
    pub directed: bool,
    /// The values of the entries of `out`, and of `inn`.
    pub pairs: [PairValues<'a>; 2],
    /// When the query stops.
    pub deadline: &'a dyn Deadline,
}

impl fmt::Debug for QueryInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryInput")
            .field("directed", &self.directed)
            .field("in_lists", &self.inn.is_some())
            .field("pairs", &self.pairs)
            .finish_non_exhaustive()
    }
}

/// The values of the pairs of some lists (`docs/api-sketch.md` § 3.4), one for each entry:
/// those that the graph has.
#[derive(Clone, Copy, Debug, Default)]
pub struct PairValues<'a> {
    /// The number of edges; `None` where each pair has one.
    pub edges: Option<&'a dyn EntryValues<u64>>,
    /// The sum of the weight.
    pub weight: Option<&'a dyn EntryValues<f64>>,
    /// The first time, and the last.
    pub times: Option<&'a dyn EntryValues<[i64; 2]>>,
}

/// When a query must stop: at its `timeout`, or because the caller asked for it. The caller
/// reads the clock; a query asks between lists and within long ones.
pub trait Deadline {
    /// Whether the time is up.
    fn passed(&self) -> bool;
}

impl<F: Fn() -> bool> Deadline for F {
    fn passed(&self) -> bool {
        self()
    }
}

/// The parameter whose value, in seconds, is the most time that a query takes.
pub const TIMEOUT: &str = "timeout";

/// The parameter whose value is the most rows that a query gives, of each node that it is asked
/// about when there are several.
pub const LIMIT: &str = "limit";

/// The holder of the rows that a query gives: its result, which the caller holds once it is done.
pub const ROWS: &str = "rows";

/// The rows of a query that its caller asks for: those that its limit leaves are the first by
/// `by`, and not by the order that its operation declares ([`Schema::first`](super::Schema)).
/// Whichever they are, a query gives them in the order of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    /// The order: the highest or the lowest of a column.
    pub by: First,
    /// How many of them the caller shows, when it shows no others: a query then gives these alone,
    /// and says how many there were ([`Output::ranked`]).
    pub rows: Option<usize>,
}

/// What cut a result short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// Its `limit`: the rows kept are the first ones of the whole answer, on every run.
    Limit,
    /// Its `timeout`: the rows depend on the machine's speed.
    Timeout,
}

/// Where a query stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    /// In this hop.
    Hop(u32),
    /// At the limit of so many of the nodes given, each of which has one.
    Nodes {
        /// Those with more rows.
        cut: u64,
        /// The nodes given.
        of: u64,
    },
}

/// `hop 2`, `3 of 40 nodes`.
impl fmt::Display for Reached {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hop(hop) => write!(f, "hop {hop}"),
            Self::Nodes { cut, of } => write!(f, "{cut} of {of} nodes"),
        }
    }
}

/// A result that is cut short (`docs/api-sketch.md` § 2.5): `meta["truncated"]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Truncated {
    /// What cut it.
    pub by: Cut,
    /// The limit asked for.
    pub limit: u64,
    /// The rows that the query found.
    pub rows: u64,
    /// Where it stopped, when it says more than the rows.
    pub reached: Option<Reached>,
    /// The rows of the whole answer, when known without more work: a stored degree.
    pub total: Option<u64>,
}
