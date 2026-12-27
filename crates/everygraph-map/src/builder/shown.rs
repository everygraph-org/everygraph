// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From which zoom each region and each node is drawn (§ 3.1), from the discs and the tree.

use everygraph_core::{Memory, NodeArray};

use super::BuildError;
use super::frame::Regions;
use crate::array::array;
use crate::egmap::geometry::{Disc, NEVER, fills, size};
use crate::egmap::{MAX_ZOOM, RegionKind, ZoomRule};

/// The thresholds that the builder writes (§ 3.1, § 3.4).
pub(super) const RULE: ZoomRule = ZoomRule {
    region_px: 3.0,
    open_px: 12.0,
    node_px: 2.0,
    label_off_px: 330.0,
};

/// From which zoom what a region is and holds is drawn; [`NEVER`] for none.
pub(super) struct Shown {
    /// The region.
    pub(super) region: NodeArray<u8>,
    /// What it holds.
    pub(super) open: NodeArray<u8>,
    /// The first of the nodes that it holds, at any depth. Those of a region without children
    /// have one radius, so that is all of them.
    pub(super) nodes: NodeArray<u8>,
    /// The deepest zoom of the map.
    pub(super) deepest: u8,
    /// The nodes that no zoom shows.
    pub(super) undrawn: u64,
}

impl Shown {
    /// Of `regions` with the discs `discs`, whose own nodes have the radii `radius`.
    pub(super) fn new(
        regions: &Regions,
        discs: &NodeArray<Disc>,
        radius: &NodeArray<f32>,
        memory: &Memory,
    ) -> Result<Self, BuildError> {
        let count = regions.count();
        let zooms = || array(memory, "map zooms", count, |_| NEVER);
        let mut all = Self {
            region: zooms()?,
            open: zooms()?,
            nodes: zooms()?,
            deepest: 0,
            undrawn: 0,
        };
        // The radius of the nearest drawn region that holds what is in each region; 0 for none.
        let mut drawn = array(memory, "map zooms", count, |_| 0.0_f32)?;
        all.open[0] = 0;
        for g in 0..count {
            if g > 0 {
                let p = regions.parent[g] as usize;
                let r = discs[g].2;
                let folded = [g, p].map(|x| regions.kind[x] == RegionKind::Aggregate) == [true; 2];
                if folded || (drawn[p] > 0.0 && fills(r, drawn[p])) {
                    (all.open[g], drawn[g]) = (all.open[p], drawn[p]);
                } else {
                    all.region[g] = size(r, RULE.region_px).max(all.open[p]);
                    all.open[g] = size(r, RULE.open_px).max(all.region[g]);
                    drawn[g] = r;
                }
                all.reach(all.region[g]);
            }
            if regions.children(g).is_empty() {
                all.nodes[g] = size(radius[g], RULE.node_px).max(all.open[g]);
                all.reach(all.nodes[g]);
                if all.nodes[g] == NEVER {
                    all.undrawn += u64::from(regions.nodes[g]);
                }
            }
        }
        for g in (1..count).rev() {
            let p = regions.parent[g] as usize;
            all.nodes[p] = all.nodes[p].min(all.nodes[g]);
        }
        Ok(all)
    }

    fn reach(&mut self, zoom: u8) {
        if zoom <= MAX_ZOOM {
            self.deepest = self.deepest.max(zoom);
        }
    }
}
