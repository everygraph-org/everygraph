// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a build (ADR 0031, step 1; `docs/ux-contract.md` § 3): a text edge list
//! to a graph, planned through the same stages and holders as every call. The holders are
//! the build's own (`everygraph_ingest::build::needs`), from a sample of the input: their
//! basis is `sampled`. The per-node state and the identifier dictionary have no bound
//! before the input is read, so a build is never [bounded](BuildPlan::bounded) before
//! it. Their least is that of the sample's distinct identifiers, which are no more than
//! the input's: a build is refused before any work when a stage at its least does not
//! fit, since its cut would refuse it, and an admitted build takes its whole budget,
//! which its elastic holders (the dictionary, the items) use. Once it has read its input
//! and collected its distinct identifiers, before it builds their dictionary, it is
//! planned again with what the read found ([`BuildPlan::identified`]): it goes on with its
//! claim whole, or it is refused there with a budget that reaches its cut. That plan
//! rests on the identifiers' hashes: their count may be a sketch's likelihood bound, and
//! the dictionary's passes take them where their hashes likely put them. Identifiers
//! chosen against the hash can break it: when the dictionary then fails on its budget,
//! the build is planned again with what holds whatever the identifiers, every one read
//! wherever it falls, and refused with a budget for that. Its cut
//! is its checkpoint (P-22): there it has counted the input's distinct identifiers and
//! the items of each node, and it is planned again with them ([`BuildPlan::counted`]): it
//! goes on, its claim lowered to the plan of what it counted, or it is refused there with
//! the exact smallest budget ([`Checkpoint`]). The transposition that writes the in-adjacency of a
//! directed graph counts its own items once the out-adjacency is written: its cut is a
//! second checkpoint ([`BuildPlan::transposed`]), where the claim is lowered or the build
//! is refused with the exact smallest budget; until then the build keeps its claim, and a
//! refusal at the first cut names the least the out-adjacency needs.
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
use super::{Machine, NamedBudget, OPENING, Origin, PlanHolder, Refusal, Request, Stage, total};
pub use checkpoint::Checkpoint;
use refusal::{refusal, refused_at_cut};

/// The name of a build: its plan's `operation` and its refusal's `step`.
const INGEST: &str = "ingest";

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
    /// Bytes of the input, as it is stored.
    pub input_bytes: u64,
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
    stages: Vec<Stage>,
    working: u64,
    entries: u64,
    /// What the build does at its cut with the rows it kept mapped.
    rows: MappedRows,
    /// What its read found, once it has read its input.
    read: Option<Identifiers>,
    /// Of a read that its graph file serves ([`BuildPlan::served`]): the bytes the
    /// opening of the graph held, and the bytes of the file.
    served: Option<(u64, u64)>,
    refusal: Option<Refusal>,
}

/// Plans the build of `input` (module documentation) on at most the threads asked, or
/// the physical cores: threads fall, as a call's do, only when the plan does not fit on
/// more (each thread reads a block of its own), unless the threads are forced. A plan
/// whose stages do not fit at their least on one thread is refused, naming the least of
/// the whole build on the threads asked and its least on one thread (P-14).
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
    let first = most_threads(machine, request);
    let budget = match (request.memory, machine.memory) {
        (Some((bytes, _)), Some(m)) if bytes > m.total() => {
            return Err(Box::new(too_much(INGEST, bytes, &m, first.get())));
        }
        (Some((bytes, _)), _) => bytes,
        (None, Some(m)) => m.default_budget(first.get()),
        // Where the system reports no memory figure, the default is the least the build
        // needs on its threads: it is admitted there, and its cut decides it.
        (None, None) => least(input, machine, request, first).peak_bytes(),
    };
    let budget = request.room.map_or(budget, |room| budget.min(room));
    let full = choose(input, machine, request, budget, first);
    let mut plan = full.clone();
    if request.force.threads.is_none() {
        let mut t = first.get();
        while plan.peak_bytes() > budget && t > 1 {
            t -= 1;
            let threads = NonZeroUsize::new(t).unwrap_or(NonZeroUsize::MIN);
            plan = choose(input, machine, request, budget, threads);
        }
    }
    if plan.peak_bytes() > budget {
        let all = least(input, machine, request, first);
        let one = least(input, machine, request, NonZeroUsize::MIN);
        plan = full;
        plan.refusal = Some(refusal(&plan, &all, &one));
    }
    Ok(plan)
}

/// The threads a build is asked for: those forced, else the most the request allows, or
/// the physical cores.
fn most_threads(machine: &Machine, request: &Request) -> NonZeroUsize {
    request
        .force
        .threads
        .unwrap_or_else(|| request.threads.map_or(machine.cores, |(cap, _)| cap))
}

/// The plan of `input` on `threads` threads at the least it needs, the smallest budget
/// it is admitted in: its holders with no mapped rows, which no budget below it keeps.
fn least(
    input: &BuildInput,
    machine: &Machine,
    request: &Request,
    threads: NonZeroUsize,
) -> BuildPlan {
    let peak = choose(input, machine, request, 0, threads).peak_bytes();
    choose(input, machine, request, peak, threads)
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
    let needs = |options: &BuildOptions, ledger| build::needs(&input.sample, options, ledger);
    let kept = planned(input, machine, request, budget, threads, &needs);
    if kept.peak_bytes() <= budget {
        return kept;
    }
    let given_back = |options: &BuildOptions, _| build::needs(&input.sample, options, 0);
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
        stages,
        working: needs.working_bytes,
        entries: needs.entries,
        rows: MappedRows::Keep,
        read: None,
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

/// The smallest budget, above `refused`, at which `plan_at` gives a plan that fits: its
/// stages at that budget hold no more. About two times log2 of the range cuts. The cut
/// of a larger budget spills fewer rounds, and the rows the counting pass keeps are kept
/// only where they fit, so that once a budget fits every larger one does.
fn smallest(refused: u64, plan_at: &dyn Fn(u64) -> BuildPlan) -> BuildPlan {
    let fits = |plan: &BuildPlan| plan.peak_bytes() <= plan.budget;
    let mut high = plan_at(refused.saturating_add(1));
    while !fits(&high) {
        high = plan_at(high.peak_bytes().max(high.budget.saturating_add(1)));
    }
    let mut low = refused;
    while high.budget - low > 1 {
        let mid = plan_at(low + (high.budget - low) / 2);
        if fits(&mid) {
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

    /// The items it spills to scratch files.
    fn scratch_bytes(&self) -> u64 {
        self.working.saturating_sub(self.resident())
    }

    /// The same build once it has read its input and collected its distinct identifiers,
    /// found as `read` gives: planned again on its threads within its budget, with the
    /// input's rows and its identifiers bounded, its items still at their least. It fits,
    /// or it is the refusal at the checkpoint, with the least that reaches its cut on its
    /// threads and on one thread, not called the smallest: at the cut the build is
    /// decided with the items of each node.
    #[must_use]
    pub fn identified(&self, read: &Identifiers) -> Self {
        let plan_at = |threads, budget| self.read_at(read, threads, budget);
        let mut plan = plan_at(self.threads, self.budget);
        if plan.peak_bytes() > self.budget {
            let all = smallest(self.budget, &|b| plan_at(self.threads, b));
            let one = match self.threads {
                NonZeroUsize::MIN => all.clone(),
                _ => plan_at(NonZeroUsize::MIN, self.floor_one(read)),
            };
            plan.refusal = Some(refused_at_cut(
                &plan,
                &all,
                &one,
                (NamedBudget::Identifiers, true),
            ));
        }
        plan.read = Some(*read);
        plan
    }

    /// The plan of the build with what its read found, `read`, on `threads` threads
    /// within `budget`. The rows the counting pass maps are kept past the cut only where
    /// the plan fits with them.
    fn read_at(&self, read: &Identifiers, threads: NonZeroUsize, budget: u64) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let needs = |options: &BuildOptions, ledger| read.needs(&input.sample, options, ledger);
        let kept = planned(input, machine, request, budget, threads, &needs);
        if kept.peak_bytes() <= budget {
            return kept;
        }
        let given_back = |options: &BuildOptions, _| read.needs(&input.sample, options, 0);
        planned(input, machine, request, budget, threads, &given_back)
    }

    /// The smallest budget on one thread at which the build passes its checkpoints up to
    /// its cut: it is admitted before any work, and fits what its read found, `read`.
    /// A way forward on one thread from a later checkpoint is at least this.
    fn floor_one(&self, read: &Identifiers) -> u64 {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let first = least(input, machine, request, NonZeroUsize::MIN).budget;
        let at = |b| self.read_at(read, NonZeroUsize::MIN, b);
        smallest(first.saturating_sub(1), &at).budget
    }

    /// [`floor_one`](Self::floor_one) with what the read found, or before the read.
    fn first_one(&self) -> u64 {
        self.read.as_ref().map_or_else(
            || least(&self.input, &self.machine, &self.request, NonZeroUsize::MIN).budget,
            |read| self.floor_one(read),
        )
    }

    /// The same build at its cut, where it has counted what `cut` gives: planned again on
    /// its threads within its budget, with every holder exact and the cut of the items
    /// the build makes there. The rows its counting pass kept mapped are kept only when
    /// the plan fits with them, else given back. It fits, or it is
    /// the refusal at the checkpoint, with the smallest budget on its threads and on one
    /// thread.
    #[must_use]
    pub fn counted(&self, cut: &Cut<'_>) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let plan_at = |threads: NonZeroUsize, budget| {
            let with = |rows| {
                let needs =
                    |options: &BuildOptions, ledger| cut.needs(options.threads.get(), ledger, rows);
                let mut plan = planned(input, machine, request, budget, threads, &needs);
                plan.rows = rows;
                plan
            };
            let kept = with(MappedRows::Keep);
            if kept.peak_bytes() <= budget {
                kept
            } else {
                with(MappedRows::GiveBack)
            }
        };
        let mut plan = plan_at(self.threads, self.budget);
        if plan.peak_bytes() > self.budget {
            let all = smallest(self.budget, &|b| plan_at(self.threads, b));
            // A way forward passes the earlier checkpoints too.
            let one = match self.threads {
                NonZeroUsize::MIN => all.clone(),
                _ => {
                    let first = self.first_one();
                    smallest(first.saturating_sub(1), &|b| plan_at(NonZeroUsize::MIN, b))
                }
            };
            // The dictionary's working set is known only in the room it was built in:
            // where the least on one thread rests on it, that least is a budget that
            // works, not the smallest.
            let first = one.stages.first().map_or(0, |s| s.bytes);
            let room = first == one.budget && one.stages.iter().skip(1).all(|s| s.bytes < first);
            let named = if cut.in_adjacency() {
                NamedBudget::OutAdjacency
            } else {
                NamedBudget::Exact
            };
            plan.refusal = Some(refused_at_cut(&plan, &all, &one, (named, !room)));
        }
        plan
    }

    /// The same build at the cut of its transposition, its second checkpoint, where it has
    /// read the out-adjacency and counted what `cut` gives: the transposition planned
    /// again on the build's threads within its budget, every holder exact. It fits, or it
    /// is the refusal at the checkpoint, with the exact smallest budget on its threads and
    /// on one thread. The out-adjacency, which fit this budget, fits every larger one, and
    /// on one thread it needs no more than on more: where the transposition fits this
    /// budget on one thread, this budget is the way on one thread, not called the
    /// smallest.
    #[must_use]
    pub fn transposed(&self, cut: &Transposition<'_>) -> Self {
        let (input, machine, request) = (&self.input, &self.machine, &self.request);
        let plan_at = |threads: NonZeroUsize, budget| {
            let needs = |options: &BuildOptions, ledger| cut.needs(options.threads.get(), ledger);
            planned(input, machine, request, budget, threads, &needs)
        };
        let mut plan = plan_at(self.threads, self.budget);
        if plan.peak_bytes() > self.budget {
            let all = smallest(self.budget, &|b| plan_at(self.threads, b));
            let (one, one_smallest) = match self.threads {
                NonZeroUsize::MIN => (all.clone(), true),
                _ => {
                    let first = self.first_one();
                    let alone =
                        smallest(first.saturating_sub(1), &|b| plan_at(NonZeroUsize::MIN, b));
                    if alone.budget > self.budget {
                        (alone, true)
                    } else {
                        (plan_at(NonZeroUsize::MIN, self.budget), false)
                    }
                }
            };
            plan.refusal = Some(refused_at_cut(
                &plan,
                &all,
                &one,
                (NamedBudget::Exact, one_smallest),
            ));
        }
        plan
    }

    /// The claim of the build on the process's ledger while the plan grants it `granted`
    /// bytes: its budget until its cut, and from there what is [ahead](Self::ahead_bytes).
    fn claim(&self, granted: u64) -> Claim {
        super::admit::claim([granted; 2], 0, self.threads, FileBytes::NONE)
    }

    /// Admits the build into `root`, the process's ledger, which already holds the
    /// process's part of the reserve: reserves at once the whole budget less that part,
    /// which the build's elastic holders use until its cut, where its [`Checkpoint`]
    /// lowers the claim to the plan of what it counted. A budget the caller asked for above the
    /// ledger's limit raises the limit first (P-17). When the ledger does not have the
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
            if let Some((asked, _)) = plan.request.memory {
                root.raise_to(asked);
            }
            match Budget::within(root, plan.ledger(), plan.claim(plan.budget)) {
                Ok(budget) => return Ok((plan, Arc::new(budget))),
                Err(refused) => {
                    let room = refused.available.saturating_add(PROCESS_RESERVE);
                    // A build's plan reads no page cache: what the ledger holds
                    // elsewhere changes its room alone.
                    let request = Request {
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
    use crate::planner::{Change, RefusedAt, StillNeeds, Way, WayNote};

    /// A plan of a build on `threads` threads within `budget`, on a machine of `total`
    /// bytes of memory: `refused_at_cut` reads its budget, its threads and its machine.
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

    /// The ways forward of a refusal at a checkpoint (P-14, P-22), on each side of every
    /// rule and for each thing the budgets can be ([`Named`]): one way on the build's
    /// threads when it is on one thread or when the budgets of one thread and of all
    /// round to one; else one thread first, with its budget when the budget given is
    /// below it, and the budget for all when the machine has it; a machine when this one
    /// has less than the budget of one thread. Only an exact budget is called the
    /// smallest, on one thread only when it is the smallest there, and only an exact
    /// refusal names a smallest budget.
    #[test]
    fn the_ways_of_a_refusal_at_a_checkpoint_follow_what_its_budgets_are() {
        const GB: u64 = 1_000_000_000;
        let budget =
            |bytes: u64, note: WayNote, then: StillNeeds| Way::budget(bytes, note).then(then);
        let on_one = |memory: Option<u64>, least: u64, note: WayNote, then: StillNeeds| Way {
            change: Change::Budget {
                memory,
                threads: Some(NonZeroUsize::MIN),
            },
            note,
            then,
            needs_bytes: Some(least),
        };
        let smallest = |threads| WayNote::Smallest {
            counted: true,
            threads,
        };
        for (named, then) in [
            (NamedBudget::Exact, StillNeeds::Nothing),
            (NamedBudget::OutAdjacency, StillNeeds::InAdjacency),
            (NamedBudget::Identifiers, StillNeeds::Items),
        ] {
            for one_smallest in [true, false] {
                let what = format!("{named:?}, smallest on one thread: {one_smallest}");
                let refused = |plan: &BuildPlan, all: u64, one: (usize, u64)| {
                    let (all, one) = (at(4, all, None), at(one.0, one.1, None));
                    let r = refused_at_cut(plan, &all, &one, (named, one_smallest));
                    assert_eq!(r.when, RefusedAt::Checkpoint, "{what}");
                    let s = r.shortfall.clone().unwrap();
                    assert_eq!(
                        (s.needs_bytes, s.named),
                        (all.budget, Some(named)),
                        "{what}"
                    );
                    assert_eq!((s.threads, s.budget_bytes), (4, plan.budget), "{what}");
                    let exact = (named == NamedBudget::Exact).then_some(all.budget);
                    assert_eq!(s.smallest_budget_bytes, exact, "{what}");
                    assert_eq!(s.parts, None, "{what}");
                    (r.ways_forward, s.beyond_machine)
                };
                // The words of one way on the build's threads, of one thread within the
                // budget given and above it, and of all the threads after one.
                let (together, within, above, for_all) = match (named, one_smallest) {
                    (NamedBudget::Exact, true) => (
                        smallest(None),
                        WayNote::SmallestOnOne(2 * GB),
                        smallest(Some(1)),
                        WayNote::ForAll(4),
                    ),
                    (NamedBudget::Exact, false) => (
                        smallest(None),
                        WayNote::WorksOnOne(2 * GB),
                        WayNote::Works(1),
                        WayNote::ForAll(4),
                    ),
                    (NamedBudget::OutAdjacency, _) => (
                        WayNote::Least(Some(4)),
                        WayNote::LeastOnOne(2 * GB),
                        WayNote::Least(Some(1)),
                        WayNote::LeastForAll(4),
                    ),
                    (NamedBudget::Identifiers, _) => (
                        WayNote::Works(4),
                        WayNote::WorksOnOne(2 * GB),
                        WayNote::Works(1),
                        WayNote::ForAll(4),
                    ),
                };
                // One thread needs 2 GB and all four 3 GB: budgets that round apart.
                let apart = |given: u64, total: Option<u64>| {
                    refused(&at(4, given, total), 3 * GB, (1, 2 * GB))
                };
                let within = on_one(None, 2 * GB, within, then);
                let above = on_one(Some(2 * GB), 2 * GB, above, then);
                let for_all = budget(3 * GB, for_all, StillNeeds::Nothing);
                for (given, total, ways) in [
                    (GB, None, vec![above.clone(), for_all.clone()]),
                    (2 * GB - 1, None, vec![above.clone(), for_all.clone()]),
                    (2 * GB, None, vec![within.clone(), for_all.clone()]),
                    (3 * GB - 1, None, vec![within.clone(), for_all.clone()]),
                    (GB, Some(3 * GB), vec![above.clone(), for_all.clone()]),
                    (GB, Some(3 * GB - 1), vec![above.clone()]),
                    (2 * GB, Some(3 * GB - 1), vec![within.clone()]),
                    (GB, Some(2 * GB), vec![above.clone()]),
                ] {
                    assert_eq!(
                        apart(given, total),
                        (ways, false),
                        "{what}: {given} of {total:?}"
                    );
                }
                // A machine with less than one thread needs.
                let machine = vec![Way::machine(2 * GB)];
                assert_eq!(apart(GB, Some(2 * GB - 1)), (machine, true), "{what}");
                // One way on the build's threads: the budgets of one thread and of all
                // round to one, or the build is on one thread.
                let one_way = vec![budget(3 * GB, together, then)];
                let near = refused(&at(4, GB, None), 3 * GB, (1, 3 * GB - 1_000));
                assert_eq!(near, (one_way.clone(), false), "{what}");
                let alone = refused(&at(4, GB, None), 3 * GB, (4, 2 * GB));
                assert_eq!(alone, (one_way, false), "{what}");
            }
        }
    }
}
