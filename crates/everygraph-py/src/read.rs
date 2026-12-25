// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `eg.read` of a text edge list (`docs/api-sketch.md` § 3.1): a `.eg` file when `out`
//! is given or the plain text is large, else a graph in memory. Where the graph goes is
//! decided once, before the plan, and kept: the plain text of a compressed input, known
//! only once it is copied, counts as the model's guess that its plan is made on. An
//! existing file built
//! from the same input with the same options is the cache and is opened; any other file
//! in the way is never replaced unless `overwrite` says so (§ 2.7).

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_core::{Budget, ByteSource, FileBytes, Memory, MemoryAccountant};
use everygraph_engine::planner::{self, Origin, Request};
use everygraph_format::container::Provenance;
use everygraph_host::build::{self, NotAdmitted, PrepareError, Prepared};
use everygraph_host::message::PythonCall;
use everygraph_host::render;
use everygraph_ingest::build::{BuildError, BuildPhase, Duplicates, Report, Sample, SelfLoops};
use everygraph_ingest::native::{
    self, Call, Held, Leftover, Output, ResumePoint, Spec, WriteError, Written,
};
use everygraph_ingest::text::{ColumnSelector, IdType, TextOptions};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::error::{self, Fail, Failure};
use crate::graph::{self, Graph, Shared};
use crate::run::{Event, Events, run};

/// Plain text at least this large is built into `NAME.eg` beside the input when `out`
/// is not given; less stays in memory (`docs/api-sketch.md` § 2.8, a † value). The
/// plain text of a compressed input is as large as [`Prepared::plain_bytes`] guesses.
const FILE_FROM_BYTES: u64 = 100_000_000;

/// The phases of a build, in order.
const PHASES: [BuildPhase; 4] = [
    BuildPhase::Reading,
    BuildPhase::Identifiers,
    BuildPhase::Building,
    BuildPhase::Checking,
];

/// What was asked of `eg.read`; checked by the package.
struct Ask {
    path: PathBuf,
    out: Option<PathBuf>,
    text: TextOptions,
    directed: Option<bool>,
    self_loops: SelfLoops,
    duplicates: Duplicates,
    /// This call, and the command that makes the same job (`docs/ux-contract.md` § 5.4).
    call: Call,
}

impl Ask {
    fn new(
        path: PathBuf,
        out: Option<PathBuf>,
        [source, target, weight, time]: [Option<&str>; 4],
        directed: Option<bool>,
        [self_loops, duplicates, ids]: [&str; 3],
    ) -> Self {
        let text = |s: &str| format!("{s:?}");
        let mut python = vec![text(&path.display().to_string())];
        let mut command = vec![
            "everygraph".to_owned(),
            "ingest".to_owned(),
            path.display().to_string(),
        ];
        for (key, value) in [
            ("source", source),
            ("target", target),
            ("weight", weight),
            ("time", time),
        ] {
            if let Some(value) = value {
                python.push(format!("{key}={}", text(value)));
                command.push(format!("--{key} {value}"));
            }
        }
        if let Some(directed) = directed {
            python.push(format!(
                "directed={}",
                if directed { "True" } else { "False" }
            ));
            command.push(
                if directed {
                    "--directed"
                } else {
                    "--undirected"
                }
                .into(),
            );
        }
        for (key, value, default) in [
            ("self_loops", self_loops, "drop"),
            ("duplicates", duplicates, "events"),
            ("ids", ids, "auto"),
        ] {
            if value != default {
                python.push(format!("{key}={}", text(value)));
                command.push(format!("--{} {value}", key.replace('_', "-")));
            }
        }
        if let Some(out) = &out {
            python.push(format!("out={}", text(&out.display().to_string())));
            command.push(format!("--out {}", out.display()));
        }
        let call = Call {
            python: format!("eg.read({})", python.join(", ")),
            command: command.join(" "),
        };
        Self {
            call,
            text: TextOptions {
                source: source.map(ColumnSelector::from),
                target: target.map(ColumnSelector::from),
                weight: weight.map(ColumnSelector::from),
                time: time.map(ColumnSelector::from),
                ids: if ids == "string" {
                    IdType::String
                } else {
                    IdType::Auto
                },
                ..TextOptions::default()
            },
            self_loops: if self_loops == "keep" {
                SelfLoops::Keep
            } else {
                SelfLoops::Drop
            },
            duplicates: match duplicates {
                "collapse" => Duplicates::Collapse,
                "sum" => Duplicates::Sum,
                _ => Duplicates::Events,
            },
            path,
            out,
            directed,
        }
    }
}

/// Where the graph goes.
#[derive(Clone, Debug)]
enum Target {
    File(PathBuf),
    Memory,
}

/// The input prepared, and where its graph goes.
struct Opened {
    input: Prepared,
    target: Target,
    /// The job's identifier (`docs/ux-contract.md` R-4, G-19): the input, the output and
    /// every option that changes the graph, never the budget or the threads.
    job: String,
    /// The output that names the job: the file, or `memory`.
    output: String,
}

/// The budget in which the input of a call of `memory` bytes is opened and sampled
/// (`build::opening`), inside the process's.
fn opening(memory: u64) -> Memory {
    Memory::from(graph::budget(build::opening(memory)))
}

/// Opens the input of `ask`, whose budget is `limit`, within `memory`.
fn open_input(ask: &Ask, limit: u64, memory: &Memory) -> Result<Opened, Fail> {
    let path = &ask.path;
    let (directed, self_loops, duplicates) = (ask.directed, ask.self_loops, ask.duplicates);
    let input =
        build::prepare(path, &ask.text, directed, self_loops, duplicates, memory).map_err(|e| {
            match e {
                PrepareError::Open(e) => Fail::Os(e, path.display().to_string()),
                PrepareError::Text(e) => error::text(path, limit, e),
                PrepareError::Parquet => error::parquet(path),
            }
        })?;
    let target = match &ask.out {
        Some(out) => Target::File(native::canonical(out)),
        None if input.plain_bytes() < FILE_FROM_BYTES => Target::Memory,
        None => Target::File(native::default_output(path)),
    };
    let output = match &target {
        Target::File(out) => native::canonical(out).display().to_string(),
        Target::Memory => "memory".into(),
    };
    let job = build::job_id(&input.spec(output.clone()));
    Ok(Opened {
        input,
        target,
        job,
        output,
    })
}

/// The job of a read of the text edge list at `path`, from its first lines, before any
/// work: its fingerprint (`docs/ux-contract.md` G-19), and the call as the ways forward
/// of its errors write it again, with every argument that says where the graph goes
/// and what it holds. The read is given `memory` bytes.
#[pyfunction]
#[pyo3(signature = (path, *, out, source, target, weight, time, directed, self_loops, duplicates,
                    ids, memory))]
#[expect(clippy::too_many_arguments, reason = "the keywords of eg.read")]
pub(crate) fn inspect(
    py: Python<'_>,
    path: PathBuf,
    out: Option<PathBuf>,
    source: Option<&str>,
    target: Option<&str>,
    weight: Option<&str>,
    time: Option<&str>,
    directed: Option<bool>,
    self_loops: &str,
    duplicates: &str,
    ids: &str,
    memory: u64,
) -> PyResult<(String, String)> {
    let columns = [source, target, weight, time];
    let ask = Ask::new(path, out, columns, directed, [self_loops, duplicates, ids]);
    let job = open_input(&ask, memory, &opening(memory))
        .map_err(|e| e.into_err(py))?
        .job;
    Ok((job, ask.call.python))
}

/// Reads the text edge list at `path`; the arguments are those of the package's
/// `everygraph.read`, already checked by it, and with `summary` the read sends the
/// headline and summary of its input first, from the sample its build plans with.
/// Returns the graph and what was read.
#[pyfunction]
#[pyo3(signature = (path, *, out, source, target, weight, time, directed, self_loops, duplicates,
                    ids, memory, memory_from, threads, temp_dir, temp_from, overwrite, summary,
                    on_event))]
#[expect(clippy::too_many_arguments, reason = "the keywords of eg.read")]
pub(crate) fn read<'py>(
    py: Python<'py>,
    path: PathBuf,
    out: Option<PathBuf>,
    source: Option<&str>,
    target: Option<&str>,
    weight: Option<&str>,
    time: Option<&str>,
    directed: Option<bool>,
    self_loops: &str,
    duplicates: &str,
    ids: &str,
    memory: u64,
    memory_from: &str,
    threads: NonZeroUsize,
    temp_dir: Option<PathBuf>,
    temp_from: &str,
    overwrite: bool,
    summary: bool,
    on_event: Bound<'py, PyAny>,
) -> PyResult<(Graph, Bound<'py, PyDict>)> {
    let columns = [source, target, weight, time];
    let ask = Ask::new(path, out, columns, directed, [self_loops, duplicates, ids]);
    // The build's ledger leaves out the reserve, which no ledger counts (P-21).
    let ledger = everygraph_core::ledger_within(memory, threads.get(), FileBytes::NONE);
    let budget = graph::budget(ledger);
    let run_on = Run {
        memory: (memory, crate::kernels::origin(memory_from)),
        budget: Arc::clone(&budget),
        build: BuildPeak::default(),
        threads,
        temp_dir,
        temp_from: crate::kernels::origin(temp_from),
        overwrite,
        summary,
    };
    let untracked = everygraph_core::untracked::Measure::start();
    let left = Mutex::new(None);
    let made = run(
        py,
        threads,
        || run_on.peak(),
        &on_event,
        |events| make(&ask, &run_on, events, &left),
    );
    let made = made.inspect_err(|_| {
        // A stop: the package's stop event and block name what it left (C-3).
        if let Some(left) = left.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let kept: Vec<&str> = left.kept.iter().map(|p| p.name()).collect();
            let scratch = left.scratch.map(|d| d.display().to_string());
            let partial = left.partial.map(|p| p.display().to_string());
            let _ = on_event.call_method1("left", (kept, scratch, left.bytes, partial));
        }
    })?;
    let (graph, report) = made.map_err(|e| failed(py, e, &on_event))?;
    let info = PyDict::new(py);
    info.set_item("cached", report.is_none())?;
    if let Some((r, written)) = report {
        info.set_item("written", written)?;
        for (key, value) in [
            ("rows", r.rows),
            ("rejected", r.rejected),
            ("dropped_self_loops", r.dropped_self_loops),
            ("dropped_duplicates", r.dropped_duplicates),
            ("merged", r.merged),
            ("spilled_bytes", r.spilled_bytes),
        ] {
            info.set_item(key, value)?;
        }
    }
    info.set_item("peak_memory_bytes", run_on.peak())?;
    info.set_item("estimate", run_on.build.estimate())?;
    info.set_item("untracked_peak_bytes", untracked.peak())?;
    Ok((Graph(Arc::new(graph)), info))
}

/// The exception of a read that failed. An error of the operating system stays Python's
/// own `OSError`, which has no error document (`docs/api-sketch.md` § 2.7): the `error`
/// event that ends the events (G-16) carries the `IoError` document, with the path and
/// the exception's own text.
fn failed(py: Python<'_>, e: Fail, on_event: &Bound<'_, PyAny>) -> PyErr {
    let path = match &e {
        Fail::Os(_, path) => Some(path.clone()),
        Fail::Engine(_) => None,
    };
    let err = e.into_err(py);
    if let Some(path) = path {
        let send = || -> PyResult<()> {
            let document = PyDict::new(py);
            document.set_item("schema", 1)?;
            document.set_item("error", "IoError")?;
            document.set_item("message", err.value(py).to_string())?;
            document.set_item("path", path)?;
            document.set_item("ways_forward", pyo3::types::PyList::empty(py))?;
            document.set_item("changed", false)?;
            on_event.call_method1("error", (document,))?;
            Ok(())
        };
        // The read raises its own exception, whatever the progress function does.
        let _ = send();
    }
    err
}

/// How the build runs: these never change the graph.
struct Run {
    /// The budget asked for, and where it came from; the read's ledger is `budget`,
    /// this less the reserve.
    memory: (u64, Origin),
    /// What the read holds beside the build: the graph it opens.
    budget: Arc<Budget>,
    /// The build's own budget, which its admission takes from the process's ledger.
    build: BuildPeak,
    threads: NonZeroUsize,
    temp_dir: Option<PathBuf>,
    /// Where `temp_dir` came from: the argument or `EVERYGRAPH_TEMP_DIR`; the default
    /// when it is not given.
    temp_from: Origin,
    overwrite: bool,
    /// The read sends the summary of its input (`Event::Input`).
    summary: bool,
}

impl Run {
    /// The most bytes the read's budget or the build's has held.
    fn peak(&self) -> u64 {
        self.budget.peak().max(self.build.peak())
    }
}

/// The build's own budget as the read's result records it (`docs/ux-contract.md` P-9):
/// its peak, read from the budget while the build holds it and kept once the build gives
/// it back, and what the plan counted for it: the whole budget when the build is
/// admitted, then what its checkpoints counted. The budget is never held beyond the
/// build, so its claim on the process's ledger ends with the build. A read that its
/// graph file serves has no build: its two figures are of the graph it opened.
#[derive(Default)]
struct BuildPeak(Mutex<Measured>);

#[derive(Default)]
struct Measured {
    budget: Option<Arc<Budget>>,
    peak: u64,
    estimate: Option<u64>,
}

impl BuildPeak {
    /// Reads the peak of `budget`, for which the plan counted `estimate` bytes, until
    /// the guard it returns is dropped.
    fn hold(&self, budget: &Arc<Budget>, estimate: u64) -> Holding<'_> {
        let mut measured = self.lock();
        measured.budget = Some(Arc::clone(budget));
        measured.estimate = Some(estimate);
        Holding(self)
    }

    /// Records what the plans of the build's checkpoints counted for its budget, once it
    /// has counted: `estimate` bytes (`planner::Checkpoint::run_bytes`).
    fn counted(&self, estimate: u64) {
        self.lock().estimate = Some(estimate);
    }

    /// Records a read that its graph file serves: the plan counted `estimate` bytes
    /// for the opening of the graph, and the read's budget held `peak` at the most.
    fn served(&self, estimate: u64, peak: u64) {
        let mut measured = self.lock();
        measured.estimate = Some(estimate);
        measured.peak = peak;
    }

    fn peak(&self) -> u64 {
        let measured = self.lock();
        let held = measured.budget.as_ref().map_or(0, |b| b.peak());
        held.max(measured.peak)
    }

    /// What the plan counted for the build's budget, and the most that budget held;
    /// `None` when no build was admitted and no file served the read.
    fn estimate(&self) -> Option<(u64, u64)> {
        let estimate = self.lock().estimate?;
        Some((estimate, self.peak()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Measured> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps the peak of the build's budget and lets the budget go.
struct Holding<'a>(&'a BuildPeak);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let mut measured = self.0.lock();
        if let Some(b) = measured.budget.take() {
            measured.peak = measured.peak.max(b.peak());
        }
    }
}

/// The error that a stopped call carries: never shown, since the call raises what
/// stopped it.
fn stopped() -> Fail {
    Failure::new("EverygraphError")
        .text("message", "Stopped.")
        .into()
}

fn output_exists(out: &Path, held: Held) -> Fail {
    let holds = if held == Held::OtherGraph {
        "other graph"
    } else {
        "not ours"
    };
    Failure::new("OutputExists")
        .text("path", out.display())
        .text("holds", holds)
        .into()
}

/// The graph of `ask`, and the build's report with what it wrote
/// (`everygraph_ingest::native::written`; `None` for the cache). A stop puts in `left` what
/// the job's directory keeps.
fn make(
    ask: &Ask,
    run: &Run,
    events: &Events,
    left: &Mutex<Option<Leftover>>,
) -> Result<(Shared, Option<(Report, String)>), Fail> {
    let input = &ask.path;
    let limit = run.memory.0;
    // A ledger of its own, inside the process's: `Run::budget` holds what stays beside the
    // build, and its peak is the figure of a read that its graph file serves (P-9).
    let opening = opening(limit);
    let mut opened = open_input(ask, limit, &opening)?;
    if events.stopped() {
        return Err(stopped());
    }
    // The input is sampled once: for its summary, which a read always prints (P-3), and
    // for the plan of its build. A compressed input has no blocks to sample before its
    // plain copy is written: its plan takes the model's guess, as the command's does.
    let (sample, exact) =
        (opened.input.sample(&opening)).map_err(|e| error::text(input, limit, e))?;
    // Sent with the first plan, once the job says whether this read continues another.
    let text = run.summary.then(|| {
        let name = input
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let summary = render::Input::of(
            name,
            opened.input.identity.bytes,
            opened.input.reader.layout(),
            (sample.rows, exact),
            &opened.input.graph,
            opened.input.from,
        );
        crate::text::python(&[render::Event::Input(&summary)])
    });
    let summary = Summary {
        text: Mutex::new(text),
        events,
    };
    let root = match (&run.temp_dir, &opened.target) {
        (temp_dir, Target::File(out)) => build::scratch_root(temp_dir.as_deref(), out),
        (Some(dir), Target::Memory) => dir.clone(),
        // Not a shared directory: another user could name the job's scratch there.
        (None, Target::Memory) => native::user_root()
            .map_err(|e| Fail::Os(e, std::env::temp_dir().display().to_string()))?,
    };
    let build = Build {
        ask,
        run,
        root: &root,
        events,
        left,
        summary: &summary,
    };
    // What is in the way of the file the build writes: the cache is opened, anything
    // else refused, unless `overwrite`.
    if let Target::File(out) = &opened.target {
        let held = if run.overwrite {
            Held::Nothing
        } else {
            opened.input.held(out)
        };
        match held {
            Held::Same => {
                let graph = graph::open_path(out, Arc::clone(&run.budget), limit)?;
                build.served(&opened.input, &sample, out, &graph)?;
                return Ok((graph, None));
            }
            Held::Nothing => {}
            other => return Err(output_exists(out, other)),
        }
    }
    let spec = Spec {
        call: ask.call.clone(),
        budget_bytes: limit,
        threads: run.threads.get(),
        ..opened.input.spec(opened.output.clone())
    };
    // The build is planned and admitted before any work, and its plan is sent once its
    // job says which phases it keeps (G-16, P-12). The plan of a compressed input holds
    // the read's place in the ledger while the plain copy is written; the build is then
    // admitted again, on the sample of the copy.
    let output = opened.target.clone();
    let target = match &output {
        Target::File(out) => Output::File(out),
        Target::Memory => Output::Memory,
    };
    let input = &mut opened.input;
    let plan = build.plan(input, &sample)?;
    let admitted = (build.admit(input, &plan, 0)).map_err(|(refused, elsewhere)| {
        // Before any work: the plan refused is sent first (G-16).
        build.send(input, &refused.plan, &target, None);
        crate::kernels::refused(&refused.refusal, build.asked(), elsewhere)
    })?;
    let job = match native::Job::open(&root, &spec, events) {
        Ok(job) => job,
        Err(e) => {
            // The plan the run was admitted with comes first, also when its job cannot
            // be opened (G-16).
            build.send(input, &admitted.plan, &target, None);
            return Err(match e {
                native::JobError::Busy(_) => {
                    Failure::new("EverygraphError").text("kind", "busy").into()
                }
                native::JobError::Io { path, error } => Fail::Os(error, path.display().to_string()),
                native::JobError::Stopped(kept) => {
                    *left.lock().unwrap_or_else(PoisonError::into_inner) = Some(kept);
                    stopped()
                }
            });
        }
    };
    let kept = &job.found().kept;
    build.send(input, &admitted.plan, &target, Some(job.found()));
    // A run that continues a stopped one is served the phases it kept (G-17).
    for phase in kept {
        events.send(Event::Kept(phase.name()));
    }
    let admitted = if input.compressed() {
        // A compressed input is first copied as plain text: part of `reading`.
        if !kept.contains(&BuildPhase::Reading) {
            events.send(Event::Begin(BuildPhase::Reading.name(), None));
        }
        build.copy(&job, input, admitted, &opening)?
    } else {
        admitted
    };
    let (written, report) = build.write(&job, input, admitted, target)?;
    let wrote = native::written(&job.wrote(), report.edges).to_string();
    drop(job);
    let graph = match written {
        Written::File(path, _) => graph::open_path(&path, Arc::clone(&run.budget), limit),
        Written::Memory(bytes) => graph::in_memory(bytes, Arc::clone(&run.budget), limit),
    }
    .map_err(Fail::begun)?;
    Ok((graph, Some((report, wrote))))
}

/// A build once its options are known.
struct Build<'a> {
    ask: &'a Ask,
    run: &'a Run,
    /// The scratch root.
    root: &'a Path,
    events: &'a Events,
    left: &'a Mutex<Option<Leftover>>,
    summary: &'a Summary<'a>,
}

/// The summary of a read's input, until it is sent: with the read's first plan, or as
/// the read ends when it sent no plan, so that a read always prints it (P-3).
struct Summary<'a> {
    text: Mutex<Option<String>>,
    events: &'a Events,
}

impl Summary<'_> {
    /// Sends the summary, if it was not sent: as a read that continues the one `found`
    /// stopped prints it (`build::resumed`).
    fn send(&self, found: Option<&ResumePoint>) {
        let text = self
            .text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(text) = text {
            let (text, continuing) = match found {
                Some(found) => (
                    build::resumed(&text, found, everygraph_host::text::WIDTH),
                    found.restarts.is_empty() && !found.kept.is_empty(),
                ),
                None => (text, false),
            };
            self.events.send(Event::Input(text, continuing));
        }
    }
}

impl Drop for Summary<'_> {
    fn drop(&mut self) {
        self.send(None);
    }
}

/// A build admitted: its plan, the budget it took from the process's ledger, which it
/// holds until it is dropped, and what the process held elsewhere before.
struct Admitted<'a> {
    plan: planner::BuildPlan,
    budget: Arc<Budget>,
    _peak: Holding<'a>,
    elsewhere: u64,
}

impl Build<'_> {
    /// The plan of the build of `input`, sampled as `sample` (`planner::build`).
    fn plan(&self, input: &Prepared, sample: &Sample) -> Result<planner::BuildPlan, Fail> {
        let run = self.run;
        let request = Request {
            memory: Some(run.memory),
            threads: Some((run.threads, Origin::Argument)),
            ..Request::default()
        };
        let options = input.options(run.threads);
        build::plan(*sample, options, &everygraph_host::machine(None), &request)
            .map_err(|r| crate::kernels::refused(&r, self.asked(), 0).into())
    }

    /// Takes the budget of `plan`, the build of `input`, from the process's ledger, where
    /// its plain copy holds `copy` bytes. A plan that is not admitted comes back with what
    /// the process holds elsewhere. The caller sends a plan ([`Self::send`]).
    fn admit(
        &self,
        input: &mut Prepared,
        plan: &planner::BuildPlan,
        copy: u64,
    ) -> Result<Admitted<'_>, (Box<NotAdmitted>, u64)> {
        let run = self.run;
        // The build takes its budget from the process's ledger in one reservation (ADR
        // 0031, "Promise 2"), and gives back the rest of it when it ends. Other graphs and
        // calls hold what the process's ledger holds beyond its reserve, the read's own
        // budget and its plain copy.
        let elsewhere = (graph::root().used())
            .saturating_sub(everygraph_core::PROCESS_RESERVE + run.budget.used() + copy);
        let (plan, budget) =
            (input.admit(plan, graph::root())).map_err(|refused| (refused, elsewhere))?;
        let peak = run.build.hold(&budget, plan.run_bytes());
        Ok(Admitted {
            plan,
            budget,
            _peak: peak,
            elsewhere,
        })
    }

    /// Writes the plain copy of the compressed input `input` in the budget `admitted` on the
    /// guess of its plain text, and makes it the input read from here on, opened and sampled
    /// in the budget `opening`; then admits the build again, on that sample. A refusal there
    /// is at a checkpoint, and keeps the copy for the same call again (C-8).
    fn copy(
        &self,
        job: &native::Job,
        input: &mut Prepared,
        admitted: Admitted<'_>,
        opening: &Memory,
    ) -> Result<Admitted<'_>, Fail> {
        let guessed = input.plain_bytes();
        let memory = Memory::from(Arc::clone(&admitted.budget));
        let copy =
            (job.plain_copy(&input.reader, &memory, self.events)).map_err(|e| self.end(job, e))?;
        if self.events.stopped() {
            return Err(self.end(job, WriteError::Build(BuildError::Stopped)));
        }
        // The copy keeps its room where the scratch is held in memory, and only that.
        admitted.budget.trim_claim(0);
        let held = admitted.budget.used();
        drop((admitted, memory));
        let bytes = copy.len();
        let (sample, _) = (input.copied(copy, &self.ask.text, opening))
            .and_then(|()| input.sample(opening))
            .map_err(|e| self.end(job, WriteError::Build(e.into())))?;
        let plan = self.plan(input, &sample)?;
        (self.admit(input, &plan, held)).map_err(|(refused, elsewhere)| {
            let _ = job.fail(true);
            let (refusal, document) = build::refused_after_copy(
                refused.refusal,
                self.asked(),
                &self.ask.path,
                (bytes, guessed),
            );
            crate::kernels::refusal(&refusal, &document, elsewhere).into()
        })
    }

    /// The events of a read that the graph file `out` serves, built from the same input
    /// with the same options and opened as `graph`: the plan of the build of the plain
    /// text sampled as `sample` with every phase kept (`BuildPlan::served`), and each
    /// phase as kept (G-16, G-17). Nothing is admitted: no phase runs, so the plan fits
    /// and its figures are those of the opening, which the result compares with what
    /// the read's budget held (P-9).
    fn served(
        &self,
        input: &Prepared,
        sample: &Sample,
        out: &Path,
        graph: &Shared,
    ) -> Result<(), Fail> {
        let peak = self.run.budget.peak();
        let bytes = graph.file().container().source().len();
        let plan = self.plan(input, sample)?.served(peak, bytes);
        self.run.build.served(plan.run_bytes(), peak);
        self.send(input, &plan, &Output::File(out), None);
        for phase in PHASES {
            self.events.send(Event::Kept(phase.name()));
        }
        Ok(())
    }

    /// The read as it was asked in Python, which the ways forward of a refusal write
    /// again.
    fn asked(&self) -> PythonCall<'_> {
        PythonCall::Read(&self.ask.call.python)
    }

    /// Sends the plan document of `plan`, the build of `input` into `target`, with the
    /// phases `found` keeps, after the summary of the input.
    fn send(
        &self,
        input: &Prepared,
        plan: &planner::BuildPlan,
        target: &Output<'_>,
        found: Option<&ResumePoint>,
    ) {
        self.summary.send(found);
        let kept = found.map_or(&[][..], |f| &f.kept);
        let site = self.site(input, target, kept);
        let document = everygraph_host::document::build(plan, &site);
        self.events.send(Event::Plan(document.to_string()));
    }

    /// What the plan document says of `input`, the scratch and `target`
    /// (`planner::BuildSite`), with the phases `kept`.
    fn site<'s>(
        &'s self,
        input: &'s Prepared,
        target: &Output<'s>,
        kept: &'s [BuildPhase],
    ) -> planner::BuildSite<'s> {
        let output = match *target {
            Output::File(out) => Some(out),
            Output::Memory => None,
        };
        planner::BuildSite {
            python: &self.ask.call.python,
            command: &self.ask.call.command,
            input: &self.ask.path,
            input_bytes: input.identity.bytes,
            layout: input.reader.layout(),
            kept,
            directed_from: input.from,
            scratch: self.root,
            scratch_from: if self.run.temp_dir.is_some() {
                self.run.temp_from
            } else {
                Origin::Default
            },
            scratch_storage: everygraph_io::storage(self.root),
            output,
            output_storage: output
                .map(build::directory)
                .and_then(everygraph_io::storage),
        }
    }

    /// Builds the graph of the plain text of `input` into `target` as `admitted` plans it,
    /// in `job`. A file takes its name only if the call was not stopped.
    fn write(
        &self,
        job: &native::Job,
        input: &Prepared,
        admitted: Admitted<'_>,
        target: Output<'_>,
    ) -> Result<(Written, Report), Fail> {
        let Admitted {
            plan,
            budget,
            elsewhere,
            ..
        } = &admitted;
        let memory = Memory::from(Arc::clone(budget));
        let provenance = Provenance {
            engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
            started: everygraph_io::now_ns(),
            inputs: vec![input.identity.clone()],
            ..Provenance::default()
        };
        let keep = || !self.events.stopped();
        let checkpoint = planner::Checkpoint::new(plan, &memory, self.events).measuring(budget);
        let built = native::write(
            &input.reader,
            plan.options(),
            &memory,
            job.scratch(),
            job,
            target,
            provenance,
            &checkpoint,
            &keep,
        );
        // The result compares the build's peak with what the build counted, not with the
        // budget it was admitted in (P-9).
        self.run.build.counted(checkpoint.run_bytes());
        built
            .map(|(written, report, _)| (written, report))
            .map_err(|e| match checkpoint.refusal() {
                Some(refusal) => {
                    let _ = job.fail(true);
                    crate::kernels::refused(refusal, self.asked(), *elsewhere).into()
                }
                None => self.end(job, e),
            })
    }

    /// Ends `job` after `e`: a stop keeps the finished phases for the same call again, as a
    /// failure does whose cause can be fixed (C-8).
    fn end(&self, job: &native::Job, e: WriteError) -> Fail {
        match e {
            WriteError::Withdrawn | WriteError::Build(BuildError::Stopped) => {
                *self.left.lock().unwrap_or_else(PoisonError::into_inner) = Some(job.stop());
                stopped()
            }
            e => {
                let _ = job.fail(native::recoverable(&e));
                error::write(&self.ask.path, self.run.memory.0, e)
            }
        }
    }
}
