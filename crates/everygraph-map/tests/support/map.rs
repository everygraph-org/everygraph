// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whole maps: a pyramid placed by § 3 (every entity in every tile its disc meets and
//! does not cover, from its `zmin` on) with the arrays of § 5, each computed from the
//! graph by its definition.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Add;

use everygraph_core::{ByteSink, Memory, MemorySource};
use everygraph_map::egmap::{
    Amount, Anchor, EgmapError, Element, KnownLayer, Label, Layer, LayerType, LayoutKind, Level,
    MapInfo, MapWriter, Measure, MeasureKind, Metadata, Node, Origin, Region, RegionKind, Source,
    Step, Tile, TimeUnit, Values, Window, tile_id, tile_of_id,
};
use everygraph_oracle::rng::SplitMix64;

use super::{RULE, between, covers, meets, node_zmin, region_zmin, size, sort_strings};

/// The values of one array.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
    F32(Vec<f32>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    F64(Vec<f64>),
    I128(Vec<i128>),
    I256(Vec<[u8; 32]>),
}

macro_rules! data {
    ($($kind:ident $t:ty),*) => {
        $(impl From<Vec<$t>> for Data {
            fn from(v: Vec<$t>) -> Self {
                Self::$kind(v)
            }
        })*

        impl Data {
            /// Two parts, cut at a third.
            fn parts(&self) -> [Values<'_>; 2] {
                match self {
                    $(Self::$kind(v) => {
                        let (a, b) = v.split_at(v.len() / 3);
                        [Values::$kind(a), Values::$kind(b)]
                    })*
                }
            }

            pub fn keep(&mut self, n: usize) {
                match self {
                    $(Self::$kind(v) => v.truncate(n),)*
                }
            }
        }
    };
}

data!(
    U8 u8, U16 u16, U32 u32, U64 u64, F32 f32, I32 i32, I64 i64, F64 f64, I128 i128,
    I256 [u8; 32]
);

impl Data {
    pub fn element(&self) -> Element {
        self.parts()[0].element()
    }

    /// The little-endian bytes of the values.
    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Self::U8(v) => v.clone(),
            Self::U16(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::U32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::U64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::F32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::I32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::I64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::F64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::I128(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            Self::I256(v) => v.concat(),
        }
    }
}

/// `x · 2^120` as a 32-byte integer: past 16 bytes for any `x` of more than 8 bits, and
/// below 76 digits for any `i64`.
pub fn far(x: i64) -> [u8; 32] {
    let mut out = [if x < 0 { 0xFF } else { 0 }; 32];
    out[..15].fill(0);
    out[15..31].copy_from_slice(&i128::from(x).to_le_bytes());
    out
}

/// `x` as a 32-byte integer.
fn wide(x: i128) -> [u8; 32] {
    let mut out = [if x < 0 { 0xFF } else { 0 }; 32];
    out[..16].copy_from_slice(&x.to_le_bytes());
    out
}

/// The values of a chunk: `chunk`, or the fewest of `width` bytes that a chunk may hold
/// (§ 5.1).
pub fn chunk_of(width: usize, chunk: u32) -> u32 {
    chunk.max(1024_usize.div_ceil(width) as u32)
}

/// A map: what the section table, the metadata, the tiles and the arrays hold.
#[derive(Clone)]
pub struct Map {
    pub info: MapInfo,
    pub metadata: Metadata,
    pub tiles: Vec<Tile>,
    pub arrays: BTreeMap<String, Data>,
}

impl Map {
    pub fn set(&mut self, name: &str, data: impl Into<Data>) {
        self.arrays.insert(name.to_owned(), data.into());
    }

    pub fn u8s(&mut self, name: &str) -> &mut Vec<u8> {
        match self.arrays.get_mut(name) {
            Some(Data::U8(v)) => v,
            d => panic!("{name}: {d:?}"),
        }
    }

    pub fn u32s(&mut self, name: &str) -> &mut Vec<u32> {
        match self.arrays.get_mut(name) {
            Some(Data::U32(v)) => v,
            d => panic!("{name}: {d:?}"),
        }
    }

    pub fn u64s(&mut self, name: &str) -> &mut Vec<u64> {
        match self.arrays.get_mut(name) {
            Some(Data::U64(v)) => v,
            d => panic!("{name}: {d:?}"),
        }
    }

    /// Writes the map into `sink`, every array in chunks of `chunk` values, or of 1 KiB
    /// where that is more ([`chunk_of`]), in an order that is not the names'.
    pub fn write_into<K: ByteSink>(&self, sink: K, chunk: u32) -> Result<K, EgmapError> {
        let mut w = MapWriter::create(sink, &Memory::unlimited(), self.info)?;
        for t in &self.tiles {
            w.add_tile(t)?;
        }
        for (name, data) in self.arrays.iter().rev() {
            w.begin_array(
                name,
                data.element(),
                chunk_of(data.element().width(), chunk),
            )?;
            for part in data.parts() {
                w.write_values(part)?;
            }
            w.end_array()?;
        }
        w.finish(&self.metadata)
    }

    pub fn write(&self, chunk: u32) -> Vec<u8> {
        self.write_into(MemorySource::new(Vec::new()), chunk)
            .unwrap()
            .into_inner()
    }
}

/// The metadata of a map of a whole undirected graph of `nodes` nodes and `edges`
/// edges, which counts pairs alone.
pub fn metadata(nodes: u64, edges: u64) -> Metadata {
    Metadata {
        name: "test \"graph\"\n".into(),
        description: "a pyramid of nested discs".into(),
        attribution: "tests/support".into(),
        zoom: RULE,
        source: Source {
            graph: Some([0xA7; 32]),
            nodes,
            edges,
            directed: false,
            view: None,
            hierarchy: Origin::Result {
                operation: "map".into(),
                column: None,
                key: Some([0x1B; 16]),
            },
            layout: LayoutKind::NestedDiscs,
            engine: "everygraph 0.0.0".into(),
            seed: 0,
        },
        measures: vec![Measure {
            name: "m1".into(),
            kind: MeasureKind::Pairs,
        }],
        levels: vec![
            Level {
                modularity: Some(0.71),
                baseline: Some(1e-3),
                weak: false,
            },
            Level {
                modularity: Some(-0.25),
                baseline: None,
                weak: true,
            },
        ],
        layers: BTreeMap::new(),
    }
}

/// A map without tiles or edges whose regions are `rows`: the parent, the kind and the
/// nodes of each, the root first. The nodes are in map order.
pub fn bare(rows: &[(u32, RegionKind, u64)]) -> Map {
    let nodes = rows[0].2;
    let mut map = Map {
        info: MapInfo {
            nodes,
            regions: rows.len() as u64,
            edges: 0,
            summary: 0,
        },
        metadata: metadata(nodes, 0),
        tiles: Vec::new(),
        arrays: BTreeMap::new(),
    };
    let merged = |k| u32::from(matches!(k, RegionKind::Aggregate | RegionKind::Other)) * 3;
    map.set(
        "regions.parent",
        rows.iter().map(|r| r.0).collect::<Vec<_>>(),
    );
    map.set(
        "regions.kind",
        rows.iter().map(|r| r.1.code()).collect::<Vec<_>>(),
    );
    map.set(
        "regions.nodes",
        rows.iter().map(|r| r.2).collect::<Vec<_>>(),
    );
    map.set(
        "regions.merged",
        rows.iter().map(|r| merged(r.1)).collect::<Vec<_>>(),
    );
    map.set("regions.partner", vec![0_u32; rows.len()]);
    if nodes > 0 {
        map.set("regions.first", firsts(rows));
        let order: Vec<u32> = (0..nodes as u32).collect();
        map.set("order.map", order.clone());
        map.set("order.inverse", order);
    }
    for array in ["internal", "external"] {
        map.set(&format!("measures.m1.{array}"), vec![0_u64; rows.len()]);
    }
    map
}

/// The first map position of each region (§ 5.5).
fn firsts(rows: &[(u32, RegionKind, u64)]) -> Vec<u64> {
    let mut first = vec![0; rows.len()];
    let mut next: Vec<u64> = vec![0; rows.len()];
    for (i, r) in rows.iter().enumerate().skip(1) {
        let p = r.0 as usize;
        first[i] = first[p] + next[p];
        next[p] += r.2;
    }
    first
}

/// A map of `count` empty tiles from zoom 9 on, with the root alone: enough tiles for
/// leaf directories.
pub fn empty_tiles(count: u64) -> Map {
    let mut map = bare(&[(0, RegionKind::Root, 0)]);
    let first = tile_id(9, 0, 0);
    map.tiles = (first..first + count)
        .map(|id| {
            let (z, x, y) = tile_of_id(id).unwrap();
            Tile::new(z, x, y)
        })
        .collect();
    map
}

/// A map without tiles whose region tree is a chain of `depth` super regions.
pub fn chain(depth: u32) -> Map {
    let mut rows = vec![(0, RegionKind::Root, 1)];
    rows.extend((0..depth).map(|p| (p, RegionKind::Super, 1)));
    bare(&rows)
}

/// What [`pyramid_of`] builds.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub seed: u64,
    pub zmax: u8,
    pub directed: bool,
    /// Regions of a grouping by a column with nulls, not communities; one of them holds
    /// two nodes outside its children.
    pub groups: bool,
    /// Discs inside one another; else at coordinates of their own.
    pub nested: bool,
}

/// The pyramid of an undirected graph under its communities.
pub fn pyramid(seed: u64, zmax: u8) -> Map {
    pyramid_of(Shape {
        seed,
        zmax,
        directed: false,
        groups: false,
        nested: true,
    })
}

#[derive(Clone, Copy)]
struct Disc {
    parent: usize,
    x: f32,
    y: f32,
    r: f32,
    depth: u8,
}

/// A disc inside `(px, py, pr)` with radius `pr · f`, `f` in `[lo, hi)`: its centre is
/// at most `0.99 (pr − r)` from the parent's, so containment (§ 3.5) holds after
/// rounding.
fn child(rng: &mut SplitMix64, px: f32, py: f32, pr: f32, lo: f32, hi: f32) -> (f32, f32, f32) {
    let r = pr * between(rng, lo, hi);
    let room = (pr - r) * 0.7;
    (
        px + between(rng, -room, room),
        py + between(rng, -room, room),
        r,
    )
}

/// A node: its region and its disc.
#[derive(Clone, Copy)]
struct Dot {
    home: usize,
    x: f32,
    y: f32,
    r: f32,
}

/// A pair of the graph: its ends, the rows behind it, and its sum of a column.
struct Pair {
    u: usize,
    v: usize,
    events: i64,
    amount: i64,
}

/// The tree in breadth first order, and which region holds what.
struct Tree {
    discs: Vec<Disc>,
    dots: Vec<Dot>,
}

impl Tree {
    /// Whether region `g` holds node `v`.
    fn holds(&self, g: usize, v: usize) -> bool {
        let mut t = self.dots[v].home;
        while t != 0 && t != g {
            t = self.discs[t].parent;
        }
        t == g
    }

    fn members(&self, g: usize) -> Vec<usize> {
        (0..self.dots.len()).filter(|&v| self.holds(g, v)).collect()
    }

    fn children(&self, p: usize) -> Vec<usize> {
        (1..self.discs.len())
            .filter(|&c| self.discs[c].parent == p)
            .collect()
    }

    fn top(&self, mut g: usize) -> usize {
        while self.discs[g].depth > 1 {
            g = self.discs[g].parent;
        }
        g
    }

    /// Renumbers the regions breadth first, children by node count, larger first
    /// (§ 3.2); gives the new id of each.
    fn renumber(&mut self) -> Vec<usize> {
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
        self.discs = order
            .iter()
            .map(|&old| Disc {
                parent: id_of[self.discs[old].parent],
                ..self.discs[old]
            })
            .collect();
        for d in &mut self.dots {
            d.home = id_of[d.home];
        }
        id_of
    }
}

/// A random map tree (a super level, communities or groups, subcommunities and one
/// aggregate), its nodes, a random graph on them with loops and repeated edges, and the
/// tiles of zooms 0 to `zmax` placed by § 3.
pub fn pyramid_of(shape: Shape) -> Map {
    let zmax = shape.zmax;
    let mut rng = SplitMix64::new(shape.seed);
    let root = Disc {
        parent: 0,
        x: 0.5,
        y: 0.5,
        r: 0.5,
        depth: 0,
    };
    let mut discs = vec![root];
    let mut i = 0;
    // The first region of depth 2 stays a leaf: the aggregate, or the ungrouped nodes.
    let mut leaf = 0;
    while i < discs.len() {
        let d = discs[i];
        // Without nesting a disc keeps its size and takes any place of the map.
        let around = if shape.nested { d } else { root };
        let place = |rng: &mut SplitMix64, lo, hi| {
            let (x, y, _) = child(rng, around.x, around.y, around.r, 0.0, 1e-6);
            let (cx, cy, r) = child(rng, d.x, d.y, d.r, lo, hi);
            if shape.nested { (cx, cy, r) } else { (x, y, r) }
        };
        if d.depth == 2 && leaf == 0 {
            leaf = i;
        } else if d.depth < 3 {
            // Siblings do not overlap, as in disc packing (§ 3.5): a few tries each.
            let mut placed: Vec<(f32, f32, f32)> = Vec::new();
            for _ in 0..2 + rng.below(3) {
                for _ in 0..200 {
                    let (x, y, r) = place(&mut rng, 0.15, 0.4);
                    let apart = placed.iter().all(|&(a, b, q)| {
                        let (dx, dy) = (f64::from(x - a), f64::from(y - b));
                        dx * dx + dy * dy > f64::from(r + q) * f64::from(r + q) * 1.0001
                    });
                    if apart {
                        placed.push((x, y, r));
                        discs.push(Disc {
                            parent: i,
                            x,
                            y,
                            r,
                            depth: d.depth + 1,
                        });
                        break;
                    }
                }
            }
        }
        i += 1;
    }
    let mut tree = Tree {
        discs,
        dots: Vec::new(),
    };
    for g in 1..tree.discs.len() {
        let d = tree.discs[g];
        let count = if tree.children(g).is_empty() {
            1 + rng.below(5)
        } else {
            u64::from(shape.groups && d.depth == 2) * 2
        };
        for _ in 0..count {
            let (x, y, r) = child(&mut rng, d.x, d.y, d.r, 0.08, 0.081);
            tree.dots.push(Dot { home: g, x, y, r });
        }
    }
    // The ids of the graph have nothing to do with the map's order.
    let n = tree.dots.len();
    let mix = rng.permutation(n as u32);
    tree.dots = mix.iter().map(|&v| tree.dots[v as usize]).collect();
    let leaf = tree.renumber()[leaf];
    let kinds: Vec<RegionKind> = (0..tree.discs.len())
        .map(|g| match tree.discs[g].depth {
            0 => RegionKind::Root,
            1 => RegionKind::Super,
            2 if g == leaf && shape.groups => RegionKind::Ungrouped,
            2 if g == leaf => RegionKind::Aggregate,
            2 if shape.groups => RegionKind::Group,
            2 => RegionKind::Community,
            _ => RegionKind::Subcommunity,
        })
        .collect();
    let mut found: BTreeMap<(usize, usize), Pair> = BTreeMap::new();
    for _ in 0..n * 3 {
        let (a, b) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
        let (u, v) = if shape.directed {
            (a, b)
        } else {
            (a.min(b), a.max(b))
        };
        let amount = rng.below(1 << 40) as i64 - (1 << 38);
        let pair = found.entry((u, v)).or_insert(Pair {
            u,
            v,
            events: 0,
            amount: 0,
        });
        pair.events += 1 + rng.below(3) as i64;
        pair.amount += amount;
    }
    let pairs: Vec<Pair> = found.into_values().collect();
    let rows: Vec<(u32, RegionKind, u64)> = tree
        .discs
        .iter()
        .zip(&kinds)
        .enumerate()
        .map(|(g, (d, &k))| (d.parent as u32, k, tree.members(g).len() as u64))
        .collect();
    let mut map = bare(&rows);
    map.info.edges = pairs.len() as u64;
    map.metadata = metadata(n as u64, pairs.len() as u64);
    map.metadata.source.directed = shape.directed;
    if !shape.nested {
        map.metadata.source.layout = LayoutKind::Coordinates;
    }
    let mut order: Vec<usize> = Vec::new();
    lay_out(&tree, 0, &mut order);
    let mut inverse = vec![0_u32; n];
    for (p, &v) in order.iter().enumerate() {
        inverse[v] = p as u32;
    }
    map.set(
        "order.map",
        order.iter().map(|&v| v as u32).collect::<Vec<_>>(),
    );
    map.set("order.inverse", inverse);
    map.set(
        "positions",
        tree.dots
            .iter()
            .flat_map(|d| [d.x, d.y])
            .collect::<Vec<_>>(),
    );
    let mut adjacent: Vec<BTreeMap<u32, u8>> = vec![BTreeMap::new(); n];
    let mut degree = vec![0_u64; n];
    for p in &pairs {
        if p.u == p.v {
            degree[p.u] += 2;
            continue;
        }
        *adjacent[p.u].entry(p.v as u32).or_default() |= 1;
        *adjacent[p.v].entry(p.u as u32).or_default() |= 2;
    }
    for v in 0..n {
        degree[v] += adjacent[v].len() as u64;
    }
    let mut offsets = vec![0_u64];
    for a in &adjacent {
        offsets.push(offsets[offsets.len() - 1] + a.len() as u64);
    }
    map.set("adjacency.offsets", offsets);
    map.set(
        "adjacency.targets",
        adjacent
            .iter()
            .flat_map(|a| a.keys().copied())
            .collect::<Vec<_>>(),
    );
    if shape.directed {
        map.set(
            "adjacency.dir",
            adjacent
                .iter()
                .flat_map(|a| a.values().copied())
                .collect::<Vec<_>>(),
        );
    }
    add_measures(&mut map, &tree, &pairs, &adjacent);
    if shape.groups {
        name_groups(&mut map, &kinds);
    }
    map.tiles = tiles(&tree, &kinds, &degree, zmax, shape.nested);
    map
}

/// The nodes of region `g` in map order (§ 5.5).
fn lay_out(tree: &Tree, g: usize, order: &mut Vec<usize>) {
    for c in tree.children(g) {
        lay_out(tree, c, order);
    }
    order.extend((0..tree.dots.len()).filter(|&v| tree.dots[v].home == g));
}

/// The matrix, and five measures: one of each kind and each type (§ 5.3), a decimal the
/// main one. Every amount is the sum over the pairs that its definition names.
fn add_measures(map: &mut Map, tree: &Tree, pairs: &[Pair], adjacent: &[BTreeMap<u32, u8>]) {
    let directed = map.metadata.source.directed;
    let regions = tree.discs.len();
    let sum = |f: &dyn Fn(&Pair) -> i64, keep: &dyn Fn(&Pair) -> bool| {
        pairs.iter().filter(|p| keep(p)).map(f).sum::<i64>()
    };
    // The siblings that a pair joins, as (parent, ranks).
    let mut joined: Vec<(usize, u32)> = Vec::new();
    for p in 0..regions {
        let kids = tree.children(p);
        let rank = |v| kids.iter().position(|&k| tree.holds(k, v));
        for e in pairs {
            if let (Some(i), Some(j)) = (rank(e.u), rank(e.v))
                && i != j
            {
                joined.push((p, (i.min(j) as u32 + 1) << 16 | (i.max(j) as u32 + 1)));
            }
        }
    }
    joined.sort_unstable();
    joined.dedup();
    let offsets: Vec<u64> = (0..=regions)
        .map(|p| joined.partition_point(|&(q, _)| q < p) as u64)
        .collect();
    map.set("matrix.offsets", offsets);
    map.set(
        "matrix.pairs",
        joined.iter().map(|j| j.1).collect::<Vec<_>>(),
    );
    let ends = |&(p, ranks): &(usize, u32)| {
        let kids = tree.children(p);
        let (i, j) = ((ranks >> 16) as usize, (ranks & 0xFFFF) as usize);
        (kids[i - 1], kids[j - 1])
    };
    let sum_kind = |column: &str, amount| MeasureKind::Sum {
        column: column.into(),
        digest: Some([0x5C; 32]),
        amount,
    };
    type Amounts = (MeasureKind, fn(&Pair) -> i64, fn(Vec<i64>) -> Data);
    let count = |v: Vec<i64>| Data::U64(v.iter().map(|&x| x as u64).collect());
    let measures: [Amounts; 5] = [
        (
            sum_kind("value", Amount::Decimal256(18)),
            |p| p.amount,
            |v| Data::I256(v.iter().map(|&x| far(x)).collect()),
        ),
        (MeasureKind::Pairs, |_| 1, count),
        (MeasureKind::Events, |p| p.events, count),
        (
            sum_kind("fee", Amount::Decimal128(-2)),
            |p| p.amount / 3 + p.events,
            |v| Data::I128(v.iter().map(|&x| i128::from(x) * 10_i128.pow(20)).collect()),
        ),
        (
            sum_kind("weight", Amount::Float64),
            |p| p.amount / 1024,
            |v| Data::F64(v.iter().map(|&x| x as f64 / 4.0).collect()),
        ),
    ];
    map.arrays.retain(|name, _| !name.starts_with("measures."));
    map.metadata.measures.clear();
    for (i, (kind, amount, data)) in measures.into_iter().enumerate() {
        let name = format!("m{}", i + 1);
        let each = |keep: &dyn Fn(usize, bool, bool) -> bool| {
            let of = |g: usize| {
                sum(&amount, &|p| {
                    keep(g, tree.holds(g, p.u), tree.holds(g, p.v))
                })
            };
            data((0..regions).map(of).collect())
        };
        let between = |from_first: bool, both: bool| {
            let of = |j: &(usize, u32)| {
                let (a, b) = ends(j);
                let (a, b) = if from_first { (a, b) } else { (b, a) };
                sum(&amount, &|p| {
                    let way = |a, b| tree.holds(a, p.u) && tree.holds(b, p.v);
                    way(a, b) || (both && way(b, a))
                })
            };
            data(joined.iter().map(of).collect())
        };
        let links = |out: bool, both: bool| {
            let of = |(v, a): (usize, &BTreeMap<u32, u8>)| {
                let of = |&u: &u32| {
                    let (a, b) = if out {
                        (v, u as usize)
                    } else {
                        (u as usize, v)
                    };
                    sum(&amount, &|p| {
                        (p.u, p.v) == (a, b) || (both && (p.u, p.v) == (b, a))
                    })
                };
                a.keys().map(of).collect::<Vec<_>>()
            };
            data(adjacent.iter().enumerate().flat_map(of).collect())
        };
        let mut arrays = vec![("internal", each(&|_, u, v| u && v))];
        if directed {
            arrays.push(("out", each(&|_, u, v| u && !v)));
            arrays.push(("in", each(&|_, u, v| !u && v)));
            arrays.push(("matrix.out", between(true, false)));
            arrays.push(("matrix.in", between(false, false)));
        } else {
            arrays.push(("external", each(&|_, u, v| u != v)));
            arrays.push(("matrix", between(true, true)));
        }
        if kind != MeasureKind::Pairs && directed {
            arrays.push(("links.out", links(true, false)));
            arrays.push(("links.in", links(false, false)));
        } else if kind != MeasureKind::Pairs {
            arrays.push(("links", links(true, true)));
        }
        for (array, values) in arrays {
            map.set(&format!("measures.{name}.{array}"), values);
        }
        map.metadata.measures.push(Measure { name, kind });
    }
    let partner = (0..regions).map(|g| {
        let mut best: Option<(i64, Reverse<usize>)> = None;
        for j in joined.iter().map(ends) {
            let mate = match j {
                (a, b) if a == g => b,
                (a, b) if b == g => a,
                _ => continue,
            };
            let way = |a, b, p: &Pair| tree.holds(a, p.u) && tree.holds(b, p.v);
            let amount = sum(&|p| p.amount, &|p| way(g, mate, p) || way(mate, g, p));
            best = best.max(Some((amount, Reverse(mate))));
        }
        best.map_or(0, |(_, Reverse(mate))| mate as u32)
    });
    map.set("regions.partner", partner.collect::<Vec<_>>());
}

/// Names the groups of a column of text with nulls; the other regions have no name.
fn name_groups(map: &mut Map, kinds: &[RegionKind]) {
    let words = ["Zürich", "Oslo", "名前", ""];
    let mut names: Vec<String> = Vec::new();
    for (i, k) in kinds.iter().enumerate() {
        names.push(match k {
            RegionKind::Group if i % 5 == 0 => "x".repeat(1021) + "…",
            RegionKind::Group => words[i % 4].into(),
            _ => String::new(),
        });
    }
    set_names(map, &names);
    map.metadata.source.hierarchy = Origin::Column {
        name: "city".into(),
        digest: Some([0x33; 32]),
    };
}

pub fn set_names(map: &mut Map, names: &[String]) {
    let mut offsets = vec![0_u64];
    for n in names {
        offsets.push(offsets[offsets.len() - 1] + n.len() as u64);
    }
    map.set("regions.name.offsets", offsets);
    map.set("regions.name.bytes", names.concat().into_bytes());
}

/// The tiles of the tree (§ 3.5): every entity in every tile its disc meets and does not
/// cover, and a tile without entities where its covering region differs from its parent
/// tile's.
fn tiles(tree: &Tree, kinds: &[RegionKind], degree: &[u64], zmax: u8, nested: bool) -> Vec<Tile> {
    let discs = &tree.discs;
    let mut zmin = vec![0_u8; discs.len()];
    for g in 1..discs.len() {
        let p = discs[g].parent;
        let parent = (p != 0).then(|| (discs[p].r, zmin[p]));
        zmin[g] = region_zmin(discs[g].r, parent, zmax);
    }
    let colour = |g: usize| (tree.top(g) % 5) as u8;
    let cover = |z: u8, x: u32, y: u32| -> usize {
        (1..discs.len())
            .filter(|&g| zmin[g] <= z && covers(discs[g].x, discs[g].y, discs[g].r, z, x, y))
            .filter(|_| nested)
            .max_by_key(|&g| discs[g].depth)
            .unwrap_or(0)
    };
    let mut tiles: Vec<Tile> = Vec::new();
    for z in 0..=zmax {
        for (x, y) in (0..1_u32 << z).flat_map(|x| (0..1_u32 << z).map(move |y| (x, y))) {
            let mut t = Tile::new(z, x, y);
            let drawn = |cx, cy, r| meets(cx, cy, r, z, x, y) && !covers(cx, cy, r, z, x, y);
            for (g, d) in discs.iter().enumerate().skip(1) {
                if zmin[g] <= z && drawn(d.x, d.y, d.r) {
                    t.regions.push(Region {
                        id: g as u32,
                        x: d.x,
                        y: d.y,
                        r: d.r,
                        nodes: tree.members(g).len() as u64,
                        kind: kinds[g],
                        colour: colour(g),
                        zmin: zmin[g],
                    });
                }
            }
            for (v, d) in tree.dots.iter().enumerate() {
                let from = node_zmin(d.r, (discs[d.home].r, zmin[d.home]), zmax);
                if from <= z && drawn(d.x, d.y, d.r) {
                    t.strings.push(format!("node-{v}"));
                    t.nodes.push(Node {
                        id: v as u32,
                        region: d.home as u32,
                        x: d.x,
                        y: d.y,
                        r: d.r,
                        name: t.strings.len() as u32 - 1,
                        degree: degree[v],
                        colour: colour(d.home),
                        zmin: from,
                    });
                }
            }
            let c = cover(z, x, y);
            t.cover = c as u32;
            let up = if z == 0 {
                0
            } else {
                cover(z - 1, x / 2, y / 2)
            };
            if t.regions.is_empty() && t.nodes.is_empty() && c == up {
                continue;
            }
            let entities: Vec<usize> = t.regions.iter().map(|g| g.id as usize).collect();
            let mut label = |entity: usize, text: String, z_on, z_off, anchor| {
                if z < z_off {
                    t.strings.push(text);
                    t.labels.push(Label {
                        entity: entity as u32,
                        text: t.strings.len() as u32 - 1,
                        z_on,
                        z_off,
                        anchor,
                    });
                }
            };
            let off = |g: usize| size(discs[g].r, RULE.label_off_px).min(zmax + 1);
            for (e, &g) in entities.iter().enumerate() {
                label(e, format!("#{g}"), zmin[g], off(g), Anchor::Centre);
            }
            for (j, v) in t.nodes.iter().enumerate().filter(|(_, v)| v.id % 3 == 0) {
                let text = format!("node-{}", v.id);
                label(entities.len() + j, text, v.zmin, zmax + 1, Anchor::Below);
            }
            if c != 0 {
                let e = entities.len() + t.nodes.len();
                label(e, format!("#{c}"), zmin[c], off(c), Anchor::Centre);
            }
            sort_strings(&mut t);
            tiles.push(t);
        }
    }
    tiles.sort_by_key(|t| tile_id(t.z, t.x, t.y));
    tiles
}

/// `v` as values of `element`: quarters for the floats, and 20 more digits, or 120 more
/// bits, for the decimals.
fn column(element: Element, v: &[i64]) -> Data {
    match element {
        Element::U8 => Data::U8(v.iter().map(|&x| x as u8).collect()),
        Element::U16 => Data::U16(v.iter().map(|&x| x as u16).collect()),
        Element::U32 => Data::U32(v.iter().map(|&x| x as u32).collect()),
        Element::U64 => Data::U64(v.iter().map(|&x| x as u64).collect()),
        Element::I32 => Data::I32(v.iter().map(|&x| x as i32).collect()),
        Element::I64 => Data::I64(v.to_vec()),
        Element::F32 => Data::F32(v.iter().map(|&x| x as f32 / 4.0).collect()),
        Element::F64 => Data::F64(v.iter().map(|&x| x as f64 / 4.0).collect()),
        Element::I128 => Data::I128(v.iter().map(|&x| i128::from(x) * 10_i128.pow(20)).collect()),
        Element::I256 => Data::I256(v.iter().map(|&x| far(x)).collect()),
        Element::Table => panic!("no values"),
    }
}

/// Adds the layer `name` of numbers of the type `values`: the value of the node at map
/// position `p` is `at(p)`, `None` for no value. With `bins`, a histogram too.
pub fn add_numbers(
    map: &mut Map,
    name: &str,
    values: LayerType,
    origin: Origin,
    at: impl Fn(u64) -> Option<i64>,
    bins: &[i64],
) {
    let element = values.element();
    let at: Vec<Option<i64>> = (0..map.info.nodes).map(at).collect();
    let per_region = add_nodes(map, name, element, &at);
    let of = |f: &dyn Fn(&[i64]) -> i64| per_region.iter().map(|v| f(v)).collect::<Vec<_>>();
    let sums = of(&|v| v.iter().sum());
    let sum = match element {
        Element::F32 | Element::F64 => column(Element::F64, &sums),
        Element::I256 => column(Element::I256, &sums),
        Element::I128 => Data::I256(
            sums.iter()
                .map(|&x| wide(i128::from(x) * 10_i128.pow(20)))
                .collect(),
        ),
        _ => Data::I128(sums.iter().map(|&x| i128::from(x)).collect()),
    };
    let least = of(&|v| v.iter().min().copied().unwrap_or(0));
    let most = of(&|v| v.iter().max().copied().unwrap_or(0));
    // The unit of the values that `column` stores, squared (§ 5.6): a decimal's integer.
    let unit = match element {
        Element::F32 | Element::F64 => 0.25,
        Element::I128 => 1e20,
        Element::I256 => (1_u128 << 120) as f64,
        _ => 1.0,
    };
    let spread = |v: &Vec<i64>| {
        let mean = v.iter().sum::<i64>() as f64 / v.len().max(1) as f64;
        let far = v.iter().map(|&x| (x as f64 - mean) * unit);
        far.map(|d| d * d).fold(0.0, f64::add)
    };
    map.set(&format!("layers.{name}.region.sum"), sum);
    map.set(
        &format!("layers.{name}.region.min"),
        column(element, &least),
    );
    map.set(&format!("layers.{name}.region.max"), column(element, &most));
    map.set(
        &format!("layers.{name}.region.m2"),
        per_region.iter().map(spread).collect::<Vec<_>>(),
    );
    if !bins.is_empty() {
        map.set(&format!("layers.{name}.bins"), column(element, bins));
        let hist: Vec<u64> = per_region
            .iter()
            .flat_map(|v| {
                let bin = |x: &i64| bins.partition_point(|b| b <= x) - 1;
                (0..bins.len()).map(move |b| v.iter().filter(|x| bin(x) == b).count() as u64)
            })
            .collect();
        map.set(&format!("layers.{name}.hist"), hist);
    }
    let layer = Layer::Known(Box::new(KnownLayer {
        title: format!("layer {name}"),
        origin,
        values,
        unit: (name == "l1").then(|| "EUR".into()),
        approximate: false,
    }));
    map.metadata.layers.insert(name.into(), layer);
}

/// Adds the layer `name` of a column of text: `at(p)` is the kind of the node at map
/// position `p`.
pub fn add_category(
    map: &mut Map,
    name: &str,
    origin: Origin,
    at: impl Fn(u64) -> Option<&'static str>,
) {
    let texts: Vec<Option<&str>> = (0..map.info.nodes).map(at).collect();
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for t in texts.iter().flatten() {
        *kinds.entry(t).or_default() += 1;
    }
    let mut kinds: Vec<(Reverse<usize>, &str)> =
        kinds.into_iter().map(|(k, n)| (Reverse(n), k)).collect();
    kinds.sort_unstable();
    let kinds: Vec<&str> = kinds.into_iter().map(|k| k.1).collect();
    let code = |t: &str| kinds.iter().position(|&k| k == t).unwrap() as i64;
    let codes: Vec<Option<i64>> = texts.iter().map(|t| t.map(code)).collect();
    let per_region = add_nodes(map, name, Element::U8, &codes);
    let hist: Vec<u64> = per_region
        .iter()
        .flat_map(|v| {
            (0..kinds.len() as i64).map(move |k| v.iter().filter(|&&x| x == k).count() as u64)
        })
        .collect();
    map.set(&format!("layers.{name}.hist"), hist);
    let layer = Layer::Known(Box::new(KnownLayer {
        title: format!("layer {name}"),
        origin,
        values: LayerType::Category(kinds.iter().map(|&k| k.into()).collect()),
        unit: None,
        approximate: false,
    }));
    map.metadata.layers.insert(name.into(), layer);
}

/// Sets the arrays that every layer has; gives the values of each region's nodes.
fn add_nodes(map: &mut Map, name: &str, element: Element, at: &[Option<i64>]) -> Vec<Vec<i64>> {
    let filled: Vec<i64> = at.iter().map(|v| v.unwrap_or(0)).collect();
    map.set(&format!("layers.{name}.node"), column(element, &filled));
    if at.iter().any(Option::is_none) {
        let mut valid = vec![0_u8; at.len().div_ceil(8)];
        for p in (0..at.len()).filter(|&p| at[p].is_some()) {
            valid[p / 8] |= 1 << (p % 8);
        }
        map.set(&format!("layers.{name}.valid"), valid);
    }
    let (first, nodes) = (
        map.u64s("regions.first").clone(),
        map.u64s("regions.nodes").clone(),
    );
    let per_region: Vec<Vec<i64>> = first
        .iter()
        .zip(&nodes)
        .map(|(&f, &n)| {
            at[f as usize..(f + n) as usize]
                .iter()
                .flatten()
                .copied()
                .collect()
        })
        .collect();
    map.set(
        &format!("layers.{name}.region.count"),
        per_region
            .iter()
            .map(|v| v.len() as u64)
            .collect::<Vec<_>>(),
    );
    per_region
}

/// One layer of each type, from each origin.
pub fn add_layers(map: &mut Map) {
    let key = Some([0x44; 16]);
    let types = [
        LayerType::Uint8,
        LayerType::Uint16,
        LayerType::Uint32,
        LayerType::Uint64,
        LayerType::Int32,
        LayerType::Int64,
        LayerType::Float32,
        LayerType::Float64,
        LayerType::Decimal128(6),
        LayerType::Decimal256(-3),
    ];
    for (i, values) in types.into_iter().enumerate() {
        let origin = match i % 3 {
            0 => Origin::Result {
                operation: "pagerank".into(),
                column: Some("score".into()),
                key,
            },
            1 => Origin::Column {
                name: "age".into(),
                digest: Some([0x21; 32]),
            },
            _ => Origin::Outside {
                name: "risk list".into(),
                kind: "decimal128(20, 2)".into(),
                digest: Some([0x65; 32]),
            },
        };
        let low = if matches!(i, 0..=3) { 0 } else { -90 };
        let at = |p: u64| {
            let x = (p as i64 * 37 + i as i64) % 180 + low;
            (i % 2 == 0 || p % 7 != 3).then_some(x)
        };
        // The bins start below the smallest value, at it, or are not there.
        let bins: &[i64] = match i % 3 {
            0 => &[low, low + 10, low + 95],
            1 => &[],
            _ => &[low],
        };
        add_numbers(map, &format!("l{}", i + 1), values, origin, at, bins);
    }
    let words = [Some("bank"), Some("exchange"), None, Some("bank"), Some("")];
    let column = |name: &str| Origin::Column {
        name: name.into(),
        digest: Some([0x22; 32]),
    };
    add_category(map, "l11", column("kind"), |p| words[p as usize % 5]);
    add_category(map, "l12", column("flagged"), |p| {
        Some(if p % 3 == 0 { "true" } else { "false" })
    });
    // A layer of text without a value has no kind.
    add_category(map, "l13", column("empty"), |_| None);
}

/// Makes `map` that of a part of its graph, chosen in four steps: each node had more
/// before it.
pub fn choose(map: &mut Map) {
    let nodes = map.info.nodes;
    map.set(
        "nodes.graph",
        (0..nodes as u32).map(|v| 3 * v + 2).collect::<Vec<_>>(),
    );
    let s = &mut map.metadata.source;
    s.nodes = 3 * nodes;
    s.edges += 1000;
    s.view = Some(vec![
        Step::Window(Box::new(Window {
            column: "at".into(),
            unit: Some(TimeUnit::Us),
            from: Some(1_709_251_200_000_000),
            to: None,
        })),
        Step::Window(Box::new(Window {
            column: "block".into(),
            unit: None,
            from: Some(-5),
            to: Some(i128::from(u64::MAX)),
        })),
        Step::Edges("amount > 10".into()),
        Step::Nodes("degree >= 2".into()),
        Step::NodeSet {
            nodes: nodes + 7,
            digest: Some([0x0D; 32]),
        },
    ]);
}

/// The summary of `map` under `k` nodes: no node or link, and no fingerprint (§ 7).
pub fn summary(mut map: Map, k: u32) -> Map {
    map.info.summary = k;
    let of_nodes = |name: &str| {
        name.starts_with("adjacency.")
            || name.starts_with("order.")
            || name.contains(".links")
            || name.ends_with(".node")
            || name.ends_with(".valid")
            || ["positions", "nodes.graph", "regions.first"].contains(&name)
    };
    map.arrays.retain(|name, _| !of_nodes(name));
    let forget = |o: &mut Origin| match o {
        Origin::Result { key, .. } => *key = None,
        Origin::Column { digest, .. } | Origin::Outside { digest, .. } => *digest = None,
        Origin::Later(_) => {}
    };
    let m = &mut map.metadata;
    m.source.graph = None;
    forget(&mut m.source.hierarchy);
    for step in m.source.view.iter_mut().flatten() {
        if let Step::NodeSet { digest, .. } = step {
            *digest = None;
        }
    }
    for measure in &mut m.measures {
        if let MeasureKind::Sum { digest, .. } = &mut measure.kind {
            *digest = None;
        }
    }
    for layer in m.layers.values_mut() {
        if let Layer::Known(known) = layer {
            forget(&mut known.origin);
        }
    }
    // The last region stands for what is below `k`.
    let other = map.info.regions as u32 - 1;
    map.u8s("regions.kind")[other as usize] = RegionKind::Other.code();
    map.u32s("regions.merged")[other as usize] = 2;
    for t in &mut map.tiles {
        let (regions, nodes) = (t.regions.len() as u32, t.nodes.len() as u32);
        t.nodes.clear();
        t.labels
            .retain(|a| a.entity < regions || a.entity == regions + nodes);
        for a in &mut t.labels {
            a.entity = a.entity.min(regions);
        }
        let used: Vec<String> = t
            .labels
            .iter()
            .map(|a| t.strings[a.text as usize].clone())
            .collect();
        for (i, a) in t.labels.iter_mut().enumerate() {
            a.text = i as u32;
        }
        t.strings = used;
        sort_strings(t);
        for g in t.regions.iter_mut().filter(|g| g.id == other) {
            g.kind = RegionKind::Other;
        }
    }
    map
}
