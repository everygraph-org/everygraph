// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A map tree with its discs and its nodes, and what § 3 draws of it: from which zoom, in
//! which tiles, with which labels.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use everygraph_map::egmap::{Node, Region, RegionKind, Tile, tile_id};
use everygraph_oracle::rng::SplitMix64;

use super::hues::{COLOURED, NEUTRAL, hues};
use super::labels::{Label, Labels, Says, Texts, cut, short};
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
/// what a region holds is. And the colour of each region.
pub struct Shown {
    pub regions: Vec<u8>,
    pub open: Vec<u8>,
    pub nodes: Vec<u8>,
    pub colours: Vec<u8>,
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
            colours: self.colours(),
        }
    }

    /// The first zoom at which a node that region `g` holds is drawn.
    pub fn first_node(&self, g: usize, shown: &Shown) -> Option<u8> {
        let nodes = self.members(g).into_iter().map(|v| shown.nodes[v]);
        nodes.filter(|&z| z <= 16).min()
    }

    /// What is drawn of it. `names` are those that a user gave the regions, and `main` the main
    /// members of each.
    pub fn drawn(
        &self,
        degree: &[u64],
        names: Option<&[String]>,
        main: &[Vec<usize>],
        nested: bool,
    ) -> Drawn {
        let shown = self.shown();
        // The name that a user gave a region, or that of its first main member, in the short form.
        // One of small regions has none.
        let name = |g: usize| {
            let given = names.map(|n| &n[g][..]).filter(|n| !n.is_empty());
            let given = given.or_else(|| main[g].first().map(|&v| &self.nodes[v].name[..]));
            let given = given.filter(|_| self.regions[g].merged == 0);
            given.map_or_else(String::new, |name| short(&cut(name)))
        };
        let said: Vec<String> = (0..self.regions.len()).map(name).collect();
        let says = |(g, name): (usize, &String)| {
            Says::of(name, self.regions[g].merged, self.members(g).len() as u64)
        };
        let texts = Texts {
            regions: said.iter().enumerate().map(says).collect(),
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
        let region = |(g, label): (usize, Label)| {
            let name = said[g].clone();
            let name = if label.on.is_some() {
                name
            } else {
                String::new()
            };
            (label.put(self.record(g, &shown)), name)
        };
        let node = |(v, dot): (usize, &Dot)| {
            let node = Node {
                id: v as u32,
                region: dot.home as u32,
                x: dot.disc.0,
                y: dot.disc.1,
                r: dot.disc.2,
                name: 0,
                degree: degree[v],
                colour: shown.colours[dot.home],
                zmin: shown.nodes[v],
                z_on: labels.nodes[v][0],
                z_below: labels.nodes[v][1],
            };
            (node, cut(&dot.name))
        };
        Drawn {
            nodes: self.nodes.iter().enumerate().map(node).collect(),
            regions: (labels.regions.into_iter().enumerate().skip(1))
                .map(region)
                .collect(),
            nested,
        }
    }

    /// The colour of each region (§ 3.2).
    fn colours(&self) -> Vec<u8> {
        let rest = |g: usize| {
            matches!(
                self.regions[g].kind,
                RegionKind::Aggregate | RegionKind::Other | RegionKind::Ungrouped
            )
        };
        let mut tops = self.children(0);
        tops.truncate(COLOURED);
        let top = |&g: &usize| (self.regions[g].disc, self.members(g).len() as u64, rest(g));
        let hues = hues(&tops.iter().map(top).collect::<Vec<_>>());
        let colour = |g: usize| {
            let mut way = self.around(g);
            way.insert(0, g);
            let top = tops.iter().position(|top| way.contains(top));
            let is_rest = way.iter().any(|&g| g > 0 && rest(g));
            top.filter(|_| !is_rest).map_or(NEUTRAL, |at| hues[at])
        };
        (0..self.regions.len()).map(colour).collect()
    }

    /// The record of region `g`, but for its label.
    pub fn record(&self, g: usize, shown: &Shown) -> Region {
        let Group { disc, kind, .. } = self.regions[g];
        Region {
            id: g as u32,
            x: disc.0,
            y: disc.1,
            r: disc.2,
            name: 0,
            merged: self.regions[g].merged,
            nodes: self.members(g).len() as u64,
            kind,
            colour: shown.colours[g],
            depth: self.depth(g) as u8,
            zmin: shown.regions[g],
            z_nodes: self.first_node(g, shown),
            z_on: None,
            z_full: None,
            z_top: None,
            z_edge: None,
            z_off: None,
        }
    }
}

/// What a map draws (§ 3): the record of each region and of each node, by its id, with what is
/// written on it.
#[derive(Clone, Default)]
pub struct Drawn {
    regions: Vec<(Region, String)>,
    nodes: Vec<(Node, String)>,
    /// Whether the layout is of nested discs.
    nested: bool,
}

impl Drawn {
    /// What the tile `(z, x, y)` holds, whether the file has it or not (§ 3.5): each entity whose
    /// disc meets it and does not cover it, and the deepest region that covers it.
    pub fn tile(&self, (z, x, y): (u8, u32, u32)) -> Tile {
        let mut t = Tile::new(z, x, y);
        let covers = |disc| covers(disc, z, x, y);
        let here = |disc| meets(disc, z, x, y) && !covers(disc);
        let regions = || self.regions.iter().filter(|(g, _)| g.zmin <= z);
        let covering = regions().filter(|(g, _)| self.nested && covers((g.x, g.y, g.r)));
        // The ids go down the tree.
        t.cover = covering.map(|(g, _)| g.id).max().unwrap_or(0);
        for (g, name) in regions() {
            if g.id == t.cover || here((g.x, g.y, g.r)) {
                t.strings.push(name.clone());
                let name = t.strings.len() as u32 - 1;
                t.regions.push(Region { name, ..*g });
            }
        }
        for (v, name) in &self.nodes {
            if v.zmin <= z && here((v.x, v.y, v.r)) {
                t.strings.push(name.clone());
                let name = t.strings.len() as u32 - 1;
                t.nodes.push(Node { name, ..*v });
            }
        }
        sort_strings(&mut t);
        t
    }

    /// The tiles of the file: that of zoom 0, and each in which something begins.
    pub fn tiles(&self) -> Vec<Tile> {
        let mut places = BTreeSet::from([(0, 0, 0)]);
        for (g, _) in &self.regions {
            places.extend(touched((g.x, g.y, g.r), g.zmin));
        }
        for (v, _) in &self.nodes {
            places.extend(touched((v.x, v.y, v.r), v.zmin));
        }
        let tiles = places.into_iter().map(|at| self.tile(at));
        let mut tiles: Vec<Tile> = tiles.filter(is_new).collect();
        tiles.sort_by_key(|t| tile_id(t.z, t.x, t.y));
        tiles
    }
}

/// Whether a map has `t`, a tile with all that it holds: at zoom 0, or where something begins.
pub fn is_new(t: &Tile) -> bool {
    let zmin = t.regions.iter().map(|g| g.zmin);
    let mut zmin = zmin.chain(t.nodes.iter().map(|v| v.zmin));
    t.z == 0 || zmin.any(|z| z == t.z)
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
    t.regions.retain(kept);
    t.nodes.retain(|v| here((v.x, v.y, v.r)));
    sort_strings(&mut t);
    t
}

/// The tiles of zoom `z` that a disc meets; none at a zoom that no map has.
fn touched(disc: Disc, z: u8) -> Vec<(u8, u32, u32)> {
    if z > 16 {
        return Vec::new();
    }
    let n = 1_u32 << z;
    // A tile more on each side than the box of the disc.
    let range = |c: f32| {
        let at = |v: f32| ((v * n as f32).floor() as i64).clamp(0, i64::from(n) - 1) as u32;
        at(c - disc.2).saturating_sub(1)..=(at(c + disc.2) + 1).min(n - 1)
    };
    let places = range(disc.0).flat_map(|x| range(disc.1).map(move |y| (z, x, y)));
    places.filter(|&(z, x, y)| meets(disc, z, x, y)).collect()
}
