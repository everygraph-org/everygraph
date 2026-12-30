// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the entries of the queries share: their parameters, their columns, and what they
//! read and hold (ADR 0032).

use everygraph_kernels::operation::{
    self, ColumnSpec, Domain, EdgeColumn, First, Holder, Needs, Param, Pass, Range, Representation,
    ResultColumnType, Schema, Shape, Usage, Work,
};

use crate::{Direction, rows};

pub(crate) const DIRECTION: Param = Param::choice(
    "direction",
    &["out", "in", "both"],
    "out",
    "the edges that are followed: those that leave the node, those that reach it, or both",
);

/// The limit of a query that gives its first rows in the order that it finds them.
pub(crate) const LIMIT: Param =
    Param::int(operation::LIMIT, 100_000, "the most rows, the first ones")
        .range(Range::at_least(1));

/// Of one that gives a row for each pair, by [`pairs`].
pub(crate) const LIMIT_OF_PAIRS: Param = Param {
    doc: "the most rows: those with the highest weight, or without one the most edges",
    ..LIMIT
};

/// The same, for each node.
pub(crate) const LIMIT_OF_EACH: Param = Param {
    doc: "the most rows of each node: those with the highest weight, or without one the most edges",
    ..LIMIT
};

const EDGES: ColumnSpec = ColumnSpec::new(
    rows::EDGES,
    ResultColumnType::U64,
    "the number of edges of the pair",
);
const WEIGHT: ColumnSpec = ColumnSpec::new(
    "weight",
    ResultColumnType::F64,
    "the sum of the weight over the edges of the pair, under its own name",
)
.of(EdgeColumn::Weight);
const FIRST: ColumnSpec = ColumnSpec::new(
    "first",
    ResultColumnType::I64,
    "the first time of the edges of the pair",
)
.of(EdgeColumn::Time);
const LAST: ColumnSpec =
    ColumnSpec::new("last", ResultColumnType::I64, "the last time").of(EdgeColumn::Time);

/// The columns `nodes`, then those of the pairs of a graph with a time and without a weight;
/// each `nullable` or none.
pub(crate) const fn with_edges<const N: usize, const M: usize>(
    nodes: [ColumnSpec; N],
    nullable: bool,
) -> [ColumnSpec; M] {
    joined(nodes, &[EDGES, FIRST, LAST], nullable)
}

/// The same, of a graph with a weight too.
pub(crate) const fn with_weight<const N: usize, const M: usize>(
    nodes: [ColumnSpec; N],
    nullable: bool,
) -> [ColumnSpec; M] {
    joined(nodes, &[EDGES, WEIGHT, FIRST, LAST], nullable)
}

const fn joined<const N: usize, const M: usize>(
    nodes: [ColumnSpec; N],
    pairs: &[ColumnSpec],
    nullable: bool,
) -> [ColumnSpec; M] {
    assert!(N + pairs.len() == M, "a table of other columns");
    let mut all = [EDGES; M];
    let mut i = 0;
    while i < M {
        let column = if i < N { nodes[i] } else { pairs[i - N] };
        all[i] = if nullable { column.nullable() } else { column };
        i += 1;
    }
    all
}

/// `all`, whose last two are the times, as a graph of `shape` has them.
pub(crate) fn columns(all: &'static [ColumnSpec], shape: Shape) -> &'static [ColumnSpec] {
    if shape.time {
        all
    } else {
        &all[..all.len() - 2]
    }
}

/// The result of these `columns` of pairs: the highest weight comes first, and without one the
/// most edges.
pub(crate) const fn pairs(columns: &'static [ColumnSpec], shape: Shape) -> Schema {
    let by = if shape.weight { "weight" } else { rows::EDGES };
    rows(columns, First::Highest(by))
}

/// A result of rows that are counted by the run.
pub(crate) const fn rows(columns: &'static [ColumnSpec], first: First) -> Schema {
    Schema {
        domain: Domain::Rows,
        ..Schema::nodes(columns, first).unstored()
    }
}

/// What a query of `direction` that gives a row for each pair reads of a graph that is
/// `directed` or not.
pub(crate) fn needs(direction: Direction, directed: bool) -> Needs {
    let pairs = Needs::OUT.of_nodes().pairs();
    if directed && direction != Direction::Out {
        pairs.with(Representation::InLists, Usage::Needs)
    } else {
        pairs
    }
}

/// What a query reads that looks in the shorter of the lists that can tell.
pub(crate) const fn shorter() -> Needs {
    Needs::OUT
        .of_nodes()
        .with(Representation::InLists, Usage::Helps)
}

/// The work of a query that does `step`, one list after the other.
pub(crate) fn work(step: &'static str, holders: Vec<Holder>) -> Work {
    Work::one(
        step,
        holders,
        1,
        vec![Pass::named("the lists of the nodes")],
    )
}
