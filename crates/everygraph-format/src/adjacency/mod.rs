// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The compressed adjacency codec (ADR 0004, `docs/spec/eg-adjacency.md`).
//!
//! An adjacency of `n` sorted lists is stored as two parts:
//!
//! - **index**: one line of 64 bytes for each 48 nodes, with a byte for each of them, and the
//!   degrees and lengths of the long lists. Degrees, entry offsets and the place of each list
//!   come from the line of the node;
//! - **data**: line by line, the long lists (16 entries or more) as Stream `VByte` records of the
//!   zigzag-coded first neighbour (relative to the node) and of the gaps minus one, then the short
//!   ones as the differences of their entries from the node.
//!
//! A list is decoded by the scalar decoder or by a SIMD one ([`Decoder`]); all of them return
//! the same entries.
//!
//! A list holds each neighbour once (a pair); when some pair has more than one event,
//! a third part, the **events** ([`AdjacencyEvents`], announced by index flag bit 1),
//! gives each entry's event offsets (ADR 0028).
//!
//! The **statistics** of an adjacency ([`AdjacencyStats`], its `.stats` section) are
//! counts of its lists that a planner reads without a pass over them: a degree
//! histogram, hubs, entries per node range, loops and log-gap bits, and the size of the
//! in-lists ([`InLists`], counted by [`InListsCounter`]). A file without the section
//! gets its degree counts from the index ([`DegreeProfile::of`]).
//!
//! [`encode`] encodes a CSR held in memory. A build that does not hold the graph writes
//! the same bytes list by list with [`ListWriter`], in parts that are joined, and
//! [`encode_events`] makes the events.
//!
//! [`merge`] encodes the union of two adjacencies, list by list: the undirected
//! projection of a directed graph from its out- and in-adjacency. [`union_degrees`]
//! counts it without building it.
//!
//! ```
//! use everygraph_core::{Memory, MemoryKind, NodeId, Reservation};
//! use everygraph_format::adjacency::{Adjacency, Batch, encode};
//!
//! // Node 0 lists 1 and 2; node 1 lists 0; node 2 lists 0.
//! let encoded = encode(&[0, 2, 3, 4], &[1, 2, 0, 0]).unwrap();
//! let adjacency = Adjacency::new(&encoded.index, &encoded.data).unwrap();
//! assert_eq!(encoded.index.degree(NodeId::new(0)), 2);
//!
//! let memory = Memory::unlimited();
//! let mut held = Reservation::empty(&memory, "list", MemoryKind::Anonymous);
//! let mut buf = Vec::new();
//! let list = adjacency.neighbors(NodeId::new(0), &mut buf, &mut held).unwrap();
//! assert_eq!(list, &[1, 2]);
//!
//! let mut batch = Batch::default();
//! assert_eq!(adjacency.decode_nodes(0..3, 8192, &mut batch).unwrap(), 3);
//! assert_eq!(batch.list(2).targets, &[0]);
//! ```

mod batch;
mod data;
mod ef;
mod encode;
mod events;
mod index;
mod merge;
mod reader;
mod short;
#[macro_use]
mod simd;
mod stats;
mod svb;
mod writer;

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use everygraph_core::{InsufficientBudget, MemoryError, ReadError};

pub use batch::{Batch, List, SLACK};
pub use data::DataPart;
pub use encode::{Encoded, encode, encode_within, encoder_bytes};
pub use events::{AdjacencyEvents, EventPlaces, encode_events, events_section_bytes};
pub use index::{
    AdjacencyIndex, BATCH_ENTRIES, BATCH_NODES, IndexError, index_bytes_bound, window_bytes_bound,
};
pub use merge::{merge, merge_bytes_bound, union_degrees, union_growth};
pub use reader::Adjacency;
pub use simd::Decoder;
pub use stats::{
    AdjacencyStats, DEGREE_BUCKETS, DegreeProfile, GROUP_SHIFT, InLists, InListsCounter,
    ListCounts, MAX_RANGES, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
pub use writer::{ListWriter, Output, list_bytes, list_bytes_bound};

/// Why index bytes were refused by [`AdjacencyIndex::parse`] or data bytes by
/// [`Adjacency::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatError {
    /// Shorter than the header.
    Truncated,
    /// Not an adjacency index.
    BadMagic,
    /// A format version this reader does not know.
    UnsupportedVersion(u32),
    /// Feature flags this reader does not know.
    UnsupportedFlags(u32),
    /// The bytes do not have the length the header implies.
    Length {
        /// Length the header implies.
        expected: u64,
        /// Length given.
        actual: u64,
    },
    /// The lines of these nodes break a rule: the first that does, in node order.
    Nodes {
        /// The first node.
        first: u32,
        /// One past the last.
        end: u32,
        /// What is wrong.
        what: &'static str,
    },
    /// Structurally invalid.
    Invalid(&'static str),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "adjacency index shorter than its header"),
            Self::BadMagic => write!(f, "not an adjacency index (bad magic)"),
            Self::UnsupportedVersion(v) => {
                write!(f, "adjacency format version {v} is not supported")
            }
            Self::UnsupportedFlags(x) => {
                write!(f, "adjacency format flags {x:#x} are not supported")
            }
            Self::Length { expected, actual } => {
                write!(
                    f,
                    "adjacency part is {actual} bytes, its header implies {expected}"
                )
            }
            Self::Nodes { first, end, what } => {
                write!(f, "invalid adjacency index: nodes {first}..{end}: {what}")
            }
            Self::Invalid(what) => write!(f, "invalid adjacency index: {what}"),
        }
    }
}

impl Error for FormatError {}

/// Why [`encode`] refused its input.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// The offsets are not those of a CSR over the targets given.
    Offsets(&'static str),
    /// The list of this node is not strictly increasing.
    NotIncreasing {
        /// The node.
        node: u32,
    },
    /// A buffer of the encoder could not be allocated.
    OutOfMemory {
        /// Its size.
        bytes: u64,
    },
    /// The budget has no room for a buffer of the encoder; nothing was allocated.
    Budget(InsufficientBudget),
    /// The records of an input adjacency do not decode ([`merge`]).
    Decode(DecodeError),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offsets(what) => write!(f, "invalid CSR offsets: {what}"),
            Self::NotIncreasing { node } => {
                write!(f, "the list of node {node} is not strictly increasing")
            }
            Self::OutOfMemory { bytes } => write!(f, "could not allocate {bytes} bytes to encode"),
            Self::Budget(refused) => refused.fmt(f),
            Self::Decode(e) => e.fmt(f),
        }
    }
}

impl Error for EncodeError {}

impl From<MemoryError> for EncodeError {
    fn from(e: MemoryError) -> Self {
        match e {
            MemoryError::Budget(refused) => Self::Budget(refused),
            MemoryError::AllocationFailed { bytes, .. } => Self::OutOfMemory { bytes },
            _ => Self::OutOfMemory { bytes: u64::MAX },
        }
    }
}

/// Why lists were not decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Records that do not decode to what the index says: the data part is corrupt, or
    /// does not belong to this index.
    Corrupt {
        /// First node of the range in which the problem was found.
        first: u32,
        /// One past its last node.
        end: u32,
    },
    /// The bytes of the lists are not those that were written to the graph file.
    Damaged {
        /// The section of the file that holds them.
        section: Arc<str>,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt { first, end } => {
                write!(f, "corrupt adjacency records in nodes {first}..{end}")
            }
            Self::Damaged { section } => {
                let section = Arc::clone(section);
                ReadError::Damaged { section }.fmt(f)
            }
        }
    }
}

impl Error for DecodeError {}

/// Why [`Adjacency::neighbors`] gave no list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListError {
    /// The record of the node is corrupt.
    Decode(DecodeError),
    /// The budget has no room for the buffer of the list; nothing was allocated.
    Budget(InsufficientBudget),
    /// The budget had room, but the allocator refused the buffer.
    OutOfMemory {
        /// Its size.
        bytes: u64,
    },
}

impl From<DecodeError> for ListError {
    fn from(e: DecodeError) -> Self {
        Self::Decode(e)
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(e) => e.fmt(f),
            Self::Budget(refused) => refused.fmt(f),
            Self::OutOfMemory { bytes } => {
                write!(f, "could not allocate {bytes} bytes for an adjacency list")
            }
        }
    }
}

impl Error for ListError {}
