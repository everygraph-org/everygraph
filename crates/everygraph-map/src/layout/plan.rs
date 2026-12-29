// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a layout: the bytes of its stages and its passes over the graph, counted
//! from the stored tree before anything is held.

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::{RegionCounts, StoredMap};
use everygraph_core::{ByteSource, InsufficientBudget, MAX_ALLOCATION_BYTES, Memory, MemoryError};

use super::leaf::{SOLVED, words};
use super::{invalid, place};

/// Bytes a region in the stage that places the regions: its first child (4), its nodes
/// (4), its internal weight and its volume (16) and its disc (12).
const REGION_PLACES: u64 = 36;
/// Bytes a region in the stage that turns them: its first child (4), its disc (12), its first
/// node (4), the words of the pairs before it (8), its links (24) and its turn (24), which its
/// parent (4) is gone before.
const REGION_TURNS: u64 = 76;
/// Bytes a node in that stage: its leaf (4), and where the scan's blocks start (1 at most).
const NODE_TURNS: u64 = 5;
/// Bytes a region in the stage that places the nodes: its disc (12), the radius of its
/// nodes (4), its first node (4), the words of the pairs before it (8), its disc on the map (24),
/// and the next node while the nodes are grouped (4).
const REGION_NODES: u64 = 56;
/// Bytes a node in that stage: its leaf (4), its position in the order of the leaves (4),
/// its place (8), and where the scan's blocks start (1 at most).
const PER_NODE: u64 = 17;
/// Bytes a node of a batch, beside the pairs: its links (24), and what finds the twins (8, 4
/// and 4).
pub(super) const BATCH_NODE: u64 = 40;
/// Entries that a reader of the sibling graph decodes at once, about.
pub(super) const SIBLING_BATCH: usize = 4096;
/// The least that the leaves of a batch get is this share of them all: they are about 48 bytes
/// a node in leaves of 64 nodes, so a smaller budget would save less than 3 bytes a node and
/// read the graph more times.
const LEAST_SHARE: u64 = 16;
/// The arrays that each stage holds at once, at most, each of which a page backend rounds.
/// The first: the five of [`REGION_PLACES`] and a part of the sibling graph. The second: the
/// parents and five more of [`REGION_TURNS`], the leaves, and the starts of the blocks. The
/// third: the eight of [`REGION_NODES`] and [`PER_NODE`] beside a batch, its five, and the starts
/// of the blocks.
const ARRAYS: [u64; 3] = [6, 8, 14];

/// The words of the pairs inside `region`, a leaf; none for another.
pub(super) fn leaf_words(region: RegionCounts) -> u64 {
    if region.children == 0 {
        words(region.nodes, region.internal)
    } else {
        0
    }
}

/// The bytes that `region` has in a batch when it is a leaf.
fn batch_bytes(region: RegionCounts) -> u64 {
    if region.children == 0 {
        let pairs = leaf_words(region).saturating_mul(8);
        pairs.saturating_add(BATCH_NODE * u64::from(region.nodes))
    } else {
        0
    }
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
    /// The least it needs for a batch of leaves, 0 for a stage without them.
    pub least_batch: u64,
}

/// The memory and the passes of a layout. [`build`](super::build) stays within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The stages, in order.
    pub stages: [Stage; 3],
    /// The bytes given to one batch of leaves.
    pub pairs: u64,
    /// The passes over the graph's lists: one that turns the regions, when some are between the
    /// root and the leaves, and one for each batch of whole leaves. At the least budget these are
    /// about 16 on a large graph, and nearly twice as many where the leaves are few.
    pub passes: u32,
    /// Whether some regions are turned.
    pub(super) turned: bool,
    /// The most discs that are placed at once.
    pub(super) widest: usize,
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
    /// than 8,190 children to place, whose room is more than one allocation
    /// ([`MAX_ALLOCATION_BYTES`]); [`HierarchyError::Invalid`] for a tree with weights, whose
    /// leaves give no bound on the room for their pairs; the errors of the stored tree.
    pub fn new<S: ByteSource + Sync>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
        workers: usize,
        reader: u64,
        window: usize,
    ) -> Result<Self, HierarchyError> {
        if tree.weight_scale().is_some() {
            return Err(invalid(
                "a map tree with weights, which do not say how many pairs a leaf has",
            ));
        }
        let (regions, nodes) = (u64::from(tree.regions()), u64::from(tree.nodes()));
        let (mut most, mut widest, mut turned) = (0, 0, false);
        let (mut all, mut largest) = (0_u64, 0);
        tree.each_region(|x, region| {
            most = most.max(region.children);
            turned |= x > 0 && region.children > 0;
            let nodes = if region.children == 0 {
                region.nodes as usize
            } else {
                0
            };
            widest = widest.max(nodes.min(SOLVED)).max(region.children as usize);
            all = all.saturating_add(batch_bytes(region));
            largest = largest.max(batch_bytes(region));
        })?;
        let room = place::scratch(widest).saturating_mul(8);
        if room > MAX_ALLOCATION_BYTES {
            let refused = MemoryError::AllocationFailed {
                purpose: "layout room",
                bytes: room,
            };
            return Err(refused.into());
        }
        let (siblings, sibling_reader) = tree.sibling_bytes(most, window, SIBLING_BATCH)?;
        let rounding = ARRAYS.map(|arrays| memory.pages().rounding().most(arrays));
        let each = workers as u64;
        let stages = [
            Stage {
                name: "regions",
                state: REGION_PLACES * (regions + 1) + siblings + rounding[0],
                workers: each * (sibling_reader + room),
                least_batch: 0,
            },
            Stage {
                name: "turns",
                state: if turned {
                    REGION_TURNS * (regions + 1) + NODE_TURNS * nodes + rounding[1]
                } else {
                    0
                },
                workers: each * (reader + room),
                least_batch: 0,
            },
            Stage {
                name: "nodes",
                state: REGION_NODES * (regions + 1) + PER_NODE * nodes + rounding[2],
                workers: each * (reader + room),
                least_batch: largest.max(all.div_ceil(LEAST_SHARE)),
            },
        ];
        let fixed = |s: &Stage| s.state.saturating_add(s.workers);
        let least = stages
            .iter()
            .map(|s| fixed(s).saturating_add(s.least_batch))
            .max();
        let least = least.unwrap_or(0);
        let available = memory.available();
        if available < least {
            let refused = InsufficientBudget::new("layout", least, available);
            return Err(MemoryError::from(refused).into());
        }
        let pairs = (available - fixed(&stages[2])).min(all);
        let (mut passes, mut left) = (u32::from(turned), 0);
        tree.each_region(|_, region| {
            let bytes = batch_bytes(region);
            if bytes > left {
                (passes, left) = (passes + 1, pairs);
            }
            left -= bytes;
        })?;
        Ok(Self {
            stages,
            pairs,
            passes,
            turned,
            widest,
            workers,
            window,
        })
    }

    /// The bytes that the layout holds at most.
    #[must_use]
    pub fn peak(&self) -> u64 {
        let [regions, turns, nodes] = self.stages.map(|s| s.state + s.workers);
        regions.max(turns).max(nodes + self.pairs)
    }
}
