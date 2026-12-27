// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The labels of a map (§ 3.4), as the text says them: each box against each other.

use std::cmp::Reverse;

use everygraph_map::egmap::RegionKind;

use super::tree::{Shown, Tree};
use super::{Disc, RULE, size};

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

/// The label of a region: its lines, each with its first zoom.
#[derive(Clone, Debug, Default)]
pub struct Label {
    pub top: Option<u8>,
    pub lines: Vec<(String, u8)>,
    /// The first zoom at which it is off.
    off: u8,
}

impl Label {
    /// The lines that are on at zoom `z`.
    pub fn on(&self, z: u8) -> &[(String, u8)] {
        let count = self.lines.iter().take_while(|l| l.1 <= z).count();
        &self.lines[..if z < self.off { count } else { 0 }]
    }
}

pub struct Labels {
    pub regions: Vec<Label>,
    pub nodes: Vec<Option<u8>>,
}

/// Left, right, top and bottom, in pixels.
type Rect = [f64; 4];

/// The width of a line, in the wider of the fonts that the viewer may take for it, and at least
/// one pixel a byte.
fn width(text: &str) -> f64 {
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
fn count(nodes: u64) -> String {
    let digits = nodes.to_string();
    let groups: Vec<&[u8]> = digits.as_bytes().rchunks(3).rev().collect();
    String::from_utf8(groups.join(&b',')).unwrap()
}

/// The box of `lines` and a count of `nodes` at the top or the centre of a region, if it
/// fits there.
fn boxed(disc: Disc, scale: f64, lines: &[&str], nodes: u64, top: bool) -> Option<Rect> {
    let w = lines
        .iter()
        .map(|l| width(l))
        .fold(width(&count(nodes)), f64::max);
    let h = 14.0 * (lines.len() + 1) as f64;
    let (x, y, r) = (
        f64::from(disc.0) * scale,
        f64::from(disc.1) * scale,
        f64::from(disc.2) * scale,
    );
    let (fits, y0) = if top {
        (w <= 1.25 * r, y - r + 6.0)
    } else {
        ((w * w + h * h) / 4.0 <= r * r, y - h / 2.0)
    };
    fits.then_some([x - w / 2.0, x + w / 2.0, y0, y0 + h])
}

fn overlap(a: Rect, b: Rect) -> bool {
    a[0] < b[1] && b[0] < a[1] && a[2] < b[3] && b[2] < a[3]
}

impl Labels {
    /// Regions are the entities `0..regions`, the nodes those after them.
    pub fn place(tree: &Tree, shown: &Shown, degree: &[u64], texts: &Texts) -> Self {
        let count = tree.regions.len();
        let members: Vec<u64> = (0..count).map(|g| tree.members(g).len() as u64).collect();
        let mut order: Vec<usize> = (1..count).collect();
        order.sort_by_key(|&g| (tree.depth(g), Reverse(members[g]), g));
        let mut nodes: Vec<usize> = (0..tree.nodes.len()).collect();
        nodes.sort_by_key(|&v| (tree.depth(tree.nodes[v].home), Reverse(degree[v]), v));
        let mut all = Self {
            regions: tree
                .regions
                .iter()
                .map(|g| Label {
                    off: size(g.disc.2, RULE.label_off_px),
                    ..Label::default()
                })
                .collect(),
            nodes: vec![None; tree.nodes.len()],
        };
        for z in 0..=shown.deepest() {
            let scale = 256.0 * f64::from(1_u32 << z);
            let of = |g: usize, lines: usize, top: bool| {
                let lines: Vec<&str> = texts.lines[g][..lines].iter().map(|l| &l[..]).collect();
                boxed(tree.regions[g].disc, scale, &lines, members[g], top)
            };
            let below = |v: usize| {
                let (d, w) = (tree.nodes[v].disc, width(&texts.nodes[v]));
                let x = f64::from(d.0) * scale;
                let y = (f64::from(d.1) + f64::from(d.2)) * scale;
                [x - w / 2.0, x + w / 2.0, y, y + 14.0]
            };
            // 1. What is on stays.
            let mut boxes: Vec<(usize, Rect)> = Vec::new();
            for &g in &order {
                let label = &all.regions[g];
                if !label.lines.is_empty() && z < label.off {
                    let there = of(g, label.lines.len(), label.top.is_some());
                    boxes.push((g, there.unwrap()));
                }
            }
            for (v, on) in all.nodes.iter().enumerate() {
                if on.is_some() {
                    boxes.push((count + v, below(v)));
                }
            }
            let free = |boxes: &[(usize, Rect)], e: usize, r: Rect| {
                boxes.iter().all(|&(o, b)| o == e || !overlap(b, r))
            };
            let tops =
                |g: usize| z >= shown.open[g] && f64::from(tree.regions[g].disc.2) * scale >= 60.0;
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
                    label.top = Some(z);
                    boxes[own].1 = r;
                }
                for (n, line) in texts.lines[g].iter().enumerate().skip(lines) {
                    let more = of(g, n + 1, label.top.is_some());
                    let Some(r) = more.filter(|&r| free(&boxes, g, r)) else {
                        break;
                    };
                    label.lines.push((line.clone(), z));
                    boxes[own].1 = r;
                }
            }
            // 3. New labels.
            for &g in &order {
                let label = &mut all.regions[g];
                if shown.regions[g] > z || !label.lines.is_empty() || z >= label.off {
                    continue;
                }
                let most = texts.lines[g].len();
                let places = (1..=most).rev().map(|n| (n, true)).filter(|_| tops(g));
                let places = places.chain((1..=most).rev().map(|n| (n, false)));
                let first = places
                    .filter_map(|(n, top)| Some((n, top, of(g, n, top)?)))
                    .find(|&(.., r)| free(&boxes, g, r));
                if let Some((n, top, r)) = first {
                    label.top = top.then_some(z);
                    label.lines = texts.lines[g][..n].iter().map(|l| (l.clone(), z)).collect();
                    boxes.push((g, r));
                }
            }
            for &v in &nodes {
                let r = below(v);
                if shown.nodes[v] <= z && all.nodes[v].is_none() && free(&boxes, count + v, r) {
                    all.nodes[v] = Some(z);
                    boxes.push((count + v, r));
                }
            }
        }
        all
    }
}
