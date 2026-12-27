// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Test maps built from the rules of `docs/spec/egmap.md` alone, as a builder must write
//! them: a random tile that passes § 4.3 (here), what is drawn of a tree of regions and its
//! labels ([`tree`], [`labels`]), whole maps with their arrays ([`map`]), the same files laid
//! out byte by byte with what the writer refuses to write ([`raw`]), and the fixtures that
//! every reader opens or refuses ([`fixtures`], [`framing`]).

#![allow(dead_code)]

pub mod fixtures;
pub mod framing;
pub mod labels;
pub mod map;
pub mod raw;
pub mod tree;

use everygraph_core::MemorySource;
use everygraph_map::egmap::{
    EgmapError, Line, MapReader, Node, Region, RegionKind, TILE_PX, Tile, ZoomRule,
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
    let used = used.chain(tile.lines.iter().map(|l| l.text));
    let mut sorted: Vec<String> = used.map(|i| tile.strings[i as usize].clone()).collect();
    sorted.sort();
    sorted.dedup();
    let at = |s: &str| sorted.binary_search_by(|t| t.as_str().cmp(s)).unwrap() as u32;
    for v in &mut tile.nodes {
        v.name = at(&tile.strings[v.name as usize]);
    }
    for a in &mut tile.lines {
        a.text = at(&tile.strings[a.text as usize]);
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
        tile.regions.push(Region {
            id,
            x,
            y,
            r: w * between(rng, 1e-6, 0.6),
            nodes: 1 + (rng.next_u64() >> 1),
            kind: kinds[rng.below(8) as usize],
            colour: rng.below(6) as u8,
            depth: 1 + rng.below(255) as u8,
            zmin,
            z_nodes: Some(z + rng.below(3) as u8).filter(|&z| z <= 16),
            z_top: later(rng, zmin),
            z_off: None,
        });
        // After it goes to the top, and after the lines of this tile.
        let g = tile.regions.last_mut().unwrap();
        let least = g.z_top.unwrap_or(0).max(4 * z + 1) + 1;
        g.z_off = Some(least + rng.below(4) as u8).filter(|&q| q <= 80);
    }
    let words = ["", "a", "Ünïcødé", "0x1f", "名前"];
    tile.strings = (0..1 + rng.below(8) as usize)
        .map(|i| words[i % 5].repeat(1 + i / 3))
        .collect();
    let strings = tile.strings.len() as u64;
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
            colour: rng.below(6) as u8,
            zmin,
            z_on,
            z_below: below.filter(|&q| q <= 80 && rng.below(4) > 0),
        });
    }
    for (row, g) in tile.regions.iter().enumerate() {
        let mut z_on = 4 * g.zmin;
        for _ in 0..rng.below(4) {
            z_on += rng.below(u64::from(4 * z + 1 - z_on) + 1) as u8;
            tile.lines.push(Line {
                region: row as u32,
                text: rng.below(strings) as u32,
                z_on,
            });
        }
    }
    sort_strings(&mut tile);
    tile
}
