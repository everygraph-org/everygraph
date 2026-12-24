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

use everygraph_core::{Budget, ByteSource, FileBytes, Memory, MemoryKind};
use everygraph_engine::planner::{self, Origin, RefusedAt, Request};
use everygraph_format::container::Provenance;
use everygraph_host::budget::NO_LIMIT;
use everygraph_host::build::{self, MODEL_COMPRESSION_RATIO, PrepareError, Prepared};
use everygraph_host::message::{self, PlainCopy, PythonCall};
use everygraph_host::render;
use everygraph_ingest::build::{
    BuildError, BuildOptions, BuildPhase, Duplicates, Report, Sample, SampleError, SelfLoops,
};
use everygraph_ingest::ids::KeyKind;
use everygraph_ingest::native::{
    self, Call, Held, Leftover, Output, ResumePoint, Spec, WriteError, Written,
};
use everygraph_ingest::text::{
    ColumnSelector, Compression, IdType, TextError, TextOptions, TextReader,
};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::error::{self, Fail, Failure};
use crate::graph::{self, Graph, Shared};
use crate::run::{Event, Events, run};

/// Plain text at least this large is built into `NAME.eg` beside the input when `out`
/// is not given; less stays in memory (`docs/api-sketch.md` § 2.8, a † value). The
/// plain text of a compressed input is [`MODEL_COMPRESSION_RATIO`] times its size.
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

fn open_input(ask: &Ask) -> Result<Opened, Fail> {
    let path = &ask.path;
    let (directed, self_loops, duplicates) = (ask.directed, ask.self_loops, ask.duplicates);
    let input =
        build::prepare(path, &ask.text, directed, self_loops, duplicates).map_err(|e| match e {
            PrepareError::Open(e) => Fail::Os(e, path.display().to_string()),
            // The input is opened within no budget.
            PrepareError::Text(e) => error::text(path, NO_LIMIT, e),
            PrepareError::Parquet => error::parquet(path),
        })?;
    let bytes = input.identity.bytes;
    let plain = match input.reader.layout().compression {
        Compression::None => bytes,
        _ => bytes.saturating_mul(MODEL_COMPRESSION_RATIO),
    };
    let target = match &ask.out {
        Some(out) => Target::File(native::canonical(out)),
        None if plain < FILE_FROM_BYTES => Target::Memory,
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
/// and what it holds.
#[pyfunction]
#[pyo3(signature = (path, *, out, source, target, weight, time, directed, self_loops, duplicates,
                    ids))]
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
) -> PyResult<(String, String)> {
    let columns = [source, target, weight, time];
    let ask = Ask::new(path, out, columns, directed, [self_loops, duplicates, ids]);
    let job = open_input(&ask).map_err(|e| e.into_err(py))?.job;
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
    /// What the read holds beside the build: the plain copy of a compressed input in
    /// scratch held in memory, what that copy is opened in, and the graph it opens.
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

/// The sample of the input of `reader`, held in `memory` while it is taken. A ledger
/// that does not hold it leaves it outside, one block of the input at the most: the
/// read is then refused or admitted by its plan (G-16), which is made from the sample.
fn take_sample<S: ByteSource + Sync>(
    reader: &TextReader<S>,
    memory: &Memory,
) -> Result<Option<Sample>, TextError> {
    match Sample::within(reader, memory) {
        Ok(sample) => Ok(sample),
        Err(SampleError::Text(e)) => Err(e),
        Err(_) => Sample::of(reader),
    }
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
    let opened = open_input(ask)?;
    if events.stopped() {
        return Err(stopped());
    }
    let reader = &opened.input.reader;
    // The input is sampled once: for its summary, which a read always prints (P-3), and
    // for the plan of its build. A compressed input has no blocks to sample before its
    // plain copy is written: its plan takes the model's guess, as the command's does.
    // A sample is held in a ledger of its own inside the process's, with the read's
    // limit: `Run::budget` holds what stays beside the build, and its peak is the figure
    // of a read that its graph file serves (P-9).
    let sampling = Memory::from(graph::budget(run.budget.limit()));
    let sampled = take_sample(reader, &sampling).map_err(|e| error::text(input, limit, e))?;
    let compressed = sampled.is_none();
    let (sample, exact) = build::rows(reader, sampled);
    // Sent with the first plan, once the job says whether this read continues another.
    let text = run.summary.then(|| {
        let name = input
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let summary = render::Input::of(
            name,
            opened.input.identity.bytes,
            reader.layout(),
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
    let mut options = BuildOptions::new(opened.input.graph, run.threads);
    if opened.input.parameters["ids"] == "string" {
        options.ids = options.ids.with_kind(KeyKind::Bytes);
    }
    let build = Build {
        ask,
        run,
        options: &options,
        opened: &opened,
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
                build.served(&sample, out, &graph)?;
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
    let target = match &opened.target {
        Target::File(out) => Output::File(out),
        Target::Memory => Output::Memory,
    };
    let admitted = build.admit(&sample, Admission::First(&target))?;
    let job = match native::Job::open(&root, &spec, events) {
        Ok(job) => job,
        Err(e) => {
            // The plan the run was admitted with comes first, also when its job cannot
            // be opened (G-16).
            build.send(&admitted.plan, &target, None);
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
    build.send(&admitted.plan, &target, Some(job.found()));
    // A run that continues a stopped one is served the phases it kept (G-17).
    for phase in kept {
        events.send(Event::Kept(phase.name()));
    }
    let (written, report) = if compressed {
        // A compressed input is first copied as plain text: part of `reading`.
        if !kept.contains(&BuildPhase::Reading) {
            events.send(Event::Begin(BuildPhase::Reading.name(), None));
        }
        let copy = job
            .plain_copy(reader, events)
            .map_err(|e| build.end(&job, e))?;
        if events.stopped() {
            return Err(build.end(&job, WriteError::Build(BuildError::Stopped)));
        }
        let plain_bytes = copy.len();
        drop(admitted);
        // Scratch on a file system held in memory is memory (P-18). The plain size is
        // known only once the copy is written, so it is reserved then, before the build
        // allocates: the copy may pass the budget for as long as the decompression runs.
        let memory = Memory::from(Arc::clone(&run.budget));
        let _copy = everygraph_io::memory_backed(&root)
            .then(|| {
                let purpose = "the plain copy of the input, in scratch held in memory";
                memory.reserve(purpose, MemoryKind::Anonymous, plain_bytes)
            })
            .transpose()
            .map_err(|refused| {
                Fail::from(error::budget(&refused, limit).text("temp_dir", root.display())).begun()
            })?;
        // The copy is opened within the read's ledger, which the plan holds no more.
        let plain = TextReader::open_within(copy, &ask.text, &memory)
            .map_err(|e| build.end(&job, WriteError::Build(e.into())))?;
        let sample = take_sample(&plain, &sampling)
            .map_err(|e| build.end(&job, WriteError::Build(e.into())))?
            .unwrap_or_else(|| Sample::new(&plain, 0, 0));
        let admitted = build.admit(&sample, Admission::Copied(plain_bytes))?;
        build.write(&job, &plain, admitted, target)?
    } else {
        build.write(&job, reader, admitted, target)?
    };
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
    options: &'a BuildOptions,
    opened: &'a Opened,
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

/// When a build is admitted.
enum Admission<'a> {
    /// Before any work, as the build into this target.
    First(&'a Output<'a>),
    /// Again, once the plain copy of a compressed input holds this many bytes.
    Copied(u64),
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
    /// The plan of the build of the plain text sampled as `sample` (`planner::build`).
    fn plan(&self, sample: &Sample) -> Result<planner::BuildPlan, Fail> {
        let run = self.run;
        let request = Request {
            memory: Some(run.memory),
            threads: Some((run.threads, Origin::Argument)),
            ..Request::default()
        };
        build::plan(
            *sample,
            *self.options,
            &everygraph_host::machine(None),
            &request,
        )
        .map_err(|r| crate::kernels::refused(&r, self.asked(), 0).into())
    }

    /// Plans the build of the plain text sampled as `sample` and takes its budget from
    /// the process's ledger. A plan that is refused is the error. When the read has
    /// sent no plan yet, the refusal comes before any work, and the plan is sent first,
    /// as the plan of a build into its target (`docs/ux-contract.md` G-16). A read that
    /// has sent its plan has written the plain copy since: its refusal is at a
    /// checkpoint (P-22), and says what the copy showed. The caller sends a plan
    /// admitted ([`Self::send`]).
    fn admit(&self, sample: &Sample, at: Admission<'_>) -> Result<Admitted<'_>, Fail> {
        let run = self.run;
        let plan = self.plan(sample)?;
        // The build takes its budget from the process's ledger in one reservation (ADR
        // 0031, "Promise 2"), and gives back the rest of it when it ends. Other graphs and
        // calls hold what the process's ledger holds beyond its reserve and the read's own
        // budget (the plain copy of a compressed input in scratch held in memory).
        let elsewhere = graph::root()
            .used()
            .saturating_sub(everygraph_core::PROCESS_RESERVE + run.budget.used());
        let (plan, budget) = match build::admit(&plan, graph::root()) {
            Ok(admitted) => admitted,
            Err(refused) => {
                let when = match at {
                    Admission::First(target) => {
                        self.send(&refused.plan, target, None);
                        RefusedAt::Before
                    }
                    Admission::Copied(_) => RefusedAt::Checkpoint,
                };
                let refusal = planner::Refusal {
                    when,
                    ..refused.refusal
                };
                let guessed =
                    (self.opened.input.identity.bytes).saturating_mul(MODEL_COMPRESSION_RATIO);
                let document = match at {
                    Admission::Copied(bytes) if bytes > guessed => {
                        let input = self.ask.path.display().to_string();
                        let copy = PlainCopy {
                            input: &input,
                            bytes,
                            guessed,
                        };
                        message::refused_after_copy(&refusal, self.asked(), copy)
                    }
                    _ => message::refused_document(&refusal, self.asked()),
                };
                let f = crate::kernels::refusal(&refusal, &document, elsewhere);
                return Err(f.into());
            }
        };
        let peak = run.build.hold(&budget, plan.run_bytes());
        Ok(Admitted {
            plan,
            budget,
            _peak: peak,
            elsewhere,
        })
    }

    /// The events of a read that the graph file `out` serves, built from the same input
    /// with the same options and opened as `graph`: the plan of the build of the plain
    /// text sampled as `sample` with every phase kept (`BuildPlan::served`), and each
    /// phase as kept (G-16, G-17). Nothing is admitted: no phase runs, so the plan fits
    /// and its figures are those of the opening, which the result compares with what
    /// the read's budget held (P-9).
    fn served(&self, sample: &Sample, out: &Path, graph: &Shared) -> Result<(), Fail> {
        let peak = self.run.budget.peak();
        let bytes = graph.file().container().source().len();
        let plan = self.plan(sample)?.served(peak, bytes);
        self.run.build.served(plan.run_bytes(), peak);
        self.send(&plan, &Output::File(out), None);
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

    /// Sends the plan document of `plan` into `target`, with the phases `found` keeps,
    /// after the summary of the input.
    fn send(&self, plan: &planner::BuildPlan, target: &Output<'_>, found: Option<&ResumePoint>) {
        self.summary.send(found);
        let kept = found.map_or(&[][..], |f| &f.kept);
        let site = self.site(target, kept);
        let document = everygraph_host::document::build(plan, &site);
        self.events.send(Event::Plan(document.to_string()));
    }

    /// What the plan document says of the input, the scratch and `target`
    /// (`planner::BuildSite`), with the phases `kept`.
    fn site<'s>(&'s self, target: &Output<'s>, kept: &'s [BuildPhase]) -> planner::BuildSite<'s> {
        let output = match *target {
            Output::File(out) => Some(out),
            Output::Memory => None,
        };
        planner::BuildSite {
            python: &self.ask.call.python,
            command: &self.ask.call.command,
            input: &self.ask.path,
            input_bytes: self.opened.input.identity.bytes,
            layout: self.opened.input.reader.layout(),
            kept,
            directed_from: self.opened.input.from,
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

    /// Builds the graph of the plain text `reader` into `target` as `admitted` plans it,
    /// in `job`. A file takes its name only if the call was not stopped.
    fn write<S: ByteSource + Sync>(
        &self,
        job: &native::Job,
        reader: &TextReader<S>,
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
            inputs: vec![self.opened.input.identity.clone()],
            ..Provenance::default()
        };
        let keep = || !self.events.stopped();
        let checkpoint = planner::Checkpoint::new(plan, &memory, self.events).measuring(budget);
        let built = native::write(
            reader,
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
                    let _ = job.fail(false);
                    crate::kernels::refused(refusal, self.asked(), *elsewhere).into()
                }
                None => self.end(job, e),
            })
    }

    /// Ends `job` after `e`: a stop keeps the finished phases for the same call again; a
    /// failure keeps nothing.
    fn end(&self, job: &native::Job, e: WriteError) -> Fail {
        match e {
            WriteError::Withdrawn | WriteError::Build(BuildError::Stopped) => {
                *self.left.lock().unwrap_or_else(PoisonError::into_inner) = Some(job.stop());
                stopped()
            }
            e => {
                // A full disk keeps the finished phases for the same call (C-8).
                let _ = job.fail(native::disk_full(&e));
                error::write(&self.ask.path, self.run.memory.0, e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::MemorySource;

    use super::*;

    /// The sample of a read is taken inside the ledger given, which holds at least the
    /// buffers of a block meanwhile and nothing after. A ledger that holds nothing gives
    /// the same sample.
    #[test]
    fn a_sample_is_held_in_its_ledger_while_it_is_taken() {
        let text: String = (0..1_000).map(|i| format!("{i} {}\n", i + 1)).collect();
        let source = MemorySource::new(text.as_bytes());
        let reader = TextReader::open(source, &TextOptions::default()).expect("an edge list");
        let taken = |limit: u64| {
            let budget = Arc::new(Budget::new(limit));
            let memory = Memory::from(Arc::clone(&budget));
            let sample = take_sample(&reader, &memory)
                .expect("read")
                .expect("plain text");
            assert_eq!(budget.used(), 0);
            ((sample.rows, sample.nodes), budget.peak())
        };
        let (sample, held) = taken(u64::MAX);
        assert_eq!(sample, (1_000, 1_001));
        assert!(held >= reader.block_memory(), "{held} bytes held");
        assert_eq!(taken(0), (sample, 0));
    }
}
