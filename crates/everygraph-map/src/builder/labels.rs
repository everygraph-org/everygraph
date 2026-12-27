// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels at each quarter of a zoom (§ 3.4): which lines each region has, and which nodes
//! have their name.
//!
//! The rule is a greedy one over an order of all entities, quarter after quarter: the regions, the
//! main nodes, the other nodes. The regions are few and go one by one. The nodes go in waves: the
//! threads drop those whose box overlaps one that is there, and what is left goes one by one. So
//! the labels are those of one thread.
//!
//! Two names that overlap at one quarter do so until one at which they are apart, and from then
//! on they do not; and so do a name and a disc. So a node whose name meets others is looked at
//! again only when all these are apart from it. What the discs of all nodes forbid is found once,
//! before the first quarter: from which one a name covers none.
//!
//! The boxes that are on are found by the point that they hang on, in a table of cells that a
//! hash of the cell's place finds. An entity is in one cell: a search visits every cell in which
//! the point of an overlapping box may be. The point of a name does not move with the zoom, so
//! the table of the names serves the four quarters of one.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};

use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, index, par, widen};

use super::frame::{Places, Regions, id};
use super::links::Degrees;
use super::runs::locked;
use super::shown::{RULE, Shown};
use super::text::{PARTS, count, cut, short, width};
use super::{BuildError, Name, Stop, go_on};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::{Disc, LAST_QUARTER, NEVER, pixels};
use crate::egmap::members::{MOST, NONE};
use crate::egmap::{CLOSER, Region, RegionKind};

/// The height of a line, the space above a label at the top of a disc, and the least radius of
/// a region that has one there, in pixels.
const LINE: f64 = 14.0;
const ABOVE: f64 = 6.0;
const TOP: f64 = 60.0;
/// The largest radius of a node on the screen, in pixels.
const DISC: f64 = 14.0;
/// Nodes that a wave looks at, and those of a task.
const WAVE: usize = 1 << 16;
const TASK: NonZeroUsize = NonZeroUsize::new(1 << 10).expect("not zero");
/// Nodes of a block whose order is found together, and the classes of the degrees of one depth.
pub(super) const BLOCK: usize = 1 << 16;
pub(super) const CLASSES: usize = u64::BITS as usize + 1;
/// No entity follows in a cell.
const END: u32 = u32::MAX;
/// The quarter of what is never on.
const OFF: u8 = u8::MAX;
/// Of a node whose name is not on, more than the next quarter at which it may be.
const WAITS: u8 = 128;
/// More than the rounding of a place in the largest map, in pixels.
const ROUNDING: f64 = 1.0 / 1024.0;

/// The label of a region.
#[derive(Clone, Copy, Debug)]
pub(super) struct Label {
    /// The first quarter of each line, from the top; [`OFF`] for one that is never on.
    lines: [u8; MOST],
    /// The first quarter at which it stands at the top of its disc.
    top: u8,
}

impl Label {
    /// The first quarter of each line that is ever on, from the top.
    pub(super) fn lines(&self) -> &[u8] {
        let len = self.lines.iter().take_while(|&&q| q < OFF).count();
        &self.lines[..len]
    }

    /// The first quarter at which it stands at the top of its disc, if there is one.
    pub(super) fn top(&self) -> Option<u8> {
        Some(self.top).filter(|&q| q < OFF)
    }
}

/// The labels of a map.
pub(super) struct Labels {
    pub(super) regions: NodeArray<Label>,
    /// The first quarter of the name of each node, by map position; [`WAITS`] or more for one
    /// that is not on.
    nodes: NodeArray<AtomicU8>,
}

impl Labels {
    /// The first quarter at which the name of the node at map position `p` is on the map.
    pub(super) fn node(&self, p: usize) -> Option<u8> {
        Some(self.nodes[p].load(Relaxed)).filter(|&q| q < WAITS)
    }
}

/// What the labels are chosen from.
pub(super) struct Content<'a> {
    pub(super) regions: &'a Regions,
    pub(super) discs: &'a NodeArray<Disc>,
    pub(super) places: &'a Places,
    pub(super) shown: &'a Shown,
    /// The node at each map position.
    pub(super) order: &'a NodeArray<u32>,
    pub(super) degrees: &'a Degrees,
    /// The map positions of the main members of each region.
    pub(super) main: &'a NodeArray<[u32; MOST]>,
    pub(super) name: &'a Name<'a>,
    pub(super) stop: &'a Stop<'a>,
}

impl Content<'_> {
    /// The text of line `line` of the label of region `g`, `None` when it has not so many.
    pub(super) fn line(&self, g: usize, line: usize) -> Result<Option<String>, BuildError> {
        let main = self.main[g];
        if main[0] == NONE {
            return Ok((line == 0).then(|| self.key(g)));
        }
        if main[line] == NONE {
            return Ok(None);
        }
        let mut name = String::new();
        (self.name)(self.order[main[line] as usize], &mut name)?;
        Ok(Some(short(&name)))
    }

    /// The main node of region `g`: the first of its main members, if it holds nodes itself.
    pub(super) fn main_node(&self, g: usize) -> Option<usize> {
        let main = Some(self.main[g][0]).filter(|&p| p != NONE);
        main.filter(|_| self.regions.children(g).is_empty())
            .map(|p| p as usize)
    }

    /// The record of region `g`, which is drawn, but for its label.
    pub(super) fn record(&self, g: usize) -> Region {
        let (tree, (x, y, r)) = (self.regions, self.discs[g]);
        Region {
            id: id(g),
            x,
            y,
            r,
            nodes: tree.nodes[g].into(),
            kind: tree.kind[g],
            colour: tree.colour(g),
            depth: tree.depth[g],
            zmin: self.shown.region[g],
            z_nodes: Some(self.shown.nodes[g]).filter(|&z| z < NEVER),
            z_top: None,
        }
    }

    /// The first quarter at which the label of the region of `record` is off.
    pub(super) fn end(&self, record: &Region) -> u8 {
        record.end(&RULE, self.regions.nodes[0].into())
    }

    /// The key of region `g`: its rank among its siblings, or how many regions it stands for.
    fn key(&self, g: usize) -> String {
        match self.regions.kind[g] {
            RegionKind::Aggregate | RegionKind::Other => format!("+{}", self.regions.merged[g]),
            _ => format!("#{}", self.regions.rank(g)),
        }
    }
}

/// Left, right, top and bottom, in pixels of the whole map.
type Rect = [f64; 4];

fn overlap(a: Rect, b: Rect) -> bool {
    a[0] < b[1] && b[0] < a[1] && a[2] < b[3] && b[2] < a[3]
}

/// Where the name of a node stands on the map.
#[derive(Clone, Copy)]
struct Spot {
    /// The point that its box hangs on, in units of the map's width.
    x: f64,
    y: f64,
    /// Half its width, and how much of its height is above the point, in pixels.
    half: f64,
    up: f64,
}

impl Spot {
    /// Its box at quarter `q`.
    fn at(&self, q: u8) -> Rect {
        let [x, y] = [self.x, self.y].map(|d| pixels(d, q));
        [
            x - self.half,
            x + self.half,
            y - self.up,
            y - self.up + LINE,
        ]
    }
}

/// The centre and the radius of a node.
type Node = [f64; 3];

/// The square around the disc of a node at quarter `q`.
fn around([x, y, r]: Node, q: u8) -> Rect {
    let [x, y, r] = [x, y, r].map(|d| pixels(d, q));
    let r = r.min(DISC);
    [x - r, x + r, y - r, y + r]
}

/// Whether `rect` is over a part of the disc of a node at quarter `q`.
fn hides(rect: Rect, [x, y, r]: Node, q: u8) -> bool {
    let [x, y, r] = [x, y, r].map(|d| pixels(d, q));
    let gap = |v: f64, from: f64, to: f64| (from - v).max(v - to).max(0.0);
    let (dx, dy) = (gap(x, rect[0], rect[1]), gap(y, rect[2], rect[3]));
    let r = r.min(DISC);
    dx * dx + dy * dy < r * r
}

/// The first quarter from `q` on at which `clash` is false. What is on the map comes apart as
/// one zooms in, and stays so.
fn apart(q: u8, clash: impl Fn(u8) -> bool) -> u8 {
    let apart = (q..=LAST_QUARTER).find(|&q| !clash(q));
    apart.unwrap_or(LAST_QUARTER + 1)
}

/// Entities by the cell of the point that what they show hangs on.
struct Cells {
    /// The first entity of the cells of each slot, in the first `slots`.
    first: NodeArray<AtomicU32>,
    slots: usize,
    /// The next entity in the cell of each.
    next: NodeArray<AtomicU32>,
    /// How far what an entity shows is from its point, at most: to each side, up and down.
    reach: [f64; 3],
    /// A length in the pixels of the cells, for one in those of this quarter.
    scale: f64,
}

impl Cells {
    fn new(memory: &Memory, entities: usize, reach: [f64; 3]) -> Result<Self, BuildError> {
        let len = Self::len(entities);
        Ok(Self {
            first: array(memory, "map labels", len, |_| AtomicU32::new(END))?,
            slots: len,
            next: array(memory, "map labels", entities, |_| AtomicU32::new(END))?,
            reach: reach.map(|far| far.max(1.0) + ROUNDING),
            scale: 1.0,
        })
    }

    /// The cells of a table for `entities` entities, of which few have a label.
    fn len(entities: usize) -> usize {
        (entities / 4).max(64).next_power_of_two()
    }

    /// Takes all out, for `entities` more.
    fn clear(&mut self, entities: usize) {
        self.slots = Self::len(entities);
        let slots = &mut whole_mut(&mut self.first)[..self.slots];
        par::for_each_chunk_mut(slots, TASK, |_, chunk| {
            chunk.iter_mut().for_each(|c| *c.get_mut() = END);
        });
    }

    /// The cell of a point: as wide and as high as what an entity shows at most.
    fn cell(&self, x: f64, y: f64) -> (i64, i64) {
        #[allow(clippy::cast_possible_truncation)]
        let of = |v: f64, size: f64| (v * self.scale / size).floor() as i64;
        let [side, up, down] = self.reach;
        (of(x, 2.0 * side), of(y, up + down))
    }

    fn slot(&self, (x, y): (i64, i64)) -> usize {
        let mixed = (x.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64.cast_signed()) ^ y)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93_u64.cast_signed())
            .cast_unsigned();
        index(mixed >> 32) & (self.slots - 1)
    }

    /// Adds `entity`, whose point is `(x, y)`. Threads may add at once.
    fn add(&self, entity: usize, (x, y): (f64, f64)) {
        let slot = self.slot(self.cell(x, y));
        let before = self.first[slot].swap(id(entity), Relaxed);
        self.next[entity].store(before, Relaxed);
    }

    /// Takes `entity` out, whose point was `(x, y)`.
    fn take(&self, entity: usize, (x, y): (f64, f64)) {
        let slot = self.slot(self.cell(x, y));
        let after = self.next[entity].load(Relaxed);
        let mut at = &self.first[slot];
        while at.load(Relaxed) != id(entity) {
            if at.load(Relaxed) == END {
                return;
            }
            at = &self.next[at.load(Relaxed) as usize];
        }
        at.store(after, Relaxed);
    }

    /// Whether `found` is true for one of the entities that may show something in `rect`.
    fn any(&self, rect: Rect, mut found: impl FnMut(usize) -> bool) -> bool {
        let [side, up, down] = self.reach;
        let (left, top) = self.cell(rect[0] - side, rect[2] - down);
        let (right, bottom) = self.cell(rect[1] + side, rect[3] + up);
        for x in left..=right {
            for y in top..=bottom {
                let mut at = self.first[self.slot((x, y))].load(Relaxed);
                while at != END {
                    if found(at as usize) {
                        return true;
                    }
                    at = self.next[at as usize].load(Relaxed);
                }
            }
        }
        false
    }
}

/// The bytes that do not follow from one node or one region of a map of `nodes` nodes and
/// `regions` regions: the slots of the tables, and a wave, with the boxes of its nodes, their
/// table, and its entities, twice.
pub(super) fn room(nodes: usize, regions: usize) -> u64 {
    let slots = Cells::len(nodes) + 2 * Cells::len(regions);
    let [wave, all] = [nodes, nodes.max(regions)].map(|len| len.min(WAVE));
    let of_wave = wave * (size_of::<Rect>() + 4) + 4 * Cells::len(wave);
    widen(4 * slots + of_wave) + entity_bytes(all)
}

fn entity_bytes(entities: usize) -> u64 {
    widen(2 * size_of::<u32>() * entities.min(WAVE))
}

/// The nodes of a wave whose boxes overlap none of those before the wave.
struct Wave {
    boxes: NodeArray<Rect>,
    /// The places in it of those that have their name.
    cells: Cells,
}

/// The lines that a region may have.
#[derive(Clone, Copy, Debug, Default)]
struct Lines {
    /// Their widths, as [`width`] gives them, and that of the count.
    widths: [u16; MOST],
    count: u16,
    /// How many there are.
    len: u8,
    /// The first quarter at which the label is off.
    end: u8,
}

/// The state of the choice at one quarter.
struct Choice<'a> {
    content: &'a Content<'a>,
    lines: NodeArray<Lines>,
    /// The width of the name of each node, by map position.
    names: NodeArray<u16>,
    labels: Labels,
    /// The labels of regions that are on.
    of_regions: Cells,
    /// The names that are on, but for those of the main nodes.
    of_nodes: Cells,
    /// The main nodes that are drawn, by their regions, whether their names are on or not.
    of_mains: Cells,
    q: u8,
    /// The last quarter at which a line may come on: the tiles have none that comes later.
    last: u8,
}

/// The half of a width in pixels.
fn half(width: u16) -> f64 {
    f64::from(width) / f64::from(2 * PARTS)
}

/// The point that the box of the label of a region hangs on.
fn point(rect: Rect) -> (f64, f64) {
    (f64::midpoint(rect[0], rect[1]), rect[2])
}

impl Choice<'_> {
    /// The box of `lines` lines of region `g` and its count, at the top or the centre of its
    /// disc, if it fits there.
    fn boxed(&self, g: usize, lines: usize, top: bool) -> Option<Rect> {
        let own = &self.lines[g];
        let widest = own.widths[..lines].iter().fold(own.count, |w, &l| w.max(l));
        let (half, high) = (half(widest), LINE * f64::from(id(lines + 1)));
        let (x, y, r) = self.content.discs[g];
        let (y, r) = (f64::from(y), f64::from(r));
        let [x, radius] = [x.into(), r].map(|d| pixels(d, self.q));
        let (fits, y0) = if top {
            (half <= 0.625 * radius, pixels(y - r, self.q) + ABOVE)
        } else {
            let fits = half * half + high * high / 4.0 <= radius * radius;
            (fits, pixels(y, self.q) - high / 2.0)
        };
        fits.then_some([x - half, x + half, y0, y0 + high])
    }

    /// The box of the label of region `g`, if one is on.
    fn region(&self, g: usize) -> Option<Rect> {
        let label = &self.labels.regions[g];
        let lines = label.lines().len();
        let on = lines > 0 && self.q < self.lines[g].end;
        on.then(|| self.boxed(g, lines, label.top().is_some()))
            .flatten()
    }

    /// The node at map position `p`, whose region is `leaf`.
    fn node(&self, p: usize, leaf: usize) -> Node {
        let places = self.content.places;
        let [x, y] = places.centres[p].map(f64::from);
        [x, y, places.radius[leaf].into()]
    }

    /// The name of the node at map position `p`, which is no main one: below its disc.
    fn name(&self, p: usize) -> Spot {
        let [x, y, r] = self.node(p, self.content.regions.home(p));
        Spot {
            x,
            y: y + r,
            half: half(self.names[p]),
            up: 0.0,
        }
    }

    /// The name of the main node of region `g`, at map position `p`: on the middle of its disc.
    fn main_name(&self, p: usize, g: usize) -> Spot {
        let [x, y, _] = self.node(p, g);
        Spot {
            x,
            y,
            half: half(self.names[p]),
            up: LINE / 2.0,
        }
    }

    /// The main node of region `g` when its name is on, or is not.
    fn main_node(&self, g: usize, on: bool) -> Option<usize> {
        let main = self.content.main_node(g);
        main.filter(|&p| self.labels.node(p).is_some() == on)
    }

    /// Whether the name of the node at map position `p`, which is on, is in `rect`.
    fn name_in(&self, p: usize, rect: Rect) -> bool {
        // Its height on the map takes longer to find.
        let (x, half) = (self.content.places.centres[p][0], half(self.names[p]));
        let x = pixels(x.into(), self.q);
        x - half < rect[1] && rect[0] < x + half && overlap(rect, self.name(p).at(self.q))
    }

    /// Whether `rect`, a box of region `own`, overlaps no other.
    fn free(&self, rect: Rect, own: usize) -> bool {
        let region = |g| g != own && self.region(g).is_some_and(|other| overlap(rect, other));
        let main = |g| {
            let main = self.main_node(g, true);
            main.is_some_and(|p| overlap(rect, self.main_name(p, g).at(self.q)))
        };
        !self.of_regions.any(rect, region)
            && !self.of_nodes.any(rect, |p| self.name_in(p, rect))
            && !self.of_mains.any(rect, main)
    }

    /// The first quarter from this one on at which a name with the box `rect` may overlap no
    /// label of a region and no name but those of main nodes: this one, when it does not now.
    fn name_from(&self, name: Spot) -> u8 {
        let (rect, mut from) = (name.at(self.q), self.q);
        self.of_nodes.any(rect, |other| {
            if self.name_in(other, rect) {
                let other = self.name(other);
                from = apart(from, |q| overlap(name.at(q), other.at(q)));
            }
            false
        });
        let region = |g| self.region(g).is_some_and(|other| overlap(rect, other));
        from + u8::from(from == self.q && self.of_regions.any(rect, region))
    }

    /// The first quarter from this one on at which the node at map position `p`, which is no main
    /// one, may have its name: not before the main node of its region, nor under the name of any.
    fn free_from(&self, p: usize) -> u8 {
        let leaf = self.content.regions.home(p);
        if let Some(main) = self.main_node(leaf, false) {
            let from = self.labels.nodes[main].load(Relaxed) - WAITS;
            return from.max(self.q + 1);
        }
        let (name, node) = (self.name(p), self.node(p, leaf));
        let mut from = self.name_from(name);
        for rect in [name.at(self.q), around(node, self.q)] {
            self.of_mains.any(rect, |g| {
                if let Some(main) = self.main_node(g, true) {
                    let main = self.main_name(main, g);
                    from = apart(from, |q| {
                        let main = main.at(q);
                        overlap(name.at(q), main) || hides(main, node, q)
                    });
                }
                false
            });
        }
        from
    }

    /// Whether the names of the main nodes of regions `g` and `h` would overlap at quarter `q`, or
    /// one of them would cover the other node.
    fn clash(&self, [(p, g), (o, h)]: [(usize, usize); 2], q: u8) -> bool {
        let [one, two] = [(p, g), (o, h)].map(|(p, g)| self.main_name(p, g).at(q));
        overlap(one, two) || hides(one, self.node(o, h), q) || hides(two, self.node(p, g), q)
    }

    /// Whether `found` is true for the main node of a region, whose name is on and meets that of
    /// the main node of another one, `g`, at map position `p`.
    fn meets_main(&self, p: usize, g: usize, mut found: impl FnMut(usize, usize) -> bool) -> bool {
        let (own, disc) = (
            self.main_name(p, g).at(self.q),
            around(self.node(p, g), self.q),
        );
        let rect = [
            own[0].min(disc[0]),
            own[1].max(disc[1]),
            own[2].min(disc[2]),
            own[3].max(disc[3]),
        ];
        self.of_mains.any(rect, |h| {
            let main = self.main_node(h, true).filter(|_| h != g);
            main.is_some_and(|o| self.clash([(p, g), (o, h)], self.q) && found(o, h))
        })
    }

    /// The first quarter from this one on at which the main node of region `g`, at map position
    /// `p`, may have its name. That it covers no node that has one is in its state
    /// ([`bar`](Self::bar)).
    fn main_from(&self, p: usize, g: usize) -> u8 {
        let mut from = self.name_from(self.main_name(p, g));
        self.meets_main(p, g, |o, h| {
            from = apart(from, |q| self.clash([(p, g), (o, h)], q));
            false
        });
        from
    }

    /// The node at map position `p` has its name: no main node gets one that covers it, from
    /// quarter `first` on.
    fn bar(&self, p: usize, first: u8) {
        let node = self.node(p, self.content.regions.home(p));
        self.of_mains.any(around(node, self.q), |g| {
            if let Some(main) = self.main_node(g, false) {
                let (name, state) = (self.main_name(main, g), &self.labels.nodes[main]);
                let from = (state.load(Relaxed) - WAITS).max(first);
                let from = apart(from, |q| hides(name.at(q), node, q));
                state.fetch_max(WAITS + from, Relaxed);
            }
            false
        });
    }

    /// Sets for each node that is no main one the first quarter at which its name would cover no
    /// other node, now or later.
    fn ban(&mut self) {
        let content = self.content;
        let (regions, shown) = (content.regions, content.shown);
        let names = std::mem::replace(&mut self.of_nodes.reach, [DISC + ROUNDING; 3]);
        self.of_nodes.scale = 1.0;
        for z in 0..=shown.deepest {
            let q = 4 * z;
            self.of_nodes.clear(self.names.len());
            let drawn = |range| {
                let homes = regions.homes(range);
                homes.filter(|&(_, leaf)| shown.nodes[leaf] <= z)
            };
            par::for_each_range(self.names.len(), TASK, |range| {
                for (p, leaf) in drawn(range) {
                    let [x, y, _] = self.node(p, leaf);
                    self.of_nodes.add(p, (pixels(x, q), pixels(y, q)));
                }
            });
            par::for_each_range(self.names.len(), TASK, |range| {
                for (p, leaf) in
                    drawn(range).filter(|&(p, leaf)| content.main_node(leaf) != Some(p))
                {
                    let (name, new) = (self.name(p), shown.nodes[leaf] == z);
                    let mut from = 0;
                    self.of_nodes.any(name.at(q), |other| {
                        let home = regions.home(other);
                        // Two that were there at the zoom before were looked at there.
                        if other != p && (new || shown.nodes[home] == z) {
                            let other = self.node(other, home);
                            if hides(name.at(q), other, q) {
                                from = apart(from.max(q + 1), |q| hides(name.at(q), other, q));
                            }
                        }
                        false
                    });
                    self.labels.nodes[p].fetch_max(WAITS + from, Relaxed);
                }
            });
        }
        self.of_nodes.reach = names;
    }

    /// The boxes of the labels that stay on at this quarter.
    fn stay(&mut self) {
        self.of_regions.clear(self.lines.len());
        par::for_each_range(self.lines.len(), TASK, |range| {
            for g in range {
                if let Some(rect) = self.region(g) {
                    self.of_regions.add(g, point(rect));
                }
            }
        });
        let scale = pixels(1.0, self.q / 4 * 4) / pixels(1.0, self.q);
        (self.of_nodes.scale, self.of_mains.scale) = (scale, scale);
        if self.q.is_multiple_of(4) {
            self.of_nodes.clear(self.names.len());
            self.of_mains.clear(self.lines.len());
            let regions = self.content.regions;
            par::for_each_range(self.names.len(), TASK, |range| {
                for (p, leaf) in regions.homes(range) {
                    let [x, y, r] = self.node(p, leaf);
                    let at = |y| (pixels(x, self.q), pixels(y, self.q));
                    if self.content.main_node(leaf) == Some(p) {
                        if self.content.shown.nodes[leaf] <= self.q / 4 {
                            self.of_mains.add(leaf, at(y));
                        }
                    } else if self.labels.node(p).is_some() {
                        self.of_nodes.add(p, at(y + r));
                    }
                }
            });
            // For the main nodes that are drawn from this zoom on.
            par::for_each_range(self.names.len(), TASK, |range| {
                let named = range.filter(|&p| self.labels.node(p).is_some());
                named.for_each(|p| self.bar(p, self.q));
            });
        }
    }

    /// Whether region `g` may have its label at the top at this quarter.
    fn tops(&self, g: usize) -> bool {
        let radius = pixels(self.content.discs[g].2.into(), self.q);
        self.q >= 4 * self.content.shown.open[g] && radius >= TOP
    }

    /// Whether `lines` lines of region `g` fit, and overlap no label.
    fn fits(&self, g: usize, lines: usize, top: bool) -> bool {
        self.boxed(g, lines, top).is_some_and(|r| self.free(r, g))
    }

    /// Those of the entities `order` for which `may`, which asks for the state of no other one
    /// of them, is true.
    fn some(&self, order: &[u32], may: impl Fn(&Self, usize) -> bool + Sync) -> Vec<u32> {
        let of = |r: std::ops::Range<usize>| {
            let some = order[r].iter().copied();
            some.filter(|&g| may(self, g as usize)).collect::<Vec<_>>()
        };
        par::map_ranges(order.len(), TASK, of).concat()
    }

    /// Whether region `g` has a label that may go to the top or get a line.
    fn grows(&self, g: usize) -> bool {
        let (label, own) = (&self.labels.regions[g], &self.lines[g]);
        let on = label.lines().len();
        let more = on < own.len.into() && self.q <= self.last;
        on > 0 && self.q < own.end && (more || label.top == OFF && self.tops(g))
    }

    /// Rule 2: the label of region `g` goes to the top, and gets more lines.
    fn grow(&mut self, g: usize) {
        let Some(before) = self.region(g) else {
            return;
        };
        let mut label = self.labels.regions[g];
        let on = label.lines().len();
        if label.top == OFF && self.tops(g) && self.fits(g, on, true) {
            label.top = self.q;
        }
        for line in on..self.lines[g].len.into() {
            if self.q > self.last || !self.fits(g, line + 1, label.top < OFF) {
                break;
            }
            label.lines[line] = self.q;
        }
        self.of_regions.take(g, point(before));
        self.set(g, label);
    }

    /// Whether region `g` has no label, and room for one.
    fn starts(&self, g: usize) -> bool {
        let may = 4 * self.content.shown.region[g]..self.lines[g].end.min(self.last + 1);
        self.labels.regions[g].lines().is_empty()
            && may.contains(&self.q)
            && (self.boxed(g, 1, false).is_some() || self.boxed(g, 1, true).is_some())
    }

    /// Rule 3: a label for region `g`.
    fn start(&mut self, g: usize) {
        let mut label = self.labels.regions[g];
        let all = 1..=usize::from(self.lines[g].len);
        let tops = all
            .clone()
            .rev()
            .filter(|_| self.tops(g))
            .map(|lines| (lines, true));
        let mut ways = tops.chain(all.rev().map(|lines| (lines, false)));
        if let Some((lines, top)) = ways.find(|&(lines, top)| self.fits(g, lines, top)) {
            label.lines[..lines].fill(self.q);
            if top {
                label.top = self.q;
            }
            self.set(g, label);
        }
    }

    /// Whether the node at map position `p` waits for its name, and `from`, which gives the
    /// first quarter at which it may have it, gives this one.
    fn may(&self, p: usize, from: impl Fn() -> u8) -> bool {
        let state = &self.labels.nodes[p];
        if !(WAITS..=WAITS + self.q).contains(&state.load(Relaxed)) {
            return false;
        }
        let from = from();
        state.store(WAITS + from, Relaxed);
        from == self.q
    }

    /// Rule 3 for the main nodes of the regions `regions`, in their order.
    fn name_mains(&self, regions: &[u32]) {
        let main = |g| self.content.main_node(g);
        let may = |own: &Self, g| main(g).is_some_and(|p| own.may(p, || own.main_from(p, g)));
        for g in self.some(regions, may) {
            let g = g as usize;
            // Of these, each that meets none of those before it.
            if let Some(p) = main(g).filter(|&p| !self.meets_main(p, g, |_, _| true)) {
                self.labels.nodes[p].store(self.q, Relaxed);
            }
        }
    }

    /// Rule 3 for the nodes at the map positions `nodes`, in their order. A main one among them
    /// that has no name had its turn, and waits for itself.
    fn name_nodes(&self, nodes: &[u32], wave: &mut Wave) {
        let may = |own: &Self, p| own.may(p, || own.free_from(p));
        let free = self.some(nodes, may);
        let boxes = &mut whole_mut(&mut wave.boxes)[..free.len()];
        par::for_each_chunk_mut(boxes, TASK, |first, chunk| {
            for (rect, &p) in chunk.iter_mut().zip(&free[first..]) {
                *rect = self.name(p as usize).at(self.q);
            }
        });
        // Of these, each that overlaps none of those before it.
        wave.cells.clear(free.len());
        let state = |p: u32| &self.labels.nodes[p as usize];
        for (i, (&p, &rect)) in free.iter().zip(&*boxes).enumerate() {
            if !wave.cells.any(rect, |other| overlap(rect, boxes[other])) {
                state(p).store(self.q, Relaxed);
                wave.cells.add(i, point(rect));
            }
        }
        par::for_each_range(free.len(), TASK, |range| {
            for i in range.filter(|&i| state(free[i]).load(Relaxed) < WAITS) {
                self.of_nodes.add(free[i] as usize, point(boxes[i]));
                self.bar(free[i] as usize, self.q + 1);
            }
        });
    }

    fn set(&mut self, g: usize, label: Label) {
        self.labels.regions[g] = label;
        if let Some(rect) = self.region(g) {
            self.of_regions.add(g, point(rect));
        }
    }
}

/// The labels of the map of `content`.
pub(super) fn labels(content: &Content<'_>, memory: &Memory) -> Result<Labels, BuildError> {
    let (regions, shown) = (content.regions, content.shown);
    let count_regions = regions.count();
    let order = {
        let mut order = array(memory, "map labels", count_regions - 1, |g| id(g + 1))?;
        let key = |&g: &u32| {
            let g = g as usize;
            (regions.depth[g], std::cmp::Reverse(regions.nodes[g]), g)
        };
        whole_mut(&mut order).sort_unstable_by_key(key);
        order
    };
    let names = name_widths(content, memory)?;
    let lines = lines(content, memory)?;
    let widest = |of: &mut dyn Iterator<Item = u16>| half(of.max().unwrap_or(0));
    let of_nodes = widest(&mut names.iter().copied());
    let of_regions = widest(
        &mut lines
            .iter()
            .flat_map(|l| l.widths.into_iter().chain([l.count])),
    );
    let nodes = node_order(content, memory)?;
    let mains = {
        // The regions that have one.
        let mut mains = array(memory, "map labels", count_regions, id)?;
        let key = |&g: &u32| {
            let main = content.main_node(g as usize);
            let degree = |p| std::cmp::Reverse(content.degrees.degree(p));
            let key = |p| (regions.depth[g as usize], degree(p), content.order[p]);
            (main.is_none(), main.map(key))
        };
        whole_mut(&mut mains).sort_unstable_by_key(key);
        mains
    };
    let count_mains = whole(&mains).partition_point(|&g| content.main_node(g as usize).is_some());
    let labels = Labels {
        regions: array(memory, "map labels", count_regions, |_| Label {
            lines: [OFF; MOST],
            top: OFF,
        })?,
        nodes: {
            let mut quarters = array(memory, "map labels", names.len(), |_| AtomicU8::new(OFF))?;
            par::for_each_chunk_mut(whole_mut(&mut quarters), TASK, |first, chunk| {
                let homes = regions.homes(first..first + chunk.len());
                for (quarter, (_, leaf)) in chunk.iter_mut().zip(homes) {
                    let zoom = shown.nodes[leaf];
                    *quarter = AtomicU8::new(if zoom < NEVER { WAITS + 4 * zoom } else { OFF });
                }
            });
            quarters
        },
    };
    let mut choice = Choice {
        content,
        of_regions: Cells::new(
            memory,
            count_regions,
            [of_regions, 0.0, LINE * (MOST + 1) as f64],
        )?,
        of_nodes: Cells::new(memory, names.len(), [of_nodes, 0.0, LINE])?,
        of_mains: Cells::new(memory, count_regions, [of_nodes.max(DISC), DISC, DISC])?,
        lines,
        names,
        labels,
        q: 0,
        last: 4 * shown.deepest + 1,
    };
    let most = nodes.len().min(WAVE);
    let found = entity_bytes(nodes.len().max(count_regions));
    let found = memory.reserve("map labels", MemoryKind::Anonymous, found);
    let _found = found.map_err(MemoryError::from)?;
    let mut wave = Wave {
        boxes: array(memory, "map labels", most, |_| [0.0; 4])?,
        cells: Cells::new(memory, most, [of_nodes, 0.0, LINE])?,
    };
    choice.ban();
    for q in 0..=4 * (shown.deepest + CLOSER) {
        go_on(content.stop)?;
        choice.q = q;
        choice.stay();
        for regions in whole(&order).chunks(WAVE) {
            let some = choice.some(regions, Choice::grows);
            some.into_iter().for_each(|g| choice.grow(g as usize));
        }
        for regions in whole(&order).chunks(WAVE) {
            let some = choice.some(regions, Choice::starts);
            some.into_iter().for_each(|g| choice.start(g as usize));
        }
        for regions in whole(&mains)[..count_mains].chunks(WAVE) {
            choice.name_mains(regions);
        }
        for nodes in whole(&nodes).chunks(WAVE) {
            go_on(content.stop)?;
            choice.name_nodes(nodes, &mut wave);
        }
    }
    Ok(choice.labels)
}

/// The width of the short name of each node, by map position.
fn name_widths(content: &Content<'_>, memory: &Memory) -> Result<NodeArray<u16>, BuildError> {
    let n = content.order.len();
    // In the order of the ids, in which the names are stored.
    let mut by_id = array(memory, "map names", n, |_| 0_u16)?;
    let failed = std::sync::Mutex::new(None);
    par::for_each_chunk_mut(whole_mut(&mut by_id), TASK, |first, chunk| {
        let mut name = String::new();
        let mut widths = || {
            go_on(content.stop)?;
            for (w, v) in chunk.iter_mut().zip(first..) {
                name.clear();
                (content.name)(id(v), &mut name)?;
                cut(&mut name);
                *w = width(&short(&name));
            }
            Ok(())
        };
        if let Err(e) = widths() {
            locked(&failed).get_or_insert(e);
        }
    });
    if let Some(e) = locked(&failed).take() {
        return Err(e);
    }
    Ok(array(memory, "map names", n, |p| {
        by_id[content.order[p] as usize]
    })?)
}

/// The lines that each region may have.
fn lines(content: &Content<'_>, memory: &Memory) -> Result<NodeArray<Lines>, BuildError> {
    let count_regions = content.regions.count();
    let mut lines = array(memory, "map labels", count_regions, |_| Lines::default())?;
    for (g, all) in whole_mut(&mut lines).iter_mut().enumerate().skip(1) {
        for line in 0..MOST {
            let Some(text) = content.line(g, line)? else {
                break;
            };
            all.widths[line] = width(&text);
            all.len += 1;
        }
        let record = content.record(g);
        (all.count, all.end) = (width(&count(record.nodes)), content.end(&record));
    }
    Ok(lines)
}

const _: () =
    assert!(LAST_QUARTER < WAITS && LAST_QUARTER + 1 < OFF - WAITS && size_of::<Lines>() == 10);

/// The map positions of the nodes in the order of the labels: the smaller depth of the leaf, the
/// higher degree, the lower id.
fn node_order(content: &Content<'_>, memory: &Memory) -> Result<NodeArray<u32>, BuildError> {
    let (regions, n) = (content.regions, content.order.len());
    let mut order = array(memory, "map labels", n, |_| 0_u32)?;
    // Buckets by the depth and the bits of the degree, the most first; then each is sorted.
    let deepest = regions.depth.iter().copied().max().map_or(0, usize::from);
    let buckets = NonZeroUsize::new((deepest + 1) * CLASSES).unwrap_or(NonZeroUsize::MIN);
    let blocks = n.div_ceil(BLOCK);
    let offsets = par::scatter(
        memory,
        "map labels",
        blocks,
        buckets,
        |block, sink| {
            for (p, leaf) in regions.homes(block * BLOCK..n.min((block + 1) * BLOCK)) {
                let depth = usize::from(regions.depth[leaf]);
                let class = content.degrees.degree(p).leading_zeros() as usize;
                sink.push(depth * CLASSES + class, id(p));
            }
            Ok::<_, BuildError>(())
        },
        [whole_mut(&mut order)],
    )?;
    let one = NonZeroUsize::MIN;
    par::for_each_range_mut(
        whole_mut(&mut order),
        &offsets,
        one,
        |_, bucket: &mut [u32]| {
            bucket.sort_unstable_by_key(|&p| {
                let p = p as usize;
                (
                    std::cmp::Reverse(content.degrees.degree(p)),
                    content.order[p],
                )
            });
        },
    );
    Ok(order)
}
