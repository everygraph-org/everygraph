// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a call on given threads within a given budget, before the refusal.

use std::num::NonZeroUsize;

use everygraph_core::{AccessHint, FileBytes, ReadMode};
use everygraph_kernels::edge_map::{Compressed, Settings};
use everygraph_kernels::operation::{
    Access, Call, Needs, Regime, Representation, Shape, Times, Usage,
};

use super::cost;
use super::read_mode::{ReadWhy, Resident, files, in_place, page_cache, read_mode};
use super::{
    Estimate, GraphFacts, Machine, OPENING, Origin, Phase, Plan, PlanHolder, RESULT, Request,
    RunCounts, Stage, Tier, advice, total,
};
use crate::represent::{self, DERIVED, Derived};

/// Where a plan takes a representation from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supply {
    /// The graph file holds it.
    File,
    /// The session kept it from an earlier call.
    Held,
    /// The run builds it first, and the session keeps it.
    Build,
}

/// Each derived representation that a plan reads, with where it takes it from, in the
/// order of the declarations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Supplies(Vec<(Representation, Supply)>);

impl Supplies {
    /// Where it takes `rep` from; `None` for one it does not read.
    pub(super) fn get(&self, rep: Representation) -> Option<Supply> {
        let (_, supply) = self.0.iter().find(|(r, _)| *r == rep)?;
        Some(*supply)
    }

    /// Whether it reads none.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each with its declaration.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&'static Derived, Supply)> + '_ {
        let declared = |&(rep, supply)| Some((represent::derived(rep)?, supply));
        self.0.iter().filter_map(declared)
    }
}

/// Where a run on `tier` of a call that `needs` what it says on `graph` takes the derived
/// representations from, when the session keeps what `held` says. It reads what it needs,
/// and what a representation it builds is built from: from the file, else from the
/// session, else by a build. It reads what it reads only when it is there, from the file,
/// or built for the call alone when the session does not keep it and what it is built from
/// is supplied. A run on the raw tier needs the raw copy.
fn supplies(
    needs: &Needs,
    graph: &GraphFacts,
    tier: Tier,
    held: &dyn Fn(Representation) -> bool,
) -> Supplies {
    let declared = || {
        let all = DERIVED.iter();
        all.filter(|d| graph.directed || d.rep == Representation::Raw)
    };
    let in_file = |d: &Derived| (d.in_file)(graph).is_some();
    let mut required = Vec::new();
    if tier == Tier::Raw {
        required.push(Representation::Raw);
    }
    for d in declared().rev() {
        if needs.get(d.rep) == Usage::Needs {
            required.push(d.rep);
        }
        if required.contains(&d.rep) && !in_file(d) && !held(d.rep) {
            required.extend(d.from);
        }
    }
    let mut supplies = Supplies::default();
    for d in declared() {
        let needed = required.contains(&d.rep);
        let supply = if in_file(d) && (needed || needs.reads(d.rep)) {
            Some(Supply::File)
        } else if needed {
            Some(if held(d.rep) {
                Supply::Held
            } else {
                Supply::Build
            })
        } else if needs.reads(d.rep)
            && d.kept.is_none()
            && d.from.iter().all(|&rep| supplies.get(rep).is_some())
        {
            Some(Supply::Build)
        } else {
            None
        };
        supplies.0.extend(supply.map(|s| (d.rep, s)));
    }
    supplies
}

/// Whether a run reads what its session keeps of `rep`: what its `supplies` take from the
/// session. A kept result is served without them.
pub(super) fn reads_kept(kept_result: bool, supplies: &Supplies, rep: Representation) -> bool {
    !kept_result && supplies.get(rep) == Some(Supply::Held)
}

/// The stages of a run in the ledger, in order, each with what it holds.
type Stages = Vec<(&'static str, Vec<PlanHolder>)>;

/// A plan on the streamed regime.
struct Stream {
    cost: cost::Cost,
    /// Its readers' window.
    window: usize,
    stages: Stages,
    /// What the session keeps that the run drops first.
    drops: Vec<Representation>,
    /// How it reads the data part.
    mode: ReadMode,
    /// What it holds of the graph file through the system.
    files: FileBytes,
    /// What is left of the budget once its reserve is out.
    budget: u64,
}

/// The plan of `call` on `threads` threads within `budget`, before the refusal. Its steps
/// are the module's decisions, in order: what the call needs and where it takes it from
/// ([`Choice::new`]), what a run costs on each tier ([`Choice::cost`]), the decode tier
/// ([`Choice::tier`]), the stages in the ledger ([`Choice::stages`]), the plan on a
/// stream and its read mode ([`Choice::stream`]), the regime ([`Choice::regime`]), how the
/// run reads ([`Choice::settings`], [`Choice::resident`], the advice) and its phases
/// ([`Choice::phases`]). `short` says that no plan fits on the fewest threads the call
/// takes: a stream then reads direct when the budget does not hold it through the page
/// cache.
pub(super) fn choose(
    call: &Call,
    graph: &GraphFacts,
    machine: &Machine,
    request: &Request,
    budget: u64,
    threads: NonZeroUsize,
    short: bool,
) -> Plan {
    let c = Choice::new(call, graph, machine, request, budget, threads, short);
    let (compressed, raw) = (c.cost(Tier::Compressed), c.cost(Tier::Raw));
    let tier = c.tier(&raw, &compressed);
    let cost = if tier == Tier::Raw { raw } else { compressed };
    let (stages, drops) = c.stages(tier, &cost, c.budget);
    let stream = c.stream(tier, &cost);
    let regime = c.regime(tier, &cost, &stages, stream.as_ref().map(|(s, _)| s));
    let (cost, window, stages, drops, files, read_mode, read_why) = match stream {
        Some((s, why)) if regime == Regime::Streamed => {
            (s.cost, s.window, s.stages, s.drops, s.files, s.mode, why)
        }
        _ => {
            let (mode, why) = in_place(graph);
            (cost, 0, stages, drops, c.files, mode, why)
        }
    };
    let settings = c.settings(regime, window, &cost);
    let resident = c.resident(regime, tier, &cost, &stages);
    let advice = request.force.advice.unwrap_or(match tier {
        Tier::Raw => AccessHint::Normal,
        Tier::Compressed => advice(false, regime, cost.data, c.room(&stages)),
    });
    let phases = c.phases(tier, &cost, advice);
    // The process holds memory no ledger counts (P-21): each stage holds a reserve of its
    // own, so that a plan's peak is what the process holds.
    let reserve = everygraph_core::reserve(threads.get(), files, ledger(&stages));
    let run = run_bytes(&stages);
    let stages = stages
        .into_iter()
        .map(|(name, holders)| Stage::new(name, holders, threads.get(), files))
        .collect();
    let stored = call.result(shape(graph)).stored;
    Plan {
        call: call.clone(),
        needs: c.needs,
        stored,
        graph: graph.clone(),
        machine: *machine,
        request: request.clone(),
        budget: c.whole,
        files,
        reserve,
        budget_from: Origin::Default,
        threads,
        threads_from: Origin::Default,
        regime,
        tier,
        supplies: c.supplies_on(tier),
        drops,
        settings,
        window,
        read_mode,
        read_why,
        resident,
        cost,
        stages,
        run,
        phases,
        refusal: None,
        measured: None,
    }
}

/// What every step of [`choose`] reads: the call, what is known of the graph and the
/// machine, what was asked, and what follows from them before any choice.
struct Choice<'a> {
    call: &'a Call,
    graph: &'a GraphFacts,
    machine: &'a Machine,
    request: &'a Request,
    threads: NonZeroUsize,
    /// Whether no plan fits on the fewest threads ([`choose`]).
    short: bool,
    /// The budget asked for.
    whole: u64,
    /// What a plan that reads the edges in place holds of the file ([`holds`]).
    files: FileBytes,
    /// What is left of the budget once that plan's reserve is out: every choice but a
    /// stream's is made in this.
    budget: u64,
    needs: Needs,
    /// Where a run on the compressed lists takes each representation from.
    supplies: Supplies,
}

impl<'a> Choice<'a> {
    /// What the call needs and where it takes it from, in what the budget leaves.
    fn new(
        call: &'a Call,
        graph: &'a GraphFacts,
        machine: &'a Machine,
        request: &'a Request,
        budget: u64,
        threads: NonZeroUsize,
        short: bool,
    ) -> Self {
        // The process holds memory no ledger counts: the reserve comes out of the budget
        // first, and every choice is made in what is left (P-21).
        let files = holds(call, graph, request, ReadMode::Mapped);
        let (whole, budget) = (
            budget,
            everygraph_core::ledger_within(budget, threads.get(), files),
        );
        let needs = call.needs(graph.directed).unwrap_or(Needs::OUT);
        let held = |rep| usable(request, rep);
        let supplies = supplies(&needs, graph, Tier::Compressed, &held);
        Self {
            call,
            graph,
            machine,
            request,
            threads,
            short,
            whole,
            files,
            budget,
            needs,
            supplies,
        }
    }

    /// What the run counted at its checkpoint, when it is under way.
    fn counted(&self) -> Option<&'a RunCounts> {
        self.request.counted.as_ref()
    }

    /// Where a run on `tier` takes each representation from.
    fn supplies_on(&self, tier: Tier) -> Supplies {
        let held = |rep| usable(self.request, rep);
        supplies(&self.needs, self.graph, tier, &held)
    }

    /// Whether a run on `tier` reads what the session keeps of `rep`; the rest counts
    /// beside the run when it fits, and is dropped first when it does not or is of
    /// another graph.
    fn uses(&self, tier: Tier, rep: Representation) -> bool {
        reads_kept(self.graph.kept, &self.supplies_on(tier), rep)
    }

    /// What a run on `tier` costs.
    fn cost(&self, tier: Tier) -> cost::Cost {
        let on = cost::On {
            graph: self.graph,
            threads: self.threads,
            tier,
            pages: self.machine.pages,
            counted: self.counted().map(|c| c.holders.as_slice()),
        };
        let mut cost = cost::Cost::of(self.call, &self.needs, &on, &self.supplies_on(tier));
        // What the run reads of what the session keeps holds what the session holds,
        // not what the graph's counts say: statistics that lie do not change it.
        for h in self
            .request
            .held
            .iter()
            .filter(|h| h.usable && self.uses(tier, h.rep))
        {
            let name = represent::kept(h.rep).holds;
            for (_, read) in cost.held.iter_mut().filter(|(rep, _)| *rep == h.rep) {
                *read = PlanHolder::exact(name, h.bytes);
            }
            // The stages that build another representation from it hold it too (the
            // projection, merged from the kept in-lists).
            let beside = cost.builds.iter_mut().flat_map(|b| b.holds.iter_mut());
            for hold in beside.filter(|hold| hold.name == name) {
                *hold = PlanHolder::exact(name, h.bytes);
            }
        }
        cost
    }

    /// The decode tier. The raw copy holds the out-lists only: a run that reads the
    /// in-lists or the projection, or builds them, reads the compressed lists. It is in
    /// memory: a forced stream reads the compressed lists too. A copy the session keeps is
    /// read when the plan on it fits. When neither plan fits, the plan is the one that
    /// needs less: its refusal names the smallest budget. A kept result reads no copy.
    fn tier(&self, raw: &cost::Cost, compressed: &cost::Cost) -> Tier {
        self.request.force.tier.unwrap_or_else(|| {
            let reads = !self.graph.kept
                && usable(self.request, Representation::Raw)
                && self.needs.reads(Representation::Raw)
                && self.request.force.regime != Some(Regime::Streamed)
                && self.supplies.is_empty()
                && cost::raw_fits(self.graph);
            let on_copy = reads && {
                let on = |tier, cost| ledger(&self.stages(tier, cost, self.budget).0);
                let (copy, lists) = (on(Tier::Raw, raw), on(Tier::Compressed, compressed));
                copy <= self.budget || (lists > self.budget && copy < lists)
            };
            if on_copy { Tier::Raw } else { Tier::Compressed }
        })
    }

    /// The stages of a run of `cost` on `tier`, in the ledger, which has `budget`, and
    /// what the session keeps that the run drops first.
    fn stages(&self, tier: Tier, cost: &cost::Cost, budget: u64) -> (Stages, Vec<Representation>) {
        let mut stages = self.run_stages(cost);
        let (beside, drops) = self.keep_beside(tier, cost, &stages, budget);
        self.mark_read_before(tier, &mut stages);
        self.hold_in_every_stage(&mut stages, &beside);
        if self.graph.opened > 0 {
            let opening = PlanHolder::exact("opening the graph file", self.graph.opened);
            stages.insert(0, (OPENING, vec![opening]));
        }
        (stages, drops)
    }

    /// The stages of the run itself: the build of each representation it builds first,
    /// and its kernel's phase. A kept result is read into the budget instead of computed.
    fn run_stages(&self, cost: &cost::Cost) -> Stages {
        let mut stages = Stages::new();
        if self.graph.kept {
            stages.push((
                cost.phase,
                vec![PlanHolder::upper("kept result", cost.output)],
            ));
        } else {
            for b in &cost.builds {
                stages.push((represent::kept(b.rep).phase, b.holds.clone()));
            }
            stages.push((cost.phase, cost.holders()));
        }
        // Once the run is done its working memory is free: the session keeps the
        // representations, and the caller holds the result and takes its own bytes.
        if self.request.after > 0 {
            let mut after = vec![
                PlanHolder::upper("result", cost.output),
                PlanHolder::exact("rows", self.request.after),
            ];
            if !self.graph.kept {
                after.extend(cost.held.iter().map(|&(_, h)| h));
                after.push(PlanHolder::upper(cost::PAGE_ROUNDING, cost.copy_pages));
            }
            stages.push((RESULT, after));
        }
        stages
    }

    /// What the session keeps that counts beside the run of `stages` in a ledger of
    /// `budget`, and what it drops first: what does not fit, and what is of another
    /// graph. A run under way drops
    /// nothing: the plan of what it counted counts all that its session keeps. So nothing
    /// is kept beside a run that has no bound until its checkpoint, where what it needs is
    /// not known. (A bounded run that goes to its checkpoint has its peak above the
    /// budget: nothing fits beside it either.)
    fn keep_beside(
        &self,
        tier: Tier,
        cost: &cost::Cost,
        stages: &Stages,
        budget: u64,
    ) -> (Vec<PlanHolder>, Vec<Representation>) {
        let under_way = self.counted().is_some();
        let undecided = !self.graph.kept
            && self.call.entry().checkpoint.is_some()
            && !under_way
            && cost.unknown.is_some();
        let mut beside = Vec::new();
        let mut drops = Vec::new();
        for h in &self.request.held {
            if h.usable && self.uses(tier, h.rep) {
                continue;
            }
            let peak = stages
                .iter()
                .map(|(_, s)| total(s.iter().chain(&beside).map(PlanHolder::planned)))
                .max()
                .unwrap_or(0)
                .saturating_add(self.graph.held);
            let fits = under_way || (!undecided && peak.saturating_add(h.bytes) <= budget);
            if h.usable && fits {
                beside.push(PlanHolder {
                    reclaimable: true,
                    before: true,
                    ..PlanHolder::exact(represent::kept(h.rep).holds, h.bytes)
                });
            } else {
                drops.push(h.rep);
            }
        }
        (beside, drops)
    }

    /// Marks in the run's `stages` what a run on `tier` reads of what the session keeps:
    /// it is held before the run starts.
    fn mark_read_before(&self, tier: Tier, stages: &mut Stages) {
        let read: Vec<&str> = (self.supplies_on(tier).iter())
            .filter(|(d, _)| self.uses(tier, d.rep))
            .map(|(d, _)| represent::kept(d.rep).holds)
            .collect();
        for h in stages.iter_mut().flat_map(|(_, s)| s.iter_mut()) {
            h.before = read.contains(&h.name);
        }
    }

    /// Adds to each of the run's `stages` what they all hold: the open file's indexes and
    /// what the session keeps `beside` the run.
    fn hold_in_every_stage(&self, stages: &mut Stages, beside: &[PlanHolder]) {
        let indexes = PlanHolder {
            before: true,
            ..PlanHolder::exact("graph indexes", self.graph.held)
        };
        for (_, s) in stages.iter_mut() {
            s.insert(0, indexes);
            s.extend(beside);
        }
    }

    /// The plan's peak, as `Stage::new` counts it, for the stages `stages` of a run that
    /// holds `files`.
    fn peak(&self, stages: &Stages, files: FileBytes) -> u64 {
        let ledger = ledger(stages);
        ledger.saturating_add(everygraph_core::reserve(self.threads.get(), files, ledger))
    }

    /// What the budget leaves beside the plan of `stages`.
    fn room(&self, stages: &Stages) -> u64 {
        self.budget.saturating_sub(ledger(stages))
    }

    /// M of the in-memory plan, or where the system reports no memory figure, what the
    /// budget leaves beside it and what the ledger holds elsewhere.
    fn page_cache_room(&self, stages: &Stages) -> u64 {
        let peak = self.peak(stages, self.files);
        page_cache(self.machine.memory, self.request.elsewhere, peak).unwrap_or_else(|| {
            self.whole
                .saturating_sub(self.request.elsewhere.saturating_add(peak))
        })
    }

    /// A stream of the edges, when the run could read one, in its read mode
    /// ([`read_mode`]), and why it reads so: its readers' windows are in the budget, which
    /// leaves it more than a plan on the map, whose page tables its reserve does not
    /// count, and more again when it reads direct. A graph that was never written, and a
    /// file whose caller offers no stream, are read in place ([`in_place`]).
    fn stream(&self, tier: Tier, cost: &cost::Cost) -> Option<(Stream, ReadWhy)> {
        let scans =
            self.supplies.is_empty() && self.call.entry().sheet.regimes.contains(&Regime::Streamed);
        (tier == Tier::Compressed && scans).then(|| {
            let (false, Some(stored)) = (self.graph.in_memory, self.graph.stored) else {
                let (mode, why) = in_place(self.graph);
                return (self.stream_reading(tier, cost, mode), why);
            };
            // The stream that reads through the page cache: what the page cache could
            // use beside it, and what the budget lacks of it where no plan fits on the
            // fewest threads, decide. A direct stream needs less only where it counts
            // less of the index: not where the session's earlier runs left it charged.
            let through_cache = self.stream_reading(tier, cost, ReadMode::Buffered);
            let peak = self.peak(&through_cache.stages, through_cache.files);
            let direct = holds(self.call, self.graph, self.request, ReadMode::Direct);
            let (mode, why) = read_mode(
                stored,
                self.graph.data_bytes,
                self.request.force.read_mode,
                page_cache(self.machine.memory, self.request.elsewhere, peak),
                if self.short && direct.cached < through_cache.files.cached {
                    peak.saturating_sub(self.whole)
                } else {
                    0
                },
            );
            if mode == through_cache.mode {
                (through_cache, why)
            } else {
                (self.stream_reading(tier, cost, mode), why)
            }
        })
    }

    /// The plan on a stream that reads the data part in `mode`.
    fn stream_reading(&self, tier: Tier, cost: &cost::Cost, mode: ReadMode) -> Stream {
        let files = holds(self.call, self.graph, self.request, mode);
        let budget = everygraph_core::ledger_within(self.whole, self.threads.get(), files);
        let reads = self.counted().map(|c| c.window);
        let (cost, window) = cost::streamed(cost.clone(), self.graph, budget, reads);
        let (stages, drops) = self.stages(tier, &cost, budget);
        Stream {
            cost,
            window,
            stages,
            drops,
            mode,
            files,
            budget,
        }
    }

    /// The regime of the plan of `cost` on `tier` in `stages`. The data part is in
    /// memory: a graph that was never written, or a data part that the page cache can
    /// keep beside the run. M counts what the page cache holds of it once: a data part it
    /// holds but cannot keep beside the run's peak is evicted by the run. A raw copy is in
    /// memory. When neither the plan on the map nor the stream of a scan fits, the plan is
    /// the one that needs less: its refusal names the smallest budget.
    fn regime(
        &self,
        tier: Tier,
        cost: &cost::Cost,
        stages: &Stages,
        stream: Option<&Stream>,
    ) -> Regime {
        let in_memory =
            tier == Tier::Raw || self.graph.in_memory || cost.data <= self.page_cache_room(stages);
        self.request.force.regime.unwrap_or_else(|| {
            let fits = ledger(stages) <= self.budget;
            let less = |s: &Stream| self.peak(&s.stages, s.files) < self.peak(stages, self.files);
            let streams = cost.access == Access::Scan
                && stream.is_some_and(|s| ledger(&s.stages) <= s.budget || (!fits && less(s)));
            if in_memory && fits {
                Regime::InMemory
            } else if streams {
                Regime::Streamed
            } else {
                Regime::Mapped
            }
        })
    }

    /// The edge map's settings: a stream's readers' window, or else read-ahead for a
    /// random reader outside memory.
    fn settings(&self, regime: Regime, window: usize, cost: &cost::Cost) -> Settings {
        if window > 0 {
            Compressed::settings_for(self.graph.entries, self.graph.data_bytes, window)
        } else {
            Settings {
                prefetch: regime != Regime::InMemory && cost.access != Access::Scan,
                ..Settings::default()
            }
        }
    }

    /// Where the data part of an in-memory plan of `stages` stays resident.
    fn resident(&self, regime: Regime, tier: Tier, cost: &cost::Cost, stages: &Stages) -> Resident {
        let cached = self.graph.stored.and_then(|s| s.cached).unwrap_or(0);
        if regime != Regime::InMemory
            || tier == Tier::Raw
            || self.graph.in_memory
            || self.machine.memory.is_none()
            || cost.data <= self.room(stages)
        {
            Resident::Budget
        } else if cached >= cost.data {
            Resident::Cached
        } else {
            Resident::Kept(self.page_cache_room(stages))
        }
    }

    /// The phases of the run of `cost` on `tier`, as `explain` shows them: the build of
    /// each representation it builds first, then its kernel's phase.
    fn phases(&self, tier: Tier, cost: &cost::Cost, advice: AccessHint) -> Vec<Phase> {
        let mut phases = Vec::new();
        for b in cost.builds.iter().filter(|_| !self.graph.kept) {
            let kept = represent::kept(b.rep);
            phases.push(Phase {
                name: kept.phase,
                kept: false,
                bytes_read: Some(Estimate::exact(b.work.bytes_read)),
                advice: kept.advice.unwrap_or(advice),
            });
        }
        phases.push(Phase {
            name: cost.phase,
            kept: self.graph.kept,
            bytes_read: if self.graph.kept || tier == Tier::Raw {
                Some(Estimate::exact(0))
            } else {
                bytes_read(cost)
            },
            advice,
        });
        phases
    }
}

/// What a plan of `call` that reads the data part in `mode` holds of the graph file
/// through the system ([`files`]), and at least what the earlier runs of its session left
/// held ([`Request::left`]): Linux frees the page tables of a map when the file is
/// unmapped, and the page cache's index stays charged.
fn holds(call: &Call, graph: &GraphFacts, request: &Request, mode: ReadMode) -> FileBytes {
    let result = call.result(shape(graph)).bytes(graph.nodes);
    files(graph, mode, result).at_least(request.left)
}

/// The shape of `graph`, by which a call's result is declared.
fn shape(graph: &GraphFacts) -> Shape {
    Shape {
        directed: graph.directed,
        in_lists: graph.has_in(),
    }
}

/// Whether the session keeps `rep` of this graph.
fn usable(request: &Request, rep: Representation) -> bool {
    request.held.iter().any(|h| h.rep == rep && h.usable)
}

/// The most a run of `stages` holds in the ledger: its largest stage.
fn ledger(stages: &Stages) -> u64 {
    stages
        .iter()
        .map(|(_, s)| total(s.iter().map(PlanHolder::planned)))
        .max()
        .unwrap_or(0)
}

/// What the run's own budget holds at the most: its largest stage but the opening and
/// the result, without what is held before it starts.
fn run_bytes(stages: &Stages) -> u64 {
    stages
        .iter()
        .filter(|(name, _)| ![OPENING, RESULT].contains(name))
        .map(|(_, s)| total(s.iter().filter(|h| !h.before).map(PlanHolder::planned)))
        .max()
        .unwrap_or(0)
}

/// The edge bytes the kernel of `cost` reads, as whole passes over the data parts it
/// reads; `high` is a bound. `None` for a search: a bottom-up step scans the lists again
/// at each level, so its levels set its passes.
fn bytes_read(cost: &cost::Cost) -> Option<Estimate> {
    let Times::Between(low, high) = cost.passes else {
        return None;
    };
    Some(Estimate {
        value: high.saturating_mul(cost.data),
        low: low.saturating_mul(cost.data),
        high: high.saturating_mul(cost.data),
        basis: "model",
    })
}
