// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a view of a map draws (§ 6), from its tiles, and the rules that its labels keep.

use std::collections::BTreeMap;

use everygraph_map::egmap::{Node, Region, Tile};

use crate::support::labels::{
    self, Label, Rect, Says, Stand, boxed, covers, enters, overlap, pixels, short,
};

/// How many zooms the closest view of a map is past its last tiles (§ 3.1).
pub const CLOSER: u8 = 4;

/// What some tiles of one zoom draw: each entity once.
#[derive(Default)]
pub struct View {
    /// The regions, with the names on their labels.
    pub regions: BTreeMap<u32, (Region, String)>,
    /// The nodes, with their names.
    pub nodes: BTreeMap<u32, (Node, String)>,
}

impl View {
    /// Adds what `t` holds. An entity is the same in every tile.
    pub fn add(&mut self, t: &Tile) {
        for g in &t.regions {
            let name = &t.strings[g.name as usize];
            let found = self.regions.entry(g.id).or_insert((*g, name.clone()));
            let same = Region {
                name: found.0.name,
                ..*g
            };
            assert_eq!((found.0, &found.1), (same, name), "two records of a region");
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
    fn check_names(&self, q: u8, px: &dyn Fn(f64) -> f64, map: &str) -> usize {
        let drawn = self.drawn(q, px);
        let mut covered = 0;
        for (rect, v) in self.names(q, px) {
            let (under, rect) = (under(rect, &drawn, px), less(rect));
            for o in under.iter().filter(|o| o.id != v.id) {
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

    /// Asserts that the label of a region on its outline covers no node outside the region; `parent`
    /// is that of each region. Gives how many are there.
    pub fn check_outlines(&self, q: u8, after: f64, map: &str, parent: &[u32]) -> usize {
        let px = &|d: f64| pixels(d, q) * (after / 4.0).exp2();
        let drawn = self.drawn(q, px);
        let mut count = 0;
        for (g, name) in self.regions.values() {
            if !matches!(Label::of(g).at(q), Some((Stand::Edge, _))) {
                continue;
            }
            count += 1;
            let says = Says::of(name, g.merged, g.nodes);
            let rect = boxed((g.x, g.y, g.r), px, &says, Stand::Edge, false).unwrap();
            for v in under(rect, &drawn, px) {
                let mut home = v.region;
                while home > g.id {
                    home = parent[home as usize];
                }
                assert_eq!(
                    home, g.id,
                    "{map}: that of region {} covers {} at {q}",
                    g.id, v.id
                );
            }
        }
        count
    }

    /// Asserts that no name below its node goes up into the label of a region, from the quarter on at
    /// which the two are first there, as if that label stayed where it is until it ends: in the view
    /// of the deepest tiles, which has all of both. Gives how many pairs are near enough to meet.
    pub fn check_rises(&self, closest: u8, map: &str) -> usize {
        let mut near = 0;
        for (g, name) in self.regions.values() {
            let (label, says) = (Label::of(g), Says::of(name, g.merged, g.nodes));
            let disc = (g.x, g.y, g.r);
            let mut starts =
                [label.on, label.full, label.top, label.edge].map(|q| q.unwrap_or(255));
            starts.sort_unstable();
            let ends = starts[1..].iter().copied().chain([255]);
            for (start, end) in starts.into_iter().zip(ends) {
                let Some((stand, is_full)) = label.at(start) else {
                    continue;
                };
                let label_at = |q| boxed(disc, &|d| pixels(d, q), &says, stand, is_full).unwrap();
                let last = closest.min(label.off.map_or(255, |off| off - 1));
                for (v, text) in self.nodes.values() {
                    let first = start.max(v.z_below.unwrap_or(255));
                    if first >= end.min(last) {
                        continue;
                    }
                    let own = label_at(first);
                    let name = |q| less(labels::name_from((v.x, v.y, v.r), q, &short(text), false));
                    let there = name(first);
                    if there[0] >= own[1] || own[0] >= there[1] || (there[2] - own[3]).abs() > 14.0
                    {
                        continue;
                    }
                    near += 1;
                    let meet = (first..=last).find(|&q| overlap(label_at(q), name(q)));
                    assert!(
                        meet.is_none(),
                        "{map}: the name of {} is in the label of region {} at {meet:?}",
                        v.id,
                        g.id
                    );
                }
            }
        }
        near
    }

    /// The nodes that are drawn at quarter `q`, each after where it is, from the left.
    fn drawn(&self, q: u8, px: &dyn Fn(f64) -> f64) -> Vec<(f64, Node)> {
        let drawn = self.nodes.values().filter(|(v, _)| 4 * v.zmin <= q);
        let mut drawn: Vec<(f64, Node)> = drawn.map(|(v, _)| (px(v.x.into()), *v)).collect();
        drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
        drawn
    }

    /// What the labels of quarter `q` take, where `px` gives the pixels of a length.
    fn rects(&self, q: u8, px: &dyn Fn(f64) -> f64) -> Vec<(Rect, String)> {
        let mut out = Vec::new();
        for (g, name) in self.regions.values() {
            if let Some((stand, is_full)) = Label::of(g).at(q) {
                let says = Says::of(name, g.merged, g.nodes);
                let rect = boxed((g.x, g.y, g.r), px, &says, stand, is_full);
                let rect = rect.unwrap_or_else(|| panic!("{says:?} leaves its disc at {q}"));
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

/// The nodes of `drawn` that `rect` covers.
fn under(rect: Rect, drawn: &[(f64, Node)], px: &dyn Fn(f64) -> f64) -> Vec<Node> {
    let rect = less(rect);
    let first = drawn.partition_point(|o| o.0 < rect[0] - 14.0);
    let near = drawn[first..].iter().take_while(|o| o.0 < rect[1] + 14.0);
    let near = near.map(|&(_, o)| o);
    near.filter(|o| covers(rect, (o.x, o.y, o.r), px)).collect()
}

/// Less than the rounding of a place, as for two boxes.
fn less(rect: Rect) -> Rect {
    [
        rect[0] + 1e-6,
        rect[1] - 1e-6,
        rect[2] + 1e-6,
        rect[3] - 1e-6,
    ]
}

/// Whether the name of `v` is on at quarter `q`.
pub fn is_named(v: &Node, q: u8) -> bool {
    v.z_on.is_some_and(|z| z <= q)
}

/// Whether that name is then on a box on its node.
pub fn is_on_box(v: &Node, q: u8) -> bool {
    is_named(v, q) && v.z_below.is_none_or(|below| q < below)
}
