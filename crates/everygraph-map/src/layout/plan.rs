// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a layout: the bytes of its stages and its passes over the graph, counted
//! from the stored tree before anything is held.

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSource, InsufficientBudget, MAX_ALLOCATION_BYTES, Memory, MemoryError};

use super::place;

/// Bytes a region in the stage that places the regions: its first child (4), its nodes
/// (4), its internal weight and its volume (16) and its disc (12).
pub(super) const REGION_PLACES: u64 = 36;
/// Bytes a region in the stage that places the nodes: its disc (12), the radius of its
/// nodes (4), its first node (4), its first cell (8), and the next node while the nodes
/// are grouped (4).
pub(super) const REGION_NODES: u64 = 32;
/// Bytes a node in that stage: its leaf (4), its position in the order of the leaves (4),
/// its place (8), and where the scan's blocks start (1 at most).
pub(super) const PER_NODE: u64 = 17;
/// Entries that a reader of the sibling graph decodes at once, about.
pub(super) const SIBLING_BATCH: usize = 4096;
/// The least that the pairs inside the leaves get is this share of them all: they are at
/// most 8 bytes a node in leaves of 64 nodes, so a smaller budget would save less than half
/// a byte a node and read the graph more times.
const LEAST_SHARE: u64 = 16;
/// The arrays that each stage holds at once, at most, each of which a page backend rounds.
/// The first: the five of [`REGION_PLACES`] and a part of the sibling graph. The second: the
/// seven of [`REGION_NODES`] and [`PER_NODE`], the pairs, and the starts of the blocks.
const ARRAYS: [u64; 2] = [6, 9];

/// The cells of 64 bits that hold which nodes of a leaf of `nodes` nodes are neighbours: a
/// bit for each two. A leaf of one node has none.
pub(super) fn cells(nodes: u32) -> u64 {
    if nodes < 2 {
        return 0;
    }
    u64::from(nodes) * u64::from(nodes.div_ceil(64))
}

/// A stage of a layout and the bytes it holds at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// What it does.
    pub name: &'static str,
    /// The bytes that grow with the regions, the nodes and the sibling graph.
    pub state: u64,
    /// The bytes of the workers: their readers and the room they place in.
    pub workers: u64,
    /// The least it needs for the pairs inside the leaves, 0 for a stage without them.
    pub least_pairs: u64,
}

/// The memory and the passes of a layout. [`build`](super::build) stays within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The stages, in order.
    pub stages: [Stage; 2],
    /// The bytes given to the pairs inside the leaves of one batch.
    pub pairs: u64,
    /// The batches of whole leaves, each one pass over the graph's lists: at the least budget
    /// about 16 on a large graph, and nearly twice as many where the leaves are few.
    pub passes: u32,
    /// The most children of a region or nodes of a leaf.
    pub(super) widest: u32,
    /// The threads that it counts, and the window that they read the sibling graph in.
    pub(super) workers: usize,
    pub(super) window: usize,
}

impl Plan {
    /// The plan of a layout of `tree` within the bytes that `memory` has left, on `workers`
    /// threads, whose readers of the graph hold at most `reader` bytes each and read the
    /// sibling graph in windows of `window` bytes. The least that a refusal names depends
    /// on nothing else.
    ///
    /// # Errors
    ///
    /// A budget error whose `needed` is the least that the layout runs in, before
    /// anything is held; [`MemoryError::AllocationFailed`] for a tree with a region of more
    /// than 8,191 children or nodes to place, whose room is more than one allocation
    /// ([`MAX_ALLOCATION_BYTES`]); the errors of the stored tree.
    pub fn new<S: ByteSource + Sync>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
        workers: usize,
        reader: u64,
        window: usize,
    ) -> Result<Self, HierarchyError> {
        let (regions, nodes) = (u64::from(tree.regions()), u64::from(tree.nodes()));
        let (mut widest, mut all, mut largest) = (0, 0_u64, 0);
        tree.each_region(|_, nodes, children| {
            let leaf = children == 0;
            widest = widest.max(if leaf { nodes } else { children });
            if leaf {
                all = all.saturating_add(8 * cells(nodes));
                largest = largest.max(8 * cells(nodes));
            }
        })?;
        let room = place::scratch(widest as usize).saturating_mul(8);
        if room > MAX_ALLOCATION_BYTES {
            let refused = MemoryError::AllocationFailed {
                purpose: "layout room",
                bytes: room,
            };
            return Err(refused.into());
        }
        let (siblings, sibling_reader) = tree.sibling_bytes(widest, window, SIBLING_BATCH)?;
        let rounding = ARRAYS.map(|arrays| memory.pages().rounding().most(arrays));
        let each = workers as u64;
        let stages = [
            Stage {
                name: "regions",
                state: REGION_PLACES * (regions + 1) + siblings + rounding[0],
                workers: each * (sibling_reader + room),
                least_pairs: 0,
            },
            Stage {
                name: "nodes",
                state: REGION_NODES * (regions + 1) + PER_NODE * nodes + rounding[1],
                workers: each * (reader + room),
                least_pairs: largest.max(all.div_ceil(LEAST_SHARE)),
            },
        ];
        let fixed = |s: &Stage| s.state.saturating_add(s.workers);
        let least = stages.iter().map(|s| fixed(s) + s.least_pairs).max();
        let least = least.unwrap_or(0);
        let available = memory.available();
        if available < least {
            let refused = InsufficientBudget::new("layout", least, available);
            return Err(MemoryError::from(refused).into());
        }
        let pairs = (available - fixed(&stages[1])).min(all);
        let (mut passes, mut left) = (0, 0);
        tree.each_region(|_, nodes, children| {
            let bytes = if children == 0 { 8 * cells(nodes) } else { 0 };
            if bytes > left {
                (passes, left) = (passes + 1, pairs);
            }
            left -= bytes;
        })?;
        Ok(Self {
            stages,
            pairs,
            passes,
            widest,
            workers,
            window,
        })
    }

    /// The bytes that the layout holds at most.
    #[must_use]
    pub fn peak(&self) -> u64 {
        let [regions, nodes] = &self.stages;
        (regions.state + regions.workers).max(nodes.state + nodes.workers + self.pairs)
    }
}
