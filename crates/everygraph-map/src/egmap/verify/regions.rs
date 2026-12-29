// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The region table with the names (§ 5.3), and the map order (§ 5.5).

use everygraph_core::{ByteSource, NodeArray, index, usize_of};

use super::super::geometry::{ROOT, fills, inside, is_disc, size};
use super::super::hues::{COLOURED, Top, colour, hues};
use super::super::metadata::{LayoutKind, Origin};
use super::super::names::short;
use super::super::read::{MapReader, RegionNames};
use super::super::{EgmapError, RegionKind, malformed};
use super::{Dense, Region, says};

impl<S: ByteSource> MapReader<S> {
    /// The rules of the region table; fills the rows of `regions`, but for the first map
    /// positions and what tiles say.
    pub(super) fn check_regions(&self, regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
        let info = self.info();
        let array = |n: &str| self.array(&format!("regions.{n}"));
        let (mut parent, mut kind, mut nodes) = (array("parent")?, array("kind")?, array("nodes")?);
        let (mut merged, mut partner) = (array("merged")?, array("partner")?);
        let mut discs = array("disc")?;
        let zoom = self.metadata().zoom;
        let nested = self.metadata().source.layout == LayoutKind::NestedDiscs;
        let (mut communities, mut groups) = (false, false);
        let mut last = Region::default();
        let mut tops = Vec::new();
        for i in 0..info.regions {
            let code = u8::try_from(kind.get(i)?).unwrap_or(u8::MAX);
            let k = RegionKind::from(code);
            let count = nodes.get(i)?;
            let mut value = |k| discs.id(3 * i + k).map(f32::from_bits);
            let mut r = Region {
                parent: parent.id(i)?,
                nodes: u32::try_from(count).unwrap_or(0),
                disc: (value(0)?, value(1)?, value(2)?),
                kind: code,
                ..Region::default()
            };
            let bad = |what: &str| Err(malformed(format!("region {i} {what}")));
            if count > info.nodes {
                return bad("has more nodes than the map");
            }
            let merged = merged.id(i)?;
            if (merged > 0) != matches!(k, RegionKind::Aggregate | RegionKind::Other) {
                return bad("has merged regions that its kind does not have, or none");
            }
            if i == 0 {
                if r.parent != 0 || k != RegionKind::Root || count != info.nodes || r.disc != ROOT {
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
            if p.children == 0 {
                p.child = u32::try_from(i).unwrap_or(u32::MAX);
            }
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
            if merged > 0 {
                r.says = says("", merged);
            }
            if r.parent == 0 && tops.len() < COLOURED {
                tops.push(Top {
                    disc: r.disc,
                    nodes: count,
                    neutral: k.is_left_over(),
                });
            }
            // An aggregate holds the smaller super regions of one parent.
            let around = matches!(
                above,
                RegionKind::Root | RegionKind::Super | RegionKind::Aggregate
            );
            if k == RegionKind::Super && !around {
                return bad("is a super region in one of a level below");
            }
            if !is_disc(r.disc) || (nested && !inside(r.disc, p.disc)) {
                return bad("has no disc in that of its parent");
            }
            // What is drawn, and from which zoom (§ 3.1).
            (r.around, r.open) = (p.around, p.open);
            let folded = k == RegionKind::Aggregate && above == RegionKind::Aggregate;
            if !folded && !fills(r.disc.2, p.around) {
                r.zmin = size(r.disc.2, zoom.region_px).max(p.open);
                r.open = size(r.disc.2, zoom.open_px).max(r.zmin);
                r.around = r.disc.2;
            }
            regions[index(i)] = r;
            last = r;
        }
        if !regions[0].is_split() {
            return Err(malformed("the children of the root do not hold every node"));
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
        regions[0].whole = true;
        let hues = hues(&tops);
        for i in 0..info.regions {
            let above = regions[usize_of(regions[index(i)].parent)];
            let r = &mut regions[index(i)];
            r.whole = above.whole && above.is_split();
            let kind = RegionKind::from(r.kind);
            r.colour = colour(index(i), kind, r.parent, above.colour, &hues);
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
        self.check_splits(regions)?;
        self.check_names(regions)
    }

    /// What the map says of the strength of each split: 0 of a region without children (§ 5.3).
    fn check_splits(&self, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        let Some(mut weak) = self.optional("regions.split.weak") else {
            return Ok(());
        };
        let of = |n: &str| self.array(&format!("regions.split.{n}"));
        let mut bits = [of("with")?, of("without")?];
        for (i, r) in (0..).zip(regions.iter()) {
            let [with, without] = &mut bits;
            let lengths = [with.float(i)?, without.float(i)?].map(|v| v.unwrap_or(-1.0));
            let flag = weak.get(i)?;
            let right = if r.children == 0 {
                flag == 0 && lengths == [0.0; 2]
            } else {
                flag <= 1 && lengths.iter().all(|&v| v >= 0.0)
            };
            if !right {
                return Err(malformed(format!(
                    "regions.split says what cannot be of region {i}"
                )));
            }
        }
        Ok(())
    }

    /// The names of the regions, and what the label of one that has a name says.
    fn check_names(&self, regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
        let Some(mut names) = RegionNames::new(self) else {
            let group = RegionKind::Group.code();
            return if regions.iter().any(|r| r.kind == group) {
                Err(malformed("a map with groups has no names of regions"))
            } else {
                Ok(())
            };
        };
        for i in 0..self.info().regions {
            let name = names.get(i)?;
            if !name.is_empty() && regions[index(i)].says == 0 {
                regions[index(i)].says = says(&short(&name), 0);
            }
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
                next = regions[usize_of(r.parent)].first.into();
            }
            if first.get(i)? != next {
                return Err(malformed(format!(
                    "regions.first of region {i} is not where its nodes start"
                )));
            }
            // Its nodes are within those of its parent, so the position is below 2^32.
            regions[index(i)].first = u32::try_from(next).unwrap_or(u32::MAX);
            next += u64::from(r.nodes);
        }
        for r in regions.iter().filter(|r| !r.is_split()) {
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
