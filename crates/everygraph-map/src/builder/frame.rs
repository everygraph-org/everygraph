// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The first two stages: the region table and the map order from the map tree
//! ([`Regions::read`], [`order`]), and the places on the map from its layout
//! ([`Regions::place`], [`places`]).

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_community::map::{Kind, RegionCounts, StoredMap};
use everygraph_core::{ByteSource, Memory, NodeArray, par};

use super::shown::RULE;
use super::{BuildError, invalid};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::{Disc, ROOT, inside};
use crate::egmap::{RegionKind, TILE_PX};
use crate::layout::StoredLayout;

/// The deepest that a map tree may be below its root (§ 3.2).
const DEEPEST: usize = 255;
/// The nodes that a task places.
const NODES: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("not zero");
/// The positions of one entry of `near`.
const NEAR: usize = 64;
/// The most that a centre moves when its two coordinates, of at most 1, are rounded to
/// binary32: `√2 · 2^-25`, rounded up. At zoom 16 it is 0.7 pixels.
const MOVED: f64 = 1.415 / (1 << 25) as f64;
/// The radius of a region without room for a disc: the least above 0, which no zoom draws.
const NO_ROOM: f32 = f32::from_bits(1);

fn too_deep() -> BuildError {
    invalid(format!("a map tree more than {DEEPEST} regions deep"))
}

/// A region, a node or a map position, of which a map has fewer than 2^32 ([`MapInfo`]).
///
/// [`MapInfo`]: crate::egmap::MapInfo
#[allow(clippy::cast_possible_truncation)]
pub(super) fn id(i: usize) -> u32 {
    debug_assert!(u32::try_from(i).is_ok(), "{i}");
    i as u32
}

/// What of a map tree and its layout the sizes of a build follow from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    /// How wide the tree is, level by level.
    pub(super) levels: Vec<Width>,
    /// The most tiles of the map.
    pub(super) tiles: u64,
}

/// The most tiles that a disc of a radius of `px` pixels has something in: it is in as many
/// columns as its width has whole tiles, and two, and in as many rows.
fn tiles_of(px: f64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let across = (2.0 * px / f64::from(TILE_PX)) as u64;
    across.saturating_add(2).saturating_pow(2)
}

/// The most tiles in which a region begins, a line of its label or, in a leaf, one of its `nodes`
/// nodes, which have the radius `radius` in its disc (§ 3.5).
///
/// - The region and a node have less than twice the pixels of their threshold where they begin,
///   or lie in a region that opens there, which has less than twice [`ZoomRule::open_px`].
/// - So the leaf is at most as many times larger than twice [`ZoomRule::node_px`] as it is larger
///   than a node; a node loses less than a pixel to the rounding of its place, also at zoom 16.
/// - Its lines begin at three zooms, at most. At the last it has less than √2 times
///   [`ZoomRule::label_off_px`]: a tile has the lines from half a zoom before its own on.
///
/// [`ZoomRule::open_px`]: crate::egmap::ZoomRule::open_px
/// [`ZoomRule::node_px`]: crate::egmap::ZoomRule::node_px
/// [`ZoomRule::label_off_px`]: crate::egmap::ZoomRule::label_off_px
fn begins(nodes: u32, children: u32, radius: f32) -> u64 {
    let open = 2.0 * RULE.open_px;
    let of_nodes = if children == 0 {
        let leaf = (2.0 * RULE.node_px + 1.0) / f64::from(radius);
        tiles_of(leaf.max(open)).min(4 * u64::from(nodes))
    } else {
        0
    };
    let label = std::f64::consts::SQRT_2 * RULE.label_off_px;
    let lines = [1.0, 2.0, 4.0].map(|less| tiles_of(label / less));
    tiles_of(open) + lines.iter().sum::<u64>() + of_nodes
}

/// The regions of one depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Width {
    regions: u64,
    /// The most children of one of them.
    widest: u32,
    /// The most entries of their outer rows ([`Shape::bound`]).
    pub(super) outer: u64,
}

impl Shape {
    /// That of `tree` and `layout`.
    pub(super) fn of<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        layout: &StoredLayout<'_, S>,
    ) -> Result<Self, BuildError> {
        // The regions are numbered level by level.
        let mut levels = Vec::new();
        let mut radius = layout.each_radius()?;
        let (mut tiles, mut failed) = (0_u64, None);
        let (mut level, mut left, mut below) = (Width::default(), 1_u64, 0_u64);
        level.regions = 1;
        let mut deep = false;
        tree.each_region(|g, region| {
            let RegionCounts {
                nodes, children, ..
            } = region;
            match radius(g) {
                Ok(radius) => tiles = tiles.saturating_add(begins(nodes, children, radius)),
                Err(e) => failed = Some(e),
            }
            below += u64::from(children);
            level.widest = level.widest.max(children);
            left = left.saturating_sub(1);
            if left == 0 {
                deep |= levels.len() > DEEPEST;
                if !deep {
                    levels.push(level);
                }
                level = Width {
                    regions: below,
                    ..Width::default()
                };
                (left, below) = (below, 0);
            }
        })?;
        if deep {
            return Err(too_deep());
        }
        match failed {
            Some(e) => Err(e.into()),
            None => Ok(Self { levels, tiles }),
        }
    }

    /// Bounds the outer rows, by the pairs that join each region to the others, which `pairs`
    /// gives in the order of the ids: a row has the siblings of the regions around its own, and
    /// no more than those pairs.
    pub(super) fn bound(
        &mut self,
        pairs: impl FnOnce(&mut dyn FnMut(u64)) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let mut depth = 0;
        let mut left = self.levels.first().map_or(0, |l| l.regions);
        let mut around = 0;
        pairs(&mut |pairs| {
            while left == 0 && depth + 1 < self.levels.len() {
                depth += 1;
                left = self.levels[depth].regions;
                around = self.within(depth - 1);
            }
            if let Some(level) = self.levels.get_mut(depth) {
                level.outer += pairs.min(around);
            }
            left = left.saturating_sub(1);
        })
    }

    /// The most siblings of a region of `depth` and of the regions around it, itself and they
    /// included.
    fn within(&self, depth: usize) -> u64 {
        let above = self.levels.iter().take(depth);
        above.map(|l| u64::from(l.widest)).sum()
    }

    /// The most siblings of a leaf and of the regions around it.
    pub(super) fn around(&self) -> u64 {
        self.within(self.levels.len())
    }

    /// The most children of a region.
    pub(super) fn widest(&self) -> u32 {
        self.levels.iter().map(|l| l.widest).max().unwrap_or(0)
    }
}

/// The regions of the map, by id.
pub(super) struct Regions {
    pub(super) parent: NodeArray<u32>,
    /// The first child of each region, and past the last region the end: the children of `p`
    /// are `child[p]..child[p + 1]`.
    pub(super) child: NodeArray<u32>,
    pub(super) nodes: NodeArray<u32>,
    /// The map position of the first node.
    pub(super) first: NodeArray<u32>,
    pub(super) kind: NodeArray<RegionKind>,
    pub(super) depth: NodeArray<u8>,
    /// The regions that each aggregate stands for.
    pub(super) merged: NodeArray<u32>,
    /// The regions without children, which hold the nodes, in the order of the positions.
    pub(super) leaves: NodeArray<u32>,
    /// The place in `leaves` of the leaf that holds each [`NEAR`]th position.
    near: NodeArray<u32>,
}

impl Regions {
    /// Those of `tree`.
    pub(super) fn read<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
    ) -> Result<Self, BuildError> {
        let count = tree.regions() as usize;
        let mut child = array(memory, "map regions", count + 1, |_| 1_u32)?;
        let mut nodes = array(memory, "map regions", count, |_| 0_u32)?;
        let (ends, sizes) = (whole_mut(&mut child), whole_mut(&mut nodes));
        tree.each_region(|g, region| {
            ends[g as usize + 1] = ends[g as usize].saturating_add(region.children);
            sizes[g as usize] = region.nodes;
        })?;
        let parent = tree.parents(memory)?;
        let mut first = array(memory, "map regions", count, |_| 0_u32)?;
        let mut depth = array(memory, "map regions", count, |_| 0_u8)?;
        let mut all = 0;
        for p in 0..count {
            let mut at = first[p];
            let children = child[p] as usize..child[p + 1] as usize;
            if children.is_empty() {
                all += 1;
                continue;
            }
            let below = u32::from(depth[p]) + 1;
            for c in children {
                if nodes[c] == 0 {
                    return Err(invalid("a map tree with a region without nodes"));
                }
                first[c] = at;
                at = at.saturating_add(nodes[c]);
                depth[c] = u8::try_from(below).map_err(|_| too_deep())?;
            }
            if at.checked_sub(first[p]) != Some(nodes[p]) {
                return Err(invalid("a map tree whose leaves do not hold its nodes"));
            }
        }
        let mut leaf = 0;
        let mut leaves = array(memory, "map regions", all, |_| 0_u32)?;
        for g in (0_u32..).zip(child.iter().zip(child.iter().skip(1))) {
            if g.1.0 == g.1.1 {
                leaves[leaf] = g.0;
                leaf += 1;
            }
        }
        whole_mut(&mut leaves).sort_unstable_by_key(|&g| first[g as usize]);
        let mut near = array(memory, "map regions", nodes[0] as usize / NEAR + 1, |_| {
            0_u32
        })?;
        let mut leaf = 0;
        for (i, near) in whole_mut(&mut near).iter_mut().enumerate() {
            while leaf + 1 < all && first[leaves[leaf + 1] as usize] as usize <= i * NEAR {
                leaf += 1;
            }
            *near = id(leaf);
        }
        let kinds = tree.kinds(memory)?;
        let kind = array(memory, "map regions", count, |g| match kinds[g] {
            Kind::Root => RegionKind::Root,
            Kind::Super => RegionKind::Super,
            Kind::Community => RegionKind::Community,
            Kind::Subcommunity => RegionKind::Subcommunity,
            Kind::Aggregate => RegionKind::Aggregate,
        })?;
        let mut merged = array(memory, "map regions", count, |_| 0_u32)?;
        for g in (1..count).rev() {
            let p = parent[g] as usize;
            if kind[p] == RegionKind::Aggregate {
                merged[p] += match kind[g] {
                    RegionKind::Aggregate => merged[g],
                    _ => 1,
                };
            }
        }
        Ok(Self {
            parent,
            child,
            nodes,
            first,
            kind,
            depth,
            merged,
            leaves,
            near,
        })
    }

    pub(super) fn count(&self) -> usize {
        self.nodes.len()
    }

    /// The children of region `p`.
    pub(super) fn children(&self, p: usize) -> Range<usize> {
        self.child[p] as usize..self.child[p + 1] as usize
    }

    /// The map positions of the nodes of region `g`.
    pub(super) fn positions(&self, g: usize) -> Range<usize> {
        let first = self.first[g] as usize;
        first..first + self.nodes[g] as usize
    }

    /// The rank of region `g`, not the root, among the children of its parent, from 1.
    pub(super) fn rank(&self, g: usize) -> u32 {
        id(g) - self.child[self.parent[g] as usize] + 1
    }

    /// The place in `leaves` of the leaf that holds map position `p`.
    pub(super) fn leaf_at(&self, p: usize) -> usize {
        let from = self.near[p / NEAR] as usize;
        let next = self.near.get(p / NEAR + 1);
        let last = next.map_or(self.leaves.len(), |&leaf| leaf as usize + 1);
        let after = |&g: &u32| self.first[g as usize] as usize <= p;
        from + whole(&self.leaves)[from..last].partition_point(after) - 1
    }

    /// The leaf that holds map position `p`.
    pub(super) fn home(&self, p: usize) -> usize {
        self.leaves[self.leaf_at(p)] as usize
    }

    /// The map positions `range`, each with the leaf that holds it.
    pub(super) fn homes(&self, range: Range<usize>) -> impl Iterator<Item = (usize, usize)> {
        let mut leaf = if range.is_empty() {
            0
        } else {
            self.leaf_at(range.start)
        };
        range.map(move |p| {
            while p >= self.positions(self.leaves[leaf] as usize).end {
                leaf += 1;
            }
            (p, self.leaves[leaf] as usize)
        })
    }

    /// The disc of each region on the map from that in its parent's: inside its parent's, and
    /// apart from its siblings', in the stored values (§ 3.5).
    pub(super) fn place<S: ByteSource>(
        &self,
        layout: &StoredLayout<'_, S>,
        memory: &Memory,
    ) -> Result<NodeArray<Disc>, BuildError> {
        let own = layout.discs(memory)?;
        let mut discs = array(memory, "map discs", self.count(), |_| ROOT)?;
        let discs_of = whole_mut(&mut discs);
        for g in 1..self.count() {
            discs_of[g] = placed(own[g], discs_of[self.parent[g] as usize]);
        }
        Ok(discs)
    }
}

/// The disc on the map of a region from its disc in that of its parent, which is `around`. The
/// centre is the nearest value to its exact place, and the radius is that much smaller. One of
/// which nothing is left has the centre of its parent and the radius [`NO_ROOM`], and so has all
/// that it holds: were it as large as its parent, its nodes would be drawn, one on the other.
fn placed(own: crate::layout::Disc, around: Disc) -> Disc {
    let [x, y, r] = own.map(f64::from);
    let (cx, cy) = (at(around.0, around.2, x), at(around.1, around.2, y));
    // The two centres are near each other, so their difference loses nothing. A sum of the
    // centre and the place would lose all of a place far smaller than the centre.
    let moved =
        |c: f32, centre: f32, x: f64| (f64::from(c) - f64::from(centre)) - f64::from(around.2) * x;
    let (dx, dy) = (moved(cx, around.0, x), moved(cy, around.1, y));
    let r = below(f64::from(around.2) * r - (dx * dx + dy * dy).sqrt());
    let r = shrunk(r, |r| inside((cx, cy, r), around));
    r.map_or((around.0, around.1, NO_ROOM), |r| (cx, cy, r))
}

/// `centre + radius · x`, in binary32.
fn at(centre: f32, radius: f32, x: f64) -> f32 {
    narrow(f64::from(centre) + f64::from(radius) * x).clamp(0.0, 1.0)
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(x: f64) -> f32 {
    x as f32
}

/// A binary32 value below `x`, by half a step of binary32 at least and by two at most: more than
/// the arithmetic in binary64 loses, by which a reader finds that two discs are apart.
fn below(x: f64) -> f32 {
    narrow(x).next_down()
}

/// The largest value up to `r` with `holds`, which each value below it has too; `None` when none
/// above 0 has it. In a layout that keeps its rules it is `r` or some steps below; in a file that
/// breaks them it can be any.
fn shrunk(r: f32, holds: impl Fn(f32) -> bool) -> Option<f32> {
    // The values above 0 have the order of their bits.
    let mut high = r.max(0.0).to_bits();
    let mut low = if holds(r) { high } else { 0 };
    while low < high {
        let middle = high - (high - low) / 2;
        if holds(f32::from_bits(middle)) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    (low > 0).then_some(f32::from_bits(low))
}

/// The nodes in map order (§ 5.5), and the map position of each node.
pub(super) fn order<S: ByteSource>(
    tree: &StoredMap<'_, S>,
    regions: &Regions,
    memory: &Memory,
) -> Result<(NodeArray<u32>, NodeArray<u32>), BuildError> {
    let n = tree.nodes() as usize;
    let mut inverse = tree.membership(memory)?;
    let mut order = array(memory, "map order", n, |_| 0_u32)?;
    let mut next = array(memory, "map leaves", regions.count(), |g| regions.first[g])?;
    // The nodes of a leaf come in increasing id.
    for (v, &leaf) in (0..).zip(inverse.iter()) {
        let leaf = leaf as usize;
        let at = next[leaf];
        if at as usize >= regions.positions(leaf).end || !regions.children(leaf).is_empty() {
            return Err(invalid("a map tree whose leaves do not hold its nodes"));
        }
        order[at as usize] = v;
        next[leaf] += 1;
    }
    for (&v, p) in order.iter().zip(0..) {
        inverse[v as usize] = p;
    }
    Ok((order, inverse))
}

/// The places of the nodes on the map.
pub(super) struct Places {
    /// The centre of each node, by map position.
    pub(super) centres: NodeArray<[f32; 2]>,
    /// The radius of the nodes of each region that is a leaf; 0 where binary32 has no room
    /// for one, and for the other regions.
    pub(super) radius: NodeArray<f32>,
}

/// The place of each node from that in its leaf's disc: inside it, and apart from the other
/// nodes of the leaf, in the stored values.
pub(super) fn places<S: ByteSource>(
    layout: &StoredLayout<'_, S>,
    regions: &Regions,
    discs: &NodeArray<Disc>,
    order: &NodeArray<u32>,
    memory: &Memory,
) -> Result<Places, BuildError> {
    let own = layout.places(memory)?;
    let mut centres = array(memory, "map positions", order.len(), |_| [0.0_f32; 2])?;
    par::for_each_chunk_mut(whole_mut(&mut centres), NODES, |first, chunk| {
        let homes = regions.homes(first..first + chunk.len());
        for (centre, (p, leaf)) in chunk.iter_mut().zip(homes) {
            let disc = discs[leaf];
            let [x, y] = own[order[p] as usize].map(f64::from);
            *centre = [at(disc.0, disc.2, x), at(disc.1, disc.2, y)];
        }
    });
    drop(own);
    let mut radius = layout.radius(memory)?;
    let whole_radius = whole_mut(&mut radius);
    par::for_each_chunk_mut(whole_radius, NonZeroUsize::MIN, |g, chunk| {
        if !regions.children(g).is_empty() {
            return;
        }
        let disc = discs[g];
        let r = below(f64::from(disc.2) * f64::from(chunk[0]) - MOVED);
        let nodes = &whole(&centres)[regions.positions(g)];
        let all = |r: f32| nodes.iter().all(|&[x, y]| inside((x, y, r), disc));
        chunk[0] = shrunk(r, all).unwrap_or(0.0);
    });
    Ok(Places { centres, radius })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egmap::geometry::apart;

    /// Two siblings in a disc whose radius is lost beside its centre (6.8e-18 and 8.4e-18 in one
    /// of 1.7e-17) as in a wide one: each is in its parent's, and they are apart or one has no
    /// room.
    #[test]
    fn siblings_never_overlap_however_small_the_disc_around_them() {
        let own = [[-0.5, 0.1, 0.4], [0.45, -0.1, 0.495]];
        let mut radius = 0.017;
        for exponent in 3..=40 {
            radius /= 10.0;
            let around = (0.4, 0.7, radius);
            let [a, b] = own.map(|own| placed(own, around));
            let room = |d: Disc| d.2 > NO_ROOM;
            assert!(!room(a) || !room(b) || apart(a, b), "{a:?} on {b:?}");
            assert!([a, b].into_iter().all(|d| !room(d) || inside(d, around)));
            assert_eq!(room(a) && room(b), exponent < 8, "{a:?}, {b:?}");
        }
    }

    /// A step at a time from 1 down to the least of these is a thousand million steps: a file
    /// whose layout breaks its rules would hold the builder for hours.
    #[test]
    fn a_radius_shrinks_to_the_largest_that_has_room() {
        for most in [1.0, 0.75, 0.1, 1e-6, f32::MIN_POSITIVE, f32::from_bits(1)] {
            assert_eq!(shrunk(1.0, |r| r <= most), Some(most));
            assert_eq!(shrunk(most, |r| r <= 1.0), Some(most));
        }
        for r in [1.0, 0.0, -1.0, f32::NAN] {
            assert_eq!(shrunk(r, |_| false), None);
        }
        assert_eq!(shrunk(-1.0, |_| true), None);
    }
}
