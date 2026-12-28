// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reads lists of a graph made here, for `tools/check_list_cost.py`, which counts the
//! instructions: `list_cost short|long scan|picked|one ROUNDS`.
//!
//! `short` has 2 or 3 near neighbours a node, as a road graph; `long` has 24. Each round reads
//! [`LISTS`] lists: `scan` of consecutive nodes, `picked` and `one` of nodes far from each other,
//! together or one by one. Everything else is done before the line that it prints.

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::disallowed_macros,
    clippy::disallowed_methods, // The arguments of a program, not a library's environment.
    clippy::cast_possible_truncation // The entries of a graph of 200,000 nodes.
)]

use std::hint::black_box;

use everygraph_core::NodeId;
use everygraph_format::adjacency::{Adjacency, Batch, encode};

/// Enough that the index and the lists are not whole in a small cache.
const NODES: u32 = 200_000;
const LISTS: u32 = 240;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, lists, read, rounds] = &args[..] else {
        panic!("list_cost short|long scan|picked|one ROUNDS");
    };
    let rounds: u32 = rounds.parse().expect("a number of rounds");
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..NODES {
        let (degree, apart) = if lists == "long" {
            (24, 97)
        } else {
            (2 + v % 2, 9)
        };
        let first = v.saturating_sub(degree * apart / 2);
        targets.extend((0..degree).map(|i| (first + i * apart) % NODES));
        let list = offsets.last().map_or(0, |&o| o as usize);
        targets[list..].sort_unstable();
        offsets.push(targets.len() as u64);
    }
    let encoded = encode(&offsets, &targets).expect("a graph");
    let graph = Adjacency::new(&encoded.index, &encoded.data).expect("its lists");
    let picked: Vec<u32> = (0..LISTS).map(|i| i * (NODES / LISTS)).collect();
    let mut batch = Batch::default();
    batch.reserve(1 << 16, 1024);
    let mut round = || match read.as_str() {
        "scan" => {
            let mut at = 0;
            while at < LISTS {
                let read = graph.decode_nodes(at..LISTS, 8192, &mut batch);
                at = read.expect("a list");
                black_box(batch.targets());
            }
        }
        "picked" => {
            let mut at = 0;
            while at < picked.len() {
                let read = graph.decode_picked(&picked[at..], usize::MAX, 8192, &mut batch);
                at += read.expect("a list");
                black_box(batch.targets());
            }
        }
        "one" => {
            for &v in &picked {
                black_box(graph.decode_list(NodeId::new(v), &mut batch)).expect("a list");
            }
        }
        other => panic!("{other}: scan, picked or one"),
    };
    // What only the first round does: the choice of the decoder, the pages of the batch.
    round();
    println!("{LISTS}");
    for _ in 0..rounds {
        round();
    }
}
