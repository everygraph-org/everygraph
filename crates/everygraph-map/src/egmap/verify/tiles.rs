// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What ties the tiles to the arrays and to each other (§ 3.6).

use everygraph_core::{ByteSource, NodeArray, usize_of};

use super::super::geometry::{NEVER, covers, inside, size};
use super::super::metadata::{LayoutKind, ZoomRule};
use super::super::read::MapReader;
use super::super::{EgmapError, Tile, malformed};
use super::{Dense, Region, UNKNOWN, digest};

/// What a tile must be.
struct Rules {
    zoom: ZoomRule,
    /// Whether the layout is of nested discs.
    nested: bool,
}

impl<S: ByteSource> MapReader<S> {
    /// Reads every tile. Sets the bit of each map position whose node a tile has, and gives
    /// the sum of the digests of these nodes, as [`check_nodes`](Self::check_nodes) takes it.
    pub(super) fn check_tiles(&self, dense: &mut Dense) -> Result<u64, EgmapError> {
        let metadata = self.metadata();
        let rules = Rules {
            zoom: metadata.zoom,
            nested: metadata.source.layout == LayoutKind::NestedDiscs,
        };
        dense.bits.0.fill(0);
        let mut drawn = 0_u64;
        self.for_each_tile(|t| {
            dense.census.add(&t)?;
            rules.regions(&t, &mut dense.regions)?;
            // The tiles come zoom by zoom: the first of an entity is of its first zoom.
            for v in &t.nodes {
                let p = dense.position[usize_of(v.id)].into();
                let g = &mut dense.regions[usize_of(v.region)];
                let placed = !rules.nested || inside(v.disc(), g.disc);
                if !g.own().contains(&p) || !paint(g, v.colour) || !placed {
                    return Err(malformed(format!(
                        "node {} disagrees with its region (map position, colour or disc)",
                        v.id
                    )));
                }
                if rules.nested && v.zmin != size(v.r, rules.zoom.node_px).max(g.open) {
                    return Err(malformed(format!(
                        "node {} is not drawn from the zoom of § 3.1",
                        v.id
                    )));
                }
                if !dense.bits.get(p) {
                    if v.zmin != t.z {
                        return Err(late("node", v.id, v.zmin));
                    }
                    dense.bits.set(p);
                    drawn = drawn.wrapping_add(digest_of(p, v.x, v.y, v.degree));
                }
            }
            rules.cover(&t, &dense.regions)
        })?;
        check_colours(&mut dense.regions)?;
        if rules.nested
            && let Some(i) = dense.regions.iter().position(|r| r.zmin < NEVER && !r.seen)
        {
            return Err(malformed(format!("region {i} is drawn, and is in no tile")));
        }
        let nodes = self.info().nodes;
        if nodes - dense.bits.ones(0..nodes) != metadata.undrawn_nodes {
            return Err(malformed("undrawn_nodes is not the nodes that no tile has"));
        }
        Ok(drawn)
    }
}

/// The digest of a node at map position `p`, as a tile has it and as the arrays do.
pub(super) fn digest_of(p: u64, x: f32, y: f32, degree: u64) -> u64 {
    digest(&[p, x.to_bits().into(), y.to_bits().into(), degree])
}

fn late(what: &str, id: u32, zmin: u8) -> EgmapError {
    malformed(format!(
        "{what} {id} is in no tile of its first zoom, {zmin}"
    ))
}

/// Takes `colour` as that of `r`; whether no other was.
fn paint(r: &mut Region, colour: u8) -> bool {
    if r.colour == UNKNOWN {
        r.colour = colour;
    }
    r.colour == colour
}

/// Every region has the colour of its top region: each gives its own to its parent, which
/// has a lower id.
fn check_colours(regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
    for i in (1..regions.len()).rev() {
        let Region { parent, colour, .. } = regions[i];
        if parent != 0 && colour != UNKNOWN && !paint(&mut regions[usize_of(parent)], colour) {
            return Err(malformed(format!(
                "the regions in region {parent} have two colours"
            )));
        }
    }
    Ok(())
}

impl Rules {
    fn regions(&self, t: &Tile, regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
        for g in &t.regions {
            let r = &mut regions[usize_of(g.id)];
            let row = (r.disc, u64::from(r.nodes), r.kind, r.depth);
            if (g.disc(), g.nodes, g.kind.code(), g.depth) != row || !paint(r, g.colour) {
                return Err(malformed(format!(
                    "region {} has another disc, count, kind, depth or colour in a tile",
                    g.id
                )));
            }
            if self.nested && g.zmin != r.zmin {
                return Err(malformed(format!(
                    "region {} is not drawn from the zoom of § 3.1",
                    g.id
                )));
            }
            if !r.seen && g.zmin != t.z {
                return Err(late("region", g.id, g.zmin));
            }
            r.seen = true;
        }
        for line in &t.lines {
            let g = &t.regions[usize_of(line.region)];
            if size(g.r, self.zoom.label_off_px) <= t.z {
                return Err(malformed(format!(
                    "region {} is too large for its label at zoom {}",
                    g.id, t.z
                )));
            }
        }
        Ok(())
    }

    /// No drawn region that holds an entity of the tile and covers it is deeper than its
    /// covering region. Another as deep would overlap that one, which this check does not say.
    fn cover(&self, t: &Tile, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        if !self.nested {
            return if t.cover == 0 {
                Ok(())
            } else {
                Err(malformed(
                    "a tile names a covering region, and the layout is not of nested discs",
                ))
            };
        }
        let deepest = regions[usize_of(t.cover)].depth;
        // A node lies in its region, which can cover the tile; a region of the tile does not.
        let others = t.regions.iter().filter(|g| g.id != t.cover);
        let starts = others.map(|g| regions[usize_of(g.id)].parent);
        for start in starts.chain(t.nodes.iter().map(|v| v.region)) {
            let mut x = start;
            // The way up ends at the root, whose depth is 0.
            while regions[usize_of(x)].depth > deepest {
                let r = &regions[usize_of(x)];
                if r.zmin <= t.z && covers(r.disc, t.z, t.x, t.y) {
                    return Err(malformed(format!(
                        "tile {}/{}/{}: its covering region is not the deepest one over its \
                         entities",
                        t.z, t.x, t.y
                    )));
                }
                x = r.parent;
            }
        }
        Ok(())
    }
}
