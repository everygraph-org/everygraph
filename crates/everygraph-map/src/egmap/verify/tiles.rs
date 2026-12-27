// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What ties the tiles to the arrays and to each other (§ 3.6).
//!
//! The tiles come a tile before those below it, so the nearest one above each is at hand: a tile
//! holds what that one has of it, and what begins in it. That each thing begins in every tile
//! where it belongs is a sum over the file: of the marks of what begins in the tiles, less those
//! of the tiles in which it should.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use everygraph_core::{ByteSource, NodeArray, usize_of, widen};

use super::super::geometry::{
    Disc, LAST_QUARTER, NEVER, apart, covers, inside, near, pixels, placed, size,
};
use super::super::members::MOST;
use super::super::metadata::{LayoutKind, ZoomRule};
use super::super::pmtiles::Entry;
use super::super::read::MapReader;
use super::super::{CLOSER, EgmapError, GREY, Line, MAX_ZOOM, Node, Tile, malformed, tile_id};
use super::{Dense, Region, UNKNOWN, digest};

/// What a tile must be.
struct Rules {
    zoom: ZoomRule,
    /// The nodes of the map.
    nodes: u64,
    /// Whether the layout is of nested discs.
    nested: bool,
    /// The quarter of the closest view.
    closest: u8,
}

/// The place of a tile: its zoom, its column and its row.
type Place = (u8, u32, u32);

/// What is kept of a tile for those below it.
struct Above {
    at: Place,
    /// Its regions, the covering one too, each with the number of its lines.
    regions: Vec<(u32, u8)>,
    nodes: Vec<(u32, Disc)>,
}

impl Above {
    fn new(t: &Tile) -> Self {
        let mut regions: Vec<(u32, u8)> = t.regions.iter().map(|g| (g.id, 0)).collect();
        for line in &t.lines {
            regions[usize_of(line.region)].1 += 1;
        }
        Self {
            at: (t.z, t.x, t.y),
            regions,
            nodes: t.nodes.iter().map(|v| (v.id, v.disc())).collect(),
        }
    }

    fn is_around(&self, t: &Tile) -> bool {
        let (z, x, y) = self.at;
        z < t.z && (t.x >> (t.z - z), t.y >> (t.z - z)) == (x, y)
    }
}

/// What begins in a tile (§ 3.5): a region, a node, or a line of a region.
#[derive(Clone, Copy)]
enum What {
    Region,
    Node,
    Line(usize),
}

/// The mark of `what` of entity `id` in tile `at`.
fn mark(what: What, id: u32, (z, x, y): Place) -> u64 {
    let what = match what {
        What::Region => 0,
        What::Node => 1,
        What::Line(line) => 2 + widen(line),
    };
    let tile = u64::from(x) << 32 | u64::from(y);
    digest(&[what << 40 | u64::from(z) << 32 | u64::from(id), tile])
}

/// The entries of the tiles, each a tile before those below it. The tiles of a zoom are in the
/// order of the curve, in which the four tiles in one follow each other: so the next is that of
/// the zoom whose next tile starts first, and of the least such zoom.
fn walk(tiles: &NodeArray<[u64; 2]>, bytes: u64) -> impl Iterator<Item = Entry> + '_ {
    // The place of the next tile of each zoom, and the ids of the zoom.
    let mut zooms = Vec::new();
    let mut at = 0;
    for z in 0..=MAX_ZOOM {
        let (first, tiles_of) = (tile_id(z, 0, 0), 1_u64 << (2 * z));
        let ids = first..first + tiles_of;
        zooms.push((at, ids.clone()));
        at = first_from(tiles, at, ids.end);
    }
    std::iter::from_fn(move || {
        let open = (0..).zip(&mut zooms).filter_map(|(z, (at, ids))| {
            let id = tiles.get(*at).map(|t| t[0]).filter(|id| ids.contains(id))?;
            Some((((id - ids.start) << (2 * (MAX_ZOOM - z)), z), at))
        });
        let (_, at) = open.min_by_key(|(key, _)| *key)?;
        let [id, offset] = tiles[*at];
        *at += 1;
        let end = tiles.get(*at).map_or(bytes, |t| t[1]);
        Some(Entry {
            id,
            offset,
            len: end - offset,
            run: 1,
        })
    })
}

/// The place of the first tile, from `from` on, whose id is `id` or more.
fn first_from(tiles: &NodeArray<[u64; 2]>, mut from: usize, id: u64) -> usize {
    let mut end = tiles.len();
    while from < end {
        let middle = usize::midpoint(from, end);
        if tiles[middle][0] < id {
            from = middle + 1;
        } else {
            end = middle;
        }
    }
    from
}

impl<S: ByteSource> MapReader<S> {
    /// Reads every tile. Sets the bit of each map position whose node a tile has, and gives
    /// the sum of the digests of these nodes, as [`check_nodes`](Self::check_nodes) takes it.
    pub(super) fn check_tiles(&self, dense: &mut Dense) -> Result<u64, EgmapError> {
        if let Some(mut main) = self.optional("regions.main") {
            for g in 0..dense.room.len() {
                dense.room[g][0] = main.get(widen(MOST * g))?;
            }
        }
        let metadata = self.metadata();
        let rules = Rules {
            zoom: metadata.zoom,
            nodes: self.info().nodes,
            nested: metadata.source.layout == LayoutKind::NestedDiscs,
            closest: 4 * (self.max_zoom() + CLOSER),
        };
        // It bounds the work of `Rules::apart`: few such discs have room in the columns of one.
        if rules.nested && rules.zoom.region_px.min(rules.zoom.node_px) < 1.0 {
            return Err(malformed("the map draws discs of less than a pixel"));
        }
        let mut count = 0;
        let tiles = &mut dense.tiles;
        self.for_each_entry(|e| {
            tiles[count] = [e.id, e.offset];
            count += 1;
            Ok(())
        })?;
        dense.bits.0.fill(0);
        let mut drawn = 0_u64;
        // The marks of what begins in the tiles, less those of the tiles where it should.
        let mut begins = 0_u64;
        let mut above: Vec<Above> = Vec::new();
        for entry in walk(&dense.tiles, self.tile_data().len) {
            let t = self.decode(&entry)?;
            let at = (t.z, t.x, t.y);
            rules.regions(&t, &mut dense.regions)?;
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
                let main = dense.room[usize_of(v.region)][0] == p;
                if v.z_below != v.z_on && !(main && g.nodes > 1) {
                    return Err(malformed(format!(
                        "the name of node {} is on a box, and it is not the main node of its region",
                        v.id
                    )));
                }
                if let Some(q) = v.z_on.filter(|_| main) {
                    g.ends = g.ends.min(q);
                }
                rules.label("node", v.id, v.z_on)?;
                rules.label("node", v.id, v.z_below)?;
                let print = &mut dense.prints[usize_of(v.id)];
                let own = fingerprint(v, &t.strings[usize_of(v.name)]);
                if !dense.bits.get(p) {
                    dense.bits.set(p);
                    *print = own;
                    drawn = drawn.wrapping_add(digest_of(p, v.x, v.y, v.degree));
                    g.z_first = g.z_first.min(v.zmin);
                    for tile in rules.around("node", v.id, v.disc(), v.zmin)? {
                        if placed_at(v.disc(), tile) {
                            begins = begins.wrapping_sub(mark(What::Node, v.id, tile));
                        }
                    }
                } else if *print != own {
                    return Err(two_records("node", v.id));
                }
            }
            while above.last().is_some_and(|a| !a.is_around(&t)) {
                above.pop();
            }
            let own = Above::new(&t);
            rules.follows(&t, &own, above.last(), &dense.regions)?;
            rules.apart(&t, &dense.regions)?;
            above.push(own);
            let marks = beginnings(&t).map(|(what, id)| mark(what, id, at));
            let (count, sum) = marks.fold((0_u64, 0_u64), |(n, s), m| (n + 1, s.wrapping_add(m)));
            if count == 0 && t.z > 0 {
                return Err(malformed(format!(
                    "nothing begins in tile {}/{}/{}: it is not in a map",
                    t.z, t.x, t.y
                )));
            }
            begins = begins.wrapping_add(sum);
        }
        rules.whole(&mut dense.regions)?;
        for g in 1..dense.regions.len() {
            begins = begins.wrapping_sub(rules.should_begin(g, &dense.regions)?);
        }
        if begins != 0 {
            return Err(malformed(
                "a tile in which something begins does not have it, or is not in the file",
            ));
        }
        let nodes = self.info().nodes;
        if nodes - dense.bits.ones(0..nodes) != metadata.undrawn_nodes {
            return Err(malformed("undrawn_nodes is not the nodes that no tile has"));
        }
        Ok(drawn)
    }
}

/// What begins in `t` (§ 3.5), each with its entity.
fn beginnings(t: &Tile) -> impl Iterator<Item = (What, u32)> + '_ {
    let regions = t.regions.iter().filter(|g| g.zmin == t.z);
    let nodes = t.nodes.iter().filter(|v| v.zmin == t.z);
    let lines = t.lines.chunk_by(|a, b| a.region == b.region);
    let lines = lines.flat_map(|of| (0..).zip(of));
    let lines = lines.filter(|(_, l)| Line::begins(l.z_on) == t.z);
    let lines = lines.map(|(i, l)| (What::Line(i), t.regions[usize_of(l.region)].id));
    (regions.map(|g| (What::Region, g.id)))
        .chain(nodes.map(|v| (What::Node, v.id)))
        .chain(lines)
}

/// The digest of a node at map position `p`, as a tile has it and as the arrays do.
pub(super) fn digest_of(p: u64, x: f32, y: f32, degree: u64) -> u64 {
    digest(&[p, x.to_bits().into(), y.to_bits().into(), degree])
}

/// A hash of what a tile says of a node, but for what the arrays have too.
fn fingerprint(v: &Node, name: &str) -> u64 {
    digest(&[
        u64::from(v.region) << 32 | u64::from(v.r.to_bits()),
        u64::from(v.x.to_bits()) << 32 | u64::from(v.y.to_bits()),
        v.degree,
        u64::from_le_bytes([
            v.zmin,
            quarter_of(v.z_on),
            quarter_of(v.z_below),
            0,
            0,
            0,
            0,
            0,
        ]),
        text(name),
    ])
}

/// A quarter that may never come, as the check keeps it.
fn quarter_of(q: Option<u8>) -> u8 {
    q.unwrap_or(UNKNOWN)
}

fn text(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(s.as_bytes());
    h.finish()
}

fn two_records(what: &str, id: u32) -> EgmapError {
    malformed(format!(
        "{what} {id} has two different records in two tiles"
    ))
}

fn placed_at(disc: Disc, (z, x, y): Place) -> bool {
    placed(disc, z, x, y)
}

/// Takes `colour` as that of `r`, which is grey or not; whether no other was.
fn paint(r: &mut Region, colour: u8) -> bool {
    if r.colour == UNKNOWN {
        r.colour = colour;
    }
    r.colour == colour && r.grey == (colour == GREY)
}

/// Whether a region in region `g`, drawn at the zoom of the tile `at`, covers that.
fn covered_within(regions: &NodeArray<Region>, g: usize, at: Place) -> bool {
    let (z, x, y) = at;
    let parts = 2.0 * f64::from(1_u32 << z);
    regions[g].children().any(|c| {
        let r = &regions[usize_of(c)];
        // One that covers a tile is wider than half of it, and none in it is larger.
        f64::from(r.disc.2) * parts >= 1.0
            && (r.zmin <= z && covers(r.disc, z, x, y) || covered_within(regions, usize_of(c), at))
    })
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
            self.label("region", g.id, g.z_top)?;
            let [z_nodes, z_top, z_off] = [g.z_nodes, g.z_top, g.z_off].map(quarter_of);
            let own = (g.zmin, z_nodes, z_top, z_off);
            if !r.seen {
                (r.zmin, r.z_nodes, r.z_top, r.z_off) = own;
                r.ends = r.ends.min(g.end(&self.zoom, self.nodes));
                r.seen = true;
            }
            if (r.zmin, r.z_nodes, r.z_top, r.z_off) != own {
                return Err(two_records("region", g.id));
            }
        }
        for lines in t.lines.chunk_by(|a, b| a.region == b.region) {
            let id = t.regions[usize_of(lines[0].region)].id;
            let r = &mut regions[usize_of(id)];
            for (i, line) in lines.iter().enumerate() {
                let own = (line.z_on, text(&t.strings[usize_of(line.text)]));
                if r.lines[i] == UNKNOWN {
                    (r.lines[i], r.texts[i]) = own;
                }
                if (r.lines[i], r.texts[i]) != own {
                    return Err(two_records("a line of region", id));
                }
            }
        }
        Ok(())
    }

    /// That the quarter from which a label is somewhere is one that a view reaches.
    fn label(&self, what: &str, id: u32, from: Option<u8>) -> Result<(), EgmapError> {
        if from.is_some_and(|q| q > self.closest) {
            return Err(malformed(format!(
                "{what} {id}: its label changes past the closest view"
            )));
        }
        Ok(())
    }

    /// That `t`, whose regions and nodes are also in `own`, holds what the nearest tile above it
    /// has of it, and else only what begins in it (§ 3.5).
    fn follows(
        &self,
        t: &Tile,
        own: &Above,
        above: Option<&Above>,
        regions: &NodeArray<Region>,
    ) -> Result<(), EgmapError> {
        let at = (t.z, t.x, t.y);
        let bad = |what: String| {
            let (z, x, y) = at;
            Err(malformed(format!("tile {z}/{x}/{y} {what}")))
        };
        let none = (&[][..], &[][..]);
        let (old, old_nodes) = above.map_or(none, |a| (&a.regions[..], &a.nodes[..]));
        if !self.nested && t.cover != 0 {
            return bad("has a covering region, and the layout is not of nested discs".into());
        }
        let deepest = regions[usize_of(t.cover)].depth;
        for &(g, _) in old {
            let r = &regions[usize_of(g)];
            if placed_at(r.disc, at) {
                if own.regions.binary_search_by_key(&g, |&(id, _)| id).is_err() {
                    return bad(format!(
                        "lacks region {g}, which the one above it has there"
                    ));
                }
            } else if self.nested && r.depth > deepest && covers(r.disc, t.z, t.x, t.y) {
                return bad(format!("is not in region {g}, a deeper one that covers it"));
            }
        }
        for &(v, disc) in old_nodes {
            if placed_at(disc, at) && t.nodes.binary_search_by_key(&v, |v| v.id).is_err() {
                return bad(format!("lacks node {v}, which the one above it has there"));
            }
        }
        for v in t.nodes.iter().filter(|v| v.zmin < t.z) {
            if old_nodes
                .binary_search_by_key(&v.id, |&(id, _)| id)
                .is_err()
            {
                return bad(format!("has node {}, and the one above it has not", v.id));
            }
        }
        let mut lines = &t.lines[..];
        for (record, &(g, count)) in t.regions.iter().zip(&own.regions) {
            let before = old.binary_search_by_key(&g, |&(id, _)| id).ok();
            if before.is_none() && record.zmin < t.z {
                return bad(format!("has region {g}, and the one above it has not"));
            }
            let off = record.z_off.is_some_and(|off| off + 2 <= 4 * t.z);
            let (its, rest) = lines.split_at(usize::from(count));
            lines = rest;
            let kept = if off {
                0
            } else {
                before.map_or(0, |i| usize::from(old[i].1))
            };
            let new = its.get(kept..).map(|new| new.iter());
            if new.is_none_or(|mut new| new.any(|l| Line::begins(l.z_on) != t.z)) {
                return bad(format!("has not the lines of region {g} that are on"));
            }
        }
        Ok(())
    }

    /// That two entities of `t` do not overlap, unless one is in the other, and that each is in its
    /// covering region (§ 3.6).
    fn apart(&self, t: &Tile, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        if !self.nested {
            return Ok(());
        }
        let bad = |what| {
            let (z, x, y) = (t.z, t.x, t.y);
            Err(malformed(format!("tile {z}/{x}/{y} {what}")))
        };
        let within = |g: u32, outer: u32| {
            let deep = |g: u32| regions[usize_of(g)].depth;
            let mut g = g;
            while deep(g) > deep(outer) {
                g = regions[usize_of(g)].parent;
            }
            g == outer
        };
        // Each disc with its region, and whether it is that of a node.
        let of_regions = t.regions.iter().map(|g| (g.disc(), g.id, false));
        let of_nodes = t.nodes.iter().map(|v| (v.disc(), v.region, true));
        let mut discs: Vec<(Disc, u32, bool)> = of_regions.chain(of_nodes).collect();
        if !discs.iter().all(|&(_, g, _)| within(g, t.cover)) {
            return bad("holds what is not in its covering region");
        }
        let ends = |(x, _, r): Disc| (f64::from(x) - f64::from(r), f64::from(x) + f64::from(r));
        discs.sort_unstable_by(|a, b| ends(a.0).0.total_cmp(&ends(b.0).0));
        for (i, &(a, g, node)) in discs.iter().enumerate() {
            let near = discs[i + 1..].iter();
            for &(b, h, other) in near.take_while(|b| ends(b.0).0 <= ends(a).1) {
                let held = !node && within(h, g) || !other && within(g, h);
                if !held && !apart(a, b) {
                    return bad("has two discs that overlap");
                }
            }
        }
        Ok(())
    }

    /// The tiles of zoom `z` near `disc`, that of an entity of which something begins there.
    fn around(
        &self,
        what: &str,
        id: u32,
        disc: Disc,
        z: u8,
    ) -> Result<impl Iterator<Item = Place> + use<>, EgmapError> {
        // At the thresholds of § 3.1 nothing has half of this. It bounds the work of the check.
        const LARGE: f64 = 1024.0;
        if z > 0 && pixels(disc.2.into(), 4 * z) >= LARGE {
            return Err(malformed(format!(
                "{what} {id} has {LARGE} pixels or more where it, or a line of it, begins"
            )));
        }
        let rows = near(disc.1, disc.2, z);
        let columns = near(disc.0, disc.2, z);
        Ok(columns.flat_map(move |x| rows.clone().map(move |y| (z, x, y))))
    }

    /// The sum of the marks of region `g` and of its lines, in the tiles in which they begin.
    fn should_begin(&self, g: usize, regions: &NodeArray<Region>) -> Result<u64, EgmapError> {
        let r = &regions[g];
        let mut sum = 0_u64;
        if !r.seen {
            return Ok(sum);
        }
        let id = u32::try_from(g).unwrap_or(u32::MAX);
        let lines = r.lines.iter().take_while(|&&q| q != UNKNOWN).enumerate();
        let lines = lines.map(|(i, &q)| (What::Line(i), Line::begins(q)));
        for (what, z) in std::iter::once((What::Region, r.zmin)).chain(lines) {
            for at in self.around("region", id, r.disc, z)? {
                let holds = placed_at(r.disc, at)
                    || self.nested
                        && covers(r.disc, at.0, at.1, at.2)
                        && !covered_within(regions, g, at);
                if holds {
                    sum = sum.wrapping_add(mark(what, id, at));
                }
            }
        }
        Ok(sum)
    }

    /// What all the tiles together say of the regions: that each is drawn, the colour of those
    /// in one child of the root, and from which zoom the nodes of each are drawn. Each region
    /// gives its own to its parent, which has a lower id.
    fn whole(&self, regions: &mut NodeArray<Region>) -> Result<(), EgmapError> {
        for i in (1..regions.len()).rev() {
            let r = regions[i];
            if self.nested && r.zmin < NEVER && !r.seen {
                return Err(malformed(format!("region {i} is drawn, and is in no tile")));
            }
            if r.seen && r.z_nodes != r.z_first {
                return Err(malformed(format!(
                    "the first zoom of the nodes of region {i} is not its z_nodes"
                )));
            }
            if r.seen
                && r.z_off
                    != Some(r.ends)
                        .filter(|&q| q <= LAST_QUARTER)
                        .unwrap_or(UNKNOWN)
            {
                return Err(malformed(format!(
                    "the label of region {i} does not end at its z_off"
                )));
            }
            let parent = &mut regions[usize_of(r.parent)];
            parent.z_first = parent.z_first.min(r.z_first);
            let same = r.parent == 0 || r.grey || r.colour == UNKNOWN || paint(parent, r.colour);
            if !same {
                return Err(malformed(format!(
                    "the regions in region {} have two colours",
                    r.parent
                )));
            }
        }
        Ok(())
    }
}

const _: () = assert!(UNKNOWN > LAST_QUARTER);
