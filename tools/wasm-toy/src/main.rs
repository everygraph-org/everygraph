// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native side of the wasm toy check: prints the same lines as `run.mjs`.
//!
//! Usage: everygraph-wasm-toy NODES EDGES SEED GRAPHS
//!
//! It writes the graphs of the oracle's corpus to the file GRAPHS, for `run.mjs` to read.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match args.as_slice() {
        [nodes, edges, seed, graphs] => (nodes.parse().ok())
            .zip(edges.parse().ok())
            .zip(seed.parse().ok())
            .zip(Some(graphs)),
        _ => None,
    };
    let Some((((nodes, edges), seed), graphs)) = parsed else {
        eprintln!("usage: everygraph-wasm-toy NODES EDGES SEED GRAPHS");
        return ExitCode::from(2);
    };
    let hash = everygraph_wasm_toy::degree_hash(nodes, edges, seed);
    println!("degree-hash nodes={nodes} edges={edges} seed={seed} hash={hash:016x}");
    let hash = everygraph_wasm_toy::kernels_hash(nodes, edges, seed);
    println!("kernels-hash nodes={nodes} edges={edges} seed={seed} hash={hash:016x}");
    let (segments, hash) = everygraph_wasm_toy::node_array_hash(nodes, seed);
    println!("node-array len={nodes} seed={seed} segments={segments} hash={hash:016x}");
    let words = everygraph_wasm_toy::oracle_graphs();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    if let Err(e) = std::fs::write(graphs, bytes) {
        eprintln!("{graphs}: {e}");
        return ExitCode::FAILURE;
    }
    let hash = everygraph_wasm_toy::layout_hash(&words);
    println!("layout-hash words={} hash={hash:016x}", words.len());
    let digests = everygraph_wasm_toy::golden::digests();
    for (name, digest) in digests {
        println!("golden {name}={digest:016x}");
    }
    if digests != everygraph_wasm_toy::golden::EXPECTED {
        eprintln!("the golden digests differ from the frozen ones in numerics_golden.rs");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
