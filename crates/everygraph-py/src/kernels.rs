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
use everygraph_core::par::Watch;
use everygraph_core::{AccessHint, Budget, Memory, ReadMode, untracked};
use everygraph_engine::planner::{self, Force, Keep, Origin, Request, Tier};
use everygraph_engine::run::{self, Call, Column, Follow, RunError, Session, Table};
use everygraph_format::container::Container;
use everygraph_host::message;
use everygraph_host::render::Surface;
use everygraph_host::{DataParts, PlanError};
use everygraph_ingest::graph::OpenError;
use everygraph_io::CallClock;
use everygraph_kernels::operation::REGIMES;
use everygraph_kernels::result::{Domain, EdgeNames, Fact, is_valid, regime_name};

use crate::error::{self, Failure};
use crate::graph::{self, Shared};
use crate::run::{Calculating, Event, Events};
use crate::source::Bytes;
use crate::{table, text};

/// What a call returns: its columns in order, its rows when they are not one per node,
/// the facts its kernel measured with the detail of its phase line, and what the
/// executor measured of its run, as JSON.
pub(crate) struct Computed {
    pub(crate) columns: Vec<(String, table::Column)>,
    pub(crate) rows: Option<usize>,
    pub(crate) first: (&'static str, String),
    pub(crate) facts: Vec<(&'static str, Fact)>,
    pub(crate) detail: String,
    /// The text of the warning of a run that did not converge.
    pub(crate) unconverged: Option<String>,
    /// How it was cut short, as a document, as its footer says it, and the text of its warning.
    pub(crate) cut: Option<[String; 3]>,
    pub(crate) run: String,
    /// What the plan counted for the call's own budget, and the most that budget held
    /// (`docs/ux-contract.md` P-9): of this call, also when the file served its result.
    pub(crate) estimate: Option<(u64, u64)>,
}

/// How a call was asked to run (`docs/api-sketch.md` § 2.4): the budget and the most
/// threads, each with where it came from, the choices a test forces, and whether it is only
/// planned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CallOptions {
    pub(crate) memory: Option<(u64, Origin)>,
    pub(crate) threads: Option<(NonZeroUsize, Origin)>,
    pub(crate) keep: Keep,
    pub(crate) force: Force,
    pub(crate) dry_run: bool,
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
    DataParts::of(g.opened(), results, op).map_err(|e| unopened(g, e))
}

/// Opens what `parts` hold for a run that is planned with them, in the ledger of the process: the
/// budget that the call `asked` for may be more than that of the graph.
pub(crate) fn open_parts(
    g: &Shared,
    parts: &mut DataParts<'_, Bytes>,
    asked: CallOptions,
) -> Result<(), Failure> {
    let root = graph::root();
    planner::raise_to_given(root, asked.memory);
    let memory = Memory::from(Arc::clone(root));
    parts.open(&memory).map_err(|e| unopened(g, e))
}

/// The error of a part of `g` that does not open.
fn unopened(g: &Shared, e: OpenError) -> Failure {
    match e {
        OpenError::Budget(refused) => error::budget(&refused, graph::root().limit()),
        OpenError::Read(e) => error::stored(g.path(), e.into()),
        other => error::corrupt(g.path(), other),
    }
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
    // What the process's ledger holds for the call before it runs: the graph, its session and
    // the nodes that it is given, which a dry run only counts.
    let nodes = if asked.dry_run {
        0
    } else {
        op.args().nodes_bytes()
    };
    let own = g.held() + session.ledger_bytes() + nodes;
    let machine = everygraph_host::machine(g.path());
    parts
        .plan(op, session, request, (graph::root(), own), &machine)
        .map_err(|e| match e {
            PlanError::Run(e) => failure(op, e, 0, g.path()),
            PlanError::Refused(r) => Failure::new("UsageError").text(
                "document",
                message::refused_document(&r, message::PythonCall::Call(op)).to_string(),
            ),
        })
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
        stop: None,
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
    let fail = |e| failure(op, e, plan.budget(), g.path());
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
            ..computed(op, output, &g.opened().edge_names(), memory)?
        };
        Ok((computed, unkept))
    };
    run::execute_then(plan, &lists, memory, session, &follow, finish).map_err(fail)
}

/// The answer of the query `op` on `g` in the budget `memory`, and the most bytes that it held:
/// planned, admitted and run as every call, in `session`. `watch` stops it, and so does `stop`,
/// which it asks on the thread that computes.
pub(crate) fn answer(
    g: &Shared,
    op: &Call,
    memory: Option<(u64, Origin)>,
    session: &mut Session,
    (watch, stop): (&Arc<Watch>, Option<&(dyn Fn() -> bool + Sync)>),
) -> Result<(Computed, u64), Failure> {
    let clock = CallClock::start();
    let mut parts = DataParts::of(g.opened(), None, op).map_err(|e| unopened(g, e))?;
    let asked = CallOptions {
        memory,
        threads: None,
        keep: Keep::Apart,
        force: Force::default(),
        dry_run: false,
    };
    let plan = plan(g, op, &parts, session, asked)?;
    if plan.refusal().is_none() {
        open_parts(g, &mut parts, asked)?;
    }
    let grant = plan.admit(graph::root(), session).map_err(|p| {
        let refusal = p.refusal().expect("a plan that was not admitted");
        refused(refusal, message::PythonCall::Call(op))
    })?;
    let untracked = untracked::Measure::start();
    let follow = Follow {
        begin: &|_, _| {},
        counted: &|_, _| {},
        clock: Some(&clock),
        watch,
        stop,
    };
    let (lists, held) = (parts.lists(), grant.memory());
    let finish = |mut output: Table| {
        output.run.measured(&grant.budget().report(), &untracked);
        computed(op, output, &g.opened().edge_names(), &held)
    };
    let computed = run::execute_then(grant.plan(), &lists, &held, session, &follow, finish)
        .map_err(|e| failure(op, e, grant.plan().budget(), g.path()))?;
    Ok((computed, grant.peak()))
}

/// The refusal of a call asked as `asked`: its error document, and for a budget the
/// engine's verdicts on the disk and the machine, which the package writes its message
/// from (story 8 of `docs/api-sketch.md`).
pub(crate) fn refused(r: &planner::Refusal, asked: message::PythonCall<'_>) -> Failure {
    refusal(r, &message::refused_document(r, asked))
}

/// [`refused`], with the error document of `r` as given.
pub(crate) fn refusal(r: &planner::Refusal, document: &serde_json::Value) -> Failure {
    let f = Failure::new("Refusal").text("document", document.to_string());
    match &r.shortfall {
        Some(s) => f
            .count("on_disk", u64::from(s.on_disk))
            .count("beyond_machine", u64::from(s.beyond_machine)),
        None => f,
    }
}

/// The failure of `op` within a budget of `budget` bytes, on the graph file at `path` if any.
fn failure(op: &Call, e: RunError, budget: u64, path: Option<&Path>) -> Failure {
    match e {
        RunError::BeyondPlan {
            refused,
            counted,
            longer,
        } => {
            let mut f = error::budget(&refused, budget).text("kind", "overrun");
            if let Some(counted) = counted {
                f = f.count("counted_bytes", counted);
                f = f.count("by_wrong_statistics", longer.into());
            }
            if let Some(path) = path {
                f = f.text("path", path.display());
            }
            f
        }
        RunError::Kernel(e) => error::kernel(op.name(), path, e, budget),
        RunError::Unsupported(why) => Failure::new("Unsupported")
            .text("operation", op.name())
            .text("reason", message::cannot(why)),
        RunError::Stored(e) => error::stored(path, e),
        RunError::Refused(r) => refused(&r, message::PythonCall::Call(op)),
        RunError::Threads(e) => Failure::new("EverygraphError")
            .text("message", format!("Cannot start the threads: {e}.")),
        // What asked for the stop is raised in its place (`crate::run::run`).
        RunError::Stopped => Failure::new("EverygraphError").text("message", "Stopped."),
    }
}

/// The columns of `output` with their names in a graph whose edges have these `names`, their
/// bitmaps held under `memory`, its facts and its run's.
fn computed(
    op: &Call,
    output: Table,
    names: &EdgeNames,
    memory: &Memory,
) -> Result<Computed, RunError> {
    let schema = *output.schema();
    let by = schema.first.column();
    let ranked = schema.columns.iter().find(|spec| spec.name == by);
    let by = ranked.map_or(by, |spec| names.name(&schema, spec));
    let first = (schema.first.name(), by.to_owned());
    let cut = output.truncated.map(|cut| {
        let warning = message::cut_short(Surface::Python, (op, &output, names), &cut, None);
        // On one line, as Python shows a warning.
        let ways: Vec<_> = warning.ways.iter().map(|way| way.python.as_str()).collect();
        let text = format!(
            "{} {} {}: {}.",
            warning.message,
            warning.why,
            warning.heading,
            ways.join(", ")
        );
        [
            message::truncated(op, &cut).to_string(),
            message::cut_at(op, &cut),
            text,
        ]
    });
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
            Column::I64(values) => {
                let chunks = table::lend_valid::<Int64Type>(values, valid, memory)?;
                let chunks = match names.unit(&spec) {
                    Some(unit) => table::times(chunks, unit),
                    None => chunks,
                };
                table::Column::Values(chunks, spec.nullable)
            }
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
        columns.push((names.name(&schema, &spec).to_owned(), values));
    }
    Ok(Computed {
        columns,
        rows,
        first,
        facts,
        detail,
        unconverged: unconverged.map(|warning| warning.headline),
        cut,
        run,
        estimate: None,
    })
}
