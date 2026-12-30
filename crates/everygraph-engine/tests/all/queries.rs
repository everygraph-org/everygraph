// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The queries on graph files that the ingest wrote, planned and run as the command line and
//! Python run them, against the rows of the input: what a row says of a pair is what
//! `docs/spec/graph-semantics.md` § 6 says of the rows that name it, however the file keeps
//! repeated ones. Each run stays below what its plan counts ([`File::run`]).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{Clock, Memory, par::Watch};
use everygraph_engine::planner::{Force, RefusedAt, Supply};
use everygraph_engine::run::{Call, Follow, RunError, Table};
use everygraph_ingest::build::{Duplicates, GraphOptions, SelfLoops};
use everygraph_ingest::text::{Header, TextOptions};
use everygraph_kernels::operation::{self, Asked, Cut, NodeList, Representation, Value};
use everygraph_kernels::result::First;
use proptest::prelude::*;

use crate::weights::{File, column, read_text};

/// A row of the input: its ends, its weight and its time.
type Row = (u32, u32, f64, i64);

/// What a pair says: its edges, the sum of the weight, the first and the last time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pair {
    edges: u64,
    weight: f64,
    times: [i64; 2],
}

impl Pair {
    fn and(self, other: Self) -> Self {
        Self {
            edges: self.edges + other.edges,
            weight: self.weight + other.weight,
            times: [
                self.times[0].min(other.times[0]),
                self.times[1].max(other.times[1]),
            ],
        }
    }
}

/// How the rows are read.
#[derive(Clone, Copy, Debug)]
struct Read {
    directed: bool,
    duplicates: Duplicates,
    loops: SelfLoops,
    weight: bool,
    time: bool,
}

/// A graph by its pairs: each edge of a directed one, and each of an undirected
/// one in both directions.
struct Model {
    read: Read,
    pairs: BTreeMap<(u32, u32), Pair>,
}

impl Model {
    fn new(read: Read, rows: &[Row]) -> Self {
        let mut pairs: BTreeMap<(u32, u32), Pair> = BTreeMap::new();
        for &(u, v, weight, time) in rows {
            if u == v && read.loops == SelfLoops::Drop {
                continue;
            }
            let row = Pair {
                edges: 1,
                weight,
                times: [time; 2],
            };
            let back = (!read.directed && u != v).then_some((v, u));
            for pair in std::iter::once((u, v)).chain(back) {
                let first = read.duplicates == Duplicates::Collapse;
                (pairs.entry(pair))
                    .and_modify(|p| *p = if first { *p } else { p.and(row) })
                    .or_insert(row);
            }
        }
        Self { read, pairs }
    }

    /// The neighbours of `v`, and what joins it to each.
    fn near(&self, v: u32, direction: &str) -> BTreeMap<u32, Pair> {
        let mut near = BTreeMap::new();
        for (&(a, b), &pair) in &self.pairs {
            let out = a == v && (direction != "in" || !self.read.directed);
            // A loop is one entry of each direction, and one neighbour.
            let back =
                self.read.directed && b == v && direction != "out" && (a != b || direction == "in");
            for (is, other) in [(out, b), (back, a)] {
                if is {
                    (near.entry(other))
                        .and_modify(|p: &mut Pair| *p = p.and(pair))
                        .or_insert(pair);
                }
            }
        }
        near
    }
}

/// The rows as a graph file. They name the nodes in order, so node `v` of the rows is node `v`
/// of the file.
fn file(n: u32, read: Read, rows: &[Row], in_adjacency: bool) -> File {
    let mut text = String::from("a\tb");
    for (is, name) in [(read.weight, "\tamount"), (read.time, "\tat")] {
        text += if is { name } else { "" };
    }
    for (u, v, weight, time) in rows {
        text += &format!("\n{u}\t{v}");
        if read.weight {
            text += &format!("\t{weight:?}");
        }
        if read.time {
            text += &format!("\t{time}");
        }
    }
    text.push('\n');
    let options = TextOptions {
        header: Header::Present,
        weight: read.weight.then(|| "amount".into()),
        time: read.time.then(|| "at".into()),
        ..TextOptions::default()
    };
    let graph = GraphOptions {
        directed: read.directed,
        self_loops: read.loops,
        duplicates: read.duplicates,
    };
    let file = read_text(&text, &options, graph, in_adjacency);
    assert_eq!(file.graph.nodes(), n);
    file
}

fn call<const N: usize>(name: &str, given: [(&str, Value); N]) -> Call {
    everygraph_engine::call(name, given).unwrap()
}

fn nodes(of: &[u32]) -> Value {
    Value::Nodes(NodeList::new(of.iter().copied(), &Memory::unlimited()).unwrap())
}

/// What the rows of `table` say of their pairs, in order, without the columns that the graph
/// has not.
fn pairs_of(table: &Table, read: Read) -> Vec<Pair> {
    let column = |is: bool, name| match is {
        true => column(table, name),
        false => (0..table.rows()).map(|_| 0).collect(),
    };
    let (edges, weight) = (column(true, "edges"), column(read.weight, "weight"));
    let (first, last) = (column(read.time, "first"), column(read.time, "last"));
    (0..table.rows())
        .map(|i| Pair {
            edges: edges[i],
            weight: f64::from_bits(weight[i]),
            times: [first[i].cast_signed(), last[i].cast_signed()],
        })
        .collect()
}

/// `pairs` as a graph that is `read` so tells them.
fn told(pairs: impl IntoIterator<Item = Pair>, read: Read) -> Vec<Pair> {
    let told = |p: Pair| Pair {
        weight: if read.weight { p.weight } else { 0.0 },
        times: if read.time { p.times } else { [0; 2] },
        ..p
    };
    pairs.into_iter().map(told).collect()
}

fn reads() -> impl Strategy<Value = Read> {
    let duplicates = prop_oneof![
        Just(Duplicates::Events),
        Just(Duplicates::Collapse),
        Just(Duplicates::Sum),
    ];
    (any::<[bool; 4]>(), duplicates).prop_map(|([directed, keep, weight, time], duplicates)| Read {
        directed,
        duplicates,
        loops: if keep {
            SelfLoops::Keep
        } else {
            SelfLoops::Drop
        },
        weight,
        time,
    })
}

/// Rows among up to 40 nodes, half of them of node 0, so that some pairs have many events. The
/// first name every node in order.
fn rows() -> impl Strategy<Value = (u32, Vec<Row>)> {
    (2_u32..40).prop_flat_map(|n| {
        let row = (0..n, 0..n, 0_u32..40, -90_i64..90, any::<bool>());
        proptest::collection::vec(row, 0..400).prop_map(move |more| {
            let path = (1..n).map(|v| (v - 1, v, 0.5, i64::from(v)));
            let more = more.into_iter().map(|(u, v, weight, time, hub)| {
                let (u, v) = if hub { (0, v % 3) } else { (u, v) };
                (u, v, f64::from(weight) / 4.0, time)
            });
            (n, path.chain(more).collect())
        })
    })
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(96))]

    #[test]
    fn a_query_says_what_the_rows_of_the_input_say((n, rows) in rows(), read in reads()) {
        let model = Model::new(read, &rows);
        let file = file(n, read, &rows, true);
        let every: Vec<u32> = (0..n).collect();
        for direction in ["out", "in", "both"] {
            let direction = Value::Choice(direction);
            let Value::Choice(name) = direction else { unreachable!() };
            let ask = |nodes| {
                file.run(&call("neighbors", [("nodes", nodes), ("direction", direction.clone())]))
            };
            let near: Vec<_> = every.iter().map(|&v| model.near(v, name)).collect();
            let all = ask(nodes(&every));
            let keys = |v: usize| near[v].keys().map(move |&u| (v as u64, u64::from(u)));
            let want: Vec<(u64, u64)> = (0..near.len()).flat_map(keys).collect();
            let got = column(&all, "node").into_iter().zip(column(&all, "neighbor"));
            prop_assert_eq!(got.collect::<Vec<_>>(), want);
            let values = near.iter().flat_map(|near| near.values().copied());
            prop_assert_eq!(pairs_of(&all, read), told(values, read));
            // One node has the same rows, without a column that names it.
            let one = ask(Value::Node(0));
            prop_assert!(one.columns().all(|(spec, ..)| spec.name != "node"));
            prop_assert_eq!(pairs_of(&one, read), told(near[0].values().copied(), read));
        }
        // A pair of two sets is one row: on an undirected graph from its smaller node.
        let (a, b) = every.split_at(every.len() / 2);
        let between = file.run(&call("edges_between", [("a", nodes(a)), ("b", nodes(b))]));
        let across = |(u, v): (u32, u32)| (u < n / 2) != (v < n / 2) && (read.directed || u < v);
        let want: Vec<_> = model.pairs.iter().filter(|(pair, _)| across(**pair)).collect();
        let got = column(&between, "source").into_iter().zip(column(&between, "target"));
        let ends = want.iter().map(|((u, v), _)| (u64::from(*u), u64::from(*v)));
        prop_assert_eq!(got.collect::<Vec<_>>(), ends.collect::<Vec<_>>());
        prop_assert_eq!(pairs_of(&between, read), told(want.iter().map(|(_, p)| **p), read));
        // What two nodes share, with the edges of each.
        let shared = file.run(&call("common_neighbors", [("a", Value::Node(0)), ("b", Value::Node(1))]));
        let (of_a, of_b) = (model.near(0, "both"), model.near(1, "both"));
        let want: Vec<[u64; 3]> = (of_a.iter())
            .filter(|(u, _)| **u > 1)
            .filter_map(|(u, p)| Some([u64::from(*u), p.edges, of_b.get(u)?.edges]))
            .collect();
        let got = ["neighbor", "edges_a", "edges_b"].map(|name| column(&shared, name));
        let got: Vec<_> = (0..shared.rows()).map(|i| [got[0][i], got[1][i], got[2][i]]).collect();
        prop_assert_eq!(got, want);
        for v in 0..n.min(5) {
            let has = file.run(&call("has_edge", [("source", Value::Node(0)), ("target", Value::Node(v))]));
            let want = u64::from(model.pairs.contains_key(&(0, v)));
            prop_assert_eq!(column(&has, "has_edge"), [want]);
        }
    }
}

const EVENTS: Read = Read {
    directed: true,
    duplicates: Duplicates::Events,
    loops: SelfLoops::Drop,
    weight: false,
    time: false,
};

/// A hub with an edge to each other node, then a path of them.
fn hub(n: u32) -> Vec<Row> {
    let path = (1..n).map(|v| (v - 1, v, 1.0, 0));
    path.chain((2..n).map(|v| (0, v, 1.0, 0))).collect()
}

/// A plan of a query counts the lists of the nodes that it is given, at most its limit of each:
/// a hub is refused before any work in a budget that its first rows fit, and that the
/// neighbours of another node fit.
#[test]
fn a_query_is_admitted_by_the_lists_that_it_reads() {
    const N: u32 = 1 << 17;
    let file = file(N, EVENTS, &hub(N), true);
    let ask = |node, limit| {
        let limit = ("limit", Value::Int(limit));
        call("neighbors", [("nodes", Value::Node(node)), limit])
    };
    let peak = |call| file.plan(&call, 1 << 40, Force::default()).peak_bytes();
    let (whole, few, other) = (
        peak(ask(0, i64::MAX)),
        peak(ask(0, 10)),
        peak(ask(9, i64::MAX)),
    );
    // The rows of the hub: a node, its edges and a bit at the least.
    assert!(whole > few + 12 * u64::from(N), "{whole} and {few}");
    assert!(other < few, "{other} and {few}");
    let refused = file.plan(&ask(0, i64::MAX), few, Force::default());
    let refusal = refused.refusal().expect("a hub in the budget of ten rows");
    assert_eq!(refusal.when, RefusedAt::Before);
    assert!(file.plan(&ask(0, 10), few, Force::default()).fits());
    // No query starts a thread, and none is told to read ahead of the lists that it names.
    let plan = file.plan(&ask(0, 10), 1 << 40, Force::default());
    assert_eq!(plan.threads().get(), 1);
}

/// Where the rows and the sets of a query are nearly all that it holds, its plan counts so little
/// more than it holds that no holder can be left out: the run, which has no more than its plan
/// counts, would stop. Each case names one and the least bytes that it holds.
#[test]
fn a_query_holds_nearly_what_its_plan_counts() {
    const N: u32 = 100_000;
    const ALL: Value = Value::Int(i64::MAX);
    let read = |directed| Read {
        directed,
        weight: true,
        time: true,
        ..EVENTS
    };
    let of = |directed, pairs: Vec<(u32, u32)>| {
        // The first rows name the nodes in order, and join none but the last one to itself.
        let path = (0..N).map(|v| (v, v, 1.0, 0));
        let pairs = pairs.into_iter().map(|(u, v)| (u, v, 1.0, 0));
        let rows: Vec<Row> = path.chain(pairs).collect();
        file(N, read(directed), &rows, true)
    };
    let every: Vec<u32> = (0..N).collect();
    let unknown: Vec<u32> = (0..4 * N).map(|_| Asked::UNKNOWN).collect();
    let (half, third) = (N / 2, N / 3);
    // Two nodes that share all the others; a hub of edges both ways; and a cycle.
    let two = of(false, (2..N).flat_map(|v| [(0, v), (1, v)]).collect());
    let ways = |v| if v < half { (0, v) } else { (v, 0) };
    let hub = of(true, (1..N).map(ways).collect());
    let cycle = of(true, (0..N).map(|v| (v, (v + 1) % N)).collect());
    let ranked = |rows| operation::Shown {
        by: First::Highest("weight"),
        rows: Some(rows),
    };
    let near = |nodes, direction, limit| {
        let direction = ("direction", Value::Choice(direction));
        call("neighbors", [("nodes", nodes), direction, ("limit", limit)])
    };
    let n = u64::from(N);
    for (holder, holds, file, call) in [
        (
            "the shorter list and the rows of what two nodes share",
            20 * n,
            &two,
            call(
                "common_neighbors",
                [("a", Value::Node(0)), ("b", Value::Node(1)), ("limit", ALL)],
            ),
        ),
        (
            "the rows, and the readers of the lists of either direction",
            2 * n,
            &hub,
            near(Value::Node(0), "both", ALL),
        ),
        (
            "the rows among which a limit finds the first ones",
            8 * n,
            &two,
            near(Value::Node(0), "out", Value::Int(third.into())),
        ),
        (
            "the rows among which those that are shown are found",
            8 * n,
            &two,
            near(Value::Node(0), "out", ALL).showing(ranked(third as usize)),
        ),
        (
            "the rows among which those that are shown are found, as many as the limit",
            8 * n,
            &two,
            near(Value::Node(0), "out", Value::Int(third.into())).showing(ranked(third as usize)),
        ),
        (
            "the set of the nodes answered",
            4 * n,
            &cycle,
            near(nodes(&every), "out", Value::Int(1)),
        ),
        (
            "the longest lists of either direction, for nodes that are given again",
            40 * n,
            &cycle,
            near(nodes(&[&every[..], &every].concat()), "both", ALL),
        ),
        (
            "the rows of nodes that the graph does not have, and the validity of their columns",
            6 * (4 * n / 8),
            &cycle,
            near(nodes(&unknown), "out", ALL),
        ),
        (
            "the set of the nodes met",
            4 * n,
            &two,
            call(
                "khop",
                [
                    ("node", Value::Node(0)),
                    ("k", Value::Count(1)),
                    ("limit", ALL),
                ],
            ),
        ),
        (
            "the sets of nodes given",
            4 * n,
            &cycle,
            call(
                "edges_between",
                [
                    ("a", nodes(&every)),
                    ("b", nodes(&every)),
                    ("limit", Value::Int(1)),
                ],
            ),
        ),
        (
            "the pairs among which a limit finds the first ones",
            8 * n,
            &cycle,
            call(
                "edges_between",
                [
                    ("a", nodes(&every)),
                    ("b", nodes(&every)),
                    ("limit", Value::Int(third.into())),
                ],
            ),
        ),
    ] {
        let (peak, plan) = file.peak(&call);
        assert!(plan - peak < holds, "{holder}: {peak} B of {plan} B");
    }
}

/// Where each pair has one edge and no weight, all the rows of a node rank alike, and the first of
/// its list are the answer: a query reads these alone, and holds no more than it gives. By another
/// column, in a graph where a pair repeats, or in both directions, it looks at every row.
#[test]
fn rows_that_rank_alike_are_the_first_of_the_list_which_is_read_no_further() {
    const N: u32 = 200_000;
    let read = Read {
        time: true,
        ..EVENTS
    };
    let hub = |last: Option<Row>| {
        let rows = (1..N).map(|v| (0, v, 1.0, i64::from(v)));
        file(N, read, &rows.chain(last).collect::<Vec<_>>(), true)
    };
    let once = hub(None);
    let repeated = hub(Some((0, N - 1, 1.0, 0)));
    let back = hub(Some((N - 1, 0, 1.0, 0)));
    let ask = |by, rows, limit, direction| {
        let shown = operation::Shown {
            by: First::Highest(by),
            rows,
        };
        call(
            "neighbors",
            [
                ("nodes", Value::Node(0)),
                ("limit", Value::Int(limit)),
                ("direction", Value::Choice(direction)),
            ],
        )
        .showing(shown)
    };
    let third = i64::from(N / 3);
    let first: Vec<u64> = (1..=u64::from(N / 3)).collect();
    // A node, a number of edges, and two times: of the rows; and each neighbour that is read.
    let few = 40 * u64::from(N / 3) + (1 << 18);
    for (rows, limit) in [(None, third), (Some(N as usize / 3), i64::MAX)] {
        let alike = ask("edges", rows, limit, "out");
        let (peak, plan) = once.peak(&alike);
        assert!(peak < few, "{peak} B");
        // The plan has the reader of the whole list too.
        assert!(plan < few + 5 * u64::from(N), "{plan} B");
        let table = once.run(&alike);
        assert_eq!(column(&table, "neighbor"), first);
        assert_eq!(
            table.truncated.map_or(table.ranked, |cut| cut.total),
            Some(u64::from(N - 1))
        );
        for (file, by, direction) in [
            (&once, "last", "out"),
            (&repeated, "edges", "out"),
            (&back, "edges", "both"),
        ] {
            let every = ask(by, rows, limit, direction);
            let (peak, _) = file.peak(&every);
            assert!(peak > few + few / 2, "{peak} B by {by}");
            let last = column(&file.run(&every), "neighbor");
            assert_eq!(last.last(), Some(&u64::from(N - 1)), "{by}");
        }
    }
}

/// A clock that a query reads: each reading is a second after the one before.
struct Ticks(AtomicU64);

impl Clock for Ticks {
    fn now_ns(&self) -> u64 {
        1_000_000_000 * self.0.fetch_add(1, Relaxed)
    }

    fn thread_cpu_ns(&self) -> Option<u64> {
        None
    }
}

#[test]
fn a_query_stops_at_its_timeout_with_the_rows_it_has_and_when_it_is_told_without() {
    let rows: Vec<Row> = (1..50).map(|v| (v - 1, v, 1.0, 0)).collect();
    let file = file(50, EVENTS, &rows, true);
    let ask = |seconds| {
        let within = [
            ("node", Value::Node(0)),
            ("k", Value::Count(40)),
            ("timeout", Value::Real(seconds)),
        ];
        file.plan(&call("khop", within), 1 << 40, Force::default())
    };
    let run = |plan, watch: &Arc<Watch>| {
        let clock = Ticks(AtomicU64::new(0));
        let follow = Follow {
            stop: None,
            begin: &|_, _| {},
            counted: &|_, _| {},
            clock: Some(&clock),
            watch,
        };
        file.follow(&plan, &Memory::unlimited(), &follow)
    };
    let table = run(ask(7.0), &Arc::default()).unwrap();
    let cut = table
        .truncated
        .expect("a timeout of 7 readings of the clock");
    assert_eq!((cut.by, cut.rows), (Cut::Timeout, table.rows() as u64));
    assert!((2..8).contains(&table.rows()), "{} rows", table.rows());
    let whole = run(ask(f64::INFINITY), &Arc::default()).unwrap();
    assert_eq!((whole.rows(), whole.truncated), (41, None));
    let told = Arc::<Watch>::default();
    told.stop();
    assert!(matches!(run(ask(9.0), &told), Err(RunError::Stopped)));
}

/// A directed graph file without in-lists: they are built for a query that needs them, unless
/// its rows need what the file has for its own entries alone.
#[test]
fn a_file_without_in_lists_answers_when_each_pair_is_one_edge() {
    let once: Vec<Row> = vec![
        (0, 1, 1.0, 0),
        (1, 2, 1.0, 0),
        (0, 2, 1.0, 0),
        (2, 3, 1.0, 0),
    ];
    let mut twice = once.clone();
    twice.push((0, 1, 1.0, 0));
    let into = || {
        call(
            "neighbors",
            [
                ("nodes", Value::Node(2)),
                ("direction", Value::Choice("in")),
            ],
        )
    };
    let of_one = file(4, EVENTS, &once, false);
    let plan = of_one.plan(&into(), 1 << 40, Force::default());
    assert_eq!(plan.supply(Representation::InLists), Some(Supply::Build));
    assert_eq!(column(&of_one.run(&into()), "neighbor"), [0, 1]);
    let weight = Read {
        weight: true,
        ..EVENTS
    };
    for (read, rows) in [(EVENTS, &twice), (weight, &once)] {
        let file = file(4, read, rows, false);
        let refused = file.plan(&into(), 1 << 40, Force::default());
        assert!(refused.refusal().is_some(), "{read:?}");
        // The out-lists have it all.
        let out = file.run(&call("neighbors", [("nodes", Value::Node(0))]));
        assert_eq!(column(&out, "neighbor"), [1, 2]);
    }
}

/// A node that the graph does not have is a row without a value among those of many.
#[test]
fn an_unknown_node_of_many_is_a_row_without_a_value() {
    let file = file(4, EVENTS, &hub(4), true);
    let given = nodes(&[2, Asked::UNKNOWN, 0]);
    let table = file.run(&call("neighbors", [("nodes", given)]));
    let nulls: BTreeSet<usize> = (table.columns())
        .flat_map(|(_, _, valid)| {
            let valid = valid.expect("a column that may have no value");
            (0..table.rows()).filter(|&row| !valid.get(row))
        })
        .collect();
    assert_eq!((table.rows(), nulls), (5, BTreeSet::from([1])));
}
