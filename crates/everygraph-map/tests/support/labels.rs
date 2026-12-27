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

/// The first quarter at which the label of `g` is off, in a map of `nodes` nodes.
pub fn end(g: &Region, nodes: u64) -> u8 {
    let large = (0..=80).find(|&q| pixels(g.r.into(), q) >= RULE.label_off_px);
    let empty = g.kind == RegionKind::Subcommunity || g.nodes == 1 || g.nodes == nodes;
    let nodes = g.z_nodes.filter(|_| empty).map(|z| 4 * z);
    large.into_iter().chain(nodes).min().unwrap_or(81)
}

/// The label of a region: its lines, each with its first quarter.
#[derive(Clone, Debug, Default)]
pub struct Label {
    pub top: Option<u8>,
    pub lines: Vec<(String, u8)>,
    /// The first quarter at which it is off.
    end: u8,
}

impl Label {
    /// The lines that a tile of zoom `z` holds: those that are on at a quarter from half a
    /// zoom before it to half a zoom after.
    pub fn held(&self, z: u8) -> &[(String, u8)] {
        let count = self.lines.iter().take_while(|l| l.1 <= 4 * z + 1).count();
        &self.lines[..if self.end + 2 > 4 * z { count } else { 0 }]
    }
}

pub struct Labels {
    pub regions: Vec<Label>,
    pub nodes: Vec<Option<u8>>,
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

/// The box of `lines` and a count of `nodes` at the top or the centre of a region, if it
/// fits there, where `px` gives the pixels of a length.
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
        ((w * w + h * h) / 4.0 <= r * r, y - h / 2.0)
    };
    fits.then_some([x - w / 2.0, x + w / 2.0, y0, y0 + h])
}

/// The box of the name `text` of a node, the main one of its region or another, where `px`
/// gives the pixels of a length.
pub fn name(disc: Disc, px: &dyn Fn(f64) -> f64, text: &str, main: bool) -> Rect {
    let w = width(text);
    let x = px(disc.0.into());
    let y = if main {
        px(disc.1.into()) - 7.0
    } else {
        px(f64::from(disc.1) + f64::from(disc.2))
    };
    [x - w / 2.0, x + w / 2.0, y, y + 14.0]
}

/// Whether `rect` covers a part of the disc of a node, where `px` gives the pixels of a length.
pub fn covers(rect: Rect, disc: Disc, px: &dyn Fn(f64) -> f64) -> bool {
    let (x, y) = (px(disc.0.into()), px(disc.1.into()));
    // The nearest point of the box.
    let (dx, dy) = (x - x.clamp(rect[0], rect[1]), y - y.clamp(rect[2], rect[3]));
    let r = px(disc.2.into()).min(14.0);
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
        // Whether a name of a node that is no main one would cover another at `q` or later.
        let hides = |v: usize, q: u8| {
            let mut others = nodes.iter().filter(|&&o| o != v);
            others.any(|&o| {
                let px = |d: f64| pixels(d, q.max(4 * shown.nodes[o]));
                let name = name(tree.nodes[v].disc, &px, &texts.nodes[v], false);
                covers(name, tree.nodes[o].disc, &px)
            })
        };
        let mut all = Self {
            regions: (0..count)
                .map(|g| Label {
                    end: end(&tree.record(g, shown), tree.nodes.len() as u64),
                    ..Label::default()
                })
                .collect(),
            nodes: vec![None; tree.nodes.len()],
        };
        // The tiles of the deepest zoom hold no line that comes after this quarter.
        let last = 4 * shown.deepest() + 1;
        for q in 0..=4 * (shown.deepest() + 4) {
            let px = |d: f64| pixels(d, q);
            let of = |g: usize, lines: usize, top: bool| {
                let lines: Vec<&str> = texts.lines[g][..lines].iter().map(|l| &l[..]).collect();
                boxed(tree.regions[g].disc, &px, &lines, members[g], top)
            };
            let name = |v: usize| name(tree.nodes[v].disc, &px, &texts.nodes[v], is_main(v));
            // 1. What is on stays.
            let mut boxes: Vec<(usize, Rect)> = Vec::new();
            for &g in &order {
                let label = &all.regions[g];
                if !label.lines.is_empty() && q < label.end {
                    let there = of(g, label.lines.len(), label.top.is_some());
                    boxes.push((g, there.unwrap()));
                }
            }
            for (v, on) in all.nodes.iter().enumerate() {
                if on.is_some() {
                    boxes.push((count + v, name(v)));
                }
            }
            let free = |boxes: &[(usize, Rect)], e: usize, r: Rect| {
                boxes.iter().all(|&(o, b)| o == e || !overlap(b, r))
            };
            let tops =
                |g: usize| q >= 4 * shown.open[g] && px(tree.regions[g].disc.2.into()) >= 60.0;
            // 2. To the top, and more lines.
            for &g in &order {
                let label = &mut all.regions[g];
                let Some(own) = boxes.iter().position(|b| b.0 == g) else {
                    continue;
                };
                let lines = label.lines.len();
                if label.top.is_none()
                    && tops(g)
                    && let Some(r) = of(g, lines, true).filter(|&r| free(&boxes, g, r))
                {
                    label.top = Some(q);
                    boxes[own].1 = r;
                }
                let lines = if q <= last { lines } else { usize::MAX };
                for (n, line) in texts.lines[g].iter().enumerate().skip(lines) {
                    let more = of(g, n + 1, label.top.is_some());
                    let Some(r) = more.filter(|&r| free(&boxes, g, r)) else {
                        break;
                    };
                    label.lines.push((line.clone(), q));
                    boxes[own].1 = r;
                }
            }
            // 3. New labels.
            for &g in &order {
                let label = &mut all.regions[g];
                let may = 4 * shown.regions[g].min(20)..label.end.min(last + 1);
                if !may.contains(&q) || !label.lines.is_empty() {
                    continue;
                }
                let most = texts.lines[g].len();
                let places = (1..=most).rev().map(|n| (n, true)).filter(|_| tops(g));
                let places = places.chain((1..=most).rev().map(|n| (n, false)));
                let first = places
                    .filter_map(|(n, top)| Some((n, top, of(g, n, top)?)))
                    .find(|&(.., r)| free(&boxes, g, r));
                if let Some((n, top, r)) = first {
                    label.top = top.then_some(q);
                    label.lines = texts.lines[g][..n].iter().map(|l| (l.clone(), q)).collect();
                    boxes.push((g, r));
                }
            }
            for &v in &nodes {
                let (r, own) = (name(v), main[tree.nodes[v].home]);
                // The name of a main node covers no node that has one, whichever came first.
                let clash = |o: usize| {
                    let of =
                        |v: usize, o: usize| is_main(v) && covers(name(v), tree.nodes[o].disc, &px);
                    of(v, o) || of(o, v)
                };
                let named = |o: usize| all.nodes[o].is_some();
                if 4 * shown.nodes[v] <= q
                    && !named(v)
                    && free(&boxes, count + v, r)
                    && (is_main(v) || own.is_none_or(named) && !hides(v, q))
                    && !nodes.iter().any(|&o| named(o) && clash(o))
                {
                    all.nodes[v] = Some(q);
                    boxes.push((count + v, r));
                }
            }
        }
        all
    }
}
