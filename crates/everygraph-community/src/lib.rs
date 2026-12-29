// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Community detection (ADR 0014–0016): Leiden on the edge-map framework, and the
//! community table and modularity of a partition.
//!
//! - [`leiden`]: the communities of an undirected graph given as any
//!   [`Source`](everygraph_kernels::edge_map::Source): raw arrays, the compressed
//!   format in the heap or memory-mapped, a stream. Deterministic by default: the same
//!   input and seed give the same result at any thread count, chunking and source.
//!   [`leiden_weighted`] reads real edge weights ([`EdgeWeights`]), scaled once to
//!   integers so that the promise holds for them too; it maximizes modularity, directed
//!   modularity or the Constant Potts Model ([`Objective`]) at any resolution.
//! - [`table`], [`weighted_table`] and [`modularity`]: the community table of any
//!   partition and its objectives, with kept loops as `docs/spec/graph-semantics.md`
//!   § 5.5 counts them.
//! - [`hierarchy`]: every level of a result with exact counts and its quotient graph,
//!   kept in the graph file (`docs/spec/eg-communities.md`), read back, and checked.
//! - [`map`]: the map tree of a partition (ADR 0016): fan-out bounded for the map,
//!   every region of a known kind, kept in the graph file as a tree with the graph
//!   between siblings, read back, and checked.
//!
//! - [`operations`]: the `communities` operation, declared for the engine's registry
//!   (ADR 0032).
//!
//! The `arms` feature, for tests and benchmarks only, adds `Options::arms`: the variants
//! of Leiden that open issues compare against the default.
//!
//! In memory only: level 0 is read through the source, coarser levels are held in RAM
//! (out of core: #60). The crate builds for wasm32 and has no `unsafe`; it is under
//! the portability lists of the core and the allocation rule (`clippy.toml`).
//!
//! ```
//! use everygraph_community::{Options, leiden};
//! use everygraph_core::Memory;
//! use everygraph_kernels::edge_map::{Raw, Settings};
//!
//! // Two triangles, 0-1-2 and 3-4-5, joined by the edge 2-3.
//! let offsets = [0, 2, 4, 7, 10, 12, 14];
//! let targets = [1, 2, 0, 2, 0, 1, 3, 2, 4, 5, 3, 5, 3, 4];
//! let csr = Raw::new(&offsets, &targets).unwrap();
//! let c = leiden(&csr, &Memory::unlimited(), Settings::default(), &Options::default()).unwrap();
//! assert!(c.membership.iter().eq(&[0, 0, 0, 1, 1, 1]));
//! assert!((c.modularity - 5.0 / 14.0).abs() < 1e-12);
//! ```

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

mod aggregate;
mod array;
mod entry;
pub mod hierarchy;
mod leiden;
mod level;
pub mod map;
mod quality;
#[cfg(test)]
mod recorded;
mod room;
mod shared;
mod table;
#[cfg(test)]
mod tests;
mod weights;

#[cfg(feature = "arms")]
pub use leiden::{Arms, Refinement, STEPS, SplitAt, Stop};
pub use leiden::{Communities, LevelStats, Mode, Objective, Options, leiden, leiden_weighted};
pub use quality::{CommunityTable, modularity, table, weighted_table};
pub use weights::EdgeWeights;

/// The operations of this crate, each declared beside its kernel.
#[must_use]
pub fn operations() -> Vec<&'static everygraph_kernels::operation::Entry> {
    vec![&entry::ENTRY]
}
