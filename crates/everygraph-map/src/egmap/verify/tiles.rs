// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What ties the tiles to the arrays and to each other (§ 3.6).
//!
//! The tiles come a tile before those below it, so the nearest one above each is at hand: a tile
//! holds what that one has of it, and what begins in it. That each thing begins in every tile
//! where it belongs is a sum over the file: of the marks of what begins in the tiles, less those
//! of the tiles in which it should.

use everygraph_core::{ByteSource, NodeArray, usize_of, widen};

use super::super::geometry::{
    Disc, LAST_QUARTER, NEVER, apart, covers, inside, near, pixels, placed, size,
};
use super::super::members::{MOST, NONE};
use super::super::metadata::{LayoutKind, ZoomRule};
use super::super::pmtiles::Entry;
use super::super::read::MapReader;
use super::super::{CLOSER, EgmapError, MAX_ZOOM, Node, Tile, malformed, tile_id};
use super::{Dense, Region, UNKNOWN, digest, says};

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
    /// Its regions, the covering one too.
    regions: Vec<u32>,
    nodes: Vec<(u32, Disc)>,
}

impl Above {
    fn new(t: &Tile) -> Self {
        Self {
            at: (t.z, t.x, t.y),
            regions: t.regions.iter().map(|g| g.id).collect(),
            nodes: t.nodes.iter().map(|v| (v.id, v.disc())).collect(),
        }
    }

    fn is_around(&self, t: &Tile) -> bool {
        let (z, x, y) = self.at;
        z < t.z && (t.x >> (t.z - z), t.y >> (t.z - z)) == (x, y)
    }
}

/// What begins in a tile (§ 3.5).
#[derive(Clone, Copy)]
enum What {
    Region,
    Node,
}

/// The mark of `what` of entity `id` in tile `at`.
fn mark(what: What, id: u32, (z, x, y): Place) -> u64 {
    let what = u64::from(matches!(what, What::Node));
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
    /// the sums of the digests of these nodes, as [`check_nodes`](Self::check_nodes) and
    /// [`check_search`](Self::check_search) take them.
    pub(super) fn check_tiles(&self, dense: &mut Dense) -> Result<(u64, u64), EgmapError> {
        // A region without a name of its own has that of its main node. A summary map has no main
        // nodes (§ 7).
        let mut main = self.optional("regions.main");
        for g in 0..dense.room.len() {
            let first = (main.as_mut()).map_or(Ok(NONE), |main| main.id(widen(MOST * g)))?;
            dense.room[g][0] = first.into();
            let r = &mut dense.regions[g];
            if first == NONE && r.says == 0 {
                r.says = says("", 0);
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
        let (mut drawn, mut named) = (0_u64, 0_u64);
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
                if !g.own().contains(&p) || v.colour != g.colour || !placed {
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
                rules.label("node", v.id, v.z_on)?;
                rules.label("node", v.id, v.z_below)?;
                let print = &mut dense.prints[usize_of(v.id)];
                let own = fingerprint(v, &t.strings[usize_of(v.name)]);
                if !dense.bits.get(p) {
                    dense.bits.set(p);
                    *print = own;
                    drawn = drawn.wrapping_add(digest_of(p, v.x, v.y, v.degree));
                    let name = &t.strings[usize_of(v.name)];
                    named = named.wrapping_add(name_digest(v.id, name));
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
        Ok((drawn, named))
    }
}

/// What begins in `t` (§ 3.5), each with its entity.
fn beginnings(t: &Tile) -> impl Iterator<Item = (What, u32)> + '_ {
    let regions = t.regions.iter().filter(|g| g.zmin == t.z);
    let nodes = t.nodes.iter().filter(|v| v.zmin == t.z);
    (regions.map(|g| (What::Region, g.id))).chain(nodes.map(|v| (What::Node, v.id)))
}

/// The digest of the name of node `v`, as a tile has it.
pub(super) fn name_digest(v: u32, name: &str) -> u64 {
    digest(&[v.into(), says(name, 0)])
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
        says(name, 0),
    ])
}

/// A quarter that may never come, as the check keeps it.
fn quarter_of(q: Option<u8>) -> u8 {
    q.unwrap_or(UNKNOWN)
}

fn two_records(what: &str, id: u32) -> EgmapError {
    malformed(format!(
        "{what} {id} has two different records in two tiles"
    ))
}

fn placed_at(disc: Disc, (z, x, y): Place) -> bool {
    placed(disc, z, x, y)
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
            if (g.disc(), g.nodes, g.kind.code(), g.depth) != row || g.colour != r.colour {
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
            let places = [g.z_on, g.z_full, g.z_top, g.z_edge];
            for from in places {
                self.label("region", g.id, from)?;
            }
            let end = Some(g.end(&self.zoom, self.nodes)).filter(|&q| q <= LAST_QUARTER);
            if g.z_off != end {
                return Err(malformed(format!(
                    "the label of region {} does not end at its z_off",
                    g.id
                )));
            }
            let own = (g.zmin, quarter_of(g.z_nodes), places.map(quarter_of));
            if !r.seen {
                (r.zmin, r.z_nodes, r.label) = own;
                r.seen = true;
            }
            if (r.zmin, r.z_nodes, r.label) != own {
                return Err(two_records("region", g.id));
            }
            if g.z_on.is_some() || g.merged > 0 {
                let own = says(&t.strings[usize_of(g.name)], g.merged);
                if r.says == 0 {
                    r.says = own;
                }
                if r.says != own {
                    return Err(malformed(format!(
                        "region {} says another name or count of small regions than the arrays, \
                         or than another tile",
                        g.id
                    )));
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
        for &g in old {
            let r = &regions[usize_of(g)];
            if placed_at(r.disc, at) {
                if own.regions.binary_search(&g).is_err() {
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
        for g in t.regions.iter().filter(|g| g.zmin < t.z) {
            if old.binary_search(&g.id).is_err() {
                return bad(format!("has region {}, and the one above it has not", g.id));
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
                "{what} {id} has {LARGE} pixels or more where it begins"
            )));
        }
        let rows = near(disc.1, disc.2, z);
        let columns = near(disc.0, disc.2, z);
        Ok(columns.flat_map(move |x| rows.clone().map(move |y| (z, x, y))))
    }

    /// The sum of the marks of region `g` in the tiles in which it begins.
    fn should_begin(&self, g: usize, regions: &NodeArray<Region>) -> Result<u64, EgmapError> {
        let r = &regions[g];
        let mut sum = 0_u64;
        if !r.seen {
            return Ok(sum);
        }
        let id = u32::try_from(g).unwrap_or(u32::MAX);
        for at in self.around("region", id, r.disc, r.zmin)? {
            let holds = placed_at(r.disc, at)
                || self.nested
                    && covers(r.disc, at.0, at.1, at.2)
                    && !covered_within(regions, g, at);
            if holds {
                sum = sum.wrapping_add(mark(What::Region, id, at));
            }
        }
        Ok(sum)
    }

    /// What all the tiles together say of the regions: that each is drawn, and from which zoom the
    /// nodes of each are drawn. Each region gives its own to its parent, which has a lower id.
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
            let parent = &mut regions[usize_of(r.parent)];
            parent.z_first = parent.z_first.min(r.z_first);
        }
        Ok(())
    }
}

const _: () = assert!(UNKNOWN > LAST_QUARTER);

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use everygraph_core::Memory;
    use everygraph_oracle::rng::SplitMix64;

    use super::*;

    /// What begins has a mark of its own for each kind, entity, zoom, column and row: with one mark
    /// for two, a tile that lacks the one and has the other would pass.
    #[test]
    fn no_two_things_that_begin_have_one_mark() {
        let some = [0, 1, 2, 3, 1 << 16];
        let mut marks = BTreeSet::new();
        for (x, y) in some.iter().flat_map(|&x| some.map(|y| (x, y))) {
            for z in 0..=MAX_ZOOM {
                for id in some {
                    for what in [What::Region, What::Node] {
                        assert!(
                            marks.insert(mark(what, id, (z, x, y))),
                            "{id} in {z}/{x}/{y}"
                        );
                    }
                }
            }
        }
    }

    /// The record of a node in a second tile is another one when any part of it is.
    #[test]
    fn each_part_of_a_node_is_in_its_hash() {
        let node = Node {
            id: 7,
            region: 3,
            x: 0.25,
            y: 0.5,
            r: 0.125,
            name: 0,
            degree: 9,
            colour: 0,
            zmin: 2,
            z_on: Some(9),
            z_below: Some(12),
        };
        let changes: [fn(&mut Node); 9] = [
            |_| (),
            |v| v.region = 4,
            |v| v.x = 0.75,
            |v| v.y = 0.75,
            |v| v.r = 0.25,
            |v| v.degree = 10,
            |v| v.zmin = 3,
            |v| v.z_on = Some(10),
            |v| v.z_below = None,
        ];
        let prints = changes.map(|change| {
            let mut other = node;
            change(&mut other);
            fingerprint(&other, "ann")
        });
        let prints: BTreeSet<u64> = prints
            .into_iter()
            .chain([fingerprint(&node, "bob")])
            .collect();
        assert_eq!(prints.len(), 10);
    }

    fn rules() -> Rules {
        Rules {
            zoom: ZoomRule {
                region_px: 1.0,
                open_px: 1.0,
                node_px: 1.0,
                label_off_px: 1.0,
            },
            nodes: 1,
            nested: true,
            closest: 0,
        }
    }

    /// What begins at a zoom past the first has a radius of less than 1,024 pixels there: 4 tiles.
    /// So a file cannot ask for the tiles of a disc over a deep zoom.
    #[test]
    fn a_disc_that_begins_too_late_is_refused() {
        for z in 0..=MAX_ZOOM {
            for tiles in [0.5, 3.99, 4.0, 5.0] {
                let r = tiles / (1_u32 << z) as f32;
                let near = rules().around("node", 1, (0.5, 0.5, r), z);
                assert_eq!(near.is_err(), z > 0 && tiles >= 4.0, "{tiles} at {z}");
            }
        }
    }

    /// A region in another covers a tile when a walk through all that is in it finds one that is
    /// drawn there and covers it.
    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn a_region_that_covers_a_tile_is_found_at_any_depth() {
        let (memory, mut rng) = (Memory::unlimited(), SplitMix64::new(5));
        let mut found = [0; 2];
        for _ in 0..2000 {
            // Each region in the one before it or in one before that, near one tile of a zoom: of any
            // size, or about the least that covers it, 0.71 of its side from its middle.
            let z = 1 + (rng.next_u64() % 8) as u8;
            let side = 1.0 / f64::from(1_u32 << z);
            let least = rng.next_u64().is_multiple_of(4);
            let off = if least { side / 16.0 } else { side / 2.0 };
            let at = (z, 1_u32 << (z - 1), 1_u32 << (z - 1));
            let mut part = |of: f64| of * (rng.next_u64() % 1000) as f64 / 1000.0;
            let mut rows = vec![Region {
                child: 1,
                children: 2,
                ..Region::default()
            }];
            let mut r = 0.5;
            for g in 1..=6 {
                // The first of each pair of children is the parent of the next pair.
                let parent = g % 2 == 1 && g < 5;
                r *= if parent { 0.4 + part(0.6) } else { 0.9 };
                let middle = 0.5 + side / 2.0;
                rows.push(Region {
                    child: g + 2,
                    children: if parent { 2 } else { 0 },
                    disc: (
                        (middle + part(off)) as f32,
                        (middle - part(off)) as f32,
                        if least {
                            (0.7 * side + part(0.3 * side)) as f32
                        } else {
                            r.min(2.0 * side) as f32
                        },
                    ),
                    zmin: z - 1 + part(3.0) as u8,
                    ..Region::default()
                });
            }
            let regions =
                NodeArray::try_from_fn(&memory, "regions", rows.len(), |g| rows[g]).unwrap();
            // By every region below `g`, with no early end.
            let mut below = vec![0_usize];
            let mut any = false;
            while let Some(g) = below.pop() {
                for c in regions[g].children() {
                    let c = usize_of(c);
                    let r = &regions[c];
                    any |= r.zmin <= z && covers(r.disc, at.0, at.1, at.2);
                    below.push(c);
                }
            }
            assert_eq!(covered_within(&regions, 0, at), any, "{at:?}");
            found[usize::from(any)] += 1;
        }
        assert!(found.iter().all(|&n| n > 200), "{found:?}");
    }
}
