// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The options of a build, and the parameters that change what it writes.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use super::PARAMETERS;
#[cfg(doc)]
use super::{keys, lists};
use crate::ids;
use crate::table::{Column, Columns};
use crate::text::{IdType, Layout as TextLayout, OnInvalid, Times};

/// What happens to a row from a node to itself (`docs/spec/graph-semantics.md` § 2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelfLoops {
    /// Dropped and counted (the default).
    #[default]
    Drop,
    /// Kept: a pair of the node with itself.
    Keep,
}

/// What happens to a row whose pair was seen before (`graph-semantics.md` § 2.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Duplicates {
    /// Each row is an event of its pair (the default).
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
    /// The names of the source and the target column say it (`TextLayout::names_direction`).
    ColumnNames,
    /// Nothing said: undirected.
    Default,
}

impl DirectedFrom {
    /// Its name, in a document and in the record of a graph.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Comment(_) => "comment",
            Self::ColumnNames => "column names",
            Self::Default => "default",
        }
    }
}

/// The direction of a graph read with `layout`: what the caller asked; else what a comment
/// at the head of the file says; else directed exactly when the names of the source and
/// the target column say a direction (`TextLayout::names_direction`).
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

/// The parameters that a build of a table read as `columns` with `graph` records in its
/// provenance, before what the build itself finds (graph order, isolated nodes): the
/// direction, self-loops, duplicates, the identifier type (two, where the source and the target are
/// nodes of two types with identifiers of two types, whose names are there then), the source and
/// target columns, the weight and time columns when there are, the column of the identifiers of a
/// table of nodes, the columns that give the type of each end, whether these are names of a header
/// and their positions, since two columns may have one name, how the times are read, what the caller
/// said of the form of a text, and the rules that change which rows and identifiers there are:
/// comments passed over, invalid rows skipped, and zeros at the start of an integer dropped. Two
/// builds with the same parameters from the same input make the same graph, so a file whose
/// provenance holds these is the cache of that build (`docs/api-sketch.md` § 2.7).
#[must_use]
pub fn parameters(graph: &GraphOptions, columns: impl Into<Columns>) -> BTreeMap<String, String> {
    let columns = columns.into();
    let self_loops = match graph.self_loops {
        SelfLoops::Drop => "drop",
        SelfLoops::Keep => "keep",
    };
    let duplicates = match graph.duplicates {
        Duplicates::Events => "events",
        Duplicates::Collapse => "collapse",
        Duplicates::Sum => "sum",
    };
    let times = columns.times.map(|times| match times {
        Times::Numbers => "as written".to_owned(),
        Times::Dates => "dates".to_owned(),
        Times::As(format) => format.to_string(),
        Times::Since1970(unit) => unit.name().to_owned(),
    });
    let ids = [0, 1].map(|end| match (columns.ids[end], columns.kinds[end]) {
        (IdType::String, Some(_)) => "as_written",
        (ids, _) => ids.name(),
    });
    let read = [
        Some(columns.source),
        Some(columns.target),
        columns.weight,
        columns.time,
    ];
    let position = |column: &Option<Column>| match column {
        Some(column) => (column.position + 1).to_string(),
        None => "-".to_owned(),
    };
    let mut positions = read.each_ref().map(position).to_vec();
    positions.extend(columns.node.is_some().then(|| position(&columns.node)));
    let types = columns.types.into_iter().flatten().map(Some);
    let types: Vec<Option<Column>> = types.collect();
    positions.extend(types.iter().map(position));
    let positions = positions.join(",");
    let [source, target, weight, time] = read.map(|column| column.map(|column| column.name));
    let values = [
        Some(graph.directed.to_string()),
        Some(self_loops.into()),
        Some(duplicates.into()),
        // The reader has settled which: never `auto`. Text whose addresses and UUIDs are joined
        // in any case is another one than text kept as it is written.
        Some(if ids[0] == ids[1] {
            ids[0].to_owned()
        } else {
            ids.join(",")
        }),
        source,
        target,
        weight,
        time,
        Some(columns.header.to_string()),
        Some(positions),
        times,
        Some(columns.comments.to_string()),
        Some((columns.on_invalid == OnInvalid::Skip).to_string()),
        Some(columns.drops_zeros.to_string()),
        columns.node.map(|column| column.name),
        columns.form,
        columns.node_types.map(|types| types.join(",")),
    ];
    let types = types
        .into_iter()
        .map(|column| column.map(|column| column.name));
    PARAMETERS
        .into_iter()
        .zip(values.into_iter().chain(types))
        .filter_map(|(k, v)| Some((k.to_owned(), v?)))
        .collect()
}
