// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The weight of a pair is what `docs/spec/graph-semantics.md` § 4.1 says, for every
//! operation of the registry, on graph files that the ingest wrote: two relations that need
//! no reference, and the oracle's references for the operations that read a weight.

#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods, reason = "test code: small graphs")]

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, NodeId, ReadError, Rounding};
use everygraph_engine::hints::Hints;
use everygraph_engine::planner::{
    self, Force, GraphFacts, Machine, Origin, Plan, RefusedAt, Regime, Request, Tier,
};
use everygraph_engine::run::{
    Call, Column, FileAdjacency, Follow, RunError, Session, Table, execute_then, execute_with,
    store, stored,
};
use everygraph_engine::weights::{BadWeights, PairColumn, PairColumns};
use everygraph_format::adjacency::EventPlaces;
use everygraph_format::container::{Container, ContainerError, Provenance, Writer};
use everygraph_ingest::build::{self, BuildOptions, Duplicates, GraphOptions, SelfLoops, Silent};
use everygraph_ingest::graph::Graph as Opened;
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::{Header, TextOptions, TextReader};
use everygraph_kernels::edge_map::Error;
use everygraph_kernels::operation::{Runs, Value};
use everygraph_kernels::result::Fact;
use everygraph_oracle::compare::tolerance;
use everygraph_oracle::corpus::{Tier as Corpus, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{self as oracle, Graph};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::{reference, relations};

use crate::schema;

/// The rows `rows` of a graph of the nodes that they name.
pub(crate) fn graph(name: &str, directed: bool, rows: &[(u32, u32)]) -> Graph {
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
pub(crate) struct File<S: ByteSource = MemorySource<Vec<u8>>> {
    pub(crate) graph: Opened<S>,
    pairs: PairColumns,
    facts: GraphFacts,
}

/// The rows of `g` in a graph file, by its semantics, its weights declared as `amount`;
/// with its in-lists or not. Node `v` of the oracle is node `v` of the file.
pub(crate) fn file(g: &Graph, in_adjacency: bool) -> File {
    file_of(g, in_adjacency, "amount")
}

/// As [`file`], its weights declared as `column`.
fn file_of(g: &Graph, in_adjacency: bool, column: &str) -> File {
    let mut text = match g.weight {
        Some(_) => format!("a\tb\t{column}\n"),
        None => "a\tb\n".to_owned(),
    };
    for (i, (u, v)) in g.src.iter().zip(&g.dst).enumerate() {
        text += &match &g.weight {
            Some(w) => format!("{u}\t{v}\t{:?}\n", w[i]),
            None => format!("{u}\t{v}\n"),
        };
    }
    let read = TextOptions {
        header: Header::Present,
        weight: g.weight.is_some().then(|| column.into()),
        ..TextOptions::default()
    };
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
    let memory = Memory::unlimited();
    let file = read_text(&text, &read, options, in_adjacency);
    let graph = &file.graph;
    assert_eq!(graph.nodes(), g.n, "{}", g.name);
    let last = graph.dictionary(&memory).unwrap().key(NodeId::new(g.n - 1));
    assert_eq!(last.unwrap().to_string(), (g.n - 1).to_string());
    file
}

/// The graph file of `text`, read as the options say, with its in-lists or not, open.
pub(crate) fn read_text(
    text: &str,
    read: &TextOptions,
    options: GraphOptions,
    in_adjacency: bool,
) -> File {
    let memory = Memory::unlimited();
    let reader = TextReader::open_within(MemorySource::new(text.as_bytes()), read, &memory);
    let mut options = BuildOptions::new(options, NonZeroUsize::MIN);
    options.in_adjacency = in_adjacency;
    let sink = MemorySource::new(Vec::new());
    let built = build::build(
        &reader.unwrap(),
        &options,
        &memory,
        &MemoryScratch,
        sink,
        &Silent,
    );
    let (sink, _) = built.unwrap().commit(Provenance::default()).unwrap();
    open(sink)
}

/// The graph file that `source` holds, open.
pub(crate) fn open<S: ByteSource + Sync>(source: S) -> File<S> {
    let (bytes, memory) = (source.len(), Memory::unlimited());
    let graph = Opened::open(source, &memory).unwrap();
    let pairs = PairColumns::of(graph.container(), &memory).unwrap();
    let facts = facts(&graph, &pairs, bytes);
    File {
        graph,
        pairs,
        facts,
    }
}

/// What the host tells the planner of an open graph file of `bytes` bytes.
fn facts<S: ByteSource + Sync>(graph: &Opened<S>, pairs: &PairColumns, bytes: u64) -> GraphFacts {
    let memory = Memory::unlimited();
    let stats = graph.stats(&memory).unwrap();
    let mut facts = GraphFacts {
        directed: graph.directed(),
        in_memory: true,
        hints: Hints::of(graph.container(), graph.directed(), graph.nodes()).unwrap(),
        ..GraphFacts::of(graph.index(), &stats.profile, None, bytes, graph.edges())
    }
    .with_in_size(stats.in_lists);
    if let (Some(index), Some(inn)) = (graph.in_index(), graph.in_stats(&memory).unwrap()) {
        facts = facts.with_in(index, &inn.profile);
    }
    facts.with_pairs(pairs)
}

const MACHINE: Machine = Machine {
    cores: NonZeroUsize::new(8).unwrap(),
    hardware_threads: NonZeroUsize::new(8).unwrap(),
    memory: None,
    storage: None,
    pages: Rounding::NONE,
};

impl<S: ByteSource + Sync> File<S> {
    pub(crate) fn plan(&self, call: &Call, budget: u64, force: Force) -> Plan {
        let request = Request {
            memory: Some((budget, Origin::Argument)),
            force,
            ..Request::default()
        };
        let graph = &self.graph;
        let facts = (self.facts.clone()).with_asked(call, graph.index(), graph.in_index());
        planner::plan(call, &facts, &MACHINE, &request).unwrap()
    }

    /// The run of `call` as `force` says, in no more than its plan counts for it.
    fn run_forced(&self, call: &Call, force: Force) -> Result<Table, RunError> {
        let plan = self.plan(call, 1 << 40, force);
        // Its run stays within what the plan counts for it.
        let budget = Arc::new(Budget::new(plan.run_bytes()));
        let table = self.execute(&plan, &Memory::from(Arc::clone(&budget)))?;
        assert!(budget.peak() <= plan.run_bytes());
        Ok(table)
    }

    /// The most bytes that the run of `call` holds in what its plan counts for it, and those.
    pub(crate) fn peak(&self, call: &Call) -> (u64, u64) {
        let plan = self.plan(call, 1 << 40, Force::default());
        let budget = Arc::new(Budget::new(plan.run_bytes()));
        (self.execute(&plan, &Memory::from(Arc::clone(&budget))))
            .unwrap_or_else(|e| panic!("{e:?} in {} bytes: {call:?}", plan.run_bytes()));
        (budget.peak(), plan.run_bytes())
    }

    fn execute(&self, plan: &Plan, memory: &Memory) -> Result<Table, RunError> {
        Ok(self.followed(plan, memory)?.0)
    }

    /// The run of `plan`, and the entries it read.
    fn followed(&self, plan: &Plan, memory: &Memory) -> Result<(Table, u64), RunError> {
        let watch = Arc::default();
        let follow = Follow {
            stop: None,
            begin: &|_, _| {},
            counted: &|_, _| {},
            clock: None,
            watch: &watch,
        };
        let table = self.follow(plan, memory, &follow)?;
        Ok((table, watch.read()))
    }

    /// The run of `plan`, followed by `follow`.
    pub(crate) fn follow(
        &self,
        plan: &Plan,
        memory: &Memory,
        follow: &Follow<'_>,
    ) -> Result<Table, RunError> {
        self.lent(plan, |lists| {
            execute_then(plan, lists, memory, &mut Session::new(), follow, Ok)
        })
    }

    /// What `run` gives of the lists of the file, as a run of `plan` takes them.
    fn lent<T>(&self, plan: &Plan, run: impl FnOnce(&FileAdjacency<'_, S>) -> T) -> T {
        let graph = &self.graph;
        let held = Memory::unlimited();
        let (data, back) = (graph.data().unwrap(), graph.in_data().ok());
        let events = [
            graph.events(&held).unwrap(),
            graph.in_events(&held).unwrap(),
        ];
        // A query reads the events of its entries where they lie, as in the host.
        let events = events.map(|events| {
            let (events, _) = events?;
            let query = plan.call().entry().is_query();
            let places = query.then(|| Arc::new(EventPlaces::of(&events).unwrap()));
            Some(match places {
                Some(places) => events.with_places(places),
                None => events,
            })
        });
        let lists = FileAdjacency {
            file: graph.container(),
            index: graph.index(),
            data: data.data_part(),
            stream: None,
            inn: graph
                .in_index()
                .zip(back.as_ref())
                .map(|(i, d)| (i, d.data_part())),
            events: events.each_ref().map(Option::as_ref),
            pairs: Some(&self.pairs),
            directed: graph.directed(),
        };
        run(&lists)
    }

    /// The run of `call`, and the entries it read.
    pub(crate) fn counted(&self, call: &Call) -> Result<(Table, u64), RunError> {
        let plan = self.plan(call, 1 << 40, Force::default());
        self.followed(&plan, &Memory::unlimited())
    }

    pub(crate) fn run(&self, call: &Call) -> Table {
        self.run_forced(call, Force::default())
            .unwrap_or_else(|e| panic!("{} {:?}: {e}", call.name(), call.parameters()))
    }
}

/// The column of `table` named `name`, each value as bits.
pub(crate) fn column(table: &Table, name: &str) -> Vec<u64> {
    let (_, column, _) = table
        .columns()
        .find(|(spec, ..)| spec.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    bits(column)
}

/// The values of `column` as bits.
fn bits(column: &Column) -> Vec<u64> {
    match column {
        Column::Node(v) | Column::U32(v) => v.iter().map(|&x| u64::from(x)).collect(),
        Column::U64(v) => v.iter().copied().collect(),
        Column::I64(v) => v.iter().map(|x| x.cast_unsigned()).collect(),
        Column::F32(v) => v.iter().map(|x| u64::from(x.to_bits())).collect(),
        Column::F64(v) => v.iter().map(|x| x.to_bits()).collect(),
        Column::Bool(v) => v.iter().map(|&x| u64::from(x)).collect(),
    }
}

/// The names of the columns of `table`.
fn names(table: &Table) -> Vec<&'static str> {
    table.columns().map(|(spec, ..)| spec.name).collect()
}

/// Asserts that `a` has the columns of `b`, with the same bits in each, and the same facts;
/// `a` may have more.
fn assert_same(a: &Table, b: &Table, what: &str) {
    for name in names(b) {
        assert_eq!(column(a, name), column(b, name), "{what}: {name}");
    }
    let facts = |t: &Table| -> Vec<(&str, Fact)> { t.facts().map(|(s, f)| (s.name, f)).collect() };
    assert_eq!(facts(a), facts(b), "{what}");
}

/// Every call of every operation of the registry that runs on `g`, and each that takes a
/// column of the edges by the weight column of `g` too, when it has one. Only what follows a
/// direction is refused, on an undirected graph.
fn calls(g: &Graph) -> Vec<Call> {
    let entries = everygraph_engine::operations();
    let variants = entries.iter().flat_map(|e| e.variants(g.n / 2));
    let mut calls = Vec::new();
    for call in variants {
        if call.needs(g.directed).is_err() {
            let flag = (call.name(), call.entry().flag);
            let directed = [
                ("components", Some("strong")),
                ("triangles", Some("use_direction")),
            ];
            assert!(!g.directed && directed.contains(&flag), "{flag:?}");
            continue;
        }
        // Once for each call that differs in more than its weight.
        let mut takes = call.entry().params.iter().filter(|p| p.column);
        let takes = takes.any(|p| call.args().value(p.name) == Some(&p.weight_of(None)));
        if takes && g.weight.is_some() {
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
            let (events, summed) = (events.run(&call), summed.run(&call));
            assert_eq!(names(&events), names(&summed), "{what}");
            assert_same(&events, &summed, &what);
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
/// rows read as undirected, where a pair weighs what its two arcs weigh. `degrees` has of
/// these the column `degree`; its others say what comes in and what goes out, whose sum is
/// that of the undirected graph (`docs/spec/graph-semantics.md` § 6).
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
            let (a, b) = (directed.run(&call), undirected.run(&call));
            if call.name() == "degrees" {
                assert_eq!(column(&a, "degree"), column(&b, "degree"), "{what}");
                for name in names(&b).into_iter().filter(|name| *name != "degree") {
                    // Two opposite rows are one pair of the undirected graph, and each the one
                    // edge of its pair in the directed one, which then has no `edges`.
                    let repeats = name != "edges" || names(&a).contains(&"in_edges");
                    let read = if repeats { name } else { "degree" };
                    let [into, out] = ["in", "out"].map(|end| column(&a, &format!("{end}_{read}")));
                    for ((into, out), all) in into.into_iter().zip(out).zip(column(&b, name)) {
                        if name == "edges" {
                            assert_eq!(into + out, all, "{what}");
                        } else {
                            let sum = f64::from_bits(into) + f64::from_bits(out);
                            let all = f64::from_bits(all);
                            assert!((sum - all).abs() <= 1e-9 * all.abs().max(1.0), "{what}");
                        }
                    }
                }
            } else {
                assert_same(&a, &b, &what);
            }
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
        "degrees" => {
            // The number of edges too, which `degrees` reads with no weight.
            let loops = |v: usize| match (p.keep_loops, p.duplicates) {
                (false, _) => 0,
                (true, oracle::Duplicates::Collapse) => p.loops[v].min(1),
                (true, _) => p.loops[v],
            };
            let pairs = p.out.multiplicity.iter().copied();
            let repeats = pairs.chain((0..p.len()).map(loops)).any(|m| m > 1);
            let sides = match g.directed {
                true => vec![("in_", &p.inn, 1), ("out_", &p.out, 1)],
                false => vec![("", &p.undirected, 2)],
            };
            for (side, lists, own) in sides {
                let of = |name: &str| format!("{side}{name}");
                assert_eq!(names(&table).contains(&&*of("edges")), repeats, "{what}");
                assert_eq!(names(&table).contains(&&*of("weight")), weighted, "{what}");
                let degree = column(&table, &of("degree"));
                let edges = repeats.then(|| column(&table, &of("edges")));
                let sums = weighted.then(|| column(&table, &of("weight")));
                for v in 0..p.len() {
                    let loops = own * loops(v);
                    let entries = lists.range(v);
                    let count: u64 = lists.multiplicity[entries.clone()].iter().sum();
                    let pairs: f64 = lists.weight_sum[entries].iter().sum();
                    let is = degree[v];
                    let want = lists.degree(v) as u64 + if loops > 0 { own } else { 0 };
                    assert_eq!(is, want, "{what}: node {v}");
                    if let Some(edges) = &edges {
                        assert_eq!(edges[v], count + loops, "{what}: node {v}");
                    }
                    if let Some(sums) = &sums {
                        let want = pairs + own as f64 * p.loop_weight[v];
                        assert!(f64::from_bits(sums[v]) == want, "{what}: node {v}, {want}");
                    }
                }
            }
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

/// A kernel in the place of that of a call has all that the plan gives to the call's own: on
/// each tier the lists, the projection and the weights, within the memory that it counts. It is shown by the call's own kernel, whose bits are those of the call. A
/// plan that runs no kernel refuses it.
///
/// It fails when the weights, the in-lists or what the plan builds are left out.
#[test]
fn a_kernel_in_the_place_of_that_of_a_call_reads_what_the_call_reads() {
    let watch = Arc::default();
    let follow = Follow {
        stop: None,
        begin: &|_, _| {},
        counted: &|_, _| {},
        clock: None,
        watch: &watch,
    };
    let mut ran = 0;
    for g in graphs().into_iter().step_by(7) {
        let file = file(&g, true);
        for call in calls(&g).iter().filter(|call| call.deterministic()) {
            let Runs::Kernel(own) = call.entry().runs else {
                continue;
            };
            for (tier, threads) in [(Tier::Compressed, 1), (Tier::Raw, 3)] {
                let force = Force {
                    tier: Some(tier),
                    threads: NonZeroUsize::new(threads),
                    ..Force::default()
                };
                let what = format!(
                    "{} {} {:?} {tier:?}",
                    g.name,
                    call.name(),
                    call.parameters()
                );
                let expected = match file.run_forced(call, force) {
                    // The raw copy is of the out-lists alone.
                    Err(RunError::Refused(r)) if r.error == "Unsupported" => continue,
                    expected => expected.unwrap_or_else(|e| panic!("{what}: {e}")),
                };
                let plan = file.plan(call, 1 << 40, force);
                let memory = Memory::from(Arc::new(Budget::new(plan.run_bytes())));
                let output = file
                    .lent(&plan, |lists| {
                        execute_with(&plan, lists, &memory, &mut Session::new(), &follow, own)
                    })
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                for (name, got) in &output.columns {
                    assert_eq!(bits(got), column(&expected, name), "{what}: {name}");
                }
                let facts: Vec<_> = expected.facts().map(|(s, f)| (s.name, f)).collect();
                assert_eq!(output.facts, facts, "{what}");
                ran += 1;
            }
        }
    }
    assert!(ran > 100, "{ran}");
    let g = graph("a question", true, &[(0, 1), (1, 2)]);
    let file = file(&g, true);
    let asked = everygraph_engine::call(
        "has_edge",
        [("source", Value::Node(0)), ("target", Value::Node(1))],
    );
    let plan = file.plan(&asked.unwrap(), 1 << 40, Force::default());
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let Runs::Kernel(own) = pagerank.entry().runs else {
        panic!("pagerank is a kernel");
    };
    let refused = file.lent(&plan, |lists| {
        let memory = Memory::unlimited();
        execute_with(&plan, lists, &memory, &mut Session::new(), &follow, own)
    });
    assert!(matches!(refused, Err(RunError::Kernel(Error::Invalid(_)))));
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
    for (values, code) in [
        ([1.0, -1.0, 2.0], "negative_weights"),
        ([1.0, 0.5, f64::NAN], "nan_weights"),
        ([f64::INFINITY, 1.0, 1.0], "infinite_weights"),
        ([1.0, 9e307, 8e307], "weights_too_large"),
        ([1e-300, 0.0, 2e-300], "weights_too_small"),
    ] {
        // Directed, so that the column holds each value once: a run sums them twice.
        let mut g = graph("bad", true, &[(0, 1), (0, 1), (1, 2)]);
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

/// The refusal of a column that the graph does not hold names those that the call can read,
/// the nearest name first, and offers it: none that counts the rows of a pair, and for a
/// call that weighs a pair none whose values are no weights.
#[test]
fn a_column_that_the_graph_does_not_hold_is_answered_with_the_nearest_it_holds() {
    let mut g = graph("columns", false, &[(0, 1), (1, 2)]);
    g.weight = Some(vec![2.0, 3.0]);
    let mut file = file(&g, false);
    let [amount] = &file.facts.hints.pairs[..] else {
        panic!("one column");
    };
    let column = |name: &str, counts, refused| PairColumn {
        name: name.into(),
        counts,
        refused,
        ..amount.clone()
    };
    file.facts.hints.pairs = [
        column("value", false, None),
        column("pairs", false, None),
        column("amount", false, None),
        column("amounts", false, Some(BadWeights::Negative)),
        column("edges", true, None),
    ]
    .into();
    let pagerank = &["amount", "value", "pairs"][..];
    let degrees = &["amount", "amounts", "value", "pairs"][..];
    let unweighted = serde_json::json!([{
        "change": {"kind": "parameters", "parameters": {"weight": "pairs"}},
        "note": {"kind": "gives", "words": "each pair weighs 1"},
    }]);
    for (name, asked, columns, way) in [
        ("pagerank", "amunt", pagerank, Some("amount")),
        ("degrees", "amunt", degrees, Some("amount")),
        // In a document this value is the choice, not the column.
        ("pagerank", "pair", &["pairs", "value", "amount"], None),
    ] {
        let call = by_column(&everygraph_engine::call(name, []).unwrap(), asked);
        let doc = document(
            file.plan(&call, 1 << 40, Force::default())
                .refusal()
                .unwrap(),
        );
        assert_eq!(doc["operation"], name);
        assert_eq!(doc["column"], asked);
        let ways = way.map_or(unweighted.clone(), |c| {
            serde_json::json!([{
                "change": {"kind": "parameters", "parameters": {"weight": c}},
                "note": {"kind": "none"},
            }])
        });
        assert_eq!(
            doc["cause"],
            serde_json::json!({
                "code": "cannot", "cannot": "no_property", "columns": columns, "ways": ways,
            })
        );
    }
    file.facts.hints.pairs = [].into();
    let call = everygraph_engine::call("pagerank", []).unwrap();
    let plan = file.plan(&by_column(&call, "amount"), 1 << 40, Force::default());
    let cause = &document(plan.refusal().unwrap())["cause"];
    assert_eq!(
        (&cause["columns"], &cause["ways"]),
        (&serde_json::json!([]), &unweighted)
    );
}

/// `degrees` adds up any finite values, as IEEE 754 does (`docs/spec/graph-semantics.md`
/// § 4.4), a negative one and a tiny one too, and refuses one that is not finite as `pagerank`
/// does, and values whose sum may leave the range of a double, even on the way to one that is in
/// it. It holds a few values at a time, not one for each entry.
#[test]
fn degrees_sum_the_finite_values_that_cannot_weigh_a_pair() {
    let mut g = graph("any", true, &[(0, 1), (1, 2), (2, 2), (2, 3), (4, 5)]);
    g.semantics.self_loops = oracle::SelfLoops::Keep;
    let degrees = everygraph_engine::call("degrees", []).unwrap();
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let huge = 1.7e308;
    for (weights, cannot) in [
        ([-1.5, 1.0, -2.0, f64::INFINITY, 1.0], "infinite_weights"),
        ([-1.5, 1.0, -2.0, f64::NAN, 1.0], "nan_weights"),
        ([huge, huge, 1.0, 1.0, 1.0], "weights_too_large"),
        ([huge, huge, -huge, -huge, -huge], "weights_too_large"),
        ([-huge, -huge, -1.0, -1.0, -1.0], "weights_too_large"),
    ] {
        g.weight = Some(weights.to_vec());
        let file = file(&g, true);
        for (call, way) in [
            (&degrees, "no column is read"),
            (&pagerank, "each pair weighs 1"),
        ] {
            let plan = file.plan(&by_column(call, "amount"), 1 << 40, Force::default());
            let doc = document(plan.refusal().unwrap());
            assert_eq!(doc["error"], "InvalidInput");
            assert_eq!(doc["cause"]["cannot"], cannot);
            assert_eq!(doc["cause"]["ways"][0]["note"]["words"], way);
        }
    }
    g.weight = Some(vec![-1.5, 1.0, -2.0, 4.0, 1e300]);
    let any = file(&g, true);
    let table = any.run(&by_column(&degrees, "amount"));
    let of = [
        "in_weight",
        "in_degree",
        "out_weight",
        "out_degree",
        "degree",
    ];
    assert_eq!(names(&table), of);
    let sums = |name| -> Vec<f64> {
        let bits = column(&table, name).into_iter();
        bits.map(f64::from_bits).collect()
    };
    assert_eq!(sums("in_weight"), [0.0, -1.5, -1.0, 4.0, 0.0, 1e300]);
    assert_eq!(sums("out_weight"), [-1.5, 1.0, 2.0, 0.0, 1e300, 0.0]);

    // A total too small for `communities` is a sum like the others.
    g.weight = Some(vec![1e-300; 5]);
    let small = file(&g, true).run(&by_column(&degrees, "amount"));
    assert_eq!(f64::from_bits(column(&small, "in_weight")[1]), 1e-300);

    let missing = any.plan(&by_column(&degrees, "price"), 1 << 40, Force::default());
    let doc = document(missing.refusal().unwrap());
    assert_eq!(doc["cause"]["cannot"], "no_property");

    let long: Vec<(u32, u32)> = (1..200_000).map(|v| (0, v)).collect();
    let mut g = graph("long", false, &long);
    g.weight = Some(vec![0.5; long.len()]);
    let long = file(&g, false);
    let bytes = |call: &Call| long.plan(call, 1 << 40, Force::default()).run_bytes();
    let more = bytes(&by_column(&degrees, "amount")) - bytes(&degrees);
    let held = 8 * u64::from(g.n) + 8 * (1 << 17);
    assert!(more <= held, "{more} above {held}");
    assert_eq!(
        f64::from_bits(column(&long.run(&by_column(&degrees, "amount")), "weight")[0]),
        99_999.5
    );
}

/// The weighted `degrees` of a graph of many nodes and short lists run within what its plan
/// counts at the smallest budget, where the sums weigh more than what the workers hold.
///
/// It fails when the plan does not count the sums.
#[test]
fn the_sums_of_the_weighted_degrees_are_counted_at_the_smallest_budget() {
    let n = 100_000;
    let ring: Vec<(u32, u32)> = (0..n).map(|v| (v, (v + 1) % n)).collect();
    let mut g = graph("ring", false, &ring);
    g.weight = Some(vec![0.5; ring.len()]);
    let file = file(&g, false);
    let call = by_column(&everygraph_engine::call("degrees", []).unwrap(), "amount");
    let refused = file.plan(&call, 1, Force::default());
    let shortfall = refused.refusal().unwrap().shortfall.as_ref();
    let smallest = shortfall.unwrap().smallest_budget_bytes.unwrap();
    let plan = file.plan(&call, smallest, Force::default());
    let budget = Arc::new(Budget::new(plan.run_bytes()));
    let table = file.execute(&plan, &Memory::from(budget)).unwrap();
    let sums = column(&table, "weight");
    assert!(sums.into_iter().all(|x| f64::from_bits(x) == 1.0));
}

/// A source that counts the reads that begin in one of the parts `watched`.
struct Watched {
    bytes: MemorySource<Vec<u8>>,
    watched: Vec<Range<u64>>,
    reads: AtomicU64,
}

impl ByteSource for Watched {
    fn len(&self) -> u64 {
        self.bytes.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let watched = self.watched.iter().any(|part| part.contains(&offset));
        self.reads.fetch_add(u64::from(watched), Relaxed);
        self.bytes.read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.bytes.as_slice()
    }
}

/// The layouts and statistics of the columns of the pairs are read once, when the file is
/// opened, in the budget of the open graph, which each plan counts; no plan and no run
/// reads one again.
///
/// It fails when a run frames the column that it reads from the file, and when what the
/// layouts hold is not reserved.
#[test]
fn the_layouts_of_the_columns_are_read_once_in_the_budget_of_the_graph() {
    let mut g = graph("layouts", true, &[(0, 1), (1, 2), (2, 0)]);
    g.weight = Some(vec![4.0, 1.0, 2.5]);
    let plain = file(&g, true);
    let container = plain.graph.container();
    let source = Watched {
        bytes: MemorySource::new(container.source().as_slice().unwrap().to_vec()),
        watched: (container.entries().iter())
            .filter(|e| e.name.contains(".pair/layout/") || e.name.contains(".pair/stats/"))
            .map(|e| e.offset..e.offset + e.len)
            .collect(),
        reads: AtomicU64::new(0),
    };
    let sections = source.watched.len() as u64;
    let graph = Opened::open(source, &Memory::unlimited()).unwrap();
    let reads = || graph.container().source().reads.load(Relaxed);

    let budget = |bytes| Arc::new(Budget::new(bytes));
    let none = PairColumns::of(graph.container(), &Memory::from(budget(0)));
    assert!(matches!(none, Err(RunError::Kernel(_))));
    let (held, before) = (budget(1 << 20), reads());
    let pairs = PairColumns::of(graph.container(), &Memory::from(Arc::clone(&held))).unwrap();
    // Each once, but for the statistics of the in-lists, which are those of the out-lists.
    assert_eq!(reads() - before, sections - 1);
    assert_eq!(held.used(), pairs.held());
    assert!(pairs.held() > 0);

    let bytes = ByteSource::len(graph.container().source());
    let facts = facts(&graph, &pairs, bytes);
    let unread = GraphFacts {
        held: facts.held - pairs.held(),
        ..facts.clone()
    };
    assert_eq!(unread.with_pairs(&pairs).held, facts.held);
    let opened = File {
        graph,
        pairs,
        facts,
    };
    let before = opened.graph.container().source().reads.load(Relaxed);
    for name in ["pagerank", "communities", "degrees"] {
        let call = by_column(&everygraph_engine::call(name, []).unwrap(), "amount");
        let bits = |table: &Table| -> Vec<_> {
            (table.columns())
                .map(|(spec, ..)| column(table, spec.name))
                .collect()
        };
        assert_eq!(bits(&opened.run(&call)), bits(&plain.run(&call)), "{name}");
    }
    let after = opened.graph.container().source().reads.load(Relaxed);
    assert_eq!(after, before);
}

/// The weight that a graph was read with is the default of a plan's document, which shows
/// any other.
#[test]
fn a_plan_shows_a_weight_that_is_not_the_one_of_the_graph() {
    let mut g = graph("declared", false, &[(0, 1), (1, 2)]);
    g.weight = Some(vec![2.0, 3.0]);
    let file = file(&g, true);
    let given = |call: &Call| {
        let plan = file.plan(call, 1 << 40, Force::default());
        let doc: serde_json::Value = serde_json::from_str(&plan.to_json()).unwrap();
        (doc["given"].clone(), doc["parameters"]["weight"].clone())
    };
    for name in ["pagerank", "communities", "degrees"] {
        let call = everygraph_engine::call(name, []).unwrap();
        assert_eq!(given(&call), (["weight"].into(), "pairs".into()), "{name}");
        let own = given(&by_column(&call, "amount"));
        let nothing = serde_json::Value::Array(Vec::new());
        assert_eq!(own, (nothing, "column amount".into()), "{name}");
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

/// The largest and the smallest total that a column may have run in every operation that
/// weighs a pair, where it sums the pairs at both ends and the kept loops twice: no clean
/// column fails in a kernel (`docs/spec/graph-semantics.md` § 2.7). One whose values are too
/// far apart for the state of `PageRank` is refused by the run, as an invalid input, which keeps
/// nothing.
///
/// It fails when the bounds are those of the column's own sum.
#[test]
fn a_column_that_the_plan_accepts_never_fails_as_a_damaged_file() {
    let (largest, smallest) = (2.0_f64.powi(1022), 2.0_f64.powi(-962));
    let rows = [
        &[(0, 1), (1, 0), (1, 2)][..],
        &[(0, 0), (1, 1), (0, 0)],
        &[(0, 1), (0, 1), (1, 1)],
    ];
    for (rows, directed) in rows.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let mut g = graph("limits", directed, rows);
        g.semantics.self_loops = oracle::SelfLoops::Keep;
        // The column holds a pair of an undirected graph in both its lists.
        let copies = |&(u, v): &(u32, u32)| if directed || u == v { 1 } else { 2 };
        let sum: u32 = rows.iter().zip([2, 1, 1]).map(|(r, s)| copies(r) * s).sum();
        let up = sum.next_power_of_two();
        for share in [largest / f64::from(up), smallest / 4.0] {
            g.weight = Some([2.0, 1.0, 1.0].map(|s| s * share).to_vec());
            let file = file(&g, true);
            for name in ["pagerank", "communities"] {
                file.run(&by_column(
                    &everygraph_engine::call(name, []).unwrap(),
                    "amount",
                ));
            }
        }
    }
    let mut g = graph("apart", false, &[(0, 1), (1, 2)]);
    for (precision, values) in [("full", [5e-324, 1e300]), ("low", [1e-40, 1e40])] {
        g.weight = Some(values.to_vec());
        let file = file(&g, true);
        file.run(&by_column(
            &everygraph_engine::call("communities", []).unwrap(),
            "amount",
        ));
        let call = everygraph_engine::call("pagerank", [("precision", Value::Choice(precision))]);
        let ran = file.run_forced(&by_column(&call.unwrap(), "amount"), Force::default());
        let Err(RunError::Refused(refusal)) = ran else {
            panic!("{precision}: {ran:?}");
        };
        let doc = document(&refusal);
        assert_eq!(doc["error"], "InvalidInput");
        assert_eq!(doc["cause"]["cannot"], "weights_too_far_apart");
        assert_eq!(doc["column"], "amount");
        assert_eq!(refusal.when, RefusedAt::Checkpoint);
        // The way that keeps the weights comes first, where there is one.
        let ways = doc["cause"]["ways"].as_array().unwrap().iter();
        let sets = ways.map(|w| w["change"]["parameters"].to_string());
        let mut expected = vec![r#"{"precision":"full"}"#, r#"{"weight":"pairs"}"#];
        expected.drain(..usize::from(precision == "full"));
        assert_eq!(sets.collect::<Vec<_>>(), expected);
    }
}

/// 200,000 rows on 20,000 nodes, with repeated rows, opposite arcs, loops that are dropped, and
/// a hub of more entries in both directions than a reader takes at a time (8,192), by a
/// linear congruential generator. A task takes the lists of 4,096 nodes or 65,536 entries.
fn large(directed: bool) -> Graph {
    let mut x = 7_u64;
    let mut below = |n: u64| {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        u32::try_from((x >> 33) % n).unwrap()
    };
    let n = 20_000;
    let mut rows: Vec<(u32, u32)> = (0..n).map(|v| (v, (v + 1) % n)).collect();
    for v in (0..n).step_by(2) {
        rows.extend([(v, 9_000), (9_000, v), (9_000, v)]);
    }
    while rows.len() < 200_000 {
        // Most rows stay near, so that the graph has communities.
        let u = below(n.into());
        rows.push((u, (u + below(12)) % n));
        if below(4) == 0 {
            rows.extend([*rows.last().unwrap(); 2]);
        }
    }
    let mut g = graph("large", directed, &rows);
    g.weight = Some(rows.iter().map(|_| f64::from(below(16)) / 4.0).collect());
    g
}

/// The modularity of `communities` on a graph whose lists and weights the run reads in many
/// tasks and pieces is that of the rows: `Σ_c (L_c / W - (S_c / 2W)²)`, where `L_c` is the
/// weight of the rows inside `c`, `S_c` that of their ends in `c`, and `W` that of all.
///
/// It fails when a task or a piece reads the weights of another.
#[test]
fn a_large_graph_is_weighed_by_its_own_rows_in_every_task() {
    let call = everygraph_engine::call("communities", []).unwrap();
    let edges = call.with("weight", Value::Choice("edges")).unwrap();
    for directed in [false, true] {
        let mut g = large(directed);
        for rule in [oracle::Duplicates::Events, oracle::Duplicates::Sum] {
            g.semantics.duplicates = rule;
            let file = file(&g, true);
            for (call, amount) in [(&edges, false), (&by_column(&edges, "amount"), true)] {
                let table = file.run(call);
                let community = column(&table, "community");
                let (mut inside, mut all) = (0.0, 0.0);
                let mut ends = vec![0.0; community.len()];
                let values = g.weight.as_ref().unwrap();
                for ((&u, &v), &w) in g.src.iter().zip(&g.dst).zip(values) {
                    if u == v {
                        continue;
                    }
                    let w = if amount { w } else { 1.0 };
                    let [a, b] = [u, v].map(|v| usize::try_from(community[v as usize]).unwrap());
                    all += w;
                    inside += if a == b { w } else { 0.0 };
                    ends[a] += w;
                    ends[b] += w;
                }
                let squares: f64 = ends.iter().map(|s| (s / (2.0 * all)).powi(2)).sum();
                let want = inside / all - squares;
                let (_, got) = table.facts().find(|(s, _)| s.name == "modularity").unwrap();
                assert!(
                    matches!(got, Fact::Real(q) if (q - want).abs() < 1e-9),
                    "directed {directed} {rule:?} {:?}: {got:?} against {want}",
                    call.weight()
                );
            }
        }
    }
}

/// `file` with the result `table` of `call` stored in it.
fn with_result(
    file: &File,
    call: &Call,
    table: &Table,
) -> Result<Container<MemorySource<Vec<u8>>>, RunError> {
    let bytes = file.graph.container().source().as_slice().unwrap();
    let mut writer = Writer::update(MemorySource::new(bytes.to_vec())).unwrap();
    let graph = (writer.graph_identity().unwrap(), file.graph.directed());
    let (about, memory) = (Provenance::default(), Memory::unlimited());
    store(&mut writer, call, graph, &about, table, &memory)?;
    writer.commit().unwrap();
    Ok(Container::open(writer.into_sink()).unwrap())
}

/// A result names the column of the pairs that it depends on as an input
/// (`docs/spec/eg-container.md` § 6), so that the file serves it only while the column has
/// its values: the identity of a graph does not hold them. With `edges` that is the number of
/// rows summed into each pair, never a column of the input of that name. Of the five weights
/// below, each is served to the call that asked for it, and to no other.
///
/// It fails when the key of a column named `edges` is that of the number of edges, and when
/// a run that counted events names such a column.
#[test]
fn a_stored_result_is_served_to_the_weight_that_it_read_and_names_its_column() {
    use oracle::Duplicates::{Collapse, Events, Sum};
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let edges = pagerank.with("weight", Value::Choice("edges")).unwrap();
    let column = |name| (by_column(&pagerank, name), name);
    let columns = ["amount", "edges", "pairs"].map(column);
    let of_column = |i: usize| (i + 2, &columns[i]);
    let calls: Vec<&Call> = [&pagerank, &edges]
        .into_iter()
        .chain(columns.iter().map(|(call, _)| call))
        .collect();
    let keys = [
        "pairs",
        "edges",
        "column amount",
        "column edges",
        "column pairs",
    ];
    for (call, key) in calls.iter().zip(keys) {
        let parameters = call.parameters();
        let weight = parameters.iter().find(|(name, _)| *name == "weight");
        assert_eq!(weight.unwrap().1, key);
    }
    for (rule, (own, (_, name))) in [
        (Sum, of_column(0)),
        (Events, of_column(1)),
        (Events, of_column(2)),
        (Collapse, of_column(1)),
    ] {
        let mut g = graph("stored", true, &[(0, 1), (0, 1), (1, 2), (2, 0)]);
        g.semantics.duplicates = rule;
        g.weight = Some(vec![1.0, 2.0, 4.0, 0.5]);
        let file = file_of(&g, true, name);
        let section = |name: &str| format!("adjacency.out.pair/arrow/{name}");
        let counted = (rule == Sum).then(|| section("edges"));
        for (asked, input) in [(0, None), (1, counted), (own, Some(section(name)))] {
            let kept = with_result(&file, calls[asked], &file.run(calls[asked])).unwrap();
            let [listed] = &kept.results().unwrap()[..] else {
                panic!("one result");
            };
            let inputs = listed.provenance.inputs.iter().map(|i| i.name.clone());
            assert_eq!(
                inputs.collect::<Vec<_>>(),
                Vec::from_iter(input),
                "{rule:?} {name}"
            );
            assert!(listed.changed.is_empty());
            for (at, call) in calls.iter().enumerate() {
                let served = stored(&kept, call, true, g.n, &Memory::unlimited()).unwrap();
                assert_eq!(
                    served.is_some(),
                    at == asked,
                    "{rule:?} {name}: {at} of {asked}"
                );
            }
        }
    }
}

/// A result is of the values that its run read: it is not stored in a file that replaced
/// that one and holds other values of the column. With other values of a column of the
/// input the file holds the same graph, by its identity; with other numbers of rows summed
/// into the same pairs it holds another.
///
/// It fails when the digest of the column is taken from the file that is written.
#[test]
fn a_result_is_not_stored_beside_other_values_of_a_column_that_it_read() {
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let summed = |rows| {
        let mut g = graph("counts", false, rows);
        g.semantics.duplicates = oracle::Duplicates::Sum;
        file(&g, true)
    };
    let weighted = |values: [f64; 2]| {
        let mut g = graph("values", false, &[(0, 1), (1, 2)]);
        g.weight = Some(values.to_vec());
        file(&g, true)
    };
    for (call, read, now, same_graph) in [
        (
            pagerank.with("weight", Value::Choice("edges")).unwrap(),
            summed(&[(0, 1), (0, 1), (0, 1), (0, 1), (1, 2)]),
            summed(&[(0, 1), (1, 2)]),
            false,
        ),
        (
            by_column(&pagerank, "amount"),
            weighted([4.0, 1.0]),
            weighted([1.0, 1.0]),
            true,
        ),
    ] {
        let identity = |f: &File| f.graph.container().graph_identity().unwrap();
        assert_eq!(identity(&read) == identity(&now), same_graph);
        let table = read.run(&call);
        let refused = with_result(&now, &call, &table);
        assert!(
            matches!(
                refused,
                Err(RunError::Stored(ContainerError::InvalidResult(_)))
            ),
            "{:?}",
            call.weight()
        );
        with_result(&read, &call, &table).unwrap();
    }
}
