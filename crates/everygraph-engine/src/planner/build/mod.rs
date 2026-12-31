// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a build (ADR 0031, step 1; `docs/ux-contract.md` § 3): a text edge list
//! to a graph, planned through the same stages and holders as every call. The holders are
//! the build's own (`everygraph_ingest::build::needs`), from a sample of the input: their
//! basis is `sampled`. The per-node state and the identifier dictionary have no bound
//! before the input is read, so a build is never [bounded](BuildPlan::bounded) before
//! it. Their least is that of the sample's distinct identifiers, which are no more than
//! the input's: a build is refused before any work when a stage at its least does not
//! fit, since its cut would refuse it, and an admitted build takes its whole budget,
//! which its elastic holders (the dictionary, the items) use.
//!
//! At each checkpoint (P-22) it is planned again with what it found until there. It goes on
//! with the most of its threads whose least the budget holds, and it is refused only when
//! the budget does not hold one: a budget it names is that of one thread, and the one of
//! all the threads asked beside it (P-14).
//!
//! - Once it has read its input and collected its distinct identifiers, before it builds
//!   their dictionary ([`BuildPlan::identified`]): it is planned to its cut alone, for the
//!   lengths of its lists decide the rest. A budget named there reaches its cut, and beside it
//!   is one that is enough whatever these are, once the last type of node is read.
//!   That plan rests on the identifiers' hashes: their count may be a sketch's likelihood
//!   bound, and the dictionary's passes take them where their hashes likely put them.
//!   Identifiers chosen against the hash can break it: when the dictionary then fails on
//!   its budget, the build is planned again with what holds whatever the identifiers, every
//!   one read wherever it falls.
//! - At its cut, where it has counted the input's distinct identifiers and the items of
//!   each node ([`BuildPlan::counted`]): its claim is lowered to the plan of what it
//!   counted, or it is refused with the exact smallest budget ([`Checkpoint`]).
//! - The transposition that writes the in-adjacency of a directed graph has a cut of its own
//!   once the out-adjacency is written ([`BuildPlan::transposed`]), and the build keeps its
//!   claim until then. Where repeated edges are one pair, only the out-adjacency tells how
//!   many there are: a refusal at the first cut then names the least that the out-adjacency
//!   needs, and the second cut has the exact smallest budget.
//!
//! Its plan document ([`BuildPlan::to_json`]) is the plan document of every call, with
//! what [`BuildSite`] says of its input, its scratch and its output.

mod checkpoint;
mod document;
mod refusal;

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, Claim, FileBytes, PROCESS_RESERVE, Storage};
use everygraph_ingest::build::{
    self, BuildNeed, BuildNeeds, BuildOptions, BuildPhase, Cut, DirectedFrom, Identifiers,
    MappedRows, Sample, Transposition,
};
use everygraph_ingest::text::Layout;

use super::document::too_much;
use super::{
    Machine, NamedBudget, OPENING, Origin, PlanHolder, Refusal, Request, Stage, raise_to_given,
    total,
};
pub use checkpoint::Checkpoint;
use refusal::refusal;

/// The name of a build: its plan's `operation` and its refusal's `step`.
pub const INGEST: &str = "ingest";

/// The phases of a build, in order (`docs/ux-contract.md` § 4.1).
const PHASES: [BuildPhase; 4] = [
    BuildPhase::Reading,
    BuildPhase::Identifiers,
    BuildPhase::Building,
    BuildPhase::Checking,
];

/// What a build reads, as the planner sees it.
#[derive(Clone, Debug)]
pub struct BuildInput {
    /// The sample of the input.
    pub sample: Sample,
    /// The build's options; the planner chooses their threads.
    pub options: BuildOptions,
}

/// What the plan document of a build says beyond its plan (`docs/ux-contract.md` § 3.6):
/// what was asked, what the first lines of the input say, and where the build puts its
/// scratch and its graph.
#[derive(Clone, Copy, Debug)]
pub struct BuildSite<'a> {
    /// The Python call that makes the same job: `eg.read("edges.csv", …)`.
    pub python: &'a str,
    /// The command that makes the same job: `everygraph ingest edges.csv …`.
    pub command: &'a str,
    /// The input, as it was named.
    pub input: &'a Path,
    /// Bytes of the input, as it is stored: of all its files, those of its nodes too.
    pub input_bytes: u64,
    /// The files of edges of an input in Parquet; `None` for a text.
    pub parquet_files: Option<u64>,
    /// The table of nodes that is read with it, as it was named.
    pub nodes: Option<&'a Path>,
    /// What the first lines of the input say.
    pub layout: &'a Layout,
    /// The phases the job kept from a stopped run, which this run does not do again
    /// (P-12).
    pub kept: &'a [BuildPhase],
    /// Where the direction of the graph came from.
    pub directed_from: DirectedFrom,
    /// The scratch root.
    pub scratch: &'a Path,
    /// Where the choice of the scratch root came from.
    pub scratch_from: Origin,
    /// The storage of the scratch root, if it could be read.
    pub scratch_storage: Option<Storage>,
    /// The graph file the build writes; `None` for a graph kept in memory.
    pub output: Option<&'a Path>,
    /// The storage of the graph file's directory, if it could be read.
    pub output_storage: Option<Storage>,
    /// Whether the scratch and the graph file share the free bytes of one disk.
    pub one_disk: bool,
}

/// The plan of a build ([`build()`]).
#[derive(Clone, Debug)]
pub struct BuildPlan {
    input: BuildInput,
    machine: Machine,
    /// What was asked: admission plans again from it.
    request: Request,
    budget: u64,
    budget_from: Origin,
    threads: NonZeroUsize,
    /// A budget that holds the build on the threads asked, where it runs on fewer
    /// ([`BuildPlan::all_need`]).
    all_need: Option<u64>,
    stages: Vec<Stage>,
    working: u64,
    /// What the build does at its cut with the rows it kept mapped.
    rows: MappedRows,
    /// Of a read that its graph file serves ([`BuildPlan::served`]): the bytes the
    /// opening of the graph held, and the bytes of the file.
    served: Option<(u64, u64)>,
    refusal: Option<Refusal>,
}

/// Plans the build of `input` (module documentation) on at most the threads asked, or
/// the physical cores: threads fall, as a call's do, only when the plan does not fit on
/// more (each thread reads a block of its own). A plan whose stages do not fit at their
/// least on one thread is refused, naming the least of the whole build on one thread and
/// on the threads asked (P-14).
///
/// # Errors
///
/// A usage error (P-16) when the budget asked for is more than the machine's memory in
/// all: it is never lowered.
pub fn build(
    input: &BuildInput,
    machine: &Machine,
    request: &Request,
) -> Result<BuildPlan, Box<Refusal>> {
    let asked = asked(machine, request);
    let plan_at = |threads, budget| choose(input, machine, request, budget, threads);
    let budget = match (request.memory, machine.memory) {
        (Some((bytes, _)), Some(m)) if bytes > m.total() => {
            return Err(Box::new(too_much(INGEST, bytes, &m, asked.get())));
        }
        (Some((bytes, _)), _) => bytes,
        (None, Some(m)) => m.default_budget(asked.get()),
        // Where the system reports no memory figure, the default is the least the build
        // needs on its threads, and each checkpoint raises it to what it finds
        // ([`BuildPlan::again`]).
        (None, None) => smallest(0, u64::MAX, &|b| plan_at(asked, b)).budget,
    };
    let budget = request.room.map_or(budget, |room| budget.min(room));
    let from = (asked, budget, None);
    Ok(decide(asked, from, (None, &|| None), &plan_at))
}

/// The claim on the process's ledger of a build that is granted `granted` bytes on
/// `threads` threads: its budget until its cut, and from there what is
/// [ahead](BuildPlan::ahead_bytes).
fn claim(granted: u64, threads: NonZeroUsize) -> Claim {
    super::admit::claim([granted; 2], 0, threads, FileBytes::NONE)
}

/// The most threads a build is asked for: those the request allows, or the physical cores.
fn asked(machine: &Machine, request: &Request) -> NonZeroUsize {
    request.threads.map_or(machine.cores, |(most, _)| most)
}

/// A build planned by `plan_at`, its plan on some threads within some budget: on the most
/// threads, at most `threads`, whose least `budget` holds: fewer hold no more, for each has
/// its buffers and its part of the reserve. On fewer than those `asked` the plan says what
/// these need: a budget that holds them, the smallest or, at a checkpoint, at most 0.1 % above
/// it, and no less than `all_need`, which an earlier plan of the build found. When `budget` does not
/// hold one thread, it is the refusal, whose budgets are `named` (`None` before any work), beside
/// what is `enough` where the plans end at the next count.
fn decide(
    asked: NonZeroUsize,
    (threads, budget, all_need): (NonZeroUsize, u64, Option<u64>),
    (named, enough): (Option<NamedBudget>, &dyn Fn() -> Option<u64>),
    plan_at: &dyn Fn(NonZeroUsize, u64) -> BuildPlan,
) -> BuildPlan {
    // A plan at the cut of a large graph takes a part of a second: as few as can be.
    let on = |threads| Some(plan_at(threads, budget)).filter(BuildPlan::holds);
    let plan = on(threads).or_else(|| {
        let mut most = on(NonZeroUsize::MIN)?;
        let mut beyond = threads.get();
        while let Some(middle) = NonZeroUsize::new(usize::midpoint(most.threads.get(), beyond))
            .filter(|&middle| middle > most.threads)
        {
            match on(middle) {
                Some(plan) => most = plan,
                None => beyond = middle.get(),
            }
        }
        Some(most)
    });
    if let Some(plan) = &plan
        && plan.threads == asked
    {
        return plan.clone();
    }
    let on_all = plan_at(asked, budget);
    let parts = named.map_or(u64::MAX, |_| 1024);
    let all = || smallest(budget, parts, &|b| plan_at(asked, b));
    if let Some(plan) = plan {
        let need = (!on_all.holds()).then(|| all().budget);
        return BuildPlan {
            all_need: all_need.max(need),
            ..plan
        };
    }
    let all = all();
    let one = smallest(budget, u64::MAX, &|b| plan_at(NonZeroUsize::MIN, b));
    let mut plan = BuildPlan {
        all_need: all_need.max(Some(all.budget)),
        ..on_all
    };
    let refused = refusal(&plan, &all, &one, named, enough());
    plan.refusal = Some(refused.beside(&plan.request));
    plan
}

/// The plan of `input` on `threads` threads within `budget`, before the refusal. The
/// rows the counting pass maps are kept past the cut only where the plan fits with them
/// ([`MappedRows`]); else the plan gives them back, and in a ledger of 0 the build keeps
/// none.
fn choose(
    input: &BuildInput,
    machine: &Machine,
    request: &Request,
    budget: u64,
    threads: NonZeroUsize,
) -> BuildPlan {
    let needs = |options: &BuildOptions, ledger| {
        build::needs(&input.sample, options, ledger, machine.pages)
    };
    let kept = planned(input, machine, request, budget, threads, &needs);
    if kept.holds() {
        return kept;
    }
    let given_back = |options: &BuildOptions, _| needs(options, 0);
    planned(input, machine, request, budget, threads, &given_back)
}

/// The plan of `input` on `threads` threads within `budget` with the holders `needs`
/// gives for its options and its ledger.
fn planned(
    input: &BuildInput,
    machine: &Machine,
    request: &Request,
    budget: u64,
    threads: NonZeroUsize,
    needs: &dyn Fn(&BuildOptions, u64) -> BuildNeeds,
) -> BuildPlan {
    let mut options = input.options;
    options.threads = threads;
    let ledger = everygraph_core::ledger_within(budget, threads.get(), FileBytes::NONE);
    let needs = needs(&options, ledger);
    let stages: Vec<Stage> = needs
        .stages
        .iter()
        .map(|s| {
            let mut holders: Vec<PlanHolder> = s.needs.iter().map(holder).collect();
            let rounding = machine.pages.most(s.arrays);
            holders.push(PlanHolder::exact("page rounding", rounding));
            // A build maps no graph file.
            Stage::new(s.name, holders, threads.get(), FileBytes::NONE)
        })
        .collect();
    BuildPlan {
        input: BuildInput {
            options,
            ..input.clone()
        },
        machine: *machine,
        request: request.clone(),
        budget,
        budget_from: request.memory.map_or(Origin::Default, |(_, from)| from),
        threads,
        all_need: None,
        stages,
        working: needs.working_bytes,
        rows: MappedRows::Keep,
        served: None,
        refusal: None,
    }
}

/// The planner's holder of what the build declares. Whether it grows with the nodes
/// alone is read of a call's holders only: a build's refusal names its largest holders.
fn holder(n: &BuildNeed) -> PlanHolder {
    PlanHolder {
        name: n.name,
        least: n.least,
        most: n.most,
        elastic: n.elastic,
        reclaimable: n.elastic,
        counted: false,
        before: false,
        each: None,
        per_node: false,
    }
}

/// The smallest budget, above `refused`, at which `plan_at` gives a plan that fits, or one
/// above it by less than a part in `parts` of itself: its stages at that budget hold no more.
/// The cut of a larger budget spills fewer rounds, and the rows the counting pass keeps are kept
/// only where they fit, so that once a budget fits every larger one does. It makes at most 128
/// plans, whatever they count: until one fits, each is at least twice as far as the one before.
fn smallest(refused: u64, parts: u64, plan_at: &dyn Fn(u64) -> BuildPlan) -> BuildPlan {
    let (mut low, mut high) = (refused, plan_at(refused.saturating_add(1)));
    while !high.holds() {
        low = high.budget;
        let further = low.saturating_add(low - refused);
        high = plan_at(high.peak_bytes().max(further));
    }
    while high.budget - low > 1.max(high.budget / parts) {
        let mid = plan_at(low + (high.budget - low) / 2);
        if mid.holds() {
            high = mid;
        } else {
            low = mid.budget;
        }
    }
    high
}

impl BuildPlan {
    /// Whether it is admitted.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.refusal.is_none()
    }

    /// Why not, when it does not fit.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        self.refusal.as_ref()
    }

    /// Whether its budget holds the least it needs.
    fn holds(&self) -> bool {
        self.peak_bytes() <= self.budget
    }

    /// The memory budget in bytes.
    #[must_use]
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// The threads to build on.
    #[must_use]
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }

    /// The most threads the build was asked for, or the physical cores: it runs on fewer
    /// only where its budget does not hold them.
    #[must_use]
    pub fn threads_asked(&self) -> NonZeroUsize {
        asked(&self.machine, &self.request)
    }

    /// On fewer threads than [asked](Self::threads_asked): a budget that holds all of them,
    /// when the plan knows it. It is the smallest before any work, and at most 0.1 % above it
    /// where the build has counted all; what it has not counted yet is as much as it can be.
    #[must_use]
    pub fn all_need(&self) -> Option<u64> {
        self.all_need
    }

    /// The build's options, on the plan's threads.
    #[must_use]
    pub fn options(&self) -> &BuildOptions {
        &self.input.options
    }

    /// The stages of the build in order, each with its holders.
    #[must_use]
    pub fn stages(&self) -> &[Stage] {
        &self.stages
    }

    /// The least the build needs: its largest stage as the plan counts it, each elastic
    /// holder and each holder of no bound at its least.
    #[must_use]
    pub fn peak_bytes(&self) -> u64 {
        self.stages.iter().map(|s| s.bytes).max().unwrap_or(0)
    }

    /// The most the build's own budget can hold: the budget less the memory outside the
    /// ledger, the limit of the budget the build is admitted into
    /// ([`admit`](Self::admit)).
    #[must_use]
    pub fn ledger(&self) -> u64 {
        everygraph_core::ledger_within(self.budget, self.threads.get(), FileBytes::NONE)
    }

    /// The bytes the plan counts for the build's own budget at the most: its largest
    /// stage in the ledger, each holder at its most, within [`ledger`](Self::ledger).
    /// A holder with no bound can take all the budget gives: before its input is read
    /// a build has such holders, and the plan counts the whole ledger, which an admitted
    /// build holds until its cut. It is what the peak of that budget measures
    /// (`docs/ux-contract.md` P-9), as [`Plan::run_bytes`](super::Plan::run_bytes) is
    /// for a call. Of a read that its graph file serves, it is what the opening of the
    /// graph held.
    #[must_use]
    pub fn run_bytes(&self) -> u64 {
        if let Some((held, _)) = self.served {
            return held;
        }
        let most = self.most_in_ledger(0);
        most.map_or(self.ledger(), |most| most.min(self.ledger()))
    }

    /// The most the stages from the `first` on hold in the ledger, each holder at its
    /// most; `None` when one has no bound.
    fn most_in_ledger(&self, first: usize) -> Option<u64> {
        // The memory outside the ledger is the last holder of a stage.
        let in_ledger = |s: &Stage| {
            let (_, ledger) = s.holders.split_last()?;
            ledger
                .iter()
                .try_fold(0, |sum: u64, h| Some(sum.saturating_add(h.most?)))
        };
        let mut stages = self.stages.iter().skip(first).map(in_ledger);
        stages.try_fold(0, |most, stage| Some(most.max(stage?)))
    }

    /// The plan of the same read when the graph file its build made serves it
    /// (`docs/api-sketch.md` § 2.7): every phase is kept and none runs (P-12), so it fits
    /// whatever its budget, and its figures are the lookup's, as those of a call that a
    /// kept result serves. They are exact: the `held` bytes that the opening of the
    /// graph held at the most, no scratch, and the `output` bytes of the file.
    #[must_use]
    pub fn served(&self, held: u64, output: u64) -> Self {
        let graph = PlanHolder::exact("graph indexes", held);
        Self {
            // The read's ledger counts no mapped file.
            stages: vec![Stage::new(
                OPENING,
                vec![graph],
                self.threads.get(),
                FileBytes::NONE,
            )],
            working: 0,
            served: Some((held, output)),
            refusal: None,
            ..self.clone()
        }
    }

    /// The most of the stages from the counting pass on: what the build holds from its
    /// cut.
    #[must_use]
    pub fn ahead_bytes(&self) -> u64 {
        self.stages
            .iter()
            .skip(1)
            .map(|s| s.bytes)
            .max()
            .unwrap_or(0)
    }

    /// Whether the build has a bound before its input is read: never, since its
    /// per-node state and its dictionary have none.
    #[must_use]
    pub fn bounded(&self) -> bool {
        self.stages.iter().all(|s| s.most().is_some())
    }

    /// The items it holds in memory: of the [`room`](Self::room) left for them, by the
    /// build's rule ([`everygraph_ingest::build::resident_bytes`]).
    fn resident(&self) -> u64 {
        build::resident_bytes(self.room())
    }

    /// What the budget leaves for the items beside the other holders of the stage that
    /// sorts them.
    fn room(&self) -> u64 {
        let ledger = self.ledger();
        let others = self
            .stages
            .iter()
            .filter(|s| s.holders.iter().any(|h| h.name == build::ITEMS))
            .map(|s| {
                // The memory outside the ledger is the last holder.
                s.holders.split_last().map_or(0, |(_, ledger)| {
                    total(
                        ledger
                            .iter()
                            .filter(|h| h.name != build::ITEMS)
                            .map(PlanHolder::planned),
                    )
                })
            })
            .max()
            .unwrap_or(0);
        ledger.saturating_sub(others)
    }

    /// Whether every item is held in memory: nothing is written but the output.
    fn in_memory(&self) -> bool {
        self.working <= self.resident()
    }

    /// The same build once it has read its input and collected its distinct identifiers,
    /// found as `read` gives: planned again within its budget to its cut, on the most of the
    /// threads that read the input whose least it holds, with the input's rows and its identifiers
    /// bounded. It fits, or it is the refusal at the checkpoint, with the two figures of a run that
    /// has a count ahead: the least that reaches its cut, on one thread and on all, and what is
    /// enough whatever the lengths of its lists, once the last of its types of node is read. At
    /// the cut the build is decided with the items of each node.
    #[must_use]
    pub fn identified(&self, read: &Identifiers<'_>) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let enough = || {
            let mut one = input.options;
            one.threads = NonZeroUsize::MIN;
            let needs = read.enough(&input.sample, &one)?;
            let needs = |_: &BuildOptions, _| needs.clone();
            let plan = planned(input, machine, request, self.budget, one.threads, &needs);
            Some(plan.peak_bytes())
        };
        // The rows the counting pass maps are kept past the cut only where the plan fits
        // with them.
        self.again(
            read.threads(),
            (NamedBudget::Identifiers, &enough),
            &|threads, budget| {
                let needs =
                    |options: &BuildOptions, ledger| read.needs(&input.sample, options, ledger);
                let kept = planned(input, machine, request, budget, threads, &needs);
                if kept.holds() {
                    return kept;
                }
                let given_back = |options: &BuildOptions, _| read.needs(&input.sample, options, 0);
                planned(input, machine, request, budget, threads, &given_back)
            },
        )
    }

    /// The build planned again by `plan_at` at a checkpoint that it reached on `threads`
    /// threads ([`decide`]). A budget it names passes the earlier checkpoints: this one
    /// passed them on some threads, and one thread needs no more there. Where neither a user
    /// nor the system's memory gave the budget, it is what the build is found to need.
    fn again(
        &self,
        threads: NonZeroUsize,
        (named, enough): (NamedBudget, &dyn Fn() -> Option<u64>),
        plan_at: &dyn Fn(NonZeroUsize, u64) -> Self,
    ) -> Self {
        let budget = if self.request.memory.is_none() && self.machine.memory.is_none() {
            smallest(self.budget - 1, u64::MAX, &|b| plan_at(threads, b)).budget
        } else {
            self.budget
        };
        let from = (threads, budget, self.all_need);
        decide(self.threads_asked(), from, (Some(named), enough), plan_at)
    }

    /// The same build at its cut, where it has counted what `cut` gives: planned again
    /// within its budget, on the most of its threads whose least it holds, with every
    /// holder exact and the cut of the items the build makes there. The rows its counting
    /// pass kept mapped are kept only when the plan fits with them on the threads that
    /// mapped them, else given back. It fits, or it is the refusal at the checkpoint, with
    /// the smallest budget on one thread, and one for all.
    #[must_use]
    pub fn counted(&self, cut: &Cut<'_>) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let threads = cut.resources().threads;
        let named = if cut.counts_all() {
            NamedBudget::Exact
        } else {
            NamedBudget::OutAdjacency
        };
        self.again(threads, (named, &|| None), &|on, budget| {
            let with = |rows| {
                let needs =
                    |options: &BuildOptions, ledger| cut.needs(options.threads.get(), ledger, rows);
                let plan = planned(input, machine, request, budget, on, &needs);
                BuildPlan { rows, ..plan }
            };
            Some(with(MappedRows::Keep))
                .filter(|kept| on >= threads && kept.holds())
                .unwrap_or_else(|| with(MappedRows::GiveBack))
        })
    }

    /// The same build at the cut of its transposition, its second checkpoint, where it has
    /// read the out-adjacency and counted what `cut` gives: the transposition planned
    /// again within the build's budget, on the most of its threads whose least it holds,
    /// every holder exact. It fits, or it is the refusal at the checkpoint, with the exact
    /// smallest budget on one thread, and one for all.
    #[must_use]
    pub fn transposed(&self, cut: &Transposition<'_>) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let threads = cut.resources().threads;
        self.again(threads, (NamedBudget::Exact, &|| None), &|on, budget| {
            let needs = |options: &BuildOptions, ledger| cut.needs(options.threads.get(), ledger);
            planned(input, machine, request, budget, on, &needs)
        })
    }

    /// Admits the build into `root`, the process's ledger, which already holds the
    /// process's part of the reserve: reserves at once the whole budget less that part,
    /// which the build's elastic holders use until its cut, where its [`Checkpoint`]
    /// lowers the claim to the plan of what it counted. A budget the caller gave above the
    /// ledger's limit raises the limit first. When the ledger does not have the
    /// claim, another graph or call took it since the plan was made: the build is planned
    /// again in what the ledger had left, and that plan is admitted, or is refused.
    ///
    /// # Errors
    ///
    /// The plan that is refused, before any work: this plan, or the plan of the same
    /// build in what the ledger has left.
    ///
    /// # Panics
    ///
    /// Never: a budget above the machine was refused when this plan was made, and the
    /// plan made again asks for no more.
    pub fn admit(&self, root: &Arc<Budget>) -> Result<(Self, Arc<Budget>), Box<Self>> {
        let mut plan = self.clone();
        // Each round plans in strictly less than the round before.
        loop {
            if plan.refusal.is_some() {
                return Err(Box::new(plan));
            }
            raise_to_given(root, plan.request.memory);
            match Budget::within(root, plan.ledger(), claim(plan.budget, plan.threads)) {
                Ok(budget) => return Ok((plan, Arc::new(budget))),
                Err(refused) => {
                    let room = refused.available.saturating_add(PROCESS_RESERVE);
                    let request = Request {
                        elsewhere: root.limit().saturating_sub(room),
                        room: Some(room.min(plan.budget.saturating_sub(1))),
                        ..plan.request.clone()
                    };
                    plan = build(&plan.input, &plan.machine, &request)
                        .expect("a budget this plan already had");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::{Memory, MemorySource, Rounding, SystemMemory};
    use everygraph_ingest::build::{Duplicates, GraphOptions, SelfLoops};
    use everygraph_ingest::text::{TextOptions, TextReader};

    use super::*;
    use crate::planner::{RefusedAt, StillNeeds, Way, WayNote};

    /// A plan of a build on `threads` threads within `budget`, on a machine of `total`
    /// bytes of memory: [`refusal`] reads its budget, its threads and its machine.
    fn at(threads: usize, budget: u64, total: Option<u64>) -> BuildPlan {
        let text = MemorySource::new(&b"1 2\n2 3\n"[..]);
        let reader =
            TextReader::open_within(text, &TextOptions::default(), &Memory::unlimited()).unwrap();
        let threads = NonZeroUsize::new(threads).unwrap();
        let graph = GraphOptions {
            directed: false,
            self_loops: SelfLoops::Drop,
            duplicates: Duplicates::Events,
        };
        let input = BuildInput {
            sample: Sample::new(&reader, 2, 1),
            options: BuildOptions::new(graph, threads),
        };
        let machine = Machine {
            cores: threads,
            hardware_threads: threads,
            memory: total.map(|t| SystemMemory::new(t, t, None, None)),
            storage: None,
            pages: Rounding::NONE,
        };
        choose(&input, &machine, &Request::default(), budget, threads)
    }

    /// The search for a budget ends, and finds the smallest, also where what a plan counts grows
    /// with its budget: here, up to 2^50 bytes, it is a byte more.
    #[test]
    fn the_search_for_a_budget_ends_whatever_a_plan_counts() {
        let plans = std::cell::Cell::new(0);
        let plan_at = |budget| {
            plans.set(plans.get() + 1);
            assert!(plans.get() <= 128, "no end after 128 plans");
            let mut plan = at(1, budget, None);
            for stage in &mut plan.stages {
                stage.bytes = budget.min(1 << 50) + u64::from(budget < 1 << 50);
            }
            plan
        };
        assert_eq!(smallest(1 << 20, u64::MAX, &plan_at).budget, 1 << 50);
    }

    /// The ways forward of a refusal (P-14, P-22), before any work and for each thing the
    /// budgets of a checkpoint can be, but where a count is ahead
    /// ([`a_refusal_with_the_lists_ahead_names_what_is_enough_first`]): the budget of one thread,
    /// then the one of all when
    /// the two round apart and the machine has it; a machine when this one has less than
    /// the budget of one thread. Only an exact budget is called the smallest. What it needs
    /// is before any work what all the threads need, else what one does; the budget of all
    /// is the one that the plans of the build found until there.
    #[test]
    fn the_ways_of_a_refusal_follow_what_its_budgets_are() {
        const GB: u64 = 1_000_000_000;
        let smallest = |threads| WayNote::Smallest {
            counted: true,
            threads,
        };
        for (named, then, on_one, together, for_all) in [
            (
                None,
                StillNeeds::PerNode,
                WayNote::Least(Some(1)),
                WayNote::Least(Some(4)),
                WayNote::LeastForAll(4),
            ),
            (
                Some(NamedBudget::OutAdjacency),
                StillNeeds::InAdjacency,
                WayNote::Least(Some(1)),
                WayNote::Least(Some(4)),
                WayNote::LeastForAll(4),
            ),
            (
                Some(NamedBudget::Exact),
                StillNeeds::Nothing,
                smallest(Some(1)),
                smallest(None),
                WayNote::ForAll(4),
            ),
        ] {
            let exact = named == Some(NamedBudget::Exact);
            let of = |earlier: Option<u64>, total, all: u64, one: u64| {
                let plan = BuildPlan {
                    all_need: earlier,
                    ..at(4, GB, total)
                };
                refusal(&plan, &at(4, all, None), &at(1, one, None), named, None)
            };
            let on_one = Way::budget(2 * GB, on_one).then(then);
            let for_all = |bytes| Way::budget(bytes, for_all);
            for (earlier, total, ways) in [
                (None, None, vec![on_one.clone(), for_all(3 * GB)]),
                (Some(4 * GB), None, vec![on_one.clone(), for_all(4 * GB)]),
                (None, Some(3 * GB), vec![on_one.clone(), for_all(3 * GB)]),
                (None, Some(3 * GB - 1), vec![on_one.clone()]),
                (None, Some(2 * GB), vec![on_one.clone()]),
                (
                    None,
                    Some(2 * GB - 1),
                    vec![Way::machine(2 * GB, WayNote::None)],
                ),
            ] {
                let what = format!("{named:?}: {earlier:?} of {total:?}");
                let r = of(earlier, total, 3 * GB, 2 * GB);
                assert_eq!(r.ways_forward, ways, "{what}");
                assert_eq!(r.when == RefusedAt::Before, named.is_none(), "{what}");
                let s = r.shortfall.unwrap();
                assert_eq!((s.named, s.budget_bytes), (named, GB), "{what}");
                assert_eq!(s.threads, if named.is_some() { 1 } else { 4 }, "{what}");
                assert_eq!(s.smallest_budget_bytes, exact.then_some(2 * GB), "{what}");
                assert_eq!(s.parts.is_some(), named.is_none(), "{what}");
                assert_eq!(s.needs_bytes == 2 * GB, named.is_some(), "{what}");
                assert_eq!(
                    s.beyond_machine,
                    total.is_some_and(|t| t < 2 * GB),
                    "{what}"
                );
            }
            // The two round to one: one way.
            for (all, one) in [(3 * GB, 3 * GB - 1_000), (2 * GB, 2 * GB + 1)] {
                let bytes = if exact { one } else { all.max(one) };
                assert_eq!(
                    of(None, None, all, one).ways_forward,
                    [Way::budget(bytes, together).then(then)],
                    "{named:?}: {all} {one}"
                );
            }
        }
    }

    /// Once its identifiers are read, a build names what is enough whatever its lists, first, then
    /// the least that reaches its cut, each on one thread, where the machine has it and it rounds to
    /// a value of its own (P-22); where a type of node is still to be read, nothing is enough. None
    /// is called the smallest.
    #[test]
    fn a_refusal_with_the_lists_ahead_names_what_is_enough_first() {
        const GB: u64 = 1_000_000_000;
        let [lists, types] = ["the largest lists", "the next type of node"].map(Some);
        let enough = |bytes| Way::budget(bytes, WayNote::Enough(lists));
        let least = |left| Way::budget(2 * GB, WayNote::AtLeast(left));
        for (most, total, ways) in [
            (Some(5 * GB), None, vec![enough(5 * GB), least(lists)]),
            (Some(5 * GB), Some(5 * GB - 1), vec![least(lists)]),
            (Some(2 * GB), None, vec![enough(2 * GB)]),
            (
                Some(5 * GB),
                Some(2 * GB - 1),
                vec![
                    Way::machine(5 * GB, WayNote::Enough(lists)),
                    Way::machine(2 * GB, WayNote::AtLeast(lists)),
                ],
            ),
            (None, None, vec![least(types)]),
        ] {
            let plan = at(4, GB, total);
            let (all, one) = (at(4, 3 * GB, None), at(1, 2 * GB, None));
            let r = refusal(&plan, &all, &one, Some(NamedBudget::Identifiers), most);
            let what = format!("{most:?} of {total:?}");
            assert_eq!(r.ways_forward, ways, "{what}");
            assert_eq!(r.when, RefusedAt::Checkpoint, "{what}");
            let s = r.shortfall.unwrap();
            assert_eq!((s.needs_bytes, s.at_most_bytes), (2 * GB, most), "{what}");
            assert_eq!(s.smallest_budget_bytes, None, "{what}");
        }
    }
}
