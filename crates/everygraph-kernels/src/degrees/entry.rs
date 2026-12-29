// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `degrees` operation (ADR 0032).

use everygraph_core::Memory;

use super::{AHEAD, Loop, READ_AHEAD, Reads, Totals, totals};
use crate::edge_map::{Error, Source};
use crate::operation::{
    Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, First, Holder, Kernel,
    KernelInput, Needs, Output, Param, Pass, Representation, ResultColumnType, Returns, Schema,
    Shape, Times, Usage, Word, Work,
};

static PARAMS: [Param; 2] = [
    Param::nodes(
        "nodes",
        "the nodes given, in that order; every node when left out",
    ),
    Param::weight_column("a column of the edges, whose sum at each node is a column of the result"),
];

/// What is at each node: its distinct neighbours, which are the entries of its list; its
/// edges, where some pair has more than one; and the sum of a column of the edges, where the
/// call names one (`docs/spec/graph-semantics.md` § 3). On a directed graph each of them
/// into the node and out of it, and its degree in the undirected projection
/// ([`Representation::Degrees`]); only those out of it when the file has no in-adjacency.
/// Its `nodes` select its rows.
pub(crate) static ENTRY: Entry = Entry { version: 2, ..CALL };

const CALL: Entry = Entry::new(
    "degrees",
    Category::Structure,
    "what is at each node: its distinct neighbours, its edges, and the sum of their weight; \
     on a directed graph what comes in and what goes out",
    Returns::Of(result),
    work,
    &Degrees,
)
.params(&PARAMS)
.rows("nodes")
.sheet(Capabilities::STABLE)
.needs(|args, _| {
    let needs = Needs::OUT
        .with(Representation::InLists, Usage::Reads)
        .with(Representation::Degrees, Usage::Reads)
        .with(Representation::EdgeCounts, Usage::Reads);
    Ok(match args.column() {
        Some(_) => needs.with(Representation::Values, Usage::Needs),
        None => needs,
    })
});

const WORDS: [Word; 3] = [
    Word {
        name: Representation::DEGREE,
        counts: "distinct neighbours",
    },
    Word {
        name: "edges",
        counts: "each edge",
    },
    Word {
        name: "weight",
        counts: "the sum of {}",
    },
];

const WEIGHT: ColumnSpec = ColumnSpec::new(
    "weight",
    ResultColumnType::F64,
    "with a weight column, its sum over the edges at the node, a kept loop counted twice",
);
const EDGES: ColumnSpec = ColumnSpec::new(
    "edges",
    ResultColumnType::U64,
    "where the edges of a pair repeat, the edges at the node, a kept loop counted twice",
);
const DEGREE: ColumnSpec = ColumnSpec::new(
    Representation::DEGREE,
    ResultColumnType::U32,
    "the distinct neighbours of the node, a kept loop counted twice",
);
const IN_WEIGHT: ColumnSpec = ColumnSpec::new(
    "in_weight",
    ResultColumnType::F64,
    "with a weight column, its sum over the edges into the node",
);
const IN_EDGES: ColumnSpec = ColumnSpec::new(
    "in_edges",
    ResultColumnType::U64,
    "where the edges of a pair repeat, the edges into the node",
);
const IN_DEGREE: ColumnSpec = ColumnSpec::new(
    "in_degree",
    ResultColumnType::U32,
    "the distinct neighbours that have an edge to the node, when the file holds the in-lists",
);
const OUT_WEIGHT: ColumnSpec = ColumnSpec::new(
    "out_weight",
    ResultColumnType::F64,
    "with a weight column, its sum over the edges out of the node",
);
const OUT_EDGES: ColumnSpec = ColumnSpec::new(
    "out_edges",
    ResultColumnType::U64,
    "where the edges of a pair repeat, the edges out of the node",
);
const OUT_DEGREE: ColumnSpec = ColumnSpec::new(
    "out_degree",
    ResultColumnType::U32,
    "the distinct neighbours that the node has an edge to",
);
const EITHER_WAY: ColumnSpec = ColumnSpec::new(
    Representation::DEGREE,
    ResultColumnType::U32,
    "the distinct neighbours of the node, in either direction",
);

/// Its columns, without a weight and with one, and in each case where no edge repeats and
/// where some do.
type Columns = [[&'static [ColumnSpec]; 2]; 2];

const UNDIRECTED: Columns = [
    [&[DEGREE], &[EDGES, DEGREE]],
    [&[WEIGHT, DEGREE], &[WEIGHT, EDGES, DEGREE]],
];
const OUT: Columns = [
    [&[OUT_DEGREE], &[OUT_EDGES, OUT_DEGREE]],
    [
        &[OUT_WEIGHT, OUT_DEGREE],
        &[OUT_WEIGHT, OUT_EDGES, OUT_DEGREE],
    ],
];
const BOTH: Columns = [
    [
        &[IN_DEGREE, OUT_DEGREE, EITHER_WAY],
        &[IN_EDGES, IN_DEGREE, OUT_EDGES, OUT_DEGREE, EITHER_WAY],
    ],
    [
        &[IN_WEIGHT, IN_DEGREE, OUT_WEIGHT, OUT_DEGREE, EITHER_WAY],
        &[
            IN_WEIGHT, IN_EDGES, IN_DEGREE, OUT_WEIGHT, OUT_EDGES, OUT_DEGREE, EITHER_WAY,
        ],
    ],
];

/// A person sees first the most that comes in: the weight, else the edges, else the
/// neighbours, which is the first column of each case. No file keeps it: the columns depend
/// on what the file holds, and a pass over the lists gives them again.
fn result(args: &Args, shape: Shape) -> Schema {
    let columns = match (shape.directed, shape.in_lists) {
        (false, _) => UNDIRECTED,
        (true, false) => OUT,
        (true, true) => BOTH,
    }[usize::from(args.column().is_some())][usize::from(shape.repeats)];
    Schema::nodes(columns, First::Highest(columns[0].name))
        .words(&WORDS)
        .unstored()
}

/// The columns of [`result`]. Degrees alone of one direction of a directed graph come from
/// the index. Every other column reads the lists: for the loops of an undirected graph, for
/// the number of edges and the weight of their entries, which each worker reads ahead, and
/// for the degrees in the projection.
fn work(args: &Args, c: &Counts) -> Work {
    let weighted = u64::from(args.column().is_some());
    let repeats = u64::from(c.repeats);
    let projection = u64::from(c.directed && c.in_lists);
    let directions = 1 + projection;
    let mut holders = vec![Holder::exact(
        "degree columns",
        Bytes::nodes(4 * (directions + projection)),
        &["degrees"],
    )];
    if repeats > 0 {
        holders.push(Holder::exact(
            "edge counts",
            Bytes::nodes(8 * directions),
            &["edge counts"],
        ));
    }
    if weighted > 0 {
        holders.push(Holder::exact(
            "weight sums",
            Bytes::nodes(8 * directions),
            &["weight sums"],
        ));
    }
    let read = repeats + weighted;
    if read > 0 {
        holders.push(Holder::upper(
            AHEAD,
            Bytes::ZERO.and_workers(8 * READ_AHEAD as u64 * read),
        ));
    }
    let scans = u64::from(!c.directed).max(weighted).max(repeats);
    Work::one(
        "count degrees",
        holders,
        scans,
        vec![Pass::scan("degrees", Times::exactly(scans + projection))],
    )
}

struct Degrees;

impl Kernel for Degrees {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let own = if lanes.directed {
            Loop::Once
        } else {
            Loop::Twice
        };
        let mut columns = Vec::new();
        let mut count = |plan, direction: usize, [weight, edges, degree]: [&'static str; 3]| {
            let reads = Reads {
                edges: lanes.edges[direction],
                weight: lanes.values[direction],
            };
            let totals: Totals = totals(plan, memory, reads, own)?;
            columns.extend(totals.weight.map(|sums| (weight, Column::F64(sums))));
            columns.extend(totals.edges.map(|sums| (edges, Column::U64(sums))));
            columns.push((degree, Column::U32(totals.degree)));
            Ok::<_, Error>(())
        };
        if let Some(lists) = lanes.inn {
            count(lists, 1, ["in_weight", "in_edges", "in_degree"])?;
        }
        if lanes.directed {
            count(lanes.out, 0, ["out_weight", "out_edges", "out_degree"])?;
        } else {
            count(lanes.out, 0, ["weight", "edges", "degree"])?;
        }
        Ok(Output::columns(columns))
    }
}
