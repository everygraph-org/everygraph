// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph map GRAPH` (`docs/api-sketch.md` § 5.1): the map of a graph, in the four phases of
//! `everygraph_host::phases`. What it says is in `design/preview/map.md`, M8 to M11.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use everygraph_community::hierarchy;
use everygraph_core::par;
use everygraph_engine::planner::{self, Machine, Origin, Plan};
use everygraph_host::message::AtCounts;
use everygraph_host::phases::{
    self, Asked, Ended, Follow, Found, Halted, Phase, Planned, Texts, Why, map_of,
};
use everygraph_host::render::{Event, MadeReport, Surface, render};
use everygraph_host::text::size;
use everygraph_host::{FileError, budget, message};
use everygraph_ingest::native;
use serde_json::{Value, json};

use crate::args::{Given, Progress, Threads, memory};
use crate::failure::{self, Failure};
use crate::machine::{Limits, within};
use crate::progress::{self, Lines, SharedNow};
use crate::render::{Style, WIDTH};
use crate::{graph, output, run, stop};

const HELP: &str = "\
Build the map of a graph beside it, to open in a browser.

Usage
  everygraph map GRAPH [OPTIONS]

GRAPH is a graph file; transfers.eg gets transfers.egmap. Its nodes are grouped
by communities, and each group has its place. The map has every identifier of
the graph.

What each phase makes is kept in the graph's file: after a stop the same
command goes on from there. A map of the graph as it is now is not built again.

Options
  --name TEXT           the name of the map (default: that of the graph's file)
  --description TEXT    one line on what it shows
  --credit TEXT         where the data is from (default: the name of the file
                        that was read)
  --no-weight           group by the links alone, whatever the weight column
  --recompute           run each phase again, also one that is kept
  --memory SIZE         the memory budget, for example 8GB
  --threads N           the most threads to use
  --dry-run             print the plan, then stop
  --json                print the result as JSON, with nothing around it
  --overwrite           replace a file that is in the way and is no map
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

Short forms: -m for --memory, -t for --threads.
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "GRAPH")]
    graph: PathBuf,
    #[arg(long, value_name = "TEXT")]
    name: Option<String>,
    #[arg(long, value_name = "TEXT")]
    description: Option<String>,
    #[arg(long, value_name = "TEXT")]
    credit: Option<String>,
    #[arg(long)]
    no_weight: bool,
    #[arg(long)]
    recompute: bool,
    #[arg(long)]
    dry_run: bool,
    /// The memory budget: `--memory`, else `EVERYGRAPH_MEMORY`.
    #[arg(long, short = 'm', value_name = "SIZE", value_parser = memory)]
    pub(crate) memory: Option<Given>,
    #[command(flatten)]
    on: Threads,
    #[arg(long)]
    json: bool,
    #[arg(long)]
    overwrite: bool,
    #[arg(long, value_enum, default_value_t)]
    progress: Progress,
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    let machine = everygraph_host::machine(Some(&args.graph));
    execute(args, &machine).unwrap_or_else(|failure| failure.on_existing_file().report(args.json))
}

fn execute(args: &Args, machine: &Machine) -> Result<u8, Failure> {
    let started = Instant::now();
    let texts = [
        ("--name", &args.name),
        ("--description", &args.description),
        ("--credit", &args.credit),
    ];
    for (option, text) in texts {
        if text
            .as_ref()
            .is_some_and(|text| text.contains(['\n', '\r']))
        {
            return Err(Failure::of_class(message::more_than_a_line(option)));
        }
    }
    let out = map_of(&args.graph);
    failure::over_input(&args.graph, &out)?;
    if !args.overwrite && phases::is_in_the_way(&out) {
        let path = out.display().to_string();
        return Err(Failure::of_class(message::no_map_there(&path, &call())));
    }
    if !args.dry_run {
        failure::can_create(&out)?;
    }
    let cores = args.on.threads.unwrap_or(machine.cores).get();
    let given = within(args.memory.as_ref(), machine.memory.as_ref(), cores)?;
    let bytes = budget::given_or_default(given, machine.memory.as_ref(), cores);
    let bytes = bytes.unwrap_or(budget::NO_LIMIT);
    let limits = (bytes, machine.memory.map(|memory| memory.total()));
    let root = planner::process_ledger(bytes, everygraph_io::PAGES)
        .map_err(|e| graph::past_opening(limits, e))?;
    let asked = Asked {
        graph: &args.graph,
        out: &out,
        no_weight: args.no_weight,
        again: args.recompute,
        memory: args.memory.as_ref().map(|given| (bytes, given.origin)),
        threads: args.on.threads.map(|threads| (threads, Origin::Argument)),
        texts: Texts {
            name: args.name.as_deref(),
            description: args.description.as_deref(),
            credit: args.credit.as_deref(),
        },
    };
    let shown = Shown::new(args, &out);
    let watch = shown.watch()?;
    let ended = phases::make(&asked, (&root, machine), &shown);
    // A signal that comes once the map is whole changes nothing.
    drop(watch);
    let planned = shown
        .planned
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    let graph = args.graph.display().to_string();
    let made = match ended.map_err(|halted| failed(halted, &args.graph, limits))? {
        Ended::Planned => {
            let document = planned.expect("a map that ends with its plan has one");
            dry_run(&document, &out, args.json)?;
            return Ok(0);
        }
        Ended::Current(made) => {
            let style = crate::render::stderr();
            let map = out.display().to_string();
            let notice = message::map_is_current(&map, &graph, Surface::Command, style);
            let _ = write!(io::stderr(), "{notice}");
            made
        }
        Ended::Made(made) => {
            let report = MadeReport {
                facts: vec![size(made.bytes)],
                seconds: started.elapsed().as_secs_f64(),
                notes: made.notes(),
                map_of: Some(graph),
                ..MadeReport::default()
            };
            let _ = writeln!(io::stderr());
            progress::made(&out, report);
            made
        }
    };
    if args.json {
        let path = out.display().to_string();
        let seconds = started.elapsed().as_secs_f64();
        let document = made.document(&path, &job(&args.graph), seconds);
        output::document(&document).map_err(|failure| failure.written(&out))?;
    }
    Ok(0)
}

/// Prints the plan `document` of the map at `out`, as the result.
fn dry_run(document: &Value, out: &Path, json: bool) -> Result<(), Failure> {
    if json {
        return output::document(document);
    }
    let style = crate::render::stdout();
    let long = !document["machine"].is_null();
    let plan = render(
        &[Event::Plan { document, long }],
        Surface::Command,
        style,
        WIDTH,
    );
    let map = &document["map"];
    let names = |key: &str, between: &str| {
        let names = map[key].as_array().into_iter().flatten();
        names
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(between)
    };
    let mut phases = names("to_run", &format!(" {} ", style.arrow()));
    let kept = names("kept", ", ");
    if !kept.is_empty() {
        phases = format!("{phases}{}{kept} kept", style.dot());
    }
    let mut result = progress::file_name(out);
    // The last is the map itself.
    if let (Some((keeps, _)), Some(true)) = (
        names("to_run", ", ").rsplit_once(", "),
        map["can_keep"].as_bool(),
    ) {
        let graph = document["graph"]["path"].as_str().unwrap_or_default();
        let graph = progress::file_name(Path::new(graph));
        result = format!("{result}; {keeps} kept in {graph}");
    }
    let end = crate::plan::dry_run_end(Some("the same command without --dry-run"), false);
    output::print(&format!(
        "{plan}\n  {}    {phases}\n  {}    {result}\n\n{end}",
        style.dim("phases"),
        style.dim("result"),
    ))
}

/// The call in Python.
fn call() -> message::Call {
    message::Call("g.map()".to_owned())
}

/// The name of this job on `graph`.
fn job(graph: &Path) -> String {
    let graph = native::canonical(graph).display().to_string();
    native::job_id(&["map", &graph, &stop::typed()])
}

/// Why the map of the graph file at `path` was not made within `limits`.
fn failed(halted: Halted, path: &Path, limits: Limits) -> Failure {
    let graph = path.display().to_string();
    let left = message::map_kept(&halted, &graph, Surface::Command);
    let failure = match message::map_halted(&halted, &graph, limits.1, &call()) {
        Some(message) => Failure::of_class(message),
        None => match halted.why {
            Why::Unmapped(e) => graph::unmapped(path, e),
            Why::Unopened(FileError::Open(e)) => graph::open_error(path, e, limits),
            Why::Unopened(FileError::Io(e)) => failure::io("read", path, &e),
            Why::Unnamed(e) => graph::unread(path, limits, e),
            Why::Run(e) => {
                let call = hierarchy::KEPT
                    .call([])
                    .expect("each parameter has a default");
                run::kernel_failure(e, &call, path, limits)
            }
            Why::File(file, e) => failure::io("write", &file, &e),
            Why::Broken(e) => failure::corrupt(path, &e),
            Why::Map(e) => failure::internal(&format!("Cannot write the map: {e}.")),
            Why::Threads(e) => failure::threads(&e),
            // Those of `map_halted`, and a stop, which ends the process.
            why => failure::internal(&format!("The map ended: {why:?}.")),
        },
    };
    match left {
        Some(left) => failure.left(left).key("changed", true),
        None => failure,
    }
}

/// Where a map is, for who stops it (§ 5.4).
#[derive(Debug, Default)]
struct At {
    phase: Option<Phase>,
    /// What the graph's file has, and whether what ends is put there.
    kept: Vec<Phase>,
    keeps: bool,
    /// The file of the phase is being written: a stop waits for it.
    writes: bool,
    now: Option<SharedNow>,
}

/// What the command shows of the map that it makes.
struct Shown<'a> {
    args: &'a Args,
    out: &'a Path,
    style: Style,
    lines: Lines,
    at: Arc<Mutex<At>>,
    read: Arc<par::Watch>,
    counts: Mutex<Option<AtCounts>>,
    /// The plan document of a dry run.
    planned: Mutex<Option<Value>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'a> Shown<'a> {
    fn new(args: &'a Args, out: &'a Path) -> Self {
        let style = crate::render::stderr();
        let lines = Lines::new(style.progress(args.progress == Progress::Plain), true);
        let at = At {
            now: Some(Arc::clone(lines.now())),
            ..At::default()
        };
        Self {
            args,
            out,
            style,
            lines,
            at: Arc::new(Mutex::new(at)),
            read: Arc::default(),
            counts: Mutex::default(),
            planned: Mutex::default(),
        }
    }

    /// Watches for a signal while the map is made: it ends the process with the stop block, once
    /// what a phase made is whole in its file.
    fn watch(&self) -> Result<stop::Watch, Failure> {
        let at = Arc::clone(&self.at);
        let (graph, out) = (self.args.graph.clone(), self.out.to_path_buf());
        let json = self.args.json;
        let watch = stop::Watch::start(move |reason| {
            let at = lock(&at);
            if at.writes {
                return stop::Act::Wait;
            }
            stopped(&at, reason, (&graph, &out), json);
            stop::Act::End
        });
        watch.map_err(|e| failure::internal(&format!("Cannot handle signals: {e}.")))
    }
}

/// Prints the stop block of a map that is `at` a phase, stopped for `reason`, and with `json` the
/// stop document.
fn stopped(at: &At, reason: stop::Reason, (graph, out): (&Path, &Path), json: bool) {
    let running = at.now.as_ref().and_then(progress::running);
    let phase = at.phase.map_or("opening", Phase::name);
    let (during, fraction) = running.unwrap_or((phase, None));
    // The files that the map was written in are of no use to the next one.
    let left: Vec<_> = (phases::unfinished(out).into_iter())
        .filter(|file| file.exists() && fs::remove_file(file).is_err())
        .map(|file| everygraph_host::build::shown(&file))
        .collect();
    let kept: Vec<_> = at.kept.iter().map(|phase| phase.name()).collect();
    let [name, map] = [graph, out].map(progress::file_name);
    let whole = if out.exists() {
        format!("{map} is unchanged")
    } else {
        format!("no {map} yet")
    };
    let words = match &kept[..] {
        [] => format!("nothing: {name} is unchanged; {whole}"),
        kept => format!("{} kept in {name}; {whole}", kept.join(", ")),
    };
    let command = stop::typed();
    let written = (!kept.is_empty()).then(|| everygraph_host::build::shown(graph));
    let stopped = json!({
        "reason": reason.name(),
        "during": during,
        "fraction": fraction,
        "kept": kept,
        "dropped": [during],
        "scratch": null,
        "partial": left.first(),
        "written": written.iter().collect::<Vec<_>>(),
        "resume": {"python": call().0, "command": command},
        "discard": left,
    });
    let job = job(graph);
    stop::report(
        &stopped,
        &words,
        ("map", &job),
        json,
        crate::render::stderr(),
    );
}

impl Follow for Shown<'_> {
    fn planned(&self, planned: &Planned<'_>) -> bool {
        let document = planned.document();
        if self.args.dry_run {
            *lock(&self.planned) = Some(document);
            return false;
        }
        for warning in message::of_plan(&document) {
            failure::warning(&warning);
        }
        let long = planned.plan.is_some();
        let document = &document;
        progress::print(self.style, Event::Plan { document, long });
        let _ = writeln!(io::stderr());
        let mut at = lock(&self.at);
        (at.kept, at.keeps) = (planned.keeps.to_vec(), planned.can_keep);
        drop(at);
        *lock(&self.counts) = planned.plan.map(AtCounts::of);
        true
    }

    fn begins(&self, phase: Phase) {
        let mut at = lock(&self.at);
        (at.phase, at.writes) = (Some(phase), false);
        drop(at);
        self.lines.start(progress::Phase::alone(phase.name()));
    }

    fn reads(&self, _: &planner::Phase, pass: u64) {
        let phase = lock(&self.at).phase.map_or("", Phase::name);
        self.lines
            .start(progress::Phase::read(phase, None, pass, &self.read));
    }

    fn counted(&self, was: &Plan, now: &Plan) {
        if let Some(counts) = &*lock(&self.counts) {
            for warning in counts.say(was, now) {
                failure::warning(&warning);
            }
        }
    }

    fn writes(&self) {
        lock(&self.at).writes = true;
    }

    fn ends(&self, found: Found, kept: bool) {
        let phase = found.phase();
        let detail = found.detail(
            self.style
                .progress(self.args.progress == Progress::Plain)
                .dot(),
        );
        if kept {
            self.lines.kept(phase.name(), &detail);
            return;
        }
        self.lines.done(phase.name(), &detail);
        let mut at = lock(&self.at);
        if at.keeps {
            at.kept.push(phase);
        }
    }

    fn unkept(&self) {
        failure::warning(&message::phases_unkept(
            &self.args.graph.display().to_string(),
        ));
    }

    fn watch(&self) -> &Arc<par::Watch> {
        &self.read
    }
}
