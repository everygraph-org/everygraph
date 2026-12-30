// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels at each quarter of a zoom (§ 3.4): where the name of each region stands, and which
//! nodes have theirs.
//!
//! The rule is a greedy one over an order of all entities, quarter after quarter: the regions with
//! a name, the main nodes, the other regions, the other nodes. The regions are few and go one by
//! one. The nodes go in waves: the threads drop those whose box overlaps one that is there, and
//! what is left goes one by one. So the labels are those of one thread.
//!
//! Two names that overlap at one quarter do so until one at which they are apart, and from then
//! on they do not; and so do a name and a disc. So a node whose name meets others is looked at
//! again only when all these are apart from it. What the discs of all nodes forbid is found once,
//! before the first quarter: from which one on a name covers none that it may not, below its node,
//! on a box or on the outline of its region.
//!
//! A disc grows with the zoom to 14 pixels and stays so, and the name below it goes up on the map
//! from there on. So a name may come over a disc, or under a box or the label of a region, that it
//! was apart from. What is asked of such a pair is the last quarter at which the two meet, up to
//! the closest view.
//!
//! The box that a name leaves at a quarter counts as there until the next. So what a wave finds
//! free depends on what comes at the quarter, and never on what goes.
//!
//! What is on is found by a point of it, in a table of cells that a hash of the cell's place
//! finds. An entity is in one cell: a search visits every cell in which the point of something
//! near may be. That of a name is the centre of its node, which does not move with the zoom, so
//! the table of the names serves the four quarters of one.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};

use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, index, par, widen};

use super::frame::{Places, Regions, id};
use super::given::Given;
use super::links::Degrees;
use super::runs::locked;
use super::shown::{RULE, Shown};
use super::text::{PARTS, count, count_width, many, width};
use super::{BuildError, Name, Stop, go_on};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::{Disc, LAST_QUARTER, NEVER, pixels, quarter};
use crate::egmap::members::{MOST, NONE};
use crate::egmap::names::{cut, short};
use crate::egmap::{CLOSER, Region};

/// The height of a line, the space above a label at the top of a disc, that between a name and the
/// count beside it, and the least radius of a region whose label leaves the middle, in pixels.
const LINE: f64 = 14.0;
const ABOVE: f64 = 6.0;
const BESIDE: u32 = 8;
const OPEN: f64 = 60.0;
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

/// Where the label of a region stands: in the middle of its disc, inside at the top, or on the
/// highest point of the outline, in one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stand {
    Middle,
    Top,
    Edge,
}

/// The label of a region: the first quarter of each thing about it, [`OFF`] for never.
#[derive(Clone, Copy, Debug)]
pub(super) struct Label {
    on: u8,
    /// That of its long form.
    full: u8,
    top: u8,
    edge: u8,
    /// The first at which it is off, more than [`LAST_QUARTER`] for none.
    off: u8,
}

impl Label {
    fn stand(&self) -> Stand {
        if self.edge < OFF {
            Stand::Edge
        } else if self.top < OFF {
            Stand::Top
        } else {
            Stand::Middle
        }
    }

    /// Puts what it is into `record`.
    pub(super) fn put(&self, record: &mut Region) {
        let some = |q: u8| Some(q).filter(|&q| q <= LAST_QUARTER);
        record.z_on = some(self.on);
        record.z_full = some(self.full);
        record.z_top = some(self.top);
        record.z_edge = some(self.edge);
        record.z_off = some(self.off);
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
    /// The colour of each region.
    pub(super) colours: &'a NodeArray<u8>,
    pub(super) places: &'a Places,
    pub(super) shown: &'a Shown,
    /// The node at each map position.
    pub(super) order: &'a NodeArray<u32>,
    pub(super) degrees: &'a Degrees,
    /// The map positions of the main members of each region.
    pub(super) main: &'a NodeArray<[u32; MOST]>,
    pub(super) name: &'a Name<'a>,
    /// The names that a column gives to the regions.
    pub(super) given: Option<&'a Given<'a>>,
    pub(super) stop: &'a Stop<'a>,
}

impl Content<'_> {
    /// The name on the label of region `g` (§ 3.4), empty when it has none.
    pub(super) fn region_name(&self, g: usize) -> Result<String, BuildError> {
        let given = self.given.map(|given| given.name(g)).transpose()?;
        if let Some(name) = given.filter(|name| !name.is_empty()) {
            return Ok(short(&name));
        }
        let main = self.main[g][0];
        if main == NONE {
            return Ok(String::new());
        }
        let mut name = String::new();
        (self.name)(self.order[main as usize], &mut name)?;
        cut(&mut name);
        Ok(short(&name))
    }

    /// How wide the label of region `g` is.
    fn says(&self, g: usize) -> Result<Says, BuildError> {
        let (merged, nodes) = (self.regions.merged[g], self.regions.nodes[g]);
        Ok(Says::of(&self.region_name(g)?, merged, nodes))
    }

    /// The main node of region `g`: the first of its main members, if it holds nodes itself, and
    /// more than one.
    pub(super) fn main_node(&self, g: usize) -> Option<usize> {
        let main = Some(self.main[g][0]).filter(|&p| p != NONE);
        let regions = self.regions;
        main.filter(|_| regions.children(g).is_empty() && regions.nodes[g] > 1)
            .map(|p| p as usize)
    }

    /// The colour of region `g`.
    pub(super) fn colour(&self, g: usize) -> u8 {
        self.colours[g]
    }

    /// The record of region `g`, which is drawn, but for its label.
    pub(super) fn record(&self, g: usize) -> Region {
        let (tree, (x, y, r)) = (self.regions, self.discs[g]);
        Region {
            id: id(g),
            x,
            y,
            r,
            name: 0,
            merged: tree.merged[g],
            nodes: tree.nodes[g].into(),
            kind: tree.kind[g],
            colour: self.colours[g],
            depth: tree.depth[g],
            zmin: self.shown.region[g],
            z_nodes: Some(self.shown.nodes[g]).filter(|&z| z < NEVER),
            z_on: None,
            z_full: None,
            z_top: None,
            z_edge: None,
            z_off: None,
        }
    }

    /// The first quarter at which the label of the region of `record` is off.
    fn end(&self, record: &Region) -> u8 {
        record.end(&RULE, self.regions.nodes[0].into())
    }
}

/// Left, right, top and bottom, in pixels of the whole map.
type Rect = [f64; 4];

fn overlap(a: Rect, b: Rect) -> bool {
    a[0] < b[1] && b[0] < a[1] && a[2] < b[3] && b[2] < a[3]
}

/// The centre and the radius of a node.
type Node = [f64; 3];

/// Where a name stands: below the disc of its node, or on a box around a point, as that of a main
/// node on its disc and that of a region on its outline.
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

/// Those of a wave of `entities` entities: as each task finds them, in room that doubles, and all
/// together.
fn entity_bytes(entities: usize) -> u64 {
    let tasks = entities.min(WAVE).div_ceil(TASK.get());
    widen(2 * size_of::<u32>() * tasks * TASK.get())
}

/// Those of the entities `order` for which `may` is true, as each task finds them.
fn some_of(order: &[u32], may: impl Fn(u32) -> bool + Sync) -> Vec<Vec<u32>> {
    let of = |r: Range<usize>| order[r].iter().copied().filter(|&g| may(g)).collect();
    par::map_ranges(order.len(), TASK, of)
}

/// The nodes of a wave whose boxes overlap none of those before the wave.
struct Wave {
    boxes: NodeArray<Rect>,
    /// The places in it of those that have their name.
    cells: Cells,
}

/// How wide the label of a region is, in the parts of [`width`]: in the middle or at the top in its
/// short and its long form, each of so many rows; and on the outline. One of one row has no long
/// form.
#[derive(Clone, Copy, Debug, Default)]
struct Says {
    short: u16,
    full: u16,
    edge: u16,
    rows: u8,
    is_named: bool,
}

impl Says {
    /// That of a region of `nodes` nodes, which has the short name `name`, or which stands for
    /// `merged` small regions (§ 3.4, "What a label says").
    fn of(name: &str, merged: u32, nodes: u32) -> Self {
        let (number, all) = (
            count(nodes),
            format!("{} {}", count(nodes), many(nodes, "node")),
        );
        // Two rows; on the outline, two parts of one.
        let two = |[short, below]: [&str; 2], full: &str, edge: &str| Self {
            short: width(short).max(count_width(below)),
            full: width(full).max(count_width(&all)),
            edge: width(edge) + small(BESIDE * PARTS) + count_width(&number),
            rows: 2,
            is_named: !name.is_empty(),
        };
        if merged > 0 {
            let (n, groups) = (count(merged), many(merged, "group"));
            let [full, edge] = ["small ", ""].map(|size| format!("{n} {size}{groups}"));
            two([&n, &groups], &full, &edge)
        } else if name.is_empty() {
            let wide = width(&all);
            Self {
                short: wide,
                full: wide,
                edge: wide,
                rows: 1,
                is_named: false,
            }
        } else {
            two([name, &number], name, name)
        }
    }
}

/// A width that a few characters have.
fn small(parts: u32) -> u16 {
    u16::try_from(parts).unwrap_or(u16::MAX)
}

/// The state of the choice at one quarter.
struct Choice<'a> {
    content: &'a Content<'a>,
    says: NodeArray<Says>,
    /// The width of the name of each node, by map position.
    names: NodeArray<u16>,
    labels: Labels,
    /// The first quarter from which the label of each region may be on its outline, whatever other
    /// labels there are: it is as large as that takes, and covers no node outside the region at that
    /// quarter or later. [`OFF`] for none.
    outlines: NodeArray<AtomicU8>,
    /// The labels of regions that are on.
    of_regions: Cells,
    /// The names that are on below their nodes.
    of_nodes: Cells,
    /// The main nodes that are drawn, by their regions, whose names are on a box or not on.
    of_mains: Cells,
    q: u8,
    /// The quarter of the closest view.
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
    /// What the label of region `g` takes at `stand`, in its long form if `is_full`, at quarter `q`,
    /// if it fits there; then it does later too.
    fn boxed(&self, g: usize, (stand, is_full): (Stand, bool), q: u8) -> Option<Rect> {
        let says = &self.says[g];
        let (wide, rows) = match stand {
            Stand::Edge => (says.edge, 1),
            _ if is_full => (says.full, says.rows),
            _ => (says.short, says.rows),
        };
        let (half, high) = (half(wide), LINE * f64::from(rows));
        let (x, y, r) = self.content.discs[g];
        let (y, r) = (f64::from(y), f64::from(r));
        let [x, radius] = [x.into(), r].map(|d| pixels(d, q));
        let (fits, y0) = match stand {
            Stand::Middle => {
                // With what the viewer draws around it.
                let [dx, dy] = [half, high / 2.0].map(|d| d + MARGIN);
                let fits = dx * dx + dy * dy <= radius * radius;
                (fits, pixels(y, q) - high / 2.0)
            }
            Stand::Top => (half <= 0.625 * radius, pixels(y - r, q) + ABOVE),
            // Never before the circle is as wide ([`Self::may_open`]).
            Stand::Edge => (true, pixels(y - r, q) - high / 2.0),
        };
        let half = half + AROUND;
        fits.then_some([x - half, x + half, y0 - AROUND, y0 + high + AROUND])
    }

    /// Whether the label of region `g` is on: it came, and has not ended.
    fn is_on(&self, g: usize) -> bool {
        let label = &self.labels.regions[g];
        label.on < OFF && self.q < label.off
    }

    /// What the label of region `g` takes, if one is on.
    fn region(&self, g: usize) -> Option<Rect> {
        self.is_on(g).then(|| self.region_at(g, self.q)).flatten()
    }

    /// What that label takes at quarter `q`, this one or a later one, where it is now, until it ends.
    fn region_at(&self, g: usize, q: u8) -> Option<Rect> {
        let label = &self.labels.regions[g];
        let form = (label.stand(), label.full < OFF);
        (q < label.off).then(|| self.boxed(g, form, q)).flatten()
    }

    /// Whether the label of region `g` is in the middle, over its nodes: none of them has its name
    /// before it leaves.
    fn is_middle(&self, g: usize) -> bool {
        self.is_on(g) && self.labels.regions[g].stand() == Stand::Middle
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

    /// Whether the label of region `g` fits in the place and in the form `form`, and overlaps no
    /// label: no name below its node later too, for that can go up under it.
    fn fits(&self, g: usize, form: (Stand, bool)) -> bool {
        let Some(rect) = self.boxed(g, form, self.q) else {
            return false;
        };
        let region = |o| o != g && self.region(o).is_some_and(|other| overlap(rect, other));
        let node = |p| {
            let end = self.labels.regions[g].off.min(self.closest + 1);
            let meets = |name: Place| {
                let own = |q| self.boxed(g, form, q);
                (self.q..end).any(|q| own(q).is_some_and(|own| overlap(own, name.at(q))))
            };
            self.beside(p, rect).is_some_and(meets)
        };
        let main = |o| {
            let name = self.boxed_main(o);
            name.is_some_and(|(name, _)| overlap(rect, name.at(self.q)))
        };
        !self.of_regions.any(rect, region)
            && !self.of_nodes.any(rect, node)
            && !self.of_mains.any(rect, main)
    }

    /// The first quarter from `from` on, which is this one or a later one, at which `name`, that
    /// of a node of region `leaf`, may be on: from then on it overlaps no label, and the node is
    /// not under the box of the name of the main node there. For that node, `main`, its own box is not
    /// in the way.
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
        // The label of a region can move: this name asks again at the next quarter.
        let region = |g| {
            let meets = |q| self.region_at(g, q).is_some_and(|r| overlap(r, name.at(q)));
            self.is_on(g) && (self.q..=self.closest).any(meets)
        };
        from + u8::from(from == self.q && self.of_regions.any(name.at(self.q), region))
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
    /// be free; `state` has the one that is known, and gets it. While the label of the region is in the
    /// middle, that says the name.
    fn main_from(&self, state: &AtomicU8, name: Place, g: usize) -> u8 {
        if self.is_middle(g) {
            return self.q + 1;
        }
        let mut from = state.load(Relaxed) - WAITS;
        if from <= self.q {
            from = self.free_from(name, g, true, self.q);
            state.store(WAITS + from, Relaxed);
        }
        from
    }

    /// The first quarter at which region `g` shows what it holds and is as large as its label on the
    /// outline takes; [`OFF`] for none.
    fn may_open(&self, g: usize) -> u8 {
        let (r, open) = (self.content.discs[g].2, self.content.shown.open[g]);
        if g == 0 || self.content.shown.region[g] >= NEVER {
            return OFF;
        }
        let large = quarter(r, OPEN.max(half(self.says[g].edge)));
        Some(large.max(4 * open))
            .filter(|&q| q <= self.closest)
            .unwrap_or(OFF)
    }

    /// Sets from which quarter on a name covers no disc that it may not: of a node, below its own disc
    /// that of any other node, and on a box more than the edge of one of another region; of a region,
    /// on the outline that of any node outside it.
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
            // From which quarter, of `least..next`, on `name` leaves `part` of each of `others` free.
            let from = |least: u8, name: Place, part, others: &dyn Fn(usize, usize) -> bool| {
                let ([x, y, _], wide) = (name.node, name.half + AROUND + DISC + ROUNDING);
                let high = 2.0 * DISC + LINE + ROUNDING;
                let (mut from, mut unit) = (least, pixels(1.0, least));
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
                            let from = from(first, self.name((p, leaf), on_box), part, others);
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
            par::for_each_range(self.says.len(), TASK, |range| {
                for g in range {
                    let least = self.may_open(g);
                    if least >= next || self.outlines[g].load(Relaxed) != least {
                        continue;
                    }
                    let (x, y, r) = content.discs[g];
                    let name = Place {
                        node: [x.into(), f64::from(y) - f64::from(r), 0.0],
                        half: half(self.says[g].edge),
                        on_box: true,
                    };
                    let own = regions.positions(g);
                    let least = least.max(first);
                    let from = from(least, name, 1.0, &|other, _| !own.contains(&other));
                    if from > least {
                        self.outlines[g].store(from, Relaxed);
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
        self.of_regions.clear(self.says.len());
        par::for_each_range(self.says.len(), TASK, |range| {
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
            self.of_mains.clear(self.says.len());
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

    /// Whether the label of region `g` may leave the middle: what the region holds shows, and it is
    /// large.
    fn is_open(&self, g: usize) -> bool {
        let radius = pixels(self.content.discs[g].2.into(), self.q);
        self.q >= 4 * self.content.shown.open[g] && radius >= OPEN
    }

    /// Those of the entities `order` for which `may`, which asks for the state of no other one
    /// of them, is true.
    fn some(&self, order: &[u32], may: impl Fn(&Self, usize) -> bool + Sync) -> Vec<u32> {
        some_of(order, |g| may(self, g as usize)).concat()
    }

    /// Goes through those of the regions `order` for which `may`, which asks for the state of no
    /// other one of them, is true.
    fn each(&mut self, order: &[u32], may: fn(&Self, usize) -> bool, then: fn(&mut Self, usize)) {
        for regions in order.chunks(WAVE) {
            let some = self.some(regions, may);
            some.into_iter().for_each(|g| then(self, g as usize));
        }
    }

    /// Rule 3 for the regions `order`. A label that comes, comes before another goes to the
    /// outline, where it could be in the way.
    fn label_regions(&mut self, order: &[u32]) {
        self.each(order, Self::rises, Self::rise);
        self.each(order, Self::starts, Self::start);
        self.each(order, Self::opens, Self::open);
    }

    /// Rule 3: whether the label of region `g` may go from the middle to the top.
    fn rises(&self, g: usize) -> bool {
        self.is_middle(g) && self.is_open(g)
    }

    fn rise(&mut self, g: usize) {
        let mut label = self.labels.regions[g];
        if self.fits(g, (Stand::Top, label.full < OFF)) {
            label.top = self.q;
            self.change(g, label);
        }
    }

    /// Whether region `g` has no label, and may have one.
    fn waits(&self, g: usize) -> bool {
        let label = &self.labels.regions[g];
        label.on == OFF && self.q < label.off && self.q >= 4 * self.content.shown.region[g]
    }

    /// Rule 3: whether region `g` may get a label inside its disc.
    fn starts(&self, g: usize) -> bool {
        let fits = |stand| self.boxed(g, (stand, false), self.q).is_some();
        self.waits(g) && (fits(Stand::Middle) || self.is_open(g) && fits(Stand::Top))
    }

    /// Whether the main node of region `g` has its name, which a label in the middle would say again.
    fn says_main(&self, g: usize) -> bool {
        let main = self.content.main_node(g);
        main.is_some_and(|p| self.labels.node(p).is_some())
    }

    fn start(&mut self, g: usize) {
        let mut label = self.labels.regions[g];
        label.on = self.q;
        if self.is_open(g) && self.fits(g, (Stand::Top, false)) {
            label.top = self.q;
        } else if self.says_main(g) || !self.fits(g, (Stand::Middle, false)) {
            return;
        }
        self.set(g, label);
    }

    /// Rule 3: whether region `g` may have its label on the outline, and has it not there.
    fn opens(&self, g: usize) -> bool {
        let stays = self.is_on(g) && self.labels.regions[g].stand() != Stand::Edge;
        self.q >= self.outlines[g].load(Relaxed) && (stays || self.waits(g))
    }

    fn open(&mut self, g: usize) {
        if !self.fits(g, (Stand::Edge, false)) {
            return;
        }
        let mut label = self.labels.regions[g];
        label.on = label.on.min(self.q);
        label.edge = self.q;
        // What it got at this quarter it never had.
        for from in [&mut label.top, &mut label.full] {
            if *from == self.q {
                *from = OFF;
            }
        }
        self.change(g, label);
    }

    /// Whether the label of region `g` has a long form, not there yet, and room for it.
    fn lengthens(&self, g: usize) -> bool {
        let label = &self.labels.regions[g];
        label.full == OFF
            && self.says[g].rows > 1
            && label.stand() != Stand::Edge
            && self.is_on(g)
            && self.boxed(g, (label.stand(), true), self.q).is_some()
    }

    /// Rule 4: the long form for the label of region `g`.
    fn lengthen(&mut self, g: usize) {
        let mut label = self.labels.regions[g];
        if self.fits(g, (label.stand(), true)) {
            label.full = self.q;
            self.change(g, label);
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

    /// Puts `label` in the place of that of region `g`.
    fn change(&mut self, g: usize, label: Label) {
        if let Some(before) = self.region(g) {
            self.of_regions.take(g, point(before));
        }
        self.set(g, label);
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
    let names = name_widths(content, memory)?;
    let says = {
        let mut says = array(memory, "map labels", count_regions, |_| Says::default())?;
        for (g, own) in whole_mut(&mut says).iter_mut().enumerate().skip(1) {
            *own = content.says(g)?;
        }
        says
    };
    // Those that say a name come before those that say a number alone.
    let order = {
        let mut order = array(memory, "map labels", count_regions - 1, |g| id(g + 1))?;
        let key = |&g: &u32| {
            let g = g as usize;
            let size = std::cmp::Reverse(regions.nodes[g]);
            (!says[g].is_named, regions.depth[g], size, g)
        };
        whole_mut(&mut order).sort_unstable_by_key(key);
        order
    };
    let count_named = whole(&order).partition_point(|&g| says[g as usize].is_named);
    let widest = |of: &mut dyn Iterator<Item = u16>| half(of.max().unwrap_or(0));
    let of_nodes = widest(&mut names.iter().copied());
    let of_regions = widest(&mut says.iter().flat_map(|s| [s.short, s.full, s.edge]));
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
            on: OFF,
            full: OFF,
            top: OFF,
            edge: OFF,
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
    let of_lines = 2.0 * (LINE + AROUND);
    let (of_regions, of_nodes) = (of_regions + AROUND, of_nodes + AROUND);
    let below = [of_nodes, 0.0, DISC + LINE];
    let mut choice = Choice {
        content,
        of_regions: Cells::new(memory, count_regions, [of_regions, 0.0, of_lines])?,
        of_nodes: Cells::new(memory, names.len(), below)?,
        of_mains: Cells::new(memory, count_regions, [of_nodes.max(DISC), DISC, DISC])?,
        outlines: array(memory, "map labels", count_regions, |_| AtomicU8::new(OFF))?,
        says,
        names,
        labels,
        q: 0,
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
    for g in 1..count_regions {
        choice.outlines[g].store(choice.may_open(g), Relaxed);
    }
    choice.ban()?;
    for q in 0..=choice.closest {
        go_on(content.stop)?;
        choice.q = q;
        choice.stay();
        let mains = &whole(&mains)[..count_mains];
        for regions in mains.chunks(WAVE) {
            choice.lower_mains(regions);
        }
        let (named, others) = whole(&order).split_at(count_named);
        choice.label_regions(named);
        for regions in mains.chunks(WAVE) {
            choice.name_mains(regions);
        }
        choice.label_regions(others);
        for nodes in whole(&nodes).chunks(WAVE) {
            go_on(content.stop)?;
            choice.name_nodes(nodes, &mut wave);
        }
        choice.each(whole(&order), Choice::lengthens, Choice::lengthen);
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

const _: () =
    assert!(LAST_QUARTER < WAITS && LAST_QUARTER + 1 < OFF - WAITS && size_of::<Says>() == 8);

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

#[cfg(test)]
mod tests {
    use super::*;

    /// What the tasks find in a wave, and the same all together, fit what is counted for them, also
    /// where the room of a task has just doubled; and a task less would not do.
    #[test]
    fn a_wave_holds_no_more_than_is_counted_for_it() {
        for len in [0, 1000, TASK.get(), WAVE] {
            let order: Vec<u32> = (0..len).map(id).collect();
            let held = |least: u32| {
                let found = some_of(&order, |g| g % id(TASK.get()) >= least);
                let each: usize = found.iter().map(Vec::capacity).sum();
                widen(size_of::<u32>() * (each + found.concat().len()))
            };
            let most = [0, 1, 511, 512, 1023].map(held).into_iter().max();
            let counted = entity_bytes(len);
            assert!(most <= Some(counted), "{len}: {most:?} of {counted}");
            assert!(
                most > counted.checked_sub(1 << 13),
                "{len}: {most:?} of {counted}"
            );
        }
    }

    /// The table of § 3.4: 8 pixels are between the parts on the outline.
    #[test]
    fn a_label_is_as_wide_as_its_words() {
        let of = |short, full, edge: [&str; 2]| {
            let beside = width(edge[0]) + 128 + count_width(edge[1]);
            [short, full, beside]
        };
        let own = |says: Says| [says.short, says.full, says.edge];
        let name = "web.example.org";
        let edge = [name, "54,831"];
        assert_eq!(
            own(Says::of(name, 0, 54_831)),
            of(width(name), width(name), edge)
        );
        assert_eq!(
            own(Says::of("ann", 0, 54_831)),
            of(
                count_width("54,831"),
                count_width("54,831 nodes"),
                ["ann", "54,831"]
            )
        );
        let edge = ["2,731 groups", "17,625"];
        assert_eq!(
            own(Says::of("", 2731, 17_625)),
            of(count_width("groups"), width("2,731 small groups"), edge)
        );
        assert_eq!(own(Says::of("", 0, 48_391)), [width("48,391 nodes"); 3]);
        let edge = ["1 group", "1"];
        assert_eq!(
            own(Says::of("", 1, 1)),
            of(count_width("group"), width("1 small group"), edge)
        );
    }
}
