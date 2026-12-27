// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels at each quarter of a zoom (§ 3.4): which lines each region has, and which nodes
//! have their name.
//!
//! The rule is a greedy one over an order of all entities, quarter after quarter. The regions are few
//! and go one by one. The nodes go in waves: the threads drop those whose box overlaps one that
//! is there, and what is left goes one by one. So the labels are those of one thread.
//!
//! Two names that overlap at one quarter do so until one at which they are apart, and from then
//! on they do not. So a node whose box overlaps other names is looked at again only when all
//! these are apart from it.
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

/// Entities by the cell of the point that their box hangs on: the middle of its upper side.
struct Cells {
    /// The first entity of the cells of each slot, in the first `slots`.
    first: NodeArray<AtomicU32>,
    slots: usize,
    /// The next entity in the cell of each.
    next: NodeArray<AtomicU32>,
    /// Half the width of the widest box, and the height of the highest.
    half: f64,
    height: f64,
    /// A length in the pixels of the cells, for one in those of this quarter.
    scale: f64,
}

impl Cells {
    fn new(memory: &Memory, entities: usize, half: f64, height: f64) -> Result<Self, BuildError> {
        let len = Self::len(entities);
        Ok(Self {
            first: array(memory, "map labels", len, |_| AtomicU32::new(END))?,
            slots: len,
            next: array(memory, "map labels", entities, |_| AtomicU32::new(END))?,
            half: half.max(1.0) + ROUNDING,
            height: height + ROUNDING,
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

    /// The cell of a point: as wide as the widest box, and as high as the highest.
    fn cell(&self, x: f64, y: f64) -> (i64, i64) {
        #[allow(clippy::cast_possible_truncation)]
        let of = |v: f64, size: f64| (v * self.scale / size).floor() as i64;
        (of(x, 2.0 * self.half), of(y, self.height))
    }

    fn slot(&self, (x, y): (i64, i64)) -> usize {
        let mixed = (x.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64.cast_signed()) ^ y)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93_u64.cast_signed())
            .cast_unsigned();
        index(mixed >> 32) & (self.slots - 1)
    }

    /// Adds `entity`, whose box is `rect`. Threads may add at once.
    fn add(&self, entity: usize, rect: Rect) {
        let slot = self.slot(self.cell(f64::midpoint(rect[0], rect[1]), rect[2]));
        let before = self.first[slot].swap(id(entity), Relaxed);
        self.next[entity].store(before, Relaxed);
    }

    /// Takes `entity` out, whose box was `rect`.
    fn take(&self, entity: usize, rect: Rect) {
        let slot = self.slot(self.cell(f64::midpoint(rect[0], rect[1]), rect[2]));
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

    /// Whether the box, given by `of`, of an entity that is here overlaps `rect`; `of` gives
    /// `None` for one that does not count.
    fn any(&self, rect: Rect, mut of: impl FnMut(usize) -> Option<Rect>) -> bool {
        let (left, top) = self.cell(rect[0] - self.half, rect[2] - self.height);
        let (right, bottom) = self.cell(rect[1] + self.half, rect[3]);
        for x in left..=right {
            for y in top..=bottom {
                let mut at = self.first[self.slot((x, y))].load(Relaxed);
                while at != END {
                    if of(at as usize).is_some_and(|other| overlap(rect, other)) {
                        return true;
                    }
                    at = self.next[at as usize].load(Relaxed);
                }
            }
        }
        false
    }
}

/// The bytes of a wave of a map of `nodes` nodes and `regions` regions: the boxes of its nodes
/// and their cells, and its entities, twice.
pub(super) fn wave_bytes(nodes: usize, regions: usize) -> u64 {
    let [nodes, all] = [nodes, nodes.max(regions)].map(|len| len.min(WAVE));
    let of_nodes = nodes * (size_of::<Rect>() + 4) + 4 * Cells::len(nodes);
    widen(of_nodes) + entity_bytes(all)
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
    of_regions: Cells,
    of_nodes: Cells,
    q: u8,
    /// The last quarter at which a line may come on: the tiles have none that comes later.
    last: u8,
}

/// The half of a width in pixels.
fn half(width: u16) -> f64 {
    f64::from(width) / f64::from(2 * PARTS)
}

/// The box at quarter `q` of a name that hangs on a point.
fn name([x, y, half]: [f64; 3], q: u8) -> Rect {
    let [x, y] = [x, y].map(|d| pixels(d, q));
    [x - half, x + half, y, y + LINE]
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

    /// The lowest point of the node at map position `p`, and half the width of its name.
    fn below(&self, p: usize) -> [f64; 3] {
        let places = self.content.places;
        let [x, y] = places.centres[p].map(f64::from);
        let r = places.radius[self.content.regions.home(p)];
        [x, y + f64::from(r), half(self.names[p])]
    }

    /// The box of the name of the node at map position `p`.
    fn node(&self, p: usize) -> Rect {
        name(self.below(p), self.q)
    }

    /// The same, for one that is over or under `rect`; its height on the map takes longer to
    /// find.
    fn node_near(&self, p: usize, rect: Rect) -> Option<Rect> {
        let (x, half) = (self.content.places.centres[p][0], half(self.names[p]));
        let x = pixels(x.into(), self.q);
        (x - half < rect[1] && rect[0] < x + half).then(|| self.node(p))
    }

    /// Whether `rect`, a box of region `own`, overlaps no other.
    fn free(&self, rect: Rect, own: usize) -> bool {
        let of = |g| (g != own).then(|| self.region(g)).flatten();
        !self.of_regions.any(rect, of) && !self.of_nodes.any(rect, |p| self.node_near(p, rect))
    }

    /// The first quarter from this one on at which the box of the name of the node at map
    /// position `p` may overlap none: this one, when it does not now.
    fn free_from(&self, p: usize) -> u8 {
        let (own, mut from) = (self.below(p), self.q);
        let rect = name(own, self.q);
        self.of_nodes.any(rect, |other| {
            if self
                .node_near(other, rect)
                .is_some_and(|o| overlap(rect, o))
            {
                let other = self.below(other);
                let apart = |q: &u8| !overlap(name(own, *q), name(other, *q));
                let apart = (from.max(self.q + 1)..=LAST_QUARTER).find(apart);
                from = apart.unwrap_or(LAST_QUARTER + 1);
            }
            None
        });
        let region = || self.of_regions.any(rect, |g| self.region(g));
        from + u8::from(from == self.q && region())
    }

    /// The boxes of the labels that stay on at this quarter.
    fn stay(&mut self) {
        self.of_regions.clear(self.lines.len());
        par::for_each_range(self.lines.len(), TASK, |range| {
            for g in range {
                if let Some(rect) = self.region(g) {
                    self.of_regions.add(g, rect);
                }
            }
        });
        self.of_nodes.scale = pixels(1.0, self.q / 4 * 4) / pixels(1.0, self.q);
        if self.q.is_multiple_of(4) {
            self.of_nodes.clear(self.names.len());
            par::for_each_range(self.names.len(), TASK, |range| {
                for p in range.filter(|&p| self.labels.node(p).is_some()) {
                    self.of_nodes.add(p, self.node(p));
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

    /// Those of the regions `order` for which `may`, which asks for no other region, is true.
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
        self.of_regions.take(g, before);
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

    /// Rule 3 for the nodes at the map positions `nodes`, in their order.
    fn names(&self, nodes: &[u32], wave: &mut Wave) {
        let state = |p: u32| &self.labels.nodes[p as usize];
        let free = par::map_ranges(nodes.len(), TASK, |r| {
            let some = nodes[r].iter().copied().filter(|&p| {
                if !(WAITS..=WAITS + self.q).contains(&state(p).load(Relaxed)) {
                    return false;
                }
                let from = self.free_from(p as usize);
                state(p).store(WAITS + from, Relaxed);
                from == self.q
            });
            some.collect::<Vec<u32>>()
        });
        let free = free.concat();
        let boxes = &mut whole_mut(&mut wave.boxes)[..free.len()];
        par::for_each_chunk_mut(boxes, TASK, |first, chunk| {
            for (rect, &p) in chunk.iter_mut().zip(&free[first..]) {
                *rect = self.node(p as usize);
            }
        });
        // Of these, each that overlaps none of those before it.
        wave.cells.clear(free.len());
        for (i, (&p, &rect)) in free.iter().zip(&*boxes).enumerate() {
            if !wave.cells.any(rect, |other| Some(boxes[other])) {
                state(p).store(self.q, Relaxed);
                wave.cells.add(i, rect);
            }
        }
        par::for_each_range(free.len(), TASK, |range| {
            for i in range.filter(|&i| state(free[i]).load(Relaxed) < WAITS) {
                self.of_nodes.add(free[i] as usize, boxes[i]);
            }
        });
    }

    fn set(&mut self, g: usize, label: Label) {
        self.labels.regions[g] = label;
        if let Some(rect) = self.region(g) {
            self.of_regions.add(g, rect);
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
        of_regions: Cells::new(memory, count_regions, of_regions, LINE * (MOST + 1) as f64)?,
        of_nodes: Cells::new(memory, names.len(), of_nodes, LINE)?,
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
        cells: Cells::new(memory, most, of_nodes, LINE)?,
    };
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
        for nodes in whole(&nodes).chunks(WAVE) {
            go_on(content.stop)?;
            choice.names(nodes, &mut wave);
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
