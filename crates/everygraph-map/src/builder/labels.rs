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
//! before the first quarter: from which one on a name covers none that it may not.
//!
//! A disc grows with the zoom to 14 pixels and stays so, and the name below it goes up on the map
//! from there on. So a name may come over a disc, or under a box, that it was apart from. What is
//! asked of such a pair is the last quarter at which the two meet, up to the closest view.
//!
//! What goes at a quarter, the label of a region whose main node gets its name or the box that a
//! name leaves, counts as there until the next. So what a wave finds free depends on what comes at
//! the quarter, and never on what goes.
//!
//! What is on is found by a point of it, in a table of cells that a hash of the cell's place
//! finds. An entity is in one cell: a search visits every cell in which the point of something
//! near may be. That of a name is the centre of its node, which does not move with the zoom, so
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
/// What the viewer draws around a text on each side, its box or the edge of its letters, in pixels;
/// and what a label takes there: as much is free between what two labels draw.
const MARGIN: f64 = 2.0;
const AROUND: f64 = 1.5 * MARGIN;
/// The largest radius of a node on the screen, in pixels, and what is left of it, at least, in the
/// pixels of a quarter just before the next one.
const DISC: f64 = 14.0;
const DISC_LATER: f64 = 11.75;
/// How much of the radius of a disc of another region a name on a box leaves free.
const FREE: f64 = 0.5;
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
    /// The first quarter at which it is off, more than [`LAST_QUARTER`] for none.
    off: u8,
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

    /// The first quarter at which it is off, if there is one.
    pub(super) fn off(&self) -> Option<u8> {
        Some(self.off).filter(|&q| q <= LAST_QUARTER)
    }

    /// Ends it at quarter `q`, and takes out what would come then or later.
    fn end(&mut self, q: u8) {
        self.off = self.off.min(q);
        for from in self.lines.iter_mut().chain([&mut self.top]) {
            if *from >= self.off {
                *from = OFF;
            }
        }
    }
}

/// The labels of a map.
pub(super) struct Labels {
    pub(super) regions: NodeArray<Label>,
    /// The first quarter of the name of each node, by map position; [`WAITS`] or more for one
    /// that is not on.
    nodes: NodeArray<AtomicU8>,
    /// The first quarter at which the name of the main node of each region stands below its disc,
    /// in the same way.
    below: NodeArray<AtomicU8>,
}

impl Labels {
    /// The first quarter at which the name of the node at map position `p` is on the map.
    pub(super) fn node(&self, p: usize) -> Option<u8> {
        Some(self.nodes[p].load(Relaxed)).filter(|&q| q < WAITS)
    }

    /// The first quarter at which the name of the main node of region `g` is below its disc.
    pub(super) fn below(&self, g: usize) -> Option<u8> {
        Some(self.below[g].load(Relaxed)).filter(|&q| q < WAITS)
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
        cut(&mut name);
        Ok(Some(short(&name)))
    }

    /// The main node of region `g`: the first of its main members, if it holds nodes itself, and
    /// more than one.
    pub(super) fn main_node(&self, g: usize) -> Option<usize> {
        let main = Some(self.main[g][0]).filter(|&p| p != NONE);
        let regions = self.regions;
        main.filter(|_| regions.children(g).is_empty() && regions.nodes[g] > 1)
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
            z_off: None,
        }
    }

    /// The first quarter at which the label of the region of `record` is off, whatever its main
    /// node does.
    fn end(&self, record: &Region) -> u8 {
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

/// The centre and the radius of a node.
type Node = [f64; 3];

/// Where the name of a node stands: below its disc, or on it on a box.
#[derive(Clone, Copy)]
struct Place {
    node: Node,
    /// Half the width of the text, in pixels.
    half: f64,
    on_box: bool,
}

impl Place {
    /// What it takes in the views from quarter `q` up to the next, in the pixels of `q`.
    fn at(&self, q: u8) -> Rect {
        let [x, y, r] = self.node.map(|d| pixels(d, q));
        let (up, down) = if self.on_box {
            let high = LINE / 2.0 + AROUND;
            (high, high)
        } else {
            (-r.min(DISC_LATER), r.min(DISC) + LINE)
        };
        let half = self.half + AROUND;
        [x - half, x + half, y - up, y + down]
    }

    /// All that it can take from quarter `q` on, and the disc of its node, in the pixels of `q`.
    fn reach(&self, q: u8) -> Rect {
        let [x, y, _] = self.node.map(|d| pixels(d, q));
        let half = (self.half + AROUND).max(DISC);
        [x - half, x + half, y - DISC, y + DISC + LINE]
    }
}

/// Whether `rect` comes nearer to the centre of a node than `part` of its radius at quarter `q`.
fn hides(rect: Rect, [x, y, r]: Node, q: u8, part: f64) -> bool {
    let [x, y, r] = [x, y, r].map(|d| pixels(d, q));
    let gap = |v: f64, from: f64, to: f64| (from - v).max(v - to).max(0.0);
    let (dx, dy) = (gap(x, rect[0], rect[1]), gap(y, rect[2], rect[3]));
    let r = r.min(DISC) * part;
    dx * dx + dy * dy < r * r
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

    /// The slots of a table for `entities` entities: with fewer, a search of an empty cell reads
    /// more of them that are somewhere else.
    fn len(entities: usize) -> usize {
        entities.max(64)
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
        index(((mixed >> 32) * widen(self.slots)) >> 32)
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
    /// The names that are on below their nodes.
    of_nodes: Cells,
    /// The main nodes that are drawn, by their regions, whose names are on a box or not on.
    of_mains: Cells,
    q: u8,
    /// The last quarter at which a line may come on: the tiles have none that comes later.
    last: u8,
    /// That of the closest view.
    closest: u8,
}

/// The half of a width in pixels.
fn half(width: u16) -> f64 {
    f64::from(width) / f64::from(2 * PARTS)
}

/// The point by which a table has `rect`.
fn point(rect: Rect) -> (f64, f64) {
    (f64::midpoint(rect[0], rect[1]), rect[2])
}

impl Choice<'_> {
    /// What `lines` lines of region `g` and its count take, at the top or the centre of its disc,
    /// if they fit there: at the centre, with what the viewer draws around them.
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
            let [dx, dy] = [half, high / 2.0].map(|d| d + MARGIN);
            let fits = dx * dx + dy * dy <= radius * radius;
            (fits, pixels(y, self.q) - high / 2.0)
        };
        let half = half + AROUND;
        fits.then_some([x - half, x + half, y0 - AROUND, y0 + high + AROUND])
    }

    /// Whether the label of region `g` is not off: its main node has no name before this quarter.
    fn lasts(&self, g: usize) -> bool {
        let main = self.content.main_node(g);
        self.q < self.labels.regions[g].off
            && main.is_none_or(|p| self.labels.nodes[p].load(Relaxed) >= self.q)
    }

    /// What the label of region `g` takes, if one is on.
    fn region(&self, g: usize) -> Option<Rect> {
        let label = &self.labels.regions[g];
        let lines = label.lines().len();
        let on = lines > 0 && self.lasts(g);
        on.then(|| self.boxed(g, lines, label.top().is_some()))
            .flatten()
    }

    /// The node at map position `p`, whose region is `leaf`.
    fn node(&self, p: usize, leaf: usize) -> Node {
        let places = self.content.places;
        let [x, y] = places.centres[p].map(f64::from);
        [x, y, places.radius[leaf].into()]
    }

    /// The name of the node at map position `p` of region `leaf`.
    fn name(&self, (p, leaf): (usize, usize), on_box: bool) -> Place {
        Place {
            node: self.node(p, leaf),
            half: half(self.names[p]),
            on_box,
        }
    }

    /// That below its disc.
    fn below(&self, p: usize) -> Place {
        self.name((p, self.content.regions.home(p)), false)
    }

    /// The first quarter from `from` on from which `clash` is false, at each one of a view.
    fn apart(&self, from: u8, clash: impl Fn(u8) -> bool) -> u8 {
        let last = (from..=self.closest).rev().find(|&q| clash(q));
        last.map_or(from, |q| q + 1)
    }

    /// The main node of region `g` when it has no name.
    fn waiting(&self, g: usize) -> Option<usize> {
        let main = self.content.main_node(g);
        main.filter(|&p| self.labels.node(p).is_none())
    }

    /// The name of the main node of region `g` when it is on a box, and the first quarter at
    /// which it may not be.
    fn boxed_main(&self, g: usize) -> Option<(Place, u8)> {
        let p = self.content.main_node(g)?;
        let on = self.labels.node(p)?;
        let below = self.labels.below[g].load(Relaxed);
        // One that goes below at this quarter leaves the box at the next.
        let gone = below.checked_sub(WAITS).unwrap_or(self.q).max(self.q) + 1;
        (on < below && self.q <= below).then(|| (self.name((p, g), true), gone))
    }

    /// The name of the node at map position `p`, which is on below its disc, unless it is beside
    /// `rect`, now and later.
    fn beside(&self, p: usize, rect: Rect) -> Option<Place> {
        // Its height on the map takes longer to find.
        let (x, half) = (
            self.content.places.centres[p][0],
            half(self.names[p]) + AROUND,
        );
        let x = pixels(x.into(), self.q);
        (x - half < rect[1] && rect[0] < x + half).then(|| self.below(p))
    }

    /// Whether `rect`, what a label of region `own` takes, overlaps no other. One that does not
    /// at a quarter, does not later.
    fn free(&self, rect: Rect, own: usize) -> bool {
        let region = |g| g != own && self.region(g).is_some_and(|other| overlap(rect, other));
        let node = |p| {
            let name = self.beside(p, rect);
            name.is_some_and(|name| overlap(rect, name.at(self.q)))
        };
        let main = |g| {
            let name = self.boxed_main(g);
            name.is_some_and(|(name, _)| overlap(rect, name.at(self.q)))
        };
        !self.of_regions.any(rect, region)
            && !self.of_nodes.any(rect, node)
            && !self.of_mains.any(rect, main)
    }

    /// The first quarter from `from` on, which is this one or a later one, at which `name`, that
    /// of a node of region `leaf`, may be on: from then on it overlaps no label, and the node is
    /// not under the box of the name of the main node there. For that node, `main`, the label of
    /// the region and its own box are not in the way.
    fn free_from(&self, name: Place, leaf: usize, main: bool, mut from: u8) -> u8 {
        let reach = name.reach(self.q);
        self.of_nodes.any(reach, |other| {
            if let Some(other) = self.beside(other, reach) {
                from = self.apart(from, |q| overlap(name.at(q), other.at(q)));
            }
            false
        });
        self.of_mains.any(reach, |g| {
            if let Some((other, gone)) = self.boxed_main(g).filter(|_| !main || g != leaf) {
                let apart = self.apart(from, |q| {
                    let rect = other.at(q);
                    overlap(name.at(q), rect) || g == leaf && hides(rect, name.node, q, 1.0)
                });
                from = apart.min(gone.max(from));
            }
            false
        });
        let rect = name.at(self.q);
        let region = |g| {
            let other = self.region(g).filter(|_| !main || g != leaf);
            other.is_some_and(|other| overlap(rect, other))
        };
        from + u8::from(from == self.q && self.of_regions.any(rect, region))
    }

    /// The first quarter from this one on at which the node at map position `p`, which is no main
    /// one, may have its name: not before the main node of its region.
    fn node_from(&self, p: usize) -> u8 {
        let leaf = self.content.regions.home(p);
        if let Some(main) = self.waiting(leaf) {
            let from = |state: &AtomicU8| state.load(Relaxed) - WAITS;
            let main = from(&self.labels.nodes[main]).min(from(&self.labels.below[leaf]));
            return main.max(self.q + 1);
        }
        self.free_from(self.name((p, leaf), false), leaf, false, self.q)
    }

    /// The first quarter from this one on at which the name of the main node of region `g`, at map
    /// position `p`, may stand below its disc. From which one on it covers no node there is in its
    /// state ([`ban`](Self::ban)).
    fn below_from(&self, p: usize, g: usize) -> u8 {
        self.main_from(&self.labels.below[g], self.name((p, g), false), g)
    }

    /// The first quarter from this one on at which that name may be on a box. From which one on it
    /// covers no more than the edge of a node of another region is in its state too.
    fn box_from(&self, p: usize, g: usize) -> u8 {
        self.main_from(&self.labels.nodes[p], self.name((p, g), true), g)
    }

    /// The first quarter from this one on at which `name`, that of the main node of region `g`, may
    /// be free; `state` has the one that is known, and gets it.
    fn main_from(&self, state: &AtomicU8, name: Place, g: usize) -> u8 {
        let mut from = state.load(Relaxed) - WAITS;
        if from <= self.q {
            from = self.free_from(name, g, true, self.q);
            state.store(WAITS + from, Relaxed);
        }
        from
    }

    /// Sets for each node from which quarter on its name covers no disc that it may not: below its
    /// own disc that of any other node, on a box more than the edge of one of another region.
    fn ban(&mut self) -> Result<(), BuildError> {
        let content = self.content;
        let (regions, shown) = (content.regions, content.shown);
        let names = std::mem::replace(&mut self.of_nodes.reach, [DISC + ROUNDING; 3]);
        self.of_nodes.scale = 1.0;
        // From the deepest zoom up: a node whose last quarter over another is found is done. What is
        // near at a zoom has all that is near deeper, and few are near each other past the last.
        let mut next = self.closest + 1;
        for z in (0..=shown.deepest).rev() {
            go_on(content.stop)?;
            let first = 4 * z;
            self.of_nodes.clear(self.names.len());
            let drawn = |range| {
                let homes = regions.homes(range);
                homes.filter(|&(_, leaf)| shown.nodes[leaf] <= z)
            };
            par::for_each_range(self.names.len(), TASK, |range| {
                for (p, leaf) in drawn(range) {
                    let [x, y, _] = self.node(p, leaf);
                    self.of_nodes.add(p, (pixels(x, first), pixels(y, first)));
                }
            });
            // From which quarter, of `first..next`, on `name` leaves `part` of each of `others` free.
            let from = |name: Place, part, others: &dyn Fn(usize, usize) -> bool| {
                let ([x, y, _], wide) = (name.node, name.half + AROUND + DISC + ROUNDING);
                let high = 2.0 * DISC + LINE + ROUNDING;
                let (mut from, mut unit) = (first, pixels(1.0, first));
                self.of_nodes.any(name.reach(first), |other| {
                    let [dx, dy] = content.places.centres[other].map(f64::from);
                    // One that is too far away is so deeper too.
                    if ((dx - x) * unit).abs() < wide && ((dy - y) * unit).abs() < high {
                        let home = regions.home(other);
                        if others(other, home) {
                            let node = self.node(other, home);
                            let mut quarters = (from..next).rev();
                            if let Some(q) = quarters.find(|&q| hides(name.at(q), node, q, part)) {
                                (from, unit) = (q + 1, pixels(1.0, q + 1));
                            }
                        }
                    }
                    from == next
                });
                from
            };
            par::for_each_range(self.names.len(), TASK, |range| {
                for (p, leaf) in drawn(range) {
                    let set = |state: &AtomicU8, on_box, part, others: &dyn Fn(_, _) -> bool| {
                        if state.load(Relaxed) == WAITS + 4 * shown.nodes[leaf] {
                            let from = from(self.name((p, leaf), on_box), part, others);
                            if from > first {
                                state.store(WAITS + from, Relaxed);
                            }
                        }
                    };
                    let below = |other, _| other != p;
                    if content.main_node(leaf) == Some(p) {
                        set(&self.labels.below[leaf], false, 1.0, &below);
                        set(&self.labels.nodes[p], true, FREE, &|_, home| home != leaf);
                    } else {
                        set(&self.labels.nodes[p], false, 1.0, &below);
                    }
                }
            });
            next = first;
        }
        self.of_nodes.reach = names;
        Ok(())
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
                    let [x, y, _] = self.node(p, leaf);
                    let at = (pixels(x, self.q), pixels(y, self.q));
                    let main = self.content.main_node(leaf) == Some(p);
                    if main && self.labels.below(leaf).is_none() {
                        if self.content.shown.nodes[leaf] <= self.q / 4 {
                            self.of_mains.add(leaf, at);
                        }
                    } else if self.labels.node(p).is_some() {
                        self.of_nodes.add(p, at);
                    }
                }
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
        on > 0 && self.lasts(g) && (more || label.top == OFF && self.tops(g))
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
        let may = 4 * self.content.shown.region[g]..=self.last;
        self.labels.regions[g].lines().is_empty()
            && may.contains(&self.q)
            && self.lasts(g)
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

    /// Rule 2 for the main nodes of the regions `regions`, in their order: a name on a box goes
    /// below its node.
    fn lower_mains(&self, regions: &[u32]) {
        let boxed = |g| {
            let p = self.content.main_node(g)?;
            (self.labels.node(p).is_some() && self.labels.below(g).is_none()).then_some(p)
        };
        let may = |own: &Self, g| boxed(g).is_some_and(|p| own.below_from(p, g) == own.q);
        for g in self.some(regions, may) {
            let g = g as usize;
            // Of these, each that meets none of those before it.
            if let Some(p) = boxed(g).filter(|&p| self.below_from(p, g) == self.q) {
                self.lower(p, g);
            }
        }
    }

    /// The name of the node at map position `p` of region `leaf` is on, below its disc.
    fn show(&self, p: usize, leaf: usize) {
        let [x, y, _] = self.node(p, leaf).map(|d| pixels(d, self.q));
        self.of_nodes.add(p, (x, y));
    }

    /// The name of the main node of region `g`, at map position `p`, stands below its disc.
    fn lower(&self, p: usize, g: usize) {
        self.labels.below[g].store(self.q, Relaxed);
        self.show(p, g);
    }

    /// Rule 3 for the main nodes of the regions `regions`, in their order.
    fn name_mains(&self, regions: &[u32]) {
        let ways = |p, g| [self.below_from(p, g), self.box_from(p, g)].map(|from| from == self.q);
        let may = |own: &Self, g| own.waiting(g).is_some_and(|p| ways(p, g) != [false; 2]);
        for g in self.some(regions, may) {
            let g = g as usize;
            let Some(p) = self.waiting(g) else { continue };
            // Of these, each that meets none of those before it.
            let [below, boxed] = ways(p, g);
            if below || boxed {
                self.labels.nodes[p].store(self.q, Relaxed);
            }
            if below {
                self.lower(p, g);
            }
        }
    }

    /// Rule 3 for the nodes at the map positions `nodes`, in their order, but for the main ones:
    /// one that has no name had its turn, and waits for itself.
    fn name_nodes(&self, nodes: &[u32], wave: &mut Wave) {
        let may = |own: &Self, p: usize| {
            let state = &own.labels.nodes[p];
            if !(WAITS..=WAITS + own.q).contains(&state.load(Relaxed)) {
                return false;
            }
            let from = own.node_from(p);
            state.store(WAITS + from, Relaxed);
            from == own.q
        };
        let free = self.some(nodes, may);
        let boxes = &mut whole_mut(&mut wave.boxes)[..free.len()];
        par::for_each_chunk_mut(boxes, TASK, |first, chunk| {
            for (rect, &p) in chunk.iter_mut().zip(&free[first..]) {
                *rect = self.below(p as usize).at(self.q);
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
                let p = free[i] as usize;
                self.show(p, self.content.regions.home(p));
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

/// The state of a name that waits for the zoom `zoom`, from which its node is drawn.
fn waits(zoom: u8) -> AtomicU8 {
    AtomicU8::new(if zoom < NEVER { WAITS + 4 * zoom } else { OFF })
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
        regions: array(memory, "map labels", count_regions, |g| Label {
            lines: [OFF; MOST],
            top: OFF,
            off: content.end(&content.record(g)),
        })?,
        below: array(memory, "map labels", count_regions, |g| {
            waits(shown.nodes[g])
        })?,
        nodes: {
            let mut quarters = array(memory, "map labels", names.len(), |_| AtomicU8::new(OFF))?;
            par::for_each_chunk_mut(whole_mut(&mut quarters), TASK, |first, chunk| {
                let homes = regions.homes(first..first + chunk.len());
                for (quarter, (_, leaf)) in chunk.iter_mut().zip(homes) {
                    *quarter = waits(shown.nodes[leaf]);
                }
            });
            quarters
        },
    };
    let of_lines = LINE * (MOST + 1) as f64 + 2.0 * AROUND;
    let (of_regions, of_nodes) = (of_regions + AROUND, of_nodes + AROUND);
    let below = [of_nodes, 0.0, DISC + LINE];
    let mut choice = Choice {
        content,
        of_regions: Cells::new(memory, count_regions, [of_regions, 0.0, of_lines])?,
        of_nodes: Cells::new(memory, names.len(), below)?,
        of_mains: Cells::new(memory, count_regions, [of_nodes.max(DISC), DISC, DISC])?,
        lines,
        names,
        labels,
        q: 0,
        last: 4 * shown.deepest + 1,
        closest: 4 * (shown.deepest + CLOSER),
    };
    let most = nodes.len().min(WAVE);
    let found = entity_bytes(nodes.len().max(count_regions));
    let found = memory.reserve("map labels", MemoryKind::Anonymous, found);
    let _found = found.map_err(MemoryError::from)?;
    let mut wave = Wave {
        boxes: array(memory, "map labels", most, |_| [0.0; 4])?,
        cells: Cells::new(memory, most, below)?,
    };
    choice.ban()?;
    for q in 0..=choice.closest {
        go_on(content.stop)?;
        choice.q = q;
        choice.stay();
        let mains = &whole(&mains)[..count_mains];
        for regions in mains.chunks(WAVE) {
            choice.lower_mains(regions);
        }
        for regions in whole(&order).chunks(WAVE) {
            let some = choice.some(regions, Choice::grows);
            some.into_iter().for_each(|g| choice.grow(g as usize));
        }
        for regions in whole(&order).chunks(WAVE) {
            let some = choice.some(regions, Choice::starts);
            some.into_iter().for_each(|g| choice.start(g as usize));
        }
        for regions in mains.chunks(WAVE) {
            choice.name_mains(regions);
        }
        for nodes in whole(&nodes).chunks(WAVE) {
            go_on(content.stop)?;
            choice.name_nodes(nodes, &mut wave);
        }
    }
    let mut labels = choice.labels;
    for g in 0..count_regions {
        if let Some(q) = content.main_node(g).and_then(|p| labels.node(p)) {
            labels.regions[g].end(q);
        }
    }
    Ok(labels)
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
        all.count = width(&count(content.regions.nodes[g].into()));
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
