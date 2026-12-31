// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph file with its map tree, its layout and its measures, all stored, as the builder of a
//! map reads them: for the tests of the builder, and for those of what it holds.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use everygraph_community::map::measure::{self, Counted, Measure};
use everygraph_community::map::summary::{self, By, Kept, Summary};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{Options, leiden};
use everygraph_core::{Budget, ByteSource, InsufficientBudget, Memory, MemoryError, MemorySource};
use everygraph_format::adjacency::{AdjacencyIndex, ListWriter, encode_events};
use everygraph_format::columns::{
    self, CodeWidth, ColumnSpec, ColumnType, ColumnWriter, Dictionary, write_column,
};
use everygraph_format::container::{Container, Kind, Provenance, ResultKey, Writer};
use everygraph_format::identity;
use everygraph_kernels::edge_map::Settings;
use everygraph_map::builder::{BuildError, LeftOut, Plan, Request, build};
use everygraph_map::egmap::{EgmapError, MapReader, MeasureKind, RegionKind, Tile};
use everygraph_map::layout::{self, StoredLayout};
use everygraph_oracle::rng::SplitMix64;

use crate::graphs::{Plain, about};
use crate::support::map::{Data, Map, Pair, Shape, map_of, measures};
use crate::support::tree::{self, Dot, Group, Tree};
use crate::support::{Disc, Mem, open, read_array};

/// A graph: its nodes, and its pairs, each once and in increasing order.
pub struct Graph {
    pub n: u32,
    directed: bool,
    pub pairs: Vec<Pair>,
    /// Whether the build added up the repeated pairs: their number is a column then.
    summed: bool,
}

impl Graph {
    /// That of `rows`, which may repeat a pair.
    pub fn new(n: u32, directed: bool, rows: &[(u32, u32, i64)]) -> Self {
        let mut pairs: BTreeMap<(usize, usize), Pair> = BTreeMap::new();
        for &(u, v, amount) in rows {
            let (u, v) = if directed {
                (u, v)
            } else {
                (u.min(v), u.max(v))
            };
            let (u, v) = (u as usize, v as usize);
            let new = Pair {
                u,
                v,
                events: 0,
                amount: 0,
            };
            let pair = pairs.entry((u, v)).or_insert(new);
            pair.events += 1;
            pair.amount += amount;
        }
        Self {
            n,
            directed,
            pairs: pairs.into_values().collect(),
            summed: false,
        }
    }

    /// The same, whose build added up the repeated pairs.
    pub fn summed(self) -> Self {
        Self {
            summed: true,
            ..self
        }
    }

    /// The pairs of the undirected projection.
    fn projection(&self) -> Plain {
        let pairs: Vec<_> = self
            .pairs
            .iter()
            .map(|p| (p.u as u32, p.v as u32))
            .collect();
        Plain::from_pairs(self.n, &pairs)
    }

    /// The graph's file, with a column for each measure of [`measures`] that adds one up.
    fn file(&self) -> Writer<Mem> {
        let mut lists: BTreeMap<(usize, usize), Pair> = BTreeMap::new();
        for p in &self.pairs {
            lists.insert((p.u, p.v), *p);
            if !self.directed {
                lists.insert((p.v, p.u), *p);
            }
        }
        let mut index = ListWriter::new(&Memory::unlimited(), 0).unwrap();
        let mut data = Vec::new();
        for u in 0..self.n {
            let row = lists.range((u as usize, 0)..(u as usize + 1, 0));
            let row: Vec<_> = row.map(|(&(_, v), _)| v as u32).collect();
            index.push(row, &mut data).unwrap();
        }
        let events: u64 = lists.values().map(|p| p.events as u64).sum();
        let repeated = !self.summed && events > lists.len() as u64;
        let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
        let mut section = |name: &str, kind, bytes: &[u8]| {
            let name = format!("adjacency.out.{name}");
            w.add_section(&name, kind, bytes, None).unwrap();
        };
        let index = index.finish(repeated, &mut data).unwrap();
        section("index", Kind::ADJACENCY_INDEX, index.as_bytes());
        section("data", Kind::ADJACENCY_DATA, &data);
        if repeated {
            let of = lists.values().map(|p| p.events as u64);
            let e = encode_events(lists.len() as u64, events, of).unwrap();
            section("events", Kind::ADJACENCY_EVENTS, &e);
        }
        for (kind, amount, data) in measures() {
            let (name, ty) = match (&kind, data(Vec::new())) {
                (MeasureKind::Sum { column, .. }, data) => {
                    let ty = match data {
                        Data::I256(_) => ColumnType::Decimal256 {
                            precision: 76,
                            scale: 18,
                        },
                        Data::I128(_) => ColumnType::Decimal128 {
                            precision: 38,
                            scale: -2,
                        },
                        _ => ColumnType::Float64,
                    };
                    (column.clone(), ty)
                }
                _ => continue,
            };
            let values = data(lists.values().map(amount).collect());
            let spec = ColumnSpec::new(&name, ty, lists.len() as u64);
            let values = match &values {
                Data::I256(v) => columns::Values::Bytes(v.as_flattened()),
                Data::I128(v) => (&v[..]).into(),
                Data::F64(v) => (&v[..]).into(),
                other => panic!("{other:?}"),
            };
            write_column(&mut w, "adjacency.out.pair", &spec, values, None).unwrap();
        }
        if self.summed {
            let values: Vec<_> = lists.values().map(|p| p.events as u64).collect();
            let spec = ColumnSpec::new("edges", ColumnType::UInt64, values.len() as u64);
            let values = columns::Values::U64(&values);
            write_column(&mut w, "adjacency.out.pair", &spec, values, None).unwrap();
        }
        let duplicates = if self.summed { "sum" } else { "events" };
        let stored: i64 = self.pairs.iter().map(|p| p.events).sum();
        let record = Provenance {
            engine: "everygraph test".into(),
            operation: "ingest".into(),
            parameters: [
                ("directed", self.directed.to_string()),
                ("self_loops", "keep".into()),
                ("duplicates", duplicates.into()),
                ("counts.edges", stored.to_string()),
            ]
            .map(|(k, v)| (k.to_owned(), v))
            .into(),
            ..Provenance::default()
        };
        let memory = Memory::unlimited();
        identity::seal(&mut w, "provenance/ingest", record, self.directed, &memory).unwrap();
        w.commit().unwrap();
        w
    }
}

/// A layout, as a file has it.
pub struct Laid {
    /// The disc of each region in its parent's.
    pub discs: Vec<[f32; 3]>,
    /// The radius of the nodes of each leaf in its disc, 0 for the other regions.
    pub radius: Vec<f32>,
    /// The place of each node in its leaf's.
    pub places: Vec<[f32; 2]>,
}

impl Laid {
    /// What each region holds in a spiral, of one radius, which takes no room: the parent of each
    /// region, and the leaf that holds each node.
    fn spirals(parents: &[u32], homes: &[u32]) -> Self {
        let all = || parents[1..].iter().chain(homes);
        let mut holds = vec![0_u32; parents.len()];
        all().for_each(|&g| holds[g as usize] += 1);
        let step = |g: usize| 0.8 / f64::from(holds[g].max(1)).sqrt();
        let mut next = vec![0_u32; parents.len()];
        let places = all().map(|&g| {
            let i = &mut next[g as usize];
            // A turn of the golden angle for each, whose nearest is a step away.
            let (sin, cos) = (f64::from(*i) * 2.399_963_229_728_653).sin_cos();
            let far = step(g as usize) * f64::from(*i).sqrt();
            *i += 1;
            [(far * cos) as f32, (far * sin) as f32]
        });
        let mut places: Vec<[f32; 2]> = places.collect();
        let radius = |g: usize| 0.4 * step(g) as f32;
        let of_nodes = places.split_off(parents.len() - 1);
        let regions = parents[1..].iter().zip(places);
        let regions = regions.map(|(&p, [x, y])| [x, y, radius(p as usize)]);
        let mut leaves = vec![0.0; parents.len()];
        homes
            .iter()
            .for_each(|&g| leaves[g as usize] = radius(g as usize));
        Self {
            discs: [[0.0, 0.0, 1.0]].into_iter().chain(regions).collect(),
            radius: leaves,
            places: of_nodes,
        }
    }

    fn store(self, w: &mut Writer<Mem>, key: &ResultKey) {
        let head = [self.discs.len() as u64, self.places.len() as u64];
        w.add_result(key, &about(), &head).unwrap();
        for (part, values) in [
            ("discs", self.discs.concat()),
            ("radius", self.radius),
            ("places", self.places.concat()),
        ] {
            w.add_result_part(key, part, values).unwrap();
        }
    }
}

/// The weight that a request says its grouping has, by its place in [`measures`]: a column of
/// which most maps have no measure.
pub const WEIGHT: usize = 3;

/// The file of a graph with its map tree, the layout and every measure of [`measures`].
pub struct Mapped {
    pub graph: Graph,
    pub bytes: Vec<u8>,
    tree: ResultKey,
    pub counted: Vec<Counted>,
}

impl Mapped {
    pub fn new(graph: Graph, partition: Option<Vec<u32>>, o: &MapOptions) -> Self {
        Self::laid(graph, partition, o, false)
    }

    /// The same with what each region holds in a spiral. The layout of the crate has room for the
    /// pairs of what one region holds as a square.
    pub fn in_spirals(graph: Graph, partition: Option<Vec<u32>>, o: &MapOptions) -> Self {
        Self::laid(graph, partition, o, true)
    }

    fn laid(graph: Graph, partition: Option<Vec<u32>>, o: &MapOptions, spirals: bool) -> Self {
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let lists = graph.projection();
        let partition = partition.unwrap_or_else(|| {
            let found = leiden(&lists.csr(), &memory, settings, &Options::default()).unwrap();
            found.membership.iter().copied().collect()
        });
        let made = map::build(&lists.csr(), &memory, settings, &partition, o).unwrap();
        let mut w = graph.file();
        let id = w.graph_identity().unwrap();
        let tree = map::key(id, o).unwrap();
        map::store(
            &mut w,
            &tree,
            &about(),
            &lists.csr(),
            &memory,
            settings,
            &made,
        )
        .unwrap();
        w.commit().unwrap();
        let bytes = w.sink().as_slice().unwrap().to_vec();
        let held = MemorySource::new(&bytes[..]);
        let file = Container::open(&held).unwrap();
        let stored = StoredMap::find(&file, &tree).unwrap().unwrap();
        let counted: Vec<Counted> = measures()
            .into_iter()
            .map(|(kind, ..)| match kind {
                MeasureKind::Pairs => Counted::Pairs,
                MeasureKind::Sum { column, .. } => Counted::Sum(column),
                _ => Counted::Events,
            })
            .collect();
        for of in &counted {
            let key = measure::key(id, &tree, of).unwrap();
            let made = measure::measure(&file, &stored, of, &memory, settings).unwrap();
            measure::store(&mut w, &key, &about(), &made).unwrap();
        }
        w.commit().unwrap();
        let bytes = w.sink().as_slice().unwrap().to_vec();
        let held = MemorySource::new(&bytes[..]);
        let file = Container::open(&held).unwrap();
        let stored = StoredMap::find(&file, &tree).unwrap().unwrap();
        let key = layout::key(id, &tree).unwrap();
        if spirals {
            let [parents, homes] = [stored.parents(&memory), stored.membership(&memory)]
                .map(|ids| ids.unwrap().iter().copied().collect::<Vec<u32>>());
            Laid::spirals(&parents, &homes).store(&mut w, &key);
        } else {
            let plan = layout::Plan::new(&stored, &memory, 1, 0, 1 << 12).unwrap();
            let laid =
                layout::build(&stored, &lists.csr(), false, &memory, settings, &plan).unwrap();
            layout::store(&mut w, &key, &about(), &stored, &laid).unwrap();
        }
        w.commit().unwrap();
        Self {
            graph,
            bytes: w.into_sink().into_inner(),
            tree,
            counted,
        }
    }

    /// The same with the layout that `change` makes of its own, from the parent of each region.
    pub fn relaid(mut self, change: impl FnOnce(&mut Laid, &[u32])) -> Self {
        let held = MemorySource::new(&self.bytes[..]);
        let file = Container::open(&held).unwrap();
        let (tree, memory) = (&self.tree, Memory::unlimited());
        let parents = StoredMap::find(&file, tree).unwrap().unwrap();
        let parents = parents.parents(&memory).unwrap();
        let key = layout::key(tree.graph(), tree).unwrap();
        let stored = StoredLayout::find(&file, &key).unwrap().unwrap();
        let mut laid = Laid {
            discs: stored.discs(&memory).unwrap().iter().copied().collect(),
            radius: stored.radius(&memory).unwrap().iter().copied().collect(),
            places: stored.places(&memory).unwrap().iter().copied().collect(),
        };
        change(&mut laid, &parents.iter().copied().collect::<Vec<_>>());
        let mut w = Writer::update(MemorySource::new(self.bytes.clone())).unwrap();
        laid.store(&mut w, &key);
        w.commit().unwrap();
        self.bytes = w.into_sink().into_inner();
        self
    }

    /// The same whose file has more; each column has its digest.
    pub fn with(mut self, add: impl FnOnce(&mut Writer<Mem>)) -> Self {
        let mut w = Writer::update(MemorySource::new(self.bytes)).unwrap();
        add(&mut w);
        let record = Provenance {
            engine: "everygraph test".into(),
            operation: "columns".into(),
            ..Provenance::default()
        };
        let name = format!("provenance/{}", w.entries().count());
        let memory = Memory::unlimited();
        identity::seal(&mut w, &name, record, self.graph.directed, &memory).unwrap();
        w.commit().unwrap();
        self.bytes = w.into_sink().into_inner();
        self
    }

    /// The same whose file has the `k` most common values of the node column `column` in each
    /// region.
    pub fn summed_up(self, column: &str, k: u32) -> Self {
        self.summed_up_as(column, k, |_| ())
    }

    /// The same, as `change` leaves it.
    pub fn summed_up_as(self, column: &str, k: u32, change: impl Fn(&mut Summary)) -> Self {
        let kept = by(column, k);
        let bytes = self.bytes.clone();
        let source = MemorySource::new(&bytes[..]);
        let file = Container::open(&source).unwrap();
        let tree = StoredMap::find(&file, &self.tree).unwrap().unwrap();
        let mut made = summary::summarize(&file, &tree, &kept, &Memory::unlimited()).unwrap();
        change(&mut made);
        let key = summary::key(self.tree.graph(), &self.tree, &kept).unwrap();
        self.with(|w| summary::store(w, &key, &about(), &made).unwrap())
    }

    /// The same whose file has the measure `of` as `change` leaves it.
    pub fn remeasured(mut self, of: &Counted, change: impl FnOnce(&mut Measure)) -> Self {
        let source = MemorySource::new(&self.bytes[..]);
        let file = Container::open(&source).unwrap();
        let tree = StoredMap::find(&file, &self.tree).unwrap().unwrap();
        let memory = Memory::unlimited();
        let mut made = measure::measure(&file, &tree, of, &memory, Settings::default()).unwrap();
        change(&mut made);
        let key = measure::key(self.tree.graph(), &self.tree, of).unwrap();
        let mut w = Writer::update(MemorySource::new(self.bytes.clone())).unwrap();
        measure::store(&mut w, &key, &about(), &made).unwrap();
        w.commit().unwrap();
        self.bytes = w.into_sink().into_inner();
        self
    }

    /// The same whose file has not the measure `of`.
    pub fn without(mut self, of: &Counted) -> Self {
        let key = measure::key(self.tree.graph(), &self.tree, of).unwrap();
        let name = key.section_name().unwrap();
        let mut w = Writer::update(MemorySource::new(self.bytes)).unwrap();
        w.remove(&name).unwrap();
        w.commit().unwrap();
        self.bytes = w.into_sink().into_inner();
        self
    }

    /// Calls `f` with the request for its map with the measures `which`, by their places in
    /// [`measures`].
    pub fn asked<R>(
        &self,
        which: &[usize],
        f: impl FnOnce(&Request<'_, &MemorySource<&[u8]>>) -> R,
    ) -> R {
        self.asked_of(&MemorySource::new(&self.bytes[..]), which, f)
    }

    /// As [`asked`](Self::asked), with the graph file `source`.
    pub fn asked_of<S: ByteSource, R>(
        &self,
        source: &S,
        which: &[usize],
        f: impl FnOnce(&Request<'_, &S>) -> R,
    ) -> R {
        let counted: Vec<Counted> = which.iter().map(|&k| self.counted[k].clone()).collect();
        let file = Container::open(source).unwrap();
        let index = file.section("adjacency.out.index").unwrap();
        let mut bytes = vec![0; index.len() as usize];
        index.read_at(0, &mut bytes).unwrap();
        let lists = AdjacencyIndex::parse(&bytes).unwrap();
        f(&Request {
            file: &file,
            lists: &lists,
            tree: &self.tree,
            counted: &counted,
            weight: &self.counted[WEIGHT],
            layers: &[],
            label: None,
            stored: true,
            names: &|v, out| {
                out.push_str(&name(v as usize));
                Ok(())
            },
            types: &[],
            search: true,
            name: "a graph",
            description: "its map",
            attribution: "a test",
            engine: "everygraph test",
            seed: 7,
            stop: &|| false,
        })
    }

    /// Its map with the measures `which`, with all in memory.
    pub fn map(&self, which: &[usize], memory: &Memory) -> (Vec<u8>, Vec<LeftOut>) {
        self.map_by(&self.counted[WEIGHT], which, memory)
    }

    /// The same where the grouping used `weight`.
    pub fn map_by(
        &self,
        weight: &Counted,
        which: &[usize],
        memory: &Memory,
    ) -> (Vec<u8>, Vec<LeftOut>) {
        self.asked(which, |request| {
            let request = &Request { weight, ..*request };
            let plan = Plan::new(request, memory, 1).unwrap();
            let mut sink = Mem::new(Vec::new());
            let left = build(request, memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
            (sink.into_inner(), left)
        })
    }

    /// The map that the specification gives for the discs that `file` has, with the measures
    /// `which`; the discs are checked against the layout.
    pub fn expected(&self, file: &[u8], which: &'static [usize]) -> Map {
        let held = MemorySource::new(&self.bytes[..]);
        let graph = Container::open(&held).unwrap();
        let memory = Memory::unlimited();
        let stored = StoredMap::find(&graph, &self.tree).unwrap().unwrap();
        let key = layout::key(self.tree.graph(), &self.tree).unwrap();
        let laid = StoredLayout::find(&graph, &key).unwrap().unwrap();
        let (parents, kinds) = (
            stored.parents(&memory).unwrap(),
            stored.kinds(&memory).unwrap(),
        );
        let (own, radius) = (laid.discs(&memory).unwrap(), laid.radius(&memory).unwrap());
        let homes = stored.membership(&memory).unwrap();
        let places = laid.places(&memory).unwrap();
        let reader = open(file.to_vec()).unwrap();
        let floats = |name: &str| -> Vec<f32> {
            let bytes = read_array(&reader, name);
            bytes
                .as_chunks()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect()
        };
        let discs = floats("regions.disc");
        // The place that a disc of the layout has in the map, exactly.
        let mut exact: Vec<[f64; 3]> = vec![[0.5; 3]];
        let within = |outer: [f64; 3], [x, y, r]: [f64; 3]| {
            [
                outer[0] + outer[2] * x,
                outer[1] + outer[2] * y,
                outer[2] * r,
            ]
        };
        let near = |found: Disc, exact: [f64; 3]| {
            let found = [found.0, found.1, found.2].map(f64::from);
            let off = found.iter().zip(exact).map(|(a, b)| (a - b).abs());
            assert!(off.fold(0.0, f64::max) < 4e-7, "{found:?} {exact:?}");
        };
        // A bit more than the rounding of a centre moves it by. The radius loses no more, but for
        // what it is rounded by; 0 is left where that is all (§ 3.5).
        let moved = 1.415 / f64::from(1 << 25);
        let loses = |found: f32, around: f32, own: f32| {
            let exact = f64::from(around) * f64::from(own);
            let (lost, most) = (exact - f64::from(found), moved + exact / f64::from(1 << 22));
            assert!(0.0 <= lost && lost <= most, "{found} of {exact}");
        };
        let no_room = f32::from_bits(1);
        let mut regions: Vec<Group> = Vec::new();
        for g in 0..stored.regions() as usize {
            let disc = (discs[3 * g], discs[3 * g + 1], discs[3 * g + 2]);
            let parent = parents[g] as usize;
            if g > 0 {
                let around: Disc = regions[parent].disc;
                if disc.2 == no_room {
                    loses(0.0, around.2, own[g][2]);
                    assert_eq!((disc.0, disc.1), (around.0, around.1), "region {g}");
                    exact.push([disc.0, disc.1, disc.2].map(f64::from));
                } else {
                    loses(disc.2, around.2, own[g][2]);
                    exact.push(within(exact[parent], own[g].map(f64::from)));
                    near(disc, exact[g]);
                }
            }
            let kind = match kinds[g] {
                map::Kind::Root => RegionKind::Root,
                map::Kind::Super => RegionKind::Super,
                map::Kind::Community => RegionKind::Community,
                map::Kind::Subcommunity => RegionKind::Subcommunity,
                map::Kind::Aggregate => RegionKind::Aggregate,
            };
            regions.push(Group {
                merged: 0,
                ..Group::new(parent, kind, disc)
            });
        }
        for g in (1..regions.len()).rev() {
            let of = if regions[g].merged > 0 {
                regions[g].merged
            } else {
                1
            };
            let parent = regions[g].parent;
            if regions[parent].kind == RegionKind::Aggregate {
                regions[parent].merged += of;
            }
        }
        let radii: BTreeMap<u32, f32> = tiles(&reader)
            .iter()
            .flat_map(|t| &t.nodes)
            .map(|v| (v.id, v.r))
            .collect();
        let mut nodes = Vec::new();
        let positions = if homes.is_empty() {
            Vec::new()
        } else {
            floats("positions")
        };
        let inverse = if homes.is_empty() {
            Vec::new()
        } else {
            read_array(&reader, "order.inverse")
        };
        let inverse: Vec<u32> = inverse
            .as_chunks()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        for v in 0..homes.len() {
            let home = homes[v] as usize;
            let at = 2 * inverse[v] as usize;
            let around = regions[home].disc.2;
            let r = radii.get(&(v as u32)).copied();
            let r = r.unwrap_or((around * radius[home] - moved as f32).max(0.0));
            loses(r, around, radius[home]);
            let disc = (positions[at], positions[at + 1], r);
            let [x, y] = places[v].map(f64::from);
            near(disc, within(exact[home], [x, y, radius[home].into()]));
            nodes.push(Dot {
                home,
                disc,
                name: name(v),
            });
        }
        let tree = Tree { regions, nodes };
        map_of(
            &tree,
            &self.graph.pairs,
            Shape {
                directed: self.graph.directed,
                measures: which,
                ..Shape::default()
            },
        )
    }
}

/// The `k` most common values of a node column of text.
pub fn by(column: &str, k: u32) -> Kept<'_> {
    Kept {
        by: By::Category,
        scope: "nodes",
        column,
        k,
    }
}

/// The rows of a column of numbers of any type, each a null or not.
pub enum Rows {
    I8(Vec<Option<i8>>),
    I16(Vec<Option<i16>>),
    I32(Vec<Option<i32>>),
    I64(Vec<Option<i64>>),
    U8(Vec<Option<u8>>),
    U16(Vec<Option<u16>>),
    U32(Vec<Option<u32>>),
    U64(Vec<Option<u64>>),
    F32(Vec<Option<f32>>),
    F64(Vec<Option<f64>>),
    Bool(Vec<Option<bool>>),
    I128(Vec<Option<i128>>),
    /// 32 bytes each.
    I256(Vec<Option<[u8; 32]>>),
    Text(Vec<Option<String>>),
    /// The codes of texts, which may repeat one.
    Codes(Vec<Option<u32>>, Vec<String>),
}

/// The rows of a batch of the columns of the tests: more than one, and no whole bytes.
const PER: usize = 64;

impl Rows {
    /// Writes them as the column `name` of the type `ty` that `begin` starts.
    pub fn write<'w>(
        self,
        (name, ty): (&str, ColumnType),
        begin: impl FnOnce(&ColumnSpec<'_>) -> ColumnWriter<'w, Mem>,
    ) {
        let (codes, texts) = match self {
            Self::Text(rows) => {
                let texts: BTreeSet<String> = rows.iter().flatten().cloned().collect();
                let texts: Vec<String> = texts.into_iter().rev().collect();
                let code = |row: &String| texts.iter().position(|t| t == row).unwrap() as u32;
                let codes = rows.iter().map(|row| row.as_ref().map(code)).collect();
                (Self::U32(codes), texts)
            }
            Self::Codes(codes, texts) => (Self::U32(codes), texts),
            rows => (rows, Vec::new()),
        };
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let (offsets, bytes) = Dictionary::parts(&texts);
        let dictionary = Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        };
        macro_rules! put {
            ($rows:expr, $row:ident => $values:expr) => {{
                let rows = $rows;
                let mut column = begin(&ColumnSpec {
                    nullable: true,
                    batch_rows: PER as u64,
                    dictionary: matches!(ty, ColumnType::Dictionary(_)).then_some(dictionary),
                    ..ColumnSpec::new(name, ty, rows.len() as u64)
                });
                for batch in rows.chunks(PER) {
                    let mut bits = [0; PER / 8];
                    for (i, _) in batch.iter().enumerate().filter(|(_, row)| row.is_some()) {
                        bits[i / 8] |= 1 << (i % 8);
                    }
                    let bits = columns::Bits {
                        bytes: &bits,
                        offset: 0,
                        len: batch.len() as u64,
                    };
                    let $row: Vec<_> = batch.iter().map(|row| row.unwrap_or_default()).collect();
                    column.write_batch(&[$values], &[bits]).unwrap();
                }
                column.finish().unwrap();
            }};
        }
        match codes {
            Self::I8(rows) => put!(rows, row => (&row[..]).into()),
            Self::I16(rows) => put!(rows, row => (&row[..]).into()),
            Self::I32(rows) => put!(rows, row => (&row[..]).into()),
            Self::I64(rows) => put!(rows, row => (&row[..]).into()),
            Self::U8(rows) => put!(rows, row => (&row[..]).into()),
            Self::U16(rows) => put!(rows, row => (&row[..]).into()),
            Self::U32(rows) => put!(rows, row => (&row[..]).into()),
            Self::U64(rows) => put!(rows, row => (&row[..]).into()),
            Self::F32(rows) => put!(rows, row => (&row[..]).into()),
            Self::F64(rows) => put!(rows, row => (&row[..]).into()),
            Self::Bool(rows) => put!(rows, row => (&row[..]).into()),
            Self::I128(rows) => put!(rows, row => (&row[..]).into()),
            Self::I256(rows) => put!(rows, row => columns::Values::Bytes(row.as_flattened())),
            Self::Text(_) | Self::Codes(..) => panic!("codes are numbers"),
        }
    }

    /// Writes them as the column `name` of the nodes.
    pub fn of_nodes(self, w: &mut Writer<Mem>, name: &str, ty: ColumnType) {
        self.write((name, ty), |spec| {
            ColumnWriter::begin(w, "nodes", spec, None).unwrap()
        });
    }
}

/// A column of text.
pub const TEXT: ColumnType = ColumnType::Dictionary(CodeWidth::U32);

/// The name of node `v`: as in the other maps of the tests, but the longest are without a space,
/// so that a short form shows whether a tile has all of it.
pub fn name(v: usize) -> String {
    match v % 14 {
        2 => format!("{v}{}", "ß名".repeat(60)),
        _ => tree::name(v),
    }
}

/// The rows of a random graph of `n` nodes with hubs, loops and repeated pairs.
pub fn random(n: u32, rows: u32, seed: u64) -> Vec<(u32, u32, i64)> {
    let mut rng = SplitMix64::new(seed);
    let row = |_| {
        let below = 1 + rng.below(n.into());
        let (u, v) = (rng.below(below) as u32, rng.below(n.into()) as u32);
        (u, v, rng.below(1 << 40) as i64 - (1 << 38))
    };
    (0..rows).map(row).collect()
}

/// Its tiles, in the order of the file.
pub fn tiles(reader: &MapReader<Mem>) -> Vec<Tile> {
    let mut out = Vec::new();
    let each = |tile: Tile| -> Result<(), EgmapError> {
        out.push(tile);
        Ok(())
    };
    reader.for_each_tile(each).unwrap();
    out
}

/// The least budget of the map that `request` asks for.
pub fn least<S: ByteSource + Sync>(request: &Request<'_, S>, workers: usize) -> u64 {
    match Plan::new(request, &Memory::from(Arc::new(Budget::new(0))), workers) {
        Err(BuildError::Memory(MemoryError::Budget(InsufficientBudget {
            purpose: "map",
            needed,
            ..
        }))) => needed,
        other => panic!("a refusal that names the least: {other:?}"),
    }
}
