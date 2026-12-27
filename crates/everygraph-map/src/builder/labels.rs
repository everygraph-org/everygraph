// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels of each zoom (§ 3.4): which lines each region has, and which nodes have their
//! name.
//!
//! The rule is a greedy one over an order of all entities, zoom after zoom. The regions are few
//! and go one by one. The nodes go in waves: the threads drop those whose box overlaps one that
//! is there, and what is left goes one by one. So the labels are those of one thread.
//!
//! The boxes that are on are found by the point that they hang on, in a table of cells that a
//! hash of the cell's place finds. An entity is in one cell: a search visits every cell in which
//! the point of an overlapping box may be.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use everygraph_core::{Memory, NodeArray, index, par};

use super::frame::{Places, Regions, id};
use super::links::Degrees;
use super::runs::locked;
use super::shown::{RULE, Shown};
use super::text::{PARTS, count, cut, short, width};
use super::{BuildError, Name, Stop, go_on};
use crate::array::{array, whole, whole_mut};
use crate::egmap::RegionKind;
use crate::egmap::TILE_PX;
use crate::egmap::geometry::{Disc, NEVER, size};
use crate::egmap::members::{MOST, NONE};

/// The height of a line, the space above a label at the top of a disc, and the least radius of
/// a region that has one there, in pixels.
const LINE: f64 = 14.0;
const ABOVE: f64 = 6.0;
const TOP: f64 = 60.0;
/// Nodes that a wave looks at, and those of a task.
const WAVE: usize = 1 << 17;
const TASK: NonZeroUsize = NonZeroUsize::new(1 << 10).expect("not zero");
/// Nodes of a block whose order is found together, and the classes of the degrees of one depth.
pub(super) const BLOCK: usize = 1 << 16;
pub(super) const CLASSES: usize = u64::BITS as usize + 1;
/// No entity follows in a cell.
const END: u32 = u32::MAX;

/// The label of a region.
#[derive(Clone, Copy, Debug)]
pub(super) struct Label {
    /// The first zoom of each line, from the top; [`NEVER`] for one that is never on.
    pub(super) lines: [u8; MOST],
    /// The first zoom at which it stands at the top of its disc.
    pub(super) top: u8,
}

/// The labels of a map.
pub(super) struct Labels {
    pub(super) regions: NodeArray<Label>,
    /// The first zoom of the name of each node, by map position; above [`NEVER`] for one that
    /// never is on the map.
    nodes: NodeArray<u8>,
}

impl Labels {
    /// The first zoom at which the name of the node at map position `p` is on the map.
    pub(super) fn node(&self, p: usize) -> Option<u8> {
        Some(self.nodes[p]).filter(|&z| z < NEVER)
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
    first: NodeArray<AtomicU32>,
    /// The next entity in the cell of each.
    next: NodeArray<AtomicU32>,
    /// Half the width of the widest box, and the height of the highest.
    half: f64,
    height: f64,
}

impl Cells {
    fn new(memory: &Memory, entities: usize, half: f64, height: f64) -> Result<Self, BuildError> {
        let len = Self::len(entities);
        Ok(Self {
            first: array(memory, "map labels", len, |_| AtomicU32::new(END))?,
            next: array(memory, "map labels", entities, |_| AtomicU32::new(END))?,
            half: half.max(1.0),
            height,
        })
    }

    /// The cells of a table for `entities` entities, of which few have a label.
    fn len(entities: usize) -> usize {
        (entities / 4).max(64).next_power_of_two()
    }

    fn clear(&mut self) {
        par::for_each_chunk_mut(whole_mut(&mut self.first), TASK, |_, chunk| {
            chunk.iter_mut().for_each(|c| *c.get_mut() = END);
        });
    }

    /// The cell of a point: twice as wide as half the widest box, and as high as the highest.
    fn cell(&self, x: f64, y: f64) -> (i64, i64) {
        #[allow(clippy::cast_possible_truncation)]
        let of = |v: f64, size: f64| (v / size).floor() as i64;
        (of(x, 2.0 * self.half), of(y, self.height))
    }

    fn slot(&self, (x, y): (i64, i64)) -> usize {
        let mixed = (x.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64.cast_signed()) ^ y)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93_u64.cast_signed())
            .cast_unsigned();
        index(mixed >> 32) & (self.first.len() - 1)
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
    fn any(&self, rect: Rect, of: impl Fn(usize) -> Option<Rect>) -> bool {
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

/// The widths of the lines of a region, as [`width`] gives them, and that of its count.
#[derive(Clone, Copy, Debug, Default)]
struct Widths {
    lines: [u16; MOST],
    /// How many lines it has.
    len: u8,
    count: u16,
}

/// The state of the choice at one zoom.
struct Choice<'a> {
    content: &'a Content<'a>,
    widths: NodeArray<Widths>,
    /// The width of the name of each node, by map position.
    names: NodeArray<u16>,
    labels: Labels,
    of_regions: Cells,
    of_nodes: Cells,
    z: u8,
    scale: f64,
}

/// The half of a width in pixels.
fn half(width: u16) -> f64 {
    f64::from(width) / f64::from(2 * PARTS)
}

impl Choice<'_> {
    /// The box of `lines` lines of region `g` and its count, at the top or the centre of its
    /// disc, if it fits there.
    fn boxed(&self, g: usize, lines: usize, top: bool) -> Option<Rect> {
        let widths = &self.widths[g];
        let half = half(
            widths.lines[..lines]
                .iter()
                .fold(widths.count, |w, &l| w.max(l)),
        );
        let high = LINE * f64::from(id(lines + 1));
        let disc = self.content.discs[g];
        let [x, y, r] = [disc.0, disc.1, disc.2].map(|v| f64::from(v) * self.scale);
        let (fits, y0) = if top {
            (half <= 0.625 * r, y - r + ABOVE)
        } else {
            (half * half + high * high / 4.0 <= r * r, y - high / 2.0)
        };
        fits.then_some([x - half, x + half, y0, y0 + high])
    }

    /// The box of the label of region `g`, if one is on.
    fn region(&self, g: usize) -> Option<Rect> {
        let label = &self.labels.regions[g];
        let lines = label.lines.iter().take_while(|&&z| z < NEVER).count();
        let on = lines > 0 && self.z < size(self.content.discs[g].2, RULE.label_off_px);
        on.then(|| self.boxed(g, lines, label.top < NEVER))
            .flatten()
    }

    /// The box of the name of the node at map position `p`.
    fn node(&self, p: usize) -> Rect {
        let content = self.content;
        let leaf = content.regions.home(p);
        let ([x, y], r) = (content.places.centres[p], content.places.radius[leaf]);
        let (x, y) = (
            f64::from(x) * self.scale,
            (f64::from(y) + f64::from(r)) * self.scale,
        );
        let half = half(self.names[p]);
        [x - half, x + half, y, y + LINE]
    }

    /// Whether `rect`, a box of region `own`, or of a node for `None`, overlaps no other.
    fn free(&self, rect: Rect, own: Option<usize>) -> bool {
        let of = |g| if Some(g) == own { None } else { self.region(g) };
        !self.of_regions.any(rect, of) && !self.of_nodes.any(rect, |p| Some(self.node(p)))
    }

    /// The boxes of the labels that stay on at this zoom.
    fn stay(&mut self) {
        self.of_regions.clear();
        self.of_nodes.clear();
        for g in 1..self.widths.len() {
            if let Some(rect) = self.region(g) {
                self.of_regions.add(g, rect);
            }
        }
        let names = whole(&self.labels.nodes);
        par::for_each_range(names.len(), TASK, |range| {
            for p in range.filter(|&p| names[p] < NEVER) {
                self.of_nodes.add(p, self.node(p));
            }
        });
    }

    /// Whether region `g` may have its label at the top at this zoom.
    fn tops(&self, g: usize) -> bool {
        let radius = f64::from(self.content.discs[g].2) * self.scale;
        self.z >= self.content.shown.open[g] && radius >= TOP
    }

    /// Whether `lines` lines of region `g` fit, and overlap no label.
    fn fits(&self, g: usize, lines: usize, top: bool) -> bool {
        self.boxed(g, lines, top)
            .is_some_and(|r| self.free(r, Some(g)))
    }

    /// Rule 2: the label of region `g`, if it has one, goes to the top, and gets more lines.
    fn grow(&mut self, g: usize) {
        let Some(before) = self.region(g) else {
            return;
        };
        let mut label = self.labels.regions[g];
        let on = label.lines.iter().take_while(|&&z| z < NEVER).count();
        if label.top == NEVER && self.tops(g) && self.fits(g, on, true) {
            label.top = self.z;
        }
        for line in on..self.widths[g].len.into() {
            if !self.fits(g, line + 1, label.top < NEVER) {
                break;
            }
            label.lines[line] = self.z;
        }
        self.of_regions.take(g, before);
        self.set(g, label);
    }

    /// Rule 3: a label for region `g`, if it has none and may have one.
    fn start(&mut self, g: usize) {
        let mut label = self.labels.regions[g];
        let off = size(self.content.discs[g].2, RULE.label_off_px);
        if label.lines[0] < NEVER || self.content.shown.region[g] > self.z || self.z >= off {
            return;
        }
        let all = 1..=usize::from(self.widths[g].len);
        let tops = all
            .clone()
            .rev()
            .filter(|_| self.tops(g))
            .map(|lines| (lines, true));
        let mut ways = tops.chain(all.rev().map(|lines| (lines, false)));
        if let Some((lines, top)) = ways.find(|&(lines, top)| self.fits(g, lines, top)) {
            label.lines[..lines].fill(self.z);
            if top {
                label.top = self.z;
            }
            self.set(g, label);
        }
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
    let widths = line_widths(content, memory)?;
    let widest = |of: &mut dyn Iterator<Item = u16>| half(of.max().unwrap_or(0));
    let of_nodes = widest(&mut names.iter().copied());
    let of_regions = widest(
        &mut widths
            .iter()
            .flat_map(|w| w.lines.into_iter().chain([w.count])),
    );
    let nodes = node_order(content, memory)?;
    let labels = Labels {
        regions: array(memory, "map labels", count_regions, |_| Label {
            lines: [NEVER; MOST],
            top: NEVER,
        })?,
        // Above NEVER by the first zoom that draws the node, until its name is on.
        nodes: {
            let mut zooms = array(memory, "map labels", names.len(), |_| 0_u8)?;
            par::for_each_chunk_mut(whole_mut(&mut zooms), TASK, |first, chunk| {
                let homes = regions.homes(first..first + chunk.len());
                for (zoom, (_, leaf)) in chunk.iter_mut().zip(homes) {
                    *zoom = NEVER + 1 + shown.nodes[leaf];
                }
            });
            zooms
        },
    };
    let mut choice = Choice {
        content,
        of_regions: Cells::new(memory, count_regions, of_regions, LINE * (MOST + 1) as f64)?,
        of_nodes: Cells::new(memory, names.len(), of_nodes, LINE)?,
        widths,
        names,
        labels,
        z: 0,
        scale: 0.0,
    };
    for z in 0..=shown.deepest {
        go_on(content.stop)?;
        choice.z = z;
        choice.scale = f64::from(TILE_PX) * f64::from(1_u32 << z);
        choice.stay();
        order.iter().for_each(|&g| choice.grow(g as usize));
        order.iter().for_each(|&g| choice.start(g as usize));
        for wave in whole(&nodes).chunks(WAVE) {
            go_on(content.stop)?;
            let drawn = |p: usize| (NEVER + 1..=NEVER + 1 + z).contains(&choice.labels.nodes[p]);
            let free = par::map_ranges(wave.len(), TASK, |r| {
                let some = wave[r].iter().copied().filter(|&p| {
                    let p = p as usize;
                    drawn(p) && choice.free(choice.node(p), None)
                });
                some.collect::<Vec<u32>>()
            });
            let first = free.iter().find_map(|part| part.first()).copied();
            for p in free.into_iter().flatten() {
                let rect = choice.node(p as usize);
                // The first of the wave has only those before the wave around it.
                if Some(p) == first || !choice.of_nodes.any(rect, |q| Some(choice.node(q))) {
                    choice.labels.nodes[p as usize] = z;
                    choice.of_nodes.add(p as usize, rect);
                }
            }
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

/// The widths of the lines of each region.
fn line_widths(content: &Content<'_>, memory: &Memory) -> Result<NodeArray<Widths>, BuildError> {
    let count_regions = content.regions.count();
    let mut widths = array(memory, "map labels", count_regions, |_| Widths::default())?;
    for (g, all) in whole_mut(&mut widths).iter_mut().enumerate().skip(1) {
        for line in 0..MOST {
            let Some(text) = content.line(g, line)? else {
                break;
            };
            all.lines[line] = width(&text);
            all.len += 1;
        }
        all.count = width(&count(content.regions.nodes[g].into()));
    }
    Ok(widths)
}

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
