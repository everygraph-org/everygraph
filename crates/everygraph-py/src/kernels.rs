// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The whole-graph algorithms of `docs/api-sketch.md` § 3.2, each planned by
//! `everygraph_engine::planner::plan` and carried out by `run::execute` on the lists
//! the file holds (`run` says which each reads), in the session of its graph, through
//! `everygraph_host` as the command line does.
//!
//! The streamed regime reads the data part in the read mode of its plan, from the file
//! the graph holds open (`everygraph_io::FileRange`); the other regimes read the memory
//! map. Nothing here opens a stream: the engine does, as the plan says.
//!
//! A result on the whole graph of a file is looked up in the file before it is computed
//! and kept there after (`docs/api-sketch.md` § 2.8). The lookup reads the file's table
//! of contents again, by positional reads of the file the graph holds open, since a
//! result committed after the graph was opened lies beyond the range it maps.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use arrow_array::types::{Float32Type, Float64Type, Int64Type, UInt32Type, UInt64Type};
use everygraph_core::{AccessHint, Budget, Memory, MemoryError, ReadMode, untracked};
use everygraph_engine::planner::{self, Force, Keep, Origin, Request, Tier};
use everygraph_engine::run::{self, Call, Column, Follow, RunError, Session, Table};
use everygraph_format::container::Container;
use everygraph_host::message;
use everygraph_host::render::Surface;
use everygraph_host::{DataParts, PartsError, PlanError};
use everygraph_ingest::graph::OpenError;
use everygraph_io::CallClock;
use everygraph_kernels::edge_map::Error as KernelError;
use everygraph_kernels::operation::REGIMES;
use everygraph_kernels::result::{Domain, Fact, First, is_valid, regime_name};

use crate::error::{self, Failure};
use crate::graph::{self, Shared};
use crate::run::{Calculating, Event, Events};
use crate::source::Bytes;
use crate::{table, text};

/// What a call returns: its columns in order, its rows when they are not one per node,
/// the facts its kernel measured with the detail of its phase line, and what the
/// executor measured of its run, as JSON.
pub(crate) struct Computed {
    pub(crate) columns: Vec<(&'static str, table::Column)>,
    pub(crate) rows: Option<usize>,
    pub(crate) first: First,
    pub(crate) facts: Vec<(&'static str, Fact)>,
    pub(crate) detail: String,
    /// The text of the warning of a run that did not converge.
    pub(crate) unconverged: Option<String>,
    pub(crate) run: String,
    /// What the plan counted for the call's own budget, and the most that budget held
    /// (`docs/ux-contract.md` P-9): of this call, also when the file served its result.
    pub(crate) estimate: Option<(u64, u64)>,
}

/// How a call was asked to run (`docs/api-sketch.md` § 2.4): the budget and the most
/// threads, each with where it came from, and the choices a test forces.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CallOptions {
    pub(crate) memory: Option<(u64, Origin)>,
    pub(crate) threads: Option<(NonZeroUsize, Origin)>,
    pub(crate) keep: Keep,
    pub(crate) force: Force,
}

/// The choices of `fields`, each a field of the engine's `Force` with its value by its
/// name in the plan: the private `_force=` of a call, for tests.
///
/// # Errors
///
/// What is wrong with a field or its value.
pub(crate) fn force(fields: &HashMap<String, String>) -> Result<Force, String> {
    let mut force = Force::default();
    for (field, value) in fields {
        let v = value.as_str();
        let bad = || format!("_force: {field}={v:?} is not a value it can take");
        match field.as_str() {
            "regime" => {
                let found = REGIMES.iter().copied().find(|&r| regime_name(r) == v);
                force.regime = Some(found.ok_or_else(bad)?);
            }
            "tier" => {
                force.tier = Some(match v {
                    "compressed" => Tier::Compressed,
                    "raw" => Tier::Raw,
                    _ => return Err(bad()),
                });
            }
            "advice" => {
                force.advice = Some(match v {
                    "normal" => AccessHint::Normal,
                    "sequential" => AccessHint::Sequential,
                    "random" => AccessHint::Random,
                    "willneed" => AccessHint::WillNeed,
                    _ => return Err(bad()),
                });
            }
            "threads" => force.threads = Some(v.parse().map_err(|_| bad())?),
            "read_mode" => force.read_mode = Some(ReadMode::from_name(v).ok_or_else(bad)?),
            _ => {
                return Err(format!(
                    "_force: {field} is not a choice (regime, tier, advice, threads, read_mode)"
                ));
            }
        }
    }
    Ok(force)
}

/// Where a setting came from, as the package names it.
pub(crate) fn origin(name: &str) -> Origin {
    match name {
        "argument" => Origin::Argument,
        // The call that gave the graph its own budget and threads.
        "eg.open" | "eg.read" => Origin::Graph,
        "environment" => Origin::Environment,
        _ => Origin::Default,
    }
}

/// The parts of `g` that `op` reads: its data parts, its events, and its file read
/// again for the results committed since it was opened.
pub(crate) fn parts<'a>(g: &'a Shared, op: &Call) -> Result<DataParts<'a, Bytes>, Failure> {
    let results = g
        .opened()
        .reread()
        .and_then(|s| Container::open(Bytes::Read(s)).ok());
    DataParts::of(g.opened(), results, op, g.memory()).map_err(|e| match e {
        PartsError::Events(OpenError::Budget(refused)) => error::budget(&refused, g.budget_bytes()),
        PartsError::Events(other) => Failure::new("CorruptFile").text("why", other),
        PartsError::Section(name, e) => Failure::new("CorruptFile")
            .text("section", name)
            .text("why", e),
    })
}

/// The plan of `op` on `g` as `asked`, for `session`, the graph's session, with what
/// the run that made the result it serves measured.
///
/// # Errors
///
/// A usage error for a budget above the machine (P-16), with the refusal's document;
/// a damaged file.
pub(crate) fn plan(
    g: &Shared,
    op: &Call,
    parts: &DataParts<'_, Bytes>,
    session: &Session,
    asked: CallOptions,
) -> Result<planner::Plan, Failure> {
    // Its default budget is the system's now, within what the process's ledger has left.
    let request = Request {
        memory: asked.memory,
        threads: asked.threads,
        keep: asked.keep,
        force: asked.force,
        ..Request::default()
    };
    let own = own(g, op, session);
    let machine = everygraph_host::machine(g.path());
    parts
        .plan(op, session, request, (graph::root(), own), &machine)
        .map_err(|e| match e {
            PlanError::Run(e) => failure(op, e, 0, None),
            PlanError::Refused(r) => Failure::new("UsageError").text(
                "document",
                message::refused_document(&r, message::PythonCall::Call(op)).to_string(),
            ),
        })
}

/// Bytes the process's ledger holds for the call `op` of `g` before it runs: the graph, its
/// session and the nodes that the call was given.
fn own(g: &Shared, op: &Call, session: &Session) -> u64 {
    g.held() + session.ledger_bytes() + op.args().nodes_bytes()
}

/// Bytes the process's ledger holds for other graphs and other calls than `op` of `g`,
/// beside the process's own part of the reserve.
pub(crate) fn held_elsewhere(g: &Shared, op: &Call, session: &Session) -> u64 {
    let own = own(g, op, session) + everygraph_core::PROCESS_RESERVE;
    graph::root().used().saturating_sub(own)
}

/// Runs `plan` on `g` within `memory`, the accountant of `budget`, in `session`, sending
/// a phase event to `events` as each phase begins, and timed by `clock`, started when
/// the call began; keeps a result computed on the whole graph of a file in it, with its
/// budget's peak among the facts of its run. Returns the result and, when it could not
/// be kept, why. The columns are made within the run (`run::execute_then`): when one of
/// their reservations is refused, the session keeps nothing the run built (P-22).
pub(crate) fn execute(
    g: &Shared,
    plan: &planner::Plan,
    parts: &DataParts<'_, Bytes>,
    session: &mut Session,
    (budget, memory): (&Budget, &Memory),
    (events, clock): (&Events, &CallClock),
) -> Result<(Computed, Option<String>), Failure> {
    let started = everygraph_io::now_ns();
    let untracked = untracked::Measure::start();
    let op = plan.call();
    let at_counts = message::AtCounts::of(plan);
    let follow = Follow {
        begin: &|p, pass| {
            events.send(Event::Calculate(Calculating {
                phase: p.name,
                passes: p.passes,
                pass,
                from: events.watch().read(),
            }));
        },
        counted: &|was, now| {
            for warning in at_counts.say(was, now) {
                let (document, text) = text::warning(&warning);
                events.send(Event::Warning(document, text));
            }
        },
        clock: Some(clock),
        watch: events.watch(),
    };
    let fail = |e| failure(op, e, plan.budget(), Some((plan, g.path())));
    let lists = parts.lists();
    let finish = |mut output: Table| {
        if !plan.kept() {
            output.run.measured(&budget.report(), &untracked);
        }
        // A run's record holds its own two figures; a kept result's record is of the run
        // that made it, so the lookup's are the plan's and its budget's.
        let estimate = if plan.kept() {
            Some((plan.run_bytes(), budget.peak()))
        } else {
            output.run.estimate.zip(output.run.peak)
        };
        let unkept = plan
            .stored()
            .then(|| everygraph_host::keep(g.opened(), op, &output, started, memory).err())
            .flatten();
        let computed = Computed {
            estimate,
            ..computed(op, output, memory)?
        };
        Ok((computed, unkept))
    };
    run::execute_then(plan, &lists, memory, session, &follow, finish).map_err(fail)
}

/// The refusal of a call asked as `asked`: its error document, and for a budget the
/// engine's verdicts on the disk and the machine, which the package writes its message
/// from with what other graphs and calls hold (story 8 of `docs/api-sketch.md`).
pub(crate) fn refused(
    r: &planner::Refusal,
    asked: message::PythonCall<'_>,
    elsewhere: u64,
) -> Failure {
    refusal(r, &message::refused_document(r, asked), elsewhere)
}

/// [`refused`], with the error document of `r` as given.
pub(crate) fn refusal(
    r: &planner::Refusal,
    document: &serde_json::Value,
    elsewhere: u64,
) -> Failure {
    let f = Failure::new("Refusal")
        .text("document", document.to_string())
        .count("held_elsewhere_bytes", elsewhere)
        .count("process_budget_bytes", graph::root().limit());
    match &r.shortfall {
        Some(s) => f
            .count("on_disk", u64::from(s.on_disk))
            .count("beyond_machine", u64::from(s.beyond_machine)),
        None => f,
    }
}

/// The failure of `op` within a budget of `budget` bytes. A reservation that the ledger
/// refused during the run is a refusal at a checkpoint (`docs/ux-contract.md` P-22): in
/// the run of a plan, on the graph file at its path if any, it is a run that needs more
/// than its plan counted, which the plan's bound and the path tell the message.
fn failure(
    op: &Call,
    e: RunError,
    budget: u64,
    run: Option<(&planner::Plan, Option<&Path>)>,
) -> Failure {
    match e {
        RunError::Kernel(KernelError::Memory(MemoryError::Budget(refused))) => {
            let f = error::budget(&refused, budget);
            let Some((plan, path)) = run else {
                return f.text("when", "checkpoint");
            };
            let mut f = f.text("kind", "overrun");
            if plan.bounded() {
                f = f.count("counted_bytes", plan.peak_bytes());
            }
            if let Some(path) = path {
                f = f.text("path", path.display());
            }
            f
        }
        RunError::Kernel(e) => error::kernel(op.name(), e, budget),
        RunError::Unsupported(why) => Failure::new("Unsupported")
            .text("operation", op.name())
            .text("reason", message::cannot(why)),
        RunError::Stored(e) => Failure::new("CorruptFile")
            .text("section", "results")
            .text("why", e),
        RunError::Refused(r) => refused(&r, message::PythonCall::Call(op), 0),
        RunError::Threads(e) => Failure::new("EverygraphError")
            .text("message", format!("Cannot start the threads: {e}.")),
        // What asked for the stop is raised in its place (`crate::run::run`).
        RunError::Stopped => Failure::new("EverygraphError").text("message", "Stopped."),
    }
}

/// The columns of `output`, their bitmaps held under `memory`, its facts and its run's.
fn computed(op: &Call, output: Table, memory: &Memory) -> Result<Computed, RunError> {
    let first = output.schema().first;
    let rows = (output.schema().domain != Domain::Nodes).then(|| output.rows());
    let facts = output.facts().map(|(f, v)| (f.name, v)).collect();
    let detail = everygraph_host::text::phase_detail(output.facts(), message::tolerance(op), " · ");
    let unconverged = message::not_converged(Surface::Python, op, output.facts());
    let run = run::run_json(&output.run).to_string();
    let mut columns = Vec::new();
    for (spec, column, valid) in output.into_columns() {
        let valid = valid.as_ref();
        let values = match column {
            // An absent node is NULL in either form.
            Column::Node(values) => {
                let ids = (0..values.len())
                    .map(|v| {
                        if is_valid(valid, v) {
                            values[v]
                        } else {
                            table::NULL
                        }
                    })
                    .collect();
                table::Column::Ids(table::Ids::Some(Arc::new(ids)), spec.nullable)
            }
            Column::U32(values) => table::Column::Values(
                table::lend_valid::<UInt32Type>(values, valid, memory)?,
                spec.nullable,
            ),
            Column::U64(values) => table::Column::Values(
                table::lend_valid::<UInt64Type>(values, valid, memory)?,
                spec.nullable,
            ),
            Column::I64(values) => table::Column::Values(
                table::lend_valid::<Int64Type>(values, valid, memory)?,
                spec.nullable,
            ),
            Column::F64(values) => table::Column::Values(
                table::lend_valid::<Float64Type>(values, valid, memory)?,
                spec.nullable,
            ),
            Column::F32(values) => table::Column::Values(
                table::lend_valid::<Float32Type>(values, valid, memory)?,
                spec.nullable,
            ),
            Column::Bool(values) => {
                table::Column::Values(table::lend_bool(&values, valid, memory)?, spec.nullable)
            }
        };
        columns.push((spec.name, values));
    }
    Ok(Computed {
        columns,
        rows,
        first,
        facts,
        detail,
        unconverged: unconverged.map(|warning| warning.headline),
        run,
        estimate: None,
    })
}
