// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a view of a map draws (§ 6), from its tiles, and the rules that its labels keep.

use std::collections::BTreeMap;

use everygraph_map::egmap::{Node, Region, Tile};

use crate::support::labels::{self, Rect, boxed, covers, end, overlap, pixels, short};

/// How many zooms the closest view of a map is past its last tiles (§ 3.1).
pub const CLOSER: u8 = 4;

/// What some tiles of one zoom draw: each entity once.
#[derive(Default)]
pub struct View {
    /// The regions, with the lines of the deepest of the tiles that they came from.
    pub regions: BTreeMap<u32, (Region, Vec<(String, u8)>)>,
    /// The nodes, with their names.
    pub nodes: BTreeMap<u32, (Node, String)>,
}

impl View {
    /// Adds what `t` holds. An entity is the same in every tile, and of two tiles one has the
    /// lines of the other, and maybe more.
    pub fn add(&mut self, t: &Tile) {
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

    /// The names of quarter `q`, each with its box and its node, where `px` gives the pixels of
    /// a length.
    fn names(&self, q: u8, px: &dyn Fn(f64) -> f64) -> Vec<(Rect, Node)> {
        let named = self.nodes.values().filter(|(v, _)| is_named(v, q));
        let boxed = |(v, name): &(Node, String)| {
            let rect = labels::name((v.x, v.y, v.r), px, &short(name), v.main);
            (rect, *v)
        };
        named.map(boxed).collect()
    }

    /// Asserts that the name of a node covers no other node, but for that of a main node, which
    /// covers none with a name. Gives how many nodes without a name lie under those.
    pub fn check_names(&self, q: u8, px: &dyn Fn(f64) -> f64, map: &str) -> usize {
        let drawn = self.nodes.values().filter(|(v, _)| 4 * v.zmin <= q);
        let mut drawn: Vec<(f64, Node)> = drawn.map(|(v, _)| (px(v.x.into()), *v)).collect();
        drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut covered = 0;
        for (rect, v) in self.names(q, px) {
            // Less than the rounding of a place, as for two boxes.
            let rect = [
                rect[0] + 1e-6,
                rect[1] - 1e-6,
                rect[2] + 1e-6,
                rect[3] - 1e-6,
            ];
            let first = drawn.partition_point(|o| o.0 < rect[0] - 14.0);
            let near = drawn[first..].iter().take_while(|o| o.0 < rect[1] + 14.0);
            for (_, o) in near.filter(|(_, o)| o.id != v.id && covers(rect, (o.x, o.y, o.r), px)) {
                let may = v.main && !is_named(o, q);
                assert!(
                    may,
                    "{map}: the name of {} covers {} at quarter {q}",
                    v.id, o.id
                );
                covered += 1;
            }
        }
        covered
    }

    /// The boxes of the labels of quarter `q`, where `px` gives the pixels of a length.
    fn boxes(&self, q: u8, px: &dyn Fn(f64) -> f64, nodes: u64) -> Vec<(Rect, String)> {
        let mut out = Vec::new();
        for (g, lines) in self.regions.values().filter(|(g, _)| q < end(g, nodes)) {
            let on = lines.iter().filter(|l| l.1 <= q);
            let on: Vec<&str> = on.map(|(text, _)| &text[..]).collect();
            if !on.is_empty() {
                let top = g.z_top.is_some_and(|z| z <= q);
                let rect = boxed((g.x, g.y, g.r), px, &on, g.nodes, top);
                let rect = rect.unwrap_or_else(|| panic!("{on:?} leaves its disc at {q}"));
                out.push((rect, format!("region {}", g.id)));
            }
        }
        let names = self.names(q, px).into_iter();
        out.extend(names.map(|(rect, v)| (rect, format!("node {}", v.id))));
        out
    }

    /// Asserts that the names cover no node that they should not and that no two labels overlap,
    /// in the view that is `after` of a quarter past quarter `q`, in a map of `nodes` nodes. Gives
    /// how many labels of regions and of nodes there are, and how many nodes lie under names.
    pub fn check(&self, q: u8, after: f64, nodes: u64, map: &str) -> [usize; 3] {
        let px = |d: f64| pixels(d, q) * (after / 4.0).exp2();
        let covered = self.check_names(q, &px, map);
        let mut boxes = self.boxes(q, &px, nodes);
        let of_regions = boxes.iter().filter(|b| b.1.starts_with('r')).count();
        boxes.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        for (i, (a, one)) in boxes.iter().enumerate() {
            // The rounding of a place in a map of 2^28 pixels is far below this.
            let a = [a[0], a[1] - 1e-6, a[2], a[3] - 1e-6];
            let right = boxes[i + 1..].iter().take_while(|(b, _)| b[0] < a[1]);
            for (b, other) in right {
                let b = [b[0], b[1], b[2] + 1e-6, b[3]];
                let meet = overlap(a, b);
                assert!(!meet, "{map}: {one} and {other} at quarter {q} and {after}");
            }
        }
        [of_regions, boxes.len() - of_regions, covered]
    }
}

/// Whether the name of `v` is on at quarter `q`.
pub fn is_named(v: &Node, q: u8) -> bool {
    v.z_on.is_some_and(|z| z <= q)
}
