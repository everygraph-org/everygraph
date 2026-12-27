// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Version 2 of the adjacency: lines of 48 nodes (`docs/spec/eg-adjacency.md`, ADR 0042).

mod batch;
mod encode;
mod index;
mod merge;
mod reader;
pub(super) mod short;
mod stats;
mod writer;

pub use batch::{Batch, SLACK};
pub use encode::{Encoded, encode};
pub use index::{
    AdjacencyIndex, BATCH_ENTRIES, BATCH_NODES, IndexError, index_bytes_bound, window_bytes_bound,
};
pub use merge::{merge, union_degrees};
pub use reader::Adjacency;
pub use stats::{
    AdjacencyStats, DEGREE_BUCKETS, DegreeProfile, GROUP_SHIFT, InLists, InListsCounter,
    ListCounts, MAX_RANGES, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
pub use writer::{ListWriter, Output, list_bytes, list_bytes_bound};
