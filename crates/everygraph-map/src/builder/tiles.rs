// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tiles (§ 3.5), zoom after zoom in the order of the file.
//!
//! A tile is in the map when something begins in it, so the work of a zoom follows the entities
//! and not the tiles that a map of that depth might have. First come the tiles in which something
//! may begin: those near each entity and each line that begins at the zoom. Then what each of
//! them holds, a list of pairs: a tile, by its place on the Hilbert curve of the zoom, and an
//! entity in it. The curve is cut into ranges whose tiles and pairs fit the memory. The pairs of a
//! range are one walk over the discs, which are in memory, down the tiles that a disc meets, and
//! only where there are tiles to fill; they are sorted by tile, and the tiles are made from them
//! in parallel, a window at a time. No pair is written anywhere.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{ByteSink, Memory, MemoryError, NodeArray, index, par, widen};

use super::frame::id;
use super::labels::{Content, Labels};
use super::text::cut;
use super::{BuildError, go_on};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::{Disc, covers, near, placed};
use crate::egmap::{Line, MAX_DECODED_BYTES, MapWriter, Node, Region, Tile, tile_id};

/// The least and the most bytes for the tiles and the pairs of a range, for each entity of the
/// map and beside. The least cuts a zoom of the graphs of the tests into 8 ranges or fewer, and
/// the most into one.
const ROOM: [u64; 2] = [2, 16];
const BESIDE: u64 = 1 << 20;
/// The share of these bytes that the tiles may have; the pairs have the rest.
const TILES_SHARE: u64 = 4;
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

/// The lists of a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    /// The tiles in which something begins, once for each thing or less.
    Begins,
    /// The regions that a tile holds, but for its covering region.
    Regions,
    /// The regions that cover a tile.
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

/// Of `tiles`, the places of some tiles of zoom `z` in increasing order, those that a disc
/// meets, which is drawn from zoom `zmin` on: `f(place, true)` for one that it covers, and
/// `f(place, false)` for one that holds it.
fn meet(disc: Disc, zmin: u8, z: u8, tiles: &[u32], f: &mut impl FnMut(u32, bool)) {
    for x in near(disc.0, disc.2, zmin) {
        for y in near(disc.1, disc.2, zmin) {
            descend(disc, (zmin, x, y), z, tiles, f);
        }
    }
}

fn descend(
    disc: Disc,
    (at, x, y): (u8, u32, u32),
    z: u8,
    tiles: &[u32],
    f: &mut impl FnMut(u32, bool),
) {
    // Its parts at zoom `z` follow one another on the curve.
    let below = 2 * u32::from(z - at);
    let place = u64::from(place(at, x, y));
    let from = |place: u64| tiles.partition_point(|&t| u64::from(t) < place << below);
    let first = from(place);
    if tiles
        .get(first)
        .is_none_or(|&t| u64::from(t) >> below != place)
    {
        return;
    }
    let tiles = &tiles[first..from(place + 1)];
    if covers(disc, at, x, y) {
        tiles.iter().for_each(|&t| f(t, true));
    } else if placed(disc, at, x, y) {
        if at == z {
            f(tiles[0], false);
            return;
        }
        for (dx, dy) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            descend(disc, (at + 1, 2 * x + dx, 2 * y + dy), z, tiles, f);
        }
    }
}

/// The stage: the labels and what they are chosen from.
pub(super) struct Tiles<'a> {
    pub(super) content: &'a Content<'a>,
    pub(super) labels: &'a Labels,
    pub(super) memory: &'a Memory,
    /// The bytes for the tiles and the pairs of a range.
    pub(super) room: u64,
}

/// The least and the most bytes for a range of the tiles of `entities` regions and nodes.
pub(super) fn room(entities: u64) -> [u64; 2] {
    ROOM.map(|bytes| entities.saturating_mul(bytes).saturating_add(BESIDE))
}

/// Tiles that follow each other, by their places on the curve of their zoom, in the parts that
/// they are counted and sorted in.
#[derive(Clone, Debug)]
struct Parts {
    range: Range<u64>,
    /// The tiles of a part.
    part: u64,
}

impl Parts {
    fn new(range: Range<u64>) -> Self {
        let part = (range.end - range.start).div_ceil(widen(BUCKETS)).max(1);
        Self { range, part }
    }

    fn of(&self, place: u32) -> usize {
        index((u64::from(place) - self.range.start) / self.part)
    }

    /// The ranges in which `counts`, one for each part, add up to `most` or less, or that are
    /// one part; each with its sum.
    fn cut(&self, counts: &[u64; BUCKETS], most: u64) -> Vec<(Range<u64>, u64)> {
        let mut cut: Vec<(Range<u64>, u64)> = Vec::new();
        let starts = self.range.clone().step_by(index(self.part));
        for (&n, start) in counts.iter().zip(starts) {
            let end = (start + self.part).min(self.range.end);
            match cut.last_mut() {
                Some((range, sum)) if *sum + n <= most => {
                    range.end = end;
                    *sum += n;
                }
                _ => cut.push((start..end, n)),
            }
        }
        cut
    }
}

/// A tile of a range, and where its pairs are in the lists.
struct Found {
    place: u32,
    regions: Range<usize>,
    nodes: Range<usize>,
    /// The deepest region that covers it, or 0.
    cover: u32,
}

impl Tiles<'_> {
    /// Writes the tiles of every zoom.
    pub(super) fn write<K: ByteSink>(&self, writer: &mut MapWriter<K>) -> Result<(), BuildError> {
        // The one of zoom 0 is in every map.
        self.tiles(0, 0..1, &[0], writer)?;
        for z in 1..=self.content.shown.deepest {
            self.range(z, 0..1 << (2 * z), writer)?;
        }
        Ok(())
    }

    /// Calls `f` with the place of each tile of `list` that an entity of `block` is in, and the
    /// entity: those of `tiles`, places in increasing order, or for [`List::Begins`] all.
    fn pairs(&self, z: u8, tiles: &[u32], list: List, block: usize, f: &mut impl FnMut(u32, u32)) {
        let (content, shown) = (self.content, self.content.shown);
        let (regions, places) = (content.regions, content.places);
        let all = |entities: usize| block * BLOCK..entities.min((block + 1) * BLOCK);
        let node = |(p, home): (usize, usize)| {
            let [x, y] = places.centres[p];
            ((x, y, places.radius[home]), shown.nodes[home], p)
        };
        match list {
            List::Begins => {
                let mut last = None;
                let mut add = |disc: Disc, held: &dyn Fn(u32, u32) -> bool| {
                    for x in near(disc.0, disc.2, z) {
                        for y in near(disc.1, disc.2, z).filter(|&y| held(x, y)) {
                            // Nodes near each other begin in one tile.
                            let place = place(z, x, y);
                            if last.replace(place) != Some(place) {
                                f(place, 0);
                            }
                        }
                    }
                };
                for g in all(regions.count()) {
                    let mut lines = self.labels.regions[g].lines().iter();
                    if shown.region[g] == z || lines.any(|&q| Line::begins(q) == z) {
                        let disc = content.discs[g];
                        add(disc, &|x, y| covers(disc, z, x, y) || placed(disc, z, x, y));
                    }
                }
                let nodes = regions.homes(all(content.order.len()));
                for (disc, zmin, _) in nodes.map(node) {
                    if zmin == z {
                        add(disc, &|x, y| placed(disc, z, x, y));
                    }
                }
            }
            List::Regions | List::Covers => {
                for g in all(regions.count()).filter(|&g| shown.region[g] <= z) {
                    let mut add = |place, covered| {
                        if covered == (list == List::Covers) {
                            f(place, id(g));
                        }
                    };
                    meet(content.discs[g], shown.region[g], z, tiles, &mut add);
                }
            }
            List::Nodes => {
                let nodes = regions.homes(all(content.order.len()));
                for (disc, zmin, p) in nodes.map(node).filter(|&(_, zmin, _)| zmin <= z) {
                    let mut add = |place, covered: bool| {
                        if !covered {
                            f(place, id(p));
                        }
                    };
                    meet(disc, zmin, z, tiles, &mut add);
                }
            }
        }
    }

    /// The blocks of the entities of `list`.
    fn blocks(&self, list: List) -> usize {
        let (regions, nodes) = (self.content.regions.count(), self.content.order.len());
        let entities = match list {
            List::Begins => regions.max(nodes),
            List::Regions | List::Covers => regions,
            List::Nodes => nodes,
        };
        entities.div_ceil(BLOCK)
    }

    /// How many pairs of `lists` each part of `parts` has.
    fn count(&self, z: u8, parts: &Parts, tiles: &[u32], lists: &[List]) -> [u64; BUCKETS] {
        let mut counts = [0_u64; BUCKETS];
        for &list in lists {
            let blocks = self.blocks(list);
            let grain = NonZeroUsize::new(blocks.div_ceil(COUNTS)).unwrap_or(NonZeroUsize::MIN);
            let found = par::map_ranges(blocks, grain, |blocks| {
                let mut counts = [0_u64; BUCKETS];
                for block in blocks {
                    self.pairs(z, tiles, list, block, &mut |place, _| {
                        if parts.range.contains(&place.into()) {
                            counts[parts.of(place)] += 1;
                        }
                    });
                }
                counts
            });
            for (all, n) in found.iter().flat_map(|c| (0_usize..).zip(c)) {
                counts[all] += n;
            }
        }
        counts
    }

    /// Writes the tiles of `range` at zoom `z`, part by part when they do not fit the memory.
    fn range<K: ByteSink>(
        &self,
        z: u8,
        range: Range<u64>,
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        go_on(self.content.stop)?;
        let parts = Parts::new(range);
        let counts = self.count(z, &parts, &[], &[List::Begins]);
        let most = self.room / TILES_SHARE / widen(size_of::<u32>());
        for (range, begin) in parts.cut(&counts, most) {
            if begin > most && range.end - range.start > 1 {
                self.range(z, range, writer)?;
            } else if begin > 0 {
                let mut tiles = self.list(z, &range, &[], List::Begins, |place, _| place)?;
                let tiles = distinct(whole_mut(&mut tiles));
                self.fill(z, range, tiles, writer)?;
            }
        }
        Ok(())
    }

    /// Writes those of `tiles` that are in `range`, part by part when their pairs do not fit the
    /// memory.
    fn fill<K: ByteSink>(
        &self,
        z: u8,
        range: Range<u64>,
        tiles: &[u32],
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        let parts = Parts::new(range);
        let lists = [List::Regions, List::Covers, List::Nodes];
        let counts = self.count(z, &parts, tiles, &lists);
        let most = (self.room - self.room / TILES_SHARE) / widen(size_of::<u64>());
        for (range, pairs) in parts.cut(&counts, most) {
            let at = |place: u64| tiles.partition_point(|&t| u64::from(t) < place);
            let own = &tiles[at(range.start)..at(range.end)];
            if own.len() > 1 && pairs > most {
                self.fill(z, range, own, writer)?;
            } else if !own.is_empty() {
                self.tiles(z, range, own, writer)?;
            }
        }
        Ok(())
    }

    /// The pairs of `list` in the tiles `tiles` of `range`, each as `value` gives it, sorted.
    fn list<T: Copy + Default + Ord + Send + Sync>(
        &self,
        z: u8,
        range: &Range<u64>,
        tiles: &[u32],
        list: List,
        value: impl Fn(u32, u32) -> T + Sync,
    ) -> Result<NodeArray<T>, BuildError> {
        let blocks = self.blocks(list);
        let parts = Parts::new(range.clone());
        let pairs = |block, f: &mut dyn FnMut(u32, u32)| {
            self.pairs(z, tiles, list, block, &mut |place, entity| {
                if range.contains(&place.into()) {
                    f(place, entity);
                }
            });
        };
        let count = |r: Range<usize>| {
            let mut count = 0;
            pairs(r.start, &mut |_, _| count += 1);
            count
        };
        let all: usize = par::map_ranges(blocks, NonZeroUsize::MIN, count)
            .into_iter()
            .sum();
        let mut values = array(self.memory, "map tile pairs", all, |_| T::default())?;
        let buckets = NonZeroUsize::new(BUCKETS).unwrap_or(NonZeroUsize::MIN);
        let offsets = par::scatter(
            self.memory,
            "map tile table",
            blocks,
            buckets,
            |block, sink| {
                pairs(block, &mut |place, entity| {
                    sink.push(parts.of(place), value(place, entity));
                });
                Ok::<_, MemoryError>(())
            },
            [whole_mut(&mut values)],
        )?;
        let one = NonZeroUsize::MIN;
        let sort = |_, bucket: &mut [T]| bucket.sort_unstable();
        par::for_each_range_mut(whole_mut(&mut values), &offsets, one, sort);
        Ok(values)
    }

    /// Writes the tiles `tiles`, all of them in `range`, whose pairs fit the memory.
    fn tiles<K: ByteSink>(
        &self,
        z: u8,
        range: Range<u64>,
        tiles: &[u32],
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        let list = |list| {
            self.list(z, &range, tiles, list, |place, entity| {
                u64::from(place) << 32 | u64::from(entity)
            })
        };
        let (regions, covers) = (list(List::Regions)?, list(List::Covers)?);
        let nodes = list(List::Nodes)?;
        let (regions, covers, nodes) = (whole(&regions), whole(&covers), whole(&nodes));
        let (mut r, mut c, mut n) = (0, 0, 0);
        let mut window: Vec<Found> = Vec::new();
        let mut held = 0;
        for (i, &place) in tiles.iter().enumerate() {
            let run = |list: &[u64], from: usize| {
                let same = list[from..].iter();
                let same = same.take_while(|&p| p >> 32 == u64::from(place));
                from..from + same.count()
            };
            let (of_regions, of_covers, of_nodes) =
                (run(regions, r), run(covers, c), run(nodes, n));
            (r, c, n) = (of_regions.end, of_covers.end, of_nodes.end);
            held += of_regions.len() + of_nodes.len() + 1;
            window.push(Found {
                place,
                regions: of_regions,
                nodes: of_nodes,
                // The last: a region has a higher id than those around it.
                cover: covers[of_covers].last().map_or(0, |&p| low(p)),
            });
            if i + 1 == tiles.len() || window.len() == TILES || held >= PAIRS {
                go_on(self.content.stop)?;
                writer.add_tiles(window.len(), |i| self.tile(z, &window[i], regions, nodes))?;
                window.clear();
                held = 0;
            }
        }
        Ok(())
    }

    /// The tile of `found`; `None` when nothing begins in it: a line of a region begins in the
    /// tiles that the region covers but for those that a deeper one covers.
    fn tile(
        &self,
        z: u8,
        found: &Found,
        regions: &[u64],
        nodes: &[u64],
    ) -> Result<Option<Tile>, BuildError> {
        let content = self.content;
        let (tree, shown) = (content.regions, content.shown);
        let (x, y) = tile_at(z, found.place);
        let (regions, nodes) = (&regions[found.regions.clone()], &nodes[found.nodes.clone()]);
        let mut tile = Tile::new(z, x, y);
        tile.cover = found.cover;
        let mut held: Vec<u32> = regions.iter().map(|&pair| low(pair)).collect();
        if tile.cover != 0 {
            held.push(tile.cover);
            held.sort_unstable();
        }
        // The texts of the lines, then of the nodes, each with the row that has it.
        let mut texts: Vec<String> = Vec::new();
        for (row, &region) in (0..).zip(&held) {
            let g = region as usize;
            let label = self.labels.regions[g];
            let on = label.lines().iter().copied();
            let on = on.take_while(|&q| q <= 4 * z + 1);
            let ends = label.off().is_some_and(|off| off + 2 <= 4 * z);
            for (line, z_on) in on.filter(|_| !ends).enumerate() {
                texts.extend(content.line(g, line)?);
                tile.lines.push(Line {
                    region: row,
                    text: 0,
                    z_on,
                });
            }
            tile.regions.push(Region {
                z_top: label.top(),
                z_off: label.off(),
                ..content.record(g)
            });
        }
        for &pair in nodes {
            let p = low(pair) as usize;
            let (region, [x, y]) = (id(tree.home(p)), content.places.centres[p]);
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
                z_below: if content.main_node(region as usize) == Some(p) {
                    self.labels.below(region as usize)
                } else {
                    self.labels.node(p)
                },
            });
        }
        let begins = tile.regions.iter().any(|g| g.zmin == z)
            || tile.nodes.iter().any(|v| v.zmin == z)
            || tile.lines.iter().any(|l| Line::begins(l.z_on) == z);
        if z > 0 && !begins {
            return Ok(None);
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
        Ok(Some(tile))
    }
}

/// The values of `sorted`, each once, moved to its start.
fn distinct(sorted: &mut [u32]) -> &[u32] {
    let mut len = 0;
    for i in 0..sorted.len() {
        if len == 0 || sorted[len - 1] != sorted[i] {
            sorted[len] = sorted[i];
            len += 1;
        }
    }
    &sorted[..len]
}

/// The entity of a pair.
fn low(pair: u64) -> u32 {
    everygraph_core::le::u32_at(&pair.to_le_bytes(), 0)
}
