// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The bytes of whole graph files, whose hashes are recorded here beside the number of the
//! format that they have.

use std::fmt::Write as _;
use std::num::NonZeroUsize;

use everygraph_core::{Memory, MemorySource};
use everygraph_format::columns::{ColumnSpec, ColumnType};
use everygraph_format::container::{
    Container, Domain, FORMAT, FormatVersion, Provenance, ResultKey, Role, Writer,
};
use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::{self, BuildOptions, Duplicates, GraphOptions, SelfLoops, Silent};
use everygraph_ingest::hooks::open_with_chunk;
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::TextOptions;
use everygraph_oracle::rng::SplitMix64;

/// The number of the format of [`HASHES`].
const NUMBER: FormatVersion = FormatVersion { major: 0, minor: 3 };

/// BLAKE3 of each file of [`files`].
const HASHES: [(&str, &str); 5] = [
    (
        "events",
        "589601b8cfd3d1e87bb96dae8545f36a75267fa776dcdc20fa098224295f8440",
    ),
    (
        "summed",
        "717a7e315379ee40063847197eb7b310672a1b6f4b6a613292f77e8e741bbd64",
    ),
    (
        "collapsed",
        "0bbcbe823a66777d43e2c7d0a1eccf0719133db23138d1e0f18c30867a26000a",
    ),
    (
        "undirected",
        "56d69be3a7abc4a7d1b903f12981d3c689971013cffe1768108ec004673c5ea3",
    ),
    (
        "typed",
        "1fc79c777b23b54b559c6798e2cba6f7a030a241350921c35e203a5b59453709",
    ),
];

type Mem = MemorySource<Vec<u8>>;

/// Rows with repeated pairs, loops, a hub with a long list in both directions, weights and
/// times: `from to w at`, with the node `n` written as `name` says.
fn text(name: impl Fn(u32) -> String) -> String {
    let mut rng = SplitMix64::new(1023);
    let mut text = "from\tto\tw\tat\n".to_owned();
    for i in 0..3_000_u32 {
        let near = rng.below_u32(700);
        let (u, v) = match i % 5 {
            0 => (3, near),
            1 => (near, 3),
            2 => (near, near / 2),
            _ => (near, rng.below_u32(700)),
        };
        let (w, at) = (f64::from(rng.below_u32(64)) / 16.0, rng.below(1_000));
        writeln!(text, "{}\t{}\t{w}\t{at}", name(u), name(v)).unwrap();
    }
    text
}

/// The graph of `text` on `threads` threads, its ends of two types of node or of one, with a
/// stored result of columns and one of typed values.
fn file(text: &str, graph: GraphOptions, types: Option<[&str; 2]>, threads: usize) -> Vec<u8> {
    let options = TextOptions {
        weight: Some("w".into()),
        time: Some("at".into()),
        node_types: types.map(|types| types.map(str::to_owned)),
        ..TextOptions::default()
    };
    // Blocks of a few rows, so that the threads share them.
    let reader = open_with_chunk(MemorySource::new(text.as_bytes()), &options, 512).unwrap();
    let provenance = Provenance {
        engine: "golden".into(),
        parameters: build::parameters(&graph, reader.layout()),
        ..Provenance::default()
    };
    let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
    let (memory, sink) = (Memory::unlimited(), Mem::default());
    let unfinished =
        build::build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
    let (sink, report) = unfinished.commit(provenance).unwrap();

    let mut w = Writer::update(sink).unwrap();
    let key = |operation| ResultKey::new(w.graph_identity().unwrap(), operation, 1, true).unwrap();
    let about = Provenance {
        engine: "golden".into(),
        ..Provenance::default()
    };
    let columns = key("halves")
        .describe(Domain::Nodes, [("half", Role::Value)])
        .unwrap();
    let typed = key("typed");
    let values: Vec<f64> = (0..u32::try_from(report.nodes).unwrap())
        .map(|v| f64::from(v) / 2.0)
        .collect();
    w.begin_result(&columns, &about).unwrap();
    let spec = ColumnSpec::new("half", ColumnType::Float64, report.nodes);
    let mut column = w.result_column(&columns, &spec).unwrap();
    column.write_batch(&[(&values[..]).into()], &[]).unwrap();
    column.finish().unwrap();
    w.add_result(&typed, &about, &values).unwrap();
    w.add_result_part(&typed, "odd", [1_u32, 3, 5]).unwrap();
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// A graph of each form that is stored: every codec of a section is in one of them.
fn files(threads: usize) -> Vec<(&'static str, Vec<u8>)> {
    let numbers = text(|v| (v * 1_000).to_string());
    let words = text(|v| format!("https://example.org/{v}"));
    let graph = |directed, self_loops, duplicates| GraphOptions {
        directed,
        self_loops,
        duplicates,
    };
    let (drop, keep) = (SelfLoops::Drop, SelfLoops::Keep);
    let undirected = graph(false, keep, Duplicates::Events);
    let types = Some(["user", "film"]);
    [
        (
            "events",
            &words,
            graph(true, keep, Duplicates::Events),
            None,
        ),
        ("summed", &numbers, graph(true, drop, Duplicates::Sum), None),
        (
            "collapsed",
            &words,
            graph(true, drop, Duplicates::Collapse),
            None,
        ),
        ("undirected", &numbers, undirected, None),
        ("typed", &numbers, undirected, types),
    ]
    .map(|(name, text, graph, types)| (name, file(text, graph, types, threads)))
    .into()
}

/// The bytes of a graph file change only with the number of the format: a change of a golden
/// file fails here until `FORMAT` goes up by one and the new hashes are recorded with it. And
/// they are a function of the input alone (`docs/spec/eg-container.md` § 5): the sections of
/// every codec, encoded twice at 1 and at 16 threads, are the same bytes.
#[test]
fn a_file_of_other_bytes_has_another_number() {
    let golden = files(1);
    for threads in [1, 16] {
        for ((name, first), (_, again)) in golden.iter().zip(files(threads)) {
            assert!(*first == again, "{name}: other bytes at {threads} threads");
        }
    }
    let mut hashes = Vec::new();
    for (name, bytes) in &golden {
        let report = verify(
            &MemorySource::new(&bytes[..]),
            Depth::Deep,
            &Memory::unlimited(),
        );
        let report = report.unwrap();
        assert!(report.is_intact(), "{name}: {report:?}");
        let listed = Container::open(MemorySource::new(&bytes[..])).unwrap();
        assert_eq!(listed.results().unwrap().len(), 2, "{name}");
        hashes.push((*name, blake3::hash(bytes).to_hex().to_string()));
    }
    let recorded: Vec<_> = HASHES.map(|(name, hash)| (name, hash.to_owned())).into();
    assert!(
        (FORMAT, &hashes) == (NUMBER, &recorded),
        "The golden files have other bytes than those recorded for format {NUMBER}. {} Record \
         these hashes with it: {hashes:#?}",
        if FORMAT == NUMBER {
            "Raise the number of the format, `FORMAT` of crates/everygraph-format/src/container/mod.rs."
        } else {
            "The number of the format is new."
        }
    );
}
