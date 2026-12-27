// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The compressed adjacency codec (DESIGN D4, `docs/spec/eg-adjacency.md`).
//!
//! An adjacency of `n` sorted lists is stored as two parts:
//!
//! - **data**: one record per non-empty list, in node order — Stream VByte of the
//!   zigzag-coded first neighbour (relative to the node) and of the gaps minus one;
//! - **index**: a header, node-aligned blocks of about 64 Ki entries, and two
//!   Elias–Fano sequences of `n + 1` values each: the byte offset of every record and the
//!   entry offset (cumulative degree) of every list.
//!
//! Degrees and entry offsets come from the index alone. A list is found through its
//! byte offset, and decoded by the scalar decoder or by a SIMD one ([`Decoder`]); all
//! of them return the same bytes.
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
//! the same bytes list by list: [`append_record`] for the data, [`IndexBuilder`] for the
//! index and its degree counts, and [`encode_events`] for the events.
//!
//! [`merge`] encodes the union of two adjacencies, list by list: the undirected
//! projection of a directed graph from its out- and in-adjacency. [`union_degrees`]
//! counts it without building it.
//!
//! ```
//! use everygraph_core::{Memory, MemoryKind, NodeId, Reservation};
//! use everygraph_format::adjacency::{AdjacencyIndex, Adjacency, Batch, encode};
//!
//! // Node 0 lists 1 and 2; node 1 lists 0; node 2 lists 0.
//! let encoded = encode(&[0, 2, 3, 4], &[1, 2, 0, 0]).unwrap();
//! let index = AdjacencyIndex::parse(&encoded.index).unwrap();
//! let adjacency = Adjacency::new(&index, &encoded.data).unwrap();
//! assert_eq!(index.degree(NodeId::new(0)), 2);
//!
//! let memory = Memory::unlimited();
//! let mut held = Reservation::empty(&memory, "list", MemoryKind::Anonymous);
//! let mut buf = Vec::new();
//! let list = adjacency.neighbors(NodeId::new(0), &mut buf, &mut held).unwrap();
//! assert_eq!(list, &[1, 2]);
//!
//! let mut batch = Batch::default();
//! assert_eq!(adjacency.decode_nodes(0..3, 8192, &mut batch).unwrap(), 3);
//! assert_eq!(batch.list(2), &[0]);
//! ```

mod decode;
mod ef;
mod encode;
mod events;
mod index;
pub mod lines;
mod merge;
mod reader;
#[macro_use]
mod simd;
mod stats;
mod stream;
mod svb;

use std::error::Error;
use std::fmt;

use everygraph_core::{InsufficientBudget, MemoryError};

pub use decode::{Batch, SLACK};
pub use encode::{BLOCK_ENTRIES, BLOCK_NODES, Encoded, encode};
pub use events::AdjacencyEvents;
#[doc(hidden)]
pub use events::Announces;
pub use index::AdjacencyIndex;
pub use merge::{merge, union_degrees};
pub use reader::Adjacency;
pub use simd::Decoder;
pub use stats::{
    AdjacencyStats, DEGREE_BUCKETS, DegreeProfile, InLists, InListsCounter, LINE_SHIFT, ListCounts,
    MAX_RANGES, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
pub use stream::{
    IndexBuilder, append_record, encode_events, events_section_bytes, index_bytes_bound,
    record_bound, record_bytes,
};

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
    /// A block coded with a codec this reader does not know (version 1 reserves the
    /// field for an archival codec).
    UnsupportedBlockCodec {
        /// The block.
        block: u64,
        /// Its codec byte.
        codec: u8,
    },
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
            Self::UnsupportedVersion(1) => f.write_str(
                "the adjacency has version 1 of the format, which is no longer read: \
                 build the graph file again",
            ),
            Self::UnsupportedVersion(v) => {
                write!(f, "adjacency format version {v} is not supported")
            }
            Self::UnsupportedFlags(x) => {
                write!(f, "adjacency format flags {x:#x} are not supported")
            }
            Self::UnsupportedBlockCodec { block, codec } => {
                write!(
                    f,
                    "block {block} uses codec {codec}, which is not supported"
                )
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

/// Records that do not decode to what the index says: the data part is corrupt, or
/// does not belong to this index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// First node of the range in which the problem was found.
    pub first: u32,
    /// One past its last node.
    pub end: u32,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "corrupt adjacency records in nodes {}..{}",
            self.first, self.end
        )
    }
}

impl Error for DecodeError {}

/// Why [`Adjacency::neighbors`] gave no list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
