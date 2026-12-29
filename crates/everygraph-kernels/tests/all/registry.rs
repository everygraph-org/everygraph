// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every operation of the crate's registry against the oracle's references, on
//! random small graphs of every shape the oracle generates: directed and undirected,
//! weighted or not, kept self-loops, repeated pairs, isolated nodes, one node and no
//! node. Each call runs through its entry ([`Call::run`]) on the lists the engine gives
//! it (`everygraph_engine::run`): the out-lists, the in-lists when it reads them, the
//! undirected projection as the lists of an undirected graph when it needs it, and the
//! summed weight of each entry when it counts edges. A kept loop is the entry `v` in the
//! list of `v`.
//!
//! - Each column and fact of the result equals the reference: exactly for integers and
//!   numberings, within `oracle/tolerances.json` for reals.
//! - A call that the entry declares unsupported on the graph has no reference answer;
//!   a call without one (a source that is not a node) fails.
//! - A deterministic call gives the same bits on raw arrays at 1 thread and on the
//!   compressed lists at 4 threads with small chunks; a call that only helps itself
//!   with the in-lists gives the same bits without them.
//!
//! The table [`expected`] has one row per entry; an entry without a row fails the test.
//! The communities of `everygraph-community` are checked in its `tests/all/leiden.rs`.

#![forbid(unsafe_code)]
// Test code on small generated graphs: plain vectors, and casts that cannot truncate.
#![allow(
    clippy::disallowed_methods,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]

use std::cmp::Reverse;
use std::num::NonZeroUsize;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, encode};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Raw, Settings};
use everygraph_kernels::operation::{
    Call, Entry, Fact, KernelInput, KernelSource as Runs, Needs, NodeList, Output, Representation,
    Usage, Value,
};
use everygraph_kernels::result::is_valid;
use everygraph_oracle::compare::{Tolerance, tolerance};
use everygraph_oracle::generators::{Decorations, Family, GraphSpec, Weights, generate};
use everygraph_oracle::graph::{Duplicates, Graph, SelfLoops, Semantics};
use everygraph_oracle::ldbc::read::{Lists as LdbcLists, merge_directions};
use everygraph_oracle::ldbc::spec::lcc;
use everygraph_oracle::projection::{Adjacency as Analytic, Projection};
use everygraph_oracle::reference;
use everygraph_oracle::strategies::arb_graph;
use proptest::prelude::*;
use support::{Lists, with_loops};

use crate::support;

/// One row of a column: an integer (a node id among them), a real, or no value.
#[derive(Clone, Copy, Debug)]
enum Cell {
    Int(i128),
    Real(f64),
    Null,
}

impl Cell {
    /// The cell as bits, for the identity of two runs.
    fn bits(self) -> (u8, i128) {
        match self {
            Self::Int(x) => (0, x),
            Self::Real(x) => (1, i128::from(x.to_bits())),
            Self::Null => (2, 0),
        }
    }
}

/// A result as the test compares it: its columns by name, and its facts.
#[derive(Debug)]
struct Got {
    columns: Vec<(&'static str, Vec<Cell>)>,
    facts: Vec<(&'static str, Fact)>,
}

impl Got {
    fn of(output: &Output) -> Self {
        let columns = output
            .columns
            .iter()
            .map(|(name, column)| {
                let valid = output.valid.iter().find(|(n, _)| n == name).map(|v| &v.1);
                let cells = (0..column.len())
                    .map(|i| match column.integer(i, valid) {
                        Some(x) => Cell::Int(x),
                        None if !is_valid(valid, i) => Cell::Null,
                        None => Cell::Real(column.number(i, valid).expect("a real")),
                    })
                    .collect();
                (*name, cells)
            })
            .collect();
        Self {
            columns,
            facts: output.facts.clone(),
        }
    }

    /// The same bits in the same columns and facts.
    fn same(&self, other: &Self) -> bool {
        let bits = |g: &Self| -> Vec<(&str, Vec<(u8, i128)>)> {
            let columns = g.columns.iter();
            columns
                .map(|(n, c)| (*n, c.iter().map(|x| x.bits()).collect()))
                .collect()
        };
        let facts = |g: &Self| -> Vec<(&str, (u8, u64))> {
            let bits = |f: &Fact| match *f {
                Fact::Count(x) => (0, x),
                Fact::Real(x) => (1, x.to_bits()),
                Fact::Bool(b) => (2, u64::from(b)),
            };
            g.facts.iter().map(|(n, f)| (*n, bits(f))).collect()
        };
        bits(self) == bits(other) && facts(self) == facts(other)
    }
}

/// What a column must hold.
enum Want {
    /// These cells, exactly.
    Exact(Vec<Cell>),
    /// These reals, each within the tolerance.
    Close(Vec<f64>, Tolerance),
}

/// What a fact must be.
enum FactWant {
    Is(Fact),
    Close(f64, Tolerance),
    AtMost(u64),
}

/// The reference answer of a call: every column of the result and some of its facts.
struct Expected {
    columns: Vec<(&'static str, Want)>,
    facts: Vec<(&'static str, FactWant)>,
}

fn ints(values: impl IntoIterator<Item = u64>) -> Want {
    Want::Exact(values.into_iter().map(|x| Cell::Int(x.into())).collect())
}

fn usize_to_u64(x: usize) -> u64 {
    u64::try_from(x).expect("u64 holds usize")
}

/// A numbering of the classes of `labels` by decreasing size, ties by the earliest node,
/// and its facts (`components::number`).
fn numbering(labels: &[u32]) -> Expected {
    let n = labels.len();
    let mut size = vec![0_u64; n];
    for &l in labels {
        size[l as usize] += 1;
    }
    let mut roots: Vec<usize> = (0..n).filter(|&v| size[v] > 0).collect();
    roots.sort_by_key(|&r| (Reverse(size[r]), r));
    let mut number = vec![0_u64; n];
    for (k, &r) in roots.iter().enumerate() {
        number[r] = usize_to_u64(k);
    }
    Expected {
        columns: vec![(
            "component",
            ints(labels.iter().map(|&l| number[l as usize])),
        )],
        facts: vec![
            (
                "components",
                FactWant::Is(Fact::Count(usize_to_u64(roots.len()))),
            ),
            (
                "largest",
                FactWant::Is(Fact::Count(size.iter().copied().max().unwrap_or(0))),
            ),
        ],
    }
}

/// Hops from `source` along `search` within `max_hops`, and each reached node's parent:
/// the smallest node one hop closer with an entry to it, read from `back`.
fn search(search: &Analytic, back: &Analytic, source: u32, max_hops: Option<u32>) -> Expected {
    let mut hops = reference::bfs(search, source as usize).expect("source is a node");
    for h in &mut hops {
        if h.is_some_and(|d| max_hops.is_some_and(|k| d > u64::from(k))) {
            *h = None;
        }
    }
    let parent = (0..hops.len()).map(|v| match hops[v] {
        None | Some(0) => Cell::Null,
        Some(d) => {
            let closer = back.list(v).iter().copied();
            let p = closer.filter(|&u| hops[u as usize] == Some(d - 1)).min();
            Cell::Int(p.expect("a reached node has a parent").into())
        }
    });
    let reached = hops.iter().flatten();
    Expected {
        columns: vec![
            (
                "distance",
                Want::Exact(
                    hops.iter()
                        .map(|h| h.map_or(Cell::Null, |d| Cell::Int(d.into())))
                        .collect(),
                ),
            ),
            ("parent", Want::Exact(parent.collect())),
        ],
        facts: vec![
            (
                "reached",
                FactWant::Is(Fact::Count(usize_to_u64(reached.clone().count()))),
            ),
            (
                "hops",
                FactWant::Is(Fact::Count(reached.copied().max().unwrap_or(0))),
            ),
        ],
    }
}

/// The directed clustering of LDBC Graphalytics, from the out- and in-lists without
/// loops.
fn directed_clustering(p: &Projection) -> Vec<f64> {
    fn lists(a: &Analytic) -> LdbcLists<'_> {
        LdbcLists {
            offsets: &a.offsets,
            targets: &a.targets,
            weights: None,
        }
    }
    let (merged, dirs) = merge_directions(lists(&p.out), lists(&p.inn));
    lcc(merged.lists(), Some(&dirs))
}

/// The value of parameter `name` of `call`, if the entry has it.
fn arg<'c>(call: &'c Call, name: &str) -> Option<&'c Value> {
    call.args().value(name)
}

/// The reference answer of `call` on the graph of `p`, run with its in-lists or not;
/// `None` when the call has none. One row per entry of the crate.
fn expected(call: &Call, p: &Projection, in_lists: bool) -> Option<Expected> {
    let entry = call.entry();
    let n = p.len();
    let kept = |v: usize| p.kept_loops(v);
    let node = |name| match arg(call, name) {
        Some(Value::Node(v)) if (*v as usize) < n => Some(*v),
        _ => None,
    };
    Some(match (entry.name, entry.flag) {
        ("pagerank", None) => {
            let Some(Value::Real(damping)) = arg(call, "damping") else {
                unreachable!("pagerank has a damping")
            };
            let seeds = match arg(call, "personalize") {
                Some(Value::Nodes(s)) => s.to_vec(),
                _ => Vec::new(),
            };
            let weighted = arg(call, "weight") == Some(&Value::Choice("edges"));
            let low = arg(call, "precision") == Some(&Value::Choice("low"));
            let Some(&Value::Count(max_iter)) = arg(call, "max_iter") else {
                unreachable!("pagerank has max_iter")
            };
            let ranks = reference::pagerank(p, *damping, weighted, &seeds);
            // 32-bit state: the rounding of f32 at each of the iterations.
            let within = if low {
                Tolerance {
                    abs: 1e-6,
                    abs_over_n: 0.0,
                    rel: 1e-4,
                }
            } else {
                tolerance("pagerank")
            };
            let mut facts = vec![("iterations", FactWant::AtMost(max_iter.into()))];
            if !low {
                facts.push(("converged", FactWant::Is(Fact::Bool(true))));
            }
            Expected {
                columns: vec![("pagerank", Want::Close(ranks, within))],
                facts,
            }
        }
        ("components", None) => numbering(&reference::wcc(&p.undirected)),
        ("components", Some("strong")) if p.directed => numbering(&reference::scc(&p.out)),
        ("kcore", None) => {
            let core = reference::core_numbers(&p.undirected);
            let largest = core.iter().copied().max().unwrap_or(0);
            Expected {
                columns: vec![("core", ints(core))],
                facts: vec![("largest_core", FactWant::Is(Fact::Count(largest)))],
            }
        }
        ("degrees", None) => {
            let degree = |a: &Analytic, loop_counts: u64| {
                ints((0..n).map(|v| usize_to_u64(a.degree(v)) + loop_counts * kept(v)))
            };
            let columns = match (p.directed, in_lists) {
                (false, _) => vec![("degree", degree(&p.undirected, 2))],
                (true, false) => vec![("out_degree", degree(&p.out, 1))],
                (true, true) => vec![
                    ("in_degree", degree(&p.inn, 1)),
                    ("out_degree", degree(&p.out, 1)),
                ],
            };
            Expected {
                columns,
                facts: Vec::new(),
            }
        }
        ("bfs", None) => {
            let source = node("source")?;
            let max_hops = match arg(call, "max_hops") {
                Some(&Value::Count(k)) => Some(k),
                _ => None,
            };
            let (along, back) = match arg(call, "direction") {
                Some(Value::Choice("in")) => (&p.inn, &p.out),
                Some(Value::Choice("both")) => (&p.undirected, &p.undirected),
                _ => (&p.out, &p.inn),
            };
            search(along, back, source, max_hops)
        }
        ("triangles", None) => {
            let t = reference::triangles(&p.undirected);
            let total = t.iter().sum::<u64>() / 3;
            Expected {
                columns: vec![
                    ("triangles", ints(t)),
                    (
                        "clustering",
                        Want::Close(
                            reference::clustering(&p.undirected),
                            tolerance("clustering"),
                        ),
                    ),
                ],
                facts: vec![
                    ("triangles_total", FactWant::Is(Fact::Count(total))),
                    (
                        "transitivity",
                        FactWant::Close(
                            reference::transitivity(&p.undirected),
                            tolerance("transitivity"),
                        ),
                    ),
                ],
            }
        }
        ("triangles", Some("use_direction")) if p.directed => Expected {
            columns: vec![(
                "clustering",
                Want::Close(directed_clustering(p), tolerance("clustering")),
            )],
            facts: Vec::new(),
        },
        ("components", Some("strong")) | ("triangles", Some("use_direction")) => return None,
        (name, flag) => panic!("no reference for {name} {flag:?}: add a row to `expected`"),
    })
}

/// Checks `got` against `want` on a graph of `n` nodes.
fn check(got: &Got, want: &Expected, n: u32) -> Result<(), String> {
    let names = |c: &[(&'static str, _)]| c.iter().map(|x| x.0).collect::<Vec<_>>();
    let mut have = names(&got.columns);
    let mut wanted: Vec<&str> = want.columns.iter().map(|x| x.0).collect();
    have.sort_unstable();
    wanted.sort_unstable();
    if have != wanted {
        return Err(format!("columns {have:?}, reference {wanted:?}"));
    }
    for (name, w) in &want.columns {
        let cells = &got.columns.iter().find(|c| c.0 == *name).expect("named").1;
        let bad: Vec<String> = match w {
            Want::Exact(x) => {
                if cells.len() != x.len() {
                    return Err(format!(
                        "{name}: {} rows, reference {}",
                        cells.len(),
                        x.len()
                    ));
                }
                let differ = |(a, b): &(&Cell, &Cell)| a.bits() != b.bits();
                cells
                    .iter()
                    .zip(x)
                    .enumerate()
                    .filter(|(_, pair)| differ(pair))
                    .map(|(v, (a, b))| format!("node {v}: {a:?} vs {b:?}"))
                    .collect()
            }
            Want::Close(x, t) => {
                if cells.len() != x.len() {
                    return Err(format!(
                        "{name}: {} rows, reference {}",
                        cells.len(),
                        x.len()
                    ));
                }
                cells
                    .iter()
                    .zip(x)
                    .enumerate()
                    .filter(|(_, (a, b))| !matches!(a, Cell::Real(a) if t.close(*a, **b, n)))
                    .map(|(v, (a, b))| format!("node {v}: {a:?} vs {b}"))
                    .collect()
            }
        };
        if !bad.is_empty() {
            let shown: Vec<&str> = bad.iter().take(5).map(String::as_str).collect();
            return Err(format!(
                "{name}: {} rows differ: {}",
                bad.len(),
                shown.join("; ")
            ));
        }
    }
    for (name, w) in &want.facts {
        let fact = got.facts.iter().find(|f| f.0 == *name).map(|f| f.1);
        let ok = match (w, fact) {
            (FactWant::Is(x), Some(f)) => *x == f,
            (FactWant::Close(x, t), Some(Fact::Real(f))) => t.close(f, *x, n),
            (FactWant::AtMost(k), Some(Fact::Count(f))) => f <= *k,
            _ => false,
        };
        if !ok {
            return Err(format!("fact {name}: {fact:?}"));
        }
    }
    Ok(())
}

/// The lists of a graph in the three forms a call reads, each with its kept loops and
/// the summed weight of each entry.
struct Inputs {
    out: Lists,
    inn: Lists,
    projection: Lists,
}

/// Which lists a run gets.
#[derive(Clone, Copy, Debug)]
struct Supply {
    /// The undirected projection of a directed graph, in place of both lists.
    projection: bool,
    /// The in-lists of a directed graph.
    in_lists: bool,
    /// The weight of each entry.
    weights: bool,
}

/// The supplies a call gets on a graph that is `directed` or not: both ways when it
/// reads the in-lists without needing them.
fn supplies(needs: &Needs, directed: bool) -> Vec<Supply> {
    let weights = needs.reads(Representation::Events);
    let supply = |projection, in_lists| Supply {
        projection,
        in_lists,
        weights,
    };
    if !directed {
        return vec![supply(false, false)];
    }
    if needs.reads(Representation::Projection) {
        return vec![supply(true, false)];
    }
    match needs.get(Representation::InLists) {
        Usage::Needs => vec![supply(false, true)],
        Usage::Reads | Usage::Helps => vec![supply(false, true), supply(false, false)],
        Usage::Never => vec![supply(false, false)],
    }
}

/// How a run reads its lists: raw arrays or the compressed format, on so many threads,
/// in tasks of so many entries.
#[derive(Clone, Copy, Debug)]
struct Config {
    compressed: bool,
    threads: usize,
    chunk: u64,
}

const CONFIGS: [Config; 2] = [
    Config {
        compressed: false,
        threads: 1,
        chunk: 1 << 16,
    },
    Config {
        compressed: true,
        threads: 4,
        chunk: 8,
    },
];

/// The compressed form of some lists.
struct Encoded {
    index: AdjacencyIndex,
    data: Vec<u8>,
}

impl Encoded {
    fn new(l: &Lists) -> Self {
        let e = encode(&l.offsets, &l.targets).unwrap();
        Self {
            index: e.index,
            data: e.data,
        }
    }

    fn source(&self) -> Compressed<'_> {
        Compressed::new(Adjacency::new(&self.index, &self.data).unwrap())
    }
}

/// `call` on `out` and `inn` with `weights`, as `config` says.
fn on<S: Runs>(
    call: &Call,
    (out, inn): (&S, Option<&S>),
    directed: bool,
    weights: [Option<&NodeArray<f64>>; 2],
    config: Config,
) -> Result<Got, String> {
    let memory = Memory::unlimited();
    let settings = Settings {
        chunk_entries: config.chunk,
        batch_entries: config.chunk.min(8192) as usize,
        ..Settings::default()
    };
    let threads = NonZeroUsize::new(config.threads).unwrap();
    let ran = par::with_threads(threads, || match inn {
        Some(inn) => EdgeMap::with_pair(out, inn, &memory, settings, |o, i| {
            let lanes = KernelInput {
                inn: Some(&i),
                ..KernelInput::out(&o, directed)
                    .with_settings(settings)
                    .weighted(weights)
            };
            call.run(&lanes, &memory)
        })
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string()),
        None => EdgeMap::with(out, &memory, settings, |o| {
            let lanes = KernelInput::out(&o, directed)
                .with_settings(settings)
                .weighted(weights);
            call.run(&lanes, &memory).map_err(|e| e.to_string())
        }),
    })
    .map_err(|e| e.to_string())?;
    ran.map(|output| Got::of(&output))
}

/// `call` on the lists of `inputs` that `supply` names, as `config` says.
fn run(
    call: &Call,
    inputs: &Inputs,
    supply: Supply,
    directed: bool,
    config: Config,
) -> Result<Got, String> {
    let memory = Memory::unlimited();
    let (out, inn) = if supply.projection {
        (&inputs.projection, None)
    } else {
        (&inputs.out, supply.in_lists.then_some(&inputs.inn))
    };
    let weight = |l: &Lists| {
        NodeArray::try_from_fn(&memory, "test", l.weight.len(), |e| l.weight[e]).unwrap()
    };
    let w = (supply.weights).then(|| (weight(out), inn.map(weight)));
    let weights = w
        .as_ref()
        .map_or([None, None], |(o, i)| [Some(o), i.as_ref()]);
    let directed = directed && !supply.projection;
    if config.compressed {
        let (eo, ei) = (Encoded::new(out), inn.map(Encoded::new));
        let (co, ci) = (eo.source(), ei.as_ref().map(Encoded::source));
        on(call, (&co, ci.as_ref()), directed, weights, config)
    } else {
        fn raw(l: &Lists) -> Raw<'_> {
            Raw::new(&l.offsets, &l.targets).unwrap()
        }
        let (ro, ri) = (raw(out), inn.map(raw));
        on(call, (&ro, ri.as_ref()), directed, weights, config)
    }
}

/// The values a test sets besides the variants of each entry.
#[derive(Clone, Debug)]
struct Knobs {
    source: u32,
    damping: f64,
    seeds: Vec<u32>,
    max_hops: Option<u32>,
}

/// The calls of `entry` on a graph of `n` nodes: its variants, with each parameter that
/// the knobs name set from them, and `PageRank` iterated close to its fixed point.
fn calls(entry: &'static Entry, n: u32, k: &Knobs) -> Vec<Call> {
    let source = if n == 0 { k.source } else { k.source % n };
    let set = |call: Call, name: &str, value: Value| {
        if arg(&call, name).is_some() {
            call.with(name, value).unwrap()
        } else {
            call
        }
    };
    let seeds: Vec<u32> = k.seeds.iter().map(|&s| s % n.max(1)).collect();
    entry
        .variants(source)
        .into_iter()
        .map(|c| set(c, "damping", Value::Real(k.damping)))
        .map(|c| set(c, "tol", Value::Real(1e-14)))
        .map(|c| set(c, "max_iter", Value::Count(1000)))
        .map(|c| match &seeds[..] {
            _ if n == 0 => c,
            [] => c,
            s => set(
                c,
                "personalize",
                Value::Nodes(NodeList::new(s.iter().copied(), &Memory::unlimited()).unwrap()),
            ),
        })
        .map(|c| match k.max_hops {
            Some(h) => set(c, "max_hops", Value::Count(h)),
            None => c,
        })
        .collect()
}

/// Every call of every entry on the graph `g`, checked as the crate documentation says.
fn every_operation(g: &Graph, knobs: &Knobs) -> Result<(), String> {
    let p = Projection::new(g);
    let inputs = Inputs {
        out: with_loops(&p.out, &p),
        inn: with_loops(&p.inn, &p),
        projection: with_loops(&p.undirected, &p),
    };
    for entry in everygraph_kernels::operations() {
        for call in calls(entry, p.n, knobs) {
            let what = |s: &dyn std::fmt::Debug| -> String {
                format!("{} {:?} {s:?}", call.name(), call.parameters())
            };
            let needs = match call.needs(p.directed) {
                Ok(needs) => needs,
                Err(_) if expected(&call, &p, false).is_none() => continue,
                Err(u) => return Err(format!("{}: declared unsupported, {u:?}", what(&""))),
            };
            let mut helped: Option<Got> = None;
            for supply in supplies(&needs, p.directed) {
                let want = expected(&call, &p, supply.in_lists);
                let [first, second] =
                    CONFIGS.map(|config| run(&call, &inputs, supply, p.directed, config));
                let Some(want) = want else {
                    if first.is_ok() || second.is_ok() {
                        return Err(format!("{}: ran without a reference answer", what(&supply)));
                    }
                    continue;
                };
                let first = first.map_err(|e| format!("{}: {e}", what(&supply)))?;
                let second = second.map_err(|e| format!("{}: {e}", what(&supply)))?;
                check(&first, &want, p.n).map_err(|e| format!("{}: {e}", what(&supply)))?;
                if call.deterministic() && !first.same(&second) {
                    return Err(format!("{}: {first:?} against {second:?}", what(&supply)));
                }
                if needs.get(Representation::InLists) == Usage::Helps {
                    if let Some(h) = &helped {
                        if !h.same(&first) {
                            return Err(format!("{}: changes without the in-lists", what(&supply)));
                        }
                    }
                    helped = Some(first);
                }
            }
        }
    }
    Ok(())
}

fn knobs() -> impl Strategy<Value = Knobs> {
    (
        any::<u32>(),
        prop_oneof![Just(0.0), Just(0.85), 0.0..0.95_f64],
        prop::collection::vec(any::<u32>(), 0..4),
        prop::option::of(0..4_u32),
    )
        .prop_map(|(source, damping, seeds, max_hops)| Knobs {
            source,
            damping,
            seeds,
            max_hops,
        })
}

/// The smallest shapes, each in every combination: no node, one node, isolated nodes,
/// one edge, a star; directed or not; kept loops, repeated pairs, real weights, and each
/// way of reading the repeats.
#[test]
fn every_operation_of_the_registry_matches_its_reference_on_the_smallest_shapes() {
    let families = [
        Family::Empty,
        Family::Isolates { n: 1 },
        Family::Isolates { n: 3 },
        Family::SingleEdge,
        Family::Star { n: 4 },
    ];
    let duplicates = [Duplicates::Events, Duplicates::Collapse, Duplicates::Sum];
    let mut seed = 0;
    for family in &families {
        for directed in [false, true] {
            for (self_loops, parallel) in [(0, 0), (2, 0), (0, 3), (2, 3)] {
                for weights in [Weights::None, Weights::Real] {
                    for duplicates in duplicates {
                        seed += 1;
                        let spec = GraphSpec {
                            name: format!("small-{seed}"),
                            family: family.clone(),
                            directed,
                            decorations: Decorations {
                                self_loops,
                                parallel,
                                weights,
                                ..Decorations::default()
                            },
                            semantics: Semantics {
                                self_loops: SelfLoops::Keep,
                                duplicates,
                            },
                            seed,
                        };
                        let knobs = Knobs {
                            source: u32::try_from(seed).unwrap(),
                            damping: 0.85,
                            seeds: vec![1, 1],
                            max_hops: (seed % 2 == 0).then_some(1),
                        };
                        if let Err(e) = every_operation(&generate(&spec), &knobs) {
                            panic!("{spec:?}: {e}");
                        }
                    }
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    #[test]
    fn every_operation_of_the_registry_matches_its_reference(g in arb_graph(40), k in knobs()) {
        if let Err(e) = every_operation(&g, &k) {
            prop_assert!(false, "{} ({} nodes, directed {}): {}", g.name, g.n, g.directed, e);
        }
    }
}
