// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph ingest FILE` (`docs/api-sketch.md` § 5): a text edge list to `NAME.eg`,
//! with the summary, the plan, progress lines and the result block of
//! `docs/ux-contract.md` §§ 3–4, and its errors (§ 6.1).
//!
//! The graph is written as `NAME.eg.partial`, committed, read back and checked, then
//! renamed (C-1): a stop at any moment leaves no `NAME.eg` that is not whole. The job
//! keeps its finished phases, and the same command again continues from them (§ 5).

use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use everygraph_core::{Budget, Memory, MemoryReport, par, untracked};
use everygraph_engine::planner::{self, Origin, Refusal, Request};
use everygraph_engine::run::run_json;
use everygraph_engine::weights::Total;
use everygraph_format::container::{Container, Provenance};
use everygraph_host::Opens;
use everygraph_host::build::{self, Admitted, Asked, AskedRun, PrepareError, Prepared, shown};
use everygraph_host::disks::{Disks, When};
use everygraph_host::message::{self, Message, NoRoom, PythonCall};
use everygraph_host::reading::weight_document;
use everygraph_host::render::{Event, MadeReport, Surface, changes, render};
use everygraph_host::text::{count, python_string};
use everygraph_ingest::build::{
    BuildError, BuildPhase, Duplicates, Progress, Report, Room, SelfLoops, Silent,
};
use everygraph_ingest::ids;
use everygraph_ingest::native::{
    self, Call, Held, Job, JobError, Leftover, Spec, StaleScratch, WriteError,
};
use everygraph_ingest::text::{
    Decimal, Delimiter, Header, IdType, Missing, OnInvalid, TextOptions, TimeFormat, TimeUnit,
};
use everygraph_io::FileSource;
use everygraph_kernels::result::RunFacts;
use serde_json::{Map, Value, json};

use clap::ArgAction;
use clap::builder::{NonEmptyStringValueParser, PossibleValuesParser, TypedValueParser};

use crate::args::{Common, Threads};
use crate::failure::{self, EXIT_STATUSES, Failure};
use crate::machine::{Machine, RanOn};
use crate::output;
use crate::plan::{IngestPlan, request};
use crate::progress::{self, Lines};
use crate::render::{Style, WIDTH, age, counted, size, wrap};
use crate::stop::{self, Reason};

/// What was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = format!("{HELP}{EXIT_STATUSES}"))]
pub(crate) struct Args {
    #[arg(value_name = "FILE")]
    pub(crate) input: PathBuf,
    #[arg(long, value_name = "FILE")]
    pub(crate) nodes: Option<PathBuf>,
    #[arg(long, value_name = "COLUMN")]
    node_id: Option<String>,
    #[arg(long, value_name = "COLUMN", action = ArgAction::Append)]
    source: Vec<String>,
    #[arg(long, value_name = "COLUMN", action = ArgAction::Append)]
    target: Vec<String>,
    #[arg(long, value_name = "NAME,NAME", value_parser = node_types)]
    node_types: Option<[String; 2]>,
    #[arg(long, value_name = "COLUMN")]
    source_type: Option<String>,
    #[arg(long, value_name = "COLUMN")]
    target_type: Option<String>,
    #[arg(long)]
    no_types: bool,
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
    #[arg(long, default_value = "auto", value_parser = PossibleValuesParser::new(["auto", "uint64", "int64", "string"])
        .map(|s| IdType::named(&s).expect("each value names a type")))]
    ids: IdType,
    #[arg(long, value_name = "DIR")]
    pub(crate) temp_dir: Option<PathBuf>,
    #[arg(long)]
    pub(crate) dry_run: bool,
    #[arg(long, value_name = "COLUMN")]
    weight: Option<String>,
    #[arg(long, value_name = "COLUMN")]
    time: Option<String>,
    #[arg(long, value_parser = PossibleValuesParser::new(["s", "ms", "us", "ns"])
        .map(|s| TimeUnit::named(&s).expect("each value names a unit")))]
    time_unit: Option<TimeUnit>,
    #[arg(long, value_name = "FORMAT", value_parser = time_format)]
    time_format: Option<TimeFormat>,
    #[arg(long, value_parser = PossibleValuesParser::new(["yes", "no"])
        .map(|s| if s == "yes" { Header::Present } else { Header::Absent }))]
    header: Option<Header>,
    #[arg(long, value_name = "N", default_value_t = 0, hide_default_value = true)]
    skip_lines: u64,
    #[arg(long, value_name = "MARK", value_parser = separator)]
    separator: Option<Delimiter>,
    #[arg(long, value_parser = PossibleValuesParser::new([".", ","])
        .map(|s| Decimal::named(&s).expect("each value names a mark")))]
    decimal: Option<Decimal>,
    #[arg(long, value_name = "VALUE", allow_negative_numbers = true,
        value_parser = NonEmptyStringValueParser::new())]
    missing: Vec<String>,
    #[arg(long)]
    no_comments: bool,
    #[arg(long)]
    skip_invalid: bool,
    #[command(flatten)]
    pub(crate) on: Threads,
    #[command(flatten)]
    pub(crate) common: Common,
}

impl Args {
    /// Refuses an option that says more of another one, which was not given.
    pub(crate) fn complete(&self) -> Result<(), Failure> {
        if self.node_id.is_some() && self.nodes.is_none() {
            let what = "--node-id is a column of the table of nodes: give the table with --nodes.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        if self.node_types.is_some() && self.nodes.is_some() {
            let what = "--node-types names two types of node, and a table of nodes does not say \
                        the type of each: give one of --node-types and --nodes.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        let types = [&self.source_type, &self.target_type].map(Option::is_some);
        let what = if types == [true, false] || types == [false, true] {
            Some("--source-type and --target-type are the types of the two ends: give both.")
        } else if types[0] && self.node_types.is_some() {
            Some(
                "--source-type and --target-type are columns with the types of node, and \
                 --node-types names them: give one of the two.",
            )
        } else if types[0] && self.nodes.is_some() {
            Some(
                "--source-type and --target-type are the types of the nodes of the edges, and a \
                 table of nodes does not say the type of each: give one of them and --nodes.",
            )
        } else if self.no_types && (types[0] || self.node_types.is_some()) {
            Some(
                "--no-types reads the nodes as one set, and --node-types, or --source-type and \
                 --target-type, give their types: give one of them.",
            )
        } else {
            None
        };
        if let Some(what) = what {
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        for (option, columns) in [("--source", &self.source), ("--target", &self.target)] {
            if columns.len() > 1 {
                let what = format!(
                    "{option} takes one column, not {}: an end of an edge is one column.",
                    counted(columns.len() as u64, "column", "columns")
                );
                let message = Message::new("UsageError", what);
                return Err(Failure::of_class(
                    message.ways(vec![message::one_text_column()]),
                ));
            }
        }
        if self.time_unit.is_some() && self.time.is_none() {
            let what = "--time-unit is the unit of a time column: name it with --time.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        if self.time_format.is_some() && self.time.is_none() {
            let what = "--time-format is the form of a time column: name it with --time.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        if self.time_format.is_some() && self.time_unit.is_some() {
            let what = "--time-format is of dates and --time-unit of numbers: give one of them.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        if !self.missing().fits() {
            let what = format!(
                "--missing takes words of {} bytes in all at the most.",
                count(Missing::MOST_BYTES as u64)
            );
            return Err(failure::usage(what, "ingest"));
        }
        if self.decimal.is_some() && self.weight.is_none() {
            let what = "--decimal is the mark in the numbers of a weight: name it with --weight.";
            return Err(failure::usage(what.to_owned(), "ingest"));
        }
        Ok(())
    }

    /// The values for a cell that has none.
    fn missing(&self) -> Missing {
        self.missing.iter().cloned().collect()
    }

    /// The read that they ask for.
    pub(crate) fn asked(&self) -> Asked {
        Asked {
            path: self.input.clone(),
            nodes: self.nodes.clone(),
            node_id: self.node_id.clone(),
            out: self.common.out.clone(),
            text: TextOptions {
                source: self.source.first().cloned(),
                target: self.target.first().cloned(),
                weight: self.weight.clone(),
                time: self.time.clone(),
                time_unit: self.time_unit,
                time_format: self.time_format,
                header: self.header.unwrap_or_default(),
                skip_lines: self.skip_lines,
                delimiter: self.separator.unwrap_or_default(),
                decimal: self.decimal,
                ids: self.ids,
                missing: self.missing(),
                node_types: self.node_types.clone(),
                types: (self.source_type.clone().zip(self.target_type.clone())).map(Into::into),
                one_set: self.no_types,
                comments: !self.no_comments,
                on_invalid: match self.skip_invalid {
                    true => OnInvalid::Skip,
                    false => OnInvalid::Refuse,
                },
                ..TextOptions::default()
            },
            directed: match (self.directed, self.undirected) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            self_loops: self.self_loops,
            duplicates: self.duplicates,
            run: AskedRun {
                threads: self.on.threads,
                memory: (self.common.memory.as_ref())
                    .filter(|given| given.origin == Origin::Argument)
                    .map(|given| python_string(&given.text)),
                temp_dir: self.temp_dir.clone(),
                overwrite: self.common.overwrite,
            },
        }
    }
}

/// The separator that `--separator` names.
fn separator(name: &str) -> Result<Delimiter, String> {
    Delimiter::named(name).ok_or_else(|| "one mark, such as ;, or the word tab or space".to_owned())
}

/// The two names that `--node-types` gives.
fn node_types(text: &str) -> Result<[String; 2], String> {
    let names = text
        .split_once(',')
        .map(|(source, target)| [source, target]);
    names
        .filter(ids::are_types)
        .map(|names| names.map(str::to_owned))
        .ok_or_else(|| {
            "two names, of the nodes of the source and of the target, as user,film; a name has \
             1 to 255 bytes, no : and no blank at its ends"
                .to_owned()
        })
}

/// The format that `--time-format` gives.
fn time_format(text: &str) -> Result<TimeFormat, String> {
    TimeFormat::new(text)
        .ok_or_else(|| "a day, a month and a year, such as %d/%m/%Y or %d/%m/%Y %H:%M".to_owned())
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(args, &everygraph_host::machine(None))
        .unwrap_or_else(|failure| failure.report(args.common.json))
}

const HELP: &str = "\
Read a table of edges and build a graph (.eg) beside it.

Usage
  everygraph ingest FILE [OPTIONS]

FILE is a text (CSV, TSV or spaces; plain, .gz or .zst) or Parquet: a file, a folder
of files, or a pattern between quotes (\"transfers/day=2024-*/*.parquet\").

Options
  --source COLUMN       the source column (default: the first of two names that
                        say a direction, as from and to, or payer and payee;
                        else the first column)
  --target COLUMN       the target column (default: the other of the two, else the
                        second column)
  --weight COLUMN       a weight column, stored with the edges
  --time COLUMN         a time column, stored with the edges
  --time-unit s|ms|us|ns    the unit of its numbers since 1970 (default: none,
                        whole numbers stay as they are written)
  --time-format FORMAT  the form of its dates when that is not ISO 8601, as
                        %d/%m/%Y or \"%m/%d/%y %I:%M %p\"
  --decimal .|,         the mark before the decimals of the weight (default: as its
                        numbers say)
  --nodes FILE          a table of nodes, when FILE is Parquet: each of its
                        identifiers is a node, also without an edge
  --node-id COLUMN      its column of identifiers (default: id, node, else the
                        first)
  --node-types NAME,NAME    the source and the target are two types of node, as
                        user,film: the same identifier in both is two nodes.
                        Columns of these two names are the source and the target
  --source-type COLUMN  the type of node of the source of each row, a name such as
                        user (default: source_type, just before source)
  --target-type COLUMN  that of the target, with --source-type
  --no-types            the nodes are one set, whatever the file says of their types:
                        a name that two types have is one node
  --directed            the edges have a direction
  --undirected          they do not (default unless a comment at the head says
                        directed, or the names of the two columns do)
  --self-loops drop|keep    edges from a node to itself (default: drop)
  --duplicates events|collapse|sum
                        repeated edges (default: events)
  --ids auto|uint64|int64|string
                        how identifiers are read (default: auto)
  --header yes|no       whether the first line names the columns (default: as its
                        words say)
  --skip-lines N        pass over the first N lines, as a title above the table
  --separator MARK      what is between two columns: a mark, as ;, or the word tab
                        or space (default: as the first lines say)
  --missing VALUE       a cell with VALUE, as NA, is empty; again for each other one
                        (default: such a word is no node, but among codes of its
                        form)
  --no-comments         read the lines at the head that start with # or % as rows
  --skip-invalid        leave out the rows that are not valid, and count them
  --out FILE            where the graph goes (default: NAME.eg beside FILE)
  --memory SIZE         the memory budget, for example 8GB
  --threads N           the most threads to use
  --temp-dir DIR        where scratch files go (default: beside the output)
  --dry-run             print the plan and the estimate, then stop
  --json                print the result as JSON, with nothing around it
  --overwrite           replace a file that is in the way
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

COLUMN is a name in the header, or a position from 1.
Short forms: -o for --out, -m for --memory, -t for --threads.
";

fn run(args: &Args, machine: &planner::Machine) -> Result<u8, Failure> {
    let (started, started_at) = (Instant::now(), everygraph_io::now_ns());
    let opening = Opening::of(args, machine)?;
    let mut prepared = opening.prepare()?;
    let output = output_of(args, &prepared)?;
    // A graph built from this input, unchanged, with these parameters is opened; anything
    // else in the way is refused unless `--overwrite` (`docs/api-sketch.md` § 2.7).
    if !args.common.overwrite {
        match prepared.held(&output) {
            Held::Nothing => {}
            Held::Same => return up_to_date(args, &output, &prepared, started),
            held => return Err(failure::output_exists(&output, held == Held::OtherGraph)),
        }
    }
    failure::can_create("ingest", &output)?;
    let root = build::scratch_root(args.temp_dir.as_deref(), &output);
    build::can_scratch(&root).map_err(|e| failure::unwritten("ingest", &root, &e))?;
    let ran_on = RanOn::now(&prepared.beside, Some(&root), machine.pages.page);
    let plan = opening.plan(&prepared, (&output, &root))?;
    let spec = prepared.spec(native::canonical(&output).display().to_string());
    let disks = Disks {
        scratch: &root,
        output: Some(&output),
    };
    let checked = checked(args, &plan, &disks, &spec);
    if args.dry_run {
        return dry_run(args, &prepared, &plan, &output, checked.err());
    }
    let style = crate::render::stderr();
    let long = plan.long(args, &prepared);
    let text = plan.text(args, &prepared, style, long);
    if let Err(refusal) = checked {
        let _ = writeln!(io::stderr(), "{text}");
        return Err(refusal);
    }
    // The build takes its budget from the process's ledger in one reservation (ADR 0031,
    // "The guarantee of memory").
    let ledger = planner::process_ledger(opening.limits.0, everygraph_io::PAGES)
        .map_err(|e| failure::overrun("ingest", opening.limits, &e, false))?;
    let admitted =
        (prepared.admit(&plan.build, &ledger)).map_err(|not| refused(args, &not.refusal))?;
    let untracked = untracked::Measure::start();
    let spec = Spec {
        call: call(args),
        budget_bytes: plan.budget(),
        threads: admitted.plan.threads().get(),
        ..spec
    };
    stop::handle().map_err(|e| failure::internal(&format!("Cannot handle signals: {e}.")))?;
    let lines = Lines::of(&args.common, long);
    let job = opened(args, &root, &spec, &lines, &output)?;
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
        long,
        disks,
        spec: &spec,
        untracked,
        copied: Mutex::default(),
        output: &output,
        started,
        started_at,
        ran_on,
        style,
        job: &job,
        lines,
    };
    run.whole(prepared, admitted, &ledger, &opening.memory)?;
    Ok(0)
}

/// The input as it is opened and sampled, in a budget of its own, until the build is admitted.
struct Opening<'a> {
    args: &'a Args,
    machine: &'a planner::Machine,
    request: Request,
    /// The budget of the call, and the machine's memory.
    limits: (u64, Option<u64>),
    within: Arc<Budget>,
    memory: Memory,
}

impl<'a> Opening<'a> {
    fn of(args: &'a Args, machine: &'a planner::Machine) -> Result<Self, Failure> {
        let (request, budget) = request(args, machine)?;
        let within = Budget::new(build::opening(budget)).with_pages(everygraph_io::PAGES);
        let within = Arc::new(within);
        Ok(Self {
            args,
            machine,
            request,
            limits: (budget, machine.memory.map(|m| m.total())),
            memory: Memory::from(Arc::clone(&within)),
            within,
        })
    }

    fn prepare(&self) -> Result<Prepared, Failure> {
        build::prepare(&self.args.asked(), &self.memory).map_err(|e| match e {
            PrepareError::Open(path, e) => failure::io("read", &path, &e),
            PrepareError::Read(e) => self.unread(e),
            PrepareError::Refused(message) => Failure::of_class(*message),
        })
    }

    /// The plan of the ingest of `prepared`, which writes to these two places: its output and
    /// its scratch. No one handles a signal yet: an interrupt ends the process.
    fn plan(&self, prepared: &Prepared, at: (&Path, &Path)) -> Result<IngestPlan, Failure> {
        let sample = (prepared.sample(&self.memory, &Silent)).map_err(|e| self.unread(e))?;
        IngestPlan::new(
            self.args,
            prepared,
            self.machine,
            self.request.clone(),
            sample,
            at,
        )
    }

    /// The failure of `e`, which ended the opening or the sample.
    fn unread(&self, e: BuildError) -> Failure {
        match e {
            BuildError::Budget(not) => {
                let from = (self.request.memory).map_or(Origin::Default, |(_, from)| from);
                let budget = (self.limits.0, from);
                let refusal =
                    build::not_opened(&not, &self.within, budget, None, self.machine.memory);
                refused(self.args, &refusal)
            }
            e => failure::build(&self.args.asked(), self.limits, None, e),
        }
    }
}

/// The path of the graph, which is none of the inputs.
fn output_of(args: &Args, prepared: &Prepared) -> Result<PathBuf, Failure> {
    let given = args.common.out.clone();
    let output = given.unwrap_or_else(|| native::default_output(&prepared.beside));
    for input in [Some(&args.input), args.nodes.as_ref()]
        .into_iter()
        .flatten()
    {
        failure::over_input(input, &output)?;
    }
    Ok(output)
}

/// The refusal of `plan`, by its memory or by `disks`, for the files of the job `spec`; warns
/// where these may be short.
fn checked(args: &Args, plan: &IngestPlan, disks: &Disks<'_>, spec: &Spec) -> Result<(), Failure> {
    if !plan.fits() {
        return Err(plan.refusal(args));
    }
    let python = args.asked().again();
    let asked = (PythonCall::Written(&python), "out");
    room(disks, &plan.build.room_on_disk(), When::Before(spec))
        .map_err(|no_room| failure::refused_room("ingest", Some(asked), &no_room))
}

/// Whether `disks` have room for the files of a build, which take `room`; warns where they may not.
fn room(disks: &Disks<'_>, room: &Room, when: When<'_>) -> Result<(), NoRoom> {
    disks.check(room, when)?.iter().for_each(failure::warning);
    Ok(())
}

/// The job `spec` of the graph `output`, with its scratch in `root`: what a run of it left there
/// is taken up, and checked first, which `lines` shows.
fn opened(
    args: &Args,
    root: &Path,
    spec: &Spec,
    lines: &Lines,
    output: &Path,
) -> Result<Job, Failure> {
    Job::open(root, spec, lines).map_err(|e| match e {
        JobError::Busy(_) => Failure::of(message::busy(), failure::FAILED).about(output),
        JobError::Io { path, error } => failure::unwritten("ingest", &path, &error),
        // Stopped while the kept work was checked: nothing changed.
        JobError::Stopped(left) => {
            let reason = stop::requested().unwrap_or(Reason::Interrupt);
            let id = build::job_id(spec);
            let stop = Stop {
                args,
                output,
                job: &id,
                style: crate::render::stderr(),
            };
            stop.block(reason, BuildPhase::Reading.name(), None, &left);
            Failure::stopped(reason.status())
        }
    })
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
    let asked = Machine::probe().budget(args.common.memory.as_ref());
    let asked = asked.map_err(Failure::on_existing_file)?;
    let (graph, _budget) = crate::graph::open(output, &asked, |file| {
        Opens::default().planned(file, "ingest", false)
    })?;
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
                "bytes": std::fs::metadata(output).map_or(0, |file| file.len()),
            },
            "counts": {"nodes": graph.nodes(), "edges": graph.edges()},
            "dropped": {},
            "kept": kept,
            "elapsed_seconds": started.elapsed().as_secs_f64(),
            "read": prepared.reading.document(),
        });
        output::document(&document).map_err(Failure::on_existing_file)?;
    }
    Ok(0)
}

/// The call that makes this job, on each surface: what the stop block and the
/// `old-scratch` warning quote (§ 5.4).
pub(crate) fn call(args: &Args) -> Call {
    Call {
        python: args.asked().python(),
        command: stop::typed(),
    }
}

/// The failure of `refusal`, of the build of `args` before any work of it.
pub(crate) fn refused(args: &Args, refusal: &Refusal) -> Failure {
    let python = args.asked().again();
    failure::refused(refusal, PythonCall::Written(&python), &args.input)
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

/// Prints the plan and what would happen, writes nothing, and returns the exit status
/// (§ 2.1: all of it on standard output; with `--json` the plan document alone, S-2). `refusal`
/// is of its memory or of its disks.
fn dry_run(
    args: &Args,
    input: &Prepared,
    plan: &IngestPlan,
    output: &Path,
    refusal: Option<Failure>,
) -> Result<u8, Failure> {
    if args.common.json {
        let mut document = plan.document(args, input, &plan.build);
        if let Some(refusal) = refusal.as_ref().filter(|_| plan.fits()) {
            document["fits"] = false.into();
            document["refusal"] = refusal.document();
        }
        output::document(&document)?;
    } else {
        let style = crate::render::stdout();
        let mut text = plan.text(args, input, style, true);
        let arrow = style.arrow();
        text.push_str(&format!(
            "\n  {}    reading {arrow} identifiers {arrow} building {arrow} checking\n  {}    {}\n\n{}",
            style.dim("phases"),
            style.dim("result"),
            output.display(),
            crate::plan::dry_run_end(
                refusal.is_none().then_some("the same command without --dry-run"),
                input.compressed(),
            ),
        ));
        output::print(&text)?;
        if let Some(refusal) = &refusal {
            refusal.print_text();
        }
    }
    Ok(refusal.map_or(0, |refusal| refusal.status()))
}

/// Runs `f` on a pool of `threads` threads: the binary decides how many exist.
fn in_pool<T: Send>(
    threads: NonZeroUsize,
    f: impl FnOnce() -> Result<T, WriteError> + Send,
) -> Result<T, WriteError> {
    par::with_threads(threads, f).map_err(BuildError::from)?
}

/// What a run needs once its plan fits and its job is open.
struct Run<'a> {
    args: &'a Args,
    /// The plan the run was first admitted with, and whether it was printed (P-3).
    plan: &'a IngestPlan,
    long: bool,
    /// Where it writes.
    disks: Disks<'a>,
    /// What names its job.
    spec: &'a Spec,
    /// The measure of what the process holds beyond its ledger.
    untracked: untracked::Measure,
    /// What the budgets saw in which the plain copy of a compressed input was written.
    copied: Mutex<Vec<MemoryReport>>,
    output: &'a Path,
    started: Instant,
    started_at: Option<i64>,
    ran_on: RanOn,
    style: Style,
    job: &'a Job,
    lines: Lines,
}

impl Run<'_> {
    /// The whole run, from what the job has kept: the plain copy of a compressed input, then its
    /// graph.
    fn whole(
        &self,
        mut prepared: Prepared,
        mut admitted: Admitted,
        ledger: &Arc<Budget>,
        opening: &Memory,
    ) -> Result<(), Failure> {
        for phase in &self.job.found().kept {
            self.lines
                .kept(phase.name(), &kept_detail(self.job, *phase));
        }
        while prepared.compressed() {
            admitted = self.copy(&mut prepared, admitted, ledger, opening)?;
        }
        self.write(&prepared, admitted)
    }

    /// Writes the plain copy of the compressed input `prepared` in the budget `admitted` on
    /// the guess of its plain text (`Prepared::copied`, with the budget `opening`), then plans
    /// the build again on the sample of the copy and admits it in `ledger` in the place of the
    /// first.
    fn copy(
        &self,
        prepared: &mut Prepared,
        admitted: Admitted,
        ledger: &Arc<Budget>,
        opening: &Memory,
    ) -> Result<Admitted, Failure> {
        if !self.job.kept(BuildPhase::Reading) {
            self.lines.begin(BuildPhase::Reading, None);
        }
        let sample = in_pool(admitted.plan.threads(), || {
            prepared.copied(self.job, &admitted, opening, &self.lines)
        });
        let report = admitted.budget.report();
        let mut copied = self.copied.lock().unwrap_or_else(PoisonError::into_inner);
        copied.push(report);
        drop(admitted);
        let sample = sample.map_err(|e| self.end(e, self.plan.budget()))?;
        let again = self.plan.again(self.args, prepared, sample)?;
        let admitted = (prepared.admit(&again, ledger))
            .map_err(|refused| self.refused(prepared, refused.refusal))?;
        let when = When::Copied(self.spec);
        room(&self.disks, &again.room_on_disk(), when).map_err(|no_room| {
            let e = io::Error::from(no_room);
            self.end(WriteError::Build(e.into()), again.budget())
        })?;
        if self.long {
            let document = self.plan.document(self.args, prepared, &again);
            crate::progress::print(self.style, Event::Needs(&document));
        }
        Ok(admitted)
    }

    /// Ends the job after `refusal`, of its build once it has its plain text.
    fn refused(&self, prepared: &Prepared, refusal: Refusal) -> Failure {
        let (input, python) = (&self.args.input, self.args.asked().again());
        let asked = PythonCall::Written(&python);
        let (refusal, document) = prepared.refused(refusal, asked, input);
        self.failed(failure::refusal(&refusal, &document, input), true)
    }

    /// Ends the job after `e`, in a budget of `budget` bytes: a stop keeps the finished phases
    /// and prints the stop block (§ 5.4).
    fn end(&self, e: WriteError, budget: u64) -> Failure {
        let keep = native::recoverable(&e);
        let failure = match e {
            WriteError::Build(BuildError::Stopped) | WriteError::Withdrawn => {
                let reason = stop::requested().unwrap_or(Reason::Interrupt);
                let (during, fraction) =
                    crate::progress::running(self.lines.now()).unwrap_or(("checking", None));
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
                let limits = (budget, self.plan.machine_memory());
                let scratch = (self.job.dir(), self.job.in_memory());
                failure::build(&self.args.asked(), limits, Some(scratch), e)
            }
            WriteError::Io { path, error } => failure::unwritten("ingest", &path, &error),
        };
        self.failed(failure, keep)
    }

    /// Ends the job after `failure`: its scratch is removed, unless the same command can
    /// use its work once the cause is fixed, as `keep` says (C-8).
    fn failed(&self, failure: Failure, keep: bool) -> Failure {
        match build::kept_line(&self.job.fail(keep), Surface::Command) {
            Some(line) => failure.left(line),
            None => failure,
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
        for copied in &*self.copied.lock().unwrap_or_else(PoisonError::into_inner) {
            report.peak = report.peak.max(copied.peak);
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
        let Admitted { plan, budget, .. } = admitted;
        let memory = Memory::from(Arc::clone(&budget));
        let provenance = Provenance {
            engine: format!("everygraph {}", env!("CARGO_PKG_VERSION")),
            started: self.started_at,
            inputs: vec![prepared.identity.clone()],
            ..Provenance::default()
        };
        let disks = |files: &Room| Ok(room(&self.disks, files, When::Counted)?);
        let checkpoint = planner::Checkpoint::new(&plan, &budget, &self.lines).with_disks(&disks);
        // The build makes a pool for each part of it, on the threads it has there.
        let written = in_pool(NonZeroUsize::MIN, || {
            prepared.write(
                &plan,
                &memory,
                job,
                native::Output::File(output),
                provenance,
                &checkpoint,
                // A signal that came before the graph takes its name stops the run (C-2).
                &|| stop::requested().is_none(),
            )
        });
        let (written, report) = written.map_err(|e| match checkpoint.refusal() {
            Some(refusal) => self.refused(prepared, refusal.clone()),
            None => self.end(e, checkpoint.last().budget()),
        })?;
        let bytes = match written {
            native::Written::File(_, bytes) => bytes,
            native::Written::Memory(b) => b.len() as u64,
        };
        let elapsed = self.started.elapsed().as_secs_f64();
        // The graph is there: what cannot be read of it now is not said.
        let weights = FileSource::open(output).map(Container::open);
        let weights = (weights.ok().and_then(Result::ok))
            .and_then(|file| Total::of(&file, &memory).ok().flatten());
        let layout = prepared.reader.layout();
        let changed = changes(&report, layout, &args.asked(), Surface::Command)(weights.as_ref());
        result_block(output, bytes, &report, changed, elapsed, self.style);
        let last = checkpoint.last();
        let (on, asked) = (last.threads(), last.threads_asked());
        if args.common.json {
            let kept: Vec<&str> = job.found().kept.iter().map(|p| p.name()).collect();
            let mut document = file_document(job.id(), output, bytes, &report, &kept, elapsed);
            document["read"] = prepared.reading.document();
            document["weight"] = weights.as_ref().map(weight_document).into();
            document["written"] = native::written(&job.wrote(), report.edges);
            document["run"] = self.facts(on, &budget);
            output::document(&document).map_err(|failure| failure.written(output))?;
        } else if on < asked {
            let note = message::threads_note(on, asked, last.all_need());
            let _ = writeln!(io::stderr(), "  {}", self.style.dim(&note));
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
            "kept": build::kept(left),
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
fn result_block(
    output: &Path,
    bytes: u64,
    report: &Report,
    (dropped, notes): (Vec<String>, Vec<String>),
    seconds: f64,
    style: Style,
) {
    let made = MadeReport {
        name: progress::file_name(output),
        facts: vec![
            size(bytes),
            counted(report.nodes, "node", "nodes"),
            counted(report.edges, "edge", "edges"),
        ],
        seconds,
        dropped,
        notes,
        merged: report.merged,
        file: Some(output.display().to_string()),
        ..MadeReport::default()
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

    /// Where the system reports no memory figure and no budget is given, an ingest takes what
    /// it is found to need: it completes on an input whose per-node state is above what its
    /// sample shows. Its first lines repeat one edge, the rest name a new node each.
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
