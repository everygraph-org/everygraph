// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `communities` operation (ADR 0032): Leiden, with direction ignored, and its counted
//! work.

use std::num::NonZeroU32;

use everygraph_core::Memory;
use everygraph_kernels::edge_map::{Error, Source, one_segment};
use everygraph_kernels::operation::{
    Arg, Args, Bytes, Category, Column, ColumnSpec, Counts, DETERMINISTIC, Entry, Fact, FactSpec,
    FactType, Holder, Kernel, KernelInput, Literal, Needs, Output, Param, Pass, Range,
    Representation, ResultColumnType, Returns, Schema, Times, Unsupported, Usage, Work, kind,
};

use crate::leiden::{Coarsening, MAX_RESOLUTION, Mode, Objective, Options, leiden_weighted};
use crate::level::MAX_SWEEPS;
use crate::table;
use crate::weights::{EdgeWeights, power_of_two};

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
    Param::choice(
        "weight",
        &["pairs", "edges"],
        "pairs",
        "what a connected pair counts: 1, or its number of edges",
    )
    .key_unless(Literal::Choice("pairs")),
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
const WEIGHT: Arg<kind::Choice> = Arg::new(&PARAMS, "weight");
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
.needs(|args, directed| {
    let needs = Needs::OUT.with(Representation::Projection, Usage::Needs);
    match (edges(args), directed) {
        (false, _) => Ok(needs),
        (true, false) => Ok(needs.with(Representation::Events, Usage::Needs)),
        (true, true) => Err(Unsupported {
            reason: "the projection of a directed graph does not count the edges of a pair yet",
            instead: &[("weight", Literal::Choice("pairs"))],
            gives: "each pair weighs 1",
        }),
    }
});

fn edges(args: &Args) -> bool {
    args.get(WEIGHT) == "edges"
}

fn cpm(args: &Args) -> bool {
    args.get(OBJECTIVE) == "cpm"
}

/// Bytes a node at the peak of one level of `n` nodes, besides its quotient graphs
/// (`leiden::level`, each array 1 byte a value per byte of its type):
///
/// - local moving (`level::Moving`): a community, a tie draw and a volume (16), an
///   active flag (1), and in the deterministic mode a size (4);
/// - the schedule (4), and the deterministic mode's sub-round: its frontier (4) and its
///   moves, 96 bytes a node of the round (`level::local_move`), a round being at most
///   every node. The fast mode's frontier is reserved at 8 bytes a node and 24 per
///   1,024 nodes while it is cut (`level::take`), 9 a node here;
/// - refinement (`level::Refining`): a refined community and its mass (12), and in the
///   deterministic mode a proposal (8); beside the schedule and a frontier as it is cut
///   (9);
/// - the quotient graph's build (`aggregate`): the communities, at most one a node, and
///   their first members (16), the members and their starts (12), the strengths, the
///   positive entries and the starts of the rows (28 at most), and the next level's
///   starting communities (8); for the Constant Potts Model, the communities' masses
///   (8, 16 while they are summed);
/// - the last level: its communities and their table (`quality::tally`, 36).
fn node_state(deterministic: bool, cpm: bool) -> u64 {
    let moving = if deterministic { 21 } else { 17 };
    let local = 4 + moving + if deterministic { 100 } else { 9 };
    let refine = 4 + moving + if deterministic { 20 } else { 12 } + 9;
    let merge = moving + if cpm { 52 } else { 48 };
    local.max(refine).max(merge).max(40)
}

/// The sub-rounds' and the members' buckets (`par::scatter`): a count and a slice per
/// bucket of each block of 2^16 nodes, at most 1,024 buckets, and four words a block.
const SCATTER_BLOCK: u64 = 1024 * 24 + 64;

/// The counted work of a run (an upper bound of what it reserves, ADR 0032):
///
/// - the strengths of level 0 (8 bytes a node), its entries of positive weight with
///   weights (4) and its node counts for the Constant Potts Model (8), held to the end;
/// - each level's communities of the nodes below it (4 bytes a node a level, at most
///   [`Coarsening::USUAL`]'s levels but the last), and the communities of the previous
///   iteration (4);
/// - the quotient graph a coarse level reads and the one it builds, each at most the
///   level-0 entries (12 bytes an entry), with the strengths, the positive entries, the
///   starts and the starting communities of the first (24 bytes a node, 32 with the node
///   counts of the Constant Potts Model). The planner learns their real size only when
///   a level ends (`m4-04-ooc-leiden`);
/// - the peak of one level ([`node_state`]), at most the nodes of level 0; with the
///   buckets of [`SCATTER_BLOCK`] and the framework's partial values of 16 bytes a block,
///   at most 1.25 blocks per 64 nodes (`edge_map::blocks`), at most 1 byte a node more;
/// - a table per worker (`table::Tables`), as large as the most keys a row brings: a
///   list of level 0, or a row of a quotient graph, at most the nodes and the entries
///   (`m4-19-leiden-thread-budget` makes it independent of the workers);
/// - the number of edges of each entry, with weights.
///
/// Each iteration reads the lists of level 0 in local moving (one sweep at least,
/// [`MAX_SWEEPS`] at most), in refinement, and in the quotient graph's two passes or the
/// last level's split and table.
fn work(args: &Args, c: &Counts) -> Work {
    let (deterministic, cpm) = (args.get(REPEATABLE), cpm(args));
    let weighted = edges(args) && c.repeats;
    let iterations = u64::from(args.get(ITERATIONS));
    let levels = u64::from(Coarsening::USUAL.levels());
    let keys = u64::from(c.nodes).min(c.entries).max(c.max_degree.into());
    let scatter = u64::from(c.nodes).div_ceil(1 << 16) * SCATTER_BLOCK;
    let mut holders = vec![
        Holder::upper(
            "strengths",
            Bytes::nodes(8 + 4 * u64::from(weighted) + 8 * u64::from(cpm)),
        ),
        Holder::upper(
            "levels",
            Bytes::nodes(4 * (levels - 1) + 4 * u64::from(iterations > 1)),
        ),
        Holder::upper(
            "quotient graphs",
            Bytes::nodes(24 + 8 * u64::from(cpm))
                .and_entries(24)
                .and(24),
        ),
        Holder::upper(
            "level state",
            Bytes::nodes(node_state(deterministic, cpm) + 1).and(scatter),
        ),
        Holder::upper(
            "community tables",
            Bytes::ZERO.and_workers(table::bytes_for(keys)),
        ),
    ];
    if weighted {
        holders.push(Holder::exact(
            "pair weights",
            Bytes::ZERO.and_entries(8),
            &["pair weights"],
        ));
    }
    let per = if c.entries == 0 { 0 } else { iterations };
    Work::one(
        "find communities",
        holders,
        // A worker reads its lists and, building a quotient graph, its members' lists.
        2,
        vec![
            Pass::scan("strengths", Times::exactly(1)),
            Pass::mixed(
                "move nodes, refine and merge",
                Times::Between(4 * per, (u64::from(MAX_SWEEPS) + 3) * per),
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
        let found = leiden_weighted(
            lanes.out.source(),
            weights,
            memory,
            lanes.settings,
            &options,
        )?;
        let sweeps = found
            .stats
            .iter()
            .filter(|s| s.level == 0)
            .map(|s| u64::from(s.sweeps))
            .sum();
        let mut facts = vec![
            ("communities", Fact::Count(found.count.into())),
            ("modularity", Fact::Real(found.modularity)),
            ("iterations", Fact::Count(found.iterations.into())),
            ("levels", Fact::Count(found.levels.len() as u64)),
            ("sweeps", Fact::Count(sweeps)),
        ];
        if let Some(s) = found.weight_scale {
            facts.push(("weight_unit", Fact::Real(power_of_two(-s))));
        }
        Ok(Output::column("community", Column::U32(found.membership)).with_facts(facts))
    }
}
