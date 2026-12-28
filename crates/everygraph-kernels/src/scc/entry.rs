// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The strong components of a directed graph (ADR 0032), called as
//! `components(strong=True)`.

use everygraph_core::Memory;

use super::{PAIRS, most_slots, scc};
use crate::components::entry::{FACTS, numbered, numbering};
use crate::components::number;
use crate::edge_map::{Error, NodeSet, Source, set_tasks_bytes, traversal_tasks};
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

/// The parts (8), the parent cells (4) and the batch of each node (1), and a node set of
/// the nodes done, at the least. The two searches of the first round, one after the
/// other: the distances of both (8), and the two node sets of one (`traversal::bfs`).
/// Later rounds hold less per node: the sources of a batch, with room for every node
/// (4), and five node sets: the batch's, the frontier's two, and the two of a round of
/// one source. Then the numbering ([`numbering`]): the rounds' state is freed by then
/// but the parent cells, which are its labels, so its 12 bytes a node fit in the
/// rounds' 21 and only its fixed bytes are added. A pass over a node set holds a few
/// bytes a task (`set_tasks_bytes`, `traversal_tasks`).
///
/// The pairs of a round of many sources take what the budget leaves, and none at the
/// least: a round they do not fit is cut ([`super`], "Pairs"). The copy of the rest, which
/// takes their place, needs less than the pairs may take: 4 bytes a node, and 32 a node and
/// 4 an entry of the rest.
fn work(_: &Args, c: &Counts) -> Work {
    let rounds = Bytes::nodes(21).and(6 * c.node_set());
    let most = Bytes {
        fixed: rounds.fixed + numbering(c).fixed,
        ..rounds
    };
    Work::one(
        "search both ways from sources",
        vec![
            Holder::upper("per-node state", most).at_least(Bytes::nodes(13).and(c.node_set())),
            Holder::elastic(
                "pairs found",
                Bytes::ZERO,
                Bytes::fixed(pairs_most(c)),
                Bytes::ZERO,
                &[PAIRS],
            ),
            Holder::upper(
                "node set tasks",
                Bytes::fixed(set_tasks_bytes::<u64>(c.nodes, 5).max(traversal_tasks(c.nodes))),
            ),
        ],
        // A bottom-up step of the first round's search has a second reader (`Plan::scan_until`).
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
