// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `eg.read` of a text edge list (`docs/api-sketch.md` § 3.1): a `.eg` file when `out`
//! is given or the plain text is large, else a graph in memory. Where the graph goes is
//! decided once, before the plan, and kept: the plain text of a compressed input, known
//! only once it is copied, counts as the model's guess that its plan is made on. An
//! existing file built from the same input with the same options is the cache and is
//! opened; any other file in the way is never replaced unless `overwrite` says so (§ 2.7).

use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_core::{Budget, ByteSource, Memory, par};
use everygraph_engine::planner::{self, Origin, RefusedAt, Request};
use everygraph_engine::weights::Total;
use everygraph_format::container::Provenance;
use everygraph_host::build::{self, Asked, AskedRun, NotAdmitted, PrepareError, Prepared};
use everygraph_host::disks::{Disks, When};
use everygraph_host::message::{self, Message, PythonCall};
use everygraph_host::render::{self, Surface};
use everygraph_ingest::build::{
    BuildError, BuildPhase, Duplicates, Report, Room, Sample, SelfLoops,
};
use everygraph_ingest::ids;
use everygraph_ingest::native::{
    self, Call, Held, Leftover, Output, ResumePoint, Spec, WriteError, Written,
};
use everygraph_ingest::text::{
    Decimal, Delimiter, Header, IdType, Missing, OnInvalid, TextOptions, TimeFormat, TimeUnit,
};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::error::{self, Fail, Failure, unwritten};
use crate::graph::{self, Graph, Opener, Shared};
use crate::run::{Event, Events, run};

/// Plain text at least this large is built into `NAME.eg` beside the input when `out`
/// is not given; less stays in memory (`docs/api-sketch.md` § 2.8). The plain text of a
/// compressed input is as large as [`Prepared::plain_bytes`] guesses.
const FILE_FROM_BYTES: u64 = 100_000_000;

/// The phases of a build, in order.
const PHASES: [BuildPhase; 4] = [
    BuildPhase::Reading,
    BuildPhase::Identifiers,
    BuildPhase::Building,
    BuildPhase::Checking,
];

/// What was asked of `eg.read`.
struct Ask {
    read: Asked,
    /// The call and the command that make this job (`docs/ux-contract.md` § 5.4).
    call: Call,
    /// This call, as the ways forward of its errors write it again.
    again: String,
}

impl From<Asked> for Ask {
    fn from(read: Asked) -> Self {
        let call = Call {
            python: read.python(),
            command: read.command(),
        };
        let again = read.again();
        Self { read, call, again }
    }
}

/// The arguments of `eg.read` that say what is read and which graph it makes, which the
/// package has checked, and how it runs, as its caller gave that.
#[derive(FromPyObject)]
#[pyo3(from_item_all)]
pub(crate) struct Arguments {
    out: Option<PathBuf>,
    nodes: Option<PathBuf>,
    node_id: Option<String>,
    source: Option<String>,
    target: Option<String>,
    weight: Option<String>,
    time: Option<String>,
    time_unit: Option<String>,
    directed: Option<bool>,
    self_loops: String,
    duplicates: String,
    ids: String,
    node_types: Option<(String, String)>,
    source_type: Option<String>,
    target_type: Option<String>,
    types: bool,
    time_format: Option<String>,
    header: Option<bool>,
    skip_lines: u64,
    separator: Option<String>,
    decimal: Option<String>,
    missing: Vec<String>,
    comments: bool,
    skip_invalid: bool,
    threads: Option<NonZeroUsize>,
    memory: Option<String>,
    temp_dir: Option<PathBuf>,
    overwrite: bool,
}

impl Arguments {
    /// The read of `path` that they ask for.
    fn of(self, path: PathBuf) -> Ask {
        let read = Asked {
            path,
            nodes: self.nodes,
            node_id: self.node_id,
            out: self.out,
            text: TextOptions {
                source: self.source,
                target: self.target,
                weight: self.weight,
                time: self.time,
                time_unit: self.time_unit.as_deref().and_then(TimeUnit::named),
                time_format: self.time_format.as_deref().and_then(TimeFormat::new),
                header: match self.header {
                    None => Header::Auto,
                    Some(true) => Header::Present,
                    Some(false) => Header::Absent,
                },
                skip_lines: self.skip_lines,
                delimiter: (self.separator.as_deref().and_then(Delimiter::named))
                    .unwrap_or_default(),
                decimal: self.decimal.as_deref().and_then(Decimal::named),
                ids: IdType::named(&self.ids).unwrap_or_default(),
                node_types: self.node_types.map(Into::into),
                types: self.source_type.zip(self.target_type).map(Into::into),
                one_set: !self.types,
                missing: self.missing.into_iter().collect(),
                comments: self.comments,
                on_invalid: match self.skip_invalid {
                    true => OnInvalid::Skip,
                    false => OnInvalid::Refuse,
                },
                ..TextOptions::default()
            },
            directed: self.directed,
            self_loops: match self.self_loops.as_str() {
                "keep" => SelfLoops::Keep,
                _ => SelfLoops::Drop,
            },
            duplicates: match self.duplicates.as_str() {
                "collapse" => Duplicates::Collapse,
                "sum" => Duplicates::Sum,
                _ => Duplicates::Events,
            },
            run: AskedRun {
                threads: self.threads,
                memory: self.memory,
                temp_dir: self.temp_dir,
                overwrite: self.overwrite,
            },
        };
        read.into()
    }
}

/// Whether `eg.read` takes `name` as a separator.
#[pyfunction]
pub(crate) fn is_separator(name: &str) -> bool {
    Delimiter::named(name).is_some()
}

/// Whether a graph can keep `words`, the values for a cell that has none.
#[pyfunction]
pub(crate) fn are_missing(words: Vec<String>) -> bool {
    words.into_iter().collect::<Missing>().fits()
}

/// Whether `eg.read` takes `source` and `target` as the names of two types of node.
#[pyfunction]
pub(crate) fn are_node_types(source: &str, target: &str) -> bool {
    ids::are_types(&[source, target])
}

/// Whether `eg.read` takes `text` as a format of times.
#[pyfunction]
pub(crate) fn is_time_format(text: &str) -> bool {
    TimeFormat::new(text).is_some()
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

/// The budget in which the input of a call is opened and sampled (`build::opening`), inside the
/// process's, which it takes above its own limit to that of the call (P-17).
struct Opening {
    asked: (u64, Origin),
    budget: Arc<Budget>,
    memory: Memory,
}

impl Opening {
    fn of(asked: (u64, Origin)) -> Self {
        planner::raise_to_given(graph::root(), Some(asked));
        let budget = graph::budget(build::opening(asked.0));
        Self {
            asked,
            memory: Memory::from(Arc::clone(&budget)),
            budget,
        }
    }

    /// The failure `e` of the opening of the input of `ask`, or of its sample.
    fn failed(&self, ask: &Ask, e: BuildError) -> Fail {
        let BuildError::Budget(refused) = e else {
            return error::build(&ask.read, self.asked.0, None, e);
        };
        let machine = everygraph_host::machine(None).memory;
        let root = Some(&**graph::root());
        let refused = build::not_opened(&refused, &self.budget, self.asked, root, machine);
        crate::kernels::refused(&refused, PythonCall::Written(&ask.again)).into()
    }
}

/// Opens the input of `ask` in `opening`.
fn open_input(ask: &Ask, opening: &Opening) -> Result<Opened, Fail> {
    let path = &ask.read.path;
    let input = build::prepare(&ask.read, &opening.memory).map_err(|e| match e {
        PrepareError::Open(path, e) => Fail::Os(e, path.display().to_string()),
        PrepareError::Read(e) => opening.failed(ask, e),
        PrepareError::Refused(message) => error::document(&message),
    })?;
    let target = match &ask.read.out {
        Some(out) => Target::File(native::canonical(out)),
        None if input.plain_bytes() < FILE_FROM_BYTES => Target::Memory,
        None => Target::File(native::default_output(&input.beside)),
    };
    let output = match &target {
        Target::File(out) => {
            let call = message::Call(ask.again.clone());
            for input in [Some(path), ask.read.nodes.as_ref()].into_iter().flatten() {
                if let Some(message) = message::over_input(input, out, &call.with("out=\"FILE\"")) {
                    return Err(error::document(&message));
                }
            }
            native::canonical(out).display().to_string()
        }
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

/// The job of a read of the table of edges at `path` with the arguments `asked`, from its
/// first lines, before any work: its fingerprint, and the call as the ways forward of its
/// errors write it again ([`Asked::again`]). The read is given `memory` bytes, which came
/// `memory_from` there.
#[pyfunction]
#[pyo3(signature = (path, asked, *, memory, memory_from))]
pub(crate) fn inspect(
    py: Python<'_>,
    path: PathBuf,
    asked: Arguments,
    memory: u64,
    memory_from: &str,
) -> PyResult<(String, String)> {
    let ask = asked.of(path);
    let opening = Opening::of((memory, crate::kernels::origin(memory_from)));
    let job = open_input(&ask, &opening).map_err(|e| e.into_err(py))?.job;
    Ok((job, ask.again))
}

/// Reads the table of edges at `path`; the arguments are those of the package's
/// `everygraph.read`, already checked by it, and with `summary` the read sends the
/// headline and summary of its input first, from the sample its build plans with.
/// Returns the graph and what was read.
#[pyfunction]
#[pyo3(signature = (path, asked, *, memory, memory_from, threads, temp_dir, temp_from,
                    overwrite, summary, on_event))]
#[expect(clippy::too_many_arguments, reason = "the keywords of eg.read")]
pub(crate) fn read<'py>(
    py: Python<'py>,
    path: PathBuf,
    asked: Arguments,
    memory: u64,
    memory_from: &str,
    threads: NonZeroUsize,
    temp_dir: Option<PathBuf>,
    temp_from: &str,
    overwrite: bool,
    summary: bool,
    on_event: Bound<'py, PyAny>,
) -> PyResult<(Graph, Bound<'py, PyDict>)> {
    let ask = asked.of(path);
    let run_on = Run {
        memory: (memory, crate::kernels::origin(memory_from)),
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
        // The parts of the read that have work for its threads make their own pools.
        NonZeroUsize::MIN,
        || run_on.build.peak(),
        &on_event,
        |events| make(&ask, &run_on, events, &left),
    );
    let made = made.inspect_err(|_| {
        // A stop: the package's stop event and block name what it left (C-3).
        if let Some(left) = left.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let kept = build::kept(&left);
            let scratch = left.scratch.map(|d| d.display().to_string());
            let partial = left.partial.map(|p| p.display().to_string());
            let _ = on_event.call_method1("left", (kept, scratch, left.bytes, partial));
        }
    })?;
    let (graph, made) = made.map_err(|e| failed(py, e, &on_event))?;
    let info = PyDict::new(py);
    info.set_item("cached", made.is_none())?;
    if let Some(made) = made {
        info.set_item("written", made.written)?;
        info.set_item("merged", made.report.merged)?;
        info.set_item("scratch_bytes", made.scratch_bytes)?;
        let (counts, dropped) = (PyDict::new(py), PyDict::new(py));
        for (key, value) in made.report.counts() {
            if let Some(key) = key.strip_prefix("counts.") {
                counts.set_item(key, value)?;
            } else if let Some(key) = key.strip_prefix("dropped.") {
                dropped.set_item(key, value)?;
            }
        }
        info.set_item("counts", counts)?;
        info.set_item("dropped", dropped)?;
        info.set_item("changes", made.changes)?;
    }
    let peak = run_on.build.peak().max(graph.peak());
    info.set_item("peak_memory_bytes", peak)?;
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
    /// The budget asked for, and where it came from.
    memory: (u64, Origin),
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
    /// What opens the graph of the read that `again` writes again, before or after its work.
    fn opener<'a>(&self, again: &'a str, when: RefusedAt) -> Opener<'a> {
        Opener {
            operation: "ingest",
            memory: Some(self.memory),
            call: PythonCall::Written(again),
            when,
        }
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

/// What a build made.
struct Made {
    report: Report,
    /// What it wrote (`everygraph_ingest::native::written`).
    written: String,
    /// The most bytes that its scratch held at once.
    scratch_bytes: u64,
    /// What it dropped, and what it read otherwise than the input has it, in words
    /// (`everygraph_host::render::changes`).
    changes: (Vec<String>, Vec<String>),
}

/// The graph of `ask`, and what its build made (`None` for the cache). A stop puts in `left`
/// what the job's directory keeps.
fn make(
    ask: &Ask,
    run: &Run,
    events: &Events,
    left: &Mutex<Option<Leftover>>,
) -> Result<(Shared, Option<Made>), Fail> {
    let limit = run.memory.0;
    let opening = Opening::of(run.memory);
    let mut opened = open_input(ask, &opening)?;
    if events.stopped() {
        return Err(stopped());
    }
    // The input is sampled once: for its summary, which a read always prints (P-3), and
    // for the plan of its build. A compressed input has no blocks to sample before its
    // plain copy is written: its plan takes the model's guess, as the command's does.
    let sampled = opened.input.sample(&opening.memory, events);
    let (sample, exact) = sampled.map_err(|e| match e {
        BuildError::Stopped => stopped(),
        e => opening.failed(ask, e),
    })?;
    // Sent with the first plan, once the job says whether this read continues another.
    let text = run.summary.then(|| {
        let summary = render::Input::of(&ask.read, &opened.input, (sample.rows, exact));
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
    let sample = build::with_scratch(sample, &root);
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
                let graph = graph::open_path(out, run.opener(&ask.again, RefusedAt::Before))?;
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
    let out = match &output {
        Target::File(out) => Some(&**out),
        Target::Memory => None,
    };
    let disks = Disks {
        scratch: &root,
        output: out,
    };
    let target = match &output {
        Target::File(out) => Output::File(out),
        Target::Memory => Output::Memory,
    };
    let input = &mut opened.input;
    let plan = build.plan(input, &sample)?;
    let mut admitted = build.admit(input, &plan).map_err(|refused| {
        // Before any work: the plan refused is sent first (G-16).
        build.send(input, &refused.plan, &target, None);
        crate::kernels::refused(&refused.refusal, build.asked())
    })?;
    if let Some(out) = out {
        everygraph_io::can_create(out).map_err(|e| unwritten("ingest", out, e))?;
    }
    build::can_scratch(&root).map_err(|e| unwritten("ingest", &root, e))?;
    let checked = disks.check(&admitted.build.plan.room_on_disk(), When::Before(&spec));
    let warnings = checked.map_err(|no_room| {
        let refused = no_room.refusal("ingest", Some((build.asked(), "out")));
        build.send_refused(input, &admitted.build.plan, &target, &refused);
        error::document(&refused)
    })?;
    let job = match native::Job::open(&root, &spec, events) {
        Ok(job) => job,
        Err(e) => {
            // The plan the run was admitted with comes first, also when its job cannot
            // be opened (G-16).
            build.send(input, &admitted.build.plan, &target, None);
            return Err(match e {
                native::JobError::Busy(_) => {
                    Failure::new("EverygraphError").text("kind", "busy").into()
                }
                native::JobError::Io { path, error } => unwritten("ingest", &path, error),
                native::JobError::Stopped(kept) => {
                    *left.lock().unwrap_or_else(PoisonError::into_inner) = Some(kept);
                    stopped()
                }
            });
        }
    };
    let kept = &job.found().kept;
    build.send(input, &admitted.build.plan, &target, Some(job.found()));
    events.warn(&warnings);
    // A run that continues a stopped one is served the phases it kept (G-17).
    for phase in kept {
        events.send(Event::Kept(phase.name()));
    }
    // A compressed input is first copied as plain text: part of `reading`.
    if input.compressed() && !kept.contains(&BuildPhase::Reading) {
        events.send(Event::Begin(BuildPhase::Reading.name(), None));
    }
    while input.compressed() {
        admitted = build.copy(&job, input, admitted, &opening.memory)?;
        let room = admitted.build.plan.room_on_disk();
        (build.room(&disks, &room, When::Copied(&spec)))
            .map_err(|e| build.end(&job, WriteError::Build(e.into())))?;
        let document = build.document(input, &admitted.build.plan, &target, Some(job.found()));
        events.send(Event::Needs(document.to_string()));
    }
    let (written, report) = build.write(&job, input, admitted, target, &disks)?;
    let phases = native::written(&job.wrote(), report.edges).to_string();
    let scratch_bytes = job.most_scratch();
    drop(job);
    // The reader gives back what it holds before the graph is opened.
    let changes = render::changes(&report, input.reader.layout(), &ask.read, Surface::Python);
    drop(opened);
    let opener = run.opener(&ask.again, RefusedAt::Checkpoint);
    let graph = match written {
        Written::File(path, _) => open_written(&path, opener),
        Written::Memory(bytes) => graph::in_memory(bytes, opener),
    }
    .map_err(Fail::begun)?;
    // What cannot be read of the graph now is not said.
    let weights = Total::of(graph.file().container(), graph.memory())
        .ok()
        .flatten();
    let made = Made {
        written: phases,
        scratch_bytes,
        changes: changes(weights.as_ref()),
        report,
    };
    Ok((graph, Some(made)))
}

/// Opens the graph file `out`, which the call has just written. Other calls may have taken
/// the memory that its build gave back: a refusal then says that the file is there.
pub(crate) fn open_written(out: &Path, by: Opener<'_>) -> Result<Shared, Fail> {
    graph::open_path(out, by).map_err(|failed| {
        let file = out.file_name().unwrap_or_default().to_string_lossy();
        let line = format!("{file} is written: open it with a larger budget.");
        let refused =
            matches!(&failed, Fail::Engine(f) if ["InsufficientBudget", "Refusal"].contains(&f.class));
        failed.kept(refused.then_some(line))
    })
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

/// A build admitted, whose peak is measured until it is dropped.
struct Admitted<'a> {
    build: build::Admitted,
    _peak: Holding<'a>,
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
        build::plan(
            sample.clone(),
            options,
            &everygraph_host::machine(None),
            &request,
        )
        .map_err(|r| crate::kernels::refused(&r, self.asked()).into())
    }

    /// Takes the budget of `plan`, the build of `input`, from the process's ledger in one
    /// reservation (ADR 0031, "The guarantee of memory"). The caller sends a plan
    /// ([`Self::send`]).
    fn admit(
        &self,
        input: &mut Prepared,
        plan: &planner::BuildPlan,
    ) -> Result<Admitted<'_>, Box<NotAdmitted>> {
        let build = input.admit(plan, graph::root())?;
        let peak = (self.run.build).hold(&build.budget, build.plan.run_bytes());
        Ok(Admitted { build, _peak: peak })
    }

    /// Writes the plain copy of the compressed input `input` in the budget `admitted` on the
    /// guess of its plain text (`Prepared::copied`, with the budget `opening`); then admits
    /// the build again, on the sample of the copy.
    fn copy(
        &self,
        job: &native::Job,
        input: &mut Prepared,
        admitted: Admitted<'_>,
        opening: &Memory,
    ) -> Result<Admitted<'_>, Fail> {
        let sample = par::with_threads(admitted.build.plan.threads(), || {
            input.copied(job, &admitted.build, opening, self.events)
        })
        .unwrap_or_else(|e| Err(BuildError::Threads(e).into()))
        .map_err(|e| self.end(job, e))?;
        drop(admitted);
        if self.events.stopped() {
            return Err(self.end(job, WriteError::Build(BuildError::Stopped)));
        }
        let plan = self.plan(input, &sample)?;
        let admitted = self.admit(input, &plan);
        admitted.map_err(|refused| self.refused(job, input, refused.refusal))
    }

    /// Ends `job` after `refusal`, of the build of `input` once it has its plain text: at a
    /// checkpoint, with the work kept for the same call again (C-8).
    fn refused(&self, job: &native::Job, input: &Prepared, refusal: planner::Refusal) -> Fail {
        let kept = build::kept_line(&job.fail(true), Surface::Python);
        let (refusal, document) = input.refused(refusal, self.asked(), &self.ask.read.path);
        Fail::from(crate::kernels::refusal(&refusal, &document)).kept(kept)
    }

    /// The events of a read that the graph file `out` serves, built from the same input
    /// with the same options and opened as `graph`: the plan of the build of the plain
    /// text sampled as `sample` with every phase kept (`BuildPlan::served`), and each
    /// phase as kept (G-16, G-17). Nothing is admitted: no phase runs, so the plan fits
    /// and its figures are those of the opening, which the result compares with what
    /// the graph's budget held (P-9).
    fn served(
        &self,
        input: &Prepared,
        sample: &Sample,
        out: &Path,
        graph: &Shared,
    ) -> Result<(), Fail> {
        let peak = graph.peak();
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
        PythonCall::Written(&self.ask.again)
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
        self.tell(input, &self.document(input, plan, target, found));
    }

    /// [`send`](Self::send) of a plan that is `refused` for its disks.
    fn send_refused(
        &self,
        input: &Prepared,
        plan: &planner::BuildPlan,
        target: &Output<'_>,
        refused: &Message,
    ) {
        let mut document = self.document(input, plan, target, None);
        document["fits"] = false.into();
        document["refusal"] = refused.document();
        self.tell(input, &document);
    }

    /// Sends the plan `document` of the build of `input`, and the warning of how its table was
    /// read.
    fn tell(&self, input: &Prepared, document: &serde_json::Value) {
        self.events.send(Event::Plan(document.to_string()));
        self.events.warn(input.reading.warning().as_slice());
    }

    /// Whether `disks` have room for the files of the build, which take `room`, once its work has
    /// begun; warns where they may not.
    fn room(&self, disks: &Disks<'_>, room: &Room, when: When<'_>) -> io::Result<()> {
        self.events.warn(&disks.check(room, when)?);
        Ok(())
    }

    /// The plan document that [`send`](Self::send) sends, after the summary of the input.
    fn document(
        &self,
        input: &Prepared,
        plan: &planner::BuildPlan,
        target: &Output<'_>,
        found: Option<&ResumePoint>,
    ) -> serde_json::Value {
        self.summary.send(found);
        let kept = found.map_or(&[][..], |f| &f.kept);
        let site = self.site(input, target, kept);
        everygraph_host::document::build(plan, &site, &input.reading, &self.ask.again)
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
            input: &self.ask.read.path,
            input_bytes: input.edge_bytes(),
            parquet_files: input.reader.parquet_files(),
            nodes: self.ask.read.nodes.as_deref(),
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
            one_disk: output
                .is_some_and(|out| everygraph_io::same_disk(self.root, build::directory(out))),
        }
    }

    /// Builds the graph of the plain text of `input` into `target` as `admitted` plans it,
    /// in `job`, on `disks`. A file takes its name only if the call was not stopped.
    fn write(
        &self,
        job: &native::Job,
        input: &Prepared,
        admitted: Admitted<'_>,
        target: Output<'_>,
        disks: &Disks<'_>,
    ) -> Result<(Written, Report), Fail> {
        let build::Admitted { plan, budget } = &admitted.build;
        let memory = Memory::from(Arc::clone(budget));
        let provenance = Provenance {
            engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
            started: everygraph_io::now_ns(),
            inputs: vec![input.identity.clone()],
            ..Provenance::default()
        };
        let keep = || !self.events.stopped();
        let room = |room: &Room| self.room(disks, room, When::Counted);
        let checkpoint = planner::Checkpoint::new(plan, budget, self.events).with_disks(&room);
        let built = input.write(plan, &memory, job, target, provenance, &checkpoint, &keep);
        // The result compares the build's peak with what the build counted, not with the
        // budget it was admitted in (P-9).
        self.run.build.counted(checkpoint.run_bytes());
        built.map_err(|e| match checkpoint.refusal() {
            Some(refusal) => self.refused(job, input, refusal.clone()),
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
                let left = job.fail(native::recoverable(&e));
                let scratch = (job.dir(), job.in_memory());
                error::write(&self.ask.read, self.run.memory.0, scratch, e)
                    .kept(build::kept_line(&left, Surface::Python))
            }
        }
    }
}
