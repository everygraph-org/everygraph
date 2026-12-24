// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `degrees` operation (ADR 0032).

use everygraph_core::Memory;

use super::{Loop, degrees};
use crate::edge_map::{Error, Source};
use crate::operation::{
    Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, Holder, Kernel,
    KernelInput, Needs, Output, Param, Pass, Representation, ResultColumnType, Returns, Schema,
    Shape, Times, Usage, Work,
};

static PARAMS: [Param; 1] = [Param::nodes(
    "nodes",
    "the nodes given, in that order; every node when left out",
)];

/// The degree of each node: the entries of its list, a kept loop counted twice on an
/// undirected graph (`docs/spec/graph-semantics.md` § 3). On a directed one its in- and
/// out-degree, and its degree in the undirected projection ([`Representation::Degrees`]); only the
/// out-degree when the file has no in-adjacency. Its `nodes` select its rows.
pub(crate) static ENTRY: Entry = Entry::new(
    "degrees",
    Category::Structure,
    "the edges at each node, a kept loop counted twice; on a directed graph, the edges out \
     of it, and when the file holds the in-lists also into it and its neighbours either way",
    Returns::Of(result),
    work,
    &Degrees,
)
.params(&PARAMS)
.rows("nodes")
.sheet(Capabilities::STABLE)
.needs(|_, _| {
    Ok(Needs::OUT
        .with(Representation::InLists, Usage::Reads)
        .with(Representation::Degrees, Usage::Reads))
});

fn result(_: &Args, shape: Shape) -> Schema {
    const OUT_DEGREE: ColumnSpec = ColumnSpec::new(
        "out_degree",
        ResultColumnType::U32,
        "the edges out of the node",
    );
    const UNDIRECTED: [ColumnSpec; 1] = [ColumnSpec::new(
        "degree",
        ResultColumnType::U32,
        "the edges at the node, a kept loop counted twice",
    )];
    const OUT: [ColumnSpec; 1] = [OUT_DEGREE];
    const BOTH: [ColumnSpec; 3] = [
        ColumnSpec::new(
            "in_degree",
            ResultColumnType::U32,
            "the edges into the node",
        ),
        OUT_DEGREE,
        ColumnSpec::new(
            Representation::DEGREE,
            ResultColumnType::U32,
            "the neighbours of the node, in either direction",
        ),
    ];
    let columns: &'static [ColumnSpec] = match (shape.directed, shape.in_lists) {
        (false, _) => &UNDIRECTED,
        (true, false) => &OUT,
        (true, true) => &BOTH,
    };
    // A directed graph's columns depend on the lists its file holds.
    let schema = Schema::nodes(columns);
    if shape.directed {
        schema.unstored()
    } else {
        schema
    }
}

/// One column, or three on a directed graph with in-lists. A directed graph's out- and
/// in-degrees come from the indexes alone; an undirected graph's degrees read the lists
/// for their loops, and a directed graph's degrees in the projection read both lists.
fn work(_: &Args, c: &Counts) -> Work {
    let columns = if c.directed && c.in_lists { 3 } else { 1 };
    let passes = u64::from(!c.directed || c.in_lists);
    Work::one(
        "count degrees",
        vec![Holder::exact(
            "degree columns",
            Bytes::nodes(4 * columns),
            &["degrees"],
        )],
        u64::from(!c.directed),
        vec![Pass::scan("degrees", Times::exactly(passes))],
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
        if let Some(inn) = lanes.inn {
            columns.push(("in_degree", Column::U32(degrees(inn, memory, own)?)));
        }
        let name = if lanes.directed {
            "out_degree"
        } else {
            "degree"
        };
        columns.push((name, Column::U32(degrees(lanes.out, memory, own)?)));
        Ok(Output::columns(columns))
    }
}
