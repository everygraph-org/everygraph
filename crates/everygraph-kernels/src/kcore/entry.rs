// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `kcore` operation (ADR 0032).

use everygraph_core::Memory;

use super::{Sampler, kcore};
use crate::edge_map::{Buckets, Error, Source, set_tasks_bytes};
use crate::operation::{
    Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, Fact, FactSpec,
    FactType, First, Holder, Kernel, KernelInput, Needs, Output, Pass, Representation,
    ResultColumnType, Returns, Schema, Times, Usage, Work,
};

/// Core numbers. A directed graph's core numbers are those of its undirected projection.
pub(crate) static ENTRY: Entry = Entry::new(
    "kcore",
    Category::Structure,
    "the core number of each node, direction ignored",
    Returns::Fixed(
        Schema::nodes(
            &[ColumnSpec::new(
                "core",
                ResultColumnType::U32,
                "the core number of the node",
            )],
            First::Highest("core"),
        )
        .facts(&[FactSpec::new(
            "largest_core",
            FactType::Count,
            "the largest core number",
        )
        .phrase("largest core {}", "largest core {}")
        .summary()]),
    ),
    work,
    &Cores,
)
.sheet(Capabilities::STABLE)
.needs(|_, _| {
    Ok(Needs::OUT
        .with(Representation::Projection, Usage::Needs)
        .loopless())
});

/// Degrees and core numbers (8), and the node sets of the buckets, of the frontier (two)
/// and of the hubs to count again: all made before the peel, whatever the graph's shape.
/// The core numbers are the result. A list long enough to sample adds the sample
/// counters (8) and four lists of the hubs, each of at least `min_degree` entries. A
/// set's tasks hold a few bytes each (`set_tasks_bytes`); a subround's long lists are
/// listed, and those of a wave copied to be cut in parts.
fn work(_: &Args, c: &Counts) -> Work {
    let mut holders = vec![
        Holder::exact(
            "degrees, cores, frontier and buckets",
            Bytes::nodes(8).and((Buckets::NODE_SETS + 3) * c.node_set()),
            &["k-core degrees", "core numbers", "node set"],
        ),
        Holder::upper("long lists", Bytes::fixed(c.long_lists())),
        Holder::upper(
            "node set tasks",
            Bytes::fixed(set_tasks_bytes::<()>(c.nodes, Buckets::NODE_SETS + 3)),
        ),
    ];
    let min_degree = Sampler::for_nodes(c.nodes).min_degree;
    if c.max_degree >= min_degree {
        let hubs = (c.entries / u64::from(min_degree)).min(c.nodes.into());
        holders.push(Holder::upper(
            "hubs to sample",
            Bytes::nodes(8).and(16 * hubs),
        ));
    }
    Work::one(
        "peel cores",
        holders,
        2,
        // The degrees, unless the graph says that it has no loops, and once more if the peel
        // starts again without its samples; then the lists of each subround's nodes, and of
        // those its local queues take one at a time.
        vec![
            Pass::scan("degrees", Times::Between(0, 2)),
            Pass::mixed("peeling", Times::Open("a peel round at a time")),
        ],
    )
}

struct Cores;

impl Kernel for Cores {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let core = kcore(lanes.out, lanes.loopless, memory)?;
        let largest = core.segments().flatten().copied().max().unwrap_or(0);
        Ok(Output::column("core", Column::U32(core))
            .with_facts(vec![("largest_core", Fact::Count(u64::from(largest)))]))
    }
}
