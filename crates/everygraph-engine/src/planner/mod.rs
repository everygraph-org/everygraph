// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The planner: how a whole-graph operation runs within its memory budget, chosen before
//! any work, and shown as the plan of `docs/ux-contract.md` § 3.
//!
//! [`plan`] reads only what the graph file's index and statistics and the machine say
//! (P-2, [`GraphFacts`]), and the counted work of the call's registry entry and of the
//! builders of the representations it needs (`cost.rs`, `crate::represent`). It has no
//! code per operation. It predicts no time (P-19): every choice is made from counts. It
//! decides:
//!
//! - **Whether the operation fits** (P-5): the kernel's per-node state, the result
//!   columns and the readers' buffers must fit the budget. If they do not, the plan is
//!   a refusal with the exact smallest budget that fits, or while a count is ahead with one
//!   that is enough and the least to try (P-13, P-14, P-22, M-5), and with the
//!   ways forward that exist (P-15): a larger budget, and a parameter's lighter value
//!   that the entry declares (`PageRank`'s f32 state). A lighter value is offered,
//!   never chosen.
//! - **The regime** (ADR 0011; ADR 0031, step 2; ux-contract § 3.2): `in_memory` when
//!   every holder fits the budget and the graph's data part is in memory: a graph that
//!   was never written, or a data part the page cache can keep beside the run
//!   (`page_cache`: M, what the operating system could give the page cache beside the
//!   run, what it holds of the data part counted once, is at least the data bytes S).
//!   Where the system reports no memory figure, the budget stands for that memory, and
//!   the default budget is the smallest that fits, which leaves the page cache none. The
//!   data part is read through the graph file's memory map, whose pages the budget never
//!   counts (`docs/api-sketch.md` § 2.4). Otherwise an operation that scans is `streamed`
//!   when the stream's readers fit: the edges are read in passes by positional reads
//!   (`Compressed::streamed`), each reader's window in the budget. A stream does not read
//!   the data part through the map, so its reserve counts no page tables for it (P-21,
//!   `read_mode::files`): it can fit where no plan on the map does. An operation that
//!   reads lists at random (a frontier kernel), one that reads a directed graph's
//!   in-lists too, and a scan whose readers do not fit are `mapped`: read as needed from
//!   the map. When neither fits, the refused plan is the one that needs less. The regime
//!   never changes the thread count.
//! - **The representations a call needs** (`crate::represent`): the in-lists of a
//!   directed graph whose file does not hold them, transposed in memory (`transposing`),
//!   and the undirected projection, merged from both lists (`merging`), each as a phase
//!   of its own and counted in the plan's peak; or what the session kept of an earlier
//!   call. A representation the session keeps counts in every later plan; a plan it does
//!   not fit beside drops it first. The session keeps what an entry declares of its own
//!   while the run that holds it to its end fits; else the run builds it for the call
//!   alone, and frees what its stages no longer read.
//! - **The decode tier** (ADR 0004, condition 5): a raw copy of the adjacency, decoded
//!   into the budget, is built only when the caller forces it ([`Force::tier`]). A BFS
//!   of the whole graph reads a copy the session already holds, when its plan on the
//!   copy fits the budget. The copy holds the out-lists only: a directed graph with
//!   in-lists searches on the compressed lists, bottom-up steps included, and an
//!   operation that reads the in-lists cannot be forced onto it. A copy the session
//!   holds counts in every later plan; a plan it does not fit beside drops it first.
//! - **Threads** (ADR 0013): the physical cores for a memory-bound kernel, fewer for a
//!   small graph, at most what was asked, and fewer again only when what the plan holds
//!   until its checkpoint, or its peak when it has none, does not fit the budget on more.
//!   A scan whose stream does not fit on them reads the map on them rather than streaming on
//!   fewer (ADR 0031, step 2, gives the measurement it rests on), but for a run that goes to
//!   its checkpoint: it reads as the plan that needs least, on the fewest threads. It goes
//!   there only on more threads than a plan that ends whatever the run counts: so a larger
//!   budget never takes a thread away.
//! - **The form of a view** ([`view_form`]): a mask, or materialized when the work reads
//!   its lists more than once and the copy fits (ADR 0010). Either gives the same bits.
//! - **A kept result** (`run::kept`): served from the file in place of the kernel, by
//!   the lookup `run::execute` serves it with.
//! - **The read mode** (ux-contract § 3.2, `regime.read_mode`): a streamed plan reads the
//!   graph file's data part around the page cache (`direct`) when M is less than its
//!   bytes and the page cache does not hold them, or when the budget does not hold the
//!   peak on the threads that the plan fell to, nor the stream that reads through the
//!   cache, whose reserve counts the index of that part: the smallest budget of a stream
//!   does not follow the memory free (ADR 0035, decision 7). Above that budget, threads
//!   fall before a stream reads direct. It reads through the cache (`buffered`) otherwise,
//!   and where the platform or the file system cannot read direct (`ReadModes::direct`).
//!   The other regimes, and a graph in memory, read in place (`mapped`).
//! - **Access advice per phase** (ADR 0011): `MADV_RANDOM` only for a random-access phase
//!   whose working set exceeds the budget; a scan resets `MADV_NORMAL`; a graph that fits
//!   is advised `WillNeed`, so that the map is warm.
//!
//! **Memory** (ADR 0031, step 1). A run is a sequence of stages ([`Stage`]): the opening
//! of the graph file, the build of each representation it needs, and the kernel's phase.
//! A caller that takes memory once the run is done ([`Request::after`], the rows a
//! command prints) has a last stage, `result`: the result and those bytes, beside what
//! the session keeps, without the run's working memory.
//! Each holds its holders ([`PlanHolder`]) together: the open file's indexes and what the
//! session keeps, in every stage after the opening, and the memory outside the ledger.
//! A holder needs `least` bytes and can reach `most`, or has no bound; an elastic one
//! works in less than its most. The peak is the largest stage. A plan counts each
//! holder's most, its least when it is elastic or has no bound ([`PlanHolder::planned`]):
//! an elastic holder takes more only when the budget has room, and writes the rest to
//! scratch ([`Plan::scratch_bytes`]), or shrinks its work to what it has (strong
//! components' pairs). A call whose entry has a holder of no bound needs more than its
//! plan counts when the graph's structure asks for it: its plan is not
//! [`bounded`](Plan::bounded), and its refusal names no smallest budget. No entry of the
//! registry has such a holder, and the plan of a stable entry that had one is refused.
//!
//! **Admission** (ADR 0031, step 1; `docs/ux-contract.md` P-22) is in three bands
//! ([`Band`]). A plan whose peak is within the budget runs. One that cannot reach a
//! checkpoint within the budget is refused before any work. In between, the run goes to
//! its checkpoint: there its kernel has counted what its holders will hold, and the same
//! function plans the run again with them ([`Request::counted`]). What a run holds until
//! its checkpoint ([`Plan::counting_bytes`]) is every holder at what the plan counts for
//! it, but the holders of its entry that are not exact, at their least: its kernel
//! reserves none of them before (`everygraph_kernels::operation::Checkpoint`). So it
//! reaches the checkpoint as surely as an admitted plan runs. A plan with a checkpoint
//! ahead and a holder of no bound goes to its checkpoint too, whatever its peak: what it
//! needs is not known before.
//!
//! A kernel may count in steps: the first count then says what a holder holds from there
//! on, and the most that is still open. The plan of that count has the same three bands,
//! and is decided again at the next one. The budgets that a refusal names while a count is
//! ahead are two: the least, which gets the run to its next count, and the peak, which is
//! enough for sure. Neither is called the smallest that works, which only a plan with
//! nothing left to count knows. What a call that is not deterministic counts changes from run to
//! run: there no plan knows it, and what is enough is the peak before any count
//! ([`Plan::enough_bytes`]).
//!
//! At a count the run goes on as it runs, on its threads, when that plan fits. When it does
//! not, and one on fewer threads fits, or one without what the session keeps beside the
//! run, the run begins again on that plan ([`Plan::begins_again`]): so it is refused only
//! for a budget in which it would not end on any threads, and a run at the budget that the
//! refusal names ends. A run that goes to its checkpoint keeps nothing beside it: its
//! session drops what the run does not read.
//!
//! A call whose entry declares no checkpoint has no band in between: it is refused before
//! any work. [`Plan::admit`] takes what an admitted plan may hold from the process's
//! ledger, in one reservation, and the checkpoint lowers it to the plan of what the run
//! counted.
//!
//! Every choice can be forced ([`Force`]). None changes a result: every source gives
//! the same bits, for any thread count (ADR 0014, the edge-map framework's rules), and
//! `tests/planner/bits.rs` runs every choice against the in-memory run.
//!
//! [`run::execute`] carries a plan out. A plan is a value: making one reads nothing and
//! writes nothing. It serializes to the plan document of § 3.6 ([`Plan::to_json`]),
//! from which `everygraph-host` draws the text of `explain` (§ 3.4).

mod admit;
mod build;
mod choose;
mod cost;
mod document;
mod fixed;
mod measured;
mod read_mode;
mod refusal;
mod request;
mod stage;
mod view;

use std::num::NonZeroUsize;

use everygraph_core::{FileBytes, ReadMode};
use everygraph_format::adjacency::AdjacencyIndex;
pub use everygraph_format::adjacency::InLists;
use everygraph_kernels::edge_map::Settings;
pub use everygraph_kernels::operation::Regime;
use everygraph_kernels::operation::{Call, Needs, Representation, Shape, Stability};
use everygraph_kernels::result::RunFacts;

pub use admit::{Band, Grant, process_ledger};
pub use build::{BuildInput, BuildPlan, BuildSite, Checkpoint, INGEST, build};
pub use choose::Supply;
use choose::{Supplies, choose, out_lists_alone, reads_kept};
pub use cost::advice;
pub use document::{rounded, rounded_down};
pub use fixed::{Before, Fixed};
pub use read_mode::{Passes, ReadAgain, opened_files};
use read_mode::{ReadWhy, Resident};
use refusal::NamedBudget;
pub use refusal::{
    Breakdown, CannotRun, Cause, Change, Part, Refusal, RefusedAt, RunNeeds, Shortfall, StillNeeds,
    Way, WayNote,
};
pub use request::{
    AskedLists, Force, GraphFacts, Held, IndexFacts, Keep, Machine, Origin, Request, RunCounts,
    Stored, Tier, raise_to_given,
};
pub use stage::{Estimate, Phase, PlanHolder, Stage};
use stage::{OPENING, RESULT, total};
pub use view::{materialized_bytes, view_form};

use crate::represent::{self, Derived, Kept};
use crate::run;
use crate::weights::{self, Weighs};

/// A plan (ux-contract § 3.2): what an operation will do and cost, or why it cannot.
#[derive(Clone, Debug)]
pub struct Plan {
    call: Call,
    needs: Needs,
    /// Whether the operation keeps its results on the whole graph.
    stored: bool,
    graph: GraphFacts,
    machine: Machine,
    /// What was asked: admission and the checkpoint plan again from it.
    request: Request,
    budget: u64,
    /// What the run holds of the graph file through the system ([`Plan::files`]).
    files: FileBytes,
    /// The part of the budget the process holds outside the ledger.
    reserve: u64,
    budget_from: Origin,
    threads: NonZeroUsize,
    threads_from: Origin,
    regime: Regime,
    tier: Tier,
    /// Whether the run builds what the entry declares of its own for the call alone.
    own_alone: bool,
    supplies: Supplies,
    drops: Vec<Representation>,
    settings: Settings,
    /// The read window of the streamed regime; 0 in the others.
    window: usize,
    read_mode: ReadMode,
    read_why: ReadWhy,
    resident: Resident,
    cost: cost::Cost,
    stages: Vec<Stage>,
    /// What the run's own budget holds at the most ([`Plan::run_bytes`]).
    run: u64,
    phases: Vec<Phase>,
    refusal: Option<Refusal>,
    /// The facts of the run that made the result the plan serves ([`Plan::with_measured`]).
    measured: Option<RunFacts>,
}

/// Why a result cannot be kept in the graph's file ([`Plan::unkept`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unkept {
    /// The file cannot be written.
    ReadOnly,
    /// Its disk has less for it than the result needs: its free bytes, less those of an
    /// output that the call writes there ([`Request::output`]).
    NoRoom(u64),
}

/// Decides how `call` runs on `graph` (module documentation). When what the plan holds until
/// its next count, or its peak when it has none ahead, does not fit on the threads it would
/// choose, it takes fewer: each holds a reader, and the thread count never changes a result
/// (ADR 0014). A plan that still does not fit is refused. A refused plan is the plan on the
/// threads it would choose: its refusal names what that plan needs, and budgets over every
/// thread count, which are those of a single thread.
///
/// # Errors
///
/// A usage error (P-16) when the budget asked for is more than the machine's memory in
/// all: it is never lowered.
pub fn plan(
    call: &Call,
    graph: &GraphFacts,
    machine: &Machine,
    request: &Request,
) -> Result<Plan, Box<Refusal>> {
    let memory = machine.memory;
    let threads_from = request.threads.map_or(Origin::Default, |(_, from)| from);
    let first = first_threads(call, graph, machine, request);
    let budget = match request.memory {
        Some((bytes, _)) => {
            if let Some(m) = memory.filter(|m| bytes > m.total()) {
                return Err(Box::new(document::too_much(
                    call.name(),
                    bytes,
                    &m,
                    first.get(),
                )));
            }
            bytes
        }
        // The default (P-11). Where the platform reports no memory figure, it is the
        // smallest budget that fits the plan on the threads it chooses through the page
        // cache: the peak of the plan that no budget fits, which is the one that needs
        // least so. The budget then stands for the memory the page cache could use and
        // leaves it none, so a stored data part stays on disk.
        None => memory.map_or_else(
            || choose(call, graph, machine, request, 0, first, false).peak_bytes(),
            |m| m.default_budget(first.get()),
        ),
    };
    // A call inside a process's ledger has at most what the ledger leaves it: its
    // default is the smaller of that and what the system has available now.
    let budget = request.room.map_or(budget, |room| budget.min(room));
    let budget_from = request.memory.map_or(Origin::Default, |(_, from)| from);
    let at = |threads, short: bool| Plan {
        budget_from,
        threads_from,
        ..choose(call, graph, machine, request, budget, threads, short)
    };
    // Threads fall only when the plan does not fit on more: the regime never changes
    // them, so they do not drop where the data part comes to fit the page cache. With a
    // count ahead, what the run holds until there decides: how far below its bound the run
    // stays is not known, and the count plans it again.
    let fewest = request.force.threads.unwrap_or(NonZeroUsize::MIN);
    let fall = |from: NonZeroUsize, at: &dyn Fn(NonZeroUsize) -> Plan| {
        let mut on = (fewest.get()..=from.get())
            .rev()
            .filter_map(NonZeroUsize::new);
        let plan = on.find_map(|t| Some(at(t)).filter(|p| p.counting_bytes() <= budget));
        plan.unwrap_or_else(|| at(fewest))
    };
    let mut plan = fall(first, &|threads| at(threads, false));
    // Where the budget does not hold the peak on these threads, a stream that it does not
    // hold through the page cache reads direct: its reserve counts no index of the data
    // part, so the smallest budget does not follow the memory free (ADR 0035, decision 7).
    // It stays on them, also where it fits on more: a larger budget, whose plan is the
    // stream through the page cache on as many, would lose them.
    let short = plan.peak_bytes() > budget;
    if short {
        plan = at(plan.threads, true);
    }
    // A run that goes to its checkpoint reads the edges as the plan that no budget fits, which
    // is the one that needs least: it may begin again on the fewest threads, and every budget
    // that a refusal names, before and there, is of that plan.
    let decided_there = plan.band() == Band::Checkpoint && plan.counting_bytes() <= budget;
    if decided_there && request.counted.is_none() {
        let least = choose(call, graph, machine, request, 0, fewest, true);
        let force = Force {
            regime: Some(least.regime),
            tier: Some(least.tier),
            read_mode: Some(least.read_mode),
            ..request.force
        };
        let so = Request {
            force,
            ..request.clone()
        };
        let there = fall(plan.threads, &|threads| Plan {
            budget_from,
            threads_from,
            request: request.clone(),
            read_why: least.read_why,
            ..choose(call, graph, machine, &so, budget, threads, true)
        });
        // One that ends whatever it counts, on as many threads or more, is the plan of a
        // smaller budget: a larger one does not lose it.
        let mut ends = (there.threads.get()..=plan.threads.get())
            .rev()
            .filter_map(NonZeroUsize::new)
            .flat_map(|t| [at(t, false), at(t, true)]);
        plan = ends.find(|p| p.band() == Band::Run).unwrap_or(there);
    }
    if plan.counting_bytes() > budget {
        // The refused plan is the one on the threads the call would take, whatever
        // refuses it, so that its figures do not depend on why it cannot run. A refusal
        // for its budget names what that needs, and the budgets on the fewest threads.
        // A run that counted is refused on the fewest: the other threads are the other way
        // forward.
        let on = |c: &Call| choose(c, graph, machine, request, budget, plan.threads, short);
        let counted = request.counted.is_some();
        let full = if plan.threads == first && !counted {
            plan.clone()
        } else {
            at(first, short && counted)
        };
        let any = (counted && !call.deterministic())
            .then(|| enough_for_any(call, graph, machine, request, fewest));
        let refusal = match cannot_run(call, graph, if counted { &plan } else { &full }) {
            Some(cannot) => document::unsupported(call, graph, cannot),
            None => document::refusal(&full, &plan, any, &on).beside(request),
        };
        let shown = if counted { plan } else { full };
        plan = Plan {
            refusal: Some(refusal),
            ..shown
        };
    } else if let Some(cannot) = cannot_run(call, graph, &plan) {
        plan.refusal = Some(document::unsupported(call, graph, cannot));
    }
    Ok(plan)
}

/// The bytes that are enough for any run of `call` as `request` asks, whatever it counts:
/// the peak of its plan before any count, on the `fewest` threads.
fn enough_for_any(
    call: &Call,
    graph: &GraphFacts,
    machine: &Machine,
    request: &Request,
    fewest: NonZeroUsize,
) -> u64 {
    let request = Request {
        counted: None,
        ..request.clone()
    };
    choose(call, graph, machine, &request, 0, fewest, true).peak_bytes()
}

/// Why `call` cannot run on `graph` on the tier and in the regime of `plan`, whatever its
/// budget and whatever its session keeps, if it cannot.
fn cannot_run(call: &Call, graph: &GraphFacts, plan: &Plan) -> Option<CannotRun> {
    let needs = &plan.needs;
    // The raw copy stands in for lists that only help; a stream reads those of the file.
    let requires_in = graph.directed && needs.requires_in();
    let reads_in = requires_in || (graph.has_in() && needs.reads_in());
    let builds_in = requires_in && !graph.has_in();
    let weighs = Weighs::of(call, graph);
    if let Some(refused) = run::unsupported(call, graph.directed) {
        Some(CannotRun::Declared(refused))
    } else if let Some(refused) = weights::refused(call, graph) {
        Some(refused)
    } else if !cost::one_segment(graph, needs, weighs) {
        Some(CannotRun::Segmented)
    } else if !plan.bounded() && call.entry().sheet.stability == Stability::Stable {
        Some(CannotRun::NoBound)
    } else if plan.tier == Tier::Raw && !cost::raw_fits(graph) {
        Some(CannotRun::NoRawCopy)
    } else if plan.tier == Tier::Raw && reads_in {
        Some(CannotRun::NoRawIn)
    } else if plan.tier == Tier::Raw && plan.regime == Regime::Streamed {
        Some(CannotRun::RawStreamed)
    } else if plan.regime == Regime::Streamed && !out_lists_alone(needs, graph) {
        Some(CannotRun::NoStreamIn)
    } else if !call.entry().sheet.regimes.contains(&plan.regime) {
        Some(CannotRun::NoRegime)
    } else if builds_in && !represent::transposable(graph) {
        Some(CannotRun::NoTranspose)
    } else if builds_in && (weighs != Weighs::One || reads_pairs(needs, graph)) {
        Some(CannotRun::NoBuiltWeights)
    } else {
        None
    }
}

/// Whether a reader of these `needs` reads of `graph` what the file has for the entries of its
/// lists alone: more than one edge of some pair, a weight or a time.
fn reads_pairs(needs: &Needs, graph: &GraphFacts) -> bool {
    let shape = graph.shape();
    (needs.counts_edges() && shape.repeats) || (needs.reads_pairs() && (shape.weight || shape.time))
}

/// The threads `call` takes when its plan fits: those forced, else as many as the graph
/// gives work to, up to the cap the request or the machine sets. A query runs on one, unless
/// it builds the in-lists first.
fn first_threads(
    call: &Call,
    graph: &GraphFacts,
    machine: &Machine,
    request: &Request,
) -> NonZeroUsize {
    let needs = call.needs(graph.directed);
    let builds = !graph.has_in() && graph.directed && needs.is_ok_and(|n| n.requires_in());
    let cap = match request.threads {
        _ if call.entry().is_query() && !builds => NonZeroUsize::MIN,
        Some((cap, _)) => cap,
        None => machine.cores,
    };
    request
        .force
        .threads
        .unwrap_or_else(|| cost::threads(graph, cap))
}

impl Plan {
    /// Whether it is admitted: it runs, or runs to its checkpoint ([`Band`]).
    #[must_use]
    pub fn fits(&self) -> bool {
        self.refusal.is_none()
    }

    /// How it is admitted; for the plan of a run that counted, how the run goes on.
    #[must_use]
    pub fn band(&self) -> Band {
        // The peak of a plan without a bound counts its holder of no bound at its
        // least: with a checkpoint ahead, what the run needs is known only there.
        let ahead = self.call.entry().checkpoint.is_some() && self.request.counted.is_none();
        if self.refusal.is_some() {
            Band::Refused
        } else if self.peak_bytes() > self.budget || (ahead && !self.bounded()) {
            Band::Checkpoint
        } else {
            Band::Run
        }
    }

    /// Why not, when it does not fit.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        self.refusal.as_ref()
    }

    /// The call.
    #[must_use]
    pub fn call(&self) -> &Call {
        &self.call
    }

    /// Whether one of these adjacencies, the out-lists and the in-lists of its graph file, has a
    /// longer list than the statistics of the file say, by which the plan counts. A query that
    /// reads the lists of the nodes it is given counts by those lists.
    pub(crate) fn is_of_shorter_lists(&self, indexes: [Option<&AdjacencyIndex>; 2]) -> bool {
        let graph = &self.graph;
        let said = [graph.max_degree, graph.inn.map_or(0, |inn| inn.max_degree)];
        let mut lists = indexes.into_iter().zip(said);
        let longer = |(index, said): (Option<&AdjacencyIndex>, u32)| {
            index.is_some_and(|index| index.degrees(0..index.nodes()).any(|d| d > said))
        };
        graph.asked.is_none() && lists.any(longer)
    }

    /// Where the run reads what a pair weighs, when its call weighs one.
    pub(crate) fn weighs(&self) -> Weighs<'_> {
        Weighs::of(&self.call, &self.graph)
    }

    /// Where the run reads the number of edges of a pair.
    pub(crate) fn edges(&self) -> Weighs<'_> {
        Weighs::edges(&self.graph)
    }

    /// The shape of its graph, by which its result is declared.
    pub(crate) fn shape(&self) -> Shape {
        self.graph.shape()
    }

    /// What the call reads of the graph.
    #[must_use]
    pub fn needs(&self) -> &Needs {
        &self.needs
    }

    /// Whether the run keeps its result in the graph's file: the operation keeps the
    /// results of a whole graph, this one is not served from the file, and the file can
    /// take it.
    #[must_use]
    pub fn stored(&self) -> bool {
        self.keeps() && self.unkept().is_none()
    }

    /// Whether the run has a result to keep, and a file to keep it in.
    fn keeps(&self) -> bool {
        self.stored && self.graph.path.is_some() && !self.graph.kept
    }

    /// Why the run cannot keep its result in the graph's file, when it has one to keep.
    #[must_use]
    pub fn unkept(&self) -> Option<Unkept> {
        // An output that does not fit alone is refused, and takes nothing.
        let left = |free: u64| free.checked_sub(self.request.output).unwrap_or(free);
        if !self.keeps() {
            None
        } else if self.graph.read_only {
            Some(Unkept::ReadOnly)
        } else {
            let free = self.machine.storage.and_then(|s| s.free_bytes);
            free.map(left)
                .filter(|&left| left < self.cost.room)
                .map(Unkept::NoRoom)
        }
    }

    /// The memory budget in bytes.
    #[must_use]
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// The bytes of the graph file that the run holds through the system, as the terms
    /// of its reserve count them: what it reads through the map, and what it reads
    /// through the page cache. They follow the regime and the read mode: a kept result is
    /// served without the edges, and a graph that was never written has no index. They are
    /// at least what the earlier runs of its session left held ([`Request::left`]).
    #[must_use]
    pub fn files(&self) -> FileBytes {
        self.files
    }

    /// The part of the plan's peak that the process holds outside the ledger (P-21):
    /// the process itself, its threads, the page tables of the ledger and of what the
    /// run reads of the graph file through the map, and the page cache's index of what
    /// it reads through it ([`Plan::files`]).
    #[must_use]
    pub fn reserve(&self) -> u64 {
        self.reserve
    }

    /// The most the run's ledger may hold: the budget less the reserve
    /// ([`everygraph_core::ledger_within`]).
    #[must_use]
    pub fn ledger(&self) -> u64 {
        everygraph_core::ledger_within(self.budget, self.threads.get(), self.files)
    }

    /// The threads to run on.
    #[must_use]
    pub fn threads(&self) -> NonZeroUsize {
        self.threads
    }

    /// The regime.
    #[must_use]
    pub fn regime(&self) -> Regime {
        self.regime
    }

    /// The decode tier.
    #[must_use]
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Where the run takes the derived representation `rep` from, when it reads it.
    #[must_use]
    pub fn supply(&self, rep: Representation) -> Option<Supply> {
        self.supplies.get(rep)
    }

    /// Whether the run builds `rep` first, for the session to keep, or for its call
    /// alone: it reads it and does not serve a kept result.
    #[must_use]
    pub fn builds(&self, rep: Representation) -> bool {
        !self.graph.kept && matches!(self.supply(rep), Some(Supply::Build | Supply::Alone))
    }

    /// The representations that the run builds in stages of their own, each after those
    /// it is built from.
    pub(crate) fn builds_first(&self) -> impl Iterator<Item = (&Derived, Kept)> {
        let built = self.supplies.iter().filter(|(d, _)| self.builds(d.rep));
        built.filter_map(|(d, _)| Some((d, d.kept()?)))
    }

    /// Whether the run drops what the session keeps of `rep` first: it does not fit
    /// beside the run, or it is of another graph.
    #[must_use]
    pub fn drops(&self, rep: Representation) -> bool {
        self.drops.contains(&rep)
    }

    /// Whether the run reads what its session keeps of `rep`. What the session keeps
    /// and the run neither reads nor drops is counted beside the run.
    #[must_use]
    pub fn reads_kept(&self, rep: Representation) -> bool {
        reads_kept(self.graph.kept, &self.supplies, rep)
    }

    /// Whether the run serves the result the file keeps instead of computing it.
    #[must_use]
    pub fn kept(&self) -> bool {
        self.graph.kept
    }

    /// The plan with `run`, the facts of the run that made the result it serves
    /// (`run::kept`): its document and `explain` then say what that run measured
    /// (`docs/ux-contract.md` P-20).
    #[must_use]
    pub fn with_measured(self, run: Option<RunFacts>) -> Self {
        Self {
            measured: run,
            ..self
        }
    }

    /// How the edge-map framework cuts and reads.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// The read window of each reader in the streamed regime, in bytes; 0 in the
    /// others.
    #[must_use]
    pub fn window(&self) -> usize {
        self.window
    }

    /// How the run reads the edges: [`ReadMode::Mapped`] unless it streams a graph file.
    #[must_use]
    pub fn read_mode(&self) -> ReadMode {
        self.read_mode
    }

    /// The phases in order.
    #[must_use]
    pub fn phases(&self) -> &[Phase] {
        &self.phases
    }

    /// The bytes the plan counts for its largest stage ([`Stage::bytes`]): the smallest
    /// budget it runs in whatever its run counts, with its elastic holders at their
    /// least. When the plan is [`bounded`](Self::bounded), the run reserves no more,
    /// beside what its elastic holders take when the budget has room.
    #[must_use]
    pub fn peak_bytes(&self) -> u64 {
        self.stages.iter().map(|s| s.bytes).max().unwrap_or(0)
    }

    /// The bytes the plan counts for the run's own budget at the most: its largest stage
    /// from the first phase to the end of the run, in the ledger, without what the ledger
    /// held before the run for the open graph and for the representations its session
    /// keeps. It is what the peak of the run's budget measures (`Grant::budget`), so it is
    /// the estimate of the run's record (`docs/ux-contract.md` P-9): the
    /// [peak](Self::peak_bytes) also counts those, the opening of the file, what the
    /// caller takes after the run and the memory outside the ledger, which no ledger
    /// measures.
    #[must_use]
    pub fn run_bytes(&self) -> u64 {
        self.run
    }

    /// The bytes the run holds until its next count, where its kernel has counted what
    /// its holders will hold: its largest stage by [`Stage::counting`]. The smallest
    /// budget at which it is admitted, and no more than the peak of the plan of what
    /// the run counts ([`Plan::counted`]). The [peak](Self::peak_bytes), for a run
    /// without a count ahead.
    #[must_use]
    pub fn counting_bytes(&self) -> u64 {
        self.stages.iter().map(|s| s.counting).max().unwrap_or(0)
    }

    /// Whether a count is ahead that decides what the run needs: until there it holds less
    /// than its peak.
    #[must_use]
    pub fn open(&self) -> bool {
        self.counting_bytes() < self.peak_bytes()
    }

    /// The bytes the run needs at the least: its largest stage by [`Stage::least`].
    #[must_use]
    pub fn least_bytes(&self) -> u64 {
        self.stages.iter().map(Stage::least).max().unwrap_or(0)
    }

    /// The bytes the run can reach: its largest stage by [`Stage::most`]; `None` when
    /// it is not [`bounded`](Self::bounded).
    #[must_use]
    pub fn high_bytes(&self) -> Option<u64> {
        self.stages
            .iter()
            .map(Stage::most)
            .try_fold(0, |high, most| Some(high.max(most?)))
    }

    /// The stages of the run in order, each with its holders.
    #[must_use]
    pub fn stages(&self) -> &[Stage] {
        &self.stages
    }

    /// Whether the run has a bound: not for a call whose entry has a holder of no
    /// bound, which grows with the graph's structure.
    #[must_use]
    pub fn bounded(&self) -> bool {
        self.high_bytes().is_some()
    }

    /// The holder without a bound, when the plan is not [`bounded`](Self::bounded): its
    /// name and the purposes its reservations are made under, none when its state is not
    /// counted yet.
    #[must_use]
    pub fn unbounded(&self) -> Option<(&'static str, &'static [&'static str])> {
        self.cost.unknown.filter(|_| !self.bounded())
    }

    /// The most the run writes to scratch: what its elastic holders do not keep in
    /// memory.
    #[must_use]
    pub fn scratch_bytes(&self) -> u64 {
        self.cost.scratch
    }
}
