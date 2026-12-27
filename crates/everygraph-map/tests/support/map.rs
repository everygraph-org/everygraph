// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whole maps: the tiles of a tree ([`Tree::tiles`]) with the arrays of § 5, each computed
//! from the graph by its definition.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::iter::repeat_n;
use std::ops::Add;

use everygraph_core::{ByteSink, Memory, MemorySource};
use everygraph_map::egmap::{
    Amount, EgmapError, Element, Extent, KnownLayer, Layer, LayerType, LayoutKind, Level, Line,
    MapInfo, MapWriter, Measure, MeasureKind, Metadata, Node, Origin, Region, RegionKind, Source,
    Step, Tile, TimeUnit, Values, Window, tile_id,
};
use everygraph_oracle::rng::SplitMix64;

use super::labels::{ends, key};
use super::tree::{ROOT, Tree, is_new};
use super::{Disc, RULE, sort_strings};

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
    /// In a map of a tree, what each tile holds, that is in the file or not.
    pub every_tile: Vec<Tile>,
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
    /// where that is more ([`chunk_of`]), in an order that is not the names', and its tiles
    /// after the first of them.
    pub fn write_into<K: ByteSink>(&self, sink: K, chunk: u32) -> Result<K, EgmapError> {
        let mut w = MapWriter::create(sink, &Memory::unlimited(), self.info)?;
        for (i, (name, data)) in self.arrays.iter().rev().enumerate() {
            if i == 1 {
                w.add_tiles(self.tiles.len(), |t| {
                    Ok::<_, EgmapError>(Some(self.tiles[t].clone()))
                })?;
            }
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
/// edges, which counts pairs alone and draws no node.
pub fn metadata(nodes: u64, edges: u64) -> Metadata {
    Metadata {
        name: "test \"graph\"\n".into(),
        description: "a pyramid of nested discs".into(),
        attribution: "tests/support".into(),
        zoom: RULE,
        undrawn_nodes: nodes,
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
        measures: vec![measure("m1", MeasureKind::Pairs)],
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

/// A measure of a map without a link.
pub fn measure(name: &str, kind: MeasureKind) -> Measure {
    Measure {
        name: name.into(),
        kind,
        between_regions: None,
        between_nodes: None,
    }
}

/// What a place without a main member has.
const NONE: u32 = u32::MAX;

/// A disc that no zoom of a map draws.
pub const TINY: Disc = (0.5, 0.5, 1.0 / (1 << 30) as f32);

/// A map without edges whose regions are `rows`: the parent, the kind and the
/// nodes of each, the root first. The nodes are in map order, and all is too small to be
/// drawn: it has the tile of zoom 0 alone.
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
        tiles: vec![Tile::new(0, 0, 0)],
        arrays: BTreeMap::new(),
        every_tile: Vec::new(),
    };
    let merged = |k| u32::from(matches!(k, RegionKind::Aggregate | RegionKind::Other)) * 3;
    let u32s = |f: &dyn Fn(&(u32, RegionKind, u64)) -> u32| rows.iter().map(f).collect::<Vec<_>>();
    map.set("regions.parent", u32s(&|r| r.0));
    map.set(
        "regions.kind",
        rows.iter().map(|r| r.1.code()).collect::<Vec<_>>(),
    );
    map.set(
        "regions.nodes",
        rows.iter().map(|r| r.2).collect::<Vec<_>>(),
    );
    map.set("regions.merged", u32s(&|r| merged(r.1)));
    map.set("regions.partner", vec![0_u32; rows.len()]);
    let mut discs = vec![TINY; rows.len()];
    discs[0] = ROOT;
    set_discs(&mut map, &discs);
    if nodes > 0 {
        map.set("regions.first", firsts(rows));
        map.set("regions.main", vec![NONE; 3 * rows.len()]);
        let order: Vec<u32> = (0..nodes as u32).collect();
        map.set("order.map", order.clone());
        map.set("order.inverse", order);
        map.set("positions", vec![0.5_f32; 2 * nodes as usize]);
        map.set("adjacency.offsets", vec![0_u64; nodes as usize + 1]);
        map.set("adjacency.targets", Vec::<u32>::new());
        for (rows_of, ids) in [("matrix", "pairs"), ("outer", "regions")] {
            map.set(&format!("{rows_of}.offsets"), vec![0_u64; rows.len() + 1]);
            map.set(&format!("{rows_of}.{ids}"), Vec::<u32>::new());
        }
    }
    count_nothing(&mut map, "m1");
    map
}

pub fn set_discs(map: &mut Map, discs: &[Disc]) {
    let values = discs.iter().flat_map(|d| [d.0, d.1, d.2]);
    map.set("regions.disc", values.collect::<Vec<_>>());
}

/// The arrays of the measure `name` of counts, in an undirected map without a link.
fn count_nothing(map: &mut Map, name: &str) {
    let regions = map.info.regions as usize;
    let rows = map.info.nodes > 0;
    for (array, count) in [("internal", regions), ("external", regions)]
        .into_iter()
        .chain([("matrix", 0), ("outer", 0)].into_iter().filter(|_| rows))
    {
        map.set(&format!("measures.{name}.{array}"), vec![0_u64; count]);
    }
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

/// A root over `children` communities, the first of two nodes in a region each and the others
/// of one. A pair joins the second and the third community, and one the two regions below the
/// first: the matrix has the first of them only when the root has at most 65,535 children.
pub fn crowd(children: usize) -> Map {
    let nodes = children as u64 + 1;
    let mut rows = vec![(0, RegionKind::Root, nodes), (0, RegionKind::Community, 2)];
    rows.extend(repeat_n((0, RegionKind::Community, 1), children - 1));
    rows.extend([(1, RegionKind::Subcommunity, 1); 2]);
    let mut map = bare(&rows);
    let last = rows.len();
    map.info.edges = 2;
    map.metadata.source.edges = 2;
    let one = extent(|v| Data::U64(v.iter().map(|&x| x as u64).collect()), &[1]);
    map.metadata.measures[0].between_regions = one.clone();
    map.metadata.measures[0].between_nodes = one;
    // The two nodes of the first community are the first in map order.
    let ends = map.u64s("adjacency.offsets").iter_mut().zip(0..);
    ends.for_each(|(end, p)| *end = p.min(4));
    map.set("adjacency.targets", vec![1_u32, 0, 3, 2]);
    // A node alone in its region is its main member when it has a link.
    let joined = [
        (2, 2, 3),
        (3, 3, 2),
        (last - 2, 0, last - 1),
        (last - 1, 1, last - 2),
    ];
    let mut external = vec![0_u64; last];
    for (region, place, partner) in joined {
        map.u32s("regions.main")[3 * region] = place;
        map.u32s("regions.partner")[region] = partner as u32;
        external[region] = 1;
    }
    let mut internal = vec![0_u64; last];
    internal[..2].copy_from_slice(&[2, 1]);
    map.set("measures.m1.internal", internal);
    map.set("measures.m1.external", external);
    let ranked = children <= 65_535;
    let mut offsets = vec![1 + u64::from(ranked); last + 1];
    offsets[..2].copy_from_slice(&[0, u64::from(ranked)]);
    let mut pairs = vec![1_u32 << 16 | 2];
    if ranked {
        pairs.insert(0, 2 << 16 | 3);
    }
    map.set("measures.m1.matrix", vec![1_u64; pairs.len()]);
    map.set("matrix.offsets", offsets);
    map.set("matrix.pairs", pairs);
    map
}

/// A map of a community with `side` by `side` nodes, each at the corner of four tiles of zoom
/// `z` that hold no other: with the tile of zoom 0, `4 · side² + 1` tiles. The names have many
/// lengths, so the lengths of the tiles do not compress and a directory of them is large.
pub fn corners(side: u32, z: u8) -> Map {
    let nodes = side * side;
    let kinds = [RegionKind::Root, RegionKind::Community];
    let mut map = bare(&kinds.map(|k| (0, k, nodes.into())));
    let n = 1_u32 << z;
    let place = |i: u32| (n / 2 - side + 2 * i + 1) as f32 / n as f32;
    let places: Vec<[f32; 2]> = (0..nodes)
        .map(|v| [place(v % side), place(v / side)])
        .collect();
    map.set("positions", places.concat());
    map.metadata.undrawn_nodes = 0;
    let disc = (0.5, 0.5, 0.49);
    set_discs(&mut map, &[ROOT, disc]);
    let region = Region {
        id: 1,
        x: disc.0,
        y: disc.1,
        r: disc.2,
        nodes: nodes.into(),
        kind: RegionKind::Community,
        colour: 1,
        depth: 1,
        zmin: 0,
        z_nodes: Some(z),
        z_top: None,
        z_off: None,
    };
    let region = Region {
        z_off: ends(&region, nodes.into()),
        ..region
    };
    map.tiles[0].regions.push(region);
    let mut rng = SplitMix64::new(42);
    for (v, [x, y]) in (0..).zip(places) {
        let name: String = (0..8).map(|_| format!("{:016x}", rng.next_u64())).collect();
        let name = &name[..1 + rng.below(100) as usize];
        for (dx, dy) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let at = |c: f32, d: u32| (c * n as f32) as u32 - d;
            let mut t = Tile::new(z, at(x, dx), at(y, dy));
            t.cover = 1;
            t.regions.push(region);
            t.strings.push(name.into());
            t.nodes.push(Node {
                id: v,
                region: 1,
                x,
                y,
                r: 2.0 / (256.0 * n as f32),
                name: 0,
                degree: 0,
                colour: 1,
                zmin: z,
                z_on: None,
                z_below: None,
            });
            map.tiles.push(t);
        }
    }
    map.tiles.sort_by_key(|t| tile_id(t.z, t.x, t.y));
    map
}

/// A map of one node in a chain of `depth` regions, each the only child of the one above and
/// with 63/64 of its radius: most of them fill the one drawn around them.
pub fn chain(depth: usize) -> Map {
    let disc = |i: usize| (0.5, 0.5, (0..i).fold(0.5_f32, |r, _| r * (63.0 / 64.0)));
    let kind = |i| {
        if i == 0 {
            RegionKind::Root
        } else {
            RegionKind::Super
        }
    };
    let regions: Vec<_> = (0..=depth)
        .map(|i| (i.max(1) - 1, kind(i), disc(i)))
        .collect();
    let node = (0.5, 0.5, disc(depth).2 / 2.0);
    let tree = Tree::of(&regions, &[(depth, node, "alone")]);
    map_of(&tree, &[], Shape::default())
}

/// The kind of map that [`map_of`] builds of a tree and its pairs, and [`pyramid_of`] of a
/// random one.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub seed: u64,
    pub directed: bool,
    /// Regions of a grouping by a column with nulls, not communities; one of them holds
    /// two nodes outside its children.
    pub groups: bool,
    /// Discs inside one another; else at coordinates of their own.
    pub nested: bool,
    /// The measures, by their places in [`measures`], the main one first.
    pub measures: &'static [usize],
    /// The name of a region by its id and its kind, when a user names them.
    pub names: Option<fn(usize, RegionKind) -> String>,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            seed: 0,
            directed: false,
            groups: false,
            nested: true,
            measures: &[1],
            names: None,
        }
    }
}

/// The pyramid of an undirected graph under its communities, with every measure.
pub fn pyramid(seed: u64) -> Map {
    pyramid_of(Shape {
        seed,
        measures: &[0, 1, 2, 3, 4],
        ..Shape::default()
    })
}

/// A pair of the graph: its ends, the rows behind it, and its sum of a column.
#[derive(Clone, Copy, Debug)]
pub struct Pair {
    pub u: usize,
    pub v: usize,
    pub events: i64,
    pub amount: i64,
}

/// The pairs `ends`, each of one row.
pub fn once(ends: &[(usize, usize)]) -> Vec<Pair> {
    let pair = |&(u, v): &(usize, usize)| Pair {
        u,
        v,
        events: 1,
        amount: 1,
    };
    ends.iter().map(pair).collect()
}

/// The map of a random tree ([`Tree::random`]) and of a random graph on its nodes, with
/// hubs, loops and repeated edges.
pub fn pyramid_of(shape: Shape) -> Map {
    let mut rng = SplitMix64::new(shape.seed);
    let tree = Tree::random(&mut rng, shape.groups, shape.nested);
    let n = tree.nodes.len() as u64;
    let mut found: BTreeMap<(usize, usize), Pair> = BTreeMap::new();
    for _ in 0..n * 3 {
        // One end has a low id more often: hubs.
        let below = 1 + rng.below(n);
        let (a, b) = (rng.below(below) as usize, rng.below(n) as usize);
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
    map_of(&tree, &pairs, shape)
}

/// The map of `tree` with `pairs`, each array by its definition.
pub fn map_of(tree: &Tree, pairs: &[Pair], shape: Shape) -> Map {
    let n = tree.nodes.len();
    let regions = 0..tree.regions.len();
    let rows: Vec<(u32, RegionKind, u64)> = tree
        .regions
        .iter()
        .enumerate()
        .map(|(g, r)| (r.parent as u32, r.kind, tree.members(g).len() as u64))
        .collect();
    let mut map = bare(&rows);
    map.info.edges = pairs.len() as u64;
    map.metadata = metadata(n as u64, pairs.len() as u64);
    map.metadata.source.directed = shape.directed;
    if !shape.nested {
        map.metadata.source.layout = LayoutKind::Coordinates;
    }
    let discs: Vec<Disc> = tree.regions.iter().map(|g| g.disc).collect();
    set_discs(&mut map, &discs);
    let merged: Vec<u32> = tree.regions.iter().map(|g| g.merged).collect();
    map.set("regions.merged", merged);
    let order = tree.order();
    let mut inverse = vec![0_u32; n];
    for (p, &v) in order.iter().enumerate() {
        inverse[v] = p as u32;
    }
    let ids: Vec<u32> = order.iter().map(|&v| v as u32).collect();
    let places = order.iter().map(|&v| tree.nodes[v].disc);
    let places: Vec<f32> = places.flat_map(|d| [d.0, d.1]).collect();
    // By map position: the neighbours, each with 1 for a pair that leaves, 2 for one that
    // enters.
    let mut adjacent: Vec<BTreeMap<u32, u8>> = vec![BTreeMap::new(); n];
    let mut loops: Vec<u32> = Vec::new();
    for p in pairs {
        let (u, v) = (inverse[p.u], inverse[p.v]);
        if u == v {
            loops.push(u);
            continue;
        }
        *adjacent[u as usize].entry(v).or_default() |= 1;
        *adjacent[v as usize].entry(u).or_default() |= 2;
    }
    loops.sort_unstable();
    let degree = |v: usize| {
        let p = inverse[v];
        adjacent[p as usize].len() as u64 + 2 * u64::from(loops.contains(&p))
    };
    let degrees: Vec<u64> = (0..n).map(degree).collect();
    let main: Vec<Vec<usize>> = regions
        .clone()
        .map(|g| main_members(tree.regions[g].kind, &tree.members(g), &degrees))
        .collect();
    let given: Option<Vec<String>> = shape.names.map(|name| {
        let named = tree.regions.iter().enumerate();
        named.map(|(g, r)| name(g, r.kind)).collect()
    });
    if n > 0 {
        map.set("order.map", ids);
        map.set("positions", places);
        let mut offsets = vec![0_u64];
        for a in &adjacent {
            offsets.push(offsets[offsets.len() - 1] + a.len() as u64);
        }
        map.set("adjacency.offsets", offsets);
        let (targets, ways): (Vec<u32>, Vec<u8>) = adjacent.iter().flatten().unzip();
        map.set("adjacency.targets", targets);
        if shape.directed {
            map.set("adjacency.dir", ways);
        }
        if !loops.is_empty() {
            map.set("adjacency.loops", loops);
        }
        let place = |g: usize, k: usize| main[g].get(k).map_or(NONE, |&v| inverse[v]);
        let places = regions.clone().flat_map(|g| (0..3).map(move |k| (g, k)));
        map.set(
            "regions.main",
            places.map(|(g, k)| place(g, k)).collect::<Vec<_>>(),
        );
        map.set("order.inverse", inverse);
        add_measures(&mut map, tree, pairs, &adjacent, &order, shape.measures);
    } else if shape.directed {
        map.arrays.remove("measures.m1.external");
        for way in ["out", "in"] {
            map.set(
                &format!("measures.m1.{way}"),
                vec![0_u64; tree.regions.len()],
            );
        }
    }
    if let Some(names) = &given {
        set_names(&mut map, names);
    }
    if shape.groups {
        map.metadata.source.hierarchy = Origin::Column {
            name: "city".into(),
            digest: Some([0x33; 32]),
        };
    }
    map.every_tile = tree.tiles(&degrees, given.as_deref(), &main, shape.nested);
    let new = map.every_tile.iter().filter(|t| is_new(t));
    map.tiles = new.cloned().collect();
    let mut drawn: Vec<u32> = Vec::new();
    drawn.extend(map.tiles.iter().flat_map(|t| &t.nodes).map(|v| v.id));
    drawn.sort_unstable();
    drawn.dedup();
    map.metadata.undrawn_nodes = (n - drawn.len()) as u64;
    map
}

/// The main members of a region (§ 5.3).
fn main_members(kind: RegionKind, members: &[usize], degrees: &[u64]) -> Vec<usize> {
    if matches!(
        kind,
        RegionKind::Aggregate | RegionKind::Other | RegionKind::Ungrouped
    ) {
        return Vec::new();
    }
    let n = members.len() as u64;
    let sum: u64 = members.iter().map(|&v| degrees[v]).sum();
    let stands_out = |d: u64| {
        if d * n < sum {
            return false;
        }
        let mean = sum as f64 / n as f64;
        let (mut u, mut t, mut i) = (1.0_f64, 1.0_f64, d + 1);
        loop {
            t = (t * mean) / i as f64;
            if u + t == u {
                break;
            }
            u += t;
            i += 1;
        }
        let w = (n - 1) as f64 * u;
        let (mut l, mut t) = (0.0_f64, 1.0_f64);
        for i in (1..=d).rev() {
            t = (t * i as f64) / mean;
            if l + t == l {
                return false;
            }
            l += t;
            if l > w {
                return true;
            }
        }
        false
    };
    let mut first = members.to_vec();
    first.sort_by_key(|&v| (Reverse(degrees[v]), v));
    let most = first.first().map_or(0, |&v| degrees[v]);
    first
        .into_iter()
        .take_while(|&v| 10 * degrees[v] >= most && stands_out(degrees[v]))
        .take(3)
        .collect()
}

/// The rows of the regions that pairs join, and the measures (§ 5.3). Every amount is the
/// sum over the pairs that its definition names.
fn add_measures(
    map: &mut Map,
    tree: &Tree,
    pairs: &[Pair],
    adjacent: &[BTreeMap<u32, u8>],
    order: &[usize],
    which: &[usize],
) {
    let directed = map.metadata.source.directed;
    let regions = tree.regions.len();
    let way = |a, b, p: &Pair| tree.holds(a, p.u) && tree.holds(b, p.v);
    let joins = |a, b| pairs.iter().any(|p| way(a, b, p) || way(b, a, p));
    // The entries of the rows: each two siblings, with their ranks, by their parent; and
    // each region with the siblings of the regions around it.
    let mut matrix: Vec<(usize, u32, (usize, usize))> = Vec::new();
    let mut outer: Vec<(usize, usize)> = Vec::new();
    for g in 0..regions {
        let kids = tree.children(g);
        for (i, &a) in kids.iter().enumerate() {
            for (j, &b) in kids.iter().enumerate().skip(i + 1) {
                if joins(a, b) {
                    matrix.push((g, (i as u32 + 1) << 16 | (j as u32 + 1), (a, b)));
                }
            }
        }
        for a in tree.around(g) {
            let siblings = tree.children(tree.regions[a].parent);
            let others = siblings.into_iter().filter(|&s| s != a && joins(g, s));
            outer.extend(others.map(|s| (g, s)));
        }
    }
    outer.sort_unstable();
    let starts = |rows: &mut dyn Iterator<Item = usize>| {
        let rows: Vec<usize> = rows.collect();
        let start = |g| rows.partition_point(|&q| q < g) as u64;
        (0..=regions).map(start).collect::<Vec<_>>()
    };
    map.set("matrix.offsets", starts(&mut matrix.iter().map(|e| e.0)));
    let ranks: Vec<u32> = matrix.iter().map(|e| e.1).collect();
    map.set("matrix.pairs", ranks);
    map.set("outer.offsets", starts(&mut outer.iter().map(|e| e.0)));
    let others: Vec<u32> = outer.iter().map(|e| e.1 as u32).collect();
    map.set("outer.regions", others);
    let siblings: Vec<(usize, usize)> = matrix.iter().map(|e| e.2).collect();
    let links = adjacent.iter().enumerate();
    let links: Vec<(usize, usize)> = links
        .flat_map(|(p, a)| a.keys().map(move |&q| (order[p], order[q as usize])))
        .collect();
    let kinds = measures();
    map.arrays.retain(|name, _| !name.starts_with("measures."));
    map.metadata.measures.clear();
    for (i, (kind, amount, data)) in which.iter().map(|&k| &kinds[k]).enumerate() {
        let name = format!("m{}", i + 1);
        let sum = |keep: &dyn Fn(&Pair) -> bool| {
            pairs.iter().filter(|p| keep(p)).map(amount).sum::<i64>()
        };
        // Of each region; of the pairs from one of two regions, or two nodes, to the other,
        // or from the other to it, or both.
        let each = |keep: &dyn Fn(bool, bool) -> bool| {
            let of = |g| sum(&|p| keep(tree.holds(g, p.u), tree.holds(g, p.v)));
            data((0..regions).map(of).collect())
        };
        let between = |rows: &[(usize, usize)], out: bool, back: bool| -> Vec<i64> {
            let of = |&(a, b): &(usize, usize)| {
                sum(&|p| (out && way(a, b, p)) || (back && way(b, a, p)))
            };
            rows.iter().map(of).collect()
        };
        let along = |out: bool, back: bool| -> Vec<i64> {
            let of = |&(a, b): &(usize, usize)| {
                sum(&|p| (out && (p.u, p.v) == (a, b)) || (back && (p.v, p.u) == (a, b)))
            };
            links.iter().map(of).collect()
        };
        let linked = i == 0 && *kind != MeasureKind::Pairs;
        let mut arrays = vec![("internal", each(&|u, v| u && v))];
        if directed {
            arrays.push(("out", each(&|u, v| u && !v)));
            arrays.push(("in", each(&|u, v| !u && v)));
            arrays.push(("matrix.out", data(between(&siblings, true, false))));
            arrays.push(("matrix.in", data(between(&siblings, false, true))));
            arrays.push(("outer.out", data(between(&outer, true, false))));
            arrays.push(("outer.in", data(between(&outer, false, true))));
            if linked {
                arrays.push(("links.out", data(along(true, false))));
                arrays.push(("links.in", data(along(false, true))));
            }
        } else {
            arrays.push(("external", each(&|u, v| u != v)));
            arrays.push(("matrix", data(between(&siblings, true, true))));
            arrays.push(("outer", data(between(&outer, true, true))));
            if linked {
                arrays.push(("links", data(along(true, true))));
            }
        }
        for (array, values) in arrays {
            map.set(&format!("measures.{name}.{array}"), values);
        }
        let rows = [between(&siblings, true, true), between(&outer, true, true)].concat();
        map.metadata.measures.push(Measure {
            between_regions: extent(*data, &rows),
            between_nodes: extent(*data, &along(true, true)),
            ..measure(&name, kind.clone())
        });
        if i == 0 {
            let partner = (0..regions).map(|g| {
                let parent = tree.regions[g].parent;
                let mates = tree.children(parent).into_iter();
                mates
                    .filter(|&s| g != 0 && s != g && joins(g, s))
                    .max_by_key(|&s| (between(&[(g, s)], true, true)[0], Reverse(s)))
                    .unwrap_or(0) as u32
            });
            let partner: Vec<u32> = partner.collect();
            map.set("regions.partner", partner);
        }
    }
}

pub type Amounts = (MeasureKind, fn(&Pair) -> i64, fn(Vec<i64>) -> Data);

/// One measure of each kind and each type (§ 5.3).
pub fn measures() -> Vec<Amounts> {
    let sum = |column: &str, amount| MeasureKind::Sum {
        column: column.into(),
        digest: Some([0x5C; 32]),
        amount,
    };
    let count = |v: Vec<i64>| Data::U64(v.iter().map(|&x| x as u64).collect());
    vec![
        (
            sum("value", Amount::Decimal256(18)),
            |p| p.amount,
            |v| Data::I256(v.iter().map(|&x| far(x)).collect()),
        ),
        (MeasureKind::Pairs, |_| 1, count),
        (MeasureKind::Events, |p| p.events, count),
        (
            sum("fee", Amount::Decimal128(-2)),
            |p| p.amount / 3 + p.events,
            |v| Data::I128(v.iter().map(|&x| i128::from(x) * 10_i128.pow(20)).collect()),
        ),
        (
            sum("weight", Amount::Float64),
            |p| p.amount / 1024,
            |v| Data::F64(v.iter().map(|&x| x as f64 / 4.0).collect()),
        ),
    ]
}

/// The least and the largest of `amounts` as the metadata has them.
fn extent(data: fn(Vec<i64>) -> Data, amounts: &[i64]) -> Option<Box<Extent>> {
    let ends = vec![*amounts.iter().min()?, *amounts.iter().max()?];
    Some(Box::new(match data(ends) {
        Data::F64(v) => Extent::Rounded {
            least: v[0],
            most: v[1],
        },
        ends => {
            let bytes = ends.bytes();
            let (least, most) = bytes.split_at(bytes.len() / 2);
            let long = |v: &[u8]| {
                let mut out = [if v[v.len() - 1] & 0x80 != 0 { 0xFF } else { 0 }; 32];
                out[..v.len()].copy_from_slice(v);
                out
            };
            Extent::Exact {
                least: long(least),
                most: long(most),
            }
        }
    }))
}

/// The names of the groups of a column of text with nulls; the other regions have none.
pub fn city(g: usize, kind: RegionKind) -> String {
    match kind {
        RegionKind::Group if g % 5 == 0 => "x".repeat(1021) + "…",
        RegionKind::Group => ["Zürich", "Oslo", "名前", ""][g % 4].into(),
        _ => String::new(),
    }
}

pub fn set_names(map: &mut Map, names: &[String]) {
    let mut offsets = vec![0_u64];
    for n in names {
        offsets.push(offsets[offsets.len() - 1] + n.len() as u64);
    }
    map.set("regions.name.offsets", offsets);
    map.set("regions.name.bytes", names.concat().into_bytes());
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

/// The lines of each region, each with its first quarter, from the tiles that have the most.
pub fn lines_of(tiles: &[Tile]) -> BTreeMap<u32, Vec<(String, u8)>> {
    let mut lines: BTreeMap<u32, Vec<(String, u8)>> = BTreeMap::new();
    for t in tiles {
        for of in t.lines.chunk_by(|a, b| a.region == b.region) {
            let on = lines
                .entry(t.regions[of[0].region as usize].id)
                .or_default();
            if on.len() < of.len() {
                let text = |l: &Line| (t.strings[l.text as usize].clone(), l.z_on);
                *on = of.iter().map(text).collect();
            }
        }
    }
    lines
}

/// Puts into each tile those of `lines` that it holds, by its regions as they are now.
pub fn put_lines(tiles: &mut [Tile], lines: &BTreeMap<u32, Vec<(String, u8)>>) {
    for t in tiles {
        t.lines.clear();
        for (row, g) in (0..).zip(&t.regions) {
            let on = lines.get(&g.id).into_iter().flatten();
            let on = on.filter(|(_, z_on)| *z_on <= 4 * t.z + 1);
            let off = g.z_off.is_some_and(|off| off + 2 <= 4 * t.z);
            for (text, z_on) in on.filter(|_| !off) {
                t.strings.push(text.clone());
                t.lines.push(Line {
                    region: row,
                    text: t.strings.len() as u32 - 1,
                    z_on: *z_on,
                });
            }
        }
        sort_strings(t);
    }
}

/// The summary of `map` under `k` nodes: no node or link, no name of a node, and no
/// fingerprint (§ 7).
pub fn summary(mut map: Map, k: u32) -> Map {
    map.info.summary = k;
    let of_nodes = |name: &str| {
        name.starts_with("adjacency.")
            || name.starts_with("order.")
            || name.contains(".links")
            || name.ends_with(".node")
            || name.ends_with(".valid")
            || ["positions", "nodes.graph", "regions.first", "regions.main"].contains(&name)
    };
    map.arrays.retain(|name, _| !of_nodes(name));
    let forget = |o: &mut Origin| match o {
        Origin::Result { key, .. } => *key = None,
        Origin::Column { digest, .. } | Origin::Outside { digest, .. } => *digest = None,
        Origin::Later(_) => {}
    };
    let m = &mut map.metadata;
    m.undrawn_nodes = map.info.nodes;
    m.source.graph = None;
    forget(&mut m.source.hierarchy);
    for step in m.source.view.iter_mut().flatten() {
        if let Step::NodeSet { digest, .. } = step {
            *digest = None;
        }
    }
    for measure in &mut m.measures {
        measure.between_nodes = None;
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
    let other = map.info.regions as usize - 1;
    map.u8s("regions.kind")[other] = RegionKind::Other.code();
    map.u32s("regions.merged")[other] = 3;
    let parents = map.u32s("regions.parent").clone();
    let named = map.arrays.contains_key("regions.name.bytes");
    // Without the nodes, the label of a region lasts as long as there is room for it.
    let mut lines = lines_of(&map.tiles);
    if !named {
        // One line, the key, in the place of the names of the main members.
        for (&g, on) in &mut lines {
            let first = parents
                .iter()
                .skip(1)
                .position(|&p| p == parents[g as usize]);
            let kind = RegionKind::from(map.u8s("regions.kind")[g as usize]);
            on.truncate(1);
            on[0].0 = key(kind, g - first.unwrap() as u32, 3);
        }
    }
    for t in &mut map.tiles {
        t.nodes.clear();
        for g in &mut t.regions {
            g.z_nodes = None;
            if g.id as usize == other {
                (g.kind, g.colour) = (RegionKind::Other, 5);
            }
            g.z_off = ends(g, map.info.nodes);
        }
    }
    put_lines(&mut map.tiles, &lines);
    map.tiles.retain(is_new);
    let deepest = map.tiles.iter().map(|t| t.z).max().unwrap();
    for g in map.tiles.iter_mut().flat_map(|t| &mut t.regions) {
        g.z_top = g.z_top.filter(|&q| q <= 4 * (deepest + 4));
    }
    map.every_tile.clear();
    map
}
