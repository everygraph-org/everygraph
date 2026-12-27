// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a view of a map draws (§ 6), from its tiles, and the rules that its labels keep.

use std::collections::BTreeMap;

use everygraph_map::egmap::{Node, Region, Tile};

use crate::support::labels::{self, Rect, boxed, covers, enters, overlap, pixels, short};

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

    /// The names of quarter `q`, each with what it takes and its node, where `px` gives the pixels
    /// of a length.
    fn names(&self, q: u8, px: &dyn Fn(f64) -> f64) -> Vec<(Rect, Node)> {
        let named = self.nodes.values().filter(|(v, _)| is_named(v, q));
        let boxed = |(v, name): &(Node, String)| {
            let rect = labels::name((v.x, v.y, v.r), px, &short(name), is_on_box(v, q));
            (rect, *v)
        };
        named.map(boxed).collect()
    }

    /// Asserts that a name below its node covers no other node, and that one on a box covers of its
    /// own region none with a name, and no more than half the radius of one of another. Gives how
    /// many nodes lie under those.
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
                let may = is_on_box(&v, q)
                    && if o.region == v.region {
                        !is_named(o, q)
                    } else {
                        !enters(rect, (o.x, o.y, o.r), px, 0.5)
                    };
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

    /// What the labels of quarter `q` take, where `px` gives the pixels of a length.
    fn rects(&self, q: u8, px: &dyn Fn(f64) -> f64) -> Vec<(Rect, String)> {
        let mut out = Vec::new();
        let on = |g: &Region| g.z_off.is_none_or(|off| q < off);
        for (g, lines) in self.regions.values().filter(|(g, _)| on(g)) {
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

    /// Asserts that the names cover no node that they should not and that no two labels are nearer
    /// to each other than they may, in the view that is `after` of a quarter past quarter `q`.
    /// Gives how many labels of regions and of nodes there are, and how many nodes lie under names.
    pub fn check(&self, q: u8, after: f64, map: &str) -> [usize; 3] {
        let px = |d: f64| pixels(d, q) * (after / 4.0).exp2();
        let covered = self.check_names(q, &px, map);
        let mut rects = self.rects(q, &px);
        let of_regions = rects.iter().filter(|b| b.1.starts_with('r')).count();
        rects.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        for (i, (a, one)) in rects.iter().enumerate() {
            // The rounding of a place in a map of 2^28 pixels is far below this.
            let a = [a[0], a[1] - 1e-6, a[2], a[3] - 1e-6];
            let right = rects[i + 1..].iter().take_while(|(b, _)| b[0] < a[1]);
            for (b, other) in right {
                let b = [b[0], b[1], b[2] + 1e-6, b[3]];
                let meet = overlap(a, b);
                assert!(!meet, "{map}: {one} and {other} at quarter {q} and {after}");
            }
        }
        [of_regions, rects.len() - of_regions, covered]
    }
}

/// Whether the name of `v` is on at quarter `q`.
pub fn is_named(v: &Node, q: u8) -> bool {
    v.z_on.is_some_and(|z| z <= q)
}

/// Whether that name is then on a box on its node.
pub fn is_on_box(v: &Node, q: u8) -> bool {
    is_named(v, q) && v.z_below.is_none_or(|below| q < below)
}
