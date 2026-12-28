// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `components` operation (ADR 0032): weak components.

use everygraph_core::Memory;

use super::{Numbered, WccOptions, number, wcc};
use crate::edge_map::{Error, Source};
use crate::operation::{
    Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, Fact, FactSpec,
    FactType, First, Holder, Kernel, KernelInput, Output, Pass, ResultColumnType, Returns, Schema,
    Times, Work,
};

/// The facts of a numbering of components, which the strong components share.
pub(crate) static FACTS: [FactSpec; 2] = [
    FactSpec::new("components", FactType::Count, "the number of components")
        .phrase("{} component", "{} components")
        .summary(),
    FactSpec::new(
        "largest",
        FactType::Count,
        "the nodes of the largest component",
    )
    .phrase("the largest has {} node", "the largest has {} nodes")
    .summary(),
];

/// The column `component` of a numbering, with [`FACTS`].
pub(crate) fn numbered(n: Numbered) -> Output {
    Output::column("component", Column::U32(n.component)).with_facts(vec![
        ("components", Fact::Count(n.components)),
        ("largest", Fact::Count(n.largest)),
    ])
}

const COMPONENT: ColumnSpec = ColumnSpec::new(
    "component",
    ResultColumnType::U32,
    "the number of the node's component, from 0 by decreasing size",
);
static GROUPS: [ColumnSpec; 2] = COMPONENT.groups();

/// Weakly connected components, numbered by decreasing size.
pub(crate) static ENTRY: Entry = Entry::new(
    "components",
    Category::Structure,
    "the connected component of each node, numbered from 0 by decreasing size; of two of \
     equal size, the one with the earlier node first",
    Returns::Fixed(Schema::nodes(&[COMPONENT], First::Groups(&GROUPS)).facts(&FACTS)),
    work,
    &Components,
)
.sheet(Capabilities::STABLE);

/// At numbering, the labels, the sizes by node and the numbers (4 bytes each), and the
/// roots' offsets, two words per range of 2^14 nodes and one more (`components::number`).
pub(crate) fn numbering(c: &Counts) -> Bytes {
    let ranges = u64::from(c.nodes).div_ceil(1 << 14);
    Bytes::nodes(12).and((2 * ranges + 1) * size_of::<usize>() as u64)
}

/// The numbering, after the labels of one pass over every list (`components::wcc`).
fn work(_: &Args, c: &Counts) -> Work {
    Work::one(
        "join components",
        vec![Holder::exact(
            "labels, sizes and numbers",
            numbering(c),
            &[
                "node cells",
                "component sizes by node",
                "component numbers",
                "component roots by range",
            ],
        )],
        1,
        vec![Pass::scan("labels", Times::exactly(1))],
    )
}

struct Components;

impl Kernel for Components {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let options = WccOptions {
            symmetric: !lanes.directed,
            sample: false,
        };
        Ok(numbered(number(&wcc(lanes.out, memory, options)?, memory)?))
    }
}
