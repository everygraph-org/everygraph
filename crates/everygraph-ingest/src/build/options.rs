// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The options of a build, and the parameters that change what it writes.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use super::PARAMETERS;
#[cfg(doc)]
use super::{keys, lists};
use crate::ids;
use crate::text::{IdType, Layout as TextLayout, OnInvalid, TimeUnit, Times};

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
    /// A comment at the head of the file says it, in these words (`# Directed graph`).
    Comment(&'static str),
    /// The source and target columns are named `from`/`to` or `source`/`target`.
    ColumnNames,
    /// Nothing said: undirected.
    Default,
}

/// The direction of a graph read with `layout`: what the caller asked; else what a comment
/// at the head of the file says; else directed exactly when the source and target columns
/// are named like a direction (`from`/`to`, `source`/`target`, in any case).
#[must_use]
pub fn infer_direction(layout: &TextLayout, asked: Option<bool>) -> (bool, DirectedFrom) {
    match (asked, layout.direction) {
        (Some(directed), _) => (directed, DirectedFrom::Caller),
        (None, Some(said)) => (said.directed, DirectedFrom::Comment(said.comment)),
        (None, None) if layout.names_direction() => (true, DirectedFrom::ColumnNames),
        (None, None) => (false, DirectedFrom::Default),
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
    /// The most threads the build runs on, in pools of its own: from each checkpoint on it
    /// has as many or fewer ([`Resources`](super::Resources)). Text blocks are read at most
    /// one a thread at once, in buffers reserved before the reads begin, and the other
    /// buffers held per thread are reserved for as many.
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

/// The names of the ways to read a time column, in the parameters of a build.
const TIMES: [(Times, &str); 6] = [
    (Times::Numbers, "as written"),
    (Times::Dates, "dates"),
    (Times::Since1970(TimeUnit::Seconds), "s"),
    (Times::Since1970(TimeUnit::Milliseconds), "ms"),
    (Times::Since1970(TimeUnit::Microseconds), "us"),
    (Times::Since1970(TimeUnit::Nanoseconds), "ns"),
];

/// How a build whose parameters have `name` read its times.
pub(super) fn times_named(name: &str) -> Option<Times> {
    TIMES
        .into_iter()
        .find(|(_, n)| *n == name)
        .map(|(times, _)| times)
}

/// The parameters that a build of the text read as `layout` with `graph` records in its
/// provenance, before what the build itself finds (graph order, isolated nodes): the
/// direction, self-loops, duplicates, the identifier type, the source and target
/// columns, the weight and time columns when there are and how the times are read, and the
/// rules that change which rows and identifiers there are: comments passed over, invalid
/// rows skipped, and zeros at the start of an integer dropped. Two builds with the same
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
        IdType::Signed => "int64",
        IdType::Integer | IdType::Auto => "uint64",
    };
    let times = layout
        .times
        .and_then(|read| TIMES.iter().find(|(times, _)| *times == read));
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
        times.map(|(_, name)| (*name).to_owned()),
        Some((layout.comments.lines > 0).to_string()),
        Some((layout.on_invalid == OnInvalid::Skip).to_string()),
        Some(layout.reads_zeros().to_string()),
    ];
    PARAMETERS
        .into_iter()
        .zip(values)
        .filter_map(|(k, v)| Some((k.to_owned(), v?)))
        .collect()
}
