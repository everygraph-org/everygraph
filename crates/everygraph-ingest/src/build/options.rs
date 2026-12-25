// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The options of a build, and the parameters that change what it writes.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use super::PARAMETERS;
#[cfg(doc)]
use super::{keys, lists};
use crate::ids;
use crate::text::{IdType, Layout as TextLayout};

/// What happens to a row from a node to itself (`docs/spec/graph-semantics.md` § 2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelfLoops {
    /// Dropped and counted (the default, A3).
    #[default]
    Drop,
    /// Kept: a pair of the node with itself.
    Keep,
}

/// What happens to a row whose pair was seen before (`graph-semantics.md` § 2.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Duplicates {
    /// Each row is an event of its pair (the default, A1).
    #[default]
    Events,
    /// The pair keeps its first row; the others are dropped and counted.
    Collapse,
    /// The rows are merged into the pair's one edge.
    Sum,
}

/// The options that are part of the graph's identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphOptions {
    /// Directed, or undirected (each row is the unordered pair of its ends).
    pub directed: bool,
    /// Loop rows.
    pub self_loops: SelfLoops,
    /// Repeated rows.
    pub duplicates: Duplicates,
}

/// Where the direction of a graph came from (`docs/spec/graph-semantics.md` § 2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectedFrom {
    /// The caller said.
    Caller,
    /// The source and target columns are named `from`/`to` or `source`/`target`.
    ColumnNames,
    /// Nothing said: undirected.
    Default,
}

/// The direction of a graph read with `layout`: what the caller asked, else directed
/// exactly when the source and target columns are named like a direction (`from`/`to`,
/// `source`/`target`, in any case).
#[must_use]
pub fn infer_direction(layout: &TextLayout, asked: Option<bool>) -> (bool, DirectedFrom) {
    if let Some(directed) = asked {
        return (directed, DirectedFrom::Caller);
    }
    let name = |i| {
        layout
            .header
            .as_ref()
            .and_then(|h| h.get(i))
            .map(|n: &String| n.to_ascii_lowercase())
    };
    match (
        name(layout.source).as_deref(),
        name(layout.target).as_deref(),
    ) {
        (Some("from"), Some("to")) | (Some("source"), Some("target")) => {
            (true, DirectedFrom::ColumnNames)
        }
        _ => (false, DirectedFrom::Default),
    }
}

/// Options of a build ([`keys`], [`lists`]).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct BuildOptions {
    /// The graph's options.
    pub graph: GraphOptions,
    /// How the identifier dictionary is built.
    pub ids: ids::BuildOptions,
    /// The most blocks the parallel facade runs at once: the size of the thread pool.
    /// Text blocks are read at most this many at once, in buffers reserved before the
    /// reads begin; the other buffers held per thread are reserved for this many, and
    /// a larger pool than this makes the process hold more than the budget says.
    pub threads: NonZeroUsize,
    /// On a directed graph, write the in-adjacency too (the default).
    pub in_adjacency: bool,
}

impl BuildOptions {
    /// These graph options, the default dictionary, and `threads`.
    #[must_use]
    pub fn new(graph: GraphOptions, threads: NonZeroUsize) -> Self {
        Self {
            graph,
            ids: ids::BuildOptions::default(),
            threads,
            in_adjacency: true,
        }
    }
}

/// The parameters that a build of the text read as `layout` with `graph` records in its
/// provenance, before what the build itself finds (graph order, isolated nodes): the
/// direction, self-loops, duplicates, the identifier type, the source and target
/// columns, and the weight and time columns when there are. Two builds with the same
/// parameters from the same input make the same graph, so a file whose provenance holds
/// these is the cache of that build (`docs/api-sketch.md` § 2.7).
#[must_use]
pub fn parameters(graph: &GraphOptions, layout: &TextLayout) -> BTreeMap<String, String> {
    let self_loops = match graph.self_loops {
        SelfLoops::Drop => "drop",
        SelfLoops::Keep => "keep",
    };
    let duplicates = match graph.duplicates {
        Duplicates::Events => "events",
        Duplicates::Collapse => "collapse",
        Duplicates::Sum => "sum",
    };
    let ids = match layout.ids {
        IdType::String => "string",
        IdType::Hex => "hex",
        _ => "integer",
    };
    let name = |at: Option<usize>| at.map(|at| layout.column_name(at));
    let values = [
        Some(graph.directed.to_string()),
        Some(self_loops.into()),
        Some(duplicates.into()),
        Some(ids.into()),
        name(Some(layout.source)),
        name(Some(layout.target)),
        name(layout.weight),
        name(layout.time),
    ];
    PARAMETERS
        .into_iter()
        .zip(values)
        .filter_map(|(k, v)| Some((k.to_owned(), v?)))
        .collect()
}
