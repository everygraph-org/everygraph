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

/// The name of a node in a tile: at most 128 bytes (§ 3.3).
pub fn cut(name: &str) -> String {
    if name.len() <= 128 {
        return name.into();
    }
    let end = (0..=125).rev().find(|&i| name.is_char_boundary(i));
    name[..end.unwrap_or(0)].to_owned() + "…"
}

/// The key of the region of rank `rank` that stands for `merged` regions.
pub fn key(kind: RegionKind, rank: u32, merged: u32) -> String {
    match kind {
        RegionKind::Aggregate | RegionKind::Other => format!("+{merged}"),
        _ => format!("#{rank}"),
    }
}

/// The texts of the lines of each region, and of each node.
pub struct Texts {
    pub lines: Vec<Vec<String>>,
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

/// The first quarter at which the label of `g` is off, whatever its main node does, in a map of
/// `nodes` nodes; `None` when it never is.
pub fn ends(g: &Region, nodes: u64) -> Option<u8> {
    let large = (0..=80).find(|&q| pixels(g.r.into(), q) >= RULE.label_off_px);
    let empty = g.kind == RegionKind::Subcommunity || g.nodes == 1 || g.nodes == nodes;
    let nodes = g.z_nodes.filter(|_| empty).map(|z| 4 * z);
    large.into_iter().chain(nodes).min()
}

/// The label of a region: its lines, each with its first quarter.
#[derive(Clone, Debug, Default)]
pub struct Label {
    pub top: Option<u8>,
    pub lines: Vec<(String, u8)>,
    /// The first quarter at which it is off.
    pub off: Option<u8>,
}

impl Label {
    /// The lines that a tile of zoom `z` holds: those that are on at a quarter from half a
    /// zoom before it to half a zoom after.
    pub fn held(&self, z: u8) -> &[(String, u8)] {
        let count = self.lines.iter().take_while(|l| l.1 <= 4 * z + 1).count();
        let off = self.off.is_some_and(|off| off + 2 <= 4 * z);
        &self.lines[..if off { 0 } else { count }]
    }
}

pub struct Labels {
    pub regions: Vec<Label>,
    /// From which quarter each node has its name, and from which it stands below the disc.
    pub nodes: Vec<[Option<u8>; 2]>,
}

/// Left, right, top and bottom, in pixels.
pub type Rect = [f64; 4];

/// The width of a line, in the wider of the fonts that the viewer may take for it, and at least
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

/// What `lines` and a count of `nodes` take at the top or the centre of a region, if these fit
/// there, where `px` gives the pixels of a length.
pub fn boxed(
    disc: Disc,
    px: &dyn Fn(f64) -> f64,
    lines: &[&str],
    nodes: u64,
    top: bool,
) -> Option<Rect> {
    let w = lines
        .iter()
        .map(|l| width(l))
        .fold(width(&count(nodes)), f64::max);
    let h = 14.0 * (lines.len() + 1) as f64;
    let (y, r) = (f64::from(disc.1), f64::from(disc.2));
    let (x, high) = (px(disc.0.into()), px(y - r));
    let (y, r) = (px(y), px(r));
    let (fits, y0) = if top {
        (w <= 1.25 * r, high + 6.0)
    } else {
        // With the 2 pixels that the viewer draws around them.
        let (dx, dy) = (w / 2.0 + 2.0, h / 2.0 + 2.0);
        (dx * dx + dy * dy <= r * r, y - h / 2.0)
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
        let mut all = Self {
            regions: (0..count)
                .map(|g| Label {
                    off: ends(&tree.record(g, shown), tree.nodes.len() as u64),
                    ..Label::default()
                })
                .collect(),
            nodes: vec![[None; 2]; tree.nodes.len()],
        };
        // The tiles of the deepest zoom hold no line that comes after this quarter.
        let last = 4 * shown.deepest() + 1;
        for q in 0..=closest {
            let px = |d: f64| pixels(d, q);
            let of = |g: usize, lines: usize, top: bool| {
                let lines: Vec<&str> = texts.lines[g][..lines].iter().map(|l| &l[..]).collect();
                boxed(tree.regions[g].disc, &px, &lines, members[g], top)
            };
            // 1. What is on stays: the label of a region by the region, a name by the node, with
            // whether it is on a box.
            let mut rects: Vec<(usize, Rect)> = Vec::new();
            for &g in &order {
                let label = &all.regions[g];
                if !label.lines.is_empty() && label.off.is_none_or(|off| q < off) {
                    let there = of(g, label.lines.len(), label.top.is_some());
                    rects.push((g, there.unwrap()));
                }
            }
            let mut names: Vec<(usize, bool)> = Vec::new();
            for (v, &[on, below]) in all.nodes.iter().enumerate() {
                names.extend(on.map(|_| (v, below.is_none())));
            }
            // Whether `r` is free for the label of region `g`.
            let free = |rects: &[(usize, Rect)], names: &[(usize, bool)], g: usize, r: Rect| {
                let name = |&(v, on_box): &(usize, bool)| name(v, on_box, q);
                rects.iter().all(|&(o, b)| o == g || !overlap(b, r))
                    && names.iter().all(|o| !overlap(name(o), r))
            };
            // Whether the name of node `v` may be there, now and later. The label of region `own`
            // is not in its way.
            let may = |rects: &[(usize, Rect)], names: &[(usize, bool)], own, v, on_box| {
                let r = name(v, on_box, q);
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
                    && rects.iter().all(|&(g, b)| g == own || !overlap(b, r))
                    && names.iter().all(apart)
            };
            // 2. Names on a box go below. That box stays in the way of all others.
            for &v in &nodes {
                let on_box = all.nodes[v][0].is_some() && all.nodes[v][1].is_none();
                if on_box && may(&rects, &names, 0, v, false) {
                    all.nodes[v][1] = Some(q);
                    names.push((v, false));
                }
            }
            let tops =
                |g: usize| q >= 4 * shown.open[g] && px(tree.regions[g].disc.2.into()) >= 60.0;
            // And to the top, and more lines.
            for &g in &order {
                let label = &mut all.regions[g];
                let Some(own) = rects.iter().position(|b| b.0 == g) else {
                    continue;
                };
                let lines = label.lines.len();
                if label.top.is_none()
                    && tops(g)
                    && let Some(r) = of(g, lines, true).filter(|&r| free(&rects, &names, g, r))
                {
                    label.top = Some(q);
                    rects[own].1 = r;
                }
                let lines = if q <= last { lines } else { usize::MAX };
                for (n, line) in texts.lines[g].iter().enumerate().skip(lines) {
                    let more = of(g, n + 1, label.top.is_some());
                    let Some(r) = more.filter(|&r| free(&rects, &names, g, r)) else {
                        break;
                    };
                    label.lines.push((line.clone(), q));
                    rects[own].1 = r;
                }
            }
            // 3. New labels.
            for &g in &order {
                let label = &mut all.regions[g];
                let may = 4 * shown.regions[g].min(20)..=last;
                let off = label.off.is_some_and(|off| off <= q);
                if !may.contains(&q) || off || !label.lines.is_empty() {
                    continue;
                }
                let most = texts.lines[g].len();
                let places = (1..=most).rev().map(|n| (n, true)).filter(|_| tops(g));
                let places = places.chain((1..=most).rev().map(|n| (n, false)));
                let first = places
                    .filter_map(|(n, top)| Some((n, top, of(g, n, top)?)))
                    .find(|&(.., r)| free(&rects, &names, g, r));
                if let Some((n, top, r)) = first {
                    label.top = top.then_some(q);
                    label.lines = texts.lines[g][..n].iter().map(|l| (l.clone(), q)).collect();
                    rects.push((g, r));
                }
            }
            // The regions whose label ends here for a name: it stays in the way of all but that.
            let mut ended: Vec<usize> = Vec::new();
            for &v in &nodes {
                let (home, own) = (tree.nodes[v].home, main[tree.nodes[v].home]);
                let named = |o: usize| all.nodes[o][0].is_some();
                if 4 * shown.nodes[v] > q
                    || named(v)
                    || !is_main(v) && own.is_some_and(|main| !named(main))
                {
                    continue;
                }
                let own_label = if is_main(v) { home } else { 0 };
                let mut ways = [false, true].into_iter();
                let way = ways.find(|&on_box| may(&rects, &names, own_label, v, on_box));
                if let Some(on_box) = way {
                    all.nodes[v] = [Some(q), (!on_box).then_some(q)];
                    names.push((v, on_box));
                    ended.extend(is_main(v).then_some(home));
                }
            }
            for g in ended {
                let label = &mut all.regions[g];
                let off = label.off.map_or(q, |off| off.min(q));
                label.off = Some(off);
                label.lines.retain(|l| l.1 < off);
                label.top = label.top.filter(|&top| top < off);
            }
        }
        all
    }
}
