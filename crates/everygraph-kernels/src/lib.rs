// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The edge-map framework and the kernels written on it once for every execution regime
//! (`PageRank` and eigenvector centrality, traversals, shortest paths, components, k-core,
//! degrees, triangles).
//!
//! What lives here:
//!
//! - [`edge_map`]: the framework: the adjacency [`Source`](edge_map::Source)s (raw
//!   arrays, the compressed format in the heap or memory-mapped, streams, filtered
//!   views as a mask or materialized), the
//!   [`EdgeMap`](edge_map::EdgeMap) whose drivers run a kernel body over them, the frontier
//!   layer above the drivers ([`Frontier`](edge_map::Frontier),
//!   [`Traversal`](edge_map::Traversal), [`Buckets`](edge_map::Buckets)), and the rules
//!   that keep every result independent of threads, chunking and source.
//! - [`pagerank`]: `PageRank` (f32 and f64 state, weighted, personalized) and
//!   eigenvector centrality, by pull power iteration.
//! - [`traversal`]: direction-optimizing BFS and bit-parallel multi-source BFS.
//! - [`sssp`]: weighted shortest distances by Δ*-stepping with bucket fusion.
//! - [`components`]: weakly connected components and their numbering.
//! - [`scc`]: strongly connected components of a directed graph, by BGSS.
//! - [`kcore`]: core numbers.
//! - [`degrees`]: degree and strength columns.
//! - [`triangles`]: triangles and clustering coefficients, undirected and by LDBC
//!   Graphalytics on a directed graph.
//! - [`proof`]: the lab's Afforest on the framework, the first-neighbour baseline of
//!   [`components`].
//!
//! - [`operation`]: the declaration of an operation (ADR 0032), and [`operations`], the
//!   entries of this crate's: `pagerank`, `components`, `kcore`, `degrees`, `bfs`,
//!   `triangles`.
//! - [`weights`]: a column of weights or costs, checked once for every run that uses it.
//! - [`result`]: the result of an operation (ADR 0033): typed columns over a domain,
//!   with the facts of its run.
//!
//! The engine that dispatches and plans the operations by name is `everygraph-engine`,
//! above this crate.
//!
//! A kernel body is a closure over one node and its list:
//!
//! ```
//! use everygraph_core::{ExactSum, Memory};
//! use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings, all};
//!
//! // Node 0 lists 1 and 2; node 1 lists 0; node 2 lists 0.
//! let (offsets, targets) = ([0, 2, 3, 4], [1, 2, 0, 0]);
//! let csr = Raw::new(&offsets, &targets).unwrap();
//! let weight = [1.0_f64, 10.0, 100.0];
//!
//! let mut heaviest = [0_u32; 3];
//! let total: ExactSum = EdgeMap::with(&csr, &Memory::unlimited(), Settings::default(), |plan| {
//!     let w = plan.per_node(&weight).unwrap(); // indexed by nodes, without bounds checks
//!     // For each node: its heaviest neighbour (an output), and the sum of the weights
//!     // of the neighbours of all nodes (a reduction, exact in any order).
//!     plan.scan(&mut heaviest[..], all, |sum: &mut ExactSum, out, i, row, _| {
//!         let best = row.list.iter().max_by(|a, b| w[**a].total_cmp(&w[**b]));
//!         out[i] = best.map_or(0, |u| u.get());
//!         row.list.iter().for_each(|&u| sum.add(w[u]));
//!     })
//! })
//! .unwrap();
//! assert_eq!((heaviest, total.value()), ([2, 0, 0], 112.0));
//! ```
//!
//! The same closure runs over a [`Compressed`](edge_map::Compressed) source, in memory
//! or streamed, or a [`View`](edge_map::View), with the same result. The crate builds for
//! wasm32: it reads through `ByteSource`, splits work through `everygraph_core::par`, and
//! is under the portability lists of the core and the allocation rule (`clippy.toml`).

// `forbid`: the portability and allocation lists in `clippy.toml` cannot be allowed
// away. `unsafe_code` is denied by the workspace and allowed in the one registered
// module, `edge_map` (CONTRIBUTING.md, "`unsafe`").
#![forbid(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

pub mod components;
pub mod degrees;
pub mod edge_map;
pub mod kcore;
pub mod operation;
pub mod pagerank;
pub mod proof;
pub mod result;
pub mod scc;
pub mod sssp;
pub mod traversal;
pub mod triangles;
pub mod weights;

/// The operations of this crate, each declared beside its kernel.
#[must_use]
pub fn operations() -> Vec<&'static operation::Entry> {
    vec![
        &pagerank::ENTRY,
        &components::ENTRY,
        &scc::ENTRY,
        &kcore::ENTRY,
        &degrees::ENTRY,
        &traversal::ENTRY,
        &triangles::ENTRY,
        &triangles::DIRECTED,
    ]
}
