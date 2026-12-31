// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `communities` operation (ADR 0032): Leiden, with direction ignored, and its counted
//! work.

use std::cell::Cell;
use std::sync::Arc;

use everygraph_core::{
    ByteSink, InsufficientBudget, Memory, MemoryError, MemoryKind, Reservation, par,
};
use everygraph_format::container::{Provenance, ResultKey, Writer};
use everygraph_kernels::edge_map::{Error, Source, one_segment};
use everygraph_kernels::operation::{
    Arg, Args, Bytes, Category, Column, ColumnSpec, Counting, Counts, DETERMINISTIC, Entry, Fact,
    FactSpec, FactType, First, Holder, Holds, Kernel, KernelInput, Needs, Output, Param, Pass,
    Range, Representation, ResultColumnType, Returns, Schema, Stage, Times, Usage, Work, kind,
};

use crate::hierarchy::HierarchyError;
use crate::leiden::{
    Communities as Partition, Found, Ledger, MAX_RESOLUTION, Mode, Objective, Options, Quality,
    leiden_with,
};
use crate::level::{MAX_SWEEPS, Weights, rounds_bytes};
use crate::levels::Levels;
use crate::room::Room;
use crate::weights::{EdgeWeights, power_of_two};
use crate::{aggregate, hierarchy, table};

static PARAMS: [Param; 7] = [
    Param::choice(
        "method",
        &["leiden"],
        "leiden",
        "how the communities are found",
    ),
    Param::real("resolution", 1.0, "larger gives more, smaller communities")
        .range(Range::Real(0.0, MAX_RESOLUTION)),
    Param::choice(
        "objective",
        &["modularity", "cpm"],
        "modularity",
        "what is maximized: modularity, or the Constant Potts Model",
    ),
    Param::choice(
        "quality",
        &Quality::NAMES,
        Quality::Normal.name(),
        "how good the communities are: low takes about half the time of normal and is a little \
         less good, high takes about three times as long and is a little better",
    ),
    Param::weight("a column of the edges, whose sum over a connected pair is its weight"),
    Param::flag(
        DETERMINISTIC,
        true,
        "the same communities at any thread count, for the same rows in the same order where \
         the identifiers are text; false is faster and changes from run to run",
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
const QUALITY: Arg<kind::Choice> = Arg::new(&PARAMS, "quality");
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

const COMMUNITY: ColumnSpec = ColumnSpec::new(
    "community",
    ResultColumnType::U32,
    "the number of the node's community, from 0 in the order of each community's smallest \
     node",
);
static GROUPS: [ColumnSpec; 2] = COMMUNITY.groups();

/// Communities, by Leiden. Direction is ignored: a directed graph's communities are
/// those of its projection.
pub static ENTRY: Entry = COMMUNITIES_OF;

/// The same calls, of a run whose communities are kept in the graph file with all their levels
/// ([`keep`]). Its kernel is that of the operation, for the result alone.
pub static KEPT: Entry = Entry {
    work: work_to_keep,
    ..COMMUNITIES_OF
};

const COMMUNITIES_OF: Entry = Entry {
    // The version of the communities a graph file keeps: one rule makes both.
    version: hierarchy::VERSION,
    ..Entry::new(
        "communities",
        Category::Community,
        "the community of each node, by Leiden, direction ignored",
        // The communities of a graph file are kept as its hierarchy
        // (`docs/spec/eg-communities.md`), not as a column.
        Returns::Fixed(
            Schema::nodes(&[COMMUNITY], First::Groups(&GROUPS))
                .facts(&FACTS)
                .unstored(),
        ),
        work,
        &Communities,
    )
    .params(&PARAMS)
    .checkpoint(|args| Counting {
        first: "the first quotient graph",
        then: Some(if quality(args) != Quality::Low {
            "the next quotient graphs"
        } else {
            "the second quotient graph"
        }),
    })
    .needs(|args, _| {
        let needs = Needs::OUT.with(Representation::Projection, Usage::Needs);
        Ok(args.get(WEIGHT).needs(needs))
    })
};

fn quality(args: &Args) -> Quality {
    let name = args.get(QUALITY);
    let found = Quality::ALL.into_iter().find(|q| q.name() == name);
    found.expect("a choice of `quality`")
}

fn cpm(args: &Args) -> bool {
    args.get(OBJECTIVE) == "cpm"
}

/// The holders that a run reserves whole before it works, each under its name, and works in
/// ([`Room`]).
const STRENGTHS: &str = "strengths";
const LEVEL_STATE: &str = "level state";
const TABLES: &str = "community tables";
/// The result, which the run reserves when it has it.
const COMMUNITIES: &str = "communities";
/// The holder that the run counts at its checkpoints.
const QUOTIENTS: &str = "quotient graphs";
const PAIR_WEIGHTS: &str = "pair weights";
/// The holder of what writes the communities of a run that are kept.
const STORING: &str = "communities being stored";

/// The lists of a frontier as it is cut and where they start, on a level of `nodes` nodes:
/// 32 bytes for each 1,024 of them.
fn lists(nodes: u64) -> u64 {
    32 * nodes.div_ceil(1024)
}

/// The pieces of a row too wide for a table, on a level of `entries` entries: 24 bytes a
/// piece, and at most three pieces per 2^13 entries, while their list doubles.
pub(crate) fn pieces(entries: u64) -> u64 {
    entries / 32 + 1024
}

/// The most that the ends of the arrays of a level take.
const ENDS: u64 = 128;

/// The most that each step of a level of `c` nodes and entries holds, besides its strengths, the
/// tables and the quotient graphs. They are arrays of a value per node or per community, of
/// which there are no more (`leiden::level`); by their bytes a node:
///
/// - refinement: of local moving a community, a tie draw and a volume (16), a refined
///   community, its mass and its cut (20). In the deterministic mode where each node decided to
///   go (4), and for the blocks and the nodes of a sub-round what [`rounds_bytes`] says. In the
///   fast mode the schedule (4) beside a frontier as it is cut (8), and then a frontier (4);
/// - the quotient graph's build: the communities of local moving and of refinement (8),
///   the members (4), and for each refined community where its members start, the entries
///   before it and its number of keys (20). The buckets that put the members in order
///   (`par::scatter`) have no term: they are given back before the last two of these arrays
///   are made;
/// - the last level: the communities of local moving, the connected parts of them and of the
///   graph, and what each part is worth (`level::split`, 44); then the communities and their
///   table (`quality::tally`, 40).
///
/// Local moving comes before them and always takes less than refinement: at most 33 bytes a node
/// where that takes 40 or more, and for each node of a sub-round 24 where that takes 40.
///
/// Where a row can be too wide for a table, each step but the last also has the shared sums (8)
/// and the [`pieces`] of the row, and the quotient graph's build has their places (8). So has
/// local moving the sums and the pieces. Besides, each has the [`lists`] of a frontier and the
/// [`ENDS`].
pub(crate) fn steps(deterministic: bool, c: &Counts) -> [Bytes; 3] {
    let nodes = u64::from(c.nodes);
    let (shared, pieces) = if table::wide(nodes, c.entries) > 0 {
        (8, pieces(c.entries))
    } else {
        (0, 0)
    };
    let each = lists(nodes) + ENDS;
    let refining = if deterministic {
        Bytes::nodes(40 + shared).and(rounds_bytes(nodes, c.entries) + pieces + each)
    } else {
        Bytes::nodes(48.max(40 + shared)).and(pieces + each)
    };
    [
        refining,
        Bytes::nodes(32 + 2 * shared).and(pieces + each),
        Bytes::nodes(44).and(each),
    ]
}

/// What a level of `c` nodes and entries holds at its peak: the most of its [`steps`].
fn level_state(deterministic: bool, c: &Counts) -> Bytes {
    let steps = steps(deterministic, c).into_iter();
    steps.max_by_key(|step| step.of(c)).expect("three steps")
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
/// - the most that a level holds ([`level_state`]), and beside it in a later iteration the
///   communities of the one before (4);
/// - the tables, one a worker and never fewer than 16 (`table::bytes_for`).
///
/// What it holds besides is the quotient graph that a level reads and the one that it
/// builds, each of at most the nodes and the entries of the one before. It counts the first
/// and the second of an iteration, each before it holds it, at its checkpoints: the first
/// bounds the second, and the two bound all that follow. A later iteration makes a first
/// quotient graph again, of any size up to the graph's, so the bound of the graph itself
/// stays until the last.
///
/// The weight of each entry is the engine's to reserve. The plan counts the entries of a
/// projection at their most, and so their weights.
///
/// Each iteration, and there is one at least, reads the lists of level 0 in local moving (one
/// sweep at least, [`MAX_SWEEPS`] at most), for the cuts of refinement (once, and once more
/// where the level takes back the communities that it began with), in refinement, and to build
/// the quotient graph (once or twice, and once more where a count that keeps rows is refused
/// beside them), or for the last level's split and table. A list too wide for a table is read
/// twice in a sweep and in refinement, and six times more to build the quotient graph.
fn work(args: &Args, c: &Counts) -> Work {
    let (deterministic, cpm) = (args.get(REPEATABLE), cpm(args));
    let iterations = u64::from(quality(args).iterations());
    let strengths = 8 + 4 * u64::from(c.weighted) + 8 * u64::from(cpm);
    let tables = table::bytes_for(c.nodes.into(), c.entries, c.workers);
    let narrow = narrow(c);
    let one = |nodes, entries| aggregate::bytes_for(nodes, entries, narrow, cpm);
    let mut state = level_state(deterministic, c);
    state.per_node += if iterations > 1 { 4 } else { 0 };
    let mut holders = vec![
        Holder::exact(STRENGTHS, Bytes::nodes(strengths), &[STRENGTHS]),
        Holder::exact(COMMUNITIES, Bytes::nodes(4), &["membership"]),
        Holder::exact(LEVEL_STATE, state, &[LEVEL_STATE]),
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
    let step = match quality(args) {
        Quality::Low | Quality::Normal => "find communities",
        Quality::High => "find communities, about 3 × the time of normal",
    };
    Work::one(
        step,
        holders,
        // A worker reads its lists and, building a quotient graph, its members' lists.
        2,
        vec![
            Pass::scan("strengths", Times::exactly(1)),
            Pass::mixed(
                "move nodes, refine and merge",
                Times::Between(4 * per.min(1), (sweeps + 6 + again * (sweeps + 7)) * per),
            ),
        ],
    )
    // A strength or a gain, and a count.
    .adding::<(u64, u64)>()
}

/// [`work`] of a run that keeps its levels, and then stores them: a stage of its own, which holds
/// the communities and the levels ([`Levels`]) that the run made, and what [`storing`] says. The
/// quotient graphs are made again for it, from the lists, so it reads these as a level of the run
/// does: once for the table of the finest communities, and once or twice for their graph.
fn work_to_keep(args: &Args, c: &Counts) -> Work {
    let mut work = work(args, c);
    let levels = Bytes::nodes(Levels::BYTES);
    let levels = Holder::exact(Levels::PURPOSE, levels, &[Levels::PURPOSE]);
    let run = &mut work.stages[0];
    run.holders.push(levels);
    let made = [COMMUNITIES, PAIR_WEIGHTS, Levels::PURPOSE];
    let mut holders: Vec<Holder> = run.holders.clone();
    holders.retain(|h| made.contains(&h.name));
    holders.push(Holder::upper(STORING, Bytes::fixed(storing(c, Some(c), c))));
    let again = 6 * u64::from(table::wide(c.nodes.into(), c.entries) > 0);
    let store = Stage {
        name: Some("store"),
        step: "store the communities",
        holders,
        passes: vec![
            Pass::scan("the finest communities", Times::exactly(1)),
            Pass::mixed("their quotient graph", Times::Between(1, 2 + again)),
        ],
        ..run.clone()
    };
    work.stages.push(store);
    work
}

/// The most that the storing of a level holds at once, in a run on a graph of these `counts`: of the
/// communities `q` of the nodes of `below`, a quotient graph of the run, or `None` for the nodes of
/// the graph itself. No level above holds more, since its graphs have no more nodes and entries.
///
/// The numbering of the communities (12 bytes each) and their table (20) are held to the end of the
/// level, and the quotient graph. Beside them, it holds in turn:
///
/// - the graph below and what builds the quotient graph, with the map of the level (the step of
///   [`steps`] that has these arrays and one map more, and the tables). The table is made before
///   this, and the strengths of the quotient graph after it, and both take less;
/// - the map of the level (4 bytes a node), the map and the numbering of the next one (16 bytes a
///   community), and what writes the graph ([`hierarchy::writing_bytes`]).
///
/// It is a bound, not the need. The counts say how many entries there are and not how long a row is,
/// so where one can be too wide for a table it has the 16 bytes a node of [`steps`] for such rows,
/// also on a graph without them.
fn storing(counts: &Counts, below: Option<&Counts>, q: &Counts) -> u64 {
    let [building, writing] = storing_steps(counts, below, q);
    building.max(writing)
}

/// What the two steps of [`storing`] hold: the quotient graph is built, and then written.
fn storing_steps(counts: &Counts, below: Option<&Counts>, q: &Counts) -> [u64; 2] {
    let narrow = narrow(counts);
    let graph = |c: &Counts| aggregate::arrays_for(c.nodes.into(), c.entries, narrow);
    let of = below.unwrap_or(counts);
    let [_, building, _] = steps(true, of);
    let building = below.map_or(0, graph) + building.of(of) - Bytes::nodes(4).of(of)
        + table::bytes_for(of.nodes.into(), of.entries, counts.workers);
    // The weights of a graph that has none add up to its entries, and others to less than 2^62.
    let total = if counts.weighted {
        1 << 62
    } else {
        counts.entries
    };
    let writing = Bytes::nodes(4).of(of)
        + Bytes::nodes(16).of(q)
        + hierarchy::writing_bytes(q.nodes, q.entries, total);
    [building, writing].map(|step| graph(q) + Bytes::nodes(32).of(q) + step)
}

/// The communities of a run that were kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kept {
    /// How many there are.
    pub count: u32,
    /// Their modularity.
    pub modularity: f64,
}

/// The options of the run that a call of [`KEPT`] with `args` makes.
#[must_use]
pub fn options(args: &Args) -> Options {
    Options {
        mode: if args.get(REPEATABLE) {
            Mode::Deterministic
        } else {
            Mode::Fast
        },
        quality: quality(args),
        objective: if cpm(args) {
            Objective::Cpm
        } else {
            Objective::Modularity
        },
        resolution: args.get(RESOLUTION),
        seed: args.get(SEED).cast_unsigned(),
        ..Options::default()
    }
}

/// Finds the communities of a call of [`KEPT`] with `args` on `lanes`, within `memory`, and stores
/// them with all their levels as the result of `key` in `writer`, with the record that `about` gives
/// once they are found, as [`hierarchy::store_weighted`]. Nothing is stored until the writer commits.
///
/// # Errors
///
/// Those of the run and of [`hierarchy::store_weighted`].
pub fn keep<S: Source, K: ByteSink>(
    args: &Args,
    lanes: &KernelInput<'_, '_, '_, S>,
    memory: &Memory,
    (writer, key, about): (&mut Writer<K>, &ResultKey, &dyn Fn() -> Provenance),
) -> Result<Kept, HierarchyError> {
    let (found, room) = leiden_in(args, lanes, memory, work_to_keep)?;
    let graph = (lanes.out.source(), weights(lanes)?);
    let room = Memory::from(Arc::new(Room::new(memory, Vec::new(), STORING, room)));
    let memory = (&room, memory);
    hierarchy::store_in(writer, key, &about(), graph, memory, lanes.settings, &found)?;
    Ok(Kept {
        count: found.count,
        modularity: found.modularity,
    })
}

/// What the pairs of `lanes` weigh.
pub(crate) fn weights<'a, S: Source>(
    lanes: &KernelInput<'a, '_, '_, S>,
) -> Result<EdgeWeights<'a>, Error> {
    Ok(match lanes.weights[0] {
        Some(w) => EdgeWeights::Pairs(one_segment(w)?),
        None => EdgeWeights::Unit,
    })
}

struct Communities;

impl Kernel for Communities {
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let (found, _) = leiden_in(args, lanes, memory, work)?;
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

/// Leiden in the memory that `declared` says ([`work`] or [`work_to_keep`]): what it certainly
/// holds, reserved first; and the quotient graphs, at most as the plan bounds them, and once some
/// are counted, as its checkpoints say. Also gives the most that the storing of its levels may
/// hold, which is counted at the same checkpoints: none where it keeps no level.
fn leiden_in<S: Source>(
    args: &Args,
    lanes: &KernelInput<'_, '_, '_, S>,
    memory: &Memory,
    declared: fn(&Args, &Counts) -> Work,
) -> Result<(Partition, u64), Error> {
    let (options, weights) = (options(args), weights(lanes)?);
    let source = lanes.out.source();
    let counts = Counts {
        nodes: source.nodes(),
        entries: source.entries(),
        // Not in the formula.
        max_degree: 0,
        directed: lanes.directed,
        in_lists: false,
        weighted: lanes.weights[0].is_some(),
        repeats: false,
        workers: par::sum_over_threads(|| Some(1)).unwrap_or(1),
    };
    let work = declared(args, &counts);
    let run = &work.stages[0];
    let of = |name| {
        let mut holders = run.holders.iter();
        holders
            .find(|h| h.name == name)
            .expect("a holder of `work`")
    };
    let held: Vec<Reservation> = [STRENGTHS, LEVEL_STATE, TABLES]
        .into_iter()
        .map(|name| memory.reserve(name, MemoryKind::Anonymous, of(name).least(&counts)))
        .collect::<Result<_, _>>()?;
    // A page backend rounds the arrays, which the plan counts beside the holders.
    let pages = memory.pages().rounding();
    let rounded = |stage: &Stage| {
        let arrays = stage.holders.iter().map(|h| h.blocks(&counts, pages.from));
        pages.most(arrays.sum())
    };
    let bound = |h: &Holder| h.most(&counts).expect("an upper bound");
    let most = bound(of(QUOTIENTS));
    // The stage that stores the levels, and the most that it takes for them.
    let store = work.stages.get(1);
    let to_store = store.and_then(|s| s.holders.iter().find(|h| h.name == STORING));
    let to_store = to_store.map(bound);
    let room = Room::new(memory, held, QUOTIENTS, most + rounded(run));
    let room = Arc::new(room);
    let iterations = options.quality.iterations();
    let state = |c: &Counts| level_state(args.get(REPEATABLE), c).of(c);
    let graph = |c: &Counts| {
        let (nodes, narrow) = (c.nodes.into(), narrow(&counts));
        aggregate::bytes_for(nodes, c.entries, narrow, cpm(args))
    };
    // While the first is built, level 0 holds its state. From then on the graph that a level
    // reads and the one that it builds are held beside the state of a level of the first's
    // size, which that state has room for. The communities of the iteration before have a value
    // for each node of level 0 on every level, so they are in neither state.
    let both = |first: &Counts, second: u64| {
        (state(first) + graph(first) + second).saturating_sub(state(&counts))
    };
    let first = Cell::new(counts);
    let (so_far, open) = (Cell::new(0), Cell::new(true));
    // The most that the storing holds of the levels of the iteration counted last.
    let (store_now, store_room) = (Cell::new(0), Cell::new(0));
    let say = |quotients: Holds, storing: Holds| {
        let said = [(QUOTIENTS, quotients), (STORING, storing)];
        let said = &said[..1 + usize::from(to_store.is_some())];
        open.set(lanes.checkpoint.reached(said)?);
        let held = |holds: Holds| if open.get() { holds.least } else { holds.most };
        room.limit(held(quotients) + rounded(run));
        store_room.set(held(storing));
        Ok::<(), InsufficientBudget>(())
    };
    let counted = |iteration: u32, level: u32, found: Found| {
        if !open.get() {
            return Ok(());
        }
        let (made, nodes, entries) = match found {
            Found::Next(nodes, entries) => (true, nodes, entries),
            Found::Last(nodes, entries) => (false, nodes, entries),
        };
        let q = Counts {
            nodes: u32::try_from(nodes).expect("no more than the graph's"),
            entries,
            ..counts
        };
        let bytes = if made { graph(&q) } else { 0 };
        let (quotients, storing) = if level == 0 {
            first.set(q);
            let store = storing(&counts, None, &q);
            // The next graph has no more nodes and entries.
            let next = if made {
                storing(&counts, Some(&q), &q)
            } else {
                0
            };
            (
                (bytes, if made { both(&q, bytes) } else { 0 }),
                (store, store.max(next)),
            )
        } else {
            let first = first.get();
            let two = both(&first, bytes);
            let store = storing(&counts, None, &first).max(storing(&counts, Some(&first), &q));
            ((two, two), (store, store))
        };
        so_far.set(quotients.0.max(so_far.get()));
        let holds = |(least, most)| Holds { least, most };
        store_now.set(storing.1);
        // Another iteration makes a first graph again, of any size, and other levels.
        let (quotients, storing) = if iteration + 1 < iterations {
            (most, (0, to_store.unwrap_or(0)))
        } else {
            (quotients.1.max(so_far.get()), storing)
        };
        say(holds((so_far.get(), quotients)), holds(storing)).map_err(MemoryError::from)?;
        Ok(())
    };
    let made = [Some(COMMUNITIES), to_store.map(|_| Levels::PURPOSE)];
    let made: u64 = made
        .into_iter()
        .flatten()
        .map(|name| of(name).least(&counts))
        .sum();
    let ledger = Ledger {
        memory: &Memory::from(Arc::clone(&room)),
        outer: memory,
        keep: memory.available() >= most + made,
        counted: &counted,
        levels: to_store.is_some(),
    };
    let found = leiden_with(source, weights, &ledger, lanes.settings, &options)?;
    // An iteration that no other can better ends the run, before the count of the last.
    if to_store.is_some() && open.get() {
        let quotients = Holds::exactly(so_far.get());
        say(quotients, Holds::exactly(store_now.get())).map_err(MemoryError::from)?;
    }
    Ok((found, store_room.get() + store.map_or(0, rounded)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering::Relaxed;

    use everygraph_core::{Budget, MemoryAccountant, MemorySource, widen};
    use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    use everygraph_kernels::operation::Call;

    use super::*;
    use crate::hierarchy::write::{StoreInput, store_with, window_of};
    use crate::leiden;
    use crate::recorded::{cliques, hubs};
    use crate::weights::scaled;

    /// A run of the entry builds the rows of a quotient graph once where its budget holds
    /// them twice, and twice where it does not. Before its checkpoint that is the whole
    /// bound of its plan, to the byte; from there on what it counted. Kills an entry that
    /// never lets the first quotient graph keep its rows, and one that always does.
    #[test]
    fn one_pass_builds_a_quotient_graph_whose_rows_fit_twice() {
        let sizes: Vec<u32> = (0..600).map(|b| 3 + b % 23).collect();
        for (offsets, targets) in [cliques(&sizes, 2, 9), cliques(&[700, 90, 80], 2, 5)] {
            let csr = Raw::new(&offsets, &targets).unwrap();
            let free = Memory::unlimited();
            let of = |c: &Call| c.weight().is_none() && !cpm(c.args());
            for call in ENTRY.variants(0).into_iter().filter(of) {
                let counts = Counts {
                    nodes: csr.nodes(),
                    entries: csr.entries(),
                    max_degree: 0,
                    directed: false,
                    in_lists: false,
                    weighted: false,
                    repeats: false,
                    workers: 1,
                };
                for declared in [work, work_to_keep] {
                    let run = |limit| {
                        let budget = Arc::new(Budget::new(limit));
                        let memory = Memory::from(budget);
                        // As `counts` says, whatever the cores of the host.
                        let found = par::with_threads(NonZeroUsize::MIN, || {
                            EdgeMap::with(&csr, &free, Settings::default(), |plan| {
                                let lanes = KernelInput::out(&plan, false);
                                leiden_in(call.args(), &lanes, &memory, declared)
                            })
                        });
                        found.unwrap().unwrap().0.stats[0].passes
                    };
                    let run_of = declared(call.args(), &counts).stages.swap_remove(0);
                    let most = run_of
                        .holders
                        .iter()
                        .map(|h| h.most(&counts).unwrap())
                        .sum();
                    // On the one worker of the plan: each other one takes a table of its own.
                    let passes =
                        par::with_threads(NonZeroUsize::MIN, || (run(most), run(most - 1)));
                    assert_eq!(passes.unwrap(), (1, 2));
                }
            }
        }
    }

    /// A budget that also says the most that was held while a window of a quotient graph was, and
    /// while none was.
    #[derive(Debug)]
    struct Steps {
        budget: Budget,
        most: Mutex<[u64; 2]>,
        window: AtomicBool,
    }

    const WINDOW: &str = "quotient window";

    impl MemoryAccountant for Steps {
        fn try_reserve(
            &self,
            purpose: &'static str,
            kind: MemoryKind,
            bytes: u64,
        ) -> Result<(), InsufficientBudget> {
            self.budget.try_reserve(purpose, kind, bytes)?;
            let writing = self.window.fetch_or(purpose == WINDOW, Relaxed) || purpose == WINDOW;
            let most = &mut self.most.lock().unwrap()[usize::from(writing)];
            *most = self.budget.used().max(*most);
            Ok(())
        }

        fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
            self.window.fetch_and(purpose != WINDOW, Relaxed);
            self.budget.release(purpose, kind, bytes);
        }

        fn available(&self) -> u64 {
            self.budget.available()
        }
    }

    /// Two levels are stored in the room that [`storing`] says, and each of its steps holds nearly
    /// what [`storing_steps`] says of it: the first graph is written beside the map and the numbering
    /// of the next level, and the second is built beside the first. On a graph of pairs, whose
    /// building has room for wide rows that it has not, and on one with many nodes and one pair. The
    /// buffers of the readers are not in that room. Kills a term that is missing or smaller, and one
    /// of bytes that nothing holds.
    #[test]
    fn each_step_of_the_storing_holds_what_its_plan_says() {
        const NODES: u32 = 1 << 19;
        let free = Memory::unlimited();
        let alone: Vec<u32> = (0..NODES).collect();
        let pairs = (0..NODES / 2).map(|_| 2).collect();
        let one_pair = (1..NODES).map(|v| if v == 1 { 2 } else { 1 }).collect();
        for (sizes, least) in [(pairs, [80, 98]), (one_pair, [98, 98])] {
            let sizes: Vec<u32> = sizes;
            let (offsets, targets) = cliques(&sizes, 0, 5);
            let csr = Raw::new(&offsets, &targets).unwrap();
            let weights: Vec<f64> = targets.iter().map(|_| 1.99).collect();
            let mut levels = Levels::new(NODES, &free).unwrap();
            levels.push(&alone).unwrap();
            levels.push(&alone).unwrap();
            let counts = Counts {
                nodes: NODES,
                entries: csr.entries(),
                max_degree: 0,
                directed: false,
                in_lists: false,
                weighted: true,
                repeats: false,
                workers: 1,
            };
            // The second quotient graph has the nodes and the entries of the first.
            let [first, second] = [None, Some(&counts)].map(|b| storing_steps(&counts, b, &counts));
            let room = Arc::new(Steps {
                budget: Budget::new(second[0].max(first[1])),
                most: Mutex::default(),
                window: AtomicBool::new(false),
            });
            let readers = Arc::new(Budget::unlimited());
            let mut writer = Writer::create(MemorySource::new(Vec::new())).unwrap();
            let graph = writer.graph_identity().unwrap();
            let key = hierarchy::key(graph, &Options::default()).unwrap();
            let run = StoreInput {
                source: &csr,
                w: scaled(&csr, EdgeWeights::Pairs(&weights)).unwrap().w,
                memory: &Memory::from(Arc::clone(&room)),
                outer: &Memory::from(Arc::clone(&readers)),
                settings: Settings::default(),
                window: window_of,
            };
            let about = Provenance::default();
            let store = || store_with(&mut writer, &key, &about, &run, &levels);
            par::with_threads(NonZeroUsize::MIN, store)
                .unwrap()
                .unwrap();
            let read = |of: &Budget| {
                let purposes = of.report().purposes;
                purposes.iter().any(|p| p.purpose.starts_with("edge-map"))
            };
            assert_eq!((read(&room.budget), read(&readers)), (false, true));
            let held = *room.most.lock().unwrap();
            for (step, says) in [second[0], first[1]].into_iter().enumerate() {
                let part = held[step] * 100;
                assert!(
                    held[step] <= says && part >= says * least[step],
                    "{} entries, step {step}: {} of {says}",
                    csr.entries(),
                    held[step]
                );
            }
        }
    }

    /// The pieces of a row of as many as its entries can have, a short list beside each of
    /// one entry more than a piece, fit in their term. Kills a term that was not made
    /// larger when the pieces were made smaller.
    #[test]
    fn the_pieces_of_a_row_fit_in_their_term() {
        let (piece, pairs) = (1 << 13, 200);
        let long = |v: u32| v < 2 * pairs && v % 2 == 1;
        let list = |v: u32| if long(v) { 0..piece + 1 } else { 0..1 };
        let targets: Vec<u32> = (0..=piece).flat_map(list).collect();
        let mut offsets: Vec<u64> = (0..1).collect();
        offsets.extend((0..=piece).scan(0, |at, v| {
            *at += widen(list(v).len());
            Some(*at)
        }));
        let csr = Raw::new(&offsets, &targets).unwrap();
        let map: Vec<u32> = (0..=piece).map(|_| 0).collect();
        let budget = Arc::new(Budget::unlimited());
        let memory = Memory::from(Arc::clone(&budget));
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let d = aggregate::DenseRef {
                map: &map,
                count: 1,
            };
            aggregate::quotient(&plan, &memory, Weights::Unit, d).map(|_| ())
        })
        .unwrap();
        let purposes = budget.report().purposes;
        let held = purposes.iter().find(|p| p.purpose == "wide row pieces");
        let (held, room) = (held.unwrap().peak, pieces(widen(targets.len())));
        assert!(widen(3 * 24) * u64::from(pairs) <= held && held <= room);
    }

    /// Each small term of the level state holds the buffer that it is for: a run that
    /// takes more of one takes it from the room of the others, so the memory of whole runs
    /// does not show a term that is missing.
    #[test]
    fn the_small_terms_of_the_level_state_hold_their_buffers() {
        for (offsets, targets) in [hubs(3, 36_000), cliques(&[700, 90, 80], 2, 5)] {
            let csr = Raw::new(&offsets, &targets).unwrap();
            let nodes = u64::from(csr.nodes());
            let run = |mode| {
                let budget = Arc::new(Budget::unlimited());
                let memory = Memory::from(Arc::clone(&budget));
                let options = Options {
                    mode,
                    ..Options::default()
                };
                leiden(&csr, &memory, Settings::default(), &options).unwrap();
                let purposes = budget.report().purposes;
                move |purpose| {
                    let mut of = purposes.iter().filter(|p| p.purpose == purpose);
                    of.next().expect("a buffer of the run").peak
                }
            };
            let held = run(Mode::Deterministic);
            assert!(held("wide row pieces") <= pieces(widen(targets.len())));
            // The fast mode takes every node at once: in its lists, and then in one.
            assert!(run(Mode::Fast)("frontier") <= 8 * nodes + lists(nodes) + ENDS);
        }
    }
}
