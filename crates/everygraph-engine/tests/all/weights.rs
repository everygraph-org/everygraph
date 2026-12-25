// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The weight of a pair is what `docs/spec/graph-semantics.md` § 4.1 says, for every
//! operation of the registry, on graph files that the ingest wrote: two relations that need
//! no reference, and the oracle's references for the operations that read a weight.

#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods, reason = "test code: small graphs")]

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, NodeId, Rounding};
use everygraph_engine::hints::Hints;
use everygraph_engine::planner::{
    self, Force, GraphFacts, Machine, Origin, Plan, Regime, Request, Tier,
};
use everygraph_engine::run::{
    Call, Column, FileAdjacency, RunError, Session, Table, execute, store, stored,
};
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_ingest::build::{self, BuildOptions, Duplicates, GraphOptions, SelfLoops, Silent};
use everygraph_ingest::graph::Graph as Opened;
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::{Header, TextOptions, TextReader};
use everygraph_kernels::operation::Value;
use everygraph_kernels::result::Fact;
use everygraph_oracle::compare::tolerance;
use everygraph_oracle::corpus::{Tier as Corpus, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{self as oracle, Graph};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::{reference, relations};

use crate::schema;

/// The rows `rows` of a graph of the nodes that they name.
fn graph(name: &str, directed: bool, rows: &[(u32, u32)]) -> Graph {
    let mut g = Graph::with_nodes(name, 0, directed);
    g.n = rows.iter().map(|&(u, v)| u.max(v) + 1).max().unwrap_or(0);
    (g.src, g.dst) = rows.iter().copied().unzip();
    g
}

/// `g` with a loop row at each node without a row, which names it: the ingest knows no
/// other node. Its loops are dropped, so that the nodes stay isolated, unless `g` keeps
/// them; then a row names each node already, or the graph is `None`.
fn named(mut g: Graph) -> Option<Graph> {
    let mut seen = vec![false; g.n as usize];
    for &v in g.src.iter().chain(&g.dst) {
        seen[v as usize] = true;
    }
    let isolated: Vec<u32> = (0..g.n).filter(|&v| !seen[v as usize]).collect();
    let keeps = g.semantics.self_loops == oracle::SelfLoops::Keep;
    if g.rows() == 0 || (keeps && !isolated.is_empty()) {
        return None;
    }
    g.time = None;
    if let Some(w) = &mut g.weight {
        w.resize(w.len() + isolated.len(), 1.0);
    }
    g.src.extend(&isolated);
    g.dst.extend(&isolated);
    Some(g)
}

/// The graphs of the tests: an undirected and a directed graph with a repeated row; a ring
/// with one opposite arc; repeated kept loops, isolated nodes, weights of 0; and the graphs
/// of the oracle's CI corpus of at most 400 nodes. Each weight is a multiple of 1/4, so
/// that every sum of weights is exact in any order.
fn graphs() -> Vec<Graph> {
    let repeated = |directed| {
        graph(
            "repeated",
            directed,
            &[(0, 1), (0, 1), (0, 1), (0, 1), (1, 2)],
        )
    };
    let ring = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 0), (1, 0)];
    let mut loops = graph(
        "loops",
        true,
        &[
            (0, 0),
            (0, 0),
            (0, 1),
            (1, 0),
            (1, 2),
            (1, 2),
            (2, 2),
            (3, 2),
            (3, 0),
        ],
    );
    loops.semantics.self_loops = oracle::SelfLoops::Keep;
    let mut isolated = graph("isolated", true, &[(0, 1), (1, 0), (1, 0), (2, 4), (4, 2)]);
    isolated.n = 7;
    let corpus = specs(Corpus::Ci).into_iter().map(|s| generate(&s));
    let corpus = corpus.filter(|g| g.n <= 400).map(|mut g| {
        for w in g.weight.iter_mut().flatten() {
            *w = (*w * 4.0).round() / 4.0;
        }
        g
    });
    let mut weighted = loops.clone();
    weighted.name = "weighted loops".into();
    weighted.weight = Some(vec![1.0, 0.25, 0.0, 2.5, 0.0, 0.0, 3.0, 1.0, 0.5]);
    let own = [
        weighted,
        repeated(false),
        repeated(true),
        graph("ring", true, &ring),
        loops,
        isolated,
    ];
    own.into_iter().chain(corpus).filter_map(named).collect()
}

/// A graph file that the ingest wrote from the rows of an oracle's graph, open.
struct File {
    graph: Opened<MemorySource<Vec<u8>>>,
    facts: GraphFacts,
}

/// The rows of `g` in a graph file, by its semantics, its weights declared as `amount`;
/// with its in-lists or not. Node `v` of the oracle is node `v` of the file.
fn file(g: &Graph, in_adjacency: bool) -> File {
    let mut text = String::new();
    for (i, (u, v)) in g.src.iter().zip(&g.dst).enumerate() {
        text += &match &g.weight {
            Some(w) => format!("{u}\t{v}\t{:?}\n", w[i]),
            None => format!("{u}\t{v}\n"),
        };
    }
    written(&text, g, in_adjacency)
}

/// As [`file`], from the rows of `text`, whose third column is the weight when there is one.
fn written(text: &str, g: &Graph, in_adjacency: bool) -> File {
    let text = match text.lines().next().map(|l| l.split('\t').count()) {
        Some(3) => format!("a\tb\tamount\n{text}"),
        _ => format!("a\tb\n{text}"),
    };
    let read = TextOptions {
        header: Header::Present,
        weight: text.starts_with("a\tb\tamount").then(|| "amount".into()),
        ..TextOptions::default()
    };
    let reader = TextReader::open(MemorySource::new(text.as_bytes()), &read).unwrap();
    let options = GraphOptions {
        directed: g.directed,
        self_loops: match g.semantics.self_loops {
            oracle::SelfLoops::Drop => SelfLoops::Drop,
            oracle::SelfLoops::Keep => SelfLoops::Keep,
        },
        duplicates: match g.semantics.duplicates {
            oracle::Duplicates::Events => Duplicates::Events,
            oracle::Duplicates::Collapse => Duplicates::Collapse,
            oracle::Duplicates::Sum => Duplicates::Sum,
        },
    };
    let mut options = BuildOptions::new(options, NonZeroUsize::MIN);
    options.in_adjacency = in_adjacency;
    let memory = Memory::unlimited();
    let sink = MemorySource::new(Vec::new());
    let (sink, _) = build::build(&reader, &options, &memory, &MemoryScratch, sink, &Silent)
        .unwrap()
        .commit(Provenance::default())
        .unwrap();
    let bytes = ByteSource::len(&sink);
    let graph = Opened::open(sink, &memory).unwrap();
    assert_eq!(graph.nodes(), g.n, "{}", g.name);
    let last = graph.dictionary(&memory).unwrap().key(NodeId::new(g.n - 1));
    assert_eq!(last.unwrap().to_string(), (g.n - 1).to_string());
    let facts = facts(&graph, bytes);
    File { graph, facts }
}

/// What the host tells the planner of an open graph file of `bytes` bytes.
fn facts(graph: &Opened<MemorySource<Vec<u8>>>, bytes: u64) -> GraphFacts {
    let memory = Memory::unlimited();
    let stats = graph.stats(&memory).unwrap();
    let mut facts = GraphFacts {
        directed: graph.directed(),
        in_size: stats.in_lists,
        in_memory: true,
        hints: Hints::of(graph.container(), graph.directed(), graph.nodes()).unwrap(),
        ..GraphFacts::of(graph.index(), &stats.profile, None, bytes, graph.edges())
    };
    if let (Some(index), Some(inn)) = (graph.in_index(), graph.in_stats(&memory).unwrap()) {
        facts = facts.with_in(index, &inn.profile);
    }
    facts
}

const MACHINE: Machine = Machine {
    cores: NonZeroUsize::new(8).unwrap(),
    hardware_threads: NonZeroUsize::new(8).unwrap(),
    memory: None,
    storage: None,
    pages: Rounding::NONE,
};

impl File {
    fn plan(&self, call: &Call, budget: u64, force: Force) -> Plan {
        let request = Request {
            memory: Some((budget, Origin::Argument)),
            force,
            ..Request::default()
        };
        planner::plan(call, &self.facts, &MACHINE, &request).unwrap()
    }

    /// The run of `call` as `force` says, in the smallest budget of its plan.
    fn run_forced(&self, call: &Call, force: Force) -> Result<Table, RunError> {
        let plan = self.plan(call, 1 << 40, force);
        // Its run stays within what the plan counts for it.
        let budget = Arc::new(Budget::new(plan.run_bytes()));
        let table = self.execute(&plan, &Memory::from(Arc::clone(&budget)))?;
        assert!(budget.peak() <= plan.run_bytes());
        Ok(table)
    }

    fn execute(&self, plan: &Plan, memory: &Memory) -> Result<Table, RunError> {
        let graph = &self.graph;
        let held = Memory::unlimited();
        let (data, back) = (graph.data().unwrap(), graph.in_data().ok());
        let events = [
            graph.events(&held).unwrap(),
            graph.in_events(&held).unwrap(),
        ];
        let lists = FileAdjacency {
            file: graph.container(),
            index: graph.index(),
            data: &data,
            stream: None,
            inn: graph
                .in_index()
                .zip(back.as_ref())
                .map(|(i, d)| (i, d as _)),
            events: events.each_ref().map(|e| e.as_ref().map(|(e, _)| e)),
            directed: graph.directed(),
        };
        execute(plan, &lists, memory, &mut Session::new(), &|_| {}, None)
    }

    fn run(&self, call: &Call) -> Table {
        self.run_forced(call, Force::default())
            .unwrap_or_else(|e| panic!("{} {:?}: {e}", call.name(), call.parameters()))
    }
}

/// The column of `table` named `name`, each value as bits.
fn column(table: &Table, name: &str) -> Vec<u64> {
    let (_, column, _) = table
        .columns()
        .find(|(spec, ..)| spec.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    match column {
        Column::Node(v) | Column::U32(v) => v.iter().map(|&x| u64::from(x)).collect(),
        Column::U64(v) => v.iter().copied().collect(),
        Column::I64(v) => v.iter().map(|x| x.cast_unsigned()).collect(),
        Column::F32(v) => v.iter().map(|x| u64::from(x.to_bits())).collect(),
        Column::F64(v) => v.iter().map(|x| x.to_bits()).collect(),
        Column::Bool(v) => v.iter().map(|&x| u64::from(x)).collect(),
    }
}

/// Asserts that `a` and `b` have the same bits in each column that both have, and the same
/// facts.
fn assert_same(a: &Table, b: &Table, what: &str) {
    let names = |t: &Table| -> Vec<&str> { t.columns().map(|(spec, ..)| spec.name).collect() };
    let of_b = names(b);
    let both: Vec<&str> = names(a).into_iter().filter(|n| of_b.contains(n)).collect();
    assert!(!both.is_empty(), "{what}");
    for name in both {
        assert_eq!(column(a, name), column(b, name), "{what}: {name}");
    }
    let facts = |t: &Table| -> Vec<(&str, Fact)> { t.facts().map(|(s, f)| (s.name, f)).collect() };
    assert_eq!(facts(a), facts(b), "{what}");
}

/// Every call of every operation of the registry that runs on `g`, with its weight column
/// too when it has one.
fn calls(g: &Graph) -> Vec<Call> {
    let entries = everygraph_engine::operations();
    let variants = entries.iter().flat_map(|e| e.variants(g.n / 2));
    let mut calls = Vec::new();
    for call in variants.filter(|c| c.needs(g.directed).is_ok()) {
        let edges = call.args().value("weight") == Some(&Value::Choice("edges"));
        if edges && g.weight.is_some() {
            calls.push(by_column(&call, "amount"));
        }
        calls.push(call);
    }
    calls
}

/// `call` with a pair weighed by the column `name`.
fn by_column(call: &Call, name: &str) -> Call {
    call.with("weight", Value::Text(name.into())).unwrap()
}

/// The rows of a pair summed into one edge weigh what they weigh as events, for every
/// operation of the registry. The exceptions of `docs/spec/graph-semantics.md` § 2.4 are
/// windows, the cost of a path and the counts of events: no operation of the registry gives
/// one of them.
///
/// It fails when the pair of a file read with `duplicates="sum"` weighs 1.
#[test]
fn rows_summed_into_one_edge_give_the_result_of_the_same_rows_as_events() {
    let mut checked = 0;
    for g in graphs() {
        let Some(h) = relations::summed(&g) else {
            continue;
        };
        let (events, summed) = (file(&g, true), file(&h, true));
        for call in calls(&g) {
            let what = format!("{} {} {:?}", g.name, call.name(), call.parameters());
            assert_same(&events.run(&call), &summed.run(&call), &what);
            checked += 1;
        }
    }
    assert!(checked > 1000, "{checked}");
}

/// Whether `call` ignores the direction of a directed graph
/// (`docs/spec/graph-semantics.md` § 6). An operation that is not named here fails the test
/// below: who registers it says which it is.
fn ignores_direction(call: &Call) -> bool {
    match (call.name(), call.entry().flag) {
        ("degrees" | "components" | "kcore" | "triangles" | "communities", None) => true,
        ("bfs", None) => call.args().value("direction") == Some(&Value::Choice("both")),
        ("pagerank", None) | ("components", Some("strong")) => false,
        ("triangles", Some("use_direction")) => false,
        other => panic!("does {other:?} ignore the direction?"),
    }
}

/// An operation that ignores the direction gives on a directed graph the result of the same
/// rows read as undirected, where a pair weighs what its two arcs weigh. A directed graph has
/// the columns `in_degree` and `out_degree` too, which count the arcs of one direction
/// (`docs/spec/graph-semantics.md` § 9).
///
/// It fails when one of two opposite arcs is dropped, or when a pair of the projection
/// weighs 1.
#[test]
fn operations_that_ignore_the_direction_read_a_directed_graph_as_the_undirected_one() {
    let mut checked = 0;
    for g in graphs() {
        let Some(h) = relations::undirected(&g) else {
            continue;
        };
        let (directed, undirected) = (file(&g, true), file(&h, true));
        for call in calls(&g).into_iter().filter(ignores_direction) {
            let what = format!("{} {} {:?}", g.name, call.name(), call.parameters());
            assert_same(&directed.run(&call), &undirected.run(&call), &what);
            checked += 1;
        }
    }
    assert!(checked > 500, "{checked}");
}

/// Asserts that `call` on `file`, of the rows of `g`, gives what the oracle computes on the
/// weights that a result of `call` declares ([`Call::weight`]).
fn assert_reference(file: &File, g: &Graph, call: &Call) {
    let mut g = g.clone();
    let weighted = match call.weight() {
        None => false,
        Some("edges") => {
            g.weight = None;
            true
        }
        Some(column) => {
            assert_eq!(column, "amount");
            true
        }
    };
    let g = &g;
    let table = file.run(call);
    let p = Projection::new(g);
    let what = format!("{} {:?}", g.name, call.parameters());
    let close = |got: f64, want: f64, kernel| {
        assert!(
            tolerance(kernel).close(got, want, g.n),
            "{what}: {got} {want}"
        );
    };
    match call.name() {
        "pagerank" => {
            let got = column(&table, "pagerank");
            let want = reference::pagerank(&p, 0.85, weighted, &[]);
            for (got, want) in got.into_iter().zip(want) {
                close(f64::from_bits(got), want, "pagerank");
            }
        }
        "communities" => {
            let found: Vec<u32> = column(&table, "community")
                .into_iter()
                .map(|c| u32::try_from(c).unwrap())
                .collect();
            let want = reference::modularity(&p, &found, 1.0, weighted);
            let Some(Fact::Real(got)) = table.fact("modularity") else {
                panic!("{what}: no modularity");
            };
            close(got, want, "modularity");
        }
        other => panic!("a reference of {other} on weighted pairs"),
    }
}

/// The calls of the registry that weigh a pair, with each weight that `g` has, at the
/// precision and the tolerance that a reference is compared at.
fn weighing(g: &Graph) -> impl Iterator<Item = Call> {
    let weighs = |c: &Call| c.entry().params.iter().any(|p| p.name == "weight");
    let exact = |c: Call| match c.name() {
        "pagerank" => c
            .with("tol", Value::Real(0.0))
            .and_then(|c| c.with("max_iter", Value::Count(250)))
            .unwrap(),
        _ => c,
    };
    let low = |c: &Call| c.args().value("precision") == Some(&Value::Choice("low"));
    (calls(g).into_iter().filter(weighs))
        .filter(move |c| !low(c))
        .map(exact)
}

/// Every operation that weighs a pair gives what the oracle gives on the weight that its
/// result declares: 1 for a call without a weight, else the number of edges of the pair.
#[test]
fn an_operation_reads_the_weight_that_its_result_declares() {
    for g in graphs() {
        for h in [Some(g.clone()), relations::summed(&g)]
            .into_iter()
            .flatten()
        {
            let file = file(&h, true);
            for call in weighing(&h) {
                assert_reference(&file, &h, &call);
            }
        }
    }
}

/// Each run is the same in every plan: on one thread or four, in memory, mapped or streamed,
/// from the compressed lists or their raw copy; and without in-lists in the file, where a
/// call that weighs an entry of them by other than 1 is refused.
///
/// It fails when a plan counts less than the weights and their buffers hold, or when a run
/// without in-lists weighs each pair 1.
#[test]
fn a_weighted_run_gives_the_same_bits_in_every_plan() {
    let (mut checked, mut refused) = (0, 0);
    let forces: Vec<Force> = [Regime::InMemory, Regime::Mapped, Regime::Streamed]
        .into_iter()
        .flat_map(|regime| [Tier::Compressed, Tier::Raw].map(|tier| (regime, tier)))
        .flat_map(|(regime, tier)| [1, 4].map(|threads| (regime, tier, threads)))
        .map(|(regime, tier, threads)| Force {
            regime: Some(regime),
            tier: Some(tier),
            threads: NonZeroUsize::new(threads),
            ..Force::default()
        })
        .collect();
    for g in graphs().into_iter().step_by(5) {
        for h in [Some(g.clone()), relations::summed(&g)]
            .into_iter()
            .flatten()
        {
            let (whole, bare) = (file(&h, true), file(&h, false));
            for call in weighing(&h).filter(Call::deterministic) {
                let what = format!("{} {} {:?}", h.name, call.name(), call.parameters());
                let expected = whole.run(&call);
                for file in [&whole, &bare] {
                    for &force in &forces {
                        match file.run_forced(&call, force) {
                            Ok(got) => assert_same(&expected, &got, &format!("{what} {force:?}")),
                            Err(RunError::Refused(r)) => {
                                assert_eq!(r.error, "Unsupported", "{what} {force:?}");
                                refused += 1;
                                continue;
                            }
                            Err(e) => panic!("{what} {force:?}: {e}"),
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 1000 && refused > 100, "{checked} {refused}");
}

/// In-lists that a run builds have neither events nor columns: a call that weighs a pair by
/// them is refused, also for the projection, and runs where each pair weighs 1.
#[test]
fn a_file_without_in_lists_weighs_only_pairs_that_weigh_one() {
    let weighed = |rows: &[(u32, u32)], rule| {
        let mut g = graph("bare", true, rows);
        g.semantics.duplicates = rule;
        file(&g, false)
    };
    let (events, sum) = (oracle::Duplicates::Events, oracle::Duplicates::Sum);
    for (rows, rule, code) in [
        (
            &[(0, 1), (0, 1), (1, 2)][..],
            events,
            Some("no_built_weights"),
        ),
        (&[(0, 1), (0, 1), (1, 2)], sum, Some("no_built_weights")),
        (&[(0, 1), (1, 0), (1, 2)], events, None),
        (&[(0, 1), (1, 0), (1, 2)], sum, None),
    ] {
        let bare = weighed(rows, rule);
        for name in ["pagerank", "communities"] {
            let call = everygraph_engine::call(name, [("weight", Value::Choice("edges"))]).unwrap();
            let refused = bare.plan(&call, 1 << 40, Force::default());
            let refused = refused
                .refusal()
                .map(|r| document(r)["cause"]["cannot"].clone());
            assert_eq!(refused, code.map(Into::into), "{name} {rows:?} {rule:?}");
        }
    }
}

/// The document of `refusal`, checked against its schema.
fn document(refusal: &planner::Refusal) -> serde_json::Value {
    let document = serde_json::from_str(&refusal.to_json()).unwrap();
    schema::check_schema("error:1", &document);
    document
}

/// A column with a value that a weight may not have is refused before any work, by its
/// statistics, naming it and what it holds, as an invalid input; also when the events of a
/// pair cancel. A call that does not read it runs. A column that the file does not hold is
/// refused too.
#[test]
fn a_column_that_cannot_weigh_is_refused_before_any_work() {
    let undirected = graph("bad", false, &[(0, 1), (0, 1), (1, 2)]);
    for (values, code) in [
        ([1.0, -1.0, 2.0], "negative_weights"),
        ([1.0, 0.5, f64::NAN], "nan_weights"),
        ([f64::INFINITY, 1.0, 1.0], "infinite_weights"),
        ([1.0, f64::MAX, f64::MAX], "weights_too_large"),
    ] {
        let mut g = undirected.clone();
        g.weight = Some(values.to_vec());
        let file = file(&g, true);
        for name in ["pagerank", "communities"] {
            let call = everygraph_engine::call(name, []).unwrap();
            file.run(&call);
            let bad = by_column(&call, "amount");
            let plan = file.plan(&bad, 1 << 40, Force::default());
            let refusal = plan.refusal().unwrap();
            let doc = document(refusal);
            assert_eq!(
                (&doc["error"], &doc["column"]),
                (&"InvalidInput".into(), &"amount".into())
            );
            assert_eq!(doc["cause"]["cannot"], code);
            assert_eq!(
                doc["cause"]["ways"][0]["change"]["parameters"]["weight"],
                "pairs"
            );
            let budget = Arc::new(Budget::unlimited());
            let ran = file.execute(&plan, &Memory::from(Arc::clone(&budget)));
            assert!(matches!(ran, Err(RunError::Refused(r)) if *r == *refusal));
            assert_eq!(budget.peak(), 0);

            let plan = file.plan(&by_column(&call, "price"), 1 << 40, Force::default());
            let doc = document(plan.refusal().unwrap());
            assert_eq!(
                (&doc["error"], &doc["column"]),
                (&"Unsupported".into(), &"price".into())
            );
            assert_eq!(doc["cause"]["cannot"], "no_property");
        }
    }
}

/// The values summed into one edge may cancel: the pair weighs their sum, 0, which is what
/// the file stores of them (`docs/spec/graph-semantics.md` § 2.4). It is still a pair.
#[test]
fn values_that_cancel_when_they_are_summed_weigh_nothing() {
    let rows = [(0, 1), (0, 1), (1, 2), (2, 3), (3, 1)];
    for directed in [false, true] {
        let mut g = graph("cancel", directed, &rows);
        g.semantics.duplicates = oracle::Duplicates::Sum;
        g.weight = Some(vec![5.0, -5.0, 1.0, 2.0, 0.5]);
        let cancelled = file(&g, true);
        g.weight = Some(vec![0.0, 0.0, 1.0, 2.0, 0.5]);
        for call in weighing(&g) {
            assert_reference(&cancelled, &g, &call);
        }
    }
}

/// A run on a plan that was made without the columns of the file ([`Hints::of`]) fails: it
/// never weighs each pair 1 in silence.
#[test]
fn a_plan_without_the_columns_of_the_file_does_not_run() {
    let mut g = graph("summed", false, &[(0, 1), (0, 1), (1, 2)]);
    g.semantics.duplicates = oracle::Duplicates::Sum;
    let mut file = file(&g, true);
    file.facts.hints = Hints::default();
    for name in ["pagerank", "communities"] {
        let call = everygraph_engine::call(name, [("weight", Value::Choice("edges"))]).unwrap();
        let plan = file.plan(&call, 1 << 40, Force::default());
        let ran = file.execute(&plan, &Memory::unlimited());
        assert!(matches!(ran, Err(RunError::Kernel(_))), "{name}");
    }
}

/// A result of a call that reads a column names it as an input
/// (`docs/spec/eg-container.md` § 6), so that the file serves it only while the column has
/// its values: the identity of a graph does not hold them. It is served for the same column
/// alone, also when the column has the name of another weight.
#[test]
fn a_stored_result_names_the_column_that_it_read() {
    let mut g = graph("stored", true, &[(0, 1), (0, 1), (1, 2), (2, 0)]);
    g.semantics.duplicates = oracle::Duplicates::Sum;
    g.weight = Some(vec![1.0, 2.0, 4.0, 0.5]);
    let file = file(&g, true);
    let bytes = file.graph.container().source().as_slice().unwrap();
    let memory = Memory::unlimited();
    let edges = everygraph_engine::call("pagerank", [("weight", Value::Choice("edges"))]).unwrap();
    let pairs = edges.with("weight", Value::Choice("pairs")).unwrap();
    for (call, input) in [
        (&pairs, None),
        (&edges, Some("adjacency.out.pair/arrow/edges")),
        (
            &by_column(&edges, "amount"),
            Some("adjacency.out.pair/arrow/amount"),
        ),
    ] {
        let mut writer = Writer::update(MemorySource::new(bytes.to_vec())).unwrap();
        let graph = (writer.graph_identity().unwrap(), true);
        let table = file.run(call);
        store(
            &mut writer,
            call,
            graph,
            &Provenance::default(),
            &table,
            &memory,
        )
        .unwrap();
        writer.commit().unwrap();
        let kept = Container::open(writer.into_sink()).unwrap();
        let [listed] = &kept.results().unwrap()[..] else {
            panic!("one result");
        };
        let inputs = listed.provenance.inputs.iter().map(|i| i.name.as_str());
        assert_eq!(inputs.collect::<Vec<_>>(), Vec::from_iter(input));
        assert!(listed.changed.is_empty());
        let others = [
            &pairs,
            &edges,
            &by_column(&edges, "amount"),
            &by_column(&edges, "pairs"),
        ];
        for other in others {
            let served = stored(&kept, other, true, g.n, &memory).unwrap();
            let same = other.parameters() == call.parameters();
            assert_eq!(served.is_some(), same, "{:?}", other.parameters());
        }
    }
}
