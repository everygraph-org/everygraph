// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `degrees` operation (ADR 0032).

use everygraph_core::{Memory, NodeArray, usize_of};

use super::{Loop, degrees, weighted_degrees};
use crate::edge_map::{Error, Source};
use crate::operation::{
    Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, First, Holder, Kernel,
    KernelInput, Needs, Output, Param, Pass, Representation, ResultColumnType, Returns, Schema,
    Shape, Times, Usage, Work,
};

static PARAMS: [Param; 2] = [
    Param::nodes(
        "nodes",
        "the nodes given, in that order; every node when left out",
    ),
    Param::weight_column("a column of the edges, whose sum at each node is the column `weighted`"),
];

/// The degree of each node: the entries of its list, a kept loop counted twice on an
/// undirected graph (`docs/spec/graph-semantics.md` § 3). On a directed one its in- and
/// out-degree, and its degree in the undirected projection ([`Representation::Degrees`]); only the
/// out-degree when the file has no in-adjacency. With a column of the edges, also its sum
/// over the pairs of each node in the undirected projection, a kept loop counted twice.
/// Its `nodes` select its rows.
pub(crate) static ENTRY: Entry = Entry::new(
    "degrees",
    Category::Structure,
    "the distinct neighbours of each node, a kept loop counted twice; on a directed graph \
     out of it, into it and either way",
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
        .with(Representation::Degrees, Usage::Reads);
    Ok(match args.column() {
        Some(_) => needs.with(Representation::Values, Usage::Needs),
        None => needs,
    })
});

fn result(args: &Args, shape: Shape) -> Schema {
    const OUT_DEGREE: ColumnSpec = ColumnSpec::new(
        "out_degree",
        ResultColumnType::U32,
        "the distinct neighbours that the node has an edge to",
    );
    const WEIGHTED: ColumnSpec = ColumnSpec::new(
        "weighted",
        ResultColumnType::F64,
        "with a weight column, its sum over the edges at the node, a kept loop counted twice",
    );
    const UNDIRECTED: [ColumnSpec; 2] = [
        ColumnSpec::new(
            "degree",
            ResultColumnType::U32,
            "the distinct neighbours of the node, a kept loop counted twice",
        ),
        WEIGHTED,
    ];
    const OUT: [ColumnSpec; 1] = [OUT_DEGREE];
    const BOTH: [ColumnSpec; 4] = [
        ColumnSpec::new(
            "in_degree",
            ResultColumnType::U32,
            "the distinct neighbours that have an edge to the node, when the file holds the in-lists",
        ),
        OUT_DEGREE,
        ColumnSpec::new(
            Representation::DEGREE,
            ResultColumnType::U32,
            "the distinct neighbours of the node, in either direction",
        ),
        WEIGHTED,
    ];
    let weighted = usize::from(args.column().is_some());
    let (columns, first): (&'static [ColumnSpec], _) = match (shape.directed, shape.in_lists) {
        (false, _) => (&UNDIRECTED[..1 + weighted], Representation::DEGREE),
        (true, false) => (&OUT, OUT_DEGREE.name),
        (true, true) => (&BOTH[..3 + weighted], Representation::DEGREE),
    };
    // A directed graph's columns depend on the lists its file holds.
    let schema = Schema::nodes(columns, First::Highest(first));
    if shape.directed {
        schema.unstored()
    } else {
        schema
    }
}

/// One column of degrees, or three on a directed graph with in-lists, and the sums of the
/// weight. A directed graph's out- and in-degrees come from the indexes alone. Its degrees
/// in the projection read both lists, and so do its sums, and an undirected graph's
/// degrees read the lists for their loops.
fn work(args: &Args, c: &Counts) -> Work {
    let both_ways = !c.directed || c.in_lists;
    let weighted = u64::from(args.column().is_some() && both_ways);
    let columns = if c.directed && c.in_lists { 3 } else { 1 };
    let projection = u64::from(c.directed && c.in_lists);
    let scans = u64::from(!c.directed).max(weighted);
    let mut holders = vec![Holder::exact(
        "degree columns",
        Bytes::nodes(4 * columns),
        &["degrees"],
    )];
    if weighted > 0 {
        holders.push(Holder::exact(
            "weight sums",
            Bytes::nodes(8),
            &["strengths"],
        ));
    }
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
        let (own, name) = if lanes.directed {
            (Loop::Once, "out_degree")
        } else {
            (Loop::Twice, "degree")
        };
        let [out, inn] = lanes.values;
        // The strength in the projection is the sum of both directions.
        let mut strengths = match out {
            Some(_) if !lanes.directed || lanes.inn.is_some() => {
                let n = usize_of(lanes.out.nodes());
                Some(NodeArray::try_from_fn(memory, "strengths", n, |_| 0.0)?)
            }
            _ => None,
        };
        let mut count = |plan, values| match (&mut strengths, values) {
            (Some(sums), Some(values)) => weighted_degrees(plan, memory, values, own, sums),
            _ => degrees(plan, memory, own),
        };
        let mut columns = Vec::new();
        if let Some(lists) = lanes.inn {
            columns.push(("in_degree", Column::U32(count(lists, inn)?)));
        }
        columns.push((name, Column::U32(count(lanes.out, out)?)));
        columns.extend(strengths.map(|sums| ("weighted", Column::F64(sums))));
        Ok(Output::columns(columns))
    }
}
