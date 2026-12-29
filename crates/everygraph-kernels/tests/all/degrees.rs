// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What `degrees` counts at each node, against the oracle's analytic graph: its distinct
//! neighbours, its edges and the sum of their weights, a kept loop twice on an undirected
//! graph and once each way on a directed one (`docs/spec/graph-semantics.md` § 3), at 1 and
//! 4 threads; and on a list longer than the values that a worker reads ahead.

#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods, clippy::cast_possible_truncation)]

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings};
use everygraph_kernels::operation::{Call, Column, Counts, EntryValues, KernelInput, Value};
use everygraph_oracle::projection::{Adjacency, Projection};
use everygraph_oracle::strategies::arb_graph;
use proptest::prelude::*;

/// Lists with the weight and the number of edges of each entry.
struct Lists {
    offsets: Vec<u64>,
    targets: Vec<u32>,
    weights: Vec<f64>,
    edges: Vec<u64>,
}

/// Values of entries, held.
#[derive(Debug)]
struct Held<'a, T>(&'a [T]);

impl<T: Copy + Sync + std::fmt::Debug> EntryValues<T> for Held<'_, T> {
    fn read(&self, first: u64, out: &mut [T]) -> Result<(), Error> {
        let first = first as usize;
        out.copy_from_slice(&self.0[first..first + out.len()]);
        Ok(())
    }
}

/// The lists of `adj`, with each node's kept loop as its own entry.
fn with_loops(adj: &Adjacency, p: &Projection) -> Lists {
    let mut lists = Lists {
        offsets: vec![0],
        targets: Vec::new(),
        weights: Vec::new(),
        edges: Vec::new(),
    };
    for v in 0..adj.n() {
        let entry = |e: usize| (adj.targets[e], adj.weight_sum[e], adj.multiplicity[e]);
        let mut row: Vec<(u32, f64, u64)> = adj.range(v).map(entry).collect();
        if p.keep_loops && p.loops[v] > 0 {
            row.push((v as u32, p.loop_weight[v], p.loops[v]));
            row.sort_by_key(|e| e.0);
        }
        lists.targets.extend(row.iter().map(|e| e.0));
        lists.weights.extend(row.iter().map(|e| e.1));
        lists.edges.extend(row.iter().map(|e| e.2));
        lists.offsets.push(lists.targets.len() as u64);
    }
    lists
}

fn raw(lists: &Lists) -> Raw<'_> {
    Raw::new(&lists.offsets, &lists.targets).unwrap()
}

/// The bits of each column.
type Columns = Vec<(&'static str, Vec<u64>)>;

/// The columns of `degrees` on `out`, the lists of an undirected graph, or of a directed one
/// with its in-lists `inn`, with the `weights` of its entries or not, and their number of
/// edges or not.
fn run(out: &Lists, inn: Option<&Lists>, reads: (bool, bool), threads: usize) -> Columns {
    run_in(&Memory::unlimited(), out, inn, reads, threads)
}

/// The call of `degrees`, with the `weights` of a column or not.
fn call(weights: bool) -> Call {
    let entry = (everygraph_kernels::operations().into_iter())
        .find(|e| e.name == "degrees")
        .unwrap();
    let weight = weights.then(|| ("weight", Value::Text("w".into())));
    entry.call(weight).unwrap()
}

/// [`run`] within `memory`.
fn run_in(
    memory: &Memory,
    out: &Lists,
    inn: Option<&Lists>,
    (weights, edges): (bool, bool),
    threads: usize,
) -> Columns {
    let call = call(weights);
    let settings = Settings {
        chunk_entries: 8,
        ..Settings::default()
    };
    let sides = [Some(out), inn];
    let held_weights = sides.map(|side| side.map(|lists| Held(&lists.weights)));
    let held_edges = sides.map(|side| side.map(|lists| Held(&lists.edges)));
    let values = held_weights.each_ref().map(|side| {
        let held = side.as_ref().filter(|_| weights);
        held.map(|held| held as &dyn EntryValues<f64>)
    });
    let counts = held_edges.each_ref().map(|side| {
        let held = side.as_ref().filter(|_| edges);
        held.map(|held| held as &dyn EntryValues<u64>)
    });
    let output = par::with_threads(NonZeroUsize::new(threads).unwrap(), || match inn {
        None => EdgeMap::with(&raw(out), memory, settings, |plan| {
            let lanes = KernelInput::out(&plan, false);
            call.run(&lanes.valued(values).counted(counts), memory)
        }),
        Some(inn) => EdgeMap::with_pair(&raw(out), &raw(inn), memory, settings, |o, i| {
            let lanes = KernelInput {
                inn: Some(&i),
                ..KernelInput::out(&o, true)
            };
            call.run(&lanes.valued(values).counted(counts), memory)
        })
        .unwrap(),
    });
    let columns = output.unwrap().unwrap().columns.into_iter();
    columns
        .map(|(name, column)| {
            let bits = match column {
                Column::U32(c) => c.iter().map(|&x| x.into()).collect(),
                Column::U64(c) => c.iter().copied().collect(),
                Column::F64(c) => c.iter().map(|x| x.to_bits()).collect(),
                other => panic!("{name}: {other:?}"),
            };
            (name, bits)
        })
        .collect()
}

/// What a list that takes many reads holds is summed whole, its own entry twice.
#[test]
fn a_long_list_is_summed_over_every_read() {
    let n = 10_000_u32;
    let mut offsets = vec![u64::from(n); n as usize + 1];
    offsets[..=5_000].fill(0);
    let lists = Lists {
        offsets,
        targets: (0..n).collect(),
        weights: (0..n).map(f64::from).collect(),
        edges: (0..n).map(|v| u64::from(v) + 1).collect(),
    };
    let columns = run(&lists, None, (true, true), 1);
    let sum = u64::from(n) * u64::from(n - 1) / 2;
    let at = |i: usize| (columns[i].0, columns[i].1[5_000]);
    assert_eq!(at(0), ("weight", ((sum + 5_000) as f64).to_bits()));
    assert_eq!(at(1), ("edges", sum + u64::from(n) + 5_001));
    assert_eq!(at(2), ("degree", u64::from(n) + 1));
    assert_eq!(columns[1].1.iter().sum::<u64>(), at(1).1);
}

/// What the workers read ahead of the lists is reserved, for the columns that are read alone,
/// and the plan counts it for each worker.
///
/// It fails when the workers hold the values outside the budget.
#[test]
fn the_plan_counts_what_each_worker_reads_ahead() {
    const AHEAD: &str = "values read ahead";
    let n = 4_000_u32;
    let lists = Lists {
        offsets: (0..=u64::from(n)).collect(),
        targets: (0..n).collect(),
        weights: vec![1.0; n as usize],
        edges: vec![2; n as usize],
    };
    for (weights, edges) in [(false, false), (true, false), (false, true), (true, true)] {
        for threads in [1, 4, 16] {
            let budget = Arc::new(Budget::new(1 << 30));
            let memory = Memory::from(Arc::clone(&budget));
            run_in(&memory, &lists, None, (weights, edges), threads);
            let report = budget.report();
            let of = report.purposes.iter().filter(|u| u.purpose == AHEAD);
            let held: u64 = of.map(|u| u.peak).sum();
            let counts = Counts {
                nodes: n,
                entries: n.into(),
                max_degree: 1,
                directed: false,
                in_lists: false,
                weighted: false,
                repeats: edges,
                workers: threads as u64,
            };
            let work = call(weights).work(&counts);
            let of = work.holders().filter(|h| h.name == AHEAD);
            let planned: u64 = of.map(|h| h.most(&counts).unwrap()).sum();
            let columns = u64::from(weights) + u64::from(edges);
            let what = format!("weights {weights}, edges {edges}, {threads} threads");
            assert_eq!(planned, 8 * 1024 * columns * threads as u64, "{what}");
            assert!(held <= planned, "{what}: {held} of {planned}");
            // One worker at the least reads each column.
            assert!(held >= 8 * 1024 * columns, "{what}: {held}");
        }
    }
}

/// The number of edges of a damaged file does not come back as a small one.
#[test]
fn a_count_of_edges_never_wraps() {
    let lists = Lists {
        offsets: vec![0, 2, 2],
        targets: vec![0, 1],
        weights: vec![1.0; 2],
        edges: vec![u64::MAX - 1, 3],
    };
    let columns = run(&lists, None, (false, true), 1);
    assert_eq!(columns[0], ("edges", vec![u64::MAX, 0]));
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(if cfg!(debug_assertions) { 64 } else { 256 }))]

    /// It fails when a loop counts once on an undirected graph or twice on a directed one,
    /// when one direction is read with the values of the other, or when a column that was not
    /// asked for changes another.
    #[test]
    fn each_direction_counts_neighbours_edges_and_weight(g in arb_graph(60)) {
        let p = Projection::new(&g);
        let want = |adj: &Adjacency, own: u64| -> [Vec<u64>; 3] {
            let of = |f: &dyn Fn(usize) -> u64| (0..p.len()).map(f).collect();
            let loops = |v: usize| if p.keep_loops { p.loops[v] } else { 0 };
            [
                of(&|v| {
                    // In the order of the list, where the loop has its place.
                    let entry = |e: usize| (adj.targets[e], adj.weight_sum[e]);
                    let mut row: Vec<(u32, f64)> = adj.range(v).map(entry).collect();
                    if loops(v) > 0 {
                        row.push((v as u32, own as f64 * p.loop_weight[v]));
                        row.sort_by_key(|e| e.0);
                    }
                    row.iter().fold(0.0, |sum, e| sum + e.1).to_bits()
                }),
                of(&|v| {
                    let edges: u64 = adj.range(v).map(|e| adj.multiplicity[e]).sum();
                    edges + own * loops(v)
                }),
                of(&|v| adj.degree(v) as u64 + own * u64::from(loops(v) > 0)),
            ]
        };
        let lists = [&p.undirected, &p.out, &p.inn].map(|adj| with_loops(adj, &p));
        let [und, out, inn] = &lists;
        let mut cases = vec![(und, None, vec![(["weight", "edges", "degree"], want(&p.undirected, 2))])];
        if p.directed {
            cases.push((out, Some(inn), vec![
                (["in_weight", "in_edges", "in_degree"], want(&p.inn, 1)),
                (["out_weight", "out_edges", "out_degree"], want(&p.out, 1)),
            ]));
        }
        for (out, inn, want) in cases {
            for asked in [(true, true), (true, false), (false, true), (false, false)] {
                let shown = [asked.0, asked.1, true];
                let want: Columns = want.iter()
                    .flat_map(|(names, columns)| names.iter().zip(columns).zip(shown))
                    .filter(|(_, shown)| *shown)
                    .map(|((name, column), _)| (*name, column.clone()))
                    .collect();
                for threads in [1, 4] {
                    prop_assert_eq!(&run(out, inn, asked, threads), &want, "{:?}", asked);
                }
            }
        }
        // Σ degree = 2m, a loop being an edge with both its ends at one node.
        let loops = (0..p.len()).filter(|&v| p.keep_loops && p.loops[v] > 0).count();
        let degree = &run(und, None, (false, false), 1)[0].1;
        prop_assert_eq!(degree.iter().sum::<u64>(), p.undirected.entries() as u64 + 2 * loops as u64);
    }
}
