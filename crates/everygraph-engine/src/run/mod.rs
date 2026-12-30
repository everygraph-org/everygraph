// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Operations and queries by name, through their registry entries (ADR 0032): the key a
//! stored result is found by (`docs/spec/eg-container.md` § 6), and the run of an entry's
//! kernel, or of a query, on the lists of a graph file.
//!
//! [`stored`] finds a result in the graph file before it is computed, and [`store`]
//! keeps one there (`docs/api-sketch.md` § 2.8), when the entry's result says it is kept.
//!
//! The command line and Python run an operation in four calls: [`kept`] says whether
//! the file serves its result, [`crate::planner::plan`] decides how it runs (its
//! `to_json` is the plan document, its `refusal` the error before any work, both as
//! data that `everygraph-host` words), [`planner::Plan::admit`] takes its memory from
//! the process's ledger, and [`execute`] carries the plan out on its threads: it serves
//! the kept result by the same lookup, or builds the representations the plan names
//! (`crate::represent`) and runs the kernel, with a [`Session`] that keeps what was
//! built from one call to the next. A kernel that counts first says what it counted at
//! its checkpoint, where the run is planned again (`docs/ux-contract.md` P-22): it goes on,
//! on a claim lowered to that plan; or it begins again on the threads that fit; or it is
//! refused, and gives back what it built.
//!
//! A query runs on the thread that calls it, with no pool: nothing but a build of the in-lists
//! that the file does not hold starts a thread. It reads the lists of its nodes where the file
//! has them, with what the file says of each pair, and stops between them when it is asked to or
//! when its `timeout` is over.
//!
//! An undirected graph's out-lists are its lists. A directed graph's kernels read what
//! their entry's needs say (`docs/spec/graph-semantics.md` § 3): the in-lists, the
//! undirected projection merged from both, or the out-lists alone. In-lists that the file
//! does not hold are built from the out-lists when a call needs them.

mod results;
mod timed;

use std::any::Any;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use everygraph_core::par::{self, Stopped, ThreadsError, Watch};
use everygraph_core::{
    AccessHint, Budget, ByteSource, Clock, FileBytes, InsufficientBudget, Memory, MemoryError,
    MemoryKind, ReadMode, ReadModes, Reservation,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, AdjacencyIndex, DataPart};
use everygraph_format::columns::ColumnError;
use everygraph_format::container::{Container, ContainerError, GraphIdentity};
use everygraph_ingest::build::OUT_INDEX;
use everygraph_ingest::graph::{OpenError, out_record};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Error, Raw};
pub use everygraph_kernels::operation::Unsupported;
use everygraph_kernels::operation::{
    Args, BuiltValue, Checkpoint, Holds, KernelRunner, KernelSource as Source, Needs, Own,
    PairValues, Query, QueryInput, Representation, Runs, TIMEOUT, Value,
};
pub use everygraph_kernels::operation::{Call, KernelInput};
pub use everygraph_kernels::result::{
    Column, ColumnSpec, Output, RunFacts, Schema, Table, Validity,
};

use crate::planner::{self, CannotRun, Request, Supply, Tier};
use crate::represent::{self, Builder, DERIVED, Encoded};
use crate::weights::{self, Beside, PairColumns, Pairs, Weights};
pub(crate) use results::kept_schema;
pub use results::{kept, key, run_json, store, stored};
use timed::Timed;

/// Why an operation did not run, as data: `everygraph-host` words it.
#[derive(Debug)]
pub enum RunError {
    /// The kernel failed.
    Kernel(Error),
    /// The ledger refused the run of a plan a reservation: the run needs more than its plan
    /// counts. The file's statistics do not match its lists, or the plan has no bound; else the
    /// plan is wrong.
    BeyondPlan {
        /// What it refused.
        refused: InsufficientBudget,
        /// What the plan in force counts, the one of the last count of the run; `None` for a
        /// plan without a bound.
        counted: Option<u64>,
        /// Whether a list of the file is longer than the longest one of the statistics that the
        /// plan counts by.
        longer: bool,
    },
    /// The operation cannot run on this graph; why.
    Unsupported(CannotRun),
    /// A stored result could not be read: the file is damaged.
    Stored(ContainerError),
    /// The plan does not fit its budget, or cannot run: [`execute`] did no work. Or the
    /// run does not fit with what it counted at its checkpoint ([`planner::RefusedAt`]): it
    /// holds nothing more, its session keeps what it kept before the run and nothing the
    /// run built, and the graph file is unchanged.
    Refused(Box<planner::Refusal>),
    /// The threads of the plan could not be started.
    Threads(ThreadsError),
    /// The run was asked to stop ([`Follow::watch`]), and did.
    Stopped,
}

impl RunError {
    /// The same error of the run of `plan` on `lists`, which tells what the plan counts of a
    /// reservation that the ledger refused, and whether the statistics that it counts by are
    /// those of the lists.
    fn beyond<S: ByteSource>(self, plan: &planner::Plan, lists: &FileAdjacency<'_, S>) -> Self {
        match self {
            Self::Kernel(Error::Memory(MemoryError::Budget(refused))) => Self::BeyondPlan {
                refused,
                counted: plan.bounded().then(|| plan.peak_bytes()),
                longer: plan.is_of_shorter_lists([Some(lists.index), lists.inn.map(|(i, _)| i)]),
            },
            e => e,
        }
    }
}

/// A plain code and its data, for a log: `everygraph-host` words the error for people.
impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kernel(e) => e.fmt(f),
            Self::BeyondPlan { refused, .. } => refused.fmt(f),
            Self::Unsupported(c) => write!(f, "Unsupported {}", c.code()),
            Self::Stored(e) => e.fmt(f),
            Self::Refused(r) => write!(f, "{} {}", r.error, r.why),
            Self::Threads(e) => e.fmt(f),
            Self::Stopped => f.write_str("Stopped"),
        }
    }
}

impl From<ContainerError> for RunError {
    fn from(e: ContainerError) -> Self {
        Self::Stored(e)
    }
}

impl std::error::Error for RunError {}

impl From<ColumnError> for RunError {
    fn from(e: ColumnError) -> Self {
        Self::Stored(e.into())
    }
}

impl From<Error> for RunError {
    fn from(e: Error) -> Self {
        Self::Kernel(e)
    }
}

impl From<MemoryError> for RunError {
    fn from(e: MemoryError) -> Self {
        Self::Kernel(Error::Memory(e))
    }
}

/// Why `call` cannot run on a graph that is `directed` or not, whatever the lists it is
/// given, with the way forward its entry declares; `None` if it can.
#[must_use]
pub(crate) fn unsupported(call: &Call, directed: bool) -> Option<Unsupported> {
    call.needs(directed).err()
}

/// The adjacency of a graph file, as [`execute`] reads it.
#[expect(
    missing_debug_implementations,
    reason = "a set of borrows; a stream has no `Debug`"
)]
pub struct FileAdjacency<'a, S: ByteSource> {
    /// The graph file: its identity, and its kept results.
    pub file: &'a Container<S>,
    /// The index of its out-adjacency.
    pub index: &'a AdjacencyIndex,
    /// The data part, held in memory: a memory map or a buffer.
    pub data: DataPart<'a>,
    /// The data part in its file, which a streamed plan reads in the plan's read mode
    /// ([`planner::Plan::read_mode`]); `None` for a graph in memory, which a streamed
    /// plan reads from `data`.
    pub stream: Option<&'a dyn ReadModes>,
    /// The index and data part of the in-adjacency of a directed graph, when the file
    /// holds one, held in memory: the streamed regime reads the out-lists only.
    pub inn: Option<(&'a AdjacencyIndex, DataPart<'a>)>,
    /// The events of the entries of the out- and of the in-adjacency, when some pair
    /// repeats: a call that weighs a pair by its number of edges counts them. `None`: no
    /// pair repeats, or the caller runs no such call.
    pub events: [Option<&'a AdjacencyEvents<'a>>; 2],
    /// The columns of the file with a number per pair, for a call that names one. `None`:
    /// the caller runs no such call.
    pub pairs: Option<&'a PairColumns>,
    /// Whether the graph is directed.
    pub directed: bool,
}

impl<S: ByteSource> FileAdjacency<'_, S> {
    /// The lists of `rep` in the graph file, their index and their data part in memory,
    /// when a run of `plan` reads them there ([`represent::Derived::in_file`]).
    fn supplied(
        &self,
        plan: &planner::Plan,
        rep: Representation,
    ) -> Option<(&AdjacencyIndex, DataPart<'_>)> {
        let held = match rep {
            Representation::InLists => self.inn,
            _ => None,
        };
        held.filter(|_| plan.supply(rep) == Some(Supply::File))
    }

    /// Whether the file says that no node is in its own list: its statistics count the
    /// loops of the out-lists, which are those of the in-lists and of the projection too. A
    /// file without a count that this version reads says it when its edges were read
    /// without loops; so does one whose count does not fit in `memory` beside the run. It
    /// chooses how a kernel starts, never what it gives, and is read for no kernel that does
    /// not ask ([`Needs::loopless`]).
    fn loopless(&self, memory: &Memory) -> Result<bool, RunError> {
        let mut held = Reservation::empty(memory, "adjacency statistics", MemoryKind::Anonymous);
        match out_record(self.file, self.index, &mut held) {
            Ok(Some(stats)) => return Ok(stats.lists().loops == 0),
            Err(OpenError::Read(e)) => return Err(ContainerError::Read(e).into()),
            _ => {}
        }
        match self.file.provenance(OUT_INDEX) {
            Ok(record) => {
                let rule = record.and_then(|mut r| r.parameters.remove("self_loops"));
                Ok(rule.as_deref() == Some("drop"))
            }
            Err(e @ ContainerError::Read(_)) => Err(e.into()),
            Err(_) => Ok(false),
        }
    }
}

/// What a sequence of operations on one graph keeps from one to the next: the
/// representations its plans built (`crate::represent`), each in the budget it was built
/// in. They belong to one graph, by its identity: on another graph they are dropped.
///
/// It also keeps what its runs left held of the graph file through the system, which no
/// run gives back while the file stays open: the page tables of the bytes a run read
/// through the map (Linux frees them when the file is unmapped), and the page cache's
/// index of the bytes it read through it, which stays charged to the process's control
/// group. Every later plan counts them in its reserve (`docs/ux-contract.md` P-21), and
/// the session holds them in the process's ledger, once for all its runs. A caller keeps
/// one session for as long as it keeps the graph file open.
#[derive(Debug, Default)]
pub struct Session {
    graph: Option<GraphIdentity>,
    left: FileBytes,
    /// What the ledger holds for the file parts that its runs hold and leave
    /// ([`planner::Plan::admit`]).
    files: Option<Reservation>,
    /// What it keeps, in the order of the engine's declarations, then of the builds of
    /// those that an entry declares.
    kept: Vec<Kept>,
}

/// A derived representation a session keeps.
struct Kept {
    rep: Representation,
    value: Box<dyn Any + Send + Sync>,
    /// The bytes it holds of its budget.
    held: u64,
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} of {} bytes", self.rep, self.held)
    }
}

impl Session {
    /// A session with nothing run yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `request`, with what the planner must know of this session on the graph of
    /// `lists`: the bytes each representation it keeps holds, of this graph or of
    /// another, and what its runs left held of this graph's file.
    #[must_use]
    pub fn request<S: ByteSource>(
        &self,
        lists: &FileAdjacency<'_, S>,
        request: Request,
    ) -> Request {
        let same = self.graph.is_some() && self.graph == lists.file.graph_identity().ok();
        let held = self.held().map(|(rep, bytes)| planner::Held {
            rep,
            bytes,
            usable: same,
        });
        Request {
            held: held.collect(),
            left: if same { self.left } else { FileBytes::NONE },
            ..request
        }
    }

    /// What it keeps, and the bytes of each.
    pub fn held(&self) -> impl Iterator<Item = (Representation, u64)> + '_ {
        self.kept.iter().map(|k| (k.rep, k.held))
    }

    /// Bytes of what it keeps.
    #[must_use]
    pub fn held_bytes(&self) -> u64 {
        self.held().map(|(_, bytes)| bytes).sum()
    }

    /// Bytes that the process's ledger holds for it: what it keeps, and what its runs
    /// left held of the graph file.
    #[must_use]
    pub fn ledger_bytes(&self) -> u64 {
        self.held_bytes().saturating_add(self.file_bytes())
    }

    /// Bytes that the process's ledger holds for what its runs hold of the graph file.
    pub(crate) fn file_bytes(&self) -> u64 {
        self.files.as_ref().map_or(0, Reservation::bytes)
    }

    /// Has `root`, the process's ledger, hold `bytes` for what its runs hold of the graph
    /// file, in place of what it held for them; when `root` refuses, it holds what it held.
    pub(crate) fn hold_files(
        &mut self,
        root: &Arc<Budget>,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let empty = || {
            let memory = Memory::from(Arc::clone(root));
            Reservation::empty(
                &memory,
                "what is held of the graph file",
                MemoryKind::Anonymous,
            )
        };
        self.files.get_or_insert_with(empty).try_resize(bytes)
    }

    /// What it keeps of `rep`, as its build made it.
    fn value(&self, rep: Representation) -> Option<&(dyn Any + Send + Sync)> {
        let kept = self.kept.iter().find(|k| k.rep == rep)?;
        Some(&*kept.value)
    }

    /// What it keeps of `rep`, as the value its build made.
    fn get<T: 'static>(&self, rep: Representation) -> Option<&T> {
        self.value(rep)?.downcast_ref()
    }

    /// Keeps `value` of `rep`, which holds `held` bytes of its budget, in place of what it
    /// kept of it.
    fn keep(&mut self, rep: Representation, (value, held): BuiltValue) {
        self.kept.retain(|k| k.rep != rep);
        let place = |rep| DERIVED.iter().position(|d| d.rep == rep);
        let at = match place(rep) {
            Some(p) => (self.kept).partition_point(|k| place(k.rep).is_some_and(|q| q < p)),
            None => self.kept.len(),
        };
        self.kept.insert(at, Kept { rep, value, held });
    }

    /// The session, emptied when it belongs to another graph than `graph`, or when the
    /// graph has no identity to tell. What the ledger holds for the file parts of the run
    /// that was admitted stays.
    fn on(&mut self, graph: Option<GraphIdentity>) -> &mut Self {
        if graph.is_none() || self.graph != graph {
            *self = Self {
                graph,
                files: self.files.take(),
                ..Self::default()
            };
        }
        self
    }

    /// Drops what `plan` drops.
    pub(crate) fn drop_for(&mut self, plan: &planner::Plan) {
        self.kept.retain(|k| !plan.drops(k.rep));
    }

    /// Drops what it keeps beside the run of `plan`: every representation the run does
    /// not read.
    fn drop_beside(&mut self, plan: &planner::Plan) {
        self.kept.retain(|k| plan.reads_kept(k.rep));
    }

    /// Which representations it keeps.
    fn keeps(&self) -> Vec<Representation> {
        self.kept.iter().map(|k| k.rep).collect()
    }

    /// Drops what it did not keep when `kept` was taken ([`Session::keeps`]): what a
    /// run built since.
    fn drop_built(&mut self, kept: &[Representation]) {
        self.kept.retain(|k| kept.contains(&k.rep));
    }
}

/// Carries out `plan`, made with [`Session::request`] on `lists`, within `memory`, on
/// `plan.threads()` threads: it serves a kept result through [`stored`], with the facts
/// of the run that made it, or builds the representations the plan names and runs the
/// kernel on the plan's tier with its settings and the advice of each phase, calling
/// `begin` with each phase as it starts. It drops what the session holds first when the
/// plan says so, or when it is of another graph; it keeps what the run builds in
/// `session`, except for what the plan builds for the call alone. A result it computes
/// carries the facts the plan knows (the regime, the threads, the estimate of what its
/// own budget holds, [`planner::Plan::run_bytes`]), the passes its kernel made and the
/// bytes its stream read; with `clock`, started when the call took its graph's session,
/// also the times of `docs/ux-contract.md` P-20: the fixed cost before the first phase,
/// the wall time, the processor time of the threads of the call's pool from the first
/// phase on, and the time its stream waited for reads. The clock is read on each thread
/// of the pool when the first phase begins and at the end, and twice per read of a
/// stream, never per list. Its budget's peak is the caller's to add.
///
/// A kernel whose entry declares a checkpoint says there what it counted: the run is
/// planned again with it ([`planner::Plan::counted`]). When that plan fits as the run runs,
/// the run goes on with that plan's figure as the estimate, and the claim of `memory` on the
/// process's ledger is lowered to its peak, once nothing is left to count. When it fits on
/// fewer threads alone, the run begins again on them ([`planner::Plan::begins_again`]): its
/// phases are not told again, its times count both runs, and the passes and the bytes that it
/// says are those of the last. When it does not fit, the run is refused there.
///
/// A plan made for another session reads what that session keeps, which this one may
/// not: its run then fails ([`Error::Invalid`]), with `no raw copy` on the raw tier.
///
/// A run that fails, at its checkpoint or at any reservation that is refused, or that
/// panics, leaves no trace: the session drops what the run built, so the ledger holds
/// what it held before the call once the caller drops its grant, and what the run left held
/// of the graph file. A run refused at its checkpoint also drops what the session kept beside
/// it, which the budget its refusal names does not count.
///
/// # Errors
///
/// [`RunError::Refused`] for a plan that does not fit, for a run that does not fit with
/// what it counted at its checkpoint, for weights that its kernel finds too far apart for
/// its state, and for a kept result that the file no longer serves; [`RunError::Threads`];
/// [`RunError::Kernel`] with [`Error::Invalid`] when a data part is not in memory and the
/// plan does not stream it; the errors of [`run`] and [`stored`].
pub fn execute<S: ByteSource + Sync>(
    plan: &planner::Plan,
    lists: &FileAdjacency<'_, S>,
    memory: &Memory,
    session: &mut Session,
    begin: &(dyn Fn(&planner::Phase) + Sync),
    clock: Option<&dyn Clock>,
) -> Result<Table, RunError> {
    let follow = Follow {
        stop: None,
        begin: &|phase, _| begin(phase),
        counted: &|_, _| {},
        clock,
        watch: &Arc::default(),
    };
    execute_then(plan, lists, memory, session, &follow, Ok)
}

/// How a caller follows a run, and stops it.
#[expect(missing_debug_implementations, reason = "a set of borrows of traits")]
pub struct Follow<'a> {
    /// Called with each phase as it starts, and with the entries that one pass of it reads,
    /// the unit of its [`Phase::passes`](planner::Phase::passes).
    pub begin: &'a (dyn Fn(&planner::Phase, u64) + Sync),
    /// Called at each count of the run, unless it is refused there: with the plan that it
    /// followed, and with the one that it goes on with, or on which it begins again. A run that
    /// began again counts again what it counted.
    pub counted: &'a (dyn Fn(&planner::Plan, &planner::Plan) + Sync),
    /// The clock of [`execute`].
    pub clock: Option<&'a dyn Clock>,
    /// Counts the entries the run reads, and stops it.
    pub watch: &'a Arc<Watch>,
    /// Asked by a query whether to stop, on the thread that computes it: for a caller that has no
    /// other thread to tell the `watch`. It is asked between lists and within long ones, so it
    /// costs next to nothing.
    pub stop: Option<&'a (dyn Fn() -> bool + Sync)>,
}

/// [`execute`], followed by `follow`, then `finish` on its table, as one run: `finish` is
/// what the host does with the result before the call returns, within `memory` (the bitmaps
/// of the columns it hands out). When `finish` fails or panics the run has failed, and
/// leaves no trace. A stop cuts the calculation, never `finish`.
///
/// # Errors
///
/// Those of [`execute`], and the error of `finish`; [`RunError::Stopped`] when the stop was
/// asked for before the calculation ended: the run then leaves no trace.
pub fn execute_then<S: ByteSource + Sync, T>(
    plan: &planner::Plan,
    lists: &FileAdjacency<'_, S>,
    memory: &Memory,
    session: &mut Session,
    follow: &Follow<'_>,
    finish: impl FnOnce(Table) -> Result<T, RunError>,
) -> Result<T, RunError> {
    let run = |gate: &Gate<'_>, session: &mut Session, told: &mut Told<'_>| {
        if gate.plan.kept() {
            let (call, nodes) = (gate.plan.call(), lists.index.nodes());
            let kept = stored(lists.file, call, lists.directed, nodes, memory)?;
            let lost = || RunError::Refused(Box::new(planner::Refusal::not_kept(call)));
            return kept.ok_or_else(lost);
        }
        let made = attempt(gate, lists, session, told);
        let times = told.end();
        made.map(|mut table| {
            table.run = RunFacts {
                fixed_ns: times.fixed_ns,
                wall_ns: times.wall_ns,
                cpu_ns: times.cpu_ns,
                ..table.run
            };
            table
        })
    };
    followed(plan, lists, memory, session, follow, run, finish)
}

/// Runs `kernel` in the place of the kernel of the call of `plan`: on the lists, the
/// representations and the weights that the plan gives to that one, on its threads, followed
/// and stopped as [`execute_then`] is. For work on a graph that needs what a call reads and is
/// no call: a phase of a map. The plan counts what its own kernel holds, so what `kernel` holds
/// is for the caller to count, within `memory`.
///
/// # Errors
///
/// Those of [`execute_then`]; [`Error::Invalid`] for a plan that runs no kernel: that of a query,
/// or of a result that the file keeps.
pub fn execute_with<S: ByteSource + Sync, T: Send>(
    plan: &planner::Plan,
    lists: &FileAdjacency<'_, S>,
    memory: &Memory,
    session: &mut Session,
    follow: &Follow<'_>,
    kernel: &dyn KernelRunner<T>,
) -> Result<T, RunError> {
    if plan.kept() || plan.call().entry().is_query() {
        let none = Error::Invalid("a kernel in the place of none");
        return Err(RunError::Kernel(none));
    }
    let run = |gate: &Gate<'_>, session: &mut Session, told: &mut Told<'_>| {
        let last = |edges: &Lists<'_, S>, own: &[Own<'_>], session: &Session| {
            edges.run((plan.needs(), kernel, plan.call().args()), own, session)
        };
        compute(gate, lists, session, told, last).map(|ran| ran.output)
    };
    followed(plan, lists, memory, session, follow, run, Ok)
}

/// Does `run` in the pool of `plan`, again on each plan that a count of it gives in the place of
/// the one before, then `finish` on what it made, as one run of `session`.
fn followed<S: ByteSource + Sync, A: Send, T>(
    plan: &planner::Plan,
    lists: &FileAdjacency<'_, S>,
    memory: &Memory,
    session: &mut Session,
    follow: &Follow<'_>,
    run: impl Fn(&Gate<'_>, &mut Session, &mut Told<'_>) -> Result<A, RunError> + Sync,
    finish: impl FnOnce(A) -> Result<T, RunError>,
) -> Result<T, RunError> {
    if let Some(refusal) = plan.refusal() {
        return Err(RunError::Refused(Box::new(refusal.clone())));
    }
    let session = session.on(lists.file.graph_identity().ok());
    session.drop_for(plan);
    // A run that fails gives back every reservation it made (P-22): also what it built
    // for the session to keep.
    let mut built = Built {
        kept: session.keeps(),
        session,
        completed: false,
    };
    // A query that builds nothing starts no thread.
    let pool = !plan.call().entry().is_query() || plan.builds_first().next().is_some();
    let mut told = Told::new(follow, pool);
    let mut again = None;
    let (made, goes_on) = loop {
        let plan = again.as_ref().unwrap_or(plan);
        let gate = Gate {
            plan,
            memory,
            kept: built.session.held_bytes(),
            told: follow.counted,
            next: Mutex::new(None),
        };
        let session = &mut *built.session;
        let mut work = || {
            run(&gate, session, &mut told).map_err(|e| match e {
                RunError::Kernel(Error::Spread) => {
                    RunError::Refused(Box::new(planner::Refusal::spread(plan)))
                }
                e => e,
            })
        };
        let ran = if pool {
            par::with_threads_until(plan.threads(), follow.watch, work)
                .map_err(RunError::Threads)?
                .map_err(|Stopped| RunError::Stopped)?
        } else {
            let ran = work();
            if follow.watch.stopped() {
                return Err(RunError::Stopped);
            }
            ran
        };
        let e = match ran {
            Ok(made) => break (made, gate.next().take()),
            Err(e) => e,
        };
        let next = match gate.next().take() {
            Some(next) if !next.goes_on() => next,
            goes_on => return Err(e.beyond(goes_on.as_ref().unwrap_or(plan), lists)),
        };
        // The run ended at a count, and what comes next, a run or a refusal, reads nothing
        // that it built or that its session kept beside it.
        built.session.drop_beside(&next);
        if let Some(refusal) = next.refusal() {
            return Err(RunError::Refused(Box::new(refusal.clone())));
        }
        next.claim_again(memory, built.session.held_bytes());
        again = Some(next);
    };
    let plan = goes_on.as_ref().or(again.as_ref()).unwrap_or(plan);
    let out = finish(made).map_err(|e| e.beyond(plan, lists))?;
    built.completed = true;
    Ok(out)
}

/// What a caller was told of a run, and its times, over the times that it began.
struct Told<'a> {
    follow: &'a Follow<'a>,
    /// Whether the run has a pool of its own, and not the calling thread alone.
    pool: bool,
    /// The phases that began.
    phases: Vec<&'static str>,
    /// The wall time when the first did.
    fixed_ns: Option<u64>,
    /// The processor time of the threads of this pool when its first phase began.
    from_ns: Option<u64>,
    /// The processor time of each pool from there on, together; `None` where the clock has
    /// none.
    cpu_ns: Option<u64>,
}

impl<'a> Told<'a> {
    fn new(follow: &'a Follow<'a>, pool: bool) -> Self {
        Self {
            follow,
            pool,
            phases: Vec::new(),
            fixed_ns: None,
            from_ns: None,
            cpu_ns: Some(0),
        }
    }

    /// The processor time of the threads of this pool: other work in the process is not
    /// counted, for a run has a pool of its own.
    fn pool_ns(&self) -> Option<u64> {
        let clock = self.follow.clock?;
        if self.pool {
            par::sum_over_threads(|| clock.thread_cpu_ns())
        } else {
            clock.thread_cpu_ns()
        }
    }

    /// Phase `p` begins, a pass of which reads `pass` entries.
    fn begin(&mut self, p: &planner::Phase, pass: u64) {
        if self.from_ns.is_none() {
            self.from_ns = self.pool_ns();
        }
        if self.fixed_ns.is_none() {
            self.fixed_ns = self.follow.clock.map(Clock::now_ns);
        }
        if !self.phases.contains(&p.name) {
            self.phases.push(p.name);
            (self.follow.begin)(p, pass);
        }
    }

    /// The work of this pool ends: the times of the run until here.
    fn end(&mut self) -> RunFacts {
        let spent = self.from_ns.take().zip(self.pool_ns());
        self.cpu_ns = (self.cpu_ns.zip(spent)).map(|(sum, (a, b))| sum + b.saturating_sub(a));
        RunFacts {
            fixed_ns: self.fixed_ns,
            wall_ns: self.follow.clock.map(Clock::now_ns),
            cpu_ns: self.cpu_ns,
            ..RunFacts::default()
        }
    }
}

/// Runs the kernel of the plan of `gate` on the threads of the current pool, on the lists of
/// the file that it names and of `session`.
fn attempt<S: ByteSource + Sync>(
    gate: &Gate<'_>,
    lists: &FileAdjacency<'_, S>,
    session: &mut Session,
    told: &mut Told<'_>,
) -> Result<Table, RunError> {
    let (plan, call, follow) = (gate.plan, gate.plan.call(), told.follow);
    let ran = compute(gate, lists, session, told, |edges, own, session| {
        let (mut output, passes) = match call.entry().runs {
            Runs::Kernel(kernel) => edges.run((plan.needs(), kernel, call.args()), own, session)?,
            Runs::Query(query) => (edges.query(query, session, follow)?, 0),
        };
        if plan.builds(Representation::Degrees) {
            let out = adjacency(lists.index, lists.data)?;
            let inn = edges.lists(Representation::InLists, session)?;
            let degrees = represent::projection_degrees(&out, &inn, gate.memory)?;
            let columns = call.result(plan.shape()).columns.iter();
            let before = columns.take_while(|c| c.name != Representation::DEGREE);
            let at = before.count().min(output.columns.len());
            let degrees = (Representation::DEGREE, Column::U32(degrees));
            output.columns.insert(at, degrees);
        }
        Ok((output, passes))
    })?;
    // The estimate counts what the peak of the run's budget measures (P-9).
    let estimate = gate.next().as_ref().unwrap_or(plan).run_bytes();
    let mut table = Table::new(call.result(plan.shape()), ran.output, lists.index.nodes())?;
    // The digests are those of the file that the run read: the one at its path when the
    // result is stored may be another.
    if let Some(column) = weights::input(lists.file, call, lists.directed)? {
        let digest = lists.file.column_digest(&column)?;
        table.inputs.push((column, digest));
    }
    table.run = RunFacts {
        regime: Some(plan.regime()),
        read_mode: Some(ran.reads.mode),
        bytes_read: ran.reads.bytes,
        read_ns: ran.reads.ns,
        passes: Some(ran.passes),
        threads: u32::try_from(plan.threads().get()).ok(),
        estimate: Some(estimate),
        ..RunFacts::default()
    };
    Ok(table)
}

/// What a run builds for its session: dropped again unless the run completed, also
/// when the run unwinds.
struct Built<'a> {
    session: &'a mut Session,
    /// What the session kept when the run began ([`Session::keeps`]).
    kept: Vec<Representation>,
    completed: bool,
}

impl Drop for Built<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.session.drop_built(&self.kept);
        }
    }
}

/// The checkpoint of the run of `plan` in `memory`, whose session kept `kept` bytes when
/// the run began: the plan of the same run with what its kernel counted last, `told` to who
/// follows it.
struct Gate<'a> {
    plan: &'a planner::Plan,
    memory: &'a Memory,
    kept: u64,
    told: &'a (dyn Fn(&planner::Plan, &planner::Plan) + Sync),
    next: Mutex<Option<planner::Plan>>,
}

impl fmt::Debug for Gate<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gate")
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl Gate<'_> {
    fn next(&self) -> MutexGuard<'_, Option<planner::Plan>> {
        self.next.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Checkpoint for Gate<'_> {
    /// Plans the run again with what it counted. When it goes on, lowers its claim to that
    /// plan. When it does not, the error says by how much: the engine reports the plan's
    /// refusal in its place, or begins the run again on that plan.
    fn reached(&self, counted: &[(&'static str, Holds)]) -> Result<bool, InsufficientBudget> {
        let before = self.next().take();
        let was = before.as_ref().unwrap_or(self.plan);
        let next = self.plan.counted(counted);
        if next.fits() {
            (self.told)(was, &next);
        }
        let goes_on = if next.goes_on() {
            let open = next.band() == planner::Band::Checkpoint;
            if !open {
                next.trim(self.memory, self.kept);
            }
            Ok(open)
        } else {
            let available = self.memory.available();
            let short = next.counting_bytes().saturating_sub(next.budget());
            Err(InsufficientBudget::new(
                next.call().name(),
                available.saturating_add(short),
                available,
            ))
        };
        *self.next() = Some(next);
        goes_on
    }
}

/// How a run read its edges: the read mode its stream got, the bytes it read, and the
/// time it waited for reads by the caller's clock; `None` when it read them in place.
struct Reads {
    mode: ReadMode,
    bytes: Option<u64>,
    ns: Option<u64>,
}

/// In place, through a memory map or from memory.
const IN_PLACE: Reads = Reads {
    mode: ReadMode::Mapped,
    bytes: None,
    ns: None,
};

/// What [`compute`] gives: the kernel's output, how it read its edges, and the passes it
/// made.
struct Ran<T> {
    output: T,
    reads: Reads,
    passes: u64,
}

/// What a run reads its lists through: its plan, the graph file, and the out-lists as the
/// plan reads them.
struct Lists<'a, S: ByteSource> {
    plan: &'a planner::Plan,
    file: &'a FileAdjacency<'a, S>,
    /// The compressed out-lists, in place or as a stream; `None` on the raw tier, which
    /// reads the copy the session keeps.
    out: Option<Compressed<'a>>,
    memory: &'a Memory,
    gate: &'a Gate<'a>,
}

impl<S: ByteSource + Sync> Lists<'_, S> {
    /// Whether a reader of these `needs` reads `rep`, one that the plan supplies.
    fn reads(&self, needs: &Needs, rep: Representation) -> bool {
        needs.uses(rep) && self.plan.supply(rep).is_some()
    }

    /// Whether a reader of these `needs` reads the lists of the file where they are: not
    /// what the session keeps in their place, and not as a stream, which advises its own
    /// reads.
    fn in_place(&self, needs: &Needs) -> bool {
        self.out.is_some()
            && self.plan.regime() != planner::Regime::Streamed
            && !self.reads(needs, Representation::Projection)
    }

    /// The entries that one pass of a kernel of these `needs` reads.
    fn pass(&self, needs: &Needs, session: &Session) -> Result<u64, Error> {
        if self.out.is_some() && self.reads(needs, Representation::Projection) {
            let both = self.lists(Representation::Projection, session)?;
            return Ok(both.index().entries());
        }
        // The projection's degrees are counted from both lists.
        let directions = 1 + u64::from(self.plan.builds(Representation::Degrees));
        Ok(directions * self.file.index.entries())
    }

    /// The entries that one pass of a build of a form of the lists reads: those of the
    /// out-lists, and of the in-lists if it is `from` them too.
    fn pass_of_build(&self, from: &Needs) -> u64 {
        let directions = 1 + u64::from(from.uses(Representation::InLists));
        directions * self.file.index.entries()
    }

    /// The lists of `rep`, held in memory: the file's, when the plan supplies them from
    /// it, else those that `session` keeps.
    fn lists<'l>(
        &'l self,
        rep: Representation,
        session: &'l Session,
    ) -> Result<Adjacency<'l>, Error> {
        match self.file.supplied(self.plan, rep) {
            Some((index, data)) => adjacency(index, data),
            None => {
                let kept = session.get::<Encoded>(rep);
                kept.ok_or(Error::Invalid("lists that the session does not keep"))?
                    .adjacency()
            }
        }
    }

    /// Runs `kernel` with `args` on the lists that the plan gives to a reader of these
    /// `needs`, from the file and from `session`, with the representations `own` of its
    /// entry: the raw copy; or the projection, as the lists of an undirected graph; or the
    /// out-lists, with the in-lists beside them. Also gives the passes it made.
    fn run<T>(
        &self,
        (needs, kernel, args): (&Needs, &dyn KernelRunner<T>, &Args),
        own: &[Own<'_>],
        session: &Session,
    ) -> Result<(T, u64), RunError> {
        let (settings, directed) = (self.plan.settings(), self.file.directed);
        let loopless = needs.asks_loopless() && self.file.loopless(self.memory)?;
        let weights = weights::reads(needs)
            .then(|| {
                Weights::of(
                    self.file,
                    [self.plan.weighs(), self.plan.edges()],
                    (needs, self.plan.shape()),
                    self.memory,
                )
            })
            .transpose()?;
        let beside = |inn: Option<&AdjacencyIndex>| match &weights {
            Some(weights) => weights.beside(needs, self.file.index, inn),
            None => Ok(Beside::NONE),
        };
        let Some(out) = &self.out else {
            let copy = session.get::<Raw<'static>>(Representation::Raw);
            let copy = copy.ok_or(Error::Invalid("no raw copy"))?;
            return self.alone(
                (kernel, args),
                copy,
                directed,
                &beside(None)?,
                own,
                loopless,
            );
        };
        if self.reads(needs, Representation::Projection) {
            let both = self.lists(Representation::Projection, session)?;
            let beside = match &weights {
                Some(weights) => {
                    let out = adjacency(self.file.index, self.file.data)?;
                    let inn = self.lists(Representation::InLists, session)?;
                    weights.of_projection(both.index(), &out, &inn)?
                }
                None => Beside::NONE,
            };
            let both = Compressed::new(both);
            return self.alone((kernel, args), &both, false, &beside, own, loopless);
        }
        if !self.reads(needs, Representation::InLists) {
            return self.alone((kernel, args), out, directed, &beside(None)?, own, loopless);
        }
        let (index, inn) = self.in_lists(session)?;
        let beside = beside(Some(index))?;
        EdgeMap::with_pair(out, &inn, self.memory, settings, |o, i| {
            let lanes = KernelInput {
                inn: Some(&i),
                ..KernelInput::out(&o, directed)
                    .with_loopless(loopless)
                    .with_settings(settings)
                    .with_checkpoint(self.gate)
                    .with_own(own)
            };
            let made = kernel.compressed(args, &beside.on(lanes), self.memory)?;
            Ok::<_, Error>((made, o.scans() + i.scans()))
        })?
        .map_err(RunError::Kernel)
    }

    /// The in-lists that the plan supplies, with their index.
    fn in_lists<'l>(
        &'l self,
        session: &'l Session,
    ) -> Result<(&'l AdjacencyIndex, Compressed<'l>), Error> {
        Ok(
            match self.file.supplied(self.plan, Representation::InLists) {
                Some((index, data)) => (index, Compressed::mapped(index, data)?),
                None => {
                    let kept = self.lists(Representation::InLists, session)?;
                    (kept.index(), Compressed::new(kept))
                }
            },
        )
    }

    /// Runs the `query` of the plan on the out-lists, and on the in-lists when the plan
    /// supplies them, with what the file says of their pairs, until the watch of `follow` stops
    /// it or its `timeout` is over by the clock of `follow`: a caller without one gives no
    /// query that has a `timeout`.
    fn query(
        &self,
        query: Query,
        session: &Session,
        follow: &Follow<'_>,
    ) -> Result<Output, RunError> {
        let (needs, args) = (self.plan.needs(), self.plan.call().args());
        let out = self.out.as_ref();
        let out = out.ok_or(Error::Invalid("a query reads the compressed lists"))?;
        let inn = self.reads(needs, Representation::InLists);
        let inn = inn.then(|| self.in_lists(session)).transpose()?;
        let weights = Weights::of(
            self.file,
            [self.plan.weighs(), self.plan.edges()],
            (needs, self.plan.shape()),
            self.memory,
        )?;
        let of_out = weights.pairs(needs, false, self.file.index.entries())?;
        let of_inn = (inn.as_ref())
            .map(|(index, _)| weights.pairs(needs, true, index.entries()))
            .transpose()?;
        let seconds = match args.value(TIMEOUT) {
            Some(&Value::Real(seconds)) => Some(seconds),
            _ => None,
        };
        let limit = follow.clock.zip(seconds);
        let limit = limit.map(|(clock, seconds)| (clock, clock.now_ns(), seconds));
        let deadline = || {
            let over = |(clock, start, seconds): (&dyn Clock, u64, f64)| {
                let spent = Duration::from_nanos(clock.now_ns().saturating_sub(start));
                spent.as_secs_f64() >= seconds
            };
            follow.watch.stopped()
                || follow.stop.is_some_and(|stop| stop())
                || limit.is_some_and(over)
        };
        let input = QueryInput {
            out,
            inn: inn.as_ref().map(|(_, lists)| lists),
            directed: self.file.directed,
            pairs: [
                of_out.values(),
                of_inn
                    .as_ref()
                    .map_or_else(PairValues::default, Pairs::values),
            ],
            deadline: &deadline,
        };
        Ok(query(args, &input, self.memory)?)
    }

    /// Runs `kernel` with `args` on the lists `source` of a graph that is `directed` or
    /// not, and known to be `loopless` or not, with what it reads `beside` them; also gives
    /// the passes it made.
    fn alone<T, L: Source>(
        &self,
        (kernel, args): (&dyn KernelRunner<T>, &Args),
        source: &L,
        directed: bool,
        beside: &Beside<'_, S>,
        own: &[Own<'_>],
        loopless: bool,
    ) -> Result<(T, u64), RunError> {
        let settings = self.plan.settings();
        let ran = EdgeMap::with(source, self.memory, settings, |p| {
            let lanes = KernelInput::out(&p, directed)
                .with_loopless(loopless)
                .with_settings(settings)
                .with_checkpoint(self.gate)
                .with_own(own);
            let made = L::run(kernel, args, &beside.on(lanes), self.memory)?;
            Ok((made, p.scans()))
        });
        ran.map_err(RunError::Kernel)
    }
}

/// The advice of a phase on the file's lists, which stay mapped after the run: it ends with
/// the phase, also when a stop, an error or a panic does.
struct Advised<'a, F: Fn(AccessHint)>(&'a F);

impl<F: Fn(AccessHint)> Drop for Advised<'_, F> {
    fn drop(&mut self) {
        (self.0)(AccessHint::Normal);
    }
}

/// Does `last`, the work of a run, which also gives the passes it made, on the tier of the plan
/// of `gate`: the raw copy of the out-lists, or the compressed lists of `lists`, held in memory
/// or streamed in the plan's read mode; after the builds of the representations the plan builds
/// first, for the session to keep or for `last` to free. `told` hears of each phase as it
/// starts, and a stream's reads are timed by its clock.
fn compute<S: ByteSource + Sync, T>(
    gate: &Gate<'_>,
    lists: &FileAdjacency<'_, S>,
    session: &mut Session,
    told: &mut Told<'_>,
    last: impl FnOnce(&Lists<'_, S>, &[Own<'_>], &Session) -> Result<(T, u64), RunError>,
) -> Result<Ran<T>, RunError> {
    let (plan, memory, clock) = (gate.plan, gate.memory, told.follow.clock);
    // Whatever its end, the run leaves what it holds of the file through the system.
    session.left = session.left.at_least(plan.files());
    let advise = |hint| {
        let supplied = |&rep| Some(lists.supplied(plan, rep)?.1);
        let beside = Representation::ALL.iter().filter_map(supplied);
        for data in std::iter::once(lists.data).chain(beside) {
            data.source().advise(0..data.len(), hint);
        }
    };
    let mut phases = plan.phases().iter();
    // The next phase begins; its reads of the file's lists where they are get its advice,
    // which ends when what this gives is dropped.
    let mut next = |in_place: bool, pass: u64| {
        let p = phases.next()?;
        told.begin(p, pass);
        let advised = in_place && p.bytes_read.is_none_or(|b| b.high > 0);
        advised.then(|| {
            advise(p.advice);
            Advised(&advise)
        })
    };
    // The stream advises its own reads, by phase. Opening it for direct reads opens
    // the file again: part of the fixed cost, before the first phase.
    // Invariant: the caller gives `lists.stream` for a graph whose facts say it is
    // stored (`planner::GraphFacts::stored`), so a plan whose read mode is not mapped
    // reads the data part through that stream alone, never through `lists.data`. Its
    // reserve counts no page tables for that part, and no index of it when the read
    // is direct (`planner::Plan::files`).
    let streams = plan.regime() == planner::Regime::Streamed;
    let (data, mode) = match lists.stream {
        Some(part) if streams && plan.read_mode() != ReadMode::Mapped => {
            part.stream(plan.read_mode())
        }
        _ => (lists.data.source(), ReadMode::Mapped),
    };
    let timed = clock
        .filter(|_| mode != ReadMode::Mapped)
        .map(|c| Timed::new(data, c));
    let data = (timed.as_ref()).map_or(data, |t| t as &(dyn ByteSource + Sync));
    let edges = Lists {
        plan,
        file: lists,
        out: match plan.tier() {
            Tier::Raw => None,
            Tier::Compressed if streams => Some(Compressed::streamed(
                lists.index,
                lists.data.through(data),
                plan.window(),
            )?),
            Tier::Compressed => Some(Compressed::mapped(lists.index, lists.data)?),
        },
        memory,
        gate,
    };
    let mut passes = 0;
    let mut own = Vec::new();
    for (d, kept) in plan.builds_first() {
        let advised = match kept.build {
            Builder::Lists(..) => next(true, edges.pass_of_build(&d.from)),
            Builder::Own(_) => next(edges.in_place(&d.from), edges.pass(&d.from, session)?),
        };
        session.kept.retain(|k| k.rep != d.rep);
        let built = match kept.build {
            Builder::Lists(_, build) => {
                let out = adjacency(lists.index, lists.data)?;
                let from = Representation::ALL.iter().filter(|&&rep| d.from.uses(rep));
                let from = from
                    .map(|&rep| edges.lists(rep, session))
                    .collect::<Result<Vec<_>, _>>()?;
                build(&out, &from, memory).map_err(RunError::Kernel)
            }
            Builder::Own(own) => {
                let built = edges.run((&d.from, own.build, &Args::NONE), &[], session);
                built.map(|(value, made)| {
                    passes += made;
                    value
                })
            }
        };
        drop(advised);
        let built = built?;
        match d.rep {
            Representation::Own(declared) if plan.supply(d.rep) == Some(Supply::Alone) => {
                own.push(Own::alone(declared, built.0));
            }
            rep => session.keep(rep, built),
        }
    }
    let needs = plan.needs();
    let pass = edges.pass(needs, session)?;
    let advised = next(edges.in_place(needs), pass);
    for &d in needs.declared() {
        own.extend((session.value(Representation::Own(d))).map(|value| Own::kept(d, value)));
    }
    let (output, made) = last(&edges, &own, session)?;
    drop(advised);
    Ok(Ran {
        output,
        reads: match (mode, &edges.out) {
            (ReadMode::Mapped, _) | (_, None) => IN_PLACE,
            (mode, Some(stream)) => Reads {
                mode,
                bytes: Some(stream.bytes_read()),
                ns: timed.as_ref().and_then(Timed::ns),
            },
        },
        passes: passes + made,
    })
}

/// The adjacency of `index` over `data`, held in memory.
fn adjacency<'a>(index: &'a AdjacencyIndex, data: DataPart<'a>) -> Result<Adjacency<'a>, Error> {
    if !data.in_memory() {
        return Err(Error::Invalid("the data part is not in memory"));
    }
    Adjacency::of(index, data).map_err(Error::Format)
}

/// Runs `call` on `lanes` within `memory`, through its entry's kernel. On a directed
/// graph, a call that reads the projection gets it from the caller (as [`execute`]
/// merges it), as the lists of an undirected graph; a column of the projection's degrees
/// is the caller's too. A call that reads an edge property gets it as the lanes' weights
/// or values, and one that counts the edges of a pair as it scans, as the lanes' edges.
///
/// # Errors
///
/// [`RunError::Unsupported`] when the entry of `call` says it cannot run on this graph
/// ([`Call::needs`]), or when the lanes lack the in-lists, the projection or the edge
/// property the call needs; the kernel's errors.
pub fn run<S: Source>(
    call: &Call,
    lanes: &KernelInput<'_, '_, '_, S>,
    memory: &Memory,
) -> Result<Output, RunError> {
    let needs = call
        .needs(lanes.directed)
        .map_err(|u| RunError::Unsupported(CannotRun::Declared(u)))?;
    if lanes.directed && needs.requires_in() && lanes.inn.is_none() {
        return Err(RunError::Unsupported(CannotRun::LacksInLists));
    }
    if lanes.directed && needs.reads(Representation::Projection) {
        return Err(RunError::Unsupported(CannotRun::LacksProjection));
    }
    if (needs.reads(Representation::Property) && lanes.weights[0].is_none())
        || (needs.reads(Representation::Values) && lanes.values[0].is_none())
    {
        return Err(RunError::Unsupported(CannotRun::LacksProperty));
    }
    Ok(call.run(lanes, memory)?)
}
