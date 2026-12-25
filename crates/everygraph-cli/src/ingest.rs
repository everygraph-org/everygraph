// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph ingest FILE` (`docs/api-sketch.md` § 5): a text edge list to `NAME.eg`,
//! with the summary, the plan, progress lines and the result block of
//! `docs/ux-contract.md` §§ 3–4, and its errors (§ 6.1).
//!
//! The graph is written as `NAME.eg.partial`, committed, read back and checked, then
//! renamed (C-1): a stop at any moment leaves no `NAME.eg` that is not whole. The job
//! keeps its finished phases, and the same command again continues from them (§ 5).

use std::fs::File;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use everygraph_core::{Budget, ByteSource, Memory, MemoryAccountant, MemoryReport, par, untracked};
use everygraph_engine::planner;
use everygraph_engine::run::run_json;
use everygraph_format::container::{Container, Provenance};
use everygraph_host::build::{self, PrepareError, Prepared};
use everygraph_host::message::{self, PythonCall};
use everygraph_host::render::{Event, MadeReport, Surface, render};
use everygraph_ingest::build::{BuildError, BuildPhase, Duplicates, Progress, Report, SelfLoops};
use everygraph_ingest::native::{
    self, Call, Held, Job, JobError, Leftover, ReadBack, Spec, StaleScratch, WriteError,
};
use everygraph_ingest::text::{ColumnSelector, IdType, TextOptions, TextReader};
use everygraph_io::FileSource;
use everygraph_kernels::result::RunFacts;
use serde_json::{Map, Value, json};

use clap::builder::{PossibleValuesParser, TypedValueParser};

use crate::args::Common;
use crate::failure::{self, Failure};
use crate::machine::{self, Machine, RanOn};
use crate::plan::{IngestPlan, request};
use crate::progress::Lines;
use crate::render::{Style, WIDTH, age, counted, size, wrap};
use crate::stop::{self, Reason};

/// What was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "FILE")]
    pub(crate) input: PathBuf,
    #[arg(long, value_name = "NAME")]
    pub(crate) source: Option<String>,
    #[arg(long, value_name = "NAME")]
    pub(crate) target: Option<String>,
    #[arg(long)]
    directed: bool,
    #[arg(long, conflicts_with = "directed")]
    undirected: bool,
    #[arg(long = "self-loops", default_value = "drop", value_parser = PossibleValuesParser::new(["drop", "keep"])
        .map(|s| if s == "keep" { SelfLoops::Keep } else { SelfLoops::Drop }))]
    pub(crate) self_loops: SelfLoops,
    #[arg(long, default_value = "events", value_parser = PossibleValuesParser::new(["events", "collapse", "sum"])
        .map(|s| match s.as_str() { "collapse" => Duplicates::Collapse, "sum" => Duplicates::Sum, _ => Duplicates::Events }))]
    pub(crate) duplicates: Duplicates,
    #[arg(long, default_value = "auto", value_parser = PossibleValuesParser::new(["auto", "string"])
        .map(|s| if s == "string" { IdType::String } else { IdType::Auto }))]
    pub(crate) ids: IdType,
    #[arg(long, value_name = "DIR")]
    pub(crate) temp_dir: Option<PathBuf>,
    #[arg(long)]
    pub(crate) dry_run: bool,
    #[arg(long, value_name = "NAME")]
    pub(crate) weight: Option<String>,
    #[arg(long, value_name = "NAME")]
    pub(crate) time: Option<String>,
    #[command(flatten)]
    pub(crate) common: Common,
}

impl Args {
    /// `--directed`, `--undirected`, or neither.
    pub(crate) fn directed(&self) -> Option<bool> {
        match (self.directed, self.undirected) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        }
    }
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(args, &everygraph_host::machine(None))
        .unwrap_or_else(|failure| failure.report(args.common.json))
}

const HELP: &str = "\
Read a file of edges and build a graph (.eg) beside it.

Usage
  everygraph ingest FILE [OPTIONS]

Options
  --source NAME         the source column (default: from, source, or the first)
  --target NAME         the target column (default: to, target, or the second)
  --weight NAME         a weight column, stored with the edges
  --time NAME           a time column, stored with the edges
  --directed            the edges have a direction
  --undirected          they do not (default unless the columns say from/to)
  --self-loops drop|keep    edges from a node to itself (default: drop)
  --duplicates events|collapse|sum
                        repeated edges (default: events)
  --ids auto|string     how identifiers are read (default: auto)
  --out FILE            where the graph goes (default: NAME.eg beside FILE)
  --memory SIZE         the memory budget, for example 8GB
  --threads N           the most threads to use
  --temp-dir DIR        where scratch files go (default: beside the output)
  --dry-run             print the plan and the estimate, then stop
  --json                print the result as JSON, with nothing around it
  --overwrite           replace a file that is in the way
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

Short forms: -o for --out, -m for --memory, -t for --threads.
";

fn run(args: &Args, machine: &planner::Machine) -> Result<u8, Failure> {
    let started = Instant::now();
    let started_at = everygraph_io::now_ns();
    let options = TextOptions {
        source: args.source.as_deref().map(ColumnSelector::from),
        target: args.target.as_deref().map(ColumnSelector::from),
        weight: args.weight.as_deref().map(ColumnSelector::from),
        time: args.time.as_deref().map(ColumnSelector::from),
        ids: args.ids,
        ..TextOptions::default()
    };
    // The input is opened and sampled in a budget of its own, until the build is admitted.
    let asked = request(args, machine)?;
    let limits = (asked.1, machine.memory.map(|m| m.total()));
    let opening = Budget::new(build::opening(asked.1)).with_pages(everygraph_io::PAGES);
    let opening = Memory::from(Arc::new(opening));
    let mut prepared = build::prepare(
        &args.input,
        &options,
        args.directed(),
        args.self_loops,
        args.duplicates,
        &opening,
    )
    .map_err(|e| match e {
        PrepareError::Open(e) => failure::io("read", &args.input, &e),
        PrepareError::Text(e) => failure::text(&args.input, limits, e),
        PrepareError::Parquet => Failure::of(
            message::parquet(Surface::Command, &args.input.display().to_string()),
            failure::USAGE,
        ),
    })?;
    let output = args
        .common
        .out
        .clone()
        .unwrap_or_else(|| native::default_output(&args.input));
    // A graph built from this input, unchanged, with these parameters is opened; anything
    // else in the way is refused unless `--overwrite` (`docs/api-sketch.md` § 2.7).
    if !args.common.overwrite {
        match prepared.held(&output) {
            Held::Nothing => {}
            Held::Same => return up_to_date(args, &output, &prepared, started),
            held => return Err(failure::output_exists(&output, held == Held::OtherGraph)),
        }
    }
    let root = build::scratch_root(args.temp_dir.as_deref(), &output);
    let ran_on = RanOn::now(&args.input, Some(&root), machine.pages.page);
    let plan = IngestPlan::new(args, &prepared, machine, asked, &opening, (&output, &root))?;
    let reader = &prepared.reader;
    if args.dry_run {
        return Ok(dry_run(args, reader, &plan, &output));
    }
    let err = crate::render::stderr();
    if !plan.fits() {
        let _ = writeln!(
            io::stderr(),
            "{}",
            plan.text(args, reader, err, plan.long(args, reader))
        );
        return Err(plan.refusal(args));
    }
    // The build takes its budget from the process's ledger in one reservation (ADR 0031,
    // "Promise 2").
    let ledger =
        planner::process_ledger(plan.budget(), everygraph_io::PAGES).map_err(|refused| {
            failure::process(plan.budget(), plan.machine_memory(), &refused, None)
        })?;
    let long = plan.long(args, reader);
    let text = plan.text(args, reader, err, long);
    let admitted = prepared.admit(&plan.build, &ledger).map_err(|refused| {
        let python = call(args).python;
        failure::refused(&refused.refusal, PythonCall::Read(&python), &args.input)
    })?;
    let untracked = untracked::Measure::start();
    let spec = Spec {
        call: call(args),
        budget_bytes: plan.budget(),
        threads: admitted.0.threads().get(),
        ..prepared.spec(native::canonical(&output).display().to_string())
    };
    stop::handle().map_err(|e| failure::internal(&format!("Cannot handle signals: {e}.")))?;
    let lines = Lines::new(err.progress(args.common.plain()));
    let job = Job::open(&root, &spec, &lines).map_err(|e| match e {
        JobError::Busy(_) => Failure::of(message::busy(), failure::FAILED),
        JobError::Io { path, error } => failure::io("write", &path, &error),
        // Stopped while the kept work was checked: nothing changed.
        JobError::Stopped(left) => {
            let reason = stop::requested().unwrap_or(Reason::Interrupt);
            let id = build::job_id(&spec);
            let stop = Stop {
                args,
                output: &output,
                job: &id,
                style: err,
            };
            stop.block(reason, BuildPhase::Reading.name(), None, &left);
            Failure::stopped(reason.status())
        }
    })?;
    if long {
        old_scratch(&root, job.dir());
    }
    let _ = writeln!(
        io::stderr(),
        "{}",
        build::resumed(&text, job.found(), WIDTH)
    );

    let run = Run {
        args,
        plan: &plan,
        untracked,
        copied: OnceLock::new(),
        output: &output,
        started,
        started_at,
        ran_on,
        style: err,
        job: &job,
        lines,
    };
    for phase in &job.found().kept {
        run.lines.kept(phase.name(), &kept_detail(&job, *phase));
    }
    let admitted = if prepared.compressed() {
        run.copy(&mut prepared, admitted, &ledger, (&options, &opening))?
    } else {
        admitted
    };
    run.write(&prepared, admitted)?;
    Ok(0)
}

/// Opens `output`, the graph that the build `prepared` would make, prints the notice of
/// `docs/ux-contract.md` § 6.3 and, with `--json`, the file document of § 4.7 with every
/// phase kept; returns the exit status.
fn up_to_date(
    args: &Args,
    output: &Path,
    prepared: &Prepared,
    started: Instant,
) -> Result<u8, Failure> {
    let machine = Machine::probe();
    let (budget, memory) = machine.accountant(&args.common, NonZeroUsize::MIN, output)?;
    let graph = crate::graph::open(output, &memory, (budget, machine.total()))?;
    let name = |p: &Path| {
        p.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    let notice = format!(
        "{} is up to date with {}: opened, not rebuilt.",
        name(output),
        name(&args.input)
    );
    let _ = writeln!(io::stderr(), "{}", wrap("", 0, &notice, WIDTH));
    if args.common.json {
        let spec = prepared.spec(native::canonical(output).display().to_string());
        let kept = [
            BuildPhase::Reading,
            BuildPhase::Identifiers,
            BuildPhase::Building,
            BuildPhase::Checking,
        ]
        .map(BuildPhase::name);
        let document = json!({
            "schema": 1,
            "job": build::job_id(&spec),
            "operation": "ingest",
            "made": {
                "path": output.display().to_string(),
                "kind": "graph",
                "bytes": machine::file_bytes(output),
            },
            "counts": {"nodes": graph.nodes(), "edges": graph.edges()},
            "dropped": {},
            "kept": kept,
            "elapsed_seconds": started.elapsed().as_secs_f64(),
        });
        let _ = writeln!(io::stdout(), "{document}");
    }
    Ok(0)
}

/// The call that makes this job, on each surface: what the stop block and the
/// `old-scratch` warning quote (§ 5.4).
pub(crate) fn call(args: &Args) -> Call {
    let text = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut python = vec![text(&args.input.display().to_string())];
    for (key, value) in [
        ("source", &args.source),
        ("target", &args.target),
        ("weight", &args.weight),
        ("time", &args.time),
    ] {
        if let Some(value) = value {
            python.push(format!("{key}={}", text(value)));
        }
    }
    if let Some(directed) = args.directed() {
        python.push(format!(
            "directed={}",
            if directed { "True" } else { "False" }
        ));
    }
    if args.self_loops == SelfLoops::Keep {
        python.push("self_loops=\"keep\"".into());
    }
    match args.duplicates {
        Duplicates::Collapse => python.push("duplicates=\"collapse\"".into()),
        Duplicates::Sum => python.push("duplicates=\"sum\"".into()),
        Duplicates::Events => {}
    }
    if args.ids == IdType::String {
        python.push("ids=\"string\"".into());
    }
    if let Some(out) = &args.common.out {
        python.push(format!("out={}", text(&out.display().to_string())));
    }
    Call {
        python: format!("eg.read({})", python.join(", ")),
        command: stop::typed(),
    }
}

/// The detail of a kept phase's line: what it made.
fn kept_detail(job: &Job, phase: BuildPhase) -> String {
    let detail = job.detail(phase).unwrap_or_default();
    let n = |key: &str| detail.get(key).and_then(Value::as_u64).unwrap_or(0);
    match phase {
        BuildPhase::Reading => counted(n("rows"), "row", "rows"),
        BuildPhase::Identifiers => counted(n("identifiers"), "identifier", "identifiers"),
        _ => counted(n("buckets"), "part", "parts"),
    }
}

/// The `old-scratch` warning (R-10, § 6.2) for each scratch directory of `root` that no
/// live run holds, other than `ours`, on standard error.
fn old_scratch(root: &Path, ours: &Path) {
    let style = crate::render::stderr();
    let text = old_scratch_text(&native::others(root, ours), style);
    let _ = io::stderr().write_all(style.symbols(&text).as_bytes());
}

/// The warnings for `others`: at most three, then how many more.
fn old_scratch_text(others: &[StaleScratch], style: Style) -> String {
    const SHOWN: usize = 3;
    let mut text = String::new();
    for other in others.iter().take(SHOWN) {
        let name = shown(&other.dir);
        let when = other.stopped.map_or_else(String::new, |t| {
            format!(", {}", age(build::seconds_since(t)))
        });
        let what = format!(
            "Another stopped run left {} of scratch here{when}.",
            size(other.bytes)
        );
        text.push_str(&format!("{} {}\n\n", style.warning(), style.bold(&what)));
        let why = match &other.call {
            Some(call) => format!(
                "{}\n\n{}",
                wrap(
                    "  ",
                    2,
                    &format!("It is {name}, from: {}", call.command),
                    WIDTH
                ),
                wrap(
                    "  ",
                    2,
                    &format!(
                        "Running that command again continues it; to free the space \
                         instead, delete the directory {name}"
                    ),
                    WIDTH,
                )
            ),
            None => wrap(
                "  ",
                2,
                &format!("It is {name}. To free the space, delete the directory {name}"),
                WIDTH,
            ),
        };
        text.push_str(&format!("{why}\n\n  Continuing with this run.\n\n"));
    }
    if others.len() > SHOWN {
        text.push_str(&format!("  and {} more\n\n", others.len() - SHOWN));
    }
    text
}

/// `path` relative to the working directory when it is inside it, absolute otherwise
/// (§ 5.4, `discard:`).
pub(crate) fn shown(path: &Path) -> String {
    let path = native::canonical(path);
    std::env::current_dir()
        .ok()
        .map(|cwd| native::canonical(&cwd))
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether `path` is a graph file.
pub(crate) fn is_graph(path: &Path) -> bool {
    File::open(path)
        .ok()
        .and_then(|f| FileSource::from_file(f).ok())
        .is_some_and(|s| Container::open(s).is_ok())
}

/// Prints the plan and what would happen, writes nothing, and returns the exit status
/// (§ 2.1: all of it on standard output; with `--json` the plan document alone, S-2).
fn dry_run(args: &Args, reader: &TextReader<ReadBack>, plan: &IngestPlan, output: &Path) -> u8 {
    let refusal = (!plan.fits()).then(|| plan.refusal(args));
    if args.common.json {
        let _ = writeln!(io::stdout(), "{}", plan.document(args, reader));
    } else {
        let style = crate::render::stdout();
        let mut text = plan.text(args, reader, style, true);
        let arrow = style.arrow();
        text.push_str(&format!(
            "\n  {}    reading {arrow} identifiers {arrow} building {arrow} checking\n  {}    {}\n\n{}",
            style.dim("phases"),
            style.dim("result"),
            output.display(),
            crate::plan::dry_run_end(refusal.is_none(), "the same command without --dry-run"),
        ));
        let _ = io::stdout().write_all(text.as_bytes());
        if let Some(refusal) = &refusal {
            refusal.print_text();
        }
    }
    refusal.map_or(0, |refusal| refusal.status())
}

/// Runs `f` on a pool of `threads` threads: the binary decides how many exist, and the
/// build reserves its buffers for that many.
fn in_pool<T: Send>(
    threads: NonZeroUsize,
    f: impl FnOnce() -> Result<T, WriteError> + Send,
) -> Result<T, WriteError> {
    par::with_threads(threads, f).unwrap_or_else(|e| {
        Err(WriteError::Io {
            path: PathBuf::from("the threads"),
            error: io::Error::other(e.to_string()),
        })
    })
}

/// A plan admitted, and the budget it was admitted in.
type Admitted = (planner::BuildPlan, Arc<Budget>);

/// What a run needs once its plan fits and its job is open.
struct Run<'a> {
    args: &'a Args,
    /// The plan the run was first admitted with.
    plan: &'a IngestPlan,
    /// The measure of what the process holds beyond its ledger.
    untracked: untracked::Measure,
    /// What the budget saw in which the plain copy of a compressed input was written.
    copied: OnceLock<MemoryReport>,
    output: &'a Path,
    started: Instant,
    started_at: Option<i64>,
    ran_on: RanOn,
    style: Style,
    job: &'a Job,
    lines: Lines,
}

impl Run<'_> {
    /// Writes the plain copy of the compressed input `prepared` in the budget `admitted` on
    /// the guess of its plain text, and makes it the input read from here on, as `text`
    /// asks, opened in the budget `opening`; then plans the build again on the sample of the
    /// copy, taken there too, and admits it in `ledger` in the place of the first.
    fn copy(
        &self,
        prepared: &mut Prepared,
        (plan, budget): Admitted,
        ledger: &Arc<Budget>,
        (text, opening): (&TextOptions, &Memory),
    ) -> Result<Admitted, Failure> {
        if !self.job.kept(BuildPhase::Reading) {
            self.lines.begin(BuildPhase::Reading, None);
        }
        let guessed = prepared.plain_bytes();
        let copy = in_pool(plan.threads(), || {
            let memory = Memory::from(Arc::clone(&budget));
            (self.job).plain_copy(&prepared.reader, &memory, &self.lines)
        })
        .map_err(|e| self.end(e))?;
        let _ = self.copied.set(budget.report());
        // The copy keeps its room where the scratch is held in memory, and only that.
        budget.trim_claim(0);
        drop(budget);
        let bytes = copy.len();
        let (sample, _) = (prepared.copied(copy, text, opening))
            .and_then(|()| prepared.sample(opening))
            .map_err(|e| self.end(e.into()))?;
        let again = self.plan.again(self.args, prepared, sample)?;
        prepared.admit(&again, ledger).map_err(|refused| {
            let (input, python) = (&self.args.input, call(self.args).python);
            let asked = PythonCall::Read(&python);
            let sizes = (bytes, guessed);
            let (refusal, document) =
                build::refused_after_copy(refused.refusal, asked, input, sizes);
            self.failed(failure::refusal(&refusal, &document, input), true)
        })
    }

    /// Ends the job after `e`: a stop keeps the finished phases and prints the stop
    /// block (§ 5.4).
    fn end(&self, e: WriteError) -> Failure {
        let keep = native::recoverable(&e);
        let failure = match e {
            WriteError::Build(BuildError::Stopped) | WriteError::Withdrawn => {
                let reason = stop::requested().unwrap_or(Reason::Interrupt);
                let (during, fraction) = self.lines.running().unwrap_or(("checking", None));
                let left = self.job.stop();
                let stop = Stop {
                    args: self.args,
                    output: self.output,
                    job: self.job.id(),
                    style: self.style,
                };
                stop.block(reason, during, fraction, &left);
                return Failure::stopped(reason.status());
            }
            WriteError::Build(e) => {
                let limits = (self.plan.budget(), self.plan.machine_memory());
                failure::build(&self.args.input, limits, e)
            }
            WriteError::Io { path, error } => failure::io("write", &path, &error),
        };
        self.failed(failure, keep)
    }

    /// Ends the job after `failure`: its scratch is removed, unless the same command can
    /// use the finished phases once the cause is fixed, as `keep` says (C-8).
    fn failed(&self, failure: Failure, keep: bool) -> Failure {
        let left = self.job.fail(keep);
        match &left.scratch {
            // R2 of `design/preview/refusals.md`: a plain copy kept alone is no phase.
            Some(dir) if !left.kept.is_empty() => {
                let kept: Vec<&str> = left.kept.iter().map(|p| p.name()).collect();
                failure.left(format!(
                    "Kept {} in {}: once there is room, run the same command again.",
                    kept.join(", "),
                    shown(dir)
                ))
            }
            _ => failure,
        }
    }

    /// What was measured of the build on `threads` threads in `budget`, as `meta.run` of a
    /// result holds it (`docs/api-sketch.md` § 5.3).
    fn facts(&self, threads: NonZeroUsize, budget: &Budget) -> Value {
        let mut facts = RunFacts {
            threads: u32::try_from(threads.get()).ok(),
            wall_ns: u64::try_from(self.started.elapsed().as_nanos()).ok(),
            ..RunFacts::default()
        };
        let mut report = budget.report();
        if let Some(copied) = self.copied.get() {
            // What it still held then, the copy in memory, the build had beside it.
            report.peak = copied.peak.max(report.peak + copied.used);
            report.purposes.extend(copied.purposes.iter().copied());
        }
        facts.measured(&report, &self.untracked);
        let mut run = run_json(&facts);
        self.ran_on.put(&mut run);
        run
    }

    /// Builds the graph of the plain text of `prepared` into `NAME.eg.partial` as it was
    /// `admitted`, checks it, and renames it.
    fn write(&self, prepared: &Prepared, admitted: Admitted) -> Result<(), Failure> {
        let (args, output, job) = (self.args, self.output, self.job);
        let (plan, budget) = admitted;
        let memory = Memory::from(Arc::clone(&budget));
        let provenance = Provenance {
            engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
            started: self.started_at,
            inputs: vec![job.input()],
            ..Provenance::default()
        };
        let checkpoint = planner::Checkpoint::new(&plan, &memory, &self.lines);
        let written = in_pool(plan.threads(), || {
            native::write(
                &prepared.reader,
                plan.options(),
                &memory,
                job.scratch(),
                job,
                native::Output::File(output),
                provenance,
                &checkpoint,
                // A signal that came before the graph takes its name stops the run (C-2).
                &|| stop::requested().is_none(),
            )
        });
        let (written, report, _) = written.map_err(|e| match checkpoint.refusal() {
            Some(refusal) => {
                let python = call(args).python;
                let failure = failure::refused(refusal, PythonCall::Read(&python), &args.input);
                self.failed(failure, true)
            }
            None => self.end(e),
        })?;
        let bytes = match written {
            native::Written::File(_, bytes) => bytes,
            native::Written::Memory(b) => b.len() as u64,
        };
        let elapsed = self.started.elapsed().as_secs_f64();
        result_block(output, bytes, &report, elapsed, self.style);
        if args.common.json {
            let kept: Vec<&str> = job.found().kept.iter().map(|p| p.name()).collect();
            let mut document = file_document(job.id(), output, bytes, &report, &kept, elapsed);
            document["written"] = native::written(&job.wrote(), report.edges);
            document["run"] = self.facts(plan.threads(), &budget);
            let _ = writeln!(io::stdout(), "{document}");
        }
        Ok(())
    }
}

/// What the stop block of a job says (§ 5.4).
struct Stop<'a> {
    args: &'a Args,
    output: &'a Path,
    job: &'a str,
    style: Style,
}

impl Stop<'_> {
    /// The stop block on standard error, and with `--json` the stop document on
    /// standard output (§ 5.4).
    fn block(&self, reason: Reason, during: &str, fraction: Option<f64>, left: &Leftover) {
        let kept: Vec<&str> = left.kept.iter().map(|p| p.name()).collect();
        let name = self
            .output
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let written = if self.output.exists() {
            format!("nothing: {name} is unchanged")
        } else {
            format!("nothing: there is no {name} yet")
        };
        let mut discard = Vec::new();
        if let Some(dir) = &left.scratch {
            discard.push(shown(dir));
        }
        if let Some(partial) = &left.partial {
            discard.push(shown(partial));
        }
        let call = call(self.args);
        let stopped = json!({
            "reason": reason.name(),
            "during": during,
            "fraction": fraction,
            "kept": kept,
            "dropped": [during],
            "scratch": left.scratch.as_ref().map(|dir| json!({
                "path": shown(dir), "bytes": left.bytes,
            })),
            "partial": left.partial.as_ref().map(|p| shown(p)),
            "written": [],
            "resume": {"python": call.python, "command": call.command},
            "discard": discard,
        });
        let job = ("ingest", self.job);
        stop::report(&stopped, &written, job, self.args.common.json, self.style);
    }
}

/// The result block of a graph made (G-11 to G-13), on standard error.
fn result_block(output: &Path, bytes: u64, report: &Report, seconds: f64, style: Style) {
    let dropped = [
        (report.dropped_self_loops, "self-loop", "self-loops"),
        (report.dropped_duplicates, "duplicate", "duplicates"),
        (report.rejected, "rejected row", "rejected rows"),
    ];
    let made = MadeReport {
        name: output
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        facts: vec![
            size(bytes),
            counted(report.nodes, "node", "nodes"),
            counted(report.edges, "edge", "edges"),
        ],
        seconds,
        dropped: dropped
            .iter()
            .filter(|(n, ..)| *n > 0)
            .map(|&(n, one, many)| counted(n, one, many))
            .collect(),
        merged: report.merged,
        file: Some(output.display().to_string()),
    };
    let text = render(&[Event::Made(&made)], Surface::Command, style, WIDTH);
    let _ = write!(io::stderr(), "\n{text}");
}

/// The file document of `docs/ux-contract.md` § 4.7.
fn file_document(
    job: &str,
    output: &Path,
    bytes: u64,
    report: &Report,
    kept: &[&str],
    seconds: f64,
) -> Value {
    let mut counts = Map::new();
    let mut dropped = Map::new();
    for (key, value) in report.counts() {
        if let Some(key) = key.strip_prefix("counts.") {
            counts.insert(key.into(), value.into());
        } else if let Some(key) = key.strip_prefix("dropped.").filter(|_| value > 0) {
            dropped.insert(key.into(), value.into());
        }
    }
    json!({
        "schema": 1,
        "job": job,
        "operation": "ingest",
        "made": {"path": output.display().to_string(), "kind": "graph", "bytes": bytes},
        "counts": counts,
        "dropped": dropped,
        "kept": kept,
        "elapsed_seconds": seconds,
    })
}

// The worked example of § 6.2 is written with Unix paths; Windows renders the same
// directory with a drive letter.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Where the system reports no memory figure and no budget is given, an ingest
    /// completes on an input whose per-node state is above what its sample shows: its
    /// first lines repeat one edge, the rest name a new node each. The least before the
    /// cut, planned on that sample, is refused at the cut.
    #[test]
    fn with_no_memory_figure_an_ingest_completes_past_its_sample() {
        use std::ffi::OsString;
        use std::io::Write as _;

        use crate::args::{Command, parse};

        let dir = crate::table::tests::Scratch::new("ingest");
        let input = dir.join("e.txt");
        let mut text = Vec::new();
        // More than the first block of 4 MiB, which is the sample.
        for _ in 0..1_200_000 {
            text.extend_from_slice(b"0 1\n");
        }
        for i in 0..2_000_000_u64 {
            writeln!(text, "{i} {}", i + 10_000_000).unwrap();
        }
        std::fs::write(&input, text).unwrap();
        let words: Vec<OsString> = ["ingest".as_ref(), input.as_os_str(), "--json".as_ref()]
            .into_iter()
            .map(OsString::from)
            .collect();
        let Ok(Ok(Command::Ingest(args))) = parse(&words) else {
            panic!("ingest parses");
        };
        let mut machine = everygraph_host::machine(None);
        machine.memory = None;
        match run(&args, &machine) {
            Ok(status) => assert_eq!(status, 0),
            Err(refused) => panic!("{}", refused.document()),
        }
    }

    /// The worked example of § 6.2, and the count past three.
    #[test]
    fn other_scratch_is_named_with_its_command_and_counted_past_three() {
        let style = Style {
            unicode: true,
            colour: false,
            terminal: false,
            piped: true,
        };
        let days = 3 * 86_400 * 1_000_000_000;
        let other = |name: &str, call: Option<&str>| StaleScratch {
            dir: PathBuf::from("/data").join(name),
            bytes: 12_000_000_000,
            stopped: everygraph_io::now_ns().map(|now| now - days),
            call: call.map(|c| Call {
                command: c.into(),
                ..Call::default()
            }),
        };
        let one = [other(
            ".everygraph-31a0",
            Some("everygraph ingest transfers.parquet --undirected"),
        )];
        let text = old_scratch_text(&one, style);
        let expected = "! Another stopped run left 12.0 GB of scratch here, 3 days ago.\n\n  \
                        It is /data/.everygraph-31a0, from: everygraph ingest \
                        transfers.parquet\n  --undirected\n\n  Running that command again \
                        continues it; to free the space instead, delete the\n  directory \
                        /data/.everygraph-31a0\n\n  Continuing with this run.\n\n";
        assert_eq!(text, expected);
        let five: Vec<StaleScratch> = (0..5)
            .map(|i| other(&format!(".everygraph-{i}"), None))
            .collect();
        let text = old_scratch_text(&five, style);
        assert_eq!(text.matches("Another stopped run").count(), 3);
        assert!(text.ends_with("  and 2 more\n\n"), "{text}");
        assert!(
            text.contains("It is /data/.everygraph-0. To free the space"),
            "{text}"
        );
    }
}
