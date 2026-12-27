// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the views of a map show (§ 6), read back from the tiles of its file: at each quarter of
//! a zoom and between two, no label overlaps another and none stands in two places.

use std::collections::{BTreeMap, BTreeSet};

use everygraph_core::Memory;
use everygraph_map::egmap::{LayoutKind, Node, Region, Tile};
use everygraph_oracle::tier::tier;

use crate::builder::{Graph, Mapped, graphs, random, tiles};
use crate::support::fixtures::fixtures;
use crate::support::labels::{Rect, below, boxed, end, overlap, pixels, short};
use crate::support::tree::drawn_from;
use crate::open;

type At = (u8, u32, u32);

/// What a view of a whole map draws: each entity once.
#[derive(Default)]
struct View {
    /// The regions, with the lines of the deepest of the tiles that they came from.
    regions: BTreeMap<u32, (Region, Vec<(String, u8)>)>,
    /// The nodes, with their names.
    nodes: BTreeMap<u32, (Node, String)>,
}

impl View {
    /// Adds what `t` holds. An entity is the same in every tile, and of two tiles one has the
    /// lines of the other, and maybe more.
    fn add(&mut self, t: &Tile) {
        for (i, g) in t.regions.iter().enumerate() {
            let mut lines: Vec<(String, u8)> = (t.lines.iter())
                .filter(|l| l.region as usize == i)
                .map(|l| (t.strings[l.text as usize].clone(), l.z_on))
                .collect();
            let (before, had) = self.regions.entry(g.id).or_insert((*g, Vec::new()));
            assert_eq!(before, g, "two records of a region");
            if had.len() < lines.len() {
                std::mem::swap(had, &mut lines);
            }
            assert!(had.starts_with(&lines), "{}: {had:?} {lines:?}", g.id);
        }
        for v in &t.nodes {
            let name = &t.strings[v.name as usize];
            let found = self.nodes.entry(v.id).or_insert((*v, name.clone()));
            let same = Node {
                name: found.0.name,
                ..*v
            };
            assert_eq!((found.0, &found.1), (same, name), "two records of a node");
        }
    }

    /// The boxes of the labels of quarter `q`, where a view is `after` of a quarter past it.
    fn boxes(&self, q: u8, after: f64, nodes: u64) -> Vec<(Rect, String)> {
        let px = |d: f64| pixels(d, q) * (after / 4.0).exp2();
        let mut out = Vec::new();
        for (g, lines) in self.regions.values().filter(|(g, _)| q < end(g, nodes)) {
            let on = lines.iter().filter(|l| l.1 <= q);
            let on: Vec<&str> = on.map(|(text, _)| &text[..]).collect();
            if !on.is_empty() {
                let top = g.z_top.is_some_and(|z| z <= q);
                let rect = boxed((g.x, g.y, g.r), &px, &on, g.nodes, top);
                let rect = rect.unwrap_or_else(|| panic!("{on:?} leaves its disc at {q}"));
                out.push((rect, format!("region {}", g.id)));
            }
        }
        for (v, name) in self.nodes.values() {
            if v.z_on.is_some_and(|z| z <= q) {
                let rect = below((v.x, v.y, v.r), &px, &short(name));
                out.push((rect, format!("node {}", v.id)));
            }
        }
        out
    }
}

/// The views of a map at each zoom of its tiles. A tile that the file does not have is drawn
/// from the nearest above it, and below the last tiles that one stands for all.
fn views(tiles: Vec<Tile>, nested: bool, nodes: u64) -> Vec<View> {
    let deepest = tiles.iter().map(|t| t.z).max().unwrap();
    let file: BTreeMap<At, Tile> = tiles.into_iter().map(|t| ((t.z, t.x, t.y), t)).collect();
    // The tiles with one of the file below them.
    let mut above = BTreeSet::new();
    for &(z, x, y) in file.keys() {
        above.extend((1..=z).map(|up| (z - up, x >> up, y >> up)));
    }
    let mut out: Vec<View> = (0..=deepest).map(|_| View::default()).collect();
    let mut left = vec![(file[&(0, 0, 0)].clone(), 0)];
    while let Some((t, z)) = left.pop() {
        out[usize::from(z)].add(&t);
        let at = (t.z, t.x, t.y);
        if z == deepest {
        } else if above.contains(&at) {
            for (x, y) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let child = (t.z + 1, 2 * t.x + x, 2 * t.y + y);
                let drawn = || drawn_from(&t, child, nested, nodes);
                left.push((file.get(&child).cloned().unwrap_or_else(drawn), z + 1));
            }
        } else {
            left.push((t, z + 1));
        }
    }
    out
}

/// Asserts the rules of § 6 in every view of the map, and gives how many labels of regions and
/// of nodes were in one view, at the most.
fn check(name: &str, file: Vec<u8>) -> [usize; 2] {
    let reader = open(file).unwrap();
    let source = &reader.metadata().source;
    let (nested, nodes) = (source.layout == LayoutKind::NestedDiscs, source.nodes);
    let views = views(tiles(&reader), nested, nodes);
    let deepest = views.len() - 1;
    for (z, pair) in views.windows(2).enumerate() {
        let stay = pair[0]
            .regions
            .keys()
            .all(|g| pair[1].regions.contains_key(g))
            && pair[0].nodes.keys().all(|v| pair[1].nodes.contains_key(v));
        assert!(stay, "{name}: an entity of zoom {z} is not at the next");
    }
    let mut most = [0; 2];
    for q in 0..=(4 * (deepest + 4)) as u8 {
        // A view draws the tiles of the nearest zoom: those of the next from half a zoom on.
        let view = &views[usize::from((q + 2) / 4).min(deepest)];
        // The last is as near to the next quarter as a view can be.
        for after in [0.0, 0.5, 1.0 - f64::EPSILON] {
            let mut boxes = view.boxes(q, after, nodes);
            let of_regions = boxes.iter().filter(|b| b.1.starts_with('r')).count();
            most[0] = most[0].max(of_regions);
            most[1] = most[1].max(boxes.len() - of_regions);
            boxes.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
            for (i, (a, one)) in boxes.iter().enumerate() {
                // The rounding of a place in a map of 2^28 pixels is far below this.
                let a = [a[0], a[1] - 1e-6, a[2], a[3] - 1e-6];
                let right = boxes[i + 1..].iter().take_while(|(b, _)| b[0] < a[1]);
                for (b, other) in right {
                    let b = [b[0], b[1], b[2] + 1e-6, b[3]];
                    let meet = overlap(a, b);
                    assert!(
                        !meet,
                        "{name}: {one} and {other} at quarter {q} and {after}"
                    );
                }
            }
        }
    }
    most
}

/// The labels of a builder that rounds a quarter to its zoom, or that places the name of a node
/// without a look at the regions, meet in one of these.
#[test]
fn no_label_of_a_view_overlaps_another() {
    let mut most = [0; 2];
    let mut add = |found: [usize; 2]| most = [0, 1].map(|i| most[i].max(found[i]));
    for (name, file) in fixtures() {
        add(check(name, file));
    }
    for directed in [false, true] {
        for (name, m) in graphs(directed) {
            add(check(&name, m.map(&[1], &Memory::unlimited()).0));
        }
    }
    let n = tier().pick(3_000, 20_000, 200_000);
    let rows = random(n, 3 * n, 69);
    let m = Mapped::new(Graph::new(n, false, &rows), None, &Default::default());
    add(check("generated", m.map(&[1], &Memory::unlimited()).0));
    assert!(most[0] > 50 && most[1] > 1_000, "{most:?}");
}
