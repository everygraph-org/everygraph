// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Test maps built from the rules of `docs/spec/egmap.md` alone: a random tile that
//! passes § 4.3 (here), whole maps with their arrays ([`map`]), the same files laid out
//! byte by byte with what the writer refuses to write ([`raw`]), and the fixtures that
//! every reader opens or refuses ([`fixtures`], [`framing`]). The zoom rule of § 3.1 is written here,
//! as a builder must write it.

#![allow(dead_code)]

pub mod fixtures;
pub mod framing;
pub mod map;
pub mod raw;

use everygraph_map::egmap::{Anchor, Label, Node, Region, RegionKind, TILE_PX, Tile, ZoomRule};
use everygraph_oracle::rng::SplitMix64;

/// A value in `[lo, hi)` from 24 random bits of `rng`.
pub fn between(rng: &mut SplitMix64, lo: f32, hi: f32) -> f32 {
    let u = (rng.next_u64() >> 40) as f32 / (1_u64 << 24) as f32;
    lo + (hi - lo) * u
}

pub const RULE: ZoomRule = ZoomRule {
    region_px: 3.0,
    open_px: 12.0,
    node_px: 1.5,
    label_off_px: 600.0,
};

/// `size(r, px)` of § 3.1: the least zoom at which a radius `r` reaches `px` pixels,
/// or 17 when no zoom of a file reaches it.
pub fn size(r: f32, px: f64) -> u8 {
    (0..=16)
        .find(|&z| f64::from(r) * f64::from(TILE_PX) * f64::from(1_u32 << z) >= px)
        .unwrap_or(17)
}

/// `zmin` of § 3.1 for a region under the parent `(radius, zmin)`, `None` under the root.
pub fn region_zmin(r: f32, parent: Option<(f32, u8)>, zmax: u8) -> u8 {
    let after = parent.map_or(0, |(pr, pz)| pz.max(size(pr, RULE.open_px)));
    size(r, RULE.region_px).max(after).min(zmax)
}

/// `zmin` of § 3.1 for a node in the region `(radius, zmin)`.
pub fn node_zmin(r: f32, region: (f32, u8), zmax: u8) -> u8 {
    let open = region.1.max(size(region.0, RULE.open_px));
    size(r, RULE.node_px).max(open).min(zmax)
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

/// Whether a disc meets the closed square of a tile (§ 3.5), written apart from the
/// reader's own test.
pub fn meets(x: f32, y: f32, r: f32, z: u8, tx: u32, ty: u32) -> bool {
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
    dx * dx + dy * dy <= f64::from(r) * f64::from(r)
}

/// Whether a disc covers the closed square of a tile: every corner inside (§ 3.5).
pub fn covers(x: f32, y: f32, r: f32, z: u8, tx: u32, ty: u32) -> bool {
    let (x0, x1, y0, y1) = square(z, tx, ty);
    let far = |c: f64, lo: f64, hi: f64| if c - lo > hi - c { c - lo } else { hi - c };
    let (ex, ey) = (far(f64::from(x), x0, x1), far(f64::from(y), y0, y1));
    ex * ex + ey * ey <= f64::from(r) * f64::from(r)
}

/// Sorts and dedups a tile's strings, and renumbers what refers to them.
pub fn sort_strings(tile: &mut Tile) {
    let mut sorted = tile.strings.clone();
    sorted.sort();
    sorted.dedup();
    let at = |s: &str| sorted.binary_search_by(|t| t.as_str().cmp(s)).unwrap() as u32;
    for v in &mut tile.nodes {
        v.name = at(&tile.strings[v.name as usize]);
    }
    for a in &mut tile.labels {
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
    tile.omitted.regions = rng.below(3);
    tile.omitted.region_nodes = rng.below(1000);
    tile.omitted.nodes = rng.next_u64() >> rng.below(64);
    let w = 1.0 / n as f32;
    let point = |rng: &mut SplitMix64| {
        let x = (tx as f32 + between(rng, 0.0, 1.0)) * w;
        let y = (ty as f32 + between(rng, 0.0, 1.0)) * w;
        (x.min((tx + 1) as f32 * w), y.min((ty + 1) as f32 * w))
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
        tile.regions.push(Region {
            id,
            x,
            y,
            r: w * between(rng, 1e-6, 0.6),
            nodes: 1 + (rng.next_u64() >> 1),
            kind: kinds[rng.below(8) as usize],
            colour: rng.below(5) as u8,
            zmin: rng.below(u64::from(z) + 1) as u8,
        });
    }
    let words = ["", "a", "Ünïcødé", "0x1f", "名前"];
    tile.strings = (0..1 + rng.below(8) as usize)
        .map(|i| words[i % 5].repeat(1 + i))
        .collect();
    let strings = tile.strings.len() as u64;
    let mut nid = 0_u32;
    for _ in 0..nodes {
        nid += 1 + rng.below(10) as u32;
        let (x, y) = point(rng);
        tile.nodes.push(Node {
            id: nid,
            region: 1 + rng.below(5000) as u32,
            x,
            y,
            r: w * between(rng, 1e-7, 0.05),
            name: rng.below(strings) as u32,
            degree: rng.next_u64() >> rng.below(64),
            colour: rng.below(5) as u8,
            zmin: rng.below(u64::from(z) + 1) as u8,
        });
    }
    for e in 0..tile.regions.len() + tile.nodes.len() {
        if rng.below(3) != 0 {
            continue;
        }
        let zmin = tile
            .regions
            .get(e)
            .map_or_else(|| tile.nodes[e - tile.regions.len()].zmin, |g| g.zmin);
        tile.labels.push(Label {
            entity: e as u32,
            text: rng.below(strings) as u32,
            z_on: zmin + rng.below(u64::from(z - zmin) + 1) as u8,
            z_off: z + 1 + rng.below(u64::from(16 - z) + 1) as u8,
            anchor: if rng.below(2) == 0 {
                Anchor::Centre
            } else {
                Anchor::Below
            },
        });
    }
    sort_strings(&mut tile);
    tile
}
