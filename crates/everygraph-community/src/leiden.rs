// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Leiden (Traag, Waltman and van Eck 2019) with the choices of ADR 0014 and 0015: the
//! driver over levels and iterations, and its options and result.
//!
//! One iteration: on each level, local moving, then refinement inside the communities
//! found, then aggregation of the refined communities into the next level, whose nodes
//! start in the community they were refined from. A level ends the iteration when
//! refinement merged none of its nodes, or when it left more than 80% of its nodes alone
//! (nodes without a neighbour other than themselves are left out of that count). A level
//! where no node moved does not end it: its communities can still hold several refined
//! ones, which move as wholes on the next level. The last level's communities are split into
//! their connected components, so no community of the result is disconnected; with weights,
//! connected through entries of positive weight.
//!
//! **An iteration ends.** Take the nodes of a level that have a neighbour other than
//! themselves. A level that another one follows leaves at most 80% of them, and those of the
//! next level are among what it leaves. So of `m` such nodes at level 0 fewer than one is left
//! after `log(m) / log(1.25)` levels, and a level without one is the last: at most 101 levels
//! for the 2^32 nodes that a graph can have, all with at most `5m` of these nodes together,
//! and each level visits its entries a bounded number of times ([`MAX_SWEEPS`]).
//!
//! A further iteration starts again from level 0, in the communities of the previous result.
//! **There is none where no two communities can merge:** a node joins only a community that it
//! has an entry of positive weight to. Once no such entry leaves a community, a later iteration
//! could only take one apart, which the levels that built it did not do. The run ends there,
//! with the levels that it has.
//!
//! **No level ends below its start,** so no iteration does, and no run ends below single nodes.
//! What the communities of a level are worth is exact ([`Worth`]): where they are worth less than
//! those that the level began with, it takes those back. Nor does an iteration cut a connected
//! part of the graph for nothing: where its communities are worth no more than that part as one,
//! it is one community.
//!
//! [`MAX_SWEEPS`]: crate::level::MAX_SWEEPS

use std::sync::atomic::AtomicU32;
#[cfg(feature = "arms")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, NodeCells, Settings, Source};

use crate::aggregate::{Dense, Quotient, dense, quotient_with};
use crate::array::{GRAIN, Whole, array};
use crate::level::{
    Ctx, LevelGraph, Moving, Ranks, Refining, Schedule, Strengths, Weights, local_move, refine,
    split, strengths,
};
use crate::levels::Levels;
use crate::quality::{CommunityTable, Worth, tally};
use crate::table::Tables;
use crate::weights::{EdgeWeights, Scaled, power_of_two, scaled};

/// The largest resolution: see `check`.
pub(crate) const MAX_RESOLUTION: f64 = 8191.0;
/// Local moving stops when a sweep gains at most this share of what the first one of its level
/// gained.
const STOP: f64 = 0.1;

/// The share of its nodes, as `.0 / .1`, that refinement may leave as communities on a level
/// that another one follows (nodes without a neighbour other than themselves are left out of
/// both counts).
const KEPT: (u64, u64) = (4, 5);

/// Whether the result must not depend on the schedule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The same result for the same input and seed, at any thread count, chunking and
    /// source (ADR 0014). The default.
    #[default]
    Deterministic,
    /// Moves applied as they are found, by every thread at once, except the heavy nodes,
    /// which one thread visits after each sweep: faster, and its result changes
    /// from run to run. Opt-in, and labelled in the output.
    Fast,
}

/// How good the communities are, for how much work: the most iterations of a run (ADR 0015). A
/// run whose communities no edge leaves ends before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// One iteration: sooner, with communities a little less good.
    Low,
    /// Three. The default.
    #[default]
    Normal,
    /// Ten: whatever raises it, for about three times the work of `Normal`.
    High,
}

impl Quality {
    /// Each one.
    pub(crate) const ALL: [Self; 3] = [Self::Low, Self::Normal, Self::High];
    /// The name of each.
    pub(crate) const NAMES: [&'static str; Self::ALL.len()] = {
        let mut names = [""; Self::ALL.len()];
        let mut i = 0;
        while i < names.len() {
            names[i] = Self::ALL[i].name();
            i += 1;
        }
        names
    };

    /// The name that a person types, and that a result's key has.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }

    /// The most iterations. The key of a kept result has the word and not this number, so who
    /// changes one raises the versions of the hierarchy and of the map.
    pub(crate) const fn iterations(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Normal => 3,
            Self::High => 10,
        }
    }
}

/// What Leiden maximizes (`docs/spec/graph-semantics.md` § 5.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Objective {
    /// Modularity at resolution `γ` (Newman and Girvan 2004; Reichardt and Bornholdt
    /// 2006); with `use_direction`, the directed modularity of Leicht and Newman (2008).
    #[default]
    Modularity,
    /// The Constant Potts Model `Σ_c [L(c) − γ·n_c·(n_c − 1)/2]` (Traag, Van Dooren and
    /// Nesterov 2011): free of the resolution limit, with `γ` in the units of the
    /// weights. `leidenalg`'s `CPMVertexPartition` reports twice this, less `2γn` on a
    /// graph with a loop: the same best partition (`tests/references.py`).
    Cpm,
}

impl Objective {
    /// Its name in a result's key.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Modularity => "modularity",
            Self::Cpm => "cpm",
        }
    }
}

/// What a benchmark asks of a run and no interface exposes: only the `arms` feature lets a
/// caller set it (#1134).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Arms {
    /// Stop after the refinement of level 0 and return its communities: all that a run
    /// reads of its graph but the first quotient graph's lists.
    pub refined: bool,
}

/// The steps that the runs of this process began: each sweep of local moving, each
/// refinement, and what follows it on its level. A benchmark reads it at each read of the
/// graph, to say what each step read.
#[cfg(feature = "arms")]
pub static STEPS: AtomicUsize = AtomicUsize::new(0);

/// A step of a run begins ([`STEPS`]).
pub(crate) fn step() {
    #[cfg(feature = "arms")]
    STEPS.fetch_add(1, Relaxed);
}

/// What [`leiden`] does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Deterministic (the default) or fast.
    pub mode: Mode,
    /// How good the communities are, for how much work.
    pub quality: Quality,
    /// Modularity by default.
    pub objective: Objective,
    /// The resolution `γ` of the objective; 1 by default.
    pub resolution: f64,
    /// Directed modularity on [`EdgeWeights::Directed`]; off by default, when direction
    /// is ignored and each pair weighs the sum of its two arcs.
    pub use_direction: bool,
    /// Seeds the visiting order, the sub-rounds and the ties.
    pub seed: u64,
    /// What only a benchmark asks for.
    #[cfg(feature = "arms")]
    pub arms: Arms,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Deterministic,
            quality: Quality::Normal,
            objective: Objective::Modularity,
            resolution: 1.0,
            use_direction: false,
            seed: 0,
            #[cfg(feature = "arms")]
            arms: Arms::default(),
        }
    }
}

impl Options {
    /// The arms of the run.
    #[cfg(feature = "arms")]
    pub(crate) fn arms(&self) -> Arms {
        self.arms
    }

    /// The arms of the run: the defaults without the `arms` feature.
    #[cfg(not(feature = "arms"))]
    pub(crate) fn arms(&self) -> Arms {
        Arms::default()
    }
}

/// What one level of one iteration did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LevelStats {
    /// The iteration, from 0.
    pub iteration: u32,
    /// The level, from 0.
    pub level: u32,
    /// Its nodes and entries.
    pub nodes: u32,
    /// Its entries.
    pub entries: u64,
    /// Sweeps of local moving.
    pub sweeps: u32,
    /// Moves of local moving.
    pub moves: u64,
    /// Sub-rounds run by all threads and on the calling thread (deterministic mode).
    pub parallel_rounds: u64,
    /// See `parallel_rounds`.
    pub serial_rounds: u64,
    /// Communities after refinement, or after the split on the last level.
    pub communities: u32,
    /// Heavy nodes visited one at a time after each sweep (fast mode).
    pub heavy: u32,
    /// 1 where the budget held the rows of the next level's graph twice, so that they were
    /// kept from their count; 2 where they were built again after it; 0 on the last level.
    pub passes: u32,
}

/// The result of [`leiden`]. Only this crate makes one, so its arrays are one segment
/// each, as [`hierarchy::store`](crate::hierarchy::store) indexes them.
#[derive(Debug)]
#[non_exhaustive]
pub struct Communities {
    /// The community of each node, numbered from 0 in the order of each community's
    /// smallest node.
    pub membership: NodeArray<u32>,
    /// The number of communities.
    pub count: u32,
    /// The modularity of `membership`: at the run's resolution for modularity (directed
    /// with `use_direction`), at resolution 1 for the Constant Potts Model.
    pub modularity: f64,
    /// The value of the run's objective at its resolution: the modularity, or the
    /// Constant Potts Model in the units of the weights.
    pub quality: f64,
    /// The scale `s` of the weights: each was rounded to a multiple of `2^-s`
    /// ([`EdgeWeights`]). `None` on an unweighted graph.
    pub weight_scale: Option<i32>,
    /// The entries whose weight is above 0 and was rounded to 0, so counted as no edge.
    pub rounded_to_zero: u64,
    /// The levels of the last iteration: the first groups the nodes into the nodes of
    /// level 1 (refined communities), and so on; the last gives the communities, and
    /// `membership` is their composition. One, each node alone, on a graph without an
    /// edge or whose weights are all 0.
    pub levels: Levels,
    /// The mode that produced it.
    pub mode: Mode,
    /// Iterations run.
    pub iterations: u32,
    /// One entry per level run, in order.
    pub stats: Vec<LevelStats>,
}

/// What a level hands to the driver.
struct Level {
    /// Its nodes' places one level up; `None` if the level merged nothing and so ends
    /// the iteration where the level below ended.
    map: Option<NodeArray<u32>>,
    /// The next level, its strengths and its nodes' starting communities, unless this
    /// was the last.
    next: Option<(Quotient, Strengths, NodeArray<u32>)>,
    /// The modularity and the quality of the communities of the last level, and whether no
    /// entry of positive weight leaves one.
    score: (f64, f64),
    closed: bool,
    /// What its communities are worth: those that the next level or iteration starts with.
    worth: Worth,
    stats: LevelStats,
}

/// The modularity and the quality of `table` (see [`Communities`]).
fn score(table: &CommunityTable, options: &Options) -> (f64, f64) {
    let quality = table.objective(options);
    match options.objective {
        Objective::Modularity => (quality, quality),
        Objective::Cpm => (table.modularity(1.0), quality),
    }
}

/// What a level counted of the graph that follows it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Found {
    /// The nodes and the entries of the quotient graph that it makes.
    Next(u64, u64),
    /// It is the last one and makes none: its communities, and the most entries of the quotient
    /// graph of them that a stored hierarchy has.
    Last(u64, u64),
}

/// Where a run takes its memory, and what it says of it.
pub(crate) struct Ledger<'a> {
    /// What it works in.
    pub(crate) memory: &'a Memory,
    /// What its result and its drivers' buffers are taken from.
    pub(crate) outer: &'a Memory,
    /// Whether it may hold rows of its first quotient graph before it calls `counted`.
    pub(crate) keep: bool,
    /// Called with an iteration, its level 0 or 1, and what the level counted, before a byte
    /// of a quotient graph is reserved.
    pub(crate) counted: &'a dyn Fn(u32, u32, Found) -> Result<(), Error>,
    /// Whether the result holds the levels.
    pub(crate) levels: bool,
}

impl<'a> Ledger<'a> {
    /// Everything from `memory`, the levels kept.
    pub(crate) fn of(memory: &'a Memory) -> Self {
        Self {
            memory,
            outer: memory,
            keep: true,
            counted: &|_, _, _| Ok(()),
            levels: true,
        }
    }
}

/// One level: local moving, refinement, and either the aggregation into the next level
/// or the end of the iteration.
///
/// `ledger` is that of the run on the first two levels of an iteration, whose quotient
/// graphs are the largest that it holds.
fn level<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    tables: &Tables,
    (w, k): (Weights<'_>, &Strengths),
    bound: Option<(&[u32], Worth)>,
    ctx: &Ctx<'_>,
    ledger: Option<&Ledger<'_>>,
) -> Result<Level, Error> {
    let n = plan.nodes();
    // Past its first count, what a run may hold bounds the rows that it keeps.
    let keep = ledger.is_none_or(|run| run.keep || (ctx.iteration, ctx.level) != (0, 0));
    let counted = |found| match ledger {
        Some(run) => (run.counted)(ctx.iteration, ctx.level, found),
        None => Ok(()),
    };
    let mut stats = LevelStats {
        iteration: ctx.iteration,
        level: ctx.level,
        nodes: n,
        entries: plan.source().entries(),
        ..LevelStats::default()
    };
    let g = LevelGraph::new(plan, w, k);
    let (st, refining, schedule) = communities(g, memory, tables, k, bound, ctx, &mut stats)?;
    let worth = refining.worth;
    let rcomm = refine(g, memory, &st, refining, schedule, tables, ctx)?;
    step();
    let comm = st.into_communities();
    let d = dense(plan, memory, |v| rcomm.load(v, Relaxed).get())?;
    drop(rcomm);
    stats.communities = d.count;
    let refined = ctx.options.arms().refined;
    if refined || !goes_on(n, d.count, k.alone) {
        let d = if refined {
            drop(comm);
            d
        } else {
            drop(d);
            let parts = split(g, memory, &comm, ctx.unit())?;
            drop(comm);
            dense(plan, memory, |v| parts.load(v, Relaxed).get())?
        };
        let count = u64::from(d.count);
        counted(Found::Last(count, stats.entries.min(count * count)))?;
        return last(g, memory, k, d, ctx, stats);
    }
    let next = |nodes, entries| counted(Found::Next(nodes, entries));
    let (q, kq) = quotient_with(plan, memory, w, d.parts(), tables, keep, &next)?;
    stats.passes = q.passes;
    let kq = k.above(plan, memory, d.map.whole(), d.count, kq)?;
    let bound = next_bound(plan, memory, &comm, &d)?;
    Ok(Level {
        map: Some(d.map),
        next: Some((q, kq, bound)),
        score: (0.0, 0.0),
        worth,
        closed: false,
        stats,
    })
}

/// Whether another level follows one of `n` nodes that refinement left as `count` communities,
/// `alone` of them nodes without a neighbour. The nodes of the next level are these communities,
/// so each level that goes on is followed by a smaller one, and the iteration ends.
fn goes_on(n: u32, count: u32, alone: u32) -> bool {
    let (kept, of) = KEPT;
    count < n && u64::from(count - alone) * of <= u64::from(n - alone) * kept
}

/// The communities of a level by local moving, from those of `bound`, the state of refinement
/// over them, and its schedule.
///
/// Moves that were decided at once can lose together: then the level has the communities that it
/// began with. So no level, and no iteration, ends below its start.
fn communities<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    tables: &Tables,
    k: &Strengths,
    bound: Option<(&[u32], Worth)>,
    ctx: &Ctx<'_>,
    stats: &mut LevelStats,
) -> Result<(Moving<'g>, Refining<'g>, Schedule), Error> {
    let ranks = Ranks::new(k.of.whole());
    let schedule = Schedule::moving(g, &ranks, memory, ctx)?;
    let start = || Moving::new(g.plan, memory, k, &ranks, bound.map(|b| b.0), ctx);
    let mut st = start()?;
    let moved = local_move(g, memory, &st, &schedule, tables, ctx, STOP)?;
    (stats.sweeps, stats.moves) = (moved.sweeps, moved.moves);
    (stats.parallel_rounds, stats.serial_rounds) = (moved.parallel_rounds, moved.serial_rounds);
    stats.heavy = moved.heavy;
    st.end(memory)?;
    let schedule = match schedule {
        Schedule::Rounds { .. } => {
            drop(schedule);
            Schedule::refining(g, &ranks, memory, ctx)?
        }
        order => order,
    };
    // Of the refinement only its communities outlive it, and so of local moving.
    step();
    let mut refining = Refining::new(g, memory, &st)?;
    let least = bound.map_or(refining.alone, |b| b.1);
    if refining.worth.below(least, ctx.unit()) {
        drop(refining);
        drop(st);
        st = start()?;
        st.end(memory)?;
        refining = Refining::new(g, memory, &st)?;
    }
    Ok((st, refining, schedule))
}

/// The last level of an iteration, with the communities `d`.
fn last<S: Source>(
    g: LevelGraph<'_, '_, '_, S>,
    memory: &Memory,
    k: &Strengths,
    d: Dense,
    ctx: &Ctx<'_>,
    mut stats: LevelStats,
) -> Result<Level, Error> {
    stats.communities = d.count;
    let map = d.map.whole();
    let table = tally(g.plan, memory, g.w, Some(k), ctx.weight_scale, map, d.count)?;
    Ok(Level {
        map: (d.count < g.plan.nodes() || ctx.level == 0).then_some(d.map),
        next: None,
        score: score(&table, ctx.options),
        worth: table.worth(ctx.options),
        closed: table.closed(),
        stats,
    })
}

/// The starting community of each node of the next level: the community `comm` of local
/// moving its members were in, named by the smallest next-level node inside it.
fn next_bound<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    comm: &NodeCells<'g>,
    d: &Dense,
) -> Result<NodeArray<u32>, Error> {
    let n = plan.nodes() as usize;
    let least = array(memory, "least refined", n, |_| AtomicU32::new(u32::MAX))?;
    plan.vertices((), |(): &mut (), (), _, v, _| {
        least[comm.load(v, Relaxed).index()].fetch_min(d.map[v.index()], Relaxed);
    })?;
    // The members of a refined community share one community: each writes the same.
    let count = d.count as usize;
    let mut bound = array(memory, "starting communities", count, |_| 0_u32)?;
    let cells = AtomicU32::from_mut_slice(bound.whole_mut());
    plan.vertices((), |(): &mut (), (), _, v, _| {
        let first = least[comm.load(v, Relaxed).index()].load(Relaxed);
        cells[d.map[v.index()] as usize].store(first, Relaxed);
    })?;
    Ok(bound)
}

/// Checks the options against the weights.
fn check(options: &Options, w: Weights<'_>) -> Result<(), Error> {
    let gamma = options.resolution;
    match options.objective {
        // A sweep's gains add to at most 2(1 + γ), kept below 2^64 in units of 2^-50.
        Objective::Modularity if !(0.0..=MAX_RESOLUTION).contains(&gamma) => {
            return Err(Error::Invalid("resolution: not a number from 0 to 8,191"));
        }
        Objective::Cpm if !(gamma >= 0.0 && gamma.is_finite()) => {
            return Err(Error::Invalid("resolution: not a finite number from 0"));
        }
        Objective::Cpm if options.use_direction => {
            return Err(Error::Invalid(
                "use_direction: the Constant Potts Model has no directed form",
            ));
        }
        _ => {}
    }
    if options.use_direction && !matches!(w, Weights::Directed { .. }) {
        return Err(Error::Invalid(
            "use_direction: the graph has no direction to use",
        ));
    }
    Ok(())
}

/// Leiden communities of an undirected, unweighted graph: each list holds the node's
/// neighbours, both directions of each pair, a kept loop once. `settings` cut the work
/// and never change a deterministic result.
///
/// # Errors
///
/// As [`leiden_weighted`].
pub fn leiden<S: Source>(
    source: &S,
    memory: &Memory,
    settings: Settings,
    options: &Options,
) -> Result<Communities, Error> {
    leiden_weighted(source, EdgeWeights::Unit, memory, settings, options)
}

/// Leiden communities of an undirected graph, or of the undirected projection of a
/// directed one, with the weights of its entries, scaled once to integers
/// ([`EdgeWeights`]). Lists as [`leiden`] takes them.
///
/// The weights must agree across the two entries of each pair, as [`EdgeWeights`]
/// says; a per-pair column of the format does. This is not checked: other weights make
/// an asymmetric `A`, and the values are then wrong, without an error.
///
/// # Errors
///
/// [`Error::Invalid`] for options out of range, `use_direction` without directed
/// weights or with the Constant Potts Model, weights that cannot be scaled (a column
/// that is not one per entry, a total that is infinite or below 2^-963), or a total
/// weight of 2^62 or more; [`Error::Weight`] for the first negative, NaN or infinite
/// weight; the source's errors; [`Error::Memory`] when the budget refuses a buffer,
/// before it is allocated.
///
/// # Panics
///
/// Never for a source that keeps the contract of
/// [`Source`](everygraph_kernels::edge_map::Source).
pub fn leiden_weighted<S: Source>(
    source: &S,
    weights: EdgeWeights<'_>,
    memory: &Memory,
    settings: Settings,
    options: &Options,
) -> Result<Communities, Error> {
    let ledger = Ledger::of(memory);
    leiden_with(source, weights, &ledger, settings, options)
}

/// [`leiden_weighted`] in the memory of `ledger`.
pub(crate) fn leiden_with<S: Source>(
    source: &S,
    weights: EdgeWeights<'_>,
    ledger: &Ledger<'_>,
    settings: Settings,
    options: &Options,
) -> Result<Communities, Error> {
    let Scaled {
        w: w0,
        scale: weight_scale,
        rounded_to_zero,
    } = scaled(source, weights)?;
    check(options, w0)?;
    let (memory, outer) = (ledger.memory, ledger.outer);
    let (n, entries) = (source.nodes(), source.entries());
    let k0 = EdgeMap::with(source, outer, settings, |plan| {
        strengths(&plan, memory, w0, options)
    })?;
    let membership = array(outer, "membership", n as usize, |v| {
        u32::try_from(v).expect("a node id")
    })?;
    let total = k0.total;
    let mut levels = Levels::new(if ledger.levels { n } else { 0 }, outer)?;
    if total == 0 && ledger.levels {
        levels.push(membership.whole())?;
    }
    let mut result = Communities {
        membership,
        count: n,
        modularity: 0.0,
        quality: 0.0,
        weight_scale,
        rounded_to_zero,
        levels,
        mode: options.mode,
        iterations: 0,
        stats: Vec::new(),
    };
    if total == 0 {
        let last = Found::Last(n.into(), entries);
        (ledger.counted)(options.quality.iterations() - 1, 0, last)?;
        return Ok(result);
    }
    let run = Run {
        source,
        of: (w0, &k0),
        tables: Tables::new(memory, n, entries)?,
        ledger,
        settings,
    };
    let mut ctx = Ctx {
        options,
        total,
        coefficient: match options.objective {
            Objective::Modularity => 1.0 / total as f64,
            Objective::Cpm => weight_scale.map_or(1.0, power_of_two),
        },
        weight_scale,
        level: 0,
        iteration: 0,
    };
    let mut worth = None;
    for iteration in 0..options.quality.iterations() {
        (ctx.iteration, ctx.level) = (iteration, 0);
        let end = run.iterate(&mut ctx, worth, &mut result)?;
        result.iterations += 1;
        result.count = end.stats.communities;
        (result.modularity, result.quality) = end.score;
        worth = Some(end.worth);
        if end.closed {
            break;
        }
    }
    Ok(result)
}

/// What the iterations of a run share.
struct Run<'a, S> {
    source: &'a S,
    /// The weights of its entries, and its strengths.
    of: (Weights<'a>, &'a Strengths),
    tables: Tables,
    ledger: &'a Ledger<'a>,
    settings: Settings,
}

impl<S: Source> Run<'_, S> {
    /// One iteration, from the communities of `result`, which are worth `worth`, or from each
    /// node alone where there is none before. It leaves its communities and its levels in
    /// `result`, and returns its last level.
    fn iterate(
        &self,
        ctx: &mut Ctx<'_>,
        worth: Option<Worth>,
        result: &mut Communities,
    ) -> Result<Level, Error> {
        let (memory, outer) = (self.ledger.memory, self.ledger.outer);
        result.levels.clear();
        let membership = &mut result.membership;
        let before = worth
            .map(|_| {
                array(memory, "communities before", membership.len(), |v| {
                    membership[v]
                })
            })
            .transpose()?;
        let bound = before.as_ref().map(Whole::whole).zip(worth);
        let mut out = EdgeMap::with(self.source, outer, self.settings, |plan| {
            level(
                &plan,
                memory,
                &self.tables,
                self.of,
                bound,
                ctx,
                Some(self.ledger),
            )
        })?;
        loop {
            result.stats.push(out.stats);
            if let Some(map) = out.map.take() {
                par::for_each_chunk_mut(membership.whole_mut(), GRAIN, |first, chunk| {
                    for (v, c) in (first..).zip(chunk) {
                        *c = map[if ctx.level == 0 { v } else { *c as usize }];
                    }
                });
                if self.ledger.levels {
                    result.levels.push(map.whole())?;
                }
            }
            let Some((q, kq, bound)) = out.next.take() else {
                return Ok(out);
            };
            let worth = out.worth;
            ctx.level += 1;
            let csr = q.csr()?;
            let of = (q.weights(), &kq);
            let bound = Some((bound.whole(), worth));
            let ledger = (ctx.level == 1).then_some(self.ledger);
            out = EdgeMap::with(&csr, outer, self.settings, |plan| {
                level(&plan, memory, &self.tables, of, bound, ctx, ledger)
            })?;
        }
    }
}
