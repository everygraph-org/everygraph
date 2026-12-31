// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build against the oracle's projection, on every graph of the CI corpus under
//! every option, with integer and text identifiers; the same bytes at any thread count
//! and any budget, in memory and with spills; an input that changes between passes,
//! refusals and write failures that leave no graph behind.

use crate::support;

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use everygraph_core::{Budget, ByteSink, ByteSource, Memory, MemorySource, Rounding, par};
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_format::container::{
    Container, GraphIdentity, Provenance, ResultKey, Writer, compact,
};
use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::*;
use everygraph_ingest::hooks::{
    BUILD_TUNING, BuildTuning, TEXT_TUNING, add_tuned, build_tuned, key_hash, open_tuned,
    open_with_chunk, transpose_blocks,
};
use everygraph_ingest::ids::{IdColumnType, KeyKind, MemoryScratch};
use everygraph_ingest::parquet::{Files, ParquetError, ParquetOptions, ParquetTable};
use everygraph_ingest::table::EdgeTable as _;
use everygraph_ingest::text::{
    Delimiter, Header, IdType, Missing, Remarks, TextError, TextOptions, TextReader,
};
use everygraph_oracle::corpus::{Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{self as oracle_graph, Graph};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::tier::tier;
use support::build::{
    FailingSink, SMALL, SPILLING, all_options, read_back, section_of, transposed,
};
use support::parquet::{Ids, Table, Values, Writing, columns, wide};
use support::{Changing, text_of};

/// How one test build runs.
#[derive(Clone, Copy)]
struct Run<'t> {
    graph: GraphOptions,
    ids: IdType,
    budget: u64,
    chunk: usize,
    tuning: &'t BuildTuning,
    threads: usize,
    in_adjacency: bool,
    /// Whether the text is read in the blocks and batches of the product, whatever `chunk`.
    product: bool,
}

impl Run<'static> {
    fn new(graph: GraphOptions) -> Self {
        Self {
            graph,
            ids: IdType::Integer,
            budget: 1 << 30,
            chunk: 64,
            tuning: &BUILD_TUNING,
            threads: 8,
            in_adjacency: true,
            product: false,
        }
    }
}

impl Run<'_> {
    fn text_options(&self) -> TextOptions {
        TextOptions {
            delimiter: Delimiter::Byte(b'\t'),
            ids: self.ids,
            ..TextOptions::default()
        }
    }

    /// Builds from `source` into `sink`, and commits.
    fn build_into<S: ByteSource + Sync, K: ByteSink + Send + Sync>(
        &self,
        source: S,
        sink: K,
        progress: &dyn Progress,
    ) -> Result<(K, Report), BuildError> {
        let reader = if self.product {
            open_tuned(source, &self.text_options(), TEXT_TUNING)
        } else {
            open_with_chunk(source, &self.text_options(), self.chunk)
        }
        .unwrap();
        let memory = Memory::from(Arc::new(Budget::new(self.budget)));
        let mut options = BuildOptions::new(self.graph, NonZeroUsize::new(self.threads).unwrap());
        options.in_adjacency = self.in_adjacency;
        if self.ids == IdType::String {
            // Text that looks like integers is kept as text, as `--ids string` does.
            options.ids.kind = Some(KeyKind::Bytes);
        }
        let unfinished = build_tuned(
            &reader,
            &options,
            &memory,
            &MemoryScratch,
            sink,
            progress,
            self.tuning,
        )?;
        unfinished.commit(Provenance {
            engine: "everygraph test".into(),
            ..Provenance::default()
        })
    }

    /// The bytes of the graph built from `text`, and its report.
    fn bytes(&self, text: &[u8]) -> Result<(Vec<u8>, Report), BuildError> {
        let (sink, report) = self.build_into(
            MemorySource::new(text),
            MemorySource::new(Vec::new()),
            &Silent,
        )?;
        Ok((sink.into_inner(), report))
    }
}

fn oracle_semantics(graph: GraphOptions) -> oracle_graph::Semantics {
    oracle_graph::Semantics {
        self_loops: match graph.self_loops {
            SelfLoops::Drop => oracle_graph::SelfLoops::Drop,
            SelfLoops::Keep => oracle_graph::SelfLoops::Keep,
        },
        duplicates: match graph.duplicates {
            Duplicates::Events => oracle_graph::Duplicates::Events,
            Duplicates::Collapse => oracle_graph::Duplicates::Collapse,
            Duplicates::Sum => oracle_graph::Duplicates::Sum,
        },
    }
}

/// Graph order: sorted integers, or text in the order the rows first name it.
fn graph_order(g: &Graph, ids: IdType) -> Vec<String> {
    let mut seen = Vec::new();
    for (&u, &v) in g.src.iter().zip(&g.dst) {
        seen.extend([u, v]);
    }
    if ids == IdType::String {
        let mut known = std::collections::HashSet::new();
        seen.retain(|v| known.insert(*v));
    } else {
        seen.sort_unstable();
        seen.dedup();
    }
    seen.iter().map(u32::to_string).collect()
}

/// Builds `g` and compares the stored graph and the report with the oracle's
/// projection of the same rows.
fn compare_with_oracle(g: &Graph, run: &Run<'_>) {
    let graph = run.graph;
    let mut g = g.clone();
    g.semantics = oracle_semantics(graph);
    let projection = Projection::new(&g);
    let (bytes, report) = run
        .bytes(&text_of(&g))
        .unwrap_or_else(|e| panic!("{}: {e}", g.name));
    // The file passes the deep check of `everygraph verify`.
    let verified = everygraph_format::verify::verify(
        &MemorySource::new(&bytes[..]),
        everygraph_format::verify::Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    assert!(
        verified.problems.is_empty(),
        "{}: {:?}",
        g.name,
        verified.problems
    );
    let stored = read_back(&bytes);
    assert_eq!(stored.keys, graph_order(&g, run.ids), "{}", g.name);

    // An adjacency holds events under "events" alone; the identity covers the multiplicity
    // under "sum" too, where the column `edges` holds it.
    let events = graph.duplicates == Duplicates::Events;
    let counted = graph.duplicates != Duplicates::Collapse;
    let id_of: BTreeMap<&str, u32> = (0..).zip(&stored.keys).map(|(i, k)| (&**k, i)).collect();
    let mut oracle_lists = Vec::with_capacity(stored.keys.len());
    for (id, key) in stored.keys.iter().enumerate() {
        let v: usize = key.parse().unwrap();
        let mut rows: Vec<(String, u64)> = projection
            .out
            .range(v)
            .map(|e| {
                let target = projection.out.targets[e].to_string();
                (target, projection.out.multiplicity[e])
            })
            .collect();
        if graph.self_loops == SelfLoops::Keep && projection.loops[v] > 0 {
            rows.push((key.clone(), projection.loops[v]));
        }
        let with = |kept: bool| {
            let m = |m| if kept { m } else { 1 };
            rows.iter().map(|(k, n)| (k.clone(), m(*n))).collect()
        };
        let mut expected: Vec<(String, u64)> = with(events);
        expected.sort_unstable();
        let mut got: Vec<(String, u64)> = stored.lists[id]
            .iter()
            .map(|&(t, m)| (stored.keys[usize::try_from(t).unwrap()].clone(), m))
            .collect();
        // Lists are in increasing internal id; compare them as sets of keys.
        assert!(stored.lists[id].windows(2).all(|w| w[0].0 < w[1].0));
        got.sort_unstable();
        assert_eq!(got, expected, "{}: node {key}", g.name);
        let expected: Vec<(String, u64)> = with(counted);
        let mut list: Vec<(u32, u64)> = expected.iter().map(|(k, m)| (id_of[&**k], *m)).collect();
        list.sort_unstable();
        oracle_lists.push(list);
    }
    // The graph identity is the oracle's: spec § 6 over the projection's lists, in the
    // order of the ids the build gave.
    let identity =
        everygraph_oracle::identity::graph_identity(graph.directed, &oracle_lists, |b| {
            *blake3::hash(b).as_bytes()
        });
    assert_eq!(
        stored.parameters["graph"],
        GraphIdentity::from_bytes(identity).to_string(),
        "{}",
        g.name
    );

    // The report: the oracle's, but for nodes that appear in no row.
    let absent = u64::from(projection.n) - u64::try_from(stored.keys.len()).unwrap();
    let mut oracle = projection.report();
    *oracle.get_mut("counts.nodes").unwrap() -= absent;
    *oracle.get_mut("counts.isolates").unwrap() -= absent;
    // What only a text has: there is nothing to say of these.
    for key in [
        "comments",
        "leading_zeros",
        "not_utf8",
        "rounded_weights",
        "truncated_times",
    ] {
        oracle.insert(format!("counts.{key}"), 0);
    }
    let ours: BTreeMap<String, u64> = report.counts().into_iter().collect();
    assert_eq!(ours, oracle, "{}", g.name);
    assert_eq!(
        report.rows,
        report.rejected
            + report.dropped_self_loops
            + report.dropped_duplicates
            + report.merged
            + report.edges
    );
    assert_eq!(report.edges, report.pairs + report.repeated);
    for (key, value) in report.counts() {
        assert_eq!(stored.parameters[&key], value.to_string());
    }

    // A directed graph holds its in-adjacency: the transpose of the out-adjacency,
    // multiplicities included.
    assert_eq!(report.in_adjacency, g.directed, "{}", g.name);
    if g.directed {
        let inn = stored.in_lists.as_ref().expect("an in-adjacency");
        assert!(
            *inn == transposed(&stored.lists),
            "{}: not the transpose",
            g.name
        );
    } else {
        assert!(stored.in_lists.is_none(), "{}", g.name);
    }
    let deep = verify(
        &MemorySource::new(&bytes[..]),
        Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    assert!(deep.is_intact(), "{}: {:?}", g.name, deep.problems);
    assert_eq!(deep.adjacencies.len(), 1 + usize::from(g.directed));
    // Each adjacency has its statistics, which the deep check counted again.
    assert!(section_of(&bytes, OUT_STATS).is_some(), "{}", g.name);
    assert_eq!(
        section_of(&bytes, IN_STATS).is_some(),
        g.directed,
        "{}",
        g.name
    );

    // A .events section exactly when a stored pair has more than one event, and then
    // its multiplicities add up to the events of the adjacency.
    let repeats = stored.lists.iter().flatten().any(|&(_, m)| m > 1);
    assert_eq!(stored.events_section, repeats, "{}", g.name);
    assert!(!repeats || events);
    let stored_events: u64 = stored.lists.iter().flatten().map(|&(_, m)| m).sum();
    if events {
        let loops = report.self_loops;
        let expected = if g.directed {
            report.edges
        } else {
            2 * report.edges - loops
        };
        assert_eq!(stored_events, expected, "{}", g.name);
    }
}

/// Every graph of the CI corpus, under every `self_loops` × `duplicates` option, in
/// memory: the stored lists and multiplicities and the report are the oracle's.
#[test]
fn the_ci_corpus_is_stored_as_the_oracle_projects_it() {
    for spec in specs(Tier::Ci) {
        let g = generate(&spec);
        for graph in all_options(g.directed) {
            compare_with_oracle(&g, &Run::new(graph));
        }
    }
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(tier().pick(2, 16, 16)))]

    /// Rows in no order, as many as a batch of the product holds, one more and one fewer, and
    /// the same around 1,024, are stored as the oracle projects them. It fails when a row of a
    /// batch of that size takes an identifier of another.
    #[test]
    fn batches_of_every_size_are_stored_as_the_oracle_projects_them(
        seed in proptest::num::u64::ANY,
        n in 2..3_000_u32,
        directed in proptest::bool::ANY,
        ids in proptest::sample::select(vec![IdType::Integer, IdType::String]),
    ) {
        let batch = TEXT_TUNING.piece_rows;
        for rows in [1, 1_023, 1_024, 1_025, batch - 1, batch, batch + 1, 2 * batch + 1] {
            let node = |i: usize| {
                let (hash, _) = key_hash(&i.to_le_bytes(), seed);
                u32::try_from(hash % u64::from(n)).unwrap()
            };
            let g = Graph {
                name: format!("{rows} rows"),
                n,
                directed,
                src: (0..rows).map(|row| node(2 * row)).collect(),
                dst: (0..rows).map(|row| node(2 * row + 1)).collect(),
                weight: None,
                time: None,
                partition: None,
                semantics: oracle_graph::Semantics::default(),
                provenance: serde_json::Value::Null,
            };
            let graph = GraphOptions { directed, ..GraphOptions::default() };
            compare_with_oracle(&g, &Run { ids, product: true, ..Run::new(graph) });
        }
    }
}

/// The same with text identifiers: graph order by first appearance, look-ups through
/// the hash function.
#[test]
fn the_ci_corpus_is_stored_the_same_with_text_identifiers() {
    for spec in specs(Tier::Ci).into_iter().step_by(2) {
        let g = generate(&spec);
        for graph in all_options(g.directed) {
            let run = Run {
                ids: IdType::String,
                ..Run::new(graph)
            };
            compare_with_oracle(&g, &run);
        }
    }
}

/// The same with tiny buckets, segments and budget: many rounds, ranges across
/// segment ends, and spills.
#[test]
fn the_ci_corpus_is_stored_the_same_with_spills() {
    let mut spilled = 0;
    for (i, spec) in specs(Tier::Ci).into_iter().step_by(3).enumerate() {
        let g = generate(&spec);
        for graph in all_options(g.directed) {
            let run = Run {
                budget: 3 << 20,
                tuning: &SPILLING,
                ids: if i % 2 == 0 {
                    IdType::Integer
                } else {
                    IdType::String
                },
                ..Run::new(graph)
            };
            compare_with_oracle(&g, &run);
            let (_, report) = run.bytes(&text_of(&g)).unwrap();
            spilled += u64::from(report.regime == Regime::OnDisk);
        }
    }
    assert!(spilled > 0, "no graph spilled");
}

/// Negative identifiers: each CI graph with its ids shifted down, across zero
/// and far below it, builds the graph of the unshifted ids in the same graph order,
/// with the identifiers given back as `int64`; the files pass the deep check.
#[test]
fn shifted_negative_identifiers_build_the_same_graph() {
    for spec in specs(Tier::Ci).into_iter().step_by(2) {
        let g = generate(&spec);
        for graph in all_options(g.directed) {
            let run = Run {
                ids: IdType::Auto,
                ..Run::new(graph)
            };
            let (bytes, _) = run.bytes(&text_of(&g)).unwrap();
            let unsigned = read_back(&bytes);
            assert_eq!(unsigned.column, IdColumnType::UInt { bits: 64 });
            let Some(&first) = g.src.first() else {
                continue;
            };
            // The first source becomes -1 (the type is detected from the first lines),
            // then every id about -2^62.
            for shift in [i64::from(first) + 1, i64::MAX / 2] {
                let text: String = g
                    .src
                    .iter()
                    .zip(&g.dst)
                    .map(|(&u, &v)| format!("{}\t{}\n", i64::from(u) - shift, i64::from(v) - shift))
                    .collect();
                let (bytes, _) = run.bytes(text.as_bytes()).unwrap();
                let verified = verify(
                    &MemorySource::new(&bytes[..]),
                    Depth::Deep,
                    &Memory::unlimited(),
                )
                .unwrap();
                assert!(
                    verified.problems.is_empty(),
                    "{}: {:?}",
                    g.name,
                    verified.problems
                );
                let signed = read_back(&bytes);
                assert_eq!(signed.column, IdColumnType::Int { bits: 64 });
                let keys: Vec<String> = unsigned
                    .keys
                    .iter()
                    .map(|k| (k.parse::<i64>().unwrap() - shift).to_string())
                    .collect();
                assert_eq!(signed.keys, keys, "{} {graph:?} shift {shift}", g.name);
                assert_eq!(signed.lists, unsigned.lists, "{} {graph:?}", g.name);
                assert_eq!(signed.in_lists, unsigned.in_lists, "{} {graph:?}", g.name);
            }
        }
    }
}

/// `-1 5`, `5 6` gives the `int64` nodes -1, 5, 6.
#[test]
fn a_negative_identifier_gives_int64_nodes() {
    let run = Run {
        ids: IdType::Auto,
        ..Run::new(GraphOptions::default())
    };
    let (bytes, _) = run.bytes(b"-1\t5\n5\t6\n").unwrap();
    let stored = read_back(&bytes);
    assert_eq!(stored.column, IdColumnType::Int { bits: 64 });
    assert_eq!(stored.keys, ["-1", "5", "6"]);
    assert_eq!(stored.parameters["ids"], "int64");
}

/// A column of integers that is read as text keeps every identifier as it is written, also
/// when those that make it text are too few for the dictionary's own detection, which would
/// take it for unsigned integers: one that mixes negative integers with integers above
/// `i64::MAX`, and one with an identifier that starts with a zero.
#[test]
fn a_column_of_integers_read_as_text_keeps_every_identifier() {
    for (first, second) in [("-5", "18446744073709551615"), ("00100", "100")] {
        let mut text = format!("{first}\t{second}\n");
        for i in 0..300_u64 {
            text.push_str(&format!("{}\t{}\n", u64::MAX - i, u64::MAX - i - 1));
        }
        let run = Run {
            ids: IdType::Auto,
            ..Run::new(GraphOptions::default())
        };
        let (bytes, _) = run.bytes(text.as_bytes()).unwrap();
        let stored = read_back(&bytes);
        let of_rows = if second == "100" { 303 } else { 302 };
        assert_eq!(stored.keys.len(), of_rows);
        assert_eq!(stored.column, IdColumnType::Utf8);
        assert_eq!(stored.keys[..2], [first, second]);
        assert_eq!(stored.parameters["ids"], "as_written");
    }
}

/// The first pass reserves the tallies of every block, their problems included, for its
/// whole length, and its plan counts what it reserves: on many blocks with invalid rows,
/// at 1 and 4 threads.
#[test]
fn the_tallies_of_the_first_pass_are_reserved_as_planned() {
    let text: String = (0..5_000_u64)
        .map(|i| {
            if i % 50 == 49 {
                "x\n".to_owned()
            } else {
                format!("{i}\t{}\n", i / 7)
            }
        })
        .collect();
    let text_options = TextOptions {
        delimiter: Delimiter::Byte(b'\t'),
        on_invalid: everygraph_ingest::text::OnInvalid::Skip,
        ..TextOptions::default()
    };
    let reader =
        open_with_chunk(MemorySource::new(text.as_bytes()), &text_options, 1 << 12).unwrap();
    assert!(reader.blocks().unwrap().unwrap() > 8);
    let sample = Sample::within(&reader, &Memory::unlimited(), &Silent)
        .unwrap()
        .unwrap();
    for threads in [1, 4] {
        let options =
            BuildOptions::new(GraphOptions::default(), NonZeroUsize::new(threads).unwrap());
        let planned = needs(&sample, &options, u64::MAX, Rounding::NONE).stages[0]
            .needs
            .iter()
            .find(|n| n.name == "block tallies")
            .map(|n| n.least);
        let budget = Arc::new(Budget::new(1 << 30));
        let memory = Memory::from(Arc::clone(&budget));
        build(
            &reader,
            &options,
            &memory,
            &MemoryScratch,
            MemorySource::new(Vec::new()),
            &Silent,
        )
        .unwrap();
        let report = budget.report();
        let held = report
            .purposes
            .iter()
            .find(|p| p.purpose == "block tallies");
        assert!(planned.is_some_and(|p| p > 0), "{threads} threads");
        assert_eq!(held.map(|p| p.peak), planned, "{threads} threads");
    }
}

/// The plan counts what its budget holds before the build and beside it: the first lines, the
/// sample it was made on, or what writes the plain copy of a compressed input, the most of them
/// in the stage of the identifiers, and the names of the header in every stage. The source of
/// truth is the ledger they were reserved in.
#[test]
fn the_plan_counts_the_sample_the_plain_copy_and_the_header() {
    let names = "n".repeat(300_000);
    let text = format!("a,b,{names}\n") + &"1,2,3\n".repeat(3_000_000);
    // A frame of raw blocks (RFC 8878 § 3.1.1) with a window of 16 MiB, which its decoder
    // keeps: more than the identifiers take.
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 14 << 3];
    let mut blocks = text.as_bytes().chunks(1 << 17).peekable();
    while let Some(block) = blocks.next() {
        let last = u32::from(blocks.peek().is_none());
        let header = last | u32::try_from(block.len()).unwrap() << 3;
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(block);
    }
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    for (name, bytes) in [
        ("the sample", text.as_bytes().to_vec()),
        ("the plain copy", frame),
    ] {
        let budget = Arc::new(Budget::new(1 << 30));
        let memory = Memory::from(Arc::clone(&budget));
        let source = MemorySource::new(bytes);
        let reader = TextReader::open_within(source, &TextOptions::default(), &memory).unwrap();
        let header = reader.holds().header;
        assert!(header > 300_000 && budget.used() == header, "{name}");
        let sample = Sample::within(&reader, &memory, &Silent).unwrap();
        let sample = sample.unwrap_or_else(|| {
            let none = |_: &[u8], _| Ok(());
            (reader.decompress_into::<TextError>(&memory, false, none)).unwrap();
            Sample::new(&reader, 1, 1)
        });
        let stages = needs(&sample, &options, 0, Rounding::NONE).stages;
        let held = |stage: &BuildStage| stage.needs.iter().map(|n| n.least).sum::<u64>();
        assert_eq!(held(&stages[0]), budget.peak(), "{name}");
        // Of scratch in memory a sampled text has nothing yet; a plain copy is taken from its
        // parts where it does not fit.
        let in_memory = needs(
            &sample.clone().scratch_in_memory(),
            &options,
            0,
            Rounding::NONE,
        );
        let more = held(&in_memory.stages[0]) > budget.peak();
        assert_eq!(more, name == "the plain copy", "{name}");
        for stage in &stages[1..] {
            let digests = stage.needs.iter().find(|n| n.name == "block digests");
            let blocks = 8 * sample.blocks;
            assert_eq!(
                digests.unwrap().least,
                blocks + header,
                "{name}: {}",
                stage.name
            );
        }
    }

    // The build holds them, whatever budget the reader was opened within.
    let source = MemorySource::new(text.as_bytes());
    let options_of_text = TextOptions::default();
    let reader = TextReader::open_within(source, &options_of_text, &Memory::unlimited()).unwrap();
    let budget = Arc::new(Budget::new(1 << 30));
    let memory = Memory::from(Arc::clone(&budget));
    let sink = MemorySource::new(Vec::new());
    build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
    let purposes = budget.report().purposes;
    let held = purposes.iter().find(|p| p.purpose == "column names");
    assert_eq!(held.map(|p| p.peak), Some(reader.holds().header));
}

/// Files that are open already, whose list holds so many bytes.
struct Listed(Vec<MemorySource<Vec<u8>>>, u64);

impl Files for Listed {
    type Source<'a> = &'a MemorySource<Vec<u8>>;

    fn count(&self) -> usize {
        self.0.len()
    }

    fn open(&self, file: usize) -> Result<Self::Source<'_>, ParquetError> {
        Ok(&self.0[file])
    }

    fn holds(&self) -> u64 {
        self.1
    }
}

/// The plan counts what opening its input takes too, where that is more than its sample: the list
/// of the files, the footers of Parquet files of many columns or row groups, of nodes and of edges,
/// the names of the edges while the nodes are opened, and the walk over their pages. The source of
/// truth is the input, opened and sampled on one thread in the budget that the plan counts for it,
/// and refused in a hundredth less. It kills a count without any one of them.
#[test]
fn the_plan_counts_what_opened_its_input() {
    // A row group for each row, whose footer holds the smallest and the largest value of each of
    // its columns.
    let table = |rows: i64, long: bool| {
        let ids = |of: i64| (0..rows).map(|row| Some(row * of)).collect::<Vec<_>>();
        let names = |of| {
            let name = |id: Option<i64>| id.map(|id| format!("{id:064}").into_bytes());
            ids(of).into_iter().map(name).collect::<Vec<_>>()
        };
        let table = Table {
            ids: if long {
                Ids::Strings(names(1), names(7))
            } else {
                Ids::Int64(ids(1), ids(7))
            },
            weight: None,
            time: None,
            types: Some([names(1), names(7)]),
            optional: false,
        };
        let of_one = Writing {
            rows_per_group: 1,
            ..Writing::default()
        };
        table.write(&of_one)
    };
    let nodes = |node_files| ParquetOptions {
        node_files,
        node_id: Some("src".into()),
        ..ParquetOptions::default()
    };
    let of_groups = |rows: &[i64]| rows.iter().map(|&rows| table(rows, false)).collect();
    // The walk over one column takes less than these.
    let long = vec![table(10_000, true), table(100, true)];
    let any = ParquetOptions::default();
    for (name, files, listed, options) in [
        ("many columns", vec![wide(30_000, "c")], 0, any.clone()),
        (
            "many row groups",
            of_groups(&[10_000, 20_000]),
            0,
            any.clone(),
        ),
        (
            "a list of files",
            of_groups(&[10_000]),
            1 << 20,
            any.clone(),
        ),
        ("a long footer", long, 0, nodes(1)),
        (
            "long names of nodes and of edges",
            vec![wide(1_000, &"c".repeat(1_000)); 2],
            0,
            ParquetOptions {
                node_id: Some("1".into()),
                ..nodes(1)
            },
        ),
        (
            "nodes, then edges",
            of_groups(&[1_000, 20_000, 3_000, 1_000]),
            0,
            nodes(2),
        ),
    ] {
        let files: Vec<_> = files.into_iter().map(MemorySource::new).collect();
        let sampled = |budget| {
            let memory = Memory::from(Arc::new(Budget::new(budget)));
            par::with_threads(NonZeroUsize::MIN, || {
                let table = ParquetTable::open(Listed(files.clone(), listed), &options, &memory)?;
                table.sample(32 << 20, &memory, &Silent)
            })
            .unwrap()
        };
        let sample = sampled(1 << 30).unwrap();
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let stages = needs(&sample, &options, 0, Rounding::NONE).stages;
        let first = stages[0].needs.iter().map(|need| need.least).sum::<u64>();
        if let Err(e) = sampled(first) {
            panic!("{name}: {e} in the {first} B of its plan");
        }
        let less = sampled(first - first / 100);
        assert!(
            matches!(less, Err(BuildError::Budget(_))),
            "{name}: {first} B"
        );
    }
}

/// A column whose name is longer than that of a column of a graph is named by its position, as one
/// without a name: the graph is written, and its record has the name of 512 bytes. The source of
/// truth is the rule of `graph-semantics.md` § 2.1. It kills a name that the build refuses once all
/// its work is done.
#[test]
fn a_column_with_a_name_longer_than_a_graph_holds_is_named_by_its_position() {
    let of = |byte: &str, bytes: usize| byte.repeat(bytes);
    let names = [of("s", 40_000), of("t", 40_000), of("w", 512), of("h", 513)];
    let text = format!("{}\n1,2,0.5,7\n2,3,1.5,8\n", names.join(","));
    let options = TextOptions {
        header: Header::Present,
        weight: Some("3".into()),
        time: Some(names[3].clone()),
        ..TextOptions::default()
    };
    let memory = Memory::unlimited();
    let source = MemorySource::new(text.as_bytes());
    let reader = TextReader::open_within(source, &options, &memory).unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let sink = MemorySource::new(Vec::new());
    let built = build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
    let (sink, _) = built.commit(Provenance::default()).unwrap();
    let file = Container::open(sink).unwrap();
    let record = file.provenance(OUT_INDEX).unwrap().unwrap();
    for (role, name) in [
        ("source", "column 1"),
        ("target", "column 2"),
        ("weight", &*names[2]),
        ("time", "column 4"),
    ] {
        assert!(record.parameters[role] == name, "{role}");
    }

    let nodes = columns(
        &format!("message m {{ required int64 {}; }}", names[3]),
        &[Values::Int64(vec![1, 2])],
    );
    let ids = [Values::Int64(vec![1]), Values::Int64(vec![2])];
    let edges = columns("message m { required int64 a; required int64 b; }", &ids);
    let options = ParquetOptions {
        node_files: 1,
        ..ParquetOptions::default()
    };
    let files = [nodes, edges].map(MemorySource::new).to_vec();
    let table = ParquetTable::open(files, &options, &memory).unwrap();
    assert_eq!(table.columns().node.unwrap().name, "column 1");
}

/// A first row longer than the bytes the reader looks at to settle the layout (64 KiB)
/// is read whole for it: its identifiers are text, under any key kind, and the graph
/// holds them. The source of truth is the text: its distinct identifiers.
#[test]
fn a_first_row_longer_than_the_layout_sample_builds() {
    let long = |byte: char, len: usize| String::from(byte).repeat(len);
    for first in [
        format!("{}\tb", long('x', 65_536)),
        format!("{}\t{}", long('y', 60_000), long('z', 60_000)),
    ] {
        let text = format!("{first}\nb\tc\n");
        let mut expected: Vec<&str> = first.split('\t').chain(["b", "c"]).collect();
        expected.sort_unstable();
        expected.dedup();
        for kind in [None, Some(KeyKind::Bytes)] {
            let reader = open_with_chunk(
                MemorySource::new(text.as_bytes()),
                &TextOptions {
                    delimiter: Delimiter::Byte(b'\t'),
                    header: Header::Absent,
                    ..TextOptions::default()
                },
                1 << 22,
            )
            .unwrap();
            assert_eq!(reader.layout().all_ids(), IdType::String, "{kind:?}");
            let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
            options.ids.kind = kind;
            let (sink, _) = build(
                &reader,
                &options,
                &Memory::unlimited(),
                &MemoryScratch,
                MemorySource::new(Vec::new()),
                &Silent,
            )
            .unwrap()
            .commit(Provenance::default())
            .unwrap();
            let stored = read_back(&sink.into_inner());
            assert_eq!(stored.column, IdColumnType::Utf8, "{kind:?}");
            let mut found = stored.keys.clone();
            found.sort_unstable();
            assert_eq!(found, expected, "{kind:?}");
        }
    }
}

/// A graph with loops, repeated pairs in both directions, and a few hubs; every id
/// has five digits, so that `shift` changes the ids and not the length.
fn mixed_text(rows: u64, shift: u64) -> Vec<u8> {
    let mut text = Vec::new();
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    for i in 0..rows {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let u = if i % 7 == 0 { x % 5 } else { x % 3000 };
        let v = (x >> 20) % 3000;
        let (u, v) = if i % 11 == 0 { (v, u) } else { (u, v) };
        let line = format!("{}\t{}\n", 10_000 + shift + u * 3, 10_000 + shift + v * 3);
        text.extend_from_slice(line.as_bytes());
        if i % 13 == 0 {
            text.extend_from_slice(line.as_bytes());
        }
    }
    text
}

/// A digest of builds of [`mixed_text`] under every option, with integer and text
/// identifiers, each in memory at a large budget and with spills at a small one, on
/// `threads` threads.
fn digest_on(threads: usize) -> u64 {
    let text = mixed_text(20_000, 0);
    let mut digest = 0_u64;
    for ids in [IdType::Integer, IdType::String] {
        for directed in [false, true] {
            for graph in all_options(directed) {
                let large = Run {
                    ids,
                    chunk: 4096,
                    threads,
                    ..Run::new(graph)
                };
                let (in_memory, report) = large.bytes(&text).unwrap();
                assert_eq!(report.regime, Regime::InMemory);
                // Per option: under "sum" the in-adjacency carries the `edges` column,
                // so its items are larger.
                let budget = spilling_budget(&large, &text);
                let run = Run {
                    budget,
                    tuning: &SMALL,
                    ..large
                };
                let (spilled, report) = run.bytes(&text).unwrap();
                assert_eq!(report.regime, Regime::OnDisk, "{graph:?}");
                assert!(
                    in_memory == spilled,
                    "{graph:?}: the budget changed the bytes"
                );
                digest = (digest ^ xxhash_rust::xxh3::xxh3_64(&in_memory))
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15);
            }
        }
    }
    digest
}

/// The largest budget, in steps of 128 KiB down from 4 MiB, at which `large` spills
/// with [`SMALL`].
fn spilling_budget(large: &Run<'_>, text: &[u8]) -> u64 {
    for budget in (1..=32).rev().map(|k| k << 17) {
        let small = Run {
            budget,
            tuning: &SMALL,
            ..*large
        };
        match small.bytes(text) {
            Ok((_, report)) if report.regime == Regime::OnDisk => return budget,
            Ok(_) => {}
            Err(e) => panic!("no budget spills before a refusal ({budget}: {e})"),
        }
    }
    panic!("no budget spills");
}

/// The output is byte-identical at 1, 3 and 8 threads and at two budgets, one of which
/// spills.
#[test]
fn output_does_not_depend_on_threads_or_budget() {
    let digests = [1, 3, 8].map(digest_on);
    assert!(digests.windows(2).all(|w| w[0] == w[1]), "{digests:x?}");
}

/// What the build reserves after the lists are cut (`Layout::new`), which checks first
/// that the budget holds each of them.
const AFTER_THE_CUT: [&str; 7] = [
    "out-lists in flight",
    "buckets being finished",
    "spilled targets",
    "spilled sources",
    "spill reader",
    "events section",
    "graph digest",
];

/// Every budget either gives the same bytes or is refused with `Budget`, never a panic
/// or another error; a refused build leaves no commit in its sink. A refusal comes no
/// later than the cut of the lists, at any number of threads. Integer keys at budgets
/// below their dictionary's bitmap are refused, never given the hashed form.
#[test]
fn every_budget_gives_the_same_bytes_or_a_refusal() {
    // And a hub, whose bucket is the largest step after the reads at some budgets; its
    // items stay within a segment of `SMALL`.
    let mut text = mixed_text(3_000, 0);
    for v in 1..3_000 {
        text.extend_from_slice(format!("10000\t{}\n", 10_000 + v * 3).as_bytes());
    }
    for (ids, directed, threads) in [
        (IdType::Integer, false, 4),
        (IdType::String, false, 1),
        (IdType::String, false, 16),
        (IdType::Integer, true, 16),
    ] {
        let graph = GraphOptions {
            directed,
            ..GraphOptions::default()
        };
        let large = Run {
            ids,
            chunk: 1024,
            threads,
            ..Run::new(graph)
        };
        let (reference, _) = large.bytes(&text).unwrap();
        let (mut refused, mut spilled) = (0, 0);
        for i in 0..44_u64 {
            let budget = 60_000 * (1 << (i / 4)) / 4 * (4 + i % 4) / 4;
            let run = Run {
                budget,
                tuning: &SMALL,
                ..large
            };
            let mut sink = MemorySource::new(Vec::new());
            match run.build_into(MemorySource::new(&text[..]), &mut sink, &Silent) {
                Ok((_, report)) => {
                    spilled += u64::from(report.regime == Regime::OnDisk);
                    assert!(sink.into_inner() == reference, "{ids:?}, budget {budget}");
                }
                Err(BuildError::Budget(refusal)) => {
                    refused += 1;
                    assert!(Container::open(sink).is_err(), "budget {budget}");
                    assert!(
                        !AFTER_THE_CUT.contains(&refusal.purpose),
                        "{ids:?}, {threads} threads, budget {budget}: {refusal:?}"
                    );
                    // A refused bitmap names the most it takes for the keys counted, so
                    // that the budget it suggests is enough: at least the 16,384 bytes
                    // it takes with no key, never one block of a container.
                    if refusal.purpose == "id dictionary dense bitmap" {
                        assert!(refusal.needed >= 16_384, "{refusal:?}");
                    }
                }
                Err(e) => panic!("{ids:?}, budget {budget}: {e}"),
            }
        }
        assert!(refused > 0, "{ids:?}: nothing refused");
        if ids == IdType::String {
            assert!(spilled > 0, "{ids:?}: nothing spilled");
        }
    }
}

/// Switches the source when `phase` begins, or at the first block read.
struct SwitchAt<'s> {
    source: &'s Changing,
    phase: BuildPhase,
}

impl Progress for SwitchAt<'_> {
    fn begin(&self, phase: BuildPhase, _total: Option<u64>) {
        if phase == self.phase && phase != BuildPhase::Reading {
            self.source.switched.store(true, Ordering::Relaxed);
        }
    }

    fn advance(&self, phase: BuildPhase, _done: u64) {
        if phase == self.phase {
            self.source.switched.store(true, Ordering::Relaxed);
        }
    }
}

/// An input overwritten or cut short between passes is refused with `InputChanged`,
/// with integer and text identifiers, in memory and with spills, whether it changes
/// while the dictionary reads it or after; nothing is committed.
#[test]
fn an_input_that_changes_while_it_is_read_is_refused() {
    let before = mixed_text(4_000, 0);
    let shifted = mixed_text(4_000, 1);
    assert_eq!(before.len(), shifted.len());
    let cut = before[..before.len() / 2].to_vec();
    for after in [&shifted, &cut] {
        for ids in [IdType::Integer, IdType::String] {
            for phase in [BuildPhase::Reading, BuildPhase::Identifiers] {
                for tuning in [&BUILD_TUNING, &SMALL] {
                    let source = Changing::new(before.clone(), after.clone());
                    let run = Run {
                        ids,
                        chunk: 4096,
                        budget: 3 << 20,
                        tuning,
                        ..Run::new(GraphOptions::default())
                    };
                    let progress = SwitchAt {
                        source: &source,
                        phase,
                    };
                    let mut sink = MemorySource::new(Vec::new());
                    let result = run.build_into(&source, &mut sink, &progress);
                    let case = format!(
                        "{ids:?}, switched at {phase:?}, cut {}",
                        after.len() < before.len()
                    );
                    assert!(
                        matches!(result, Err(BuildError::InputChanged)),
                        "{case}: {result:?}"
                    );
                    assert!(Container::open(sink).is_err(), "{case}");
                }
            }
        }
    }
}

/// So is one where only the types of some rows change, to others that the table has.
#[test]
fn a_type_that_changes_while_it_is_read_is_refused() {
    let table = |types: [&str; 2]| {
        let rows = (0..4_000).map(|i| format!("{}\t{i}\tfilm\t{}\n", types[i / 2_000], i / 3));
        let rows: String = rows.collect();
        format!("{TYPED}{rows}").into_bytes()
    };
    let source = Changing::new(table(["user", "film"]), table(["film", "user"]));
    let run = Run {
        chunk: 4096,
        ..Run::new(GraphOptions::default())
    };
    let progress = SwitchAt {
        source: &source,
        phase: BuildPhase::Identifiers,
    };
    let mut sink = MemorySource::new(Vec::new());
    let result = run.build_into(&source, &mut sink, &progress);
    assert!(
        matches!(result, Err(BuildError::InputChanged)),
        "{result:?}"
    );
}

/// A write that fails at any point of the output ends the build with an error and
/// leaves no graph in the sink.
#[test]
fn a_failed_write_leaves_no_graph() {
    let text = mixed_text(2_000, 0);
    let run = Run {
        chunk: 1024,
        threads: 4,
        ..Run::new(GraphOptions::default())
    };
    let build_into = |sink: &mut FailingSink| {
        run.build_into(MemorySource::new(&text[..]), sink, &Silent)
            .map(|(_, report)| report)
    };
    let mut counting = FailingSink {
        inner: MemorySource::new(Vec::new()),
        ok: u64::MAX,
        written: 0,
    };
    build_into(&mut counting).unwrap();
    let total = counting.written;
    for ok in (0..total).step_by(usize::try_from(total / 37).unwrap()) {
        let mut sink = FailingSink {
            inner: MemorySource::new(Vec::new()),
            ok,
            written: 0,
        };
        let result = build_into(&mut sink);
        assert!(
            matches!(result, Err(BuildError::Container(_))),
            "failing after {ok} bytes: {result:?}"
        );
        assert!(
            Container::open(sink.inner).is_err(),
            "failing after {ok} bytes"
        );
    }
}

/// A node with more items than a segment of the bucket columns holds cannot be lent as
/// one slice: the build refuses it before any work, instead of aborting.
#[test]
fn a_list_longer_than_a_segment_is_refused_before_any_work() {
    let mut text = Vec::new();
    for v in 1..=80 {
        text.extend_from_slice(format!("0\t{v}\n").as_bytes());
    }
    let tuning = BuildTuning {
        segment_bits: 4,
        bucket_nodes: 1,
        ..SMALL
    };
    let graph = GraphOptions {
        directed: true,
        ..GraphOptions::default()
    };
    let run = Run {
        tuning: &tuning,
        ..Run::new(graph)
    };
    let mut sink = MemorySource::new(Vec::new());
    let result = run.build_into(MemorySource::new(&text[..]), &mut sink, &Silent);
    let refused = |e| {
        matches!(
            e,
            BuildError::LongList {
                items: 80,
                most: 16
            }
        )
    };
    assert!(result.is_err_and(refused));
    assert_eq!(sink.len(), 0, "the output was touched");
    // With segments of 2^7 rows it fits.
    let tuning = BuildTuning {
        segment_bits: 7,
        ..tuning
    };
    let run = Run {
        tuning: &tuning,
        ..run
    };
    assert!(run.bytes(&text).is_ok());
}

/// A directed build that keeps every event is refused for its budget before it writes
/// anything, also where its transposition is what does not fit: with 60,000 of its 100,000
/// rows to one node (each pair twice), from half of the smallest budget that completes to
/// one byte below it, on 1 and 4 threads.
#[test]
fn a_directed_build_is_refused_for_its_budget_before_it_writes() {
    let mut text = mixed_text(40_000, 0);
    for i in 0..60_000 {
        text.extend_from_slice(format!("{}\t7\n", 100 + i / 2).as_bytes());
    }
    let graph = GraphOptions {
        directed: true,
        ..GraphOptions::default()
    };
    for threads in [1, 4] {
        // Whether the build completes, and the bytes it wrote.
        let build = |budget| {
            let run = Run {
                budget,
                threads,
                chunk: 1 << 16,
                ..Run::new(graph)
            };
            let mut sink = MemorySource::new(Vec::new());
            let built = run.build_into(MemorySource::new(&text[..]), &mut sink, &Silent);
            let done = built.is_ok();
            (done, sink.len())
        };
        let (mut below, mut least) = (0, 1 << 30);
        while least - below > 1 {
            let budget = u64::midpoint(below, least);
            if build(budget).0 {
                least = budget;
            } else {
                below = budget;
            }
        }
        for back in (0..).map(|k| 1 << k).take_while(|b| b * 2 <= least) {
            assert_eq!(
                build(least - back),
                (false, 0),
                "{threads}: {least} - {back}"
            );
        }
    }
}

/// A build whose blocks have few rows keeps them mapped only where the budget holds the
/// lists of their pieces too: 20,000 rows in blocks of 8 bytes, about one row each, are
/// not refused for them in any budget from 2 to 10 MiB.
#[test]
fn the_mapped_rows_of_many_small_pieces_fit_where_they_are_kept() {
    let text: String = (0..20_000_u64)
        .map(|i| format!("{}\t{}\n", 100 + i % 50, 100 + i % 70))
        .collect();
    let mut built = 0;
    for budget in (8..=40).map(|k| k << 18) {
        let run = Run {
            budget,
            threads: 1,
            chunk: 8,
            ..Run::new(GraphOptions::default())
        };
        match run.bytes(text.as_bytes()) {
            Ok(_) => built += 1,
            Err(e) => assert!(!e.to_string().contains("mapped rows"), "{budget}: {e}"),
        }
    }
    assert!(built > 0, "no budget builds");
}

/// The bytes a stage of `needs` finishes its lists in, the most of them.
fn finishing(needs: &BuildNeeds) -> u64 {
    let holders = needs.stages.iter().flat_map(|s| &s.needs);
    let finishing = holders.filter(|n| n.name == "lists being finished");
    finishing.map(|n| n.least).max().unwrap()
}

/// The plan before the read counts the longest list where the first block and the middle
/// one both show it: 180,000 of 400,000 rows of one node take 14 bytes each at the least
/// to load and finish, more than all the rest, and are planned when they are spread over
/// the input, not when they come first, sorted, as the rows of each node do in many files.
/// On a directed graph with its in-adjacency they are counted as the rows from the node
/// and as the rows to it. The rows are those of the bytes: where a second block is short,
/// the list is planned within an eighth of its length.
#[test]
fn the_plan_counts_a_longest_list_seen_across_the_input() {
    let planned = |text: &str, directed: bool, block: usize| {
        let graph = GraphOptions {
            directed,
            ..GraphOptions::default()
        };
        let run = Run::new(graph);
        let source = MemorySource::new(text.as_bytes());
        let reader = open_with_chunk(source, &run.text_options(), block).unwrap();
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent)
            .unwrap()
            .unwrap();
        let options = BuildOptions::new(graph, NonZeroUsize::MIN);
        (
            sample.blocks,
            finishing(&needs(&sample, &options, 0, Rounding::NONE)),
        )
    };
    let row = |i: u64| {
        let source = if i % 20 < 9 { 5_000 } else { i % 1_013 };
        (source, i % 1_009)
    };
    let text = |rows: &[(u64, u64)]| -> String {
        rows.iter()
            .map(|(u, v)| format!("{u:7}\t{v:7}\n"))
            .collect()
    };
    let spread: Vec<_> = (0..400_000).map(row).collect();
    let mut sorted = spread.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let list = 180_000 * 14;
    let many = 1 << 16;
    let from_first = planned(&text(&sorted), false, many).1;
    assert!(from_first < list, "{from_first} {list}");
    let reversed: Vec<_> = spread.iter().map(|&(u, v)| (v, u)).collect();
    for (rows, directed) in [(&spread, false), (&spread, true), (&reversed, true)] {
        let text = text(rows);
        let (_, finishing) = planned(&text, directed, many);
        assert!(list <= finishing, "{list} {finishing}");
        let (blocks, of_two) = planned(&text, directed, text.len() * 9 / 10);
        assert_eq!(blocks, 2);
        assert!(
            of_two.abs_diff(finishing) < finishing / 8,
            "{of_two} {finishing}"
        );
    }
}

/// The plan in a larger ledger holds no less than in the least one that holds the build:
/// where its lists take fewer rounds there, and so fewer write buffers, the budget that a
/// refusal names would else be less than the one that is admitted.
#[test]
fn the_plan_in_a_larger_ledger_holds_no_less_than_the_least() {
    let text: String = (0..200_000_u64)
        .map(|i| format!("{i}\t{}\n", i + 1))
        .collect();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let source = MemorySource::new(text.as_bytes());
    let text_options = Run::new(GraphOptions::default()).text_options();
    let reader = open_with_chunk(source, &text_options, 1 << 16).unwrap();
    let sample = Sample::within(&reader, &Memory::unlimited(), &Silent)
        .unwrap()
        .unwrap();
    let held = |ledger| {
        let needs = needs(&sample, &options, ledger, Rounding::NONE);
        let stage = |s: &BuildStage| s.needs.iter().map(|n| n.least).sum::<u64>();
        needs.stages.iter().map(stage).max().unwrap()
    };
    let least = held(0);
    for ledger in (0..=100).map(|step| least + least * step / 50) {
        let held = held(ledger);
        assert!(least <= held && held <= ledger, "{least} {held} {ledger}");
    }
}

/// What the plan of the build of `text` as `graph` says once the input is read, with each
/// of `samples` or, when there are none, with its own.
fn planned_once_read(text: &str, graph: GraphOptions, samples: &[Sample]) -> Vec<BuildNeeds> {
    struct Read<'a> {
        samples: &'a [Sample],
        options: BuildOptions,
        plans: std::sync::Mutex<Vec<BuildNeeds>>,
    }
    impl Progress for Read<'_> {
        fn identifiers(
            &self,
            read: &Identifiers<'_>,
        ) -> Result<NonZeroUsize, everygraph_core::InsufficientBudget> {
            // The last of them has all the types.
            let plan = |sample| read.enough(sample, &self.options);
            *self.plans.lock().unwrap() = self.samples.iter().filter_map(plan).collect();
            Ok(read.threads())
        }
    }
    let source = MemorySource::new(text.as_bytes());
    let reader = open_with_chunk(source, &Run::new(graph).text_options(), 1 << 16).unwrap();
    let own = [Sample::within(&reader, &Memory::unlimited(), &Silent)
        .unwrap()
        .unwrap()];
    assert!(own[0].blocks > 1);
    let options = BuildOptions::new(graph, NonZeroUsize::MIN);
    let read = Read {
        samples: if samples.is_empty() { &own } else { samples },
        options,
        plans: std::sync::Mutex::default(),
    };
    let sink = MemorySource::new(Vec::new());
    let memory = Memory::unlimited();
    build(&reader, &options, &memory, &MemoryScratch, sink, &read).unwrap();
    read.plans.into_inner().unwrap()
}

/// The plan once the input is read counts no item for the rows from an identifier to
/// itself that the build drops: of 100,000 rows, all but 100 of them such rows, the lists
/// take less than where the build keeps them. One identifier in two types is no such row.
#[test]
fn the_plan_of_an_input_read_counts_no_item_for_the_loops_dropped() {
    let text: String = (0..100_000_u64)
        .map(|i| format!("{}\t{}\n", i % 100, i % 100 + u64::from(i % 1_000 == 0)))
        .collect();
    let typed = |target: &str| {
        let rows = text.lines().map(|line| line.split_once('\t').unwrap());
        let rows = rows.map(|(a, b)| format!("user\t{a}\t{target}\t{b}\n"));
        format!("{TYPED}{}", rows.collect::<String>())
    };
    for (text, are_loops) in [
        (&text, true),
        (&typed("user"), true),
        (&typed("film"), false),
    ] {
        let [dropped, kept] = [SelfLoops::Drop, SelfLoops::Keep].map(|self_loops| {
            let graph = GraphOptions {
                self_loops,
                ..GraphOptions::default()
            };
            finishing(&planned_once_read(text, graph, &[])[0])
        });
        assert_eq!(dropped < kept, are_loops, "{dropped} {kept}");
    }
}

/// The header of a table whose rows give the types of their ends.
const TYPED: &str = "source_type\tsource\ttarget_type\ttarget\n";

/// The plan once the input is read counts the identifiers of every type, also of those that its
/// sample had not: it is the same with a sample that had all of them.
#[test]
fn the_plan_of_an_input_read_counts_the_types_that_its_sample_had_not() {
    let text = |type_of: &dyn Fn(u64) -> u64| {
        let row = |i| format!("type{}\t{i}\ttype0\t{}\n", type_of(i), i / 3);
        format!("{TYPED}{}", (0..100_000).map(row).collect::<String>())
    };
    let (sorted, mixed) = (text(&|i| i / 12_500), text(&|i| i % 8));
    let graph = GraphOptions::default();
    let samples = [&sorted, &mixed].map(|text| {
        let source = MemorySource::new(text.as_bytes());
        let reader = open_with_chunk(source, &Run::new(graph).text_options(), 1 << 16).unwrap();
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent).unwrap();
        sample.unwrap()
    });
    assert_eq!(samples.each_ref().map(|sample| sample.sets.len()), [1, 8]);
    let plans = planned_once_read(&sorted, graph, &samples);
    assert_eq!(plans[0], plans[1]);
}

/// The plan once an input of several blocks is read takes no list from its sample, whose
/// hubs are estimates: it is the same with a sample that shows a node in every row.
#[test]
fn the_plan_of_an_input_read_counts_no_hub_of_its_sample() {
    let text = |source: &dyn Fn(u64) -> u64| -> String {
        (0..200_000)
            .map(|i| format!("{:6}\t{:6}\n", source(i), 1 + i % 5_000))
            .collect()
    };
    let (even, hub) = (text(&|i| i % 4_999), text(&|_| 0));
    let graph = GraphOptions::default();
    let samples = [&even, &hub].map(|text| {
        let source = MemorySource::new(text.as_bytes());
        let reader = open_with_chunk(source, &Run::new(graph).text_options(), 1 << 16).unwrap();
        Sample::within(&reader, &Memory::unlimited(), &Silent)
            .unwrap()
            .unwrap()
    });
    let options = BuildOptions::new(graph, NonZeroUsize::MIN);
    let before =
        (samples.each_ref()).map(|sample| finishing(&needs(sample, &options, 0, Rounding::NONE)));
    assert!(before[0] < before[1], "{before:?}");
    let plans = planned_once_read(&even, graph, &samples);
    assert_eq!(plans[0], plans[1]);
}

/// The plan of a sample counts the rows of each node by its type: a node of another type with the
/// same identifier has its own rows.
#[test]
fn the_plan_of_a_sample_counts_the_hubs_of_each_type() {
    let plan = |[source, target]: [&str; 2]| {
        let row = |i: u64| match (i % 4, 1 + i % 5_000) {
            (0, other) => format!("{source}\t0\t{target}\t{other}\n"),
            (_, other) => format!("{source}\t{other}\t{target}\t0\n"),
        };
        let text = format!("{TYPED}{}", (0..200_000).map(row).collect::<String>());
        let source = MemorySource::new(text.as_bytes());
        let graph = GraphOptions::default();
        let reader = open_with_chunk(source, &Run::new(graph).text_options(), 1 << 16).unwrap();
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent).unwrap();
        let options = BuildOptions::new(graph, NonZeroUsize::MIN);
        finishing(&needs(&sample.unwrap(), &options, 0, Rounding::NONE))
    };
    // Whichever type is the first by its name.
    assert_eq!(plan(["film", "user"]), plan(["user", "film"]));
}

/// Of a row that is left out for one of its ends, the other is no node, whichever it is, though it
/// has a type of its own. A weight that is no `f64` is told of a row that is kept.
#[test]
fn a_row_left_out_for_one_end_has_no_node() {
    let long = "x".repeat(everygraph_ingest::ids::MAX_KEY_BYTES + 1);
    let known = format!("0x{:040x}", 7);
    let row = |source: &str, target: &str, weight: &str| {
        format!("user\t{source}\taccount\t{target}\t{weight}\n")
    };
    let text = [
        "source_type\tsource\ttarget_type\ttarget\tweight\n",
        &row("anna", &known, "9007199254740993"),
        &row("bruno", &long, "1"),
        &row(&long, &format!("0x{:040x}", 9), "1"),
        &row("anna", &known, "1"),
    ]
    .concat();
    let options = TextOptions {
        on_invalid: everygraph_ingest::text::OnInvalid::Skip,
        weight: Some("weight".into()),
        ..TextOptions::default()
    };
    // The text reads each line: the build leaves the rows out.
    let reader = open_with_chunk(MemorySource::new(text.as_bytes()), &options, 1 << 18).unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let built = build(
        &reader,
        &options,
        &Memory::unlimited(),
        &MemoryScratch,
        MemorySource::new(Vec::new()),
        &Silent,
    );
    let report = built.unwrap().commit(Provenance::default()).unwrap().1;
    assert_eq!((report.nodes, report.rows, report.rejected), (2, 4, 2));
    assert_eq!(report.remarks.rounded_weights, 1);
}

/// Invalid rows and identifiers that do not fit their kind are refused before anything
/// is written.
#[test]
fn invalid_input_is_refused() {
    let run = Run::new(GraphOptions::default());
    let mut sink = MemorySource::new(Vec::new());
    let result = run.build_into(MemorySource::new(&b"1\t2\nx\t3\n"[..]), &mut sink, &Silent);
    assert!(
        matches!(result, Err(BuildError::Text(TextError::InvalidRows(_)))),
        "{result:?}"
    );
    assert_eq!(sink.len(), 0);
}

/// A text with a header and no row is a graph with no nodes.
#[test]
fn a_header_without_rows_is_an_empty_graph() {
    let (bytes, report) = Run::new(GraphOptions::default())
        .bytes(b"from\tto\n")
        .unwrap();
    assert_eq!((report.nodes, report.edges, report.rows), (0, 0, 0));
    let stored = read_back(&bytes);
    assert!(stored.keys.is_empty());
}

/// The threads that a checkpoint leaves a build are those of every step after it: those of
/// the identifiers for the lists, and those of the lists for the in-adjacency.
#[test]
fn a_build_goes_on_with_the_threads_its_checkpoints_leave() {
    use everygraph_core::InsufficientBudget;
    let threads = |n| NonZeroUsize::new(n).unwrap();
    struct Fewer;
    impl Progress for Fewer {
        fn identifiers(&self, read: &Identifiers<'_>) -> Result<NonZeroUsize, InsufficientBudget> {
            assert_eq!(read.threads().get(), 4);
            Ok(NonZeroUsize::new(3).unwrap())
        }

        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            assert_eq!(cut.resources().threads.get(), 3);
            let threads = NonZeroUsize::new(2).unwrap();
            let left = Resources {
                threads,
                ..cut.resources()
            };
            Ok((left, MappedRows::GiveBack))
        }
    }
    let text: String = (0..500)
        .map(|i| format!("{}\t{}\n", i % 97, i % 89))
        .collect();
    let options = TextOptions::default();
    let reader = open_with_chunk(MemorySource::new(text.as_bytes()), &options, 256).unwrap();
    let directed = GraphOptions {
        directed: true,
        ..GraphOptions::default()
    };
    let options = BuildOptions::new(directed, threads(4));
    let memory = Memory::unlimited();
    let read = keys(&reader, &options, &memory, &MemoryScratch, &Fewer).unwrap();
    assert_eq!(read.threads(), threads(3));
    drop(read);
    let sink = MemorySource::new(Vec::new());
    let built = build(&reader, &options, &memory, &MemoryScratch, sink, &Fewer).unwrap();
    assert_eq!(built.threads(), threads(2));
}

/// A row that is left out for one identifier, which does not fit the kind that was given,
/// makes no node of its other one, wherever it is in the input, and what is said of the
/// identifiers, weights and times of the rows says nothing of it.
#[test]
fn a_row_left_out_makes_no_node() {
    let address = |i: u32| format!("0x{i:040x}");
    let rows = |bad: bool| -> String {
        (0..500)
            .map(|i| {
                // What is not stored as it is written: of the rows kept, a weight and a time.
                let lost = "9007199254740993,1.0000001";
                let kept = if i == 5 { lost } else { "1,1" };
                let row = format!("{},{},{kept}\n", address(i), address(i / 2));
                match i {
                    _ if !bad => row,
                    // Known to other rows, and not; as the source, and the target.
                    7 => format!("{row}0xbad,{},{lost}\n", address(3)),
                    300 => format!("{row}{},bob,{lost}\n", address(9_000)),
                    400 => {
                        let other = address(9_001);
                        format!("{row}0xbad,{other},{lost}\n0xbad,bob,{lost}\n")
                    }
                    _ => row,
                }
            })
            .collect()
    };
    let options = TextOptions {
        weight: Some("3".into()),
        time: Some("4".into()),
        time_unit: Some(everygraph_ingest::text::TimeUnit::Seconds),
        on_invalid: everygraph_ingest::text::OnInvalid::Skip,
        ..TextOptions::default()
    };
    let build = |text: String, resident_items| {
        // One that is not UTF-8.
        let text: Vec<u8> = text.replace("bob", "b\u{e9}").into_bytes();
        let text: Vec<u8> = text.into_iter().filter(|&b| b != 0xC3).collect();
        let source = MemorySource::new(text);
        let reader = open_with_chunk(source, &options, 4_096).unwrap();
        let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::new(4).unwrap());
        options.ids.kind = Some(KeyKind::Hex {
            prefixed: true,
            digits: 40,
        });
        let sink = MemorySource::new(Vec::new());
        let tuning = BuildTuning {
            resident_items,
            ..BUILD_TUNING
        };
        let memory = Memory::from(Arc::new(Budget::new(1 << 28)));
        let built = build_tuned(
            &reader,
            &options,
            &memory,
            &MemoryScratch,
            sink,
            &Silent,
            &tuning,
        );
        let (sink, report) = built.unwrap().commit(Provenance::default()).unwrap();
        let bytes = sink.into_inner();
        let source = MemorySource::new(&bytes[..]);
        let deep = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
        assert!(deep.is_intact(), "{:?}", deep.problems);
        (read_back(&bytes), report)
    };
    for resident_items in [BUILD_TUNING.resident_items, 40] {
        let (want, clean) = build(rows(false), resident_items);
        let (stored, report) = build(rows(true), resident_items);
        assert_eq!(stored.keys, want.keys);
        assert_eq!(stored.lists, want.lists);
        assert_eq!((clean.rows, clean.rejected), (500, 0));
        assert_eq!((report.rows, report.rejected), (504, 4));
        let remarks = Remarks {
            rounded_weights: 1,
            truncated_times: 1,
            ..Remarks::default()
        };
        assert_eq!([clean.remarks, report.remarks], [remarks.clone(), remarks]);
        assert_eq!(
            (report.nodes, report.isolates),
            (clean.nodes, clean.isolates)
        );
    }
}

/// The parameters of two builds of one text differ when the rows, the identifiers or the
/// times that they read do. None gives `ids` as `integer`: a file that does was read by
/// other rules.
#[test]
fn the_parameters_name_each_rule_that_makes_another_graph() {
    use everygraph_ingest::text::{IdType::*, OnInvalid, TimeUnit::*};
    let base = TextOptions {
        time: Some("3".into()),
        on_invalid: OnInvalid::Skip,
        ..TextOptions::default()
    };
    let of = |ids, time_unit, comments, on_invalid| TextOptions {
        ids,
        time_unit,
        comments,
        on_invalid,
        ..base.clone()
    };
    let options = [
        of(Auto, None, true, OnInvalid::Skip),
        of(Integer, None, true, OnInvalid::Skip),
        of(Signed, None, true, OnInvalid::Skip),
        of(Hex, None, true, OnInvalid::Skip),
        of(Auto, Some(Seconds), true, OnInvalid::Skip),
        of(Auto, Some(Milliseconds), true, OnInvalid::Skip),
        of(Auto, Some(Microseconds), true, OnInvalid::Skip),
        of(Auto, Some(Nanoseconds), true, OnInvalid::Skip),
        of(Auto, None, false, OnInvalid::Skip),
        of(Auto, None, true, OnInvalid::Refuse),
    ];
    let of_text = |text: &[u8], options: &TextOptions| {
        let source = MemorySource::new(text);
        let reader = TextReader::open_within(source, options, &Memory::unlimited()).unwrap();
        parameters(&GraphOptions::default(), reader.layout())
    };
    let all: Vec<_> = (options.iter())
        .map(|options| of_text(b"#1,2,3\n001,2,7\n1,2,8\n", options))
        .collect();
    for (i, one) in all.iter().enumerate() {
        assert!(all[..i].iter().all(|other| other != one), "{one:?}");
        assert_ne!(one["ids"], "integer");
    }
    // A type that was asked for reads zeros that a type found in the first lines refuses.
    let (found, asked) = (&of(Auto, None, true, OnInvalid::Skip), &options[1]);
    assert_ne!(of_text(b"1,2,3\n", found), of_text(b"1,2,3\n", asked));
    // Without a comment to pass over, comments or none is the same graph.
    assert_eq!(of_text(b"1,2,3\n", found), of_text(b"1,2,3\n", &options[8]));
    // So do the values for none, of a text and of Parquet: another one is another graph, and the same
    // ones in another order are none.
    let missing = |values: &[&str]| {
        let missing: Missing = values.iter().copied().collect();
        let text = TextOptions {
            missing: missing.clone(),
            ..TextOptions::default()
        };
        let parquet = ParquetOptions {
            missing,
            ..ParquetOptions::default()
        };
        let files = vec![MemorySource::new(columns(
            "message t { required int64 a; required int64 b; }",
            &[Values::Int64(vec![1]), Values::Int64(vec![2])],
        ))];
        let table = ParquetTable::open(files, &parquet, &Memory::unlimited()).unwrap();
        [
            of_text(b"1,2\n", &text),
            parameters(&GraphOptions::default(), table.layout()),
        ]
    };
    let given = [&[][..], &["NA"], &["na"], &["NA", "na"]].map(missing);
    for of in 0..2 {
        assert_eq!(given[1][of], missing(&["NA"])[of]);
        assert_eq!(given[3][of], missing(&["na", "NA", "na"])[of]);
        for (a, b) in [(0, 1), (0, 2), (1, 2), (0, 3), (1, 3), (2, 3)] {
            assert_ne!(given[a][of], given[b][of], "{of}: {a} and {b}");
        }
    }
    // Of two columns with one name, each is another graph in each role; however a column is
    // asked for, it is the same one.
    let column = |header: &str, role: usize, asked: &str| {
        let mut options = TextOptions::default();
        let TextOptions {
            source,
            target,
            weight,
            time,
            ..
        } = &mut options;
        *[source, target, weight, time][role] = Some(asked.to_owned());
        of_text(format!("{header}\nx,y,1,2\n").as_bytes(), &options)
    };
    for role in 0..4 {
        let [third, fourth] = ["3", "4"].map(|asked| column("a,b,c,c", role, asked));
        assert_ne!(third, fourth, "{role}");
        let [third, named] = ["3", "c"].map(|asked| column("a,b,c,d", role, asked));
        assert_eq!(third, named, "{role}");
    }
    // Nor are the types of the ends another graph's, though two columns have one name.
    let types = |columns: [&str; 2]| {
        let options = TextOptions {
            types: Some(columns.map(str::to_owned)),
            ..TextOptions::default()
        };
        of_text(b"kind,source,kind,target\na,1,b,2\n", &options)
    };
    assert_ne!(types(["1", "3"]), types(["3", "1"]));
    // Names of a header are not the positions of a text without one.
    let words = |header| {
        let options = TextOptions {
            header,
            ..TextOptions::default()
        };
        of_text(b"column 1,column 2\nx,y\n", &options)
    };
    assert_ne!(words(Header::Present), words(Header::Absent));
}

/// Direction from the caller, else from a comment, else from the column names, else
/// undirected.
#[test]
fn direction_is_inferred_from_a_comment_and_the_column_names() {
    let layout = |header: &str| {
        let text = format!("{header}\n1,2\n");
        TextReader::open_within(
            MemorySource::new(text.into_bytes()),
            &TextOptions::default(),
            &Memory::unlimited(),
        )
        .unwrap()
        .layout()
        .clone()
    };
    assert_eq!(
        infer_direction(&layout("From,To"), None),
        (true, DirectedFrom::ColumnNames)
    );
    assert_eq!(
        infer_direction(&layout("source,target"), None),
        (true, DirectedFrom::ColumnNames)
    );
    assert_eq!(
        infer_direction(&layout("a,b"), None),
        (false, DirectedFrom::Default)
    );
    assert_eq!(
        infer_direction(&layout("from,to"), Some(false)),
        (false, DirectedFrom::Caller)
    );
    let undirected = layout("# Undirected graph\nfrom,to");
    let said = DirectedFrom::Comment("# Undirected graph");
    assert_eq!(infer_direction(&undirected, None), (false, said));
    assert_eq!(
        infer_direction(&undirected, Some(true)),
        (true, DirectedFrom::Caller)
    );
    assert_eq!(
        infer_direction(&layout("% asym\n3 4"), None),
        (true, DirectedFrom::Comment("% asym"))
    );
}

/// What a build of `sample` holds by its needs within a ledger of `budget` bytes: the
/// least of its largest stage, the items it sorts, and those it spills, as the engine's
/// plan of a build counts them (`everygraph_engine::planner::BuildPlan`).
fn planned(sample: &Sample, options: &BuildOptions, budget: u64) -> (u64, u64, u64) {
    let needs = needs(sample, options, budget, Rounding::NONE);
    let least = |stage: &BuildStage| stage.needs.iter().map(|n| n.least).sum::<u64>();
    let smallest = needs.stages.iter().map(least).max().unwrap();
    let sorting = |s: &&BuildStage| s.needs.iter().any(|n| n.name == ITEMS);
    let filling = needs.stages.iter().find(sorting).unwrap();
    let others = filling.needs.iter().filter(|n| n.name != ITEMS);
    let room = budget.saturating_sub(others.map(|n| n.least).sum());
    let scratch = needs.working_bytes.saturating_sub(resident_bytes(room));
    (smallest, needs.working_bytes, scratch)
}

/// The needs follow the build's rules: more threads need a larger least, and a budget
/// at which the needs spill half the items does spill, undirected and directed, with events
/// and with pairs collapsed.
#[test]
fn the_needs_spill_no_sooner_than_the_build() {
    let block = 1 << 16;
    // A directed graph has one item per row: it takes twice the rows to spill as much.
    let input = |n: u64| {
        let text = mixed_text(n, 0);
        let rows = n + n.div_ceil(13);
        let blocks = u64::try_from(text.len().div_ceil(block)).unwrap();
        let options = Run::new(GraphOptions::default()).text_options();
        let reader = open_with_chunk(MemorySource::new(&text[..]), &options, block);
        let sample = Sample::new(&reader.unwrap(), rows, blocks);
        (text, sample)
    };
    let (text, sample) = input(400_000);
    let options = |graph, n| BuildOptions::new(graph, NonZeroUsize::new(n).unwrap());
    let undirected = GraphOptions::default();
    let one = planned(&sample, &options(undirected, 1), 1 << 30);
    let eight = planned(&sample, &options(undirected, 8), 1 << 30);
    assert!(eight.0 > one.0);
    assert_eq!(one.2, 0, "in memory");
    let directed = |duplicates| GraphOptions {
        directed: true,
        duplicates,
        ..GraphOptions::default()
    };
    let twice = input(800_000);
    let graphs = [
        undirected,
        directed(Duplicates::Events),
        directed(Duplicates::Collapse),
    ];
    // One thread per graph.
    std::thread::scope(|s| {
        for graph in graphs {
            let (text, sample, twice) = (&text, &sample, &twice);
            s.spawn(move || {
                let (text, sample) = if graph.directed {
                    (&twice.0, &twice.1)
                } else {
                    (text, sample)
                };
                let mut checked = 0;
                for budget in (12..128).map(|k| k << 18) {
                    let (smallest, working, scratch) = planned(sample, &options(graph, 1), budget);
                    if scratch * 2 < working || budget < smallest {
                        continue;
                    }
                    let run = Run {
                        budget,
                        chunk: block,
                        threads: 1,
                        tuning: &BUILD_TUNING,
                        ..Run::new(graph)
                    };
                    match run.bytes(text) {
                        Ok((_, report)) => {
                            assert_eq!(report.regime, Regime::OnDisk, "{graph:?}, budget {budget}");
                            checked += 1;
                        }
                        Err(BuildError::Budget(_)) => {}
                        Err(e) => panic!("{graph:?}, budget {budget}: {e}"),
                    }
                }
                assert!(checked > 0, "{graph:?}");
            });
        }
    });
}

/// Integer keys spread over `0..2^32` take the hashed form at a small budget, with the
/// bytes of a large one: the bitmap stops at the first key that no dense dictionary of
/// this input could hold, instead of growing to 512 MiB and being refused.
#[test]
fn sparse_integer_keys_take_the_hashed_form_at_any_budget() {
    let mut text = Vec::new();
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    for _ in 0..20_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let (u, v) = (x >> 32, x & u64::from(u32::MAX));
        text.extend_from_slice(format!("{u}\t{v}\n").as_bytes());
    }
    let large = Run {
        budget: 8 << 30,
        chunk: 4096,
        ..Run::new(GraphOptions::default())
    };
    let small = Run {
        budget: 8 << 20,
        ..large
    };
    let (expected, _) = large.bytes(&text).unwrap();
    let (got, _) = small.bytes(&text).unwrap();
    assert!(got == expected, "the budget changed the bytes");
    let file = Container::open(MemorySource::new(&got[..])).unwrap();
    assert!(file.get("ids.parts").is_some(), "not the hashed form");
    assert!(file.get("ids.dense").is_none());
}

/// The graph identity (`docs/spec/eg-container.md` § 6) is a digest of the graph, not
/// of its sections: the same graph built in memory and with spills, at one thread and
/// many, with and without its in-adjacency, its rows kept as events or counted, and
/// copied to new offsets by `compact`, has one identity, which `verify --deep` computes
/// again.
#[test]
fn one_graph_has_one_identity_however_it_is_stored() {
    let text = mixed_text(5_000, 0);
    let runs = [Duplicates::Events, Duplicates::Sum].map(|duplicates| {
        let large = Run::new(GraphOptions {
            directed: true,
            self_loops: SelfLoops::Keep,
            duplicates,
        });
        [
            large,
            Run {
                in_adjacency: false,
                ..large
            },
            Run {
                budget: spilling_budget(&large, &text),
                tuning: &SMALL,
                threads: 1,
                ..large
            },
        ]
    });
    let mut identities = Vec::new();
    for run in runs.into_iter().flatten() {
        let (bytes, _) = run.bytes(&text).unwrap();
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let copy = compact(&file, MemorySource::new(Vec::new()), |_| true).unwrap();
        for file in [
            file,
            Container::open(MemorySource::new(&copy.into_inner()[..])).unwrap(),
        ] {
            let deep = verify(file.source(), Depth::Deep, &Memory::unlimited()).unwrap();
            assert!(deep.problems.is_empty(), "{:?}", deep.problems);
            identities.push(file.graph_identity().unwrap());
        }
    }
    assert!(
        identities.windows(2).all(|w| w[0] == w[1]),
        "{identities:?}"
    );
}

/// Two graphs that differ only in how many rows a pair has have two identities: one row
/// and three rows of one pair, whether the three are kept as events or counted. Collapsed,
/// the three are the graph of one row, by their definition.
#[test]
fn the_rows_of_a_pair_are_part_of_the_identity() {
    let identity = |text: &[u8], duplicates| {
        let run = Run {
            ids: IdType::String,
            ..Run::new(GraphOptions {
                directed: true,
                self_loops: SelfLoops::Drop,
                duplicates,
            })
        };
        let (bytes, _) = run.bytes(text).unwrap();
        let source = MemorySource::new(&bytes[..]);
        let deep = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
        assert!(deep.is_intact(), "{:?}", deep.problems);
        Container::open(source).unwrap().graph_identity().unwrap()
    };
    let (one, three) = (&b"a\tb\n"[..], &b"a\tb\na\tb\na\tb\n"[..]);
    let summed = identity(three, Duplicates::Sum);
    let single = identity(one, Duplicates::Sum);
    assert_ne!(summed, single);
    assert_ne!(summed, identity(&three[4..], Duplicates::Sum), "two rows");
    assert_eq!(summed, identity(three, Duplicates::Events));
    for duplicates in [Duplicates::Events, Duplicates::Collapse] {
        assert_eq!(identity(one, duplicates), single, "{duplicates:?}");
    }
    assert_eq!(identity(three, Duplicates::Collapse), single);
}

/// A directed graph with repeated pairs and loops, with and without the in-adjacency.
fn with_and_without(duplicates: Duplicates) -> (Vec<u8>, Vec<u8>) {
    let graph = GraphOptions {
        directed: true,
        self_loops: SelfLoops::Keep,
        duplicates,
    };
    let text = mixed_text(5_000, 0);
    let with = Run::new(graph);
    let (reference, report) = with.bytes(&text).unwrap();
    assert!(report.in_adjacency);
    let without = Run {
        in_adjacency: false,
        ..with
    };
    let (bytes, report) = without.bytes(&text).unwrap();
    assert!(!report.in_adjacency && section_of(&bytes, IN_INDEX).is_none());
    (reference, bytes)
}

/// The in-adjacency added to a file built without it has the bytes the build writes,
/// in memory and with spills, so the graph keeps its identity; a second call adds
/// nothing; an undirected graph is refused.
#[test]
fn the_in_adjacency_added_later_is_the_one_the_build_writes() {
    for duplicates in [Duplicates::Events, Duplicates::Collapse] {
        let (reference, without) = with_and_without(duplicates);
        let events = duplicates == Duplicates::Events;
        assert_eq!(section_of(&reference, IN_EVENTS).is_some(), events);
        let identity = |bytes: &[u8]| {
            Container::open(MemorySource::new(bytes))
                .unwrap()
                .graph_identity()
                .unwrap()
        };
        // One identity with or without the in-adjacency, and a result stored before it
        // is added is served after.
        assert_eq!(identity(&without), identity(&reference));
        let key = ResultKey::new(identity(&without), "pagerank", 1, true).unwrap();
        let mut writer = Writer::update(MemorySource::new(without.clone())).unwrap();
        writer
            .add_result(&key, &Provenance::default(), &[0.25_f64, 0.75])
            .unwrap();
        writer.commit().unwrap();
        let with_result = writer.into_sink().into_inner();
        for (budget, tuning) in [(1 << 30, &BUILD_TUNING), (3 << 20, &SPILLING)] {
            let memory = Memory::from(Arc::new(Budget::new(budget)));
            let threads = NonZeroUsize::new(4).unwrap();
            let sink = MemorySource::new(with_result.clone());
            let (sink, added) =
                add_tuned(sink, &memory, &MemoryScratch, threads, &Silent, tuning).unwrap();
            assert!(added);
            let bytes = sink.into_inner();
            for name in [IN_DATA, IN_INDEX, IN_EVENTS, IN_STATS] {
                assert!(
                    section_of(&bytes, name) == section_of(&reference, name),
                    "{name}"
                );
            }
            assert_eq!(identity(&bytes), identity(&reference));
            let kept = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let served = kept
                .find_result(&key)
                .unwrap()
                .expect("the result stored before");
            let mut values = [0.0_f64; 2];
            served.read(0, &mut values).unwrap();
            assert_eq!(values, [0.25, 0.75]);
            let checked =
                check(MemorySource::new(&bytes[..]), &Memory::unlimited(), &Silent).unwrap();
            assert!(checked.in_adjacency);
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let provenance = file.get(IN_INDEX).unwrap().provenance.as_deref();
            assert_eq!(provenance, Some(PROVENANCE));
            let again = add_in_adjacency(
                MemorySource::new(bytes.clone()),
                &memory,
                &MemoryScratch,
                threads,
                &Silent,
            )
            .unwrap();
            assert!(!again.1 && again.0.into_inner() == bytes);
        }
    }
    let (undirected, _) = Run::new(GraphOptions::default())
        .bytes(&mixed_text(500, 0))
        .unwrap();
    let refused = add_in_adjacency(
        MemorySource::new(undirected),
        &Memory::unlimited(),
        &MemoryScratch,
        NonZeroUsize::MIN,
        &Silent,
    );
    assert!(
        matches!(refused, Err(BuildError::Undirected)),
        "{refused:?}"
    );
}

/// A transposition that reads many blocks of out-lists, with events, every bucket
/// spilled: the in-lists are the transpose, multiplicities included, the file is sound,
/// and the bytes are those of a build with the default sizes.
#[test]
fn a_transposition_over_many_blocks_is_the_transpose() {
    let graph = GraphOptions {
        directed: true,
        self_loops: SelfLoops::Keep,
        duplicates: Duplicates::Events,
    };
    let text = mixed_text(300_000, 0);
    let tuning = BuildTuning {
        transpose_block: 16,
        resident_items: 40,
        ..BUILD_TUNING
    };
    let small = Run {
        tuning: &tuning,
        ..Run::new(graph)
    };
    let (bytes, report) = small.bytes(&text).unwrap();
    assert_eq!(report.regime, Regime::OnDisk);
    let out = AdjacencyIndex::parse(&section_of(&bytes, OUT_INDEX).unwrap()).unwrap();
    let blocks = transpose_blocks(&out, tuning.transpose_block).len() - 1;
    assert!(blocks >= 5, "{blocks} blocks");
    let stored = read_back(&bytes);
    assert!(stored.events_section);
    let inn = stored.in_lists.as_ref().expect("an in-adjacency");
    assert!(*inn == transposed(&stored.lists), "not the transpose");
    let deep = verify(
        &MemorySource::new(&bytes[..]),
        Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    assert!(deep.is_intact(), "{:?}", deep.problems);
    assert_eq!(deep.adjacencies.len(), 2);
    let (default, _) = Run::new(graph).bytes(&text).unwrap();
    assert!(bytes == default, "the block size changed the bytes");
}

/// Adding the in-adjacency is an update by the container's commit protocol: a refusal
/// for the budget, or a write that fails at any point, leaves the file as it was.
#[test]
fn a_failed_addition_leaves_the_graph_as_it_was() {
    let (_, without) = with_and_without(Duplicates::Events);
    let add = |sink: &mut FailingSink, budget: u64| {
        let memory = Memory::from(Arc::new(Budget::new(budget)));
        add_in_adjacency(sink, &memory, &MemoryScratch, NonZeroUsize::MIN, &Silent)
            .map(|(_, added)| added)
    };
    let unchanged = |sink: &FailingSink| {
        let bytes: &[u8] = sink.inner.as_slice().unwrap();
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        assert_eq!(file.generation(), 1);
        assert!(file.get(IN_INDEX).is_none());
        let checked = check(MemorySource::new(bytes), &Memory::unlimited(), &Silent).unwrap();
        assert!(!checked.in_adjacency);
    };
    let fresh = |ok| FailingSink {
        inner: MemorySource::new(without.clone()),
        ok,
        written: 0,
    };
    let mut counting = fresh(u64::MAX);
    assert!(add(&mut counting, 1 << 30).unwrap());
    let total = counting.written;
    for ok in (0..total).step_by(usize::try_from(total / 23).unwrap()) {
        let mut sink = fresh(ok);
        let result = add(&mut sink, 1 << 30);
        assert!(
            matches!(result, Err(BuildError::Container(_))),
            "failing after {ok} bytes: {result:?}"
        );
        unchanged(&sink);
    }
    let mut sink = fresh(u64::MAX);
    let refused = add(&mut sink, 64 << 10);
    assert!(matches!(refused, Err(BuildError::Budget(_))), "{refused:?}");
    unchanged(&sink);
}

/// The bitmap of integer identifiers ends at an identifier of 64 or more for each
/// identifier the text can hold, one for two bytes and one more: in 8,009 bytes, at
/// 256,320. A last row that names 256,319 takes a table in the bitmap; one that names
/// 256,320 ends it there.
#[test]
fn the_bitmap_of_integer_identifiers_ends_where_the_text_cannot_hold_as_many() {
    let bitmap_peak = |last: u64| {
        let text = format!("{}0\t{last}\n", "0\t1\n".repeat(2_000));
        assert_eq!(text.len(), 8_009);
        let run = Run::new(GraphOptions::default());
        let reader = open_with_chunk(
            MemorySource::new(text.as_bytes()),
            &run.text_options(),
            1 << 20,
        )
        .unwrap();
        let budget = Arc::new(Budget::new(1 << 30));
        let options = BuildOptions::new(run.graph, NonZeroUsize::new(2).unwrap());
        let memory = Memory::from(Arc::clone(&budget));
        let sink = MemorySource::new(Vec::new());
        build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
        let report = budget.report();
        let bitmap = |p: &&everygraph_core::PurposeUsage| p.purpose == "id dictionary dense bitmap";
        report.purposes.iter().find(bitmap).map_or(0, |p| p.peak)
    };
    let limit = 64 * (8_009 / 2 + 1);
    assert!(bitmap_peak(limit - 1) > bitmap_peak(limit));
}

/// The sample of an input of one block counts what the block holds: its rows, its
/// distinct identifiers, which are then the input's, and the largest of integers from 0.
/// The plan made from it counts the set of those integers while they are read, and the
/// lengths of text identifiers: more for longer ones.
#[test]
fn the_sample_of_one_block_counts_its_identifiers() {
    let sample = |text: &str| {
        let options = Run::new(GraphOptions::default()).text_options();
        let options = TextOptions {
            ids: IdType::Auto,
            ..options
        };
        let reader =
            open_with_chunk(MemorySource::new(text.as_bytes()), &options, 1 << 22).unwrap();
        Sample::within(&reader, &Memory::unlimited(), &Silent)
            .unwrap()
            .unwrap()
    };
    // The identifiers in the plan of a build on one thread: the dictionary's working set.
    let identifiers = |sample: &Sample| {
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let needs = needs(sample, &options, u64::MAX, Rounding::NONE);
        let stage = &needs.stages[0];
        assert_eq!(stage.name, "identifiers");
        stage.needs.iter().map(|n| n.least).sum::<u64>()
    };
    let rows = |n: u64, key: &dyn Fn(u64) -> String| -> String {
        (0..n)
            .map(|i| format!("{}\t{}\n", key(i), key((i * 7 + 1) % n)))
            .collect()
    };
    let integers = sample(&rows(300_000, &|i| (3 * i).to_string()));
    assert_eq!((integers.rows, integers.blocks), (300_000, 1));
    assert_eq!((integers.distinct(), integers.nodes()), (300_000, 300_000));
    assert_eq!(integers.sets[0].largest, Some(3 * 299_999));
    // 14 ranges of bitmaps, 8 KiB each, beside a worker.
    let few = sample(&rows(300, &|i| (3 * i).to_string()));
    assert!(identifiers(&integers) > identifiers(&few) + 13 * 8_192);
    let short = sample(&rows(50_000, &|i| format!("k{i}")));
    assert_eq!(
        (short.distinct(), short.nodes(), short.sets[0].largest),
        (50_000, 50_000, None)
    );
    let long = sample(&rows(50_000, &|i| format!("k{i:0>300}")));
    assert!(identifiers(&long) > identifiers(&short) + 50_000 * 290);
}

/// What a plan says of the identifiers of an input is near what the input has, and not below it,
/// where the rows are together by one end, as programs write them: the papers of a table have two
/// authors each, one after the other, and the text of a graph has each edge once, by its smaller
/// end. The source of truth is the identifiers that the text was made of. It fails when how often
/// the first part sees each (Chao's estimate) is taken for all of them, when each part is taken to
/// bring as many as the first, or when integers reach no further than the largest of the parts
/// sampled, or past the last part.
#[test]
fn the_identifiers_said_of_an_input_are_near_those_that_it_has() {
    const ROWS: u64 = 400_000;
    let likely = |row: &dyn Fn(u64) -> String| {
        let text: String = (0..ROWS).map(row).collect();
        let options = Run::new(GraphOptions::default()).text_options();
        let options = TextOptions {
            ids: IdType::Auto,
            ..options
        };
        let reader =
            open_with_chunk(MemorySource::new(text.as_bytes()), &options, 1 << 18).unwrap();
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent);
        let sample = sample.unwrap().unwrap();
        (sample.nodes(), sample.likely().nodes())
    };
    let any = |i: u64, of: u64| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % of;
    let (papers, authors) = (ROWS / 2, ROWS / 8);
    let (seen, said) = likely(&|i| format!("a{}\tp{}\n", any(i, authors), i / 2));
    let truth = papers + authors;
    assert!(seen < truth, "{seen}");
    assert!((truth..2 * truth).contains(&said), "{said} of {truth}");

    // Neighbours that are near, and any of them.
    let each = 40;
    let near = likely(&|i| format!("{}\t{}\n", i / each, i / each + 1 + i % each)).1;
    let far = likely(&|i| format!("{}\t{}\n", i / each, any(i, ROWS / each))).1;
    for (said, truth) in [(near, ROWS / each + each), (far, ROWS / each)] {
        assert!(
            (truth * 9 / 10..=truth * 11 / 10).contains(&said),
            "{said} of {truth}"
        );
    }
}

/// The cut counts the in-lists of a directed graph that gets its in-adjacency, and of no
/// other graph: the least of its plan is the same for an undirected graph with and
/// without the option, and larger for a directed graph with it than without. The build tells its
/// identifiers once they are read, once, as many as its nodes, with a plan from there that counts
/// the rows and the identifiers read, whatever the sample.
#[test]
fn the_cut_counts_the_in_lists_of_a_directed_graph_with_its_in_adjacency_alone() {
    struct Seen {
        /// The sample of the input, and of one of 1,000 rows and identifiers more.
        samples: [Sample; 2],
        options: BuildOptions,
        identifiers: std::sync::Mutex<Vec<(u64, bool)>>,
        cut: std::sync::OnceLock<u64>,
    }

    impl Progress for Seen {
        fn identifiers(
            &self,
            read: &Identifiers<'_>,
        ) -> Result<NonZeroUsize, everygraph_core::InsufficientBudget> {
            // The plan once the identifiers are read counts the rows and the
            // identifiers read, not the sample's.
            let [needs, other] = self
                .samples
                .each_ref()
                .map(|s| read.needs(s, &self.options, u64::MAX));
            self.identifiers
                .lock()
                .unwrap()
                .push((read.nodes(), needs == other));
            Ok(read.threads())
        }

        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            let needs = cut.needs(2, 1 << 30, MappedRows::GiveBack);
            let stage = |s: &BuildStage| s.needs.iter().map(|n| n.least).sum::<u64>();
            let least = needs.stages.iter().map(stage).max().unwrap_or(0);
            let _ = self.cut.set(least);
            Ok((cut.resources(), MappedRows::GiveBack))
        }
    }

    let text = mixed_text(2_000, 0);
    let least = |directed: bool, in_adjacency: bool| {
        let graph = GraphOptions {
            directed,
            ..GraphOptions::default()
        };
        let run = Run {
            in_adjacency,
            threads: 2,
            ..Run::new(graph)
        };
        let reader =
            open_with_chunk(MemorySource::new(&text[..]), &run.text_options(), run.chunk).unwrap();
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent)
            .unwrap()
            .unwrap();
        let mut more = sample.clone();
        more.rows += 1_000;
        more.sets[0].nodes += 1_000;
        let mut options = BuildOptions::new(graph, NonZeroUsize::new(run.threads).unwrap());
        options.in_adjacency = in_adjacency;
        let seen = Seen {
            samples: [sample, more],
            options,
            identifiers: std::sync::Mutex::default(),
            cut: std::sync::OnceLock::new(),
        };
        let sink = MemorySource::new(Vec::new());
        let (sink, _) = run
            .build_into(MemorySource::new(&text[..]), sink, &seen)
            .unwrap();
        let stored = read_back(&sink.into_inner());
        let nodes = u64::try_from(stored.keys.len()).unwrap();
        assert_eq!(seen.identifiers.into_inner().unwrap(), [(nodes, true)]);
        seen.cut.into_inner().unwrap()
    };
    assert_eq!(least(false, true), least(false, false));
    assert!(least(true, true) > least(true, false));
}

/// The cut counts what the ledger held up to it: the dictionary was built in the room
/// the first pass left beside the digests and the tallies, and the cut's first stage
/// counts that room, no less, so that it holds at least the ledger's peak until then.
/// From the least budget that reaches the cut up, where the room caps the dictionary, to
/// those with room for all its passes need, which is then what the stage counts: a lone
/// task of theirs takes what is left, and needs no more. A cap tighter than the room
/// (`digests + 4 × tallies`) fails here; one looser than it fails the planner's build tests
/// (`everygraph-engine`, `tests/planner/builds.rs`).
#[test]
fn the_cut_counts_what_the_ledger_held_before_it() {
    /// The first stage of the cut's plan, and the ledger's peak at the cut.
    struct AtCut {
        budget: Arc<Budget>,
        threads: usize,
        seen: std::sync::OnceLock<(u64, u64)>,
    }

    impl Progress for AtCut {
        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            let needs = cut.needs(self.threads, self.budget.limit(), MappedRows::GiveBack);
            let first = &needs.stages[0].needs;
            let counted = first.iter().map(|n| n.least).sum();
            let _ = self.seen.set((counted, self.budget.peak()));
            Ok((cut.resources(), MappedRows::GiveBack))
        }
    }

    // Text keys over many blocks, every fiftieth row invalid.
    let text: String = (0..20_000_u64)
        .map(|i| {
            if i % 50 == 49 {
                "x\n".to_owned()
            } else {
                format!("k{}\tk{}\n", i * 7_919 % 15_013, i / 3)
            }
        })
        .collect();
    let text_options = TextOptions {
        delimiter: Delimiter::Byte(b'\t'),
        on_invalid: everygraph_ingest::text::OnInvalid::Skip,
        ..TextOptions::default()
    };
    for threads in [1, 4] {
        let at_cut = |ledger: u64| {
            let reader =
                open_with_chunk(MemorySource::new(text.as_bytes()), &text_options, 1 << 12)
                    .unwrap();
            let budget = Arc::new(Budget::new(ledger));
            let progress = AtCut {
                budget: Arc::clone(&budget),
                threads,
                seen: std::sync::OnceLock::new(),
            };
            let options =
                BuildOptions::new(GraphOptions::default(), NonZeroUsize::new(threads).unwrap());
            // Refused or not after the cut: only the cut is looked at.
            let _ = build(
                &reader,
                &options,
                &Memory::from(budget),
                &MemoryScratch,
                MemorySource::new(Vec::new()),
                &progress,
            );
            progress.seen.into_inner()
        };
        let (mut low, mut high) = (0_u64, 1_u64 << 30);
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if at_cut(mid).is_some() {
                high = mid;
            } else {
                low = mid;
            }
        }
        let seen: Vec<_> = (0..32)
            .filter_map(|i| at_cut(high + i * 4_000).map(|s| (high + i * 4_000, s)))
            .collect();
        let all = seen.iter().map(|(_, (first, _))| *first).max().unwrap();
        assert!(
            seen.iter().any(|(_, (first, _))| *first < all) && all < seen[31].0,
            "{threads} threads: the room caps the dictionary at some budgets: {seen:?}"
        );
        for (ledger, (first, peak)) in seen {
            assert!(
                first >= peak.min(all),
                "{threads} threads, ledger {ledger}: the cut counts {first}, the ledger held {peak}"
            );
        }
    }
}

/// The dictionary's header stores fixed widths of 1 to 64 bytes (`ids`, "Header codes";
/// `ids::tests` builds 64): a column or a kind outside them is refused before a key is
/// read, by the dictionary's build and by a collector, and before any work by a graph's
/// `keys`, which then begins no phase.
#[test]
fn widths_the_header_cannot_store_are_refused_before_a_key_is_read() {
    use everygraph_ingest::ids::{self, Batches, Collector, DictionaryError, KeySource, build_set};
    struct Unread(IdColumnType);
    impl KeySource for Unread {
        fn column(&self) -> IdColumnType {
            self.0
        }
        fn chunks(&self) -> usize {
            1
        }
        fn read_chunk(&self, _: usize, _: &mut Batches<'_>) -> Result<(), DictionaryError> {
            panic!("a key was read before the refusal")
        }
    }
    /// Counts the phases begun.
    struct Begun(std::sync::Mutex<Vec<BuildPhase>>);
    impl Progress for Begun {
        fn begin(&self, phase: BuildPhase, _: Option<u64>) {
            self.0.lock().unwrap().push(phase);
        }
    }
    let budget = Budget::new(1 << 28);
    let utf8 = IdColumnType::Utf8;
    let fixed = |width| {
        (
            IdColumnType::FixedBinary { width },
            KeyKind::Fixed { width },
        )
    };
    let hex = |digits| KeyKind::Hex {
        prefixed: false,
        digits,
    };
    let refused = [
        fixed(0),
        fixed(65),
        fixed(u8::MAX),
        (utf8, hex(0)),
        (utf8, hex(129)),
        (utf8, hex(u8::MAX)),
        (utf8, KeyKind::Base58 { width: 0 }),
        (utf8, KeyKind::Base58 { width: 65 }),
        (utf8, KeyKind::Base58 { width: u8::MAX }),
        (IdColumnType::Int { bits: 7 }, KeyKind::Integers),
    ];
    let unsupported =
        |r: Result<_, DictionaryError>| matches!(r, Err(DictionaryError::Unsupported(_)));
    let text = b"a b\n";
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    for (column, kind) in refused {
        let mut options = ids::BuildOptions::default();
        options.kind = Some(kind);
        let built = build_set(&Unread(column), &options, &budget, &MemoryScratch);
        assert!(unsupported(built.map(|_| ())), "{kind:?}");
        let collector = Collector::new(column, kind, &options, &budget, &MemoryScratch);
        assert!(unsupported(collector.map(|_| ())), "{kind:?}");
        if column == utf8 {
            let mut graph = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
            graph.ids = options;
            let begun = Begun(std::sync::Mutex::new(Vec::new()));
            let memory = Memory::unlimited();
            let keys = keys(&reader, &graph, &memory, &MemoryScratch, &begun);
            assert!(
                matches!(
                    keys,
                    Err(BuildError::Dictionary(DictionaryError::Unsupported(_)))
                ),
                "{kind:?}"
            );
            assert_eq!(*begun.0.lock().unwrap(), [], "{kind:?}");
        } else {
            // Refused before the sample is read to detect the kind.
            let options = ids::BuildOptions::default();
            let built = build_set(&Unread(column), &options, &budget, &MemoryScratch);
            assert!(unsupported(built.map(|_| ())), "{column:?}");
        }
    }
    assert_eq!(budget.used(), 0, "nothing reserved");
}

/// A build is asked before each part reads its input whether its plan fits
/// (`Progress::admit`): before `keys`, and before `lists` when the keys are kept from
/// another run, as a job that resumes keeps them. Refused there, `lists` reads nothing
/// and writes no section.
#[test]
fn a_build_resumed_from_its_keys_is_refused_before_it_reads_again() {
    /// Refuses to start, and counts the phases begun.
    struct Refusing(std::sync::Mutex<Vec<BuildPhase>>);
    impl Progress for Refusing {
        fn begin(&self, phase: BuildPhase, _: Option<u64>) {
            self.0.lock().unwrap().push(phase);
        }
        fn admit(&self) -> Result<(), everygraph_core::InsufficientBudget> {
            Err(everygraph_core::InsufficientBudget::new("ingest", 2, 1))
        }
    }
    let text = b"1 2\n2 3\n3 1\n";
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let memory = Memory::unlimited();
    let keys = keys(&reader, &options, &memory, &MemoryScratch, &Silent).unwrap();
    let refusing = Refusing(std::sync::Mutex::new(Vec::new()));
    let sink = MemorySource::new(Vec::new());
    let built = lists(
        &reader,
        &keys,
        &options,
        &memory,
        &MemoryScratch,
        sink,
        &refusing,
    );
    assert!(matches!(built, Err(BuildError::Budget(_))), "{built:?}");
    assert!(refusing.0.lock().unwrap().is_empty());
}
