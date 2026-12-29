// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The strong components of a directed graph (ADR 0032), called as
//! `components(strong=True)`.

use everygraph_core::Memory;

use super::{PAIRS, most_slots, scc};
use crate::components::entry::{FACTS, numbered};
use crate::components::number;
use crate::edge_map::{Error, NodeSet, Source, blocks, set_tasks_bytes};
use crate::operation::{
    Args, Bytes, Capabilities, Category, ColumnSpec, Counts, Entry, First, Holder, Kernel,
    KernelInput, Literal, Needs, Output, Pass, Representation, ResultColumnType, Returns, Schema,
    Times, Unsupported, Usage, Work,
};

const COMPONENT: ColumnSpec = ColumnSpec::new(
    "component",
    ResultColumnType::U32,
    "the number of the node's strong component, from 0 by decreasing size",
);
static GROUPS: [ColumnSpec; 2] = COMPONENT.groups();

/// Strongly connected components, numbered by decreasing size.
pub(crate) static ENTRY: Entry = Entry::new(
    "components",
    Category::Structure,
    "the strongly connected component of each node of a directed graph, numbered from 0 \
     by decreasing size; of two of equal size, the one with the earlier node first",
    Returns::Fixed(Schema::nodes(&[COMPONENT], First::Groups(&GROUPS)).facts(&FACTS)),
    work,
    &Strong,
)
.flag("strong")
.sheet(Capabilities::EXPERIMENTAL)
.needs(|_, directed| {
    if directed {
        Ok(Needs::OUT.with(Representation::InLists, Usage::Needs))
    } else {
        Err(Unsupported {
            reason: "there is no direction to use: an undirected graph's strong components are \
                     its components",
            instead: &[("strong", Literal::Bool(false))],
            gives: "the components",
        })
    }
});

/// The parts (8), the parent cells (4), the sources of a batch, with room for every node (4),
/// and eight node sets: the nodes done, those of a batch, and for each direction the nodes
/// that a search reached and the two of its frontier. The batch of each node (1), once the
/// first is needed. Then the numbering, which adds 72 bytes at most: the rounds' state is
/// freed by then but the parent cells, which are its labels, and it takes 12 bytes a node and
/// at most 6 a node and 72 of a table (`by_key::table_bytes`). A pass over a node set holds a
/// few bytes a task, and the two searches of one source run at once: each has its tasks
/// (`set_tasks_bytes`), and the second its partial values beside those of a plan.
///
/// The pairs of a round of many sources take what the budget leaves, and none at the
/// least: a round they do not fit is cut ([`super`], "Pairs"). The copy of the rest, which
/// takes their place, needs less than the pairs may take: 4 bytes a node, and 32 a node and
/// 4 an entry of the rest.
fn work(_: &Args, c: &Counts) -> Work {
    let sets = 8 * c.node_set();
    Work::one(
        "search both ways from sources",
        vec![
            Holder::upper("per-node state", Bytes::nodes(17).and(sets + 72))
                .at_least(Bytes::nodes(16).and(sets)),
            Holder::elastic(
                "pairs found",
                Bytes::ZERO,
                Bytes::fixed(pairs_most(c)),
                Bytes::ZERO,
                &[PAIRS],
            ),
            Holder::upper(
                "node set tasks",
                Bytes::fixed(
                    2 * set_tasks_bytes::<(u64, u64)>(c.nodes, 4) + 8 * u64::from(blocks(c.nodes)),
                ),
            ),
        ],
        // A step that pulls has a second reader, for what is past the first piece of a list.
        2,
        vec![Pass::mixed("rounds", Times::Open("rounds that double"))],
    )
}

/// The most a round of many sources holds under [`PAIRS`]: two sets of pairs of at most
/// [`most_slots`] slots of 9 bytes, the second of which grows beside its old slots, half
/// as many; and a step's bound and value per task.
fn pairs_most(c: &Counts) -> u64 {
    let slots = most_slots(c.nodes.into(), c.entries);
    let tasks = NodeSet::task_bytes(c.nodes, 2 * size_of::<Result<u64, Error>>());
    (slots.saturating_mul(45) / 2).saturating_add(tasks)
}

struct Strong;

impl Kernel for Strong {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let inn = lanes
            .inn
            .ok_or(Error::Invalid("strong components without in-lists"))?;
        Ok(numbered(number(&scc(lanes.out, inn, memory)?, memory)?))
    }
}
