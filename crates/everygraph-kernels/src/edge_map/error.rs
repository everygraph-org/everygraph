// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Why a driver failed.

use std::error::Error as StdError;
use std::fmt;

use everygraph_core::{InsufficientBudget, MemoryError, ReadError};
use everygraph_format::adjacency::{DecodeError, FormatError};

/// Why a driver failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Compressed records that do not decode to what the index says.
    Decode(DecodeError),
    /// A data part that does not belong to its index.
    Format(FormatError),
    /// The lists could not be read, or are not those that were written to the graph file.
    Read(ReadError),
    /// The list of `node` names `target`, which is not a node of the graph: the input is
    /// corrupt.
    Target {
        /// The node whose list is corrupt.
        node: u32,
        /// The entry that is out of range.
        target: u32,
    },
    /// Arrays that are not a graph, or a column a kernel cannot use.
    Invalid(&'static str),
    /// A buffer does not fit in the memory budget.
    Memory(MemoryError),
    /// A weight or a cost that the kernel cannot use: negative, NaN or infinite
    /// (`docs/spec/graph-semantics.md` § 4.4). `entry` is its position in the column.
    Weight {
        /// The column: `weight`, or `out` and `inn` of a directed projection.
        column: &'static str,
        /// The position of the value in its per-entry column.
        entry: u64,
        /// The value.
        value: f64,
    },
    /// The smallest and the largest positive weight are too far apart for the state of the
    /// kernel, at its precision.
    Spread,
    /// A parameter that the kernel cannot use: an empty seed set, a node that is not in
    /// the graph.
    Argument(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(e) => e.fmt(f),
            Self::Format(e) => e.fmt(f),
            Self::Read(e) => e.fmt(f),
            Self::Target { node, target } => write!(
                f,
                "the list of node {node} names {target}, which is not a node of the graph"
            ),
            Self::Invalid(what) => write!(f, "not a graph: {what}"),
            Self::Memory(e) => e.fmt(f),
            Self::Weight {
                column,
                entry,
                value,
            } => write!(
                f,
                "entry {entry} of `{column}` has weight {value}; a weight must be finite and \
                 not negative"
            ),
            Self::Spread => f.write_str(
                "the smallest and the largest positive weight are too far apart for the \
                 state's precision",
            ),
            Self::Argument(what) => f.write_str(what),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Decode(e) => Some(e),
            Self::Format(e) => Some(e),
            Self::Read(e) => Some(e),
            Self::Memory(e) => Some(e),
            Self::Target { .. }
            | Self::Invalid(_)
            | Self::Weight { .. }
            | Self::Spread
            | Self::Argument(_) => None,
        }
    }
}

impl From<DecodeError> for Error {
    fn from(e: DecodeError) -> Self {
        match e {
            DecodeError::Damaged { section } => Self::Read(ReadError::Damaged { section }),
            corrupt @ DecodeError::Corrupt { .. } => Self::Decode(corrupt),
        }
    }
}

impl From<ReadError> for Error {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<MemoryError> for Error {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

impl From<InsufficientBudget> for Error {
    fn from(e: InsufficientBudget) -> Self {
        Self::Memory(e.into())
    }
}
