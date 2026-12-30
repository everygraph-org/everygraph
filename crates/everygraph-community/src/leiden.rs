// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Leiden (Traag, Waltman and van Eck 2019) with the choices of ADR 0014 and 0015: the
//! driver over levels and iterations, and its options and result.
//!
//! One iteration: on each level, local moving, then refinement inside the communities
//! found, then aggregation of the refined communities into the next level, whose nodes
//! start in the community they were refined from. A level stops the iteration when
//! refinement merged none of its nodes, when it is the tenth, or when refinement left
//! more than 80% of its nodes alone (nodes without a neighbour other than themselves are
//! left out of that count). A level where no node moved does not stop it: its communities
//! can still hold several refined ones, which move as wholes on the next level. The last
//! level's communities are split into their connected components, so no community of the
//! result is disconnected; with weights, connected through entries of positive weight. A
//! further iteration starts again from level 0, in the communities of the previous result.

use std::num::NonZeroU32;
use std::sync::atomic::AtomicU32;
#[cfg(feature = "arms")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, NodeCells, Settings, Source};

use crate::aggregate::{Dense, Quotient, dense, quotient_with};
use crate::array::{GRAIN, Whole, array};
use crate::level::{
    Ctx, LevelGraph, Moving, Ranks, Schedule, Strengths, Weights, local_move, refine, split,
    strengths,
};
use crate::quality::{CommunityTable, tally};
use crate::table::Tables;
use crate::weights::{EdgeWeights, Scaled, power_of_two, scaled};

/// Iterations of the quality mode.
const QUALITY_ITERATIONS: NonZeroU32 = NonZeroU32::new(3).expect("non-zero");
/// The largest resolution: see `check`.
pub(crate) const MAX_RESOLUTION: f64 = 8191.0;
/// Local moving stops when a sweep gains at most this much modularity: `0.01` on level
/// 0 of iteration 0, ten times less for each level and each iteration after.
const TOLERANCE: [f64; 12] = [
    1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12, 1e-13,
];

/// When a level ends an iteration, besides one where refinement merged nothing: at the level
/// `levels`, or when refinement leaves more communities than `keep.0 / keep.1` of its
/// nodes (nodes without a neighbour other than themselves are left out of both
/// counts).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Coarsening {
    levels: u32,
    keep: (u64, u64),
}

impl Coarsening {
    /// The rule of [`leiden`]: 10 levels, 80%.
    pub(crate) const USUAL: Self = Self {
        levels: 10,
        keep: (4, 5),
    };
    /// 60 levels, 99%: [`coarse_leiden`](crate::map::coarse_leiden).
    pub(crate) const DEEP: Self = Self {
        levels: 60,
        keep: (99, 100),
    };
}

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

/// How refinement chooses the refined community a node joins.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(not(feature = "arms"), allow(dead_code))]
pub enum Refinement {
    /// The best positive gain (#455).
    #[default]
    Greedy,
    /// The best gain among the refined communities well connected to the rest of theirs.
    Connected,
    /// A draw among the gains of at least zero, with probability proportional to
    /// `exp(gain / theta)`, the gain in units of edge weight (Traag et al. 2019; igraph
    /// takes `theta = 0.01`). The draws come from the seed.
    Randomized {
        /// The randomness, above 0.
        theta: f64,
    },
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

/// When disconnected communities are split into their components.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "arms"), allow(dead_code))]
pub enum SplitAt {
    /// After the last level of each iteration.
    #[default]
    Last,
    /// Also after local moving on every level (GSP-Louvain).
    EveryLevel,
}

/// When local moving ends on a level.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(feature = "arms"), allow(dead_code))]
pub enum Stop {
    /// A sweep gains at most this times the fixed table.
    Fixed(f64),
    /// A sweep gains at most this share of the first sweep of the level.
    First(f64),
    /// A sweep gains at most this share of the modularity at the start of the level.
    Quality(f64),
    /// A sweep gains at most this share of what the sweeps of the level gained together.
    Sum(f64),
}

impl Default for Stop {
    fn default() -> Self {
        Self::Fixed(1.0)
    }
}

/// The variants of a run that open issues compare against the default
/// (#455, #259) and that no interface exposes. Only
/// the `arms` feature, for tests and benchmarks, lets a caller set them; elsewhere every
/// run takes the defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Arms {
    /// Stop when an iteration returns the partition it started from, after at most
    /// [`Options::iterations`].
    pub converge: bool,
    /// Greedy by default.
    pub refinement: Refinement,
    /// After the last level, go back down: on each finer level, local moving starts from
    /// the communities found above (prolongation, as `NetworKit`'s PLMR). Keeps every
    /// level's quotient graph in memory.
    pub prolong: bool,
    /// Prolongation in the last iteration only.
    pub prolong_last: bool,
    /// Prolongation in every iteration but the last.
    pub prolong_but_last: bool,
    /// Prolongation on level 0 only.
    pub flat: bool,
    /// After the last level by default.
    pub split: SplitAt,
    /// Stop after the refinement of level 0 and return its communities: all that a run
    /// reads of its graph but the first quotient graph's lists.
    pub refined: bool,
    /// The rule that ends local moving.
    pub stop: Stop,
    /// The most sweeps of a level; 0 for the default.
    pub sweeps: u32,
    /// The most levels; 0 for the default.
    pub levels: u32,
    /// The share in percent of its nodes above which a level ends; 0 for the default.
    pub keep: u32,
    /// After so many levels in a row where no node moved, a level makes its communities the
    /// nodes of the next; 0 for never.
    pub whole: u32,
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
    /// Iterations: one by default; three is the quality mode (ADR 0015).
    pub iterations: NonZeroU32,
    /// Modularity by default.
    pub objective: Objective,
    /// The resolution `γ` of the objective; 1 by default.
    pub resolution: f64,
    /// Directed modularity on [`EdgeWeights::Directed`]; off by default, when direction
    /// is ignored and each pair weighs the sum of its two arcs.
    pub use_direction: bool,
    /// Seeds the visiting order, the sub-rounds and the ties.
    pub seed: u64,
    /// The variants that open issues compare; the defaults otherwise.
    #[cfg(feature = "arms")]
    pub arms: Arms,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Deterministic,
            iterations: NonZeroU32::MIN,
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
    /// The quality mode: three iterations (ADR 0015).
    #[must_use]
    pub fn quality() -> Self {
        Self {
            iterations: QUALITY_ITERATIONS,
            ..Self::default()
        }
    }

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
    /// The gain of the sweeps, in units of 2^-50.
    pub gain: u64,
    /// The iteration, from 0; prolongation counts as part of its iteration.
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
    /// The levels of the last iteration: `levels[0]` maps the nodes to the nodes of
    /// level 1 (refined communities), and so on; the last maps to the communities.
    /// Without prolongation, `membership` is their composition.
    pub levels: Vec<NodeArray<u32>>,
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
    /// The modularity and the quality of the communities of the last level.
    score: (f64, f64),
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

/// Where a run takes its memory, and what it says of it.
pub(crate) struct Ledger<'a> {
    /// What it works in.
    pub(crate) memory: &'a Memory,
    /// What its result and its drivers' buffers are taken from.
    pub(crate) outer: &'a Memory,
    /// Whether it may hold rows of its first quotient graph before it calls `counted`.
    pub(crate) keep: bool,
    /// Called with an iteration, its level 0 or 1, and the nodes and the entries of the
    /// quotient graph that the level makes, before a byte of it is reserved; with zeros,
    /// when it makes none.
    pub(crate) counted: &'a dyn Fn(u32, u32, u64, u64) -> Result<(), Error>,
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
            counted: &|_, _, _, _| Ok(()),
            levels: true,
        }
    }
}

/// The labels of `cells`, as a column.
fn labels<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    cells: &NodeCells<'g>,
) -> Result<NodeArray<u32>, Error> {
    let mut out = array(memory, "labels", plan.nodes() as usize, |_| 0_u32)?;
    plan.vertices(out.whole_mut(), |(): &mut (), out, i, v, _| {
        out[i] = cells.load(v, Relaxed).get();
    })?;
    Ok(out)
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
    bound: Option<&[u32]>,
    ctx: &Ctx<'_>,
    ledger: Option<&Ledger<'_>>,
) -> Result<Level, Error> {
    let n = plan.nodes();
    // Past its first count, what a run may hold bounds the rows that it keeps.
    let keep = ledger.is_none_or(|run| run.keep || (ctx.iteration, ctx.level) != (0, 0));
    let counted = |nodes, entries| match ledger {
        Some(run) => (run.counted)(ctx.iteration, ctx.level, nodes, entries),
        None => Ok(()),
    };
    let mut stats = LevelStats {
        iteration: ctx.iteration,
        level: ctx.level,
        nodes: n,
        entries: plan.source().entries(),
        ..LevelStats::default()
    };
    let ranks = Ranks::new(k.of.whole());
    let g = LevelGraph::new(plan, w, k);
    let schedule = Schedule::moving(g, &ranks, memory, ctx)?;
    let mut st = Moving::new(plan, memory, k, &ranks, bound, ctx)?;
    let tol = tolerance(ctx);
    let moved = local_move(g, memory, &st, &schedule, tables, ctx, tol)?;
    (stats.sweeps, stats.moves) = (moved.sweeps, moved.moves);
    stats.gain = moved.gain;
    (stats.parallel_rounds, stats.serial_rounds) = (moved.parallel_rounds, moved.serial_rounds);
    stats.heavy = moved.heavy;
    if ctx.options.arms().split == SplitAt::EveryLevel {
        let parts = split(plan, memory, w, &st.comm)?;
        st.relabel(plan, k, parts)?;
    }
    st.end(memory, ctx)?;
    let after = ctx.options.arms().whole;
    let whole = after > 0 && stats.moves == 0 && ctx.level > 0 && ctx.still + 1 >= after;
    let schedule = match schedule {
        Schedule::Rounds { .. } => {
            drop(schedule);
            Schedule::refining(g, &ranks, memory, ctx)?
        }
        order => order,
    };
    // Of the refinement only its communities outlive it, and so of local moving.
    step();
    let rcomm = if whole {
        split(plan, memory, w, &st.comm)?
    } else {
        refine(g, memory, &st, &schedule, tables, ctx)?
    };
    step();
    drop(schedule);
    let comm = st.into_communities();
    let d = dense(plan, memory, |v| rcomm.load(v, Relaxed).get())?;
    drop(rcomm);
    stats.communities = d.count;
    let alone = k.alone;
    let (levels, (kept, of)) = (ctx.coarsening.levels, ctx.coarsening.keep);
    let refined = ctx.options.arms().refined;
    // The nodes of the next level are these communities, so each level that goes on is
    // followed by a smaller one, and the iteration ends.
    let last = refined
        || stats.communities == n
        || ctx.level + 1 >= levels
        || u64::from(stats.communities - alone) * of > u64::from(n - alone) * kept;
    if last {
        counted(0, 0)?;
        let d = if refined {
            drop(comm);
            d
        } else {
            drop(d);
            let parts = split(plan, memory, w, &comm)?;
            drop(comm);
            dense(plan, memory, |v| parts.load(v, Relaxed).get())?
        };
        stats.communities = d.count;
        let table = tally(
            plan,
            memory,
            w,
            Some(k),
            ctx.weight_scale,
            d.map.whole(),
            d.count,
        )?;
        let map = (d.count < n || ctx.level == 0).then_some(d.map);
        return Ok(Level {
            map,
            next: None,
            score: score(&table, ctx.options),
            stats,
        });
    }
    let (q, kq) = quotient_with(plan, memory, w, d.parts(), tables, keep, &counted)?;
    stats.passes = q.passes;
    let kq = k.above(plan, memory, d.map.whole(), d.count, kq)?;
    let bound = next_bound(plan, memory, &comm, &d)?;
    Ok(Level {
        map: Some(d.map),
        next: Some((q, kq, bound)),
        score: (0.0, 0.0),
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

/// The rule that ends local moving on this level.
fn tolerance(ctx: &Ctx<'_>) -> Stop {
    match ctx.options.arms().stop {
        Stop::Fixed(x) => Stop::Fixed(x * TOLERANCE[(ctx.iteration + ctx.level).min(11) as usize]),
        Stop::Quality(x) => Stop::Fixed(x * ctx.q.max(0.0)),
        other => other,
    }
}

/// Local moving on a level from the communities `start`, and the split of the result:
/// one step of prolongation.
fn polish<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    tables: &Tables,
    w: Weights<'_>,
    k: &Strengths,
    start: &[u32],
    ctx: &Ctx<'_>,
) -> Result<(NodeArray<u32>, LevelStats), Error> {
    let n = plan.nodes();
    let ranks = Ranks::new(k.of.whole());
    let g = LevelGraph::new(plan, w, k);
    let schedule = Schedule::moving(g, &ranks, memory, ctx)?;
    let st = Moving::new(plan, memory, k, &ranks, Some(start), ctx)?;
    let tol = tolerance(ctx);
    let moved = local_move(g, memory, &st, &schedule, tables, ctx, tol)?;
    let comm = st.into_communities();
    let parts = if ctx.level == 0 {
        split(plan, memory, w, &comm)?
    } else {
        comm
    };
    let out = labels(plan, memory, &parts)?;
    let stats = LevelStats {
        iteration: ctx.iteration,
        level: ctx.level,
        nodes: n,
        entries: plan.source().entries(),
        sweeps: moved.sweeps,
        gain: moved.gain,
        moves: moved.moves,
        parallel_rounds: moved.parallel_rounds,
        serial_rounds: moved.serial_rounds,
        heavy: moved.heavy,
        ..LevelStats::default()
    };
    Ok((out, stats))
}

/// `labels` of a level's nodes taken through `map` one level up: `out[v] =
/// above[map[v]]`.
fn project(memory: &Memory, map: &[u32], above: &[u32]) -> Result<NodeArray<u32>, Error> {
    Ok(array(memory, "membership", map.len(), |v| {
        above[map[v] as usize]
    })?)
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
    if let Refinement::Randomized { theta } = options.arms().refinement {
        if !(theta.is_finite() && theta > 0.0) {
            return Err(Error::Invalid("theta: not a finite number above 0"));
        }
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
    leiden_with(
        source,
        weights,
        &ledger,
        settings,
        options,
        Coarsening::USUAL,
    )
}

/// [`leiden_weighted`] in the memory of `ledger`, with the rule that ends an iteration.
pub(crate) fn leiden_with<S: Source>(
    source: &S,
    weights: EdgeWeights<'_>,
    ledger: &Ledger<'_>,
    settings: Settings,
    options: &Options,
    coarsening: Coarsening,
) -> Result<Communities, Error> {
    let Scaled {
        w: w0,
        scale: weight_scale,
        rounded_to_zero,
    } = scaled(source, weights)?;
    check(options, w0)?;
    let mut coarsening = coarsening;
    if options.arms().levels > 0 {
        coarsening.levels = options.arms().levels;
    }
    if options.arms().keep > 0 {
        coarsening.keep = (options.arms().keep.into(), 100);
    }
    let mut q_now = 0.0;
    let (memory, outer) = (ledger.memory, ledger.outer);
    let (n, entries) = (source.nodes(), source.entries());
    let k0 = EdgeMap::with(source, outer, settings, |plan| {
        strengths(&plan, memory, w0, options)
    })?;
    let mut membership = array(outer, "membership", n as usize, |v| {
        u32::try_from(v).expect("a node id")
    })?;
    let total = k0.total;
    let mut result = Communities {
        membership: array(outer, "membership", 0, |_| 0)?,
        count: n,
        modularity: 0.0,
        quality: 0.0,
        weight_scale,
        rounded_to_zero,
        levels: Vec::new(),
        mode: options.mode,
        iterations: 0,
        stats: Vec::new(),
    };
    if total == 0 {
        (ledger.counted)(options.iterations.get() - 1, 0, 0, 0)?;
        result.membership = membership;
        return Ok(result);
    }
    let unit = weight_scale.map_or(1.0, power_of_two);
    let coefficient = match options.objective {
        Objective::Modularity => 1.0 / total as f64,
        Objective::Cpm => unit,
    };
    let arms = options.arms();
    let tables = Tables::new(memory, n, entries)?;
    for iteration in 0..options.iterations.get() {
        let last = iteration + 1 == options.iterations.get();
        let prolong = arms.prolong && !(arms.prolong_but_last && last) || arms.prolong_last && last;
        result.iterations += 1;
        result.levels.clear();
        // A later iteration starts from the communities of the one before.
        let before = (iteration > 0)
            .then(|| array(memory, "communities before", n as usize, |v| membership[v]))
            .transpose()?;
        let bound = before.as_ref().map(Whole::whole);
        let mut above: Vec<(Quotient, Strengths)> = Vec::new();
        let mut ctx = Ctx {
            options,
            total,
            coefficient,
            weight_scale,
            level: 0,
            iteration,
            stage: 0,
            coarsening,
            q: q_now,
            still: 0,
        };
        let mut out = EdgeMap::with(source, outer, settings, |plan| {
            level(&plan, memory, &tables, (w0, &k0), bound, &ctx, Some(ledger))
        })?;
        loop {
            result.stats.push(out.stats);
            ctx.still = if out.stats.moves == 0 {
                ctx.still + 1
            } else {
                0
            };
            ctx.q += out.stats.gain as f64 / 1_125_899_906_842_624.0;
            if let Some(map) = out.map.take() {
                par::for_each_chunk_mut(membership.whole_mut(), GRAIN, |first, chunk| {
                    for (v, c) in (first..).zip(chunk) {
                        *c = map[if ctx.level == 0 { v } else { *c as usize }];
                    }
                });
                if ledger.levels {
                    result.levels.push(map);
                }
            }
            let Some((q, kq, bound)) = out.next.take() else {
                break;
            };
            ctx.level += 1;
            let csr = q.csr()?;
            let of = (q.weights(), &kq);
            let ledger = (ctx.level == 1).then_some(ledger);
            out = EdgeMap::with(&csr, outer, settings, |plan| {
                level(
                    &plan,
                    memory,
                    &tables,
                    of,
                    Some(bound.whole()),
                    &ctx,
                    ledger,
                )
            })?;
            if prolong {
                above.push((q, kq));
            }
        }
        result.count = out.stats.communities;
        (result.modularity, result.quality) = out.score;
        if prolong {
            ctx.stage = 1;
            let top = above.len();
            let mut labels = match (result.levels.get(top), above.last()) {
                (Some(map), _) => array(memory, "membership", map.len(), |v| map[v])?,
                (None, Some((q, _))) => array(memory, "membership", q.offsets.len() - 1, |v| {
                    u32::try_from(v).expect("a node id")
                })?,
                (None, None) => unreachable!("level 0 always keeps its map"),
            };
            for at in (1..=top).rev() {
                if arms.flat {
                    labels = project(memory, result.levels[at - 1].whole(), labels.whole())?;
                    continue;
                }
                ctx.level = u32::try_from(at).expect("a level");
                let (q, kq) = &above[at - 1];
                let csr = q.csr()?;
                let w = q.weights();
                let (found, s) = EdgeMap::with(&csr, outer, settings, |plan| {
                    polish(&plan, memory, &tables, w, kq, labels.whole(), &ctx)
                })?;
                result.stats.push(s);
                labels = project(memory, result.levels[at - 1].whole(), found.whole())?;
            }
            ctx.level = 0;
            let (found, s) = EdgeMap::with(source, outer, settings, |plan| {
                polish(&plan, memory, &tables, w0, &k0, labels.whole(), &ctx)
            })?;
            result.stats.push(s);
            (result.count, (result.modularity, result.quality)) =
                EdgeMap::with(source, outer, settings, |plan| {
                    let d = dense(&plan, memory, |v| found[v.index()])?;
                    let table = tally(
                        &plan,
                        memory,
                        w0,
                        Some(&k0),
                        weight_scale,
                        d.map.whole(),
                        d.count,
                    )?;
                    membership.whole_mut().copy_from_slice(d.map.whole());
                    Ok::<_, Error>((d.count, score(&table, options)))
                })?;
        }
        q_now = result.modularity;
        if arms.converge && bound == Some(membership.whole()) {
            break;
        }
    }
    result.membership = membership;
    Ok(result)
}
