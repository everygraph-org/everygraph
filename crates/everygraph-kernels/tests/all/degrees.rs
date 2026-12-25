// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `weighted` column against the oracle's analytic graph: the strength in the
//! undirected projection, a kept loop of weight `w` adding `2w`
//! (`docs/spec/graph-semantics.md` § 3), at 1 and 4 threads, with the identities
//! `Σ degree = 2m` and, for a directed graph, out- plus in-strength; and on a list longer
//! than the values that a worker reads ahead.

#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods, clippy::cast_possible_truncation)]

use std::num::NonZeroUsize;

use everygraph_core::{Memory, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings};
use everygraph_kernels::operation::{Column, EntryValues, KernelInput, Value};
use everygraph_oracle::projection::{Adjacency, Projection};
use everygraph_oracle::strategies::arb_graph;
use proptest::prelude::*;

type Lists = (Vec<u64>, Vec<u32>, Vec<f64>);

/// Values of entries, held.
#[derive(Debug)]
struct Held<'a>(&'a [f64]);

impl EntryValues for Held<'_> {
    fn read(&self, first: u64, out: &mut [f64]) -> Result<(), Error> {
        let first = first as usize;
        out.copy_from_slice(&self.0[first..first + out.len()]);
        Ok(())
    }
}

/// Offsets, targets and weights of `adj`, with each node's kept loop as its own entry.
fn with_loops(adj: &Adjacency, p: &Projection) -> Lists {
    let (mut offsets, mut targets, mut weights) = (Vec::from([0]), Vec::new(), Vec::new());
    for v in 0..adj.n() {
        let mut row: Vec<(u32, f64)> = adj
            .range(v)
            .map(|e| (adj.targets[e], adj.weight_sum[e]))
            .collect();
        if p.keep_loops && p.loops[v] > 0 {
            row.push((v as u32, p.loop_weight[v]));
            row.sort_by_key(|e| e.0);
        }
        targets.extend(row.iter().map(|e| e.0));
        weights.extend(row.iter().map(|e| e.1));
        offsets.push(targets.len() as u64);
    }
    (offsets, targets, weights)
}

fn raw(lists: &Lists) -> Raw<'_> {
    Raw::new(&lists.0, &lists.1).unwrap()
}

/// The columns of `degrees` with the weights of `out`, the lists of an undirected graph, or
/// of a directed one with its in-lists `inn`: those of degrees, and `weighted`.
fn run(out: &Lists, inn: Option<&Lists>, threads: usize) -> (Vec<Vec<u32>>, Vec<f64>) {
    let entry = (everygraph_kernels::operations().into_iter())
        .find(|e| e.name == "degrees")
        .unwrap();
    let call = entry.call([("weight", Value::Text("w".into()))]).unwrap();
    let memory = Memory::unlimited();
    let settings = Settings {
        chunk_entries: 8,
        ..Settings::default()
    };
    let output = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
        let values = Held(&out.2);
        match inn {
            None => EdgeMap::with(&raw(out), &memory, settings, |plan| {
                let lanes = KernelInput::out(&plan, false).valued([Some(&values), None]);
                call.run(&lanes, &memory)
            }),
            Some(inn) => {
                let values_in = Held(&inn.2);
                EdgeMap::with_pair(&raw(out), &raw(inn), &memory, settings, |o, i| {
                    let lanes = KernelInput {
                        inn: Some(&i),
                        ..KernelInput::out(&o, true).valued([Some(&values), Some(&values_in)])
                    };
                    call.run(&lanes, &memory)
                })
                .unwrap()
            }
        }
    });
    let mut degrees = Vec::new();
    let mut weighted = Vec::new();
    for (name, column) in output.unwrap().unwrap().columns {
        match column {
            Column::U32(c) => degrees.push(c.iter().copied().collect()),
            Column::F64(c) if name == "weighted" => weighted = c.iter().copied().collect(),
            _ => panic!("{name}"),
        }
    }
    (degrees, weighted)
}

/// The weight of a list that takes many reads is summed whole, its own entry twice.
#[test]
fn a_long_list_is_summed_over_every_read() {
    let n = 10_000_u32;
    let mut offsets = vec![u64::from(n); n as usize + 1];
    offsets[..=5_000].fill(0);
    let lists = (offsets, (0..n).collect(), (0..n).map(f64::from).collect());
    let (degrees, weighted) = run(&lists, None, 1);
    let sum = f64::from(n) * f64::from(n - 1) / 2.0;
    assert_eq!((degrees[0][5_000], weighted[5_000]), (n + 1, sum + 5_000.0));
    assert_eq!(weighted.iter().sum::<f64>(), sum + 5_000.0);
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(if cfg!(debug_assertions) { 64 } else { 256 }))]

    #[test]
    fn strengths_are_the_projection_with_loops_doubled(g in arb_graph(60)) {
        let p = Projection::new(&g);
        let und = with_loops(&p.undirected, &p);
        let (degrees, strength) = run(&und, None, 1);
        let degree = &degrees[0];
        prop_assert_eq!(run(&und, None, 4), (degrees.clone(), strength.clone()));
        let loops = (0..p.len()).filter(|&v| p.keep_loops && p.loops[v] > 0).count();
        prop_assert_eq!(
            degree.iter().map(|&d| u64::from(d)).sum::<u64>(),
            p.undirected.entries() as u64 + 2 * loops as u64
        );
        for v in 0..p.len() {
            let pairs: f64 = p.undirected.range(v).map(|e| p.undirected.weight_sum[e]).sum();
            let want = pairs + 2.0 * p.loop_weight[v];
            let close = (strength[v] - want).abs() <= 1e-12 * want.abs().max(1.0);
            prop_assert!(close, "node {}: {} against {}", v, strength[v], want);
        }
        if p.directed {
            let (out, inn) = (with_loops(&p.out, &p), with_loops(&p.inn, &p));
            let (degrees, both) = run(&out, Some(&inn), 4);
            prop_assert_eq!(degrees[0].iter().sum::<u32>(), degrees[1].iter().sum::<u32>());
            for v in 0..p.len() {
                let close = (both[v] - strength[v]).abs() <= 1e-9 * strength[v].abs().max(1.0);
                prop_assert!(close, "node {}: {} against {}", v, both[v], strength[v]);
            }
        }
    }
}
