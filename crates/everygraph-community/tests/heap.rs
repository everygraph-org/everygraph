// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Leiden's reservations against the heap they cover, as the counting allocator sees
//! it: a rule that says fewer bytes than its buffers hold is memory outside the ledger.
//! Here, and not only in the no-OOM suite of `everygraph-memtest`, so that a mutant of
//! this crate meets it.
//!
//! Not run under Miri: the counting allocator's `unsafe` is checked in
//! `everygraph-memtest`.

#![cfg(not(miri))]
// The shared test support reads files and sizes plain vectors.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]

mod support;

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use everygraph_community::hierarchy::{self, PairWeight};
use everygraph_community::map::measure::{self, Counted};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{EdgeWeights, Mode, Objective, Options, leiden, leiden_weighted};
use everygraph_core::{Memory, MemorySource, Pages};
use everygraph_fixtures::encoded;
use everygraph_fixtures::file::undirected;
use everygraph_format::adjacency::encode_events;
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_format::verify::Report;
use everygraph_kernels::edge_map::{Raw, Settings};
use support::{Lists, Pairs, Plain, about, sparse_planted};

// The no-OOM suite's counting allocator and ledger, shared, as in `everygraph-format`'s
// `tests/heap.rs`: a global allocator needs `unsafe`, checked under Miri in
// `everygraph-memtest`.
#[path = "../../everygraph-memtest/src/counting.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod counting;
#[path = "../../everygraph-memtest/src/ledger.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod ledger;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// What a run may allocate without a reservation: small vectors of its control flow. A
/// frontier rule 4 B per id short is up to 256 KiB at 2^16 nodes.
const UNRESERVED: u64 = 8 << 10;

/// A graph file being written.
type File = Writer<MemorySource<Vec<u8>>>;

/// The file of a directed graph where some arcs repeat, and the lists of its projection with
/// the numbers of edges of each entry's arcs; the column `w` has the same numbers.
fn with_repeated_arcs(n: u32, pairs: &[(u32, u32)]) -> (Vec<u8>, Lists) {
    let mut arcs = BTreeMap::new();
    for (i, &(u, v)) in pairs.iter().enumerate() {
        *arcs.entry((u, v)).or_insert(0_u64) += 1 + i as u64 % 3;
    }
    let reversed = arcs.iter().map(|(&(u, v), &m)| ((v, u), m)).collect();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    for (scope, arcs) in [("adjacency.in", &reversed), ("adjacency.out", &arcs)] {
        let mut lists = vec![Vec::new(); n as usize];
        for &(u, v) in arcs.keys() {
            lists[u as usize].push(v);
        }
        let (lists, entries) = (encoded(lists, true), arcs.len() as u64);
        let counts = arcs.values().copied();
        let events = encode_events(entries, counts.clone().sum(), counts.clone()).unwrap();
        for (name, kind, bytes) in [
            ("index", Kind::ADJACENCY_INDEX, lists.index.as_bytes()),
            ("data", Kind::ADJACENCY_DATA, &lists.data),
            ("events", Kind::ADJACENCY_EVENTS, &events),
        ] {
            let name = format!("{scope}.{name}");
            w.add_section(&name, kind, bytes, None).unwrap();
        }
        let weights: Vec<f64> = counts.map(|m| m as f64).collect();
        let spec = ColumnSpec::new("w", ColumnType::Float64, entries);
        let scope = format!("{scope}.pair");
        write_column(&mut w, &scope, &spec, &weights[..], None).unwrap();
    }
    let edges = arcs.values().sum::<u64>().to_string();
    let parameters = [
        ("directed", "true"),
        ("self_loops", "keep"),
        ("duplicates", "events"),
        ("counts.edges", &edges),
    ];
    let record = Provenance {
        operation: "ingest".into(),
        parameters: parameters.map(|(k, v)| (k.into(), v.into())).into(),
        ..about()
    };
    let free = Memory::unlimited();
    identity::seal(&mut w, "provenance/ingest", record, true, &free).unwrap();
    w.commit().unwrap();
    let (pairs, weights) = arcs.iter().map(|(&arc, &m)| (arc, m as f64)).unzip();
    let lists = Lists::new(&(n, pairs, weights), true);
    (w.into_sink().into_inner(), lists)
}

/// What a reader of a file may allocate without a reservation: the records of its results.
const OF_THE_FILE: u64 = 24 << 10;

/// Hubs of 64, 128, … 32,768 and 40,000 neighbours among 60,000 nodes, by increasing
/// degree: a table that grew with its rows would grow for each, and the last has more keys
/// than a worker's table holds.
fn growing_hubs() -> Pairs {
    let (n, mut pairs) = sparse_planted(200, 300, 4, 1, 5);
    let degrees = (6..16).map(|bits| 1 << bits).chain([40_000]);
    for (hub, degree) in (0..).zip(degrees) {
        pairs.extend((0..degree).map(|i| (hub, 100 + i)));
    }
    (n, pairs)
}

/// The options of each run, by name: both modes.
fn runs() -> Vec<(&'static str, Options)> {
    let of = |mode| Options {
        mode,
        ..Options::default()
    };
    vec![
        ("deterministic", of(Mode::Deterministic)),
        ("fast", of(Mode::Fast)),
    ]
}

/// Leiden, in each mode, holds no heap beyond its reservations at any phase, on a graph
/// of 2^16 nodes, where the frontiers it filters (`level/schedule.rs`, `take`) are the
/// largest buffers sized by a rule of their own, and on one whose hubs ask for tables of
/// every size. In a scope of the counting allocator on a pool of one
/// thread, which counts only that pool's thread: Leiden starts no thread of its own,
/// and a thread outside the run that first allocates while a joining scope is open
/// would count in it.
#[test]
fn leiden_holds_no_heap_beyond_its_reservations() {
    let graphs = [sparse_planted(256, 256, 8, 2, 7), growing_hubs()];
    let graphs = graphs.map(|(n, pairs)| Plain::from_pairs(n, &pairs));
    counting::scope_of_pool(NonZeroUsize::MIN, || {
        for (graph, lists) in graphs.iter().enumerate() {
            let csr = lists.csr();
            for (name, options) in runs() {
                let ledger = Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
                let memory = Memory::from(Arc::clone(&ledger));
                counting::start();
                let communities = leiden(&csr, &memory, Settings::default(), &options).unwrap();
                for (phase, bytes) in counting::untracked_by_phase() {
                    assert!(
                        bytes <= UNRESERVED,
                        "graph {graph}, {name}: {bytes} B beyond the ledger in {phase:?}"
                    );
                }
                drop(communities);
            }
        }
    });
}

/// The writing of a hierarchy, with weights and without, holds no heap beyond its reservations: the
/// lists of a window, and those of its weights, are the largest buffers sized by a rule of their
/// own. The graph is random and its communities have two nodes or three, so the window is long.
#[test]
fn a_hierarchy_being_stored_holds_no_heap_beyond_its_reservations() {
    let (n, pairs) = sparse_planted(1, 1 << 13, 120, 0, 7);
    let lists = Plain::from_pairs(n, &pairs);
    let (csr, settings, free) = (lists.csr(), Settings::default(), Memory::unlimited());
    let options = Options {
        objective: Objective::Cpm,
        ..Options::default()
    };
    let mut graph = undirected(&lists.offsets, &lists.targets);
    graph.commit().unwrap();
    let of = graph.graph_identity().unwrap();
    // Both entries of a pair have its weight.
    let ends = (0..n).zip(lists.offsets.windows(2));
    let from = ends.flat_map(|(u, at)| (at[0]..at[1]).map(move |_| u));
    let ends = from.zip(&lists.targets);
    let fine: Vec<f64> = ends
        .map(|(u, &v)| 1.0 + f64::from((u + v) % 1021) / 1021.0)
        .collect();
    let graph = graph.into_sink().into_inner();
    // With weights also the exact sums of at most 64 parts of the column.
    for (what, weights, most) in [
        ("without weights", EdgeWeights::Unit, OF_THE_FILE),
        (
            "with weights",
            EdgeWeights::Pairs(&fine),
            OF_THE_FILE + (36 << 10),
        ),
    ] {
        let found = leiden_weighted(&csr, weights, &free, settings, &options).unwrap();
        assert!(found.count > n / 4, "{what}: {}", found.count);
        let key = match weights {
            EdgeWeights::Unit => hierarchy::key(of, &options),
            _ => hierarchy::weighted_key(of, &options, PairWeight::Edges),
        };
        let key = key.unwrap();
        // The file has all its room before the count.
        let mut file = Vec::with_capacity(graph.len() + (32 << 20));
        file.extend_from_slice(&graph);
        let file = Mutex::new(Some(file));
        counting::scope_of_pool(NonZeroUsize::MIN, || {
            let ledger = Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
            let memory = Memory::from(Arc::clone(&ledger));
            let file = file.lock().unwrap().take().unwrap();
            let mut w = Writer::update(MemorySource::new(file)).unwrap();
            let g = (&csr, weights);
            counting::start();
            hierarchy::store_weighted(&mut w, &key, &about(), g, &memory, settings, &found)
                .unwrap();
            for (phase, bytes) in counting::untracked_by_phase() {
                assert!(
                    bytes <= most,
                    "{what}: {bytes} B beyond the ledger in {phase:?}"
                );
            }
        });
    }
}

/// The checks of a stored hierarchy and of a map tree, and a measure of the tree, hold no
/// heap beyond their reservations: an index or the weights of a quotient graph, of the
/// sibling graph or of the graph itself, read outside the ledger, fail here.
#[test]
fn what_reads_stored_communities_holds_no_heap_beyond_its_reservations() {
    let (n, pairs) = sparse_planted(1 << 14, 8, 4, 2, 7);
    let lists = Plain::from_pairs(n, &pairs);
    let (csr, settings, free) = (lists.csr(), Settings::default(), Memory::unlimited());
    let options = MapOptions::default();
    let written = |store: &dyn Fn(&mut File)| {
        let mut w = undirected(&lists.offsets, &lists.targets);
        store(&mut w);
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    let graph = undirected(&lists.offsets, &lists.targets).graph_identity();
    let graph = graph.unwrap();
    let found = leiden(&csr, &free, settings, &options.leiden).unwrap();
    let key = hierarchy::key(graph, &options.leiden).unwrap();
    let with_hierarchy = written(&|w| {
        hierarchy::store(w, &key, &about(), &csr, &free, settings, &found).unwrap();
    });
    let ones = vec![1.0; lists.targets.len()];
    let weighted = (&csr, EdgeWeights::Pairs(&ones));
    let key = hierarchy::weighted_key(graph, &options.leiden, PairWeight::Edges).unwrap();
    let with_weights = written(&|w| {
        let (g, run) = (weighted, &options.leiden);
        let found = leiden_weighted(g.0, g.1, &free, settings, run).unwrap();
        hierarchy::store_weighted(w, &key, &about(), g, &free, settings, &found).unwrap();
    });
    let partition: Vec<u32> = found.membership.iter().copied().collect();
    let tree = map::build(&csr, &free, settings, &partition, &options).unwrap();
    let key = map::key(graph, &options).unwrap();
    let with_map = written(&|w| {
        map::store(w, &key, &about(), &csr, &free, settings, &tree).unwrap();
    });
    let (repeated, projection) = with_repeated_arcs(n, &pairs);
    let csr = Raw::new(&projection.offsets, &projection.targets).unwrap();
    let (out, inn) = (&projection.out[..], &projection.inn[..]);
    let g = (&csr, EdgeWeights::Directed { out, inn });
    let mut directions = MapOptions::default();
    directions.leiden.use_direction = true;
    let with_directions = |weight: PairWeight<'_>| {
        let mut w = Writer::update(MemorySource::new(repeated.clone())).unwrap();
        let mut about = about();
        let file = Container::open(w.sink()).unwrap();
        about.inputs.extend(weight.input(&file).unwrap());
        drop(file);
        let (of, run) = (w.graph_identity().unwrap(), &directions.leiden);
        let found = leiden_weighted(g.0, g.1, &free, settings, run).unwrap();
        let key = hierarchy::weighted_key(of, run, weight).unwrap();
        hierarchy::store_weighted(&mut w, &key, &about, g, &free, settings, &found).unwrap();
        let partition: Vec<u32> = found.membership.iter().copied().collect();
        let tree = map::build_weighted(g, &free, settings, &partition, &directions).unwrap();
        let key = map::weighted_key(of, &directions, weight).unwrap();
        map::store_weighted(&mut w, &key, &about, g, &free, settings, &tree).unwrap();
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    let by_edges = with_directions(PairWeight::Edges);
    let by_column = with_directions(PairWeight::Column("w"));

    let held = |what: &str, work: &(dyn Fn(&Memory) + Sync)| {
        counting::scope_of_pool(NonZeroUsize::MIN, || {
            let ledger = Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
            let memory = Memory::from(Arc::clone(&ledger));
            counting::start();
            work(&memory);
            for (phase, bytes) in counting::untracked_by_phase() {
                assert!(
                    bytes <= OF_THE_FILE,
                    "{what}: {bytes} B beyond the ledger in {phase:?}"
                );
            }
        });
    };
    for (what, bytes) in [
        ("hierarchy", &with_hierarchy),
        ("weighted hierarchy", &with_weights),
        ("map", &with_map),
        ("repeated arcs", &by_edges),
        ("column", &by_column),
    ] {
        let source = MemorySource::new(&bytes[..]);
        let file = Container::open(&source).unwrap();
        held(what, &|memory| {
            let mut report = Report::default();
            hierarchy::check(&file, memory, &mut report).unwrap();
            assert!(
                report.problems.is_empty() && report.unchecked.is_empty(),
                "{report:?}"
            );
        });
    }
    let source = MemorySource::new(&with_map[..]);
    let file = Container::open(&source).unwrap();
    let tree = StoredMap::find(&file, &key).unwrap().unwrap();
    held("measure", &|memory| {
        measure::measure(&file, &tree, &Counted::Events, memory, settings).unwrap();
    });
}
