// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The builder of a map file (#69, ADR 0018).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use everygraph_community::map::measure::{self, Counted};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{Options, leiden};
use everygraph_core::{ByteSource, Memory, MemorySource};
use everygraph_format::adjacency::{AdjacencyIndex, IndexBuilder, append_record, encode_events};
use everygraph_format::columns::{self, ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Container, Kind, Provenance, ResultKey, Writer};
use everygraph_format::identity;
use everygraph_kernels::edge_map::Settings;
use everygraph_map::builder::{LeftOut, Plan, Request, build};
use everygraph_map::egmap::{
    EgmapError, Line, MapReader, MeasureKind, Metadata, Region, RegionKind, Tile,
};
use everygraph_map::layout::{self, StoredLayout};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::tier;

use crate::graphs::{Plain, about};
use crate::support::Disc;
use crate::support::map::{Data, Map, Pair, Shape, map_of, measures};
use crate::support::tree::{Dot, Group, Tree, name};
use crate::{Mem, bounded, open, read_array};

/// A graph: its nodes, and its pairs, each once and in increasing order.
struct Graph {
    n: u32,
    directed: bool,
    pairs: Vec<Pair>,
}

impl Graph {
    /// That of `rows`, which may repeat a pair.
    fn new(n: u32, directed: bool, rows: &[(u32, u32, i64)]) -> Self {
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
        let mut index = IndexBuilder::new(&Memory::unlimited(), self.n).unwrap();
        let mut data = Vec::new();
        for u in 0..self.n {
            let before = data.len();
            let row = lists.range((u as usize, 0)..(u as usize + 1, 0));
            let row: Vec<u32> = row.map(|(&(_, v), _)| v as u32).collect();
            let degree = append_record(u, row, &mut data).unwrap();
            index.push(degree, (data.len() - before) as u64).unwrap();
        }
        let events: u64 = lists.values().map(|p| p.events as u64).sum();
        let repeated = events > lists.len() as u64;
        let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
        let mut section = |name: &str, kind, bytes: &[u8]| {
            let name = format!("adjacency.out.{name}");
            w.add_section(&name, kind, bytes, None).unwrap();
        };
        let index = index.finish(repeated).unwrap().to_vec();
        section("index", Kind::ADJACENCY_INDEX, &index);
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
        let stored: i64 = self.pairs.iter().map(|p| p.events).sum();
        let record = Provenance {
            engine: "everygraph test".into(),
            operation: "ingest".into(),
            parameters: [
                ("directed", self.directed.to_string()),
                ("self_loops", "keep".into()),
                ("duplicates", "events".into()),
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

/// The file of a graph with its map tree, the layout and every measure of [`measures`].
struct Mapped {
    graph: Graph,
    bytes: Vec<u8>,
    tree: ResultKey,
    counted: Vec<Counted>,
}

impl Mapped {
    fn new(graph: Graph, partition: Option<Vec<u32>>, o: &MapOptions) -> Self {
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
        let plan = layout::Plan::new(&stored, &memory, 1, 0, 1 << 12).unwrap();
        let laid = layout::build(&stored, &lists.csr(), &memory, settings, &plan).unwrap();
        let key = layout::key(id, &tree).unwrap();
        layout::store(&mut w, &key, &about(), &stored, &laid).unwrap();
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
        Self {
            graph,
            bytes: w.into_sink().into_inner(),
            tree,
            counted,
        }
    }

    /// Its map with the measures `which`, by their places in [`measures`].
    fn map(&self, which: &[usize], memory: &Memory) -> (Vec<u8>, Vec<LeftOut>) {
        let counted: Vec<Counted> = which.iter().map(|&k| self.counted[k].clone()).collect();
        let held = MemorySource::new(&self.bytes[..]);
        let file = Container::open(&held).unwrap();
        let index = file.section("adjacency.out.index").unwrap();
        let mut bytes = vec![0; index.len() as usize];
        index.read_at(0, &mut bytes).unwrap();
        let lists = AdjacencyIndex::parse(&bytes).unwrap();
        let request = Request {
            file: &file,
            lists: &lists,
            tree: &self.tree,
            counted: &counted,
            names: &|v, out| {
                out.push_str(&name(v as usize));
                Ok(())
            },
            name: "a graph",
            description: "its map",
            attribution: "a test",
            engine: "everygraph test",
            seed: 7,
        };
        let plan = Plan::new(&request, memory, 1).unwrap();
        let mut sink = Mem::new(Vec::new());
        let left = build(&request, memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
        (sink.into_inner(), left)
    }

    /// The map that the specification gives for the discs that `file` has, with the measures
    /// `which`; the discs are checked against the layout.
    fn expected(&self, file: &[u8], which: &'static [usize]) -> Map {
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
        let mut regions = Vec::new();
        for g in 0..stored.regions() as usize {
            let disc = (discs[3 * g], discs[3 * g + 1], discs[3 * g + 2]);
            let parent = parents[g] as usize;
            if g > 0 {
                exact.push(within(exact[parent], own[g].map(f64::from)));
                near(disc, exact[g]);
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
            let r = radius[home];
            let r = radii
                .get(&(v as u32))
                .copied()
                .unwrap_or(r * regions[home].disc.2);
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

fn tiles(reader: &MapReader<Mem>) -> Vec<Tile> {
    let mut out = Vec::new();
    let each = |tile: Tile| -> Result<(), EgmapError> {
        out.push(tile);
        Ok(())
    };
    reader.for_each_tile(each).unwrap();
    out
}

/// Asserts that `file` holds what `map` does, array by array and tile by tile; of the measures
/// what no name of the test has.
fn same(name: &str, file: &[u8], map: &Map) {
    let reader = open(file.to_vec()).unwrap();
    let found: Vec<&str> = reader.sections().iter().map(|s| &s.name[..]).collect();
    let expected: Vec<&String> = map.arrays.keys().collect();
    assert_eq!(found, expected, "{name}");
    for (array, data) in &map.arrays {
        let section = reader.section(array).unwrap();
        assert_eq!(section.element, data.element(), "{name}: {array}");
        assert!(
            read_array(&reader, array) == data.bytes(),
            "{name}: {array}"
        );
    }
    let of = |m: &Metadata| -> Vec<_> {
        let ends = |m: &everygraph_map::egmap::Measure| {
            (
                m.name.clone(),
                m.between_regions.clone(),
                m.between_nodes.clone(),
            )
        };
        m.measures.iter().map(ends).collect()
    };
    assert_eq!(of(reader.metadata()), of(&map.metadata), "{name}");
    assert_eq!(
        reader.metadata().undrawn_nodes,
        map.metadata.undrawn_nodes,
        "{name}"
    );
    let found = tiles(&reader);
    for (found, expected) in found.iter().zip(&map.tiles) {
        let at = (found.z, found.x, found.y);
        assert_eq!(at, (expected.z, expected.x, expected.y), "{name}");
        assert_eq!(found.cover, expected.cover, "{name}: {at:?}");
        let rows = found.regions.iter().zip(&expected.regions);
        rows.for_each(|(a, b)| assert_eq!(a, b, "{name}: {at:?}"));
        let line = |t: &Tile, l: &Line| {
            let text = t.strings[l.text as usize].clone();
            (t.regions[l.region as usize].id, text, l.z_on)
        };
        let rows = found.lines.iter().zip(&expected.lines);
        rows.for_each(|(a, b)| assert_eq!(line(found, a), line(expected, b), "{name}: {at:?}"));
        let rows = found.nodes.iter().zip(&expected.nodes);
        rows.for_each(|(a, b)| assert_eq!(a, b, "{name}: {at:?}"));
        assert!(found == expected, "{name}: {at:?}");
    }
    assert_eq!(found.len(), map.tiles.len(), "{name}");
}

/// Counts maps again from their graph files with a program written from the specifications
/// alone, `tools/recount_egmap.py`; `None`, said on standard error, where there is no
/// `python3`.
#[expect(clippy::print_stderr, reason = "a skipped check says so")]
fn recounted(name: &str, maps: &[(Vec<u8>, &[u8])]) -> Option<Result<(), String>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = maps.iter().enumerate().flat_map(|(i, (map, graph))| {
        [("egmap", &map[..]), ("eg", graph)].map(|(end, bytes)| {
            let path = dir.join(format!("{i}.{end}"));
            std::fs::write(&path, bytes).unwrap();
            path
        })
    });
    let tool = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/recount_egmap.py");
    let run = Command::new("python3")
        .args(["-I", tool])
        .args(paths)
        .output();
    std::fs::remove_dir_all(&dir).unwrap();
    match run {
        Ok(out) if out.status.success() => Some(Ok(())),
        Ok(out) => {
            let said = [out.stdout, out.stderr].concat();
            Some(Err(String::from_utf8_lossy(&said).into_owned()))
        }
        Err(e) => {
            eprintln!("no python3 here ({e}): the maps were not counted again");
            None
        }
    }
}

/// Trees of small bounds, so that small graphs have deep ones.
fn small() -> MapOptions {
    MapOptions {
        fan_out: 2..=8,
        leaf: 16,
        ..MapOptions::default()
    }
}

/// The rows of a random graph of `n` nodes with hubs, loops and repeated pairs.
fn random(n: u32, rows: u32, seed: u64) -> Vec<(u32, u32, i64)> {
    let mut rng = SplitMix64::new(seed);
    let row = |_| {
        let below = 1 + rng.below(n.into());
        let (u, v) = (rng.below(below) as u32, rng.below(n.into()) as u32);
        (u, v, rng.below(1 << 40) as i64 - (1 << 38))
    };
    (0..rows).map(row).collect()
}

/// The smallest graphs, and random ones of several levels.
fn graphs(directed: bool) -> Vec<(String, Mapped)> {
    let of = |n, rows: &[(u32, u32, i64)], partition: Option<Vec<u32>>, o: &MapOptions| {
        Mapped::new(Graph::new(n, directed, rows), partition, o)
    };
    let small = small();
    let mut out = vec![
        ("no node".to_owned(), of(0, &[], None, &small)),
        ("one node".into(), of(1, &[], None, &small)),
        ("one loop".into(), of(1, &[(0, 0, 5)], None, &small)),
        ("two nodes".into(), of(2, &[(0, 1, -3)], None, &small)),
        ("no edge".into(), of(2, &[], None, &small)),
        (
            "one region".into(),
            of(
                5,
                &[(0, 1, 1), (1, 2, 1), (3, 4, 1)],
                Some(vec![0; 5]),
                &small,
            ),
        ),
    ];
    for (seed, n, rows) in [(1, 40, 90), (2, 120, 200), (3, 200, 500)] {
        let rows = random(n, rows, seed);
        out.push((format!("random {n}"), of(n, &rows, None, &small)));
    }
    out
}

#[test]
fn a_map_is_what_the_specification_gives() {
    for directed in [false, true] {
        for (name, m) in graphs(directed) {
            let all: [&'static [usize]; 4] = [&[1], &[1, 2], &[0, 1, 2, 3, 4], &[4, 1, 2]];
            // The other program counts pairs alone where there is none.
            for which in all.into_iter().take(if m.graph.n == 0 { 1 } else { 4 }) {
                let name = format!("{name}, directed {directed}, measures {which:?}");
                let (file, _) = m.map(which, &Memory::unlimited());
                let found = open(file.clone()).unwrap().verify(&bounded());
                // The events are counted where a pair repeats.
                let repeats = m.graph.pairs.iter().any(|p| p.events > 1);
                let all = if repeats && which == [1] {
                    &[1, 2]
                } else {
                    which
                };
                let expected = m.expected(&file, all);
                same(&name, &file, &expected);
                found.unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }
    }
}

/// The same on random graphs, whose maps have what the small ones have not: aggregates, tiles
/// that a region covers, labels that meet. No count of the census finds a fault in them.
#[test]
fn a_random_map_is_what_the_specification_gives() {
    let (mut aggregates, mut covered, mut lines) = (0, 0, 0);
    for seed in 0..tier().pick(8, 50, 1000) {
        let n = 10 + (seed * 37 % 400) as u32;
        let rows = random(n, n * (1 + (seed % 5) as u32), seed);
        let m = Mapped::new(Graph::new(n, seed % 2 == 1, &rows), None, &small());
        let (file, _) = m.map(&[3, 1, 2], &Memory::unlimited());
        let expected = m.expected(&file, &[3, 1, 2]);
        same(&format!("seed {seed}"), &file, &expected);
        let c = open(file).unwrap().verify(&bounded()).unwrap().census;
        let labels = [c.label_popping, c.label_cut];
        let faults = [c.popping, c.vanished, c.inconsistent, labels[0], labels[1]];
        assert_eq!(faults, [0; 5], "seed {seed}");
        for t in &expected.tiles {
            let aggregate = |r: &&Region| r.kind == RegionKind::Aggregate;
            aggregates += t.regions.iter().filter(aggregate).count();
            covered += usize::from(t.cover > 0);
            lines += t.lines.len();
        }
    }
    let seen = [aggregates, covered, lines];
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
}

#[test]
fn every_array_is_a_recount_of_the_graph() {
    for directed in [false, true] {
        let graphs = graphs(directed);
        let mut maps = Vec::new();
        for (_, m) in &graphs {
            for which in [&[1][..], &[0, 1, 2, 3, 4], &[4, 1, 2], &[2]] {
                maps.push((m.map(which, &Memory::unlimited()).0, &m.bytes[..]));
            }
        }
        if let Some(found) = recounted(&format!("recount-{directed}"), &maps) {
            found.unwrap();
        }
    }
}

/// One event too many on one link, at both its ends, keeps every rule of the file: only the
/// count from the graph finds it.
#[test]
fn a_count_that_is_off_by_one_is_found() {
    let m = Mapped::new(Graph::new(120, false, &random(120, 900, 3)), None, &small());
    let (file, _) = m.map(&[2], &Memory::unlimited());
    let mut map = m.expected(&file, &[2, 1]);
    map.metadata = open(file).unwrap().metadata().clone();
    let good = map.write(1 << 10);
    let (offsets, targets) = (
        map.u64s("adjacency.offsets").clone(),
        map.u32s("adjacency.targets").clone(),
    );
    let row = |p: usize| offsets[p] as usize..offsets[p + 1] as usize;
    let links = map.u64s("measures.m1.links");
    let most = links.iter().copied().max().unwrap();
    let one = links.iter().position(|&n| 1 < n && n < most).unwrap();
    let from = offsets.partition_point(|&o| o as usize <= one) - 1;
    let to = targets[one] as usize;
    let other = row(to).find(|&i| targets[i] as usize == from).unwrap();
    links[one] += 1;
    links[other] += 1;
    let bad = map.write(1 << 10);
    open(bad.clone()).unwrap().verify(&bounded()).unwrap();
    if let Some(found) = recounted("off-by-one", &[(good, &m.bytes)]) {
        found.unwrap();
        let said = recounted("off-by-one", &[(bad, &m.bytes)]).unwrap();
        let said = said.unwrap_err();
        assert!(said.contains("measures.m1.links"), "{said}");
    }
}
