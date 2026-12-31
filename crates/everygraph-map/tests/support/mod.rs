// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Test maps built from the rules of `docs/spec/egmap.md` alone, as a builder must write
//! them: a random tile that passes § 4.3 (here), what is drawn of a tree of regions and its
//! labels ([`tree`], [`labels`]), whole maps with their arrays ([`map`]), the same files laid
//! out byte by byte with what the writer refuses to write ([`raw`]), the search of the nodes
//! ([`search`]) and what the examples say of it ([`found`]), and the fixtures that every reader
//! opens or refuses ([`fixtures`], [`framing`]).

#![allow(dead_code)]

pub mod fixtures;
pub mod found;
pub mod framing;
pub mod hues;
pub mod labels;
pub mod map;
pub mod raw;
pub mod search;
pub mod tree;

use everygraph_core::MemorySource;
use everygraph_map::egmap::{
    EgmapError, MapReader, Node, Region, RegionKind, TILE_PX, Tile, ZoomRule,
};
use everygraph_oracle::rng::SplitMix64;

/// A file in memory.
pub type Mem = MemorySource<Vec<u8>>;

pub fn open(file: Vec<u8>) -> Result<MapReader<Mem>, EgmapError> {
    MapReader::open(Mem::new(file))
}

/// The bytes of the array `name`.
pub fn read_array(reader: &MapReader<Mem>, name: &str) -> Vec<u8> {
    let s = reader.section(name).unwrap();
    (0..s.chunks())
        .flat_map(|i| reader.chunk(s, i).unwrap())
        .collect()
}

/// The centre and the radius of a disc.
pub type Disc = (f32, f32, f32);

/// A value in `[lo, hi)` from 24 random bits of `rng`.
pub fn between(rng: &mut SplitMix64, lo: f32, hi: f32) -> f32 {
    let u = (rng.next_u64() >> 40) as f32 / (1_u64 << 24) as f32;
    lo + (hi - lo) * u
}

pub const RULE: ZoomRule = ZoomRule {
    region_px: 3.0,
    open_px: 12.0,
    node_px: 2.0,
    label_off_px: 330.0,
};

/// `size(r, px)` of § 3.1: the least zoom at which a radius `r` reaches `px` pixels,
/// or 17 when no zoom of a file reaches it.
pub fn size(r: f32, px: f64) -> u8 {
    (0..=16)
        .find(|&z| f64::from(r) * f64::from(TILE_PX) * f64::from(1_u32 << z) >= px)
        .unwrap_or(17)
}

/// The square of a tile, `(x0, x1, y0, y1)`.
fn square(z: u8, tx: u32, ty: u32) -> (f64, f64, f64, f64) {
    let w = 1.0 / f64::from(1_u32 << z);
    (
        f64::from(tx) * w,
        f64::from(tx + 1) * w,
        f64::from(ty) * w,
        f64::from(ty + 1) * w,
    )
}

/// Whether a disc has more than a point in common with the closed square of a tile (§ 3.5),
/// written apart from the reader's own test.
pub fn meets((x, y, r): Disc, z: u8, tx: u32, ty: u32) -> bool {
    let (x0, x1, y0, y1) = square(z, tx, ty);
    let gap = |c: f64, lo: f64, hi: f64| {
        if c < lo {
            lo - c
        } else if c > hi {
            c - hi
        } else {
            0.0
        }
    };
    let (dx, dy) = (gap(f64::from(x), x0, x1), gap(f64::from(y), y0, y1));
    dx * dx + dy * dy < f64::from(r) * f64::from(r)
}

/// Whether a disc covers the closed square of a tile: every corner inside (§ 3.5).
pub fn covers((x, y, r): Disc, z: u8, tx: u32, ty: u32) -> bool {
    let (x0, x1, y0, y1) = square(z, tx, ty);
    let far = |c: f64, lo: f64, hi: f64| if c - lo > hi - c { c - lo } else { hi - c };
    let (ex, ey) = (far(f64::from(x), x0, x1), far(f64::from(y), y0, y1));
    ex * ex + ey * ey <= f64::from(r) * f64::from(r)
}

/// Keeps the strings of a tile that something refers to, each once and in order, and
/// renumbers what refers to them.
pub fn sort_strings(tile: &mut Tile) {
    let used = tile.nodes.iter().map(|v| v.name);
    let used = used.chain(tile.regions.iter().map(|g| g.name));
    let mut sorted: Vec<String> = used.map(|i| tile.strings[i as usize].clone()).collect();
    sorted.sort();
    sorted.dedup();
    let at = |s: &str| sorted.binary_search_by(|t| t.as_str().cmp(s)).unwrap() as u32;
    for v in &mut tile.nodes {
        v.name = at(&tile.strings[v.name as usize]);
    }
    for g in &mut tile.regions {
        g.name = at(&tile.strings[g.name as usize]);
    }
    tile.strings = sorted;
}

/// A random tile that passes § 4.3: every disc centred inside the tile, too small to
/// cover it.
pub fn random_tile(rng: &mut SplitMix64, z: u8, regions: usize, nodes: usize) -> Tile {
    let n = 1_u32 << z;
    let (tx, ty) = (
        rng.below(u64::from(n)) as u32,
        rng.below(u64::from(n)) as u32,
    );
    let mut tile = Tile::new(z, tx, ty);
    let w = 1.0 / n as f32;
    let point = |rng: &mut SplitMix64| {
        let x = (tx as f32 + between(rng, 0.0, 1.0)) * w;
        let y = (ty as f32 + between(rng, 0.0, 1.0)) * w;
        (x.min((tx + 1) as f32 * w), y.min((ty + 1) as f32 * w))
    };
    // A quarter from that of zoom `zmin` on, or none.
    let later = |rng: &mut SplitMix64, zmin: u8| {
        let after = rng.below(18) as u8;
        (after > 0).then(|| 4 * zmin + after - 1)
    };
    let kinds = [
        RegionKind::Community,
        RegionKind::Subcommunity,
        RegionKind::Aggregate,
        RegionKind::Other,
        RegionKind::Super,
        RegionKind::Group,
        RegionKind::Ungrouped,
        RegionKind::Later(200),
    ];
    let mut id = 0_u32;
    for _ in 0..regions {
        id += 1 + rng.below(1000) as u32;
        let (x, y) = point(rng);
        let zmin = rng.below(u64::from(z) + 1) as u8;
        let kind = kinds[rng.below(8) as usize];
        let is_many = matches!(kind, RegionKind::Aggregate | RegionKind::Other);
        let merged = if is_many {
            1 + rng.below(5000) as u32
        } else {
            0
        };
        let z_on = later(rng, zmin).filter(|&q| q <= 80);
        // The changes of the label after it comes, and its end after these.
        let mut later = |after: Option<u8>| {
            let next = after.map(|q| q + rng.below(5) as u8);
            next.filter(|&q| q <= 80 && rng.below(3) > 0)
        };
        let (z_full, z_top) = (later(z_on), later(z_on));
        let last = z_full.max(z_top).max(z_on);
        let z_edge = later(last.map(|q| q + 1));
        let z_off = later(z_edge.max(last).map_or(Some(9), |q| Some(q + 1)));
        tile.regions.push(Region {
            id,
            x,
            y,
            r: w * between(rng, 1e-6, 0.6),
            name: 0,
            merged,
            nodes: 1 + (rng.next_u64() >> 1),
            kind,
            colour: rng.below(10) as u8,
            depth: 1 + rng.below(255) as u8,
            zmin,
            z_nodes: Some(z + rng.below(3) as u8).filter(|&z| z <= 16),
            z_on,
            z_full,
            z_top,
            z_edge,
            z_off,
        });
    }
    let words = ["", "a", "Ünïcødé", "0x1f", "名前"];
    // The first one is the empty text, the name of a region without one.
    tile.strings = (0..1 + rng.below(8) as usize)
        .map(|i| words[i % 5].repeat(1 + i / 3))
        .collect();
    let strings = tile.strings.len() as u64;
    for g in &mut tile.regions {
        if g.z_on.is_some() && g.merged == 0 {
            g.name = rng.below(strings) as u32;
            // A label without a name has no long form.
            let is_named = !tile.strings[g.name as usize].is_empty();
            g.z_full = g.z_full.filter(|_| is_named);
        }
    }
    let mut nid = 0_u32;
    for _ in 0..nodes {
        nid += 1 + rng.below(10) as u32;
        let (x, y) = point(rng);
        let zmin = rng.below(u64::from(z) + 1) as u8;
        let z_on = later(rng, zmin);
        let below = z_on.map(|q| q + rng.below(3) as u8);
        tile.nodes.push(Node {
            id: nid,
            region: 1 + rng.below(5000) as u32,
            x,
            y,
            r: w * between(rng, 1e-7, 0.05),
            name: rng.below(strings) as u32,
            degree: rng.next_u64() >> rng.below(64),
            colour: rng.below(10) as u8,
            zmin,
            z_on,
            z_below: below.filter(|&q| q <= 80 && rng.below(4) > 0),
        });
    }
    sort_strings(&mut tile);
    tile
}
