// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `communities` operation (ADR 0032): Leiden, with direction ignored, and its counted
//! work.

use std::num::NonZeroU32;
use std::sync::Arc;

use everygraph_core::{Memory, MemoryKind, Reservation, par};
use everygraph_kernels::edge_map::{Error, Source, one_segment};
use everygraph_kernels::operation::{
    Arg, Args, Bytes, Category, Column, ColumnSpec, Counted, Counts, DETERMINISTIC, Entry, Fact,
    FactSpec, FactType, Holder, Kernel, KernelInput, ListCounts, Literal, Needs, Output, Param,
    Pass, Range, Representation, ResultColumnType, Returns, Schema, Times, Usage, Work, kind,
};

use crate::leiden::{
    Coarsening, Communities as Found, Ledger, MAX_RESOLUTION, Mode, Objective, Options, leiden_with,
};
use crate::level::{MAX_SWEEPS, Weights};
use crate::room::Room;
use crate::weights::{EdgeWeights, power_of_two};
use crate::{aggregate, table};

static PARAMS: [Param; 7] = [
    Param::choice(
        "method",
        &["leiden"],
        "leiden",
        "how the communities are found",
    )
    .key_unless(Literal::Choice("leiden")),
    Param::real("resolution", 1.0, "larger gives more, smaller communities")
        .range(Range::Real(0.0, MAX_RESOLUTION)),
    Param::choice(
        "objective",
        &["modularity", "cpm"],
        "modularity",
        "what is maximized: modularity, or the Constant Potts Model",
    ),
    Param::count("iterations", 1, "iterations of Leiden").range(Range::at_least(1)),
    Param::weight("a column of the edges, whose sum over a connected pair is its weight"),
    Param::flag(
        DETERMINISTIC,
        true,
        "the same communities at any thread count; false is faster and changes from run to run",
    ),
    Param::int(
        "seed",
        0,
        "seeds the visiting order, the sub-rounds and the ties",
    )
    .range(Range::at_least(0)),
];

const RESOLUTION: Arg<kind::Real> = Arg::new(&PARAMS, "resolution");
const OBJECTIVE: Arg<kind::Choice> = Arg::new(&PARAMS, "objective");
const ITERATIONS: Arg<kind::Count> = Arg::new(&PARAMS, "iterations");
const WEIGHT: Arg<kind::Weight> = Arg::new(&PARAMS, "weight");
const REPEATABLE: Arg<kind::Flag> = Arg::new(&PARAMS, DETERMINISTIC);
const SEED: Arg<kind::Int> = Arg::new(&PARAMS, "seed");

static FACTS: [FactSpec; 6] = [
    FactSpec::new("communities", FactType::Count, "the number of communities")
        .phrase("{} community", "{} communities")
        .summary(),
    FactSpec::new(
        "modularity",
        FactType::Real,
        "the modularity of the communities: at the resolution for modularity, at 1 for the \
         Constant Potts Model",
    )
    .summary(),
    FactSpec::new("iterations", FactType::Count, "the iterations run")
        .phrase("{} iteration", "{} iterations"),
    FactSpec::new(
        "levels",
        FactType::Count,
        "the levels of the last iteration, from the nodes to the communities",
    ),
    FactSpec::new(
        "sweeps",
        FactType::Count,
        "the sweeps of local moving over the graph's lists, in every iteration",
    ),
    FactSpec::new(
        "weight_unit",
        FactType::Real,
        "each weight was rounded to a multiple of this; absent when every pair weighs 1",
    ),
];

/// Communities, by Leiden. Direction is ignored: a directed graph's communities are
/// those of its projection.
pub(crate) static ENTRY: Entry = Entry::new(
    "communities",
    Category::Community,
    "the community of each node, by Leiden",
    // The communities of a graph file are kept as its hierarchy
    // (`docs/spec/eg-communities.md`), not as a column.
    Returns::Fixed(
        Schema::nodes(&[ColumnSpec::new(
            "community",
            ResultColumnType::U32,
            "the number of the node's community, from 0 in the order of each community's \
             smallest node",
        )])
        .facts(&FACTS)
        .unstored(),
    ),
    work,
    &Communities,
)
.params(&PARAMS)
.checkpoint("the lists of the first merged graph")
.needs(|args, _| {
    let needs = Needs::OUT.with(Representation::Projection, Usage::Needs);
    Ok(args.get(WEIGHT).needs(needs))
});

fn cpm(args: &Args) -> bool {
    args.get(OBJECTIVE) == "cpm"
}

/// The holders that a run reserves whole before it works, each under its name, and works in
/// ([`Room`]).
const STRENGTHS: &str = "strengths";
const LEVEL_STATE: &str = "level state";
const TABLES: &str = "community tables";
/// The holder that the run counts at its checkpoint.
const QUOTIENTS: &str = "quotient graphs";
const PAIR_WEIGHTS: &str = "pair weights";

/// The buckets of the sub-rounds and of the members (`par::scatter`), on a level of `nodes`
/// nodes: a count and a slice (24 bytes) for each of at most 1,024 buckets of each block of
/// 2^16 nodes, and 48 bytes a block.
fn buckets(nodes: u64) -> u64 {
    let buckets = nodes.div_ceil(256).clamp(4, 1024);
    nodes.div_ceil(1 << 16) * (24 * buckets + 48)
}

/// What a level of `c` nodes and entries holds at its peak, besides its strengths, the
/// tables and the quotient graphs: at most the most of its steps, by the bytes a node of
/// their arrays (`leiden::level`), each a value per node or per community, of which there
/// are no more:
///
/// - local moving: the schedule (4), a community, a tie draw, a volume and an active flag
///   (17); in the deterministic mode a size (4), the frontier of a round (4) and its moves
///   (20), in the fast mode the frontier as it is cut (8). A round is at most every node;
/// - refinement: of local moving a community, a tie draw and a volume (16); the schedule
///   (4), a refined community and its mass (12), in the deterministic mode a proposal (8),
///   and a frontier as it is cut (8);
/// - the quotient graph's build: the communities of local moving and of refinement (8),
///   the members (4), and for each refined community where its members start, the entries
///   before it and its number of keys (20);
/// - the last level: its communities and their table (`quality::tally`, 40).
///
/// Where a row can be too wide for a table, also the shared sums (8), and in the quotient
/// graph's build their places (8), with 24 bytes a piece of the row, and at most three
/// pieces per 2^15 entries, while the list of the pieces doubles.
///
/// Besides, a list of a frontier and where it starts for each 1,024 nodes (32), the heavy
/// nodes of the fast mode, and at most 128 bytes of ends. With `before`, the communities of
/// the iteration before (4).
fn level_state(deterministic: bool, before: bool, c: &Counts) -> Bytes {
    let (nodes, wide) = (
        u64::from(c.nodes),
        table::wide(c.nodes.into(), c.entries) > 0,
    );
    let shared = if wide { 8 } else { 0 };
    let (moving, refining) = if deterministic { (49, 48) } else { (29, 40) };
    let merging = 32 + 2 * shared;
    let per_node = (moving + shared)
        .max(refining + shared)
        .max(merging)
        .max(40);
    let pieces = if wide { c.entries / 128 + 1024 } else { 0 };
    let heavy = if deterministic {
        0
    } else {
        4 * nodes.min(1000)
    };
    let lists = 32 * nodes.div_ceil(1024);
    Bytes::nodes(per_node + if before { 4 } else { 0 })
        .and(buckets(nodes) + lists + heavy + pieces + 128)
}

/// Whether the quotient graphs of a run take their weights in 4 bytes an entry.
fn narrow(c: &Counts) -> bool {
    !c.weighted && Weights::Unit.narrow(c.nodes, c.entries)
}

/// The counted work of a run (ADR 0032). It reserves, before it works:
///
/// - the strengths of level 0 (8 bytes a node), with weights its entries of positive
///   weight (4), and for the Constant Potts Model its node counts (8), held to the end;
/// - the community of each node, which is the result (4);
/// - the most that a level holds ([`level_state`]);
/// - the tables, one a worker and never fewer than 16 (`table::bytes_for`).
///
/// It then counts the first quotient graph, at its checkpoint. What it holds besides is
/// the graph that a level reads and the one that it builds, of at most the nodes and the
/// entries of the first; before that count, of the graph's own. A later iteration makes a
/// first quotient graph again, of any size up to the graph's, so more than one iteration
/// keeps that bound.
///
/// The weight of each entry is the engine's to reserve. The plan counts the entries of a
/// projection at their most, and so their weights.
///
/// Each iteration reads the lists of level 0 in local moving (one sweep at least,
/// [`MAX_SWEEPS`] at most), in refinement, and to build the quotient graph (once or
/// twice), or for the last level's split and table. A list too wide for a table is read
/// twice in a sweep and in refinement, and five times more to build the quotient graph.
fn work(args: &Args, c: &Counts) -> Work {
    let (deterministic, cpm) = (args.get(REPEATABLE), cpm(args));
    let iterations = u64::from(args.get(ITERATIONS));
    let strengths = 8 + 4 * u64::from(c.weighted) + 8 * u64::from(cpm);
    let tables = table::bytes_for(c.nodes.into(), c.entries, c.workers);
    let narrow = narrow(c);
    let one = |nodes, entries| aggregate::bytes_for(nodes, entries, narrow, cpm);
    let mut holders = vec![
        Holder::exact(STRENGTHS, Bytes::nodes(strengths), &[STRENGTHS]),
        Holder::exact("communities", Bytes::nodes(4), &["membership"]),
        Holder::exact(
            LEVEL_STATE,
            level_state(deterministic, iterations > 1, c),
            &[LEVEL_STATE],
        ),
        Holder::exact(TABLES, Bytes::fixed(tables), &[TABLES]),
        Holder::upper(
            QUOTIENTS,
            Bytes::nodes(2 * (one(1, 0) - one(0, 0)))
                .and_entries(2 * (one(0, 1) - one(0, 0)))
                .and(2 * one(0, 0)),
        ),
    ];
    if c.weighted {
        holders.push(Holder::exact(
            PAIR_WEIGHTS,
            Bytes::ZERO.and_entries(8),
            &[PAIR_WEIGHTS],
        ));
    }
    let per = if c.entries == 0 { 0 } else { iterations };
    let again = u64::from(table::wide(c.nodes.into(), c.entries) > 0);
    let sweeps = u64::from(MAX_SWEEPS);
    Work::one(
        "find communities",
        holders,
        // A worker reads its lists and, building a quotient graph, its members' lists.
        2,
        vec![
            Pass::scan("strengths", Times::exactly(1)),
            Pass::mixed(
                "move nodes, refine and merge",
                Times::Between(3 * per, (sweeps + 3 + again * (sweeps + 6)) * per),
            ),
        ],
    )
}

struct Communities;

impl Kernel for Communities {
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let options = Options {
            mode: if args.get(REPEATABLE) {
                Mode::Deterministic
            } else {
                Mode::Fast
            },
            // The range of `iterations` starts at 1.
            iterations: NonZeroU32::new(args.get(ITERATIONS)).unwrap_or(NonZeroU32::MIN),
            objective: if cpm(args) {
                Objective::Cpm
            } else {
                Objective::Modularity
            },
            resolution: args.get(RESOLUTION),
            seed: args.get(SEED).cast_unsigned(),
            ..Options::default()
        };
        let weights = match lanes.weights[0] {
            Some(w) => EdgeWeights::Pairs(one_segment(w)?),
            None => EdgeWeights::Unit,
        };
        let source = lanes.out.source();
        let counts = Counts {
            nodes: source.nodes(),
            entries: source.entries(),
            // Not in the formula.
            max_degree: 0,
            directed: lanes.directed,
            in_lists: false,
            weighted: lanes.weights[0].is_some(),
            workers: par::sum_over_threads(|| Some(1)).unwrap_or(1),
        };
        let found = leiden_in(args, lanes, memory, &counts, &options, weights)?;
        let sweeps = found
            .stats
            .iter()
            .filter(|s| s.level == 0)
            .map(|s| u64::from(s.sweeps))
            .sum();
        // The last level counts when it merged nodes, or is the only one.
        let last = found.stats.iter().filter(|s| {
            let merged = s.communities < s.nodes || s.level == 0;
            s.iteration + 1 == found.iterations && merged
        });
        let mut facts = vec![
            ("communities", Fact::Count(found.count.into())),
            ("modularity", Fact::Real(found.modularity)),
            ("iterations", Fact::Count(found.iterations.into())),
            ("levels", Fact::Count(last.count() as u64)),
            ("sweeps", Fact::Count(sweeps)),
        ];
        if let Some(s) = found.weight_scale {
            facts.push(("weight_unit", Fact::Real(power_of_two(-s))));
        }
        Ok(Output::column("community", Column::U32(found.membership)).with_facts(facts))
    }
}

/// Leiden in the memory that [`work`] says for `counts`: what it certainly holds, reserved
/// first; and the quotient graphs, at most as the plan bounds them, and once the first is
/// counted, as its checkpoint says.
fn leiden_in<S: Source>(
    args: &Args,
    lanes: &KernelInput<'_, '_, '_, S>,
    memory: &Memory,
    counts: &Counts,
    options: &Options,
    weights: EdgeWeights<'_>,
) -> Result<Found, Error> {
    let work = work(args, counts);
    let of = |name| {
        let mut holders = work.holders();
        holders
            .find(|h| h.name == name)
            .expect("a holder of `work`")
    };
    let held: Vec<Reservation> = [STRENGTHS, LEVEL_STATE, TABLES]
        .into_iter()
        .map(|name| memory.reserve(name, MemoryKind::Anonymous, of(name).least(counts)))
        .collect::<Result<_, _>>()?;
    let quotients = of(QUOTIENTS);
    let most = quotients.most(counts).expect("an upper bound");
    // A page backend rounds the arrays, which the plan counts beside the holders.
    let pages = memory.pages().rounding();
    let rounded = |counts: &Counts| {
        let arrays = work.holders().map(|h| h.blocks(counts, pages.from)).sum();
        pages.most(arrays)
    };
    let room = Arc::new(Room::new(memory, held, QUOTIENTS, most + rounded(counts)));
    let again = args.get(ITERATIONS) > 1;
    let state = |c: &Counts| level_state(args.get(REPEATABLE), again, c).of(c);
    let counted = |nodes: u64, entries: u64| {
        let first = Counts {
            nodes: u32::try_from(nodes).expect("no more than the graph's"),
            entries,
            ..*counts
        };
        // While the first is built, the level holds its state; from then on two graphs are
        // held beside the state of a level that is no larger than the first.
        let one = if nodes == 0 {
            0
        } else {
            aggregate::bytes_for(nodes, entries, narrow(counts), cpm(args))
        };
        let bytes = if again {
            most
        } else {
            one.max((state(&first) + 2 * one).saturating_sub(state(counts)))
        };
        lanes.checkpoint.reached(Counted {
            holders: &[(QUOTIENTS, bytes)],
            lists: ListCounts { nodes, entries },
        })?;
        room.limit(bytes + rounded(counts));
        Ok(())
    };
    let ledger = Ledger {
        memory: &Memory::from(Arc::clone(&room)),
        outer: memory,
        keep: memory.available() >= most,
        counted: &counted,
        levels: false,
    };
    leiden_with(
        lanes.out.source(),
        weights,
        &ledger,
        lanes.settings,
        options,
        Coarsening::USUAL,
    )
}
