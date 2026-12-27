// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The nodes in map order: what tiles say of them, and the main members of the regions
//! (§ 5.3).

use everygraph_core::{ByteSource, NodeArray, usize_of};

use super::super::members::{MOST, Member, NONE, Standing};
use super::super::read::{ArrayReader, MapReader};
use super::super::{EgmapError, RegionKind, malformed};
use super::tiles::digest_of;
use super::{Bits, Region};

/// The nodes one after the other in map order, with what the arrays say of each.
struct Nodes<'r, S> {
    ids: ArrayReader<'r, S>,
    offsets: ArrayReader<'r, S>,
    /// The nodes with a loop, and how many of them came.
    loops: Option<ArrayReader<'r, S>>,
    passed: u64,
}

impl<S: ByteSource> Nodes<'_, S> {
    /// The node at map position `p`, after that of `p - 1`.
    fn next(&mut self, p: u64) -> Result<Member, EgmapError> {
        let mut degree = self.offsets.get(p + 1)? - self.offsets.get(p)?;
        if let Some(loops) = &mut self.loops
            && self.passed < loops.count()
            && loops.get(self.passed)? == p
        {
            self.passed += 1;
            degree += 2;
        }
        Ok(Member {
            degree,
            id: self.ids.id(p)?,
            position: u32::try_from(p).unwrap_or(NONE),
        })
    }
}

impl<S: ByteSource> MapReader<S> {
    /// The places and the degrees of the nodes against those of the tiles, whose digests add
    /// up to `drawn` for the positions of `bits`; and `regions.main`. The lists of the links
    /// are checked before; `room` is room.
    pub(super) fn check_nodes(
        &self,
        regions: &NodeArray<Region>,
        bits: &Bits,
        mut drawn: u64,
        room: &mut NodeArray<[u64; 2]>,
    ) -> Result<(), EgmapError> {
        let mut nodes = Nodes {
            ids: self.array("order.map")?,
            offsets: self.array("adjacency.offsets")?,
            loops: self.optional("adjacency.loops"),
            passed: 0,
        };
        let mut positions = self.array("positions")?;
        // The way from the root to a region, each with what it holds so far and the child to
        // visit next: at most 256 of them.
        let mut way = vec![(0_u32, Standing::default(), regions[0].child)];
        while let Some((region, standing, child)) = way.last_mut() {
            let r = &regions[usize_of(*region)];
            if r.children().contains(child) {
                let next = *child;
                *child += 1;
                way.push((next, Standing::default(), regions[usize_of(next)].child));
                continue;
            }
            for p in r.own() {
                let node = nodes.next(p)?;
                standing.add(node);
                let mut place = [0.0_f32; 2];
                for (v, i) in place.iter_mut().zip(2 * p..) {
                    *v = f32::from_bits(positions.id(i)?);
                }
                if place.iter().any(|v| !(0.0..=1.0).contains(v)) {
                    return Err(malformed("a position outside the unit square"));
                }
                if bits.get(p) {
                    drawn = drawn.wrapping_sub(digest_of(p, place[0], place[1], node.degree));
                }
            }
            let (region, standing) = (*region, *standing);
            let named = !matches!(
                RegionKind::from(r.kind),
                RegionKind::Aggregate | RegionKind::Other | RegionKind::Ungrouped
            );
            let [a, b, c] = if named { standing.main() } else { [NONE; MOST] };
            room[usize_of(region)] = [u64::from(a) << 32 | u64::from(b), c.into()];
            way.pop();
            if let Some((_, above, _)) = way.last_mut() {
                above.join(&standing);
            }
        }
        if drawn != 0 {
            return Err(malformed(
                "a tile draws a node with another place or degree than the arrays have",
            ));
        }
        let mut main = self.array("regions.main")?;
        for (i, want) in (0_u64..).zip(room.iter()) {
            let mut at = |k| main.get(3 * i + k);
            if [at(0)? << 32 | at(1)?, at(2)?] != *want {
                return Err(malformed(format!(
                    "regions.main of region {i} is not what the degrees of its nodes give"
                )));
            }
        }
        Ok(())
    }
}
