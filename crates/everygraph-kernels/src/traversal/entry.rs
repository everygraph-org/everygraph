// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `bfs` operation (ADR 0032).

use everygraph_core::Memory;

use super::{Bfs, UNREACHED, bfs};
use crate::edge_map::{Error, Source, traversal_tasks};
use crate::operation::{
    Arg, Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, Fact, FactSpec,
    FactType, Holder, Kernel, KernelInput, Literal, Needs, Output, Param, Pass, Representation,
    ResultColumnType, Returns, Schema, Times, Unsupported, Usage, Work, kind,
};
use crate::result::Validity;

static PARAMS: [Param; 3] = [
    Param::node("source", "the node to search from"),
    Param::maybe_count("max_hops", "stop at this distance"),
    Param::choice(
        "direction",
        &["out", "in", "both"],
        "out",
        "the edges followed on a directed graph",
    )
    .key_unless(Literal::Choice("out")),
];

const SOURCE: Arg<kind::Node> = Arg::new(&PARAMS, "source");
const MAX_HOPS: Arg<kind::MaybeCount> = Arg::new(&PARAMS, "max_hops");
const DIRECTION: Arg<kind::Choice> = Arg::new(&PARAMS, "direction");

/// Hops from one node.
pub(crate) static ENTRY: Entry = Entry::new(
    "bfs",
    Category::Paths,
    "hops from a node to every node",
    // One table per source (`docs/api-sketch.md` § 2.8).
    Returns::Fixed(
        Schema::nodes(&[
            ColumnSpec::new(
                "distance",
                ResultColumnType::U32,
                "hops from the source; null where unreachable",
            )
            .nullable(),
            ColumnSpec::new(
                "parent",
                ResultColumnType::Node,
                "the earliest node in graph order one hop closer to the source; null at the source \
                 and where unreachable",
            )
            .nullable(),
        ])
        .facts(&[
            FactSpec::new("reached", FactType::Count, "the nodes reached")
                .phrase("{} node reached", "{} nodes reached")
                .summary(),
            FactSpec::new("hops", FactType::Count, "the largest distance reached")
                .phrase("the farthest {} hop away", "the farthest {} hops away")
                .summary(),
        ])
        .unstored(),
    ),
    work,
    &Search,
)
.params(&PARAMS)
.sheet(Capabilities::STABLE)
.needs(needs);

/// A search along the out-lists steps bottom-up along the in-lists when the file holds
/// them; one along the in-lists needs them; one in both directions follows the
/// projection. A search of the whole graph reads a raw copy the session holds.
fn needs(args: &Args, _: bool) -> Result<Needs, Unsupported> {
    let needs = match args.get(DIRECTION) {
        "in" => Needs::OUT.with(Representation::InLists, Usage::Needs),
        "both" => Needs::OUT.with(Representation::Projection, Usage::Needs),
        _ => Needs::OUT.with(Representation::InLists, Usage::Helps),
    };
    Ok(if args.get(MAX_HOPS).is_none() {
        needs.with(Representation::Raw, Usage::Helps)
    } else {
        needs
    })
}

/// Distances and parents (8), and the node sets of the frontier and of the next nodes:
/// all made before the search, of these sizes whatever the graph's shape. The result
/// columns are the distances and the parents. A top-down step holds its tasks besides,
/// a few bytes for each task of `TASK_WORDS` marked words (`traversal_tasks`). A
/// bottom-up step's later pieces of a list are read by a second reader
/// (`Plan::scan_until`).
fn work(_: &Args, c: &Counts) -> Work {
    let bottom_up = !c.directed || c.in_lists;
    Work::one(
        "search from the source",
        vec![
            Holder::exact(
                "distances, parents and frontier",
                Bytes::nodes(8).and(2 * c.node_set()),
                &["bfs state", "node set"],
            ),
            Holder::upper("node set tasks", Bytes::fixed(traversal_tasks(c.nodes))),
        ],
        if bottom_up { 2 } else { 1 },
        vec![Pass::mixed("levels", Times::Open("a level at a time"))],
    )
}

struct Search;

impl Kernel for Search {
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let (out, inn) = (lanes.out, lanes.inn);
        let (lists, back) = match (args.get(DIRECTION), inn) {
            _ if !lanes.directed => (out, Some(out)),
            ("in", Some(inn)) => (inn, Some(out)),
            (_, back) => (out, back),
        };
        let p = Bfs {
            max_hops: args.get(MAX_HOPS),
            parents: true,
        };
        let hops = bfs(lists, back, args.get(SOURCE), &p, memory)?;
        let distance = hops.distance;
        let parent = hops
            .parent
            .ok_or(Error::Invalid("a search without parents"))?;
        let (mut reached, mut farthest) = (0, 0);
        for &d in distance.segments().flatten().filter(|&&d| d != UNREACHED) {
            reached += 1;
            farthest = farthest.max(d);
        }
        // The source has no parent; a node not reached has neither.
        let valid = vec![
            (
                "distance",
                Validity::from_fn(memory, distance.len(), |v| distance[v] != UNREACHED)?,
            ),
            (
                "parent",
                Validity::from_fn(memory, parent.len(), |v| parent[v] != UNREACHED)?,
            ),
        ];
        Ok(Output::columns(vec![
            ("distance", Column::U32(distance)),
            ("parent", Column::Node(parent)),
        ])
        .with_valid(valid)
        .with_facts(vec![
            ("reached", Fact::Count(reached)),
            ("hops", Fact::Count(u64::from(farthest))),
        ]))
    }
}
