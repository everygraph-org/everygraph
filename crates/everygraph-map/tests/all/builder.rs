// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The builder of a map file (ADR 0018).

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use everygraph_community::map::measure::Counted;
use everygraph_community::map::{MapOptions, SuperLevel};
use everygraph_core::{
    Budget, ByteSource, InsufficientBudget, Memory, MemoryAccountant, MemoryKind, MemorySource,
    NodeArray, Pages, par,
};
use everygraph_format::columns::ColumnType;
use everygraph_io::faults::{FaultPlan, Faults, Faulty};
use everygraph_map::builder::{
    Asked, BuildError, Layer, LayerFrom, LeftOut, Plan, Request, Stage, build,
};
use everygraph_map::egmap::{
    EgmapError, LayoutKind, Metadata, Origin, Region, RegionKind, Source, Weight,
};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::tier;

use crate::mapped::{Graph, Mapped, Rows, TEXT, by, least, name, random, tiles};
use crate::support::labels::short;
use crate::support::map::Map;
use crate::support::search::in_order;
use crate::support::{Disc, size};
use crate::writer::digest;
use crate::{Mem, bounded, open, read_array};

fn floats(bytes: &[u8]) -> Vec<f32> {
    let values = bytes.as_chunks().0.iter();
    values.map(|&b| f32::from_le_bytes(b)).collect()
}

/// Asserts that `file` holds what `map` does, array by array and tile by tile; of the measures
/// what no name of the test has.
fn same(name: &str, file: &[u8], map: &Map) {
    let reader = open(file.to_vec()).unwrap();
    let found = reader.sections().iter().map(|s| &s.name[..]);
    let found: Vec<&str> = found.filter(|name| !name.starts_with("search.")).collect();
    let expected: Vec<&String> = map.arrays.keys().collect();
    assert_eq!(found, expected, "{name}");
    let nodes = reader.info().nodes;
    let names: Vec<String> = (0..nodes as usize).map(crate::mapped::name).collect();
    let found = reader.search().map(|mut search| {
        let names = search.names(0..nodes).unwrap();
        names.into_iter().map(|n| (n.text, n.node)).collect()
    });
    assert_eq!(found, (nodes > 0).then(|| in_order(&names)), "{name}");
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
        let rows = found.nodes.iter().zip(&expected.nodes);
        rows.for_each(|(a, b)| assert_eq!(a, b, "{name}: {at:?}"));
        assert!(found == expected, "{name}: {at:?}");
    }
    assert_eq!(found.len(), map.tiles.len(), "{name}");
}

/// Whether the first view of a map shows something.
fn begins(map: &Map) -> bool {
    !map.tiles[0].regions.is_empty() || !map.tiles[0].nodes.is_empty()
}

/// Counts maps again from their graph files with a program written from the specifications
/// alone, `tools/recount_egmap.py`; `None`, said on standard error, where there is no
/// `python3`.
#[expect(clippy::print_stderr, reason = "a skipped check says so")]
pub fn recounted(name: &str, maps: &[(Vec<u8>, &[u8])]) -> Option<Result<(), String>> {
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
pub fn small() -> MapOptions {
    MapOptions {
        fan_out: 2..=8,
        leaf: 16,
        ..MapOptions::default()
    }
}

/// The smallest graphs, and random ones of several levels.
pub fn graphs(directed: bool) -> Vec<(String, Mapped)> {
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
        ("nodes alone".into(), of(150, &[], None, &small)),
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
    // Twelve parts of the graph, of two communities each: more super regions than a parent has
    // children, so an aggregate holds some of them.
    let part = |c: u32| (0..10).map(move |v| (10 * c + v, 10 * c + (v + 1) % 10, 1));
    let rows: Vec<_> = (0..12).flat_map(part).collect();
    let many = MapOptions {
        fan_out: 2..=4,
        super_level: SuperLevel::Always,
        ..small.clone()
    };
    let partition = (0..120).map(|v| v / 5).collect();
    out.push(("parts".into(), of(120, &rows, Some(partition), &many)));
    // One community, a path: it is cut into sub-communities, and these again.
    let path: Vec<_> = (1..300).map(|v| (v - 1, v, 1)).collect();
    out.push(("path".into(), of(300, &path, Some(vec![0; 300]), &small)));
    for (seed, n, rows) in [(1, 40, 90), (2, 120, 200), (3, 200, 500)] {
        let rows = random(n, rows, seed);
        out.push((format!("random {n}"), of(n, &rows, None, &small)));
    }
    out
}

#[test]
fn a_map_is_what_the_specification_gives() {
    const SUPER: u8 = RegionKind::Super.code();
    const AGGREGATE: u8 = RegionKind::Aggregate.code();
    const PART: u8 = RegionKind::Subcommunity.code();
    let mut seen = [0; 2];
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
                assert!(begins(&expected) || m.graph.n == 0, "{name}");
                let kinds = open(file.clone()).unwrap();
                let [kinds, parents] =
                    ["kind", "parent"].map(|a| read_array(&kinds, &format!("regions.{a}")));
                for (p, &k) in parents.chunks(4).zip(&kinds) {
                    let two = [k, kinds[p[0] as usize]];
                    seen[0] += usize::from(two == [SUPER, AGGREGATE]);
                    seen[1] += usize::from(two == [PART, PART]);
                }
                found.unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }
    }
    // An aggregate of super regions, and a sub-community of sub-communities.
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
}

/// A graph file whose build added up the repeated pairs, their number a column, has the map of
/// the one that keeps each event: only what names the graph is not the same.
#[test]
fn a_graph_of_summed_pairs_has_the_map_of_its_events() {
    for directed in [false, true] {
        let graph = || Graph::new(120, directed, &random(120, 400, 2));
        assert!(graph().pairs.iter().any(|p| p.events > 1));
        let m = Mapped::new(graph().summed(), None, &small());
        for which in [&[1][..], &[3, 2, 1]] {
            let (file, left) = m.map(which, &Memory::unlimited());
            assert!(left.is_empty(), "{left:?}");
            let counted = if which == [1] {
                &[1, 2][..]
            } else {
                &[3, 2, 1]
            };
            same("summed", &file, &m.expected(&file, counted));
        }
    }
}

/// A map does without the number of events where no pair repeats, and names a measure that it was
/// asked for and has not.
#[test]
fn a_measure_that_is_not_stored_is_asked_for_only_where_it_says_something() {
    let path = [(0, 1, 1), (1, 2, 1), (2, 3, 1)];
    let of = || Mapped::new(Graph::new(4, false, &path), None, &small());
    let unlimited = Memory::unlimited();
    let without = of().without(&Counted::Events);
    let (whole, _) = of().map(&[1], &unlimited);
    assert!(without.map(&[1], &unlimited) == (whole.clone(), vec![]));
    let (file, left) = without.map(&[1, 2], &unlimited);
    let left: Vec<_> = left.iter().map(|l| &l.what).collect();
    assert_eq!(left, [&Asked::Measure(Counted::Events)]);
    assert!(file == whole);
}

/// A map says which graph it is of, all of it, and which stored tree its regions are. A field of
/// another graph, or a key that no result has, fails here.
#[test]
fn a_map_says_what_it_is_of() {
    for directed in [false, true] {
        let m = Mapped::new(Graph::new(50, directed, &random(50, 90, 2)), None, &small());
        let (graph, tree) = m.asked(&[1], |request| {
            let tree = request.tree.section_name().unwrap();
            (*request.tree.graph().as_bytes(), tree)
        });
        let map = open(m.map(&[1], &Memory::unlimited()).0).unwrap();
        let metadata = map.metadata();
        let source = &metadata.source;
        for (counted, weight) in [
            (Counted::Pairs, Weight::Pairs),
            (Counted::Events, Weight::Events),
        ] {
            let file = m.map_by(&counted, &[1], &Memory::unlimited()).0;
            let said = open(file).unwrap().metadata().source.weight.clone();
            assert_eq!(said, Some(weight));
        }
        let Origin::Result {
            operation,
            column,
            key,
        } = &source.hierarchy
        else {
            panic!("{:?}", source.hierarchy);
        };
        let key: String = key.unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!((&operation[..], column), ("map", &None));
        assert_eq!(tree, format!("results/map/{key}"));
        let events: i64 = m.graph.pairs.iter().map(|p| p.events).sum();
        let expected = Source {
            graph: Some(graph),
            nodes: 50,
            edges: events as u64,
            directed,
            view: None,
            hierarchy: source.hierarchy.clone(),
            weight: Some(Weight::Sum("fee".into())),
            layout: LayoutKind::NestedDiscs,
            engine: "everygraph test".into(),
            seed: 7,
        };
        assert_eq!(*source, expected);
        let said = [&metadata.name, &metadata.description, &metadata.attribution];
        assert_eq!(said, ["a graph", "its map", "a test"]);
        // Nobody computed how strong a split is: the map does not say that one is strong.
        assert!(!metadata.levels.is_empty());
        assert!(metadata.levels.iter().all(|level| level.weak.is_none()));
        let mut arrays = map.sections().iter();
        assert!(arrays.all(|s| !s.name.starts_with("regions.split")));
    }
}

/// The same map on each platform, of each graph: a rounding, a `usize` or an order that is of one
/// platform changes a digest. So does a change of the tree, of its key, of the layout or of the
/// format: then write the new ones.
#[test]
fn a_map_holds_the_same_on_each_platform() {
    let of = |directed| {
        let graphs = graphs(directed);
        let digests = graphs
            .iter()
            .map(|(_, m)| digest(m.map(&[1, 4], &Memory::unlimited()).0));
        digests.fold(0, |all: u64, d| all.rotate_left(1) ^ d)
    };
    let expected = [0x014E_412B_118C_B06A, 0x8787_6460_5E9F_C549];
    assert_eq!([false, true].map(of), expected);
    // And with layers and names, of which one has fractions.
    let (m, label) = (
        Mapped::new(Graph::new(60, true, &random(60, 150, 5)), None, &small()),
        by("word", 1),
    );
    let m = colourful(m, 1).with(|w| {
        let third = (0..60).map(|v| Some(f64::from(v) / 3.0));
        Rows::F64(third.collect()).of_nodes(w, "third", ColumnType::Float64);
    });
    let layers = ["count", "word", "third"].map(of_column);
    let made = m.asked(&[1], |request| {
        let request = &Request {
            layers: &layers,
            label: Some(&label),
            ..*request
        };
        let memory = Memory::unlimited();
        let plan = Plan::new(request, &memory, 1).unwrap();
        let mut sink = Mem::new(Vec::new());
        build(request, &memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
        sink.into_inner()
    });
    assert_eq!(digest(made), 0xEDB5_5F43_E38E_F72D);
}

/// What is stored for one graph is not taken for another, and an error gives its cause.
#[test]
fn the_lists_of_another_graph_are_refused() {
    let of = |n| Mapped::new(Graph::new(n, false, &random(50, 90, 2)), None, &small());
    let (m, other) = (of(50), of(51));
    let memory = Memory::unlimited();
    let error = other.asked(&[1], |other| {
        m.asked(&[1], |request| {
            let request = &Request {
                lists: other.lists,
                ..*request
            };
            Plan::new(request, &memory, 1).unwrap_err()
        })
    });
    let said = error.to_string();
    assert!(said.contains("of another graph"), "{said}");
    let none = Memory::from(Arc::new(Budget::new(0)));
    let refused = m.asked(&[1], |request| Plan::new(request, &none, 1).unwrap_err());
    let broken = BuildError::from(open(vec![0; 200]).unwrap_err());
    for e in [&error, &refused, &broken] {
        assert!(std::error::Error::source(e).is_some(), "{e:?}");
    }
    assert!(std::error::Error::source(&BuildError::Stopped).is_none());
}

/// Two graphs with a node a little above the middle of its group, or of the highest point of one. Its
/// name is below the label of the group, and would go up into it as the map grows: in the first
/// where the name comes after the label, in the second where it comes before.
pub fn rising() -> [Mapped; 2] {
    [262, 558].map(|seed| {
        let graph = Graph::new(550, false, &random(550, 1100, seed));
        Mapped::new(graph, None, &MapOptions::default())
    })
}

/// The first 256 children of the root have a hue, and those after them have none (§ 3.2).
#[test]
fn the_children_of_the_root_past_the_256th_are_grey() {
    let rows: Vec<_> = (0..300).map(|v| (2 * v, 2 * v + 1, 1)).collect();
    let o = MapOptions {
        fan_out: 2..=400,
        super_level: SuperLevel::Never,
        ..MapOptions::default()
    };
    let m = Mapped::new(Graph::new(600, false, &rows), None, &o);
    let (file, _) = m.map(&[1], &Memory::unlimited());
    let expected = m.expected(&file, &[1]);
    let tops: BTreeMap<u32, u8> = (expected.tiles.iter().flat_map(|t| &t.regions))
        .filter(|g| g.depth == 1)
        .map(|g| (g.id, g.colour))
        .collect();
    assert_eq!(tops.len(), 300);
    assert!(tops.iter().all(|(&g, &colour)| (colour == 9) == (g > 256)));
    same("300 groups", &file, &expected);
    open(file).unwrap().verify(&bounded()).unwrap();
}

/// The same on random graphs, whose maps have what the small ones have not: aggregates, tiles
/// that a region covers, labels that meet. The whole-file check finds no fault in them.
#[test]
fn a_random_map_is_what_the_specification_gives() {
    let (mut aggregates, mut covered, mut labels) = (0, 0, 0);
    for seed in 0..tier().pick(9, 50, 1000) {
        let n = 10 + (seed * 37 % 400) as u32;
        let rows = random(n, n * (1 + (seed % 5) as u32), seed);
        let m = Mapped::new(Graph::new(n, seed % 2 == 1, &rows), None, &small());
        let (file, _) = m.map(&[3, 1, 2], &Memory::unlimited());
        let expected = m.expected(&file, &[3, 1, 2]);
        same(&format!("seed {seed}"), &file, &expected);
        assert!(begins(&expected), "seed {seed}");
        let found = open(file).unwrap().verify(&bounded());
        found.unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        for t in &expected.tiles {
            let aggregate = |r: &&Region| r.kind == RegionKind::Aggregate;
            aggregates += t.regions.iter().filter(aggregate).count();
            covered += usize::from(t.cover > 0);
            labels += t.regions.iter().filter(|g| g.z_on.is_some()).count();
        }
    }
    for m in rising() {
        let (file, _) = m.map(&[3, 1, 2], &Memory::unlimited());
        same("a name that rises", &file, &m.expected(&file, &[3, 1, 2]));
    }
    let seen = [aggregates, covered, labels];
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
}

/// In the stored values the discs of two siblings do not overlap, nor those of two nodes of one
/// region (§ 3.5), also where a layout leaves the children of a region so little room that the
/// rounding of a centre takes a part of their radii, or all. A radius that loses less than its
/// centre may move fails here.
#[test]
fn no_two_discs_overlap_in_a_map_of_any_depth() {
    // The nodes drawn from the deepest zoom of a file on, those that no zoom draws, and the
    // regions without room.
    let (mut deep, mut undrawn, mut without) = (0, 0, 0);
    let has_room = |disc: &Disc| disc.2 > f32::from_bits(1);
    let apart = |a: Disc, b: Disc| {
        let [dx, dy] = [(a.0, b.0), (a.1, b.1)].map(|(a, b)| f64::from(a) - f64::from(b));
        let both = f64::from(a.2) + f64::from(b.2);
        dx * dx + dy * dy >= both * both
    };
    for seed in 0..tier().pick(30, 200, 2000) {
        let mut rng = SplitMix64::new(seed);
        let n = 10 + rng.below(90) as u32;
        let m = Mapped::new(
            Graph::new(n, false, &random(n, 2 * n, seed)),
            None,
            &small(),
        );
        // A layout keeps its rules (`docs/spec/eg-layout.md` § 3) when the radii of all children of
        // a region are smaller by one factor.
        let m = m.relaid(|laid, parents| {
            // The nodes of a leaf have the pixels to be drawn at zoom 16, or some less.
            let less = |g| 1_u32 << (if g == 0 { 14 + seed % 8 } else { rng.below(4) });
            let less: Vec<u32> = (0..parents.len()).map(less).collect();
            for (disc, &parent) in laid.discs.iter_mut().zip(parents).skip(1) {
                disc[2] /= less[parent as usize] as f32;
            }
        });
        let (file, _) = m.map(&[1, 2], &Memory::unlimited());
        let mut expected = m.expected(&file, &[1, 2]);
        same(&format!("seed {seed}"), &file, &expected);
        let map = open(file).unwrap();
        let found = map.verify(&bounded());
        found.unwrap_or_else(|e| panic!("seed {seed}: {e}"));

        // Each disc with the region around it, and whether it is that of a node.
        let parents = expected.u32s("regions.parent").iter();
        let discs = floats(&read_array(&map, "regions.disc"));
        let discs = discs.as_chunks().0.iter().map(|&[x, y, r]| (x, y, r));
        let regions = parents
            .zip(discs)
            .skip(1)
            .map(|(&p, disc)| (p, false, disc));
        let mut all: Vec<(u32, bool, Disc)> = regions.collect();
        without += all.iter().filter(|(.., disc)| !has_room(disc)).count();
        all.retain(|(.., disc)| has_room(disc));
        let nodes = expected.tiles.iter().flat_map(|t| &t.nodes);
        let nodes = nodes.map(|v| (v.id, (v.region, true, (v.x, v.y, v.r))));
        let nodes: BTreeMap<u32, (u32, bool, Disc)> = nodes.collect();
        deep += nodes
            .values()
            .filter(|(.., disc)| size(disc.2, 2.0) == 16)
            .count();
        undrawn += map.metadata().undrawn_nodes;
        all.extend(nodes.into_values());
        for (i, &(g, node, a)) in all.iter().enumerate() {
            let others = all[i + 1..].iter();
            for &(.., b) in others.filter(|b| (b.0, b.1) == (g, node)) {
                assert!(apart(a, b), "seed {seed}: {a:?} and {b:?} of region {g}");
            }
        }
    }
    let seen = [deep as u64, undrawn, without as u64];
    assert!(seen.iter().all(|&n| n > 20), "{seen:?}");
}

/// Two regions of a radius below what binary32 has between two places: neither has room, and no
/// zoom draws them or their nodes. The disc of their parent would have both nodes in one place.
#[test]
fn a_region_without_room_draws_nothing() {
    let halves = MapOptions {
        super_level: SuperLevel::Always,
        ..small()
    };
    let m = Mapped::new(
        Graph::new(2, false, &[(0, 1, 1)]),
        Some(vec![0, 1]),
        &halves,
    );
    let m = m.relaid(|laid, parents| {
        assert_eq!(parents, [0, 0, 1, 1]);
        laid.discs[1] = [0.4, 0.4, 2e-6];
        laid.discs[2] = [0.5, 0.0, 0.001];
        laid.discs[3] = [-0.5, 0.0, 0.001];
    });
    let (file, _) = m.map(&[1], &Memory::unlimited());
    let expected = m.expected(&file, &[1]);
    same("two halves", &file, &expected);
    let map = open(file).unwrap();
    map.verify(&bounded()).unwrap();
    assert_eq!(map.metadata().undrawn_nodes, 2);
    let drawn: Vec<u32> = tiles(&map)
        .iter()
        .flat_map(|t| &t.regions)
        .map(|g| g.id)
        .collect();
    assert!(
        !drawn.is_empty() && drawn.iter().all(|&g| g == 1),
        "{drawn:?}"
    );
    let discs = floats(&read_array(&map, "regions.disc"));
    let least = f32::from_bits(1);
    assert_eq!(
        discs[6..],
        [discs[3], discs[4], least, discs[3], discs[4], least]
    );
}

/// A parent of 65,535 children has their pairs in the matrix. One of a child more has none there
/// (§ 5.3), nor in the amounts of a measure, and the regions below it have theirs.
#[test]
fn a_parent_of_too_many_children_has_no_matrix() {
    for children in [65_535, 65_536] {
        // A community that is cut, and nodes alone: a pair joins each to the one before it, with
        // the largest amount of all, or to the community.
        let of = 40;
        let n = of + children - 1;
        let path = (1..of).map(|v| (v - 1, v, 1 << 10));
        let alone = (of..n).map(|v| {
            if v > of && v % 5 < 2 {
                (v - 1, v, 1 << 20)
            } else {
                (v % of, v, 1 << 15)
            }
        });
        let rows: Vec<_> = path.chain(alone).collect();
        let partition = (0..n).map(|v: u32| v.saturating_sub(of - 1)).collect();
        let wide = MapOptions {
            fan_out: 2..=1 << 20,
            super_level: SuperLevel::Never,
            ..small()
        };
        let m = Mapped::in_spirals(Graph::new(n, true, &rows), Some(partition), &wide);
        let (file, _) = m.map(&[4, 1], &Memory::unlimited());
        let map = open(file.clone()).unwrap();
        let found = map.verify(&bounded()).unwrap();
        let (all, children) = (map.info().regions - 1, u64::from(children));
        assert!(all > children + 1, "{children}");
        let part = if children > 65_535 { children } else { 0 };
        let rows = (found.whole_rows, found.part_rows);
        assert_eq!(rows, (all - part, part), "{children}");
        // The other program needs half a minute for each.
        if tier().pick(false, false, true)
            && let Some(found) = recounted("many-children", &[(file, &m.bytes)])
        {
            found.unwrap();
        }
    }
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

/// Neither the ranges that the rows and the tiles are cut into, nor the scratch space, nor the
/// threads show in the file.
#[test]
fn ranges_scratch_and_threads_change_no_byte() {
    for directed in [false, true] {
        for (name, m) in graphs(directed) {
            for which in [&[1][..], &[4, 1, 2, 3]] {
                let (whole, left) = m.map(which, &Memory::unlimited());
                // A range for each row, a few, and one.
                for (bytes, threads) in [(1, 1), (1, 4), (3000, 1), (3000, 16), (1 << 30, 4)] {
                    let mut scratch = Mem::new(Vec::new());
                    let built = m.asked(which, |request| {
                        let memory = Memory::unlimited();
                        let mut plan = Plan::new(request, &memory, threads).unwrap();
                        assert_eq!((plan.scratch, plan.ranges), (0, 1), "{name}");
                        (plan.scratch, plan.ranges) = (u64::MAX, 2);
                        let names = plan.stages[0].part > bytes;
                        for stage in &mut plan.stages {
                            stage.part = stage.part.min(bytes);
                        }
                        let mut sink = Mem::new(Vec::new());
                        let threads = NonZeroUsize::new(threads).unwrap();
                        let made = par::with_threads(threads, || {
                            build(request, &memory, &plan, &mut sink, Some(&mut scratch)).unwrap()
                        });
                        (sink.into_inner(), made.unwrap(), names)
                    });
                    let what = format!("{name}, directed {directed}, {bytes} bytes, {threads}");
                    assert!(built.0 == whole && built.1 == left, "{what}");
                    let rows = m.graph.pairs.iter().any(|p| p.u != p.v);
                    assert_eq!(!scratch.is_empty(), rows || built.2, "{what}");
                }
            }
        }
    }
}

/// A graph whose links do not fit the least memory: the plan cuts them, and one byte less than
/// the least is refused before anything is held or written.
#[test]
fn a_build_stays_within_its_plan_and_its_budget() {
    let n = tier().pick(4_000, 8_000, 40_000);
    let rows = random(n, 80 * n, 11);
    let partition: Vec<_> = (0..n).map(|v| v % 40).collect();
    for (directed, which) in [(false, &[1][..]), (true, &[4, 1, 2])] {
        let graph = Graph::new(n, directed, &rows);
        let m = Mapped::new(graph, Some(partition.clone()), &MapOptions::default());
        let (whole, _) = m.map(which, &Memory::unlimited());
        for workers in [1, 4] {
            m.asked(which, |request| {
                let least = least(request, workers);
                let within = |budget| Memory::from(Arc::new(Budget::new(budget)));
                Plan::new(request, &within(least - 1), workers).unwrap_err();
                // The links are in the memory as soon as they have their room.
                let planned = |budget| Plan::new(request, &within(budget), workers).unwrap();
                let held = links(&mut planned(u64::MAX)).bytes();
                assert_eq!(planned(held).ranges, 1);
                assert!(planned(held - 1).ranges > 1);
                for budget in [least, least + 300_000, u64::MAX] {
                    let ledger = Arc::new(Budget::new(budget));
                    let memory = Memory::from(ledger.clone());
                    let plan = Plan::new(request, &memory, workers).unwrap();
                    let what = format!("directed {directed}, {workers} threads: {plan:?}");
                    assert_eq!(ledger.peak(), 0, "{what}");
                    assert!(plan.peak() <= budget, "{what}");
                    let (mut sink, mut scratch) = (Mem::new(vec![]), Mem::new(vec![]));
                    let threads = NonZeroUsize::new(workers).unwrap();
                    let made = par::with_threads(threads, || {
                        build(request, &memory, &plan, &mut sink, Some(&mut scratch))
                    });
                    made.unwrap().unwrap_or_else(|e| panic!("{e}: {what}"));
                    assert!(ledger.peak() <= plan.peak(), "{}: {what}", ledger.peak());
                    assert_eq!(ledger.used(), 0, "{what}");
                    let tight = budget < u64::MAX;
                    assert_eq!([plan.ranges > 1, scratch.len() > 0], [tight; 2], "{what}");
                    if tight {
                        let none = build(
                            request,
                            &memory,
                            &plan,
                            &mut Mem::new(vec![]),
                            None::<&mut Mem>,
                        );
                        let said = none.unwrap_err().to_string();
                        assert!(said.contains("none is given"), "{said}: {what}");
                    }
                    assert!(scratch.len() <= plan.scratch, "{}: {what}", scratch.len());
                    // And no plan asks for much more than the build takes. The bounds are the
                    // largest of these ratios, rounded up: a plan that counts twice the links, the
                    // threads or what waits passes the first, and one that counts twice the runs,
                    // the columns or the outer rows of the scratch space the second.
                    assert!(
                        2 * plan.peak() <= 3 * ledger.peak(),
                        "{}: {what}",
                        ledger.peak()
                    );
                    assert!(
                        6 * plan.scratch <= 7 * scratch.len(),
                        "{}: {what}",
                        scratch.len()
                    );
                    assert!(sink.into_inner() == whole, "{what}");
                }
            });
        }
    }
}

/// The stage of the links.
fn links(plan: &mut Plan) -> &mut Stage {
    let mut stages = plan.stages.iter_mut();
    stages.find(|stage| stage.name == "links").unwrap()
}

/// A community may be one leaf, at any size: here a star. Its build stays in the least budget,
/// its tiles leave out no node and none has more bytes than a tile can have
/// (`docs/spec/egmap.md` § 3), and its name is that of the hub. A builder that gives a thread a
/// whole leaf, or takes a bound of the nodes of one, fails here.
#[test]
fn a_leaf_of_any_size_is_built_within_the_plan() {
    let n = tier().pick(100_001, 100_001, 1_000_001);
    // On the directed graph each list has one entry, and the hub is in all of them: its row holds
    // all that the lists do. With so many nodes, on one thread, it is what the least budget is for,
    // and the part of the links is that row: 8 bytes a neighbour, of which a file without the
    // statistics of its lists may have as many as nodes, and one more; and its start, its end and
    // their number.
    for (directed, n, workers) in [(false, n, 4), (true, 3 * n, 1)] {
        let star: Vec<_> = (1..n)
            .map(|v| if directed { (v, 0, 1) } else { (0, v, 1) })
            .collect();
        let m = Mapped::new(Graph::new(n, directed, &star), None, &MapOptions::default());
        let file = m.asked(&[1], |request| {
            let ledger = Arc::new(Budget::new(least(request, workers)));
            let memory = Memory::from(ledger.clone());
            let mut plan = Plan::new(request, &memory, workers).unwrap();
            let row = 8 * u64::from(n + 1) + 20;
            assert!(!directed || links(&mut plan).part == row, "{row}: {plan:?}");
            let (mut sink, mut scratch) = (Mem::new(vec![]), Mem::new(vec![]));
            let made = par::with_threads(NonZeroUsize::new(workers).unwrap(), || {
                build(request, &memory, &plan, &mut sink, Some(&mut scratch))
            });
            made.unwrap().unwrap();
            assert!(ledger.peak() <= plan.peak(), "{}: {plan:?}", ledger.peak());
            sink.into_inner()
        });
        let map = open(file).unwrap();
        map.verify(&bounded()).unwrap();
        assert_eq!((map.info().nodes, map.info().regions), (n.into(), 2));
        assert_eq!(map.metadata().undrawn_nodes, 0);
        let all = tiles(&map);
        let most = all.iter().map(|t| t.encode().unwrap().len()).max();
        assert!(most.unwrap() <= 1_021_946, "a tile of {most:?} bytes");
        let first = &all[0];
        let names = first
            .regions
            .iter()
            .map(|g| &first.strings[g.name as usize][..]);
        assert_eq!(names.collect::<Vec<_>>(), [short(&name(0))]);
    }
}

/// A build through a scratch space, whose operations and those of the map `faults` counts: what
/// it gives, and what is in the map file then.
fn faulty<S: ByteSource + Sync>(
    request: &Request<'_, S>,
    faults: &Arc<Faults>,
) -> (Result<Vec<LeftOut>, BuildError>, Vec<u8>) {
    let memory = Memory::unlimited();
    let mut plan = match Plan::new(request, &memory, 1) {
        Ok(plan) => plan,
        Err(e) => return (Err(e), Vec::new()),
    };
    (plan.scratch, plan.ranges) = (u64::MAX, 2);
    plan.stages[0].part = 0;
    links(&mut plan).part = 5000;
    let [mut sink, mut scratch] =
        [0; 2].map(|_| Faulty::sharing(Mem::new(Vec::new()), Arc::clone(faults)));
    let made = build(request, &memory, &plan, &mut sink, Some(&mut scratch));
    (made, sink.into_inner().into_inner())
}

/// A stop at any point, and a write or a read that fails in the map, the scratch space or the
/// graph, is an error, and what it leaves is no map; then a build gives the whole one.
#[test]
fn a_stop_or_a_failure_at_any_point_leaves_no_map() {
    let m = Mapped::new(Graph::new(60, true, &random(60, 150, 5)), None, &small());
    let (m, label) = (colourful(m, 1), by("word", 1));
    let which = &[4, 1][..];
    let layers = ["count", "word"].map(of_column);
    let asked = |stop: &(dyn Fn() -> bool + Sync), faults: &Arc<Faults>| {
        m.asked(which, |request| {
            let request = Request {
                layers: &layers,
                label: Some(&label),
                stop,
                ..*request
            };
            faulty(&request, faults)
        })
    };
    let whole = asked(&|| false, &Faults::new(FaultPlan::NONE)).1;
    assert!(open(whole.clone()).unwrap().metadata().layers.len() == 2);

    let asks = AtomicU64::new(0);
    let never = AtomicU64::new(u64::MAX);
    let stopped = |at: &AtomicU64| {
        let stop = || asks.fetch_add(1, Relaxed) >= at.load(Relaxed);
        asked(&stop, &Faults::new(FaultPlan::NONE))
    };
    assert!(stopped(&never).1 == whole);
    let all = asks.load(Relaxed);
    assert!(all > 100, "{all} times");
    for at in 0..all {
        asks.store(0, Relaxed);
        let (made, left) = stopped(&AtomicU64::new(at));
        assert!(matches!(made, Err(BuildError::Stopped)), "{at}: {made:?}");
        assert_eq!(asks.load(Relaxed), at + 1, "it goes on after a stop");
        assert!(open(left).is_err(), "a map after a stop at {at}");
    }

    let clean = Faults::new(FaultPlan::NONE);
    assert!(asked(&|| false, &clean).1 == whole);
    assert!(clean.ops() > 50, "{} operations", clean.ops());
    for k in 0..clean.ops() {
        let faults = Faults::new(FaultPlan::at(k));
        let (made, left) = asked(&|| false, &faults);
        let failed = matches!(
            made,
            Err(BuildError::Map(EgmapError::Write(_) | EgmapError::Read(_)))
        );
        assert!(failed, "operation {k}, {:?}: {made:?}", faults.failed());
        // The last operation makes the head durable, after all that it points to.
        let last = k + 1 == clean.ops();
        assert!(last || open(left).is_err(), "a map after a failure at {k}");
    }
}

/// A graph file whose bytes are not in memory gives the same map, and a read of it that fails
/// is an error.
#[test]
fn a_graph_that_is_read_gives_the_same_map() {
    // Each pair once: how often a pair repeats is read from memory.
    let mut rows = random(300, 900, 5);
    rows.sort_unstable_by_key(|&(u, v, _)| (u.min(v), u.max(v)));
    rows.dedup_by_key(|&mut (u, v, _)| (u.min(v), u.max(v)));
    let m = Mapped::new(Graph::new(300, false, &rows), None, &small());
    let whole = m.map(&[1], &Memory::unlimited()).0;
    let built = |faults: &Arc<Faults>, from: u64| {
        let source = MemorySource::new(&m.bytes[..]);
        let source = Faulty::sharing(source, Arc::clone(faults));
        let memory = Memory::unlimited();
        m.asked_of(&source, &[1], |request| {
            // The test reads the index itself.
            assert_eq!(faults.ops(), from);
            let plan = Plan::new(request, &memory, 1)?;
            let mut sink = Mem::new(Vec::new());
            build(request, &memory, &plan, &mut sink, None::<&mut Mem>)?;
            Ok::<_, BuildError>(sink.into_inner())
        })
    };
    let clean = Faults::new(FaultPlan::NONE);
    let source = MemorySource::new(&m.bytes[..]);
    m.asked_of(&Faulty::sharing(source, Arc::clone(&clean)), &[1], |_| ());
    let from = clean.ops();
    let clean = Faults::new(FaultPlan::NONE);
    assert!(built(&clean, from).unwrap() == whole);
    assert!(clean.ops() > from + 20, "{} reads", clean.ops() - from);
    for k in from..clean.ops() {
        let made = built(&Faults::new(FaultPlan::at(k)), from);
        assert!(
            matches!(made, Err(BuildError::Graph(_))),
            "read {k}: {made:?}"
        );
    }
}

/// A sum past its type is found by the build where the stored measure has none: both directions
/// between two nodes, between two siblings, and between a region and one of its outer row. The
/// map is then the one without that measure, which the build names.
#[test]
fn a_measure_with_a_sum_past_its_type_is_left_out_and_named() {
    // Its fee is 6 · 10^37, and no sum of the type has 10^38.
    const HALF: i64 = 1_800_000_000_000_000_000;
    let nodes = [(0, 1, HALF), (1, 0, HALF), (2, 3, -HALF), (3, 2, -HALF)];
    let siblings = [(0, 2, HALF), (3, 1, HALF), (0, 4, -HALF), (5, 1, -HALF)];
    // Nodes 0 to 19 in two parts of one community, 20 in another.
    let mut outer = vec![
        (0, 20, HALF),
        (20, 1, HALF),
        (10, 20, -HALF),
        (20, 11, -HALF),
    ];
    for part in [0, 10] {
        let pairs = (part..part + 10).flat_map(|u| (u + 1..part + 10).map(move |v| (u, v, 0)));
        outer.extend(pairs);
    }
    let two = |n: u32| (0..n).map(|v| v / 2).collect::<Vec<_>>();
    let cases = [
        ("nodes", 4, &nodes[..], (0..4).collect()),
        ("siblings", 6, &siblings[..], two(6)),
        ("outer", 21, &outer[..], (0..21).map(|v| v / 20).collect()),
    ];
    for (name, n, rows, partition) in cases {
        let o = MapOptions {
            leaf: 10,
            ..small()
        };
        let m = Mapped::new(Graph::new(n, true, rows), Some(partition), &o);
        let (with, left) = m.map(&[3, 4], &Memory::unlimited());
        let named = [LeftOut {
            what: Asked::Measure(m.counted[3].clone()),
            why: "a sum of it is past its type",
        }];
        assert_eq!(left, named, "{name}");
        let (without, left) = m.map(&[4], &Memory::unlimited());
        assert!(left.is_empty() && with == without, "{name}");
    }
}

/// A stored measure with one region or one pair of siblings more than the map tree is refused: its
/// amounts are of other pairs.
#[test]
fn a_measure_of_another_map_tree_is_refused() {
    let rows = random(50, 90, 2);
    let made = |part: usize| {
        let m = Mapped::new(Graph::new(50, false, &rows), None, &small());
        let events = m.counted[2].clone();
        let m = m.remeasured(&events, |measure| {
            for (name, amounts) in &mut measure.parts {
                if (*name == "matrix") == (part == 1) {
                    let more = |i| amounts.get(i).copied().unwrap_or(1);
                    let len = amounts.len() + 1;
                    *amounts =
                        NodeArray::try_from_fn(&Memory::unlimited(), "amounts", len, more).unwrap();
                }
            }
        });
        m.asked(&[2], |request| {
            let memory = Memory::unlimited();
            let plan = Plan::new(request, &memory, 1).unwrap();
            let mut sink = Mem::new(Vec::new());
            build(request, &memory, &plan, &mut sink, None::<&mut Mem>).map(drop)
        })
    };
    for part in [0, 1] {
        let said = made(part).unwrap_err().to_string();
        assert!(
            said.ends_with("a stored measure of another map tree"),
            "{said}"
        );
    }
}

/// The layer of the column `name` of the nodes.
fn of_column(name: &str) -> Layer<'_> {
    Layer {
        title: name,
        unit: None,
        from: LayerFrom::Column(name),
    }
}

/// `m` with a column of numbers, `count`, and one of 40 texts, `word`, whose `k` most common ones
/// are stored for each region. Each ninth node has no value.
fn colourful(m: Mapped, k: u32) -> Mapped {
    let n = m.graph.n;
    let count = |v: u32| (v % 9 > 0).then(|| i64::from(v));
    let word = |v: u32| (v % 9 > 0).then(|| format!("a word {}", v % 40));
    let m = m.with(|w| {
        Rows::I64((0..n).map(count).collect()).of_nodes(w, "count", ColumnType::Int64);
        Rows::Text((0..n).map(word).collect()).of_nodes(w, "word", TEXT);
    });
    m.summed_up("word", k)
}

/// An unlimited ledger that keeps the peaks of each stage of a build, by what the plan counts
/// each purpose in: the state, the threads, what the budget cuts, and the directory of the tiles.
/// A stage starts with an array of its own.
#[derive(Default)]
pub struct Stages {
    held: Mutex<(usize, [u64; 4], [[u64; 4]; 8])>,
    /// Whether its arrays are of whole pages.
    paged: bool,
}

fn counted_in(purpose: &str) -> usize {
    match purpose {
        "map threads"
        | "map chunks"
        | "map compression"
        | "map chunk index"
        | "map measures"
        | "map outer tables"
        | "edge-map decode batch"
        | "edge-map nodes" => 1,
        "map links" | "map amounts" | "map rows" | "map runs" | "map tile pairs" => 2,
        "map directory" => 3,
        _ => 0,
    }
}

impl Stages {
    pub fn peaks(&self) -> [[u64; 4]; 8] {
        self.held.lock().unwrap().2
    }
}

impl MemoryAccountant for Stages {
    fn try_reserve(
        &self,
        purpose: &'static str,
        _: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let (stage, held, peaks) = &mut *self.held.lock().unwrap();
        *stage = match purpose {
            "map order" => 1,
            "map layer regions" | "map layer bars" => 2,
            "map events" | "map degrees" => 3,
            "map matrix" => 4,
            "map discs" => 5,
            "map tile pairs" => 6,
            "map metadata" => 7,
            _ => *stage,
        };
        held[counted_in(purpose)] += bytes;
        for (peak, held) in peaks[*stage].iter_mut().zip(held) {
            *peak = (*peak).max(*held);
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, _: MemoryKind, bytes: u64) {
        self.held.lock().unwrap().1[counted_in(purpose)] -= bytes;
    }

    fn available(&self) -> u64 {
        u64::MAX
    }

    fn pages(&self) -> Pages {
        if self.paged {
            everygraph_io::PAGES
        } else {
            Pages::HEAP
        }
    }
}

/// Each stage holds what the plan says, in each of its parts; and the plan counts no array of a
/// region or a node that is not there. The first tree has more regions than nodes, the second few,
/// and the third so many pairs of siblings that the matrix takes more than the table of the tree.
///
/// Of two parts of a stage the plan is not exact. What it has for the stored sibling graph is up to
/// two bytes a region more than its index takes, so that a byte a region too few for the matrix does
/// not fail. And the bytes that the pages of the names of the nodes take follow from what they share,
/// which the plan bounds.
/// Where each array is of whole pages, the plan has room for these.
#[test]
fn each_stage_holds_what_the_plan_says() {
    let n = 4_100;
    let groups = |of: u32| Some((0..n).map(|v| v / of).collect());
    for (leaf, partition) in [(1, None), (n, groups(400)), (n, groups(41))] {
        for directed in [false, true] {
            let rows = random(n, 3 * n, 11);
            let o = MapOptions { leaf, ..small() };
            let m = Mapped::new(Graph::new(n, directed, &rows), partition.clone(), &o);
            let which = if directed { &[4, 2, 1][..] } else { &[1, 2] };
            // Of the first the statistics are the most of its stage, and of the second the bars;
            // the names are found in more than the order takes, and in less.
            let label = by("word", if directed { 1 } else { 20 });
            let m = colourful(m, label.k);
            // Without numbers the bars are the most of the first tree too.
            let layers = &["word", "count"].map(of_column)[..if directed { 1 } else { 2 }];
            for paged in [false, true] {
                let ledger = Arc::new(Stages {
                    paged,
                    ..Stages::default()
                });
                let (plan, map) = m.asked(which, |request| {
                    let request = &Request {
                        layers,
                        label: Some(&label),
                        ..*request
                    };
                    let memory = Memory::new(ledger.clone());
                    let plan = Plan::new(request, &memory, 3).unwrap();
                    let mut sink = Mem::new(Vec::new());
                    build(request, &memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
                    (plan, sink.into_inner())
                });
                let map = open(map).unwrap();
                let regions = map.info().regions;
                // Three bytes for a length, and one for each 7 bits of the step to an id, of which
                // the zooms have a third of 4^17; and one segment and a half.
                let steps = (0..9).map(|k| plan.tiles.min(((1_u64 << 34) / 3) >> (7 * k)));
                let directory = 3 * plan.tiles + steps.sum::<u64>() + (3 << 19);
                assert!(map.tile_count() <= plan.tiles, "{} tiles", plan.tiles);
                // The plan takes each region for a leaf, of which there is a list of 4 bytes each.
                let parents = read_array(&map, "regions.parent");
                let parents: BTreeSet<&[u8; 4]> = parents.as_chunks().0.iter().collect();
                let no_leaves = 4 * parents.len() as u64;
                let peaks = ledger.peaks();
                for (stage, held) in plan.stages.iter().zip(peaks) {
                    let what =
                        format!("{regions} regions, directed {directed}: {held:?}, {stage:?}");
                    let has_tiles = ["tiles", "metadata"].contains(&stage.name);
                    let of_tiles = if has_tiles { directory } else { 0 };
                    let state = stage.state - of_tiles;
                    let planned = [state, stage.workers, stage.part, of_tiles];
                    assert!(held.iter().zip(planned).all(|(&h, p)| h <= p), "{what}");
                    // A byte a region, or an eighth of one a node, too many or too few fails in one of
                    // the trees.
                    let spare = held[0] + no_leaves..held[0] + no_leaves + u64::from(n / 8);
                    let is_exact = !paged && stage.name != "names";
                    assert!(
                        !is_exact || spare.contains(&planned[0]),
                        "{what}: {spare:?}"
                    );
                }
            }
        }
    }
}

/// The tiles and what they hold stay within any room, which they are cut to, and the map is the
/// same: here one that the plan gives only to the tiles of far more nodes. The first tree has the
/// most tiles for a node, and in the second a tile holds the most.
#[test]
fn the_tiles_stay_within_their_room() {
    let n = 4_100;
    for (leaf, partition) in [(1, None), (n, Some((0..n).map(|v| v / 400).collect()))] {
        let graph = Graph::new(n, false, &random(n, 3 * n, 11));
        let m = Mapped::new(graph, partition, &MapOptions { leaf, ..small() });
        let made = |room: Option<u64>| {
            let ledger = Arc::new(Stages::default());
            let map = m.asked(&[1], |request| {
                let memory = Memory::new(ledger.clone());
                let mut plan = Plan::new(request, &memory, 3).unwrap();
                let mut tiles = plan.stages.iter_mut().filter(|stage| stage.name == "tiles");
                let part = &mut tiles.next().unwrap().part;
                *part = room.unwrap_or(*part);
                let mut sink = Mem::new(Vec::new());
                build(request, &memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
                sink.into_inner()
            });
            (map, ledger.peaks()[6][2])
        };
        let (whole, all) = made(None);
        for room in [1 << 13, 1 << 14] {
            let (map, held) = made(Some(room));
            assert!(
                map == whole,
                "{room} bytes for the tiles of a leaf of {leaf}"
            );
            assert!(
                held <= room && room < all,
                "{held} of {room} bytes, or {all}"
            );
        }
    }
}
