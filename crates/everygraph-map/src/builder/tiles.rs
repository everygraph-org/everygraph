// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tiles (§ 3.5), zoom after zoom in the order of the file.
//!
//! What a zoom holds is a list of pairs: a tile, by its place on the Hilbert curve of the zoom,
//! and an entity in it. The curve is cut into ranges of tiles whose pairs fit the memory. Each
//! range is one walk over the discs, which are in memory; its pairs are sorted by tile, and the
//! tiles are made from them in parallel, a window at a time. No pair is written anywhere.
//!
//! The tiles that a disc meets follow from those of the zoom above: a tile that the disc's edge
//! crosses has parts that it crosses, that it covers, and that it does not meet.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{ByteSink, Memory, MemoryError, NodeArray, index, par, widen};

use super::frame::id;
use super::labels::{Content, Labels};
use super::shown::RULE;
use super::text::cut;
use super::{BuildError, go_on};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::{Disc, NEVER, covers, placed, size};
use crate::egmap::members::MOST;
use crate::egmap::{Line, MAX_DECODED_BYTES, MapWriter, Node, Region, Tile, tile_id};

/// The bytes of a pair, with those that the directory of the tiles grows by when the pair has a
/// tile of its own.
const PAIR: u64 = 8 + 8;
/// The pairs that a range may always have.
const LEAST: u64 = 1 << 12;
/// The buckets that a range of tiles is counted and sorted in.
pub(super) const BUCKETS: usize = 1 << 10;
/// Entities of a block, whose pairs a task finds.
pub(super) const BLOCK: usize = 1 << 14;
/// The parts that the pairs of a range are counted in.
const COUNTS: usize = 64;
/// The most tiles and pairs of a window: tiles that wait for one another.
const TILES: usize = 1 << 12;
const PAIRS: usize = 1 << 14;
/// The most bytes that a window of tiles takes: 384 a pair, which a region with three lines of
/// 24 characters has, or a node with a name of 128 bytes; the head of each tile; and the last
/// tile, which may be of any size.
pub(super) const WINDOW: u64 = widen(384 * PAIRS + 128 * TILES + MAX_DECODED_BYTES);

/// The lists of pairs of a zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    /// The regions that a tile holds.
    Regions,
    /// Those that cover a tile and not the tile above it.
    Covers,
    /// The nodes that a tile holds, by map position.
    Nodes,
}

/// The place of tile `(x, y)` on the Hilbert curve of zoom `z`.
fn place(z: u8, x: u32, y: u32) -> u32 {
    let first = tile_id(z, 0, 0);
    u32::try_from(tile_id(z, x, y) - first).unwrap_or(u32::MAX)
}

/// The place `at` on the curve of zoom `z` as a tile.
fn tile_at(z: u8, at: u32) -> (u32, u32) {
    let tile = crate::egmap::tile_of_id(tile_id(z, 0, 0) + u64::from(at));
    tile.map_or((0, 0), |(_, x, y)| (x, y))
}

/// The tiles that a disc drawn from zoom `zmin` meets at zoom `z`, of those in `range`:
/// `f(place, true)` for one that it covers and whose tile above it did not cover, and
/// `f(place, false)` for one that holds it.
fn meet(disc: Disc, zmin: u8, z: u8, range: &Range<u64>, f: &mut impl FnMut(u32, bool)) {
    let last = (1_u32 << zmin) - 1;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let tile = |v: f64| ((v * f64::from(last + 1)).floor().max(0.0) as u32).min(last);
    // Exact: a radius that is drawn has its bits within the 53 of the sum.
    let side = |c: f32| {
        let (c, r) = (f64::from(c), f64::from(disc.2));
        tile(c - r)..=tile(c + r)
    };
    for x in side(disc.0) {
        for y in side(disc.1) {
            descend(disc, (zmin, x, y), z, range, f);
        }
    }
}

fn descend(
    disc: Disc,
    (at, x, y): (u8, u32, u32),
    z: u8,
    range: &Range<u64>,
    f: &mut impl FnMut(u32, bool),
) {
    let covered = covers(disc, at, x, y);
    if (covered && at < z) || (!covered && !placed(disc, at, x, y)) {
        return;
    }
    let place = place(at, x, y);
    // Its parts at zoom `z` follow one another on the curve.
    let below = 2 * u32::from(z - at);
    let parts = u64::from(place) << below..u64::from(place + 1) << below;
    if parts.end <= range.start || range.end <= parts.start {
        return;
    }
    if at == z {
        f(place, covered);
        return;
    }
    for (dx, dy) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        descend(disc, (at + 1, 2 * x + dx, 2 * y + dy), z, range, f);
    }
}

/// The stage: the labels and what they are chosen from.
pub(super) struct Tiles<'a> {
    pub(super) content: &'a Content<'a>,
    pub(super) labels: &'a Labels,
    pub(super) memory: &'a Memory,
    /// The bytes for the pairs and the directory of the tiles.
    pub(super) room: u64,
}

/// The least and the most bytes for the pairs and the directory of the tiles of `entities`
/// regions and nodes. The least cuts the tiles of a zoom of the graphs of the tests into 8 ranges
/// or fewer, and the most into one.
pub(super) fn room(entities: u64) -> [u64; 2] {
    [8, 32].map(|bytes| entities.saturating_mul(bytes).saturating_add(3 << 20))
}

/// A tile of a range, and where its pairs are in the lists.
struct Found {
    place: u32,
    regions: Range<usize>,
    nodes: Range<usize>,
    /// The region that covers it, when it holds that alone.
    alone: u32,
}

impl Tiles<'_> {
    /// Writes the tiles of every zoom.
    pub(super) fn write<K: ByteSink>(&self, writer: &mut MapWriter<K>) -> Result<(), BuildError> {
        for z in 0..=self.content.shown.deepest {
            self.range(z, 0..1 << (2 * z), writer)?;
        }
        Ok(())
    }

    /// Calls `f` with the place of each tile of `range` that holds an entity of `block`, of
    /// `list`, and the entity.
    fn pairs(
        &self,
        z: u8,
        range: &Range<u64>,
        list: List,
        block: usize,
        f: &mut impl FnMut(u32, u32),
    ) {
        let entities = block * BLOCK..self.entities(list).min((block + 1) * BLOCK);
        let shown = self.content.shown;
        if list != List::Nodes {
            for g in entities {
                let zmin = shown.region[g];
                if zmin <= z {
                    meet(
                        self.content.discs[g],
                        zmin,
                        z,
                        range,
                        &mut |place, covered| {
                            if covered == (list == List::Covers) {
                                f(place, id(g));
                            }
                        },
                    );
                }
            }
            return;
        }
        let (regions, places) = (self.content.regions, self.content.places);
        for (p, home) in regions.homes(entities) {
            if shown.nodes[home] <= z {
                let [x, y] = places.centres[p];
                let disc = (x, y, places.radius[home]);
                meet(disc, shown.nodes[home], z, range, &mut |place, covered| {
                    if !covered {
                        f(place, id(p));
                    }
                });
            }
        }
    }

    /// The most pairs that a range may have now.
    fn most<K: ByteSink>(&self, writer: &MapWriter<K>) -> u64 {
        let left = self.room.saturating_sub(writer.directory_bytes());
        (left / PAIR).max(LEAST)
    }

    fn entities(&self, list: List) -> usize {
        match list {
            List::Nodes => self.content.order.len(),
            _ => self.content.regions.count(),
        }
    }

    /// Writes the tiles of `range` at zoom `z`: at once when their pairs fit the memory, else
    /// part by part.
    fn range<K: ByteSink>(
        &self,
        z: u8,
        range: Range<u64>,
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        // The pairs of each part of the range, all lists together.
        let part = (range.end - range.start).div_ceil(widen(BUCKETS)).max(1);
        let mut counts = [0_u64; BUCKETS];
        for list in [List::Regions, List::Covers, List::Nodes] {
            let blocks = self.entities(list).div_ceil(BLOCK);
            let grain = NonZeroUsize::new(blocks.div_ceil(COUNTS)).unwrap_or(NonZeroUsize::MIN);
            let found = par::map_ranges(blocks, grain, |blocks| {
                let mut counts = [0_u64; BUCKETS];
                for block in blocks {
                    self.pairs(z, &range, list, block, &mut |place, _| {
                        counts[index((u64::from(place) - range.start) / part)] += 1;
                    });
                }
                counts
            });
            for (all, n) in found.iter().flat_map(|c| (0_usize..).zip(c)) {
                counts[all] += n;
            }
        }
        if counts.iter().sum::<u64>() <= self.most(writer) || range.end - range.start == 1 {
            return self.tiles(z, &range, writer);
        }
        let (mut from, mut sum) = (range.start, 0);
        for (n, at) in counts.into_iter().zip((range.start..).step_by(index(part))) {
            let end = (at + part).min(range.end);
            if at >= range.end {
                break;
            }
            let most = self.most(writer);
            if sum + n > most {
                if at > from {
                    self.tiles(z, &(from..at), writer)?;
                }
                (from, sum) = (at, 0);
                if n > most {
                    self.range(z, at..end, writer)?;
                    from = end;
                    continue;
                }
            }
            sum += n;
        }
        if from < range.end {
            self.tiles(z, &(from..range.end), writer)?;
        }
        Ok(())
    }

    /// The pairs of `list` in the tiles of `range`, sorted: the place in the high half, the
    /// entity in the low one.
    fn list(&self, z: u8, range: &Range<u64>, list: List) -> Result<NodeArray<u64>, BuildError> {
        let blocks = self.entities(list).div_ceil(BLOCK);
        let count = |r: Range<usize>| {
            let mut count = 0;
            self.pairs(z, range, list, r.start, &mut |_, _| count += 1);
            count
        };
        let all: usize = par::map_ranges(blocks, NonZeroUsize::MIN, count)
            .into_iter()
            .sum();
        let mut pairs = array(self.memory, "map tile pairs", all, |_| 0_u64)?;
        let part = (range.end - range.start).div_ceil(widen(BUCKETS)).max(1);
        let buckets = NonZeroUsize::new(BUCKETS).unwrap_or(NonZeroUsize::MIN);
        let offsets = par::scatter(
            self.memory,
            "map tile table",
            blocks,
            buckets,
            |block, sink| {
                self.pairs(z, range, list, block, &mut |place, entity| {
                    let bucket = index((u64::from(place) - range.start) / part);
                    sink.push(bucket, u64::from(place) << 32 | u64::from(entity));
                });
                Ok::<_, MemoryError>(())
            },
            [whole_mut(&mut pairs)],
        )?;
        let one = NonZeroUsize::MIN;
        par::for_each_range_mut(
            whole_mut(&mut pairs),
            &offsets,
            one,
            |_, bucket: &mut [u64]| {
                bucket.sort_unstable();
            },
        );
        Ok(pairs)
    }

    /// Writes the tiles of `range`, whose pairs fit the memory.
    fn tiles<K: ByteSink>(
        &self,
        z: u8,
        range: &Range<u64>,
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        let regions = self.list(z, range, List::Regions)?;
        let covers = self.list(z, range, List::Covers)?;
        let nodes = self.list(z, range, List::Nodes)?;
        let (regions, covers, nodes) = (whole(&regions), whole(&covers), whole(&nodes));
        let (mut r, mut c, mut n) = (0, 0, 0);
        let mut window: Vec<Found> = Vec::new();
        let mut held = 0;
        loop {
            let next = [regions.get(r), covers.get(c), nodes.get(n)];
            let next = next.into_iter().flatten().map(|pair| pair >> 32).min();
            if let Some(place) = next {
                let run = |list: &[u64], from: usize| {
                    let same = list[from..].iter().take_while(|&p| p >> 32 == place);
                    from..from + same.count()
                };
                let (of_regions, of_covers, of_nodes) =
                    (run(regions, r), run(covers, c), run(nodes, n));
                (r, c, n) = (of_regions.end, of_covers.end, of_nodes.end);
                // The deepest is the last: a region has a higher id than those around it.
                let alone = covers[of_covers].last().map_or(0, |&p| low(p));
                held += of_regions.len() + of_nodes.len() + 1;
                window.push(Found {
                    place: u32::try_from(place).unwrap_or(u32::MAX),
                    regions: of_regions,
                    nodes: of_nodes,
                    alone,
                });
            }
            if next.is_none() || window.len() == TILES || held >= PAIRS {
                go_on(self.content.stop)?;
                writer.add_tiles(window.len(), |i| self.tile(z, &window[i], regions, nodes))?;
                window.clear();
                held = 0;
            }
            if next.is_none() {
                return Ok(());
            }
        }
    }

    /// The tile of `found`.
    fn tile(
        &self,
        z: u8,
        found: &Found,
        regions: &[u64],
        nodes: &[u64],
    ) -> Result<Tile, BuildError> {
        let content = self.content;
        let (tree, shown) = (content.regions, content.shown);
        let (x, y) = tile_at(z, found.place);
        let (regions, nodes) = (&regions[found.regions.clone()], &nodes[found.nodes.clone()]);
        let home = |p: usize| id(tree.home(p));
        // The regions that cover the tile are around all that it holds.
        let mut cover = match (regions.first(), nodes.first()) {
            (Some(&g), _) => tree.parent[low(g) as usize],
            (None, Some(&p)) => home(low(p) as usize),
            (None, None) => found.alone,
        };
        while cover != 0 {
            let g = cover as usize;
            if shown.region[g] <= z && covers(content.discs[g], z, x, y) {
                break;
            }
            cover = tree.parent[g];
        }
        let mut tile = Tile::new(z, x, y);
        tile.cover = cover;
        let mut held: Vec<u32> = regions.iter().map(|&pair| low(pair)).collect();
        if cover != 0 {
            held.push(cover);
            held.sort_unstable();
        }
        // The texts of the lines, then of the nodes, each with the row that has it.
        let mut texts: Vec<String> = Vec::new();
        for (row, &region) in (0..).zip(&held) {
            let g = region as usize;
            let (disc, label) = (content.discs[g], self.labels.regions[g]);
            tile.regions.push(Region {
                id: region,
                x: disc.0,
                y: disc.1,
                r: disc.2,
                nodes: tree.nodes[g].into(),
                kind: tree.kind[g],
                colour: tree.colour(g),
                depth: tree.depth[g],
                zmin: shown.region[g],
                z_top: Some(label.top).filter(|&z| z < NEVER),
            });
            if z >= size(disc.2, RULE.label_off_px) {
                continue;
            }
            for line in (0..MOST).take_while(|&line| label.lines[line] <= z) {
                texts.extend(content.line(g, line)?);
                tile.lines.push(Line {
                    region: row,
                    text: 0,
                    z_on: label.lines[line],
                });
            }
        }
        for &pair in nodes {
            let p = low(pair) as usize;
            let (region, [x, y]) = (home(p), content.places.centres[p]);
            tile.nodes.push(Node {
                id: content.order[p],
                region,
                x,
                y,
                r: content.places.radius[region as usize],
                name: 0,
                degree: content.degrees.degree(p),
                colour: tree.colour(region as usize),
                zmin: shown.nodes[region as usize],
                z_on: self.labels.node(p),
            });
        }
        tile.nodes.sort_unstable_by_key(|v| v.id);
        for v in &tile.nodes {
            let mut name = String::new();
            (content.name)(v.id, &mut name)?;
            cut(&mut name);
            texts.push(name);
        }
        let mut order: Vec<u32> = (0..id(texts.len())).collect();
        order.sort_unstable_by(|&a, &b| texts[a as usize].cmp(&texts[b as usize]));
        for text in order {
            let own = std::mem::take(&mut texts[text as usize]);
            if tile.strings.last() != Some(&own) {
                tile.strings.push(own);
            }
            let at = id(tile.strings.len() - 1);
            match (text as usize).checked_sub(tile.lines.len()) {
                None => tile.lines[text as usize].text = at,
                Some(v) => tile.nodes[v].name = at,
            }
        }
        Ok(tile)
    }
}

/// The entity of a pair.
fn low(pair: u64) -> u32 {
    everygraph_core::le::u32_at(&pair.to_le_bytes(), 0)
}
