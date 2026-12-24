// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `pagerank` operation (ADR 0032).

use everygraph_core::{Memory, NodeArray};

use super::{PageRank, PullLists, pagerank, strength};
use crate::edge_map::{Error, Source, one_segment};
use crate::operation::{
    Arg, Args, Bytes, Capabilities, Category, Column, ColumnSpec, Counts, Entry, Fact, FactSpec,
    FactType, Holder, Kernel, KernelInput, Literal, Needs, Output, Param, Pass, Range,
    Representation, ResultColumnType, Returns, Schema, Shape, Times, Usage, Work, kind,
};

static PARAMS: [Param; 6] = [
    Param::real("damping", 0.85, "the probability of following an edge")
        .range(Range::Real(0.0, 1.0)),
    Param::count("max_iter", 100, "iterations at most"),
    Param::nodes(
        "personalize",
        "restart at these nodes only; such a result is not kept in the file",
    ),
    Param::choice(
        "precision",
        &["full", "low"],
        "full",
        "64-bit or 32-bit state",
    )
    .lighter(
        Literal::Choice("low"),
        "32-bit state: about half the memory, slightly less exact",
    ),
    Param::real(
        "tol",
        1e-6,
        "stop when the sum of absolute changes is below it, not scaled by the number of nodes \
         (unlike NetworkX)",
    )
    .range(Range::Real(0.0, f64::INFINITY)),
    Param::choice(
        "weight",
        &["pairs", "edges"],
        "pairs",
        "what a connected pair counts: 1, or its number of edges",
    )
    .key_unless(Literal::Choice("pairs")),
];

const DAMPING: Arg<kind::Real> = Arg::new(&PARAMS, "damping");
const MAX_ITER: Arg<kind::Count> = Arg::new(&PARAMS, "max_iter");
const PERSONALIZE: Arg<kind::Nodes> = Arg::new(&PARAMS, "personalize");
const PRECISION: Arg<kind::Choice> = Arg::new(&PARAMS, "precision");
const TOL: Arg<kind::Real> = Arg::new(&PARAMS, "tol");
const WEIGHT: Arg<kind::Choice> = Arg::new(&PARAMS, "weight");

/// `PageRank`.
pub(crate) static ENTRY: Entry = Entry::new(
    "pagerank",
    Category::Centrality,
    "the PageRank of each node, the scores summing to 1",
    Returns::Of(result),
    work,
    &Ranks,
)
.params(&PARAMS)
.sheet(Capabilities::STABLE)
// A directed graph's ranks pull along its in-lists.
.needs(|args, _| {
    let needs = Needs::OUT.with(Representation::InLists, Usage::Needs);
    Ok(if edges(args) {
        needs.with(Representation::Events, Usage::Needs)
    } else {
        needs
    })
});

fn result(args: &Args, _: Shape) -> Schema {
    const DOC: &str = "the PageRank of the node";
    const FULL: [ColumnSpec; 1] = [ColumnSpec::new("pagerank", ResultColumnType::F64, DOC)];
    const LOW: [ColumnSpec; 1] = [ColumnSpec::new("pagerank", ResultColumnType::F32, DOC)];
    const FACTS: [FactSpec; 2] = [
        FactSpec::new("iterations", FactType::Count, "the iterations run")
            .phrase("{} iteration", "{} iterations"),
        FactSpec::new(
            "converged",
            FactType::Bool,
            "whether the change fell below tol",
        ),
    ];
    let schema = Schema::nodes(if low(args) { &LOW } else { &FULL }).facts(&FACTS);
    // A personalized result is one per seed set.
    if args.get(PERSONALIZE).is_none() {
        schema
    } else {
        schema.unstored()
    }
}

fn low(args: &Args) -> bool {
    args.get(PRECISION) == "low"
}

fn edges(args: &Args) -> bool {
    args.get(WEIGHT) == "edges"
}

/// Strengths (f64), the set of nodes with a kept loop of an undirected graph and a
/// personalized run's seeds, and three rank arrays (`pagerank::pagerank`); the result is
/// one of them. Counted edges are one f64 per entry of each list it reads, when some pair
/// repeats.
fn work(args: &Args, c: &Counts) -> Work {
    let f = if low(args) { 4 } else { 8 };
    let personal = args.get(PERSONALIZE).is_some();
    let sets = u64::from(!c.directed) + u64::from(personal);
    let mut holders = vec![
        Holder::exact("strengths", Bytes::nodes(8), &["strengths"]),
        Holder::exact(
            "ranks",
            Bytes::nodes(3 * f),
            &["pagerank", "pagerank next", "pagerank contributions"],
        ),
        Holder::exact(
            "node sets",
            Bytes::fixed(sets * c.node_set()),
            &["node set"],
        ),
    ];
    if edges(args) && c.repeats {
        let sides = 1 + u64::from(c.in_lists);
        holders.push(Holder::exact(
            "pair weights",
            Bytes::ZERO.and_entries(8 * sides),
            &["pair weights"],
        ));
    }
    // The strengths read the lists unless the graph is directed and counts pairs (its
    // degrees come from the index), and an undirected graph that counts edges reads them
    // once more for its loops. An iteration reads the lists once; one may be enough
    // when it may stop early (`pagerank::pagerank`).
    let (undirected, counted) = (u64::from(!c.directed), u64::from(edges(args)));
    let max_iter = u64::from(args.get(MAX_ITER));
    let first = if args.get(TOL) > 0.0 { 1 } else { max_iter }.min(max_iter);
    Work::one(
        "compute ranks",
        holders,
        1,
        vec![
            Pass::scan("strengths", Times::exactly(counted | undirected)),
            Pass::scan("loops", Times::exactly(counted * undirected)),
            Pass::scan("iterations", Times::Between(first, max_iter)),
        ],
    )
}

struct Ranks;

impl Kernel for Ranks {
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let params = PageRank {
            damping: args.get(DAMPING),
            tol: args.get(TOL),
            max_iter: args.get(MAX_ITER),
            personalize: args.get(PERSONALIZE),
        };
        let (pull, pull_weights) = match lanes.inn {
            Some(inn) => (inn, lanes.weights[1]),
            None => (lanes.out, lanes.weights[0]),
        };
        let g = PullLists {
            lists: pull,
            weights: one(pull_weights)?,
            directed: lanes.directed,
        };
        let strength = strength(lanes.out, one(lanes.weights[0])?, lanes.directed, memory)?;
        let strength = one_segment(&strength)?;
        let (column, iterations, change) = if low(args) {
            let r = pagerank::<_, f32>(&g, strength, &params, memory)?;
            (Column::F32(r.values), r.iterations, r.change)
        } else {
            let r = pagerank::<_, f64>(&g, strength, &params, memory)?;
            (Column::F64(r.values), r.iterations, r.change)
        };
        Ok(Output::column("pagerank", column).with_facts(vec![
            ("iterations", Fact::Count(u64::from(iterations))),
            ("converged", Fact::Bool(change < params.tol)),
        ]))
    }
}

/// The values of `weights` in one slice.
fn one(weights: Option<&NodeArray<f64>>) -> Result<Option<&[f64]>, Error> {
    weights.map(one_segment).transpose()
}
