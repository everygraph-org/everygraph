// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A map tree with its discs and its nodes, and what § 3 draws of it: from which zoom, in
//! which tiles, with which labels.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use everygraph_map::egmap::{Line, Node, Region, RegionKind, Tile, tile_id};
use everygraph_oracle::rng::SplitMix64;

use super::labels::{Labels, Texts, cut, key, short};
use super::{Disc, RULE, between, covers, meets, size, sort_strings};

/// A region of the tree.
#[derive(Clone, Debug)]
pub struct Group {
    pub parent: usize,
    pub disc: Disc,
    pub kind: RegionKind,
    /// How many regions it stands for: 0 but for an aggregate.
    pub merged: u32,
}

impl Group {
    /// One that stands for 3 regions, if it stands for some.
    pub fn new(parent: usize, kind: RegionKind, disc: Disc) -> Self {
        let merged = u32::from(matches!(kind, RegionKind::Aggregate | RegionKind::Other)) * 3;
        Self {
            parent,
            disc,
            kind,
            merged,
        }
    }
}

/// A node, by its id: its region, its disc and its name.
#[derive(Clone, Debug)]
pub struct Dot {
    pub home: usize,
    pub disc: Disc,
    pub name: String,
}

/// The regions, breadth first from the root, and which holds what.
#[derive(Clone, Debug)]
pub struct Tree {
    pub regions: Vec<Group>,
    pub nodes: Vec<Dot>,
}

/// From which zoom each region and node is drawn (§ 3.1), 17 for none; and from which zoom
/// what a region holds is.
pub struct Shown {
    pub regions: Vec<u8>,
    pub open: Vec<u8>,
    pub nodes: Vec<u8>,
}

impl Shown {
    pub fn deepest(&self) -> u8 {
        let all = self.regions.iter().chain(&self.nodes).copied();
        all.filter(|&z| z <= 16).max().unwrap_or(0)
    }
}

/// A disc inside `outer` with the radius `outer.2 · f`, `f` in `[lo, hi)`: its centre is at
/// most `0.99 (R − r)` from that of `outer`, so containment (§ 3.5) holds after rounding.
fn within(rng: &mut SplitMix64, outer: Disc, lo: f32, hi: f32) -> Disc {
    let r = outer.2 * between(rng, lo, hi);
    let room = (outer.2 - r) * 0.7;
    (
        outer.0 + between(rng, -room, room),
        outer.1 + between(rng, -room, room),
        r,
    )
}

fn apart(a: Disc, b: Disc) -> bool {
    let (dx, dy) = (f64::from(a.0 - b.0), f64::from(a.1 - b.1));
    let both = f64::from(a.2) + f64::from(b.2);
    dx * dx + dy * dy > both * both * 1.0001
}

/// A name of a node: some are long, some are addresses.
pub fn name(v: usize) -> String {
    match v % 7 {
        0 => format!(
            "0x{:040x}",
            (v as u128 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C)
        ),
        1 => format!("Lista de episódios da série número {v}"),
        2 if v % 2 == 0 => format!("{v} {}", "ß名".repeat(60)),
        _ => format!("node-{v}"),
    }
}

pub const ROOT: Disc = (0.5, 0.5, 0.5);

impl Tree {
    /// The tree of `regions`, the parent, the kind and the disc of each, and of `nodes`, the
    /// region, the disc and the name of each.
    pub fn of(regions: &[(usize, RegionKind, Disc)], nodes: &[(usize, Disc, &str)]) -> Self {
        let group =
            |&(parent, kind, disc): &(usize, RegionKind, Disc)| Group::new(parent, kind, disc);
        let dot = |&(home, disc, name): &(usize, Disc, &str)| Dot {
            home,
            disc,
            name: name.into(),
        };
        Self {
            regions: regions.iter().map(group).collect(),
            nodes: nodes.iter().map(dot).collect(),
        }
    }

    /// A random tree of three levels: a super level, communities or `groups`, then
    /// subcommunities. One region of the second level is a leaf: an aggregate, or the nodes
    /// without a group. A group that is cut holds two nodes outside its children. Unless
    /// `nested`, the discs are anywhere in the map.
    pub fn random(rng: &mut SplitMix64, groups: bool, nested: bool) -> Self {
        let mut tree = Self::of(&[(0, RegionKind::Root, ROOT)], &[]);
        let mut discs = vec![(ROOT, 0)];
        let mut leaf = None;
        let place = |rng: &mut SplitMix64, outer, lo, hi, others: &mut Vec<Disc>| {
            for _ in 0..200 {
                let d = within(rng, outer, lo, hi);
                if others.iter().all(|&o| apart(d, o)) {
                    others.push(d);
                    return Some(d);
                }
            }
            None
        };
        let mut g = 0;
        while g < tree.regions.len() {
            let (disc, depth) = discs[g];
            let mut inside = Vec::new();
            if depth == 2 && leaf.is_none() {
                leaf = Some(g);
                let kind = if groups {
                    RegionKind::Ungrouped
                } else {
                    RegionKind::Aggregate
                };
                tree.regions[g] = Group::new(tree.regions[g].parent, kind, disc);
            } else if depth < 3 {
                for _ in 0..2 + rng.below(3) {
                    if let Some(d) = place(rng, disc, 0.2, 0.42, &mut inside) {
                        let kind = match depth {
                            0 => RegionKind::Super,
                            1 if groups => RegionKind::Group,
                            1 => RegionKind::Community,
                            _ => RegionKind::Subcommunity,
                        };
                        tree.regions.push(Group::new(g, kind, d));
                        discs.push((d, depth + 1));
                    }
                }
            }
            let nodes = match inside.len() {
                0 => 1 + rng.below(5),
                _ if groups && depth == 2 => 2,
                _ => 0,
            };
            for _ in 0..nodes {
                if let Some(disc) = place(rng, disc, 0.12, 0.13, &mut inside) {
                    tree.nodes.push(Dot {
                        home: g,
                        disc,
                        name: String::new(),
                    });
                }
            }
            g += 1;
        }
        // The ids of the graph have nothing to do with the map's order.
        let mix = rng.permutation(tree.nodes.len() as u32);
        let nodes = mix.iter().map(|&v| tree.nodes[v as usize].clone());
        tree.nodes = nodes
            .enumerate()
            .map(|(v, dot)| Dot {
                name: name(v),
                ..dot
            })
            .collect();
        tree.renumber();
        if !nested {
            let anywhere = |rng: &mut SplitMix64, d: &mut Disc| {
                (d.0, d.1) = (between(rng, 0.0, 1.0), between(rng, 0.0, 1.0));
            };
            tree.regions[1..]
                .iter_mut()
                .for_each(|g| anywhere(rng, &mut g.disc));
            tree.nodes
                .iter_mut()
                .for_each(|v| anywhere(rng, &mut v.disc));
        }
        tree
    }

    /// Whether region `g` holds node `v`.
    pub fn holds(&self, g: usize, v: usize) -> bool {
        let mut t = self.nodes[v].home;
        while t != 0 && t != g {
            t = self.regions[t].parent;
        }
        t == g
    }

    pub fn members(&self, g: usize) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&v| self.holds(g, v))
            .collect()
    }

    pub fn children(&self, p: usize) -> Vec<usize> {
        (1..self.regions.len())
            .filter(|&c| self.regions[c].parent == p)
            .collect()
    }

    pub fn depth(&self, g: usize) -> usize {
        if g == 0 { 0 } else { 1 + self.around(g).len() }
    }

    /// The regions around `g`, the nearest first, without the root.
    pub fn around(&self, g: usize) -> Vec<usize> {
        let up = |&g: &usize| Some(self.regions[g].parent);
        std::iter::successors(up(&g), up)
            .take_while(|&g| g != 0)
            .collect()
    }

    /// Numbers the regions breadth first, children by node count, larger first (§ 3.2).
    fn renumber(&mut self) {
        let mut order = vec![0];
        let mut k = 0;
        while k < order.len() {
            let mut kids = self.children(order[k]);
            kids.sort_by_key(|&c| (Reverse(self.members(c).len()), c));
            order.extend(kids);
            k += 1;
        }
        let mut id_of = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            id_of[old] = new;
        }
        self.regions = order
            .iter()
            .map(|&old| Group {
                parent: id_of[self.regions[old].parent],
                ..self.regions[old].clone()
            })
            .collect();
        for d in &mut self.nodes {
            d.home = id_of[d.home];
        }
    }

    /// The nodes in map order (§ 5.5).
    pub fn order(&self) -> Vec<usize> {
        fn lay_out(tree: &Tree, g: usize, order: &mut Vec<usize>) {
            for c in tree.children(g) {
                lay_out(tree, c, order);
            }
            order.extend((0..tree.nodes.len()).filter(|&v| tree.nodes[v].home == g));
        }
        let mut order = Vec::new();
        lay_out(self, 0, &mut order);
        order
    }

    /// § 3.1.
    pub fn shown(&self) -> Shown {
        let count = self.regions.len();
        let (mut never, mut zmin, mut open) = (vec![true; count], vec![17; count], vec![0; count]);
        // The nearest drawn region that holds what is in `g`, 0 for none.
        let nearest = |never: &[bool], mut g: usize| {
            while g != 0 && never[g] {
                g = self.regions[g].parent;
            }
            g
        };
        for g in 1..count {
            let (region, above) = (&self.regions[g], &self.regions[self.regions[g].parent]);
            let d = nearest(&never, region.parent);
            let fills =
                d != 0 && 10.0 * f64::from(region.disc.2) > 9.0 * f64::from(self.regions[d].disc.2);
            let folded =
                region.kind == RegionKind::Aggregate && above.kind == RegionKind::Aggregate;
            never[g] = fills || folded;
            if never[g] {
                open[g] = open[d];
            } else {
                zmin[g] = size(region.disc.2, RULE.region_px).max(open[d]);
                open[g] = size(region.disc.2, RULE.open_px).max(zmin[g]);
            }
        }
        let nodes = self.nodes.iter();
        Shown {
            nodes: nodes
                .map(|v| size(v.disc.2, RULE.node_px).max(open[v.home]))
                .collect(),
            regions: zmin,
            open,
        }
    }

    /// The first zoom at which a node that region `g` holds is drawn.
    pub fn first_node(&self, g: usize, shown: &Shown) -> Option<u8> {
        let nodes = self.members(g).into_iter().map(|v| shown.nodes[v]);
        nodes.filter(|&z| z <= 16).min()
    }

    /// The tiles (§ 3.5): every entity in every tile its disc meets and does not cover, with
    /// the deepest region that covers the tile, whether the file has the tile or not
    /// ([`is_new`]). `names` are those that a user gave the regions, and `main` the main
    /// members of each.
    pub fn tiles(
        &self,
        degree: &[u64],
        names: Option<&[String]>,
        main: &[Vec<usize>],
        nested: bool,
    ) -> Vec<Tile> {
        let shown = self.shown();
        let deepest = shown.deepest();
        let lines = (0..self.regions.len()).map(|g| {
            let given = names.map(|n| n[g].as_str()).filter(|n| !n.is_empty());
            let given: Vec<&str> = match given {
                Some(name) => vec![name],
                None => main[g].iter().map(|&v| &self.nodes[v].name[..]).collect(),
            };
            match given[..] {
                [] => vec![self.key(g)],
                _ => given.into_iter().map(short).collect(),
            }
        });
        let texts = Texts {
            lines: lines.collect(),
            nodes: self.nodes.iter().map(|v| short(&cut(&v.name))).collect(),
        };
        let own = |g: usize| {
            main[g]
                .first()
                .copied()
                .filter(|&v| self.nodes[v].home == g && self.members(g).len() > 1)
        };
        let own: Vec<Option<usize>> = (0..self.regions.len()).map(own).collect();
        let labels = Labels::place(self, &shown, degree, &texts, &own);
        let region = |g: usize| Region {
            z_top: labels.regions[g].top,
            z_off: labels.regions[g].off,
            ..self.record(g, &shown)
        };
        // The regions that cover a tile, each deeper than the one before.
        let mut covered: BTreeMap<(u8, u32, u32), usize> = BTreeMap::new();
        let mut tiles: BTreeMap<(u8, u32, u32), Tile> = BTreeMap::new();
        let at = |z, x, y| ((z, x, y), Tile::new(z, x, y));
        for g in 1..self.regions.len() {
            for (z, x, y) in touched(self.regions[g].disc, shown.regions[g], deepest) {
                if covers(self.regions[g].disc, z, x, y) {
                    if nested {
                        covered.insert((z, x, y), g);
                    }
                } else {
                    let (place, new) = at(z, x, y);
                    let t = tiles.entry(place).or_insert(new);
                    t.regions.push(region(g));
                }
            }
        }
        for (v, dot) in self.nodes.iter().enumerate() {
            for (z, x, y) in touched(dot.disc, shown.nodes[v], deepest) {
                if !covers(dot.disc, z, x, y) {
                    let (place, new) = at(z, x, y);
                    let t = tiles.entry(place).or_insert(new);
                    t.strings.push(cut(&dot.name));
                    t.nodes.push(Node {
                        id: v as u32,
                        region: dot.home as u32,
                        x: dot.disc.0,
                        y: dot.disc.1,
                        r: dot.disc.2,
                        name: t.strings.len() as u32 - 1,
                        degree: degree[v],
                        colour: self.colour(dot.home),
                        zmin: shown.nodes[v],
                        z_on: labels.nodes[v][0],
                        z_below: labels.nodes[v][1],
                    });
                }
            }
        }
        tiles.entry((0, 0, 0)).or_insert(Tile::new(0, 0, 0));
        for (&(z, x, y), &g) in &covered {
            let (place, new) = at(z, x, y);
            let t = tiles.entry(place).or_insert(new);
            t.cover = g as u32;
            t.regions.push(region(g));
            t.regions.sort_by_key(|g| g.id);
        }
        let mut tiles: Vec<Tile> = tiles.into_values().collect();
        for t in &mut tiles {
            for (row, g) in t.regions.iter().enumerate() {
                for (text, z_on) in labels.regions[g.id as usize].held(t.z) {
                    t.strings.push(text.clone());
                    t.lines.push(Line {
                        region: row as u32,
                        text: t.strings.len() as u32 - 1,
                        z_on: *z_on,
                    });
                }
            }
            sort_strings(t);
        }
        tiles.sort_by_key(|t| tile_id(t.z, t.x, t.y));
        tiles
    }

    /// The key of region `g` (§ 3.4).
    pub fn key(&self, g: usize) -> String {
        let siblings = self.children(self.regions[g].parent);
        let rank = siblings.iter().position(|&s| s == g).unwrap_or(0);
        let Group { kind, merged, .. } = self.regions[g];
        key(kind, rank as u32 + 1, merged)
    }

    fn colour(&self, g: usize) -> u8 {
        let around = self.around(g);
        let rest = |&g: &usize| {
            matches!(
                self.regions[g].kind,
                RegionKind::Aggregate | RegionKind::Other | RegionKind::Ungrouped
            )
        };
        if rest(&g) || around.iter().any(rest) {
            return 5;
        }
        (around.last().copied().unwrap_or(g) % 5) as u8
    }

    /// The record of region `g`, but for its label.
    pub fn record(&self, g: usize, shown: &Shown) -> Region {
        let Group { disc, kind, .. } = self.regions[g];
        Region {
            id: g as u32,
            x: disc.0,
            y: disc.1,
            r: disc.2,
            nodes: self.members(g).len() as u64,
            kind,
            colour: self.colour(g),
            depth: self.depth(g) as u8,
            zmin: shown.regions[g],
            z_nodes: self.first_node(g, shown),
            z_top: None,
            z_off: None,
        }
    }
}

/// Whether a map has `t`, a tile with all that it holds: at zoom 0, or where something begins.
pub fn is_new(t: &Tile) -> bool {
    let zmin = t.regions.iter().map(|g| g.zmin);
    let zmin = zmin.chain(t.nodes.iter().map(|v| v.zmin));
    let lines = t.lines.iter().map(|l| (l.z_on + 2) / 4);
    t.z == 0 || zmin.chain(lines).any(|z| z == t.z)
}

/// The tile `(z, x, y)`, which the file does not have, as a reader draws it from `above`, the
/// nearest tile above it that the file has (§ 3.5). `nested`: the layout is of nested discs.
pub fn drawn_from(above: &Tile, (z, x, y): (u8, u32, u32), nested: bool) -> Tile {
    let mut t = above.clone();
    (t.z, t.x, t.y) = (z, x, y);
    t.cover = 0;
    let mut deepest = 0;
    for g in &above.regions {
        if nested && covers((g.x, g.y, g.r), z, x, y) && g.depth > deepest {
            (t.cover, deepest) = (g.id, g.depth);
        }
    }
    let here = |d: Disc| meets(d, z, x, y) && !covers(d, z, x, y);
    let kept = |g: &Region| g.id == t.cover || here((g.x, g.y, g.r));
    t.lines.retain_mut(|l| {
        let g = &above.regions[l.region as usize];
        let before = above.regions[..l.region as usize].iter();
        l.region = before.filter(|g| kept(g)).count() as u32;
        kept(g) && g.z_off.is_none_or(|off| off + 2 > 4 * z)
    });
    t.regions.retain(kept);
    t.nodes.retain(|v| here((v.x, v.y, v.r)));
    sort_strings(&mut t);
    t
}

/// The tiles that a disc meets, from zoom `from` to `deepest`.
fn touched(disc: Disc, from: u8, deepest: u8) -> Vec<(u8, u32, u32)> {
    let mut out = Vec::new();
    for z in from..=deepest {
        let n = 1_u32 << z;
        // A tile more on each side than the box of the disc.
        let range = |c: f32| {
            let at = |v: f32| ((v * n as f32).floor() as i64).clamp(0, i64::from(n) - 1) as u32;
            at(c - disc.2).saturating_sub(1)..=(at(c + disc.2) + 1).min(n - 1)
        };
        for x in range(disc.0) {
            for y in range(disc.1) {
                if meets(disc, z, x, y) {
                    out.push((z, x, y));
                }
            }
        }
    }
    out
}
