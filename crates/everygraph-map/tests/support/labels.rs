// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels of a map (§ 3.4), as the text says them: each box against each other.

use std::cmp::Reverse;

use everygraph_map::egmap::{Region, RegionKind};

use super::tree::{Shown, Tree};
use super::{Disc, RULE};

/// The advance widths of the viewer's fonts, as the builder has them.
#[path = "../../src/builder/text/table.rs"]
mod widths;

/// The short form of a name.
pub fn short(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let part = |range: std::ops::Range<usize>| chars[range].iter().collect::<String>();
    match chars.len() {
        0..=24 => name.into(),
        _ if name.contains(' ') => part(0..23).trim_end_matches(' ').to_owned() + "…",
        n => part(0..6) + "…" + &part(n - 4..n),
    }
}

/// The name of a node in a tile: at most 120 bytes (§ 3.3).
pub fn cut(name: &str) -> String {
    if name.len() <= 120 {
        return name.into();
    }
    let end = (0..=117).rev().find(|&i| name.is_char_boundary(i));
    name[..end.unwrap_or(0)].to_owned() + "…"
}

/// What the label of a region says: rows, or on the outline parts of one row, each with whether it
/// is a number in the font of numbers.
#[derive(Clone, Debug, Default)]
pub struct Says {
    pub short: Vec<(String, bool)>,
    /// None where the short form says all.
    pub full: Vec<(String, bool)>,
    pub edge: Vec<(String, bool)>,
    /// Whether it says a name.
    pub is_named: bool,
}

impl Says {
    /// That of a region with the short name `name`, or which stands for `merged` small regions.
    pub fn of(name: &str, merged: u32, nodes: u64) -> Self {
        let number = |n: u64, what: &str| {
            let many = if n == 1 { "" } else { "s" };
            format!("{} {what}{many}", count(n))
        };
        let text = |text: &str| (text.to_owned(), false);
        let (bare, worded) = ((count(nodes), true), (number(nodes, "node"), true));
        let [short, full, edge] = match (name, merged) {
            ("", 0) => [vec![text(&worded.0)], vec![], vec![text(&worded.0)]],
            ("", _) => {
                let small = u64::from(merged);
                let word = if small == 1 { "group" } else { "groups" };
                [
                    vec![text(&count(small)), (word.to_owned(), true)],
                    vec![text(&number(small, "small group")), worded],
                    vec![text(&number(small, "group")), bare],
                ]
            }
            _ => [
                vec![text(name), bare.clone()],
                vec![text(name), worded],
                vec![text(name), bare],
            ],
        };
        Self {
            short,
            full,
            edge,
            is_named: !name.is_empty(),
        }
    }
}

/// Where the label of a region is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    Middle,
    Top,
    Edge,
}

/// What each region says, and the short name of each node.
pub struct Texts {
    pub regions: Vec<Says>,
    pub nodes: Vec<String>,
}

/// The pixels of a length `d` of the map at quarter `q` of a zoom.
pub fn pixels(d: f64, q: u8) -> f64 {
    let step = [
        0x3FF0_0000_0000_0000,
        0x3FF3_06FE_0A31_B715,
        0x3FF6_A09E_667F_3BCD,
        0x3FFA_E89F_995A_D3AD,
    ][usize::from(q % 4)];
    (d * f64::from_bits(step)) * 256.0 * f64::from(1_u32 << (q / 4))
}

/// The first quarter at which the label of `g` is off, in a map of `nodes` nodes; `None` when it
/// never is.
pub fn ends(g: &Region, nodes: u64) -> Option<u8> {
    let large = (0..=80).find(|&q| pixels(g.r.into(), q) >= RULE.label_off_px);
    let empty = g.kind == RegionKind::Subcommunity || g.nodes == 1 || g.nodes == nodes;
    let nodes = g.z_nodes.filter(|_| empty).map(|z| 4 * z);
    large.into_iter().chain(nodes).min()
}

/// The label of a region: the first quarter of each thing about it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Label {
    pub on: Option<u8>,
    pub full: Option<u8>,
    pub top: Option<u8>,
    pub edge: Option<u8>,
    pub off: Option<u8>,
}

impl Label {
    /// That of the record of a region.
    pub fn of(g: &Region) -> Self {
        Self {
            on: g.z_on,
            full: g.z_full,
            top: g.z_top,
            edge: g.z_edge,
            off: g.z_off,
        }
    }

    /// That record with this label.
    pub fn put(&self, g: Region) -> Region {
        Region {
            z_on: self.on,
            z_full: self.full,
            z_top: self.top,
            z_edge: self.edge,
            z_off: self.off,
            ..g
        }
    }

    /// Where it is at quarter `q`, and whether in its long form; `None` when it is not on.
    pub fn at(&self, q: u8) -> Option<(Stand, bool)> {
        let from = |at: Option<u8>| at.is_some_and(|at| at <= q);
        let stand = match (from(self.edge), from(self.top)) {
            (true, _) => Stand::Edge,
            (_, true) => Stand::Top,
            _ => Stand::Middle,
        };
        (from(self.on) && self.off.is_none_or(|off| q < off)).then(|| (stand, from(self.full)))
    }
}

pub struct Labels {
    pub regions: Vec<Label>,
    /// From which quarter each node has its name, and from which it stands below the disc.
    pub nodes: Vec<[Option<u8>; 2]>,
}

/// Left, right, top and bottom, in pixels.
pub type Rect = [f64; 4];

/// The width of a name, in the wider of the fonts that the viewer may take for it, and at least
/// one pixel a byte.
pub fn width(text: &str) -> f64 {
    let em = |c: char| {
        let widths = widths::INTER.iter().find_map(|&(first, widths)| {
            widths
                .get((c as usize).checked_sub(first as usize)?)
                .copied()
        });
        u64::from(widths.unwrap_or(1000))
    };
    let names: u64 = text.chars().map(em).sum();
    let numbers = if text.chars().any(|c| c.is_ascii_digit()) && !text.contains(' ') {
        u64::from(widths::MONO) * text.chars().count() as u64
    } else {
        0
    };
    // 12 pixels, in sixteenths of one, rounded up.
    let drawn = (names.max(numbers) * 12 * 16).div_ceil(1000);
    (drawn as f64 / 16.0).max(text.len() as f64)
}

/// The number of the nodes as a label has it.
pub fn count(nodes: u64) -> String {
    let digits = nodes.to_string();
    let groups: Vec<&[u8]> = digits.as_bytes().rchunks(3).rev().collect();
    String::from_utf8(groups.join(&b',')).unwrap()
}

/// What a label takes around its text: 2 pixels that the viewer draws, and half of the 2 that are
/// free between two labels.
const AROUND: f64 = 3.0;

/// The width of a row, or of a part of one: a number in the font of numbers, or a name.
fn row_width((text, is_number): &(String, bool)) -> f64 {
    if *is_number {
        (u64::from(widths::MONO) * text.len() as u64 * 12 * 16).div_ceil(1000) as f64 / 16.0
    } else {
        width(text)
    }
}

/// What a label that says `says` takes at `stand` of a region, in its long form if `is_full`, if it
/// fits there, where `px` gives the pixels of a length.
pub fn boxed(
    disc: Disc,
    px: &dyn Fn(f64) -> f64,
    says: &Says,
    stand: Stand,
    is_full: bool,
) -> Option<Rect> {
    let (rows, count) = match stand {
        Stand::Edge => (&says.edge, 1),
        _ if is_full => (&says.full, says.full.len()),
        _ => (&says.short, says.short.len()),
    };
    let widths = rows.iter().map(row_width);
    let w = if stand == Stand::Edge {
        widths.sum::<f64>() + 8.0 * (rows.len() - 1) as f64
    } else {
        widths.fold(0.0, f64::max)
    };
    let h = 14.0 * count as f64;
    let (y, r) = (f64::from(disc.1), f64::from(disc.2));
    let (x, high) = (px(disc.0.into()), px(y - r));
    let (y, r) = (px(y), px(r));
    let (fits, y0) = match stand {
        Stand::Middle => {
            // With the 2 pixels that the viewer draws around them.
            let (dx, dy) = (w / 2.0 + 2.0, h / 2.0 + 2.0);
            (dx * dx + dy * dy <= r * r, y - h / 2.0)
        }
        Stand::Top => (w <= 1.25 * r, high + 6.0),
        Stand::Edge => (w <= 2.0 * r, high - 7.0),
    };
    let w = w / 2.0 + AROUND;
    fits.then_some([x - w, x + w, y0 - AROUND, y0 + h + AROUND])
}

/// What the name `text` of a node takes, below its disc or `on_box` on it, where `px` gives the
/// pixels of a length.
pub fn name(disc: Disc, px: &dyn Fn(f64) -> f64, text: &str, on_box: bool) -> Rect {
    let w = width(text) / 2.0 + AROUND;
    let (x, y) = (px(disc.0.into()), px(disc.1.into()));
    let below = y + px(disc.2.into()).min(14.0);
    if on_box {
        let h = 7.0 + AROUND;
        [x - w, x + w, y - h, y + h]
    } else {
        [x - w, x + w, below, below + 14.0]
    }
}

/// That in all views from quarter `q` up to the next, in the pixels of `q`.
pub fn name_from(disc: Disc, q: u8, text: &str, on_box: bool) -> Rect {
    let px = |d: f64| pixels(d, q);
    let mut rect = name(disc, &px, text, on_box);
    if !on_box {
        rect[2] = px(disc.1.into()) + px(disc.2.into()).min(11.75);
    }
    rect
}

/// Whether `rect` covers a part of the disc of a node, where `px` gives the pixels of a length.
pub fn covers(rect: Rect, disc: Disc, px: &dyn Fn(f64) -> f64) -> bool {
    enters(rect, disc, px, 1.0)
}

/// Whether `rect` comes nearer to the centre of that disc than `part` of its radius.
pub fn enters(rect: Rect, disc: Disc, px: &dyn Fn(f64) -> f64, part: f64) -> bool {
    let (x, y) = (px(disc.0.into()), px(disc.1.into()));
    // The nearest point of the box.
    let (dx, dy) = (x - x.clamp(rect[0], rect[1]), y - y.clamp(rect[2], rect[3]));
    let r = px(disc.2.into()).min(14.0) * part;
    dx * dx + dy * dy < r * r
}

pub fn overlap(a: Rect, b: Rect) -> bool {
    a[0] < b[1] && b[0] < a[1] && a[2] < b[3] && b[2] < a[3]
}

impl Labels {
    /// Regions are the entities `0..regions`, the nodes those after them. `main`: the main node
    /// of each region.
    pub fn place(
        tree: &Tree,
        shown: &Shown,
        degree: &[u64],
        texts: &Texts,
        main: &[Option<usize>],
    ) -> Self {
        let count = tree.regions.len();
        let members: Vec<u64> = (0..count).map(|g| tree.members(g).len() as u64).collect();
        let mut order: Vec<usize> = (1..count).collect();
        order.sort_by_key(|&g| (tree.depth(g), Reverse(members[g]), g));
        let mut nodes: Vec<usize> = (0..tree.nodes.len()).collect();
        let is_main = |v: usize| main[tree.nodes[v].home] == Some(v);
        nodes.sort_by_key(|&v| {
            let depth = tree.depth(tree.nodes[v].home);
            (!is_main(v), depth, Reverse(degree[v]), v)
        });
        nodes.retain(|&v| shown.nodes[v] <= 16);
        let closest = 4 * (shown.deepest() + 4);
        // What the name of a node takes, and whether that comes nearer to the centre of node `o`
        // than `part` of its radius.
        let name = |v: usize, on_box, q| name_from(tree.nodes[v].disc, q, &texts.nodes[v], on_box);
        let enters = |v: usize, on_box, q, o: usize, part| {
            enters(
                name(v, on_box, q),
                tree.nodes[o].disc,
                &|d| pixels(d, q),
                part,
            )
        };
        // From which quarter on the name of a node covers none that it may not: below its disc no
        // other, on a box no more than half the radius of one of another region.
        let from = |v: usize, on_box: bool| {
            let home = |v: usize| tree.nodes[v].home;
            let others = nodes.iter().copied().filter(|&o| o != v);
            let others: Vec<usize> = others.filter(|&o| !on_box || home(o) != home(v)).collect();
            let hides = |q: &u8| {
                let mut there = others.iter().filter(|&&o| 4 * shown.nodes[o] <= *q);
                there.any(|&o| enters(v, on_box, *q, o, if on_box { 0.5 } else { 1.0 }))
            };
            (0..=closest).rev().find(hides).map_or(0, |q| q + 1)
        };
        let mut first = vec![[u8::MAX; 2]; tree.nodes.len()];
        for &v in &nodes {
            let on_box = if is_main(v) { from(v, true) } else { u8::MAX };
            first[v] = [from(v, false), on_box];
        }
        // From which quarter on the label of a region may be on its outline: it is as large as that
        // takes, and covers no node outside it.
        let edge = |g: usize| {
            let disc = tree.regions[g].disc;
            let r = f64::from(disc.2);
            let mut inside = vec![false; tree.nodes.len()];
            tree.members(g).into_iter().for_each(|v| inside[v] = true);
            let is_large = |&q: &u8| {
                q >= 4 * shown.open[g]
                    && pixels(r, q) >= 60.0
                    && boxed(
                        disc,
                        &|d| pixels(d, q),
                        &texts.regions[g],
                        Stand::Edge,
                        false,
                    )
                    .is_some()
            };
            let large = (0..=closest).find(is_large)?;
            let hides = |q: &u8| {
                let px = |d: f64| pixels(d, *q);
                let says = &texts.regions[g];
                let rect = boxed(disc, &px, says, Stand::Edge, false).unwrap();
                nodes.iter().any(|&o| {
                    !inside[o] && 4 * shown.nodes[o] <= *q && covers(rect, tree.nodes[o].disc, &px)
                })
            };
            let last = (large..=closest).rev().find(hides);
            Some(last.map_or(large, |q| q + 1))
        };
        let drawn = |g: usize| g > 0 && shown.regions[g] <= 16;
        let edges: Vec<Option<u8>> = (0..count).map(|g| edge(g).filter(|_| drawn(g))).collect();
        let mut all = Self {
            regions: (0..count)
                .map(|g| Label {
                    off: ends(&tree.record(g, shown), tree.nodes.len() as u64),
                    ..Label::default()
                })
                .collect(),
            nodes: vec![[None; 2]; tree.nodes.len()],
        };
        for q in 0..=closest {
            let px = |d: f64| pixels(d, q);
            let of = |g: usize, stand, is_full| {
                boxed(tree.regions[g].disc, &px, &texts.regions[g], stand, is_full)
            };
            // 1. What is on stays: the label of a region by the region, a name by the node, with
            // whether it is on a box.
            let mut rects: Vec<(usize, Rect)> = Vec::new();
            for &g in &order {
                if let Some((stand, is_full)) = all.regions[g].at(q) {
                    rects.push((g, of(g, stand, is_full).unwrap()));
                }
            }
            let mut names: Vec<(usize, bool)> = Vec::new();
            for (v, &[on, below]) in all.nodes.iter().enumerate() {
                names.extend(on.map(|_| (v, below.is_none())));
            }
            // Whether the label of region `g` and the name of node `v`, each where it is now, meet
            // at this quarter or at a later one at which the label is on.
            let meet = |g: usize, stand, is_full, (v, on_box): (usize, bool), off: Option<u8>| {
                (q..=closest.min(off.map_or(u8::MAX, |off| off - 1))).any(|q| {
                    let px = |d: f64| pixels(d, q);
                    let label = boxed(tree.regions[g].disc, &px, &texts.regions[g], stand, is_full);
                    overlap(label.unwrap(), name(v, on_box, q))
                })
            };
            // What the label of region `g`, which ends at `off`, takes at a place, if it fits there
            // and is free.
            let fits = |rects: &[(usize, Rect)], names: &[(usize, bool)], (g, off), stand, full| {
                of(g, stand, full).filter(|&r| {
                    rects.iter().all(|&(o, b)| o == g || !overlap(b, r))
                        && names.iter().all(|&o| !meet(g, stand, full, o, off))
                })
            };
            let put = |rects: &mut Vec<(usize, Rect)>, g, rect| {
                rects.retain(|&(o, _)| o != g);
                rects.push((g, rect));
            };
            // Whether the name of node `v` may be there, now and later.
            let may = |labels: &[Label], names: &[(usize, bool)], v, on_box| {
                let apart = |&(o, its): &(usize, bool)| {
                    let places = |q| [(v, on_box), (o, its)].map(|(v, b)| name(v, b, q));
                    let meet = |q| {
                        let [one, other] = places(q);
                        let under = its && tree.nodes[o].home == tree.nodes[v].home;
                        overlap(one, other) || under && enters(o, true, q, v, 1.0)
                    };
                    o == v || !(q..=closest).any(meet)
                };
                first[v][usize::from(on_box)] <= q
                    && labels.iter().enumerate().all(|(g, label)| {
                        let at = label.at(q);
                        at.is_none_or(|(stand, full)| !meet(g, stand, full, (v, on_box), label.off))
                    })
                    && names.iter().all(apart)
            };
            let is_middle = |label: &Label| label.at(q).is_some_and(|at| at.0 == Stand::Middle);
            // 2. Names on a box go below. That box stays in the way of all others.
            for &v in nodes.iter().filter(|&&v| is_main(v)) {
                let on_box = all.nodes[v][0].is_some() && all.nodes[v][1].is_none();
                let middle = is_middle(&all.regions[tree.nodes[v].home]);
                if on_box && !middle && may(&all.regions, &names, v, false) {
                    all.nodes[v][1] = Some(q);
                    names.push((v, false));
                }
            }
            // 3. New labels, and those of regions that move.
            let opens =
                |g: usize| q >= 4 * shown.open[g] && px(tree.regions[g].disc.2.into()) >= 60.0;
            for is_first in [true, false] {
                let order = || {
                    order
                        .iter()
                        .copied()
                        .filter(|&g| texts.regions[g].is_named == is_first)
                };
                for g in order().filter(|&g| opens(g)) {
                    let label = &mut all.regions[g];
                    let is_full = label.full.is_some();
                    if is_middle(label)
                        && let Some(r) = fits(&rects, &names, (g, label.off), Stand::Top, is_full)
                    {
                        label.top = Some(q);
                        put(&mut rects, g, r);
                    }
                }
                let may_come = |label: &Label, g: usize| {
                    label.on.is_none()
                        && drawn(g)
                        && q >= 4 * shown.regions[g]
                        && label.off.is_none_or(|off| q < off)
                };
                for g in order() {
                    let label = &mut all.regions[g];
                    if !may_come(label, g) {
                        continue;
                    }
                    let top = fits(&rects, &names, (g, label.off), Stand::Top, false)
                        .filter(|_| opens(g));
                    // The name of its main node says it already.
                    let is_said = main[g].is_some_and(|v| all.nodes[v][0].is_some());
                    let off = label.off;
                    let middle = || fits(&rects, &names, (g, off), Stand::Middle, false);
                    if let Some(r) = top.or_else(|| middle().filter(|_| !is_said)) {
                        (label.on, label.top) = (Some(q), top.map(|_| q));
                        put(&mut rects, g, r);
                    }
                }
                for g in order().filter(|&g| edges[g].is_some_and(|from| from <= q)) {
                    let label = &mut all.regions[g];
                    let moves = label.at(q).is_some_and(|at| at.0 != Stand::Edge);
                    if (moves || may_come(label, g))
                        && let Some(r) = fits(&rects, &names, (g, label.off), Stand::Edge, false)
                    {
                        label.on = label.on.or(Some(q));
                        label.edge = Some(q);
                        label.top = label.top.filter(|&top| top < q);
                        put(&mut rects, g, r);
                    }
                }
                for &v in nodes.iter().filter(|&&v| is_main(v) == is_first) {
                    let home = tree.nodes[v].home;
                    let named = |o: usize| all.nodes[o][0].is_some();
                    let waits = if is_first {
                        is_middle(&all.regions[home])
                    } else {
                        main[home].is_some_and(|main| !named(main))
                    };
                    if 4 * shown.nodes[v] > q || named(v) || waits {
                        continue;
                    }
                    let mut ways = [false, true].into_iter();
                    if let Some(on_box) = ways.find(|&on_box| may(&all.regions, &names, v, on_box))
                    {
                        all.nodes[v] = [Some(q), (!on_box).then_some(q)];
                        names.push((v, on_box));
                    }
                }
            }
            // 4. The long form.
            for is_first in [true, false] {
                for &g in order
                    .iter()
                    .filter(|&&g| texts.regions[g].is_named == is_first)
                {
                    let label = &mut all.regions[g];
                    let has_long = !texts.regions[g].full.is_empty();
                    let at = label.at(q).filter(|at| has_long && at.0 != Stand::Edge);
                    let Some((stand, false)) = at else {
                        continue;
                    };
                    if let Some(r) = fits(&rects, &names, (g, label.off), stand, true) {
                        label.full = Some(q);
                        put(&mut rects, g, r);
                    }
                }
            }
        }
        all
    }
}
