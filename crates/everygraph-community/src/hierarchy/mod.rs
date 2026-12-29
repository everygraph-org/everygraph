// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The community hierarchy kept in the graph file (`docs/spec/eg-communities.md`): every
//! level of a [`Communities`](crate::Communities) result with exact counts and its
//! quotient graph, stored as one result with parts (`docs/spec/eg-container.md` § 6).
//!
//! - [`store`] and [`store_weighted`] write it level by level, from the finest: each
//!   quotient graph is built from the one below, written as a compressed adjacency whose
//!   events give its weights, and dropped, so at most two levels are in memory at once.
//! - [`Hierarchy`] reads it: membership at any level, the community table, parents,
//!   ancestors and descendants, the members of a community, the quotient graphs.
//! - [`check`] is what `everygraph verify --deep` runs on it: the conservation of node
//!   counts, volumes and internal weights across levels and against the graph.
//!
//! Levels are numbered from 1 at the coarsest; communities at every level from 0 by
//! decreasing node count, then by their smallest node (`docs/api-sketch.md` § 2.12). The
//! numbering is a function of the partition, so a deterministic run (ADR 0014) gives
//! every community the same id on every run.

pub(crate) mod check;
pub(crate) mod graph;
pub(crate) mod read;
pub(crate) mod write;

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;

use everygraph_core::ReadError;
use everygraph_format::adjacency::{EncodeError, FormatError, IndexError};
use everygraph_format::container::{ContainerError, GraphIdentity, ResultKey};
use everygraph_kernels::edge_map::Error;

pub use check::check;
pub use read::{Hierarchy, StoredWeights};
pub use write::{store, store_levels, store_weighted};

use crate::leiden::{Mode, Options, Refinement, SplitAt};

/// The operation of the result (`results/communities/<key>`).
pub const OPERATION: &str = "communities";
/// The version of the layout and of the algorithm that fills it, in the key.
pub const VERSION: u32 = 2;

/// The parts of a level `level` (`<level>/nodes` and so on), and of the result.
fn part(level: u32, name: &str) -> String {
    format!("{level}/{name}")
}
const MEMBERSHIP: &str = "membership";
const NODES: &str = "nodes";
const INTERNAL: &str = "internal";
const VOLUME: &str = "volume";
const SKEW: &str = "skew";
const PARENT: &str = "parent";
const QUOTIENT: &str = "quotient";

/// The parameter of a key that names what gives each pair its weight, and that which says
/// whether the run read the directions of the weights.
pub(crate) const WEIGHT: &str = "weight";
const DIRECTION: &str = "use_direction";
/// The fact that gives the scale of the weights.
pub(crate) const WEIGHT_SCALE: &str = "run.weight_scale";

/// Whether a run of these parameters read the directions of its weights.
pub(crate) fn directed(parameters: &BTreeMap<String, String>) -> bool {
    parameters.get(DIRECTION).is_some_and(|d| d == "true")
}

/// The events that an entry of a stored quotient or sibling graph has beyond its weight, in a
/// result of these parameters. A section of events gives each entry one or more, and the
/// weight of a real pair may be 0.
pub(crate) fn beyond(parameters: &BTreeMap<String, String>) -> u64 {
    u64::from(parameters.contains_key(WEIGHT))
}

/// What gives each pair its weight, as the key of a result names it
/// (`docs/spec/eg-container.md` § 6, "Other parameters").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairWeight<'a> {
    /// Its number of edges.
    Edges,
    /// The column of the edges of this name.
    Column(&'a str),
}

impl<'a> PairWeight<'a> {
    /// The weight that a key names as `weight`.
    fn parse(weight: &'a str) -> Option<Self> {
        match weight {
            "edges" => Some(Self::Edges),
            _ => weight.strip_prefix("column ").map(Self::Column),
        }
    }
}

impl fmt::Display for PairWeight<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Edges => f.write_str("edges"),
            Self::Column(name) => write!(f, "column {name}"),
        }
    }
}

/// The key of the hierarchy of a Leiden run with `options` on the graph `graph`, where each
/// pair weighs 1: every option that can change the result, none that cannot. (But for
/// `Arms::refined`: such a run ends before it has communities, so it is measured and never
/// stored.)
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn key(graph: GraphIdentity, options: &Options) -> Result<ResultKey, ContainerError> {
    leiden_key(graph, OPERATION, VERSION, options)
}

/// [`key`] for a run where a pair weighs `weight`.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn weighted_key(
    graph: GraphIdentity,
    options: &Options,
    weight: PairWeight<'_>,
) -> Result<ResultKey, ContainerError> {
    key(graph, options)?.with(WEIGHT, &weight.to_string())
}

/// The key of a result of `operation` made from a Leiden run with `options`.
pub(crate) fn leiden_key(
    graph: GraphIdentity,
    operation: &str,
    version: u32,
    options: &Options,
) -> Result<ResultKey, ContainerError> {
    let arms = options.arms();
    let iterations = if arms.converge {
        format!("converge {}", options.iterations)
    } else {
        options.iterations.to_string()
    };
    let refinement = match arms.refinement {
        Refinement::Greedy | Refinement::Connected => "greedy".to_owned(),
        Refinement::Randomized { theta } => format!("randomized {theta}"),
    };
    let split = match arms.split {
        SplitAt::Last => "last",
        SplitAt::EveryLevel => "every level",
    };
    ResultKey::new(
        graph,
        operation,
        version,
        options.mode == Mode::Deterministic,
    )?
    .with("method", "leiden")?
    .with("objective", options.objective.name())?
    .with(DIRECTION, &options.use_direction.to_string())?
    .with("iterations", &iterations)?
    .with("resolution", &options.resolution.to_string())?
    .with("seed", &options.seed.to_string())?
    .with("refinement", &refinement)?
    .with("prolong", &arms.prolong.to_string())?
    .with("split", split)
}

/// Why a hierarchy could not be stored or read.
#[derive(Debug)]
#[non_exhaustive]
pub enum HierarchyError {
    /// The graph could not be read, or a buffer did not fit the budget.
    Graph(Error),
    /// The file could not be read or written.
    File(ContainerError),
    /// The communities or the stored hierarchy break a rule: one sentence.
    Invalid(String),
    /// An argument out of range: a level that does not exist, a community beyond the
    /// count.
    Argument(&'static str),
}

impl fmt::Display for HierarchyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Graph(e) => e.fmt(f),
            Self::File(e) => e.fmt(f),
            Self::Invalid(what) => f.write_str(what),
            Self::Argument(what) => f.write_str(what),
        }
    }
}

impl StdError for HierarchyError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Graph(e) => Some(e),
            Self::File(e) => Some(e),
            Self::Invalid(_) | Self::Argument(_) => None,
        }
    }
}

impl From<Error> for HierarchyError {
    fn from(e: Error) -> Self {
        Self::Graph(e)
    }
}

impl From<everygraph_core::MemoryError> for HierarchyError {
    fn from(e: everygraph_core::MemoryError) -> Self {
        Self::Graph(e.into())
    }
}

impl From<ContainerError> for HierarchyError {
    fn from(e: ContainerError) -> Self {
        Self::File(e)
    }
}

impl From<ReadError> for HierarchyError {
    fn from(e: ReadError) -> Self {
        Self::File(e.into())
    }
}

impl From<FormatError> for HierarchyError {
    fn from(e: FormatError) -> Self {
        Self::Invalid(e.to_string())
    }
}

impl From<IndexError> for HierarchyError {
    fn from(e: IndexError) -> Self {
        match e {
            IndexError::Read(e) => e.into(),
            IndexError::Memory(e) => e.into(),
            IndexError::Format(e) => e.into(),
        }
    }
}

impl From<EncodeError> for HierarchyError {
    fn from(e: EncodeError) -> Self {
        match e {
            EncodeError::Budget(refused) => Self::Graph(Error::Memory(refused.into())),
            EncodeError::OutOfMemory { bytes } => Self::Graph(Error::Memory(
                everygraph_core::MemoryError::AllocationFailed {
                    purpose: "quotient graph",
                    bytes,
                },
            )),
            other => Self::Invalid(other.to_string()),
        }
    }
}
