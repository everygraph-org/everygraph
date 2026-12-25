// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The region table with the names (§ 5.3), and the map order (§ 5.5).

use everygraph_core::{ByteSource, NodeArray, index, usize_of};

use super::super::metadata::Origin;
use super::super::read::{MapReader, RegionNames};
use super::super::{EgmapError, RegionKind, malformed};
use super::{Dense, Region};

impl<S: ByteSource> MapReader<S> {
    /// The rules of the region table; fills the rows of `regions`.
    pub(super) fn check_regions(&self, regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
        let info = self.info();
        let array = |n: &str| self.array(&format!("regions.{n}"));
        let (mut parent, mut kind, mut nodes) = (array("parent")?, array("kind")?, array("nodes")?);
        let (mut merged, mut partner) = (array("merged")?, array("partner")?);
        let (mut communities, mut groups) = (false, false);
        let mut last = Region::default();
        for i in 0..info.regions {
            let code = u8::try_from(kind.get(i)?).unwrap_or(u8::MAX);
            let k = RegionKind::from(code);
            let mut r = Region {
                parent: parent.id(i)?,
                nodes: nodes.get(i)?,
                kind: code,
                ..Region::default()
            };
            let bad = |what: &str| Err(malformed(format!("region {i} {what}")));
            if (merged.get(i)? > 0) != matches!(k, RegionKind::Aggregate | RegionKind::Other) {
                return bad("has merged regions that its kind does not have, or none");
            }
            if i == 0 {
                if r.parent != 0 || k != RegionKind::Root || r.nodes != info.nodes {
                    return Err(malformed("region 0 is not the root of all nodes"));
                }
                regions[0] = r;
                continue;
            }
            if u64::from(r.parent) >= i
                || k == RegionKind::Root
                || r.parent < last.parent
                || (i > 1 && r.parent == last.parent && r.nodes > last.nodes)
            {
                return bad("is not numbered breadth first, larger siblings first");
            }
            if r.nodes == 0 {
                return bad("has no node");
            }
            if k == RegionKind::Other && info.summary == 0 {
                return bad("is of kind other in a full map");
            }
            communities |= k == RegionKind::Community;
            groups |= matches!(k, RegionKind::Group | RegionKind::Ungrouped);
            let p = &mut regions[usize_of(r.parent)];
            // A `u8` holds the deepest a region may be below the root, 255 (§ 3.2).
            r.depth = p
                .depth
                .checked_add(1)
                .ok_or_else(|| malformed(format!("region {i} is more than 255 deep")))?;
            p.children += 1;
            p.held = p
                .held
                .checked_add(r.nodes)
                .filter(|&held| held <= p.nodes)
                .ok_or_else(|| {
                    malformed(format!(
                        "the children of region {} have more nodes than it",
                        r.parent
                    ))
                })?;
            let above = RegionKind::from(p.kind);
            if k == RegionKind::Super && !matches!(above, RegionKind::Root | RegionKind::Super) {
                return bad("is a super region under one that is not");
            }
            regions[index(i)] = r;
            last = r;
        }
        let from_result = matches!(
            self.metadata().source.hierarchy,
            Origin::Result { .. } | Origin::Later(_)
        );
        if communities && (groups || !from_result) {
            return Err(malformed(
                "communities beside groups, or from a column or from outside",
            ));
        }
        for i in 0..info.regions {
            let mate = partner.id(i)?;
            let sibling = regions.get(usize_of(mate)).is_some_and(|m| {
                i > 0 && u64::from(mate) != i && m.parent == regions[index(i)].parent
            });
            if mate != 0 && !sibling {
                return Err(malformed(format!(
                    "region {i} has a partner that is not its sibling"
                )));
            }
        }
        self.check_names(regions)
    }

    fn check_names(&self, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        let Some(mut names) = RegionNames::new(self) else {
            let group = RegionKind::Group.code();
            return if regions.iter().any(|r| r.kind == group) {
                Err(malformed("a map with groups has no names of regions"))
            } else {
                Ok(())
            };
        };
        for i in 0..self.info().regions {
            names.get(i)?;
        }
        if names.fill()? {
            Ok(())
        } else {
            Err(malformed("regions.name.offsets does not cover the names"))
        }
    }

    /// The map order (§ 5.5): `order.map` and `order.inverse` are inverse permutations,
    /// the regions' intervals are those of the tree, and the nodes that a region holds
    /// outside its children increase. Fills the regions' first positions and the nodes'
    /// positions.
    pub(super) fn check_order(&self, dense: &mut Dense) -> Result<(), EgmapError> {
        let info = self.info();
        let (regions, starts) = (&mut dense.regions, &mut dense.bits);
        let mut first = self.array("regions.first")?;
        let (mut parent, mut next) = (None, 0);
        for i in 0..info.regions {
            let r = regions[index(i)];
            if i > 0 && parent != Some(r.parent) {
                parent = Some(r.parent);
                next = regions[usize_of(r.parent)].first;
            }
            if first.get(i)? != next {
                return Err(malformed(format!(
                    "regions.first of region {i} is not where its nodes start"
                )));
            }
            regions[index(i)].first = next;
            next += r.nodes;
        }
        for r in regions.iter().filter(|r| r.held < r.nodes) {
            starts.set(r.own().start);
        }
        let mut inverse = self.array("order.inverse")?;
        for v in 0..info.nodes {
            dense.position[index(v)] = inverse.id(v)?;
        }
        let mut map = self.array("order.map")?;
        let mut last = 0;
        for p in 0..info.nodes {
            let v = map.id(p)?;
            // Each position has a node that points back at it, so the nodes differ.
            let back = dense.position.get(usize_of(v)).copied().map(u64::from);
            if back != Some(p) {
                return Err(malformed(format!(
                    "order.map and order.inverse disagree at position {p}"
                )));
            }
            if !starts.get(p) && v <= last {
                return Err(malformed(format!(
                    "the nodes of one region do not increase at map position {p}"
                )));
            }
            last = v;
        }
        Ok(())
    }
}
