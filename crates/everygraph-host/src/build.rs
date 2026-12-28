// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build of a text edge list into a graph, as both surfaces drive it
//! (`docs/api-sketch.md` § 3.1, § 5): [`prepare`] opens the input and reads what its
//! first lines say, [`plan`] plans the build with the input's [`Prepared::options`] on its
//! [`Prepared::sample`], [`Prepared::admit`] takes the plan's budget from a ledger, and
//! [`Prepared::spec`] names the job that `native::Job::open` opens. A compressed input is
//! planned on a guess; its plain copy is written and sampled in the budget admitted on that
//! ([`Prepared::copied`]), then the build is planned and admitted again, for as long as it is
//! [`Prepared::compressed`]. The input is opened and sampled in a budget of
//! [`opening`] bytes. Each surface calls these steps in its own order: that order is its
//! memory promise (ADR 0031, "The guarantee of memory").

use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Claim, FileBytes, Memory, MemoryAccountant, PROCESS_RESERVE};
use everygraph_engine::planner::{
    self, BuildInput, BuildPlan, Machine, Refusal, RefusedAt, Request,
};
use everygraph_format::container::Input;
use everygraph_ingest::build::{
    self, BuildOptions, DirectedFrom, Duplicates, GraphOptions, Progress, Sample, SelfLoops,
};
use everygraph_ingest::ids::KeyKind;
use everygraph_ingest::native::{
    self, Copied, Held, Job, Leftover, ReadBack, Restart, ResumePoint, Spec, WriteError,
};
use everygraph_ingest::parquet;
use everygraph_ingest::text::{
    IdType, Layout, OnInvalid, TextError, TextOptions, TextReader, TimeUnit,
};
use serde_json::Value;

use crate::message::{self, PlainCopy, PythonCall};
use crate::render::Surface;
use crate::text::{command, option, python_string};

/// A compressed edge list holds about this many times its size in text, in lines of
/// about this many bytes: placeholders until a compressed input is sampled before it is
/// decompressed.
pub const MODEL_COMPRESSION_RATIO: u64 = 4;
const MODEL_LINE_BYTES: u64 = 15;

/// What an input is opened and sampled in at the least: a header and a row of the longest
/// lines, a block of the text and an identifier for each two bytes of it.
const OPENING_LEAST: u64 = 32 << 20;

/// The budget in which the input of a call of `budget` bytes is opened and sampled, before
/// its plan: all it has beside the process's part of the reserve. A smaller one does not
/// hold what its plan needs: the input is then sampled in what any text takes, for a
/// refusal that names the least it needs, which counts the sample.
#[must_use]
pub fn opening(budget: u64) -> u64 {
    budget.saturating_sub(PROCESS_RESERVE).max(OPENING_LEAST)
}

/// What a read of a file of edges is asked, as both surfaces take it.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// The file.
    pub path: PathBuf,
    /// Where the graph goes, when that was said.
    pub out: Option<PathBuf>,
    /// How its text is read.
    pub text: TextOptions,
    /// Whether the edges have a direction, when that was said.
    pub directed: Option<bool>,
    /// What happens to an edge from a node to itself.
    pub self_loops: SelfLoops,
    /// What happens to repeated edges.
    pub duplicates: Duplicates,
    /// How it runs, which does not name the job: the calls that its errors propose say it
    /// again.
    pub run: AskedRun,
}

/// How a read is asked to run, each `None` or `false` when that was not said.
#[derive(Clone, Debug, Default)]
pub struct AskedRun {
    /// The most threads.
    pub threads: Option<NonZeroUsize>,
    /// The memory budget, as Python takes it: `"8GB"` with its quotes, or a number.
    pub memory: Option<String>,
    /// Where the scratch goes.
    pub temp_dir: Option<PathBuf>,
    /// Whether a file in the way of the graph is replaced.
    pub overwrite: bool,
}

impl Asked {
    /// The options that are not the default, each as Python takes it and as the command does.
    fn options(&self) -> Vec<(String, String)> {
        let text = &self.text;
        let mut options = Vec::new();
        for (name, column) in [
            ("source", &text.source),
            ("target", &text.target),
            ("weight", &text.weight),
            ("time", &text.time),
        ] {
            options.extend(column.as_ref().map(|column| column_option(name, column)));
        }
        let mut say = |asked: bool, python: String, command: &str| {
            if asked {
                options.push((python, command.to_owned()));
            }
        };
        if let Some((python, command)) = text.time_unit.map(unit_option) {
            say(true, python, &command);
        }
        say(
            self.directed == Some(true),
            "directed=True".into(),
            "--directed",
        );
        say(
            self.directed == Some(false),
            "directed=False".into(),
            "--undirected",
        );
        let keep = self.self_loops == SelfLoops::Keep;
        say(keep, "self_loops=\"keep\"".into(), "--self-loops keep");
        let duplicates = match self.duplicates {
            Duplicates::Events => None,
            Duplicates::Collapse => Some("collapse"),
            Duplicates::Sum => Some("sum"),
        };
        if let Some(name) = duplicates {
            let (python, command) = (
                format!("duplicates=\"{name}\""),
                format!("--duplicates {name}"),
            );
            say(true, python, &command);
        }
        let ids = text.ids.name();
        let (python, command) = (format!("ids=\"{ids}\""), format!("--ids {ids}"));
        say(text.ids != IdType::Auto, python, &command);
        say(!text.comments, "comments=False".into(), "--no-comments");
        let skip = text.on_invalid == OnInvalid::Skip;
        say(skip, "skip_invalid=True".into(), "--skip-invalid");
        if let Some(out) = &self.out {
            let out = out.display().to_string();
            let command = option("out", &out);
            say(true, format!("out={}", python_string(&out)), &command);
        }
        options
    }

    /// The call in Python that makes the same job.
    #[must_use]
    pub fn python(&self) -> String {
        let mut words = vec![python_string(&self.path.display().to_string())];
        words.extend(self.options().into_iter().map(|(python, _)| python));
        format!("eg.read({})", words.join(", "))
    }

    /// The call in Python that was made, how it runs included, as a way forward writes it
    /// again.
    #[must_use]
    pub fn again(&self) -> String {
        let AskedRun {
            threads,
            memory,
            temp_dir,
            overwrite,
        } = &self.run;
        let temp_dir = temp_dir.as_ref().map(|dir| dir.display().to_string());
        let run = [
            threads.map(|n| format!("threads={n}")),
            memory.as_ref().map(|memory| format!("memory={memory}")),
            temp_dir.map(|dir| format!("temp_dir={}", python_string(&dir))),
            overwrite.then(|| "overwrite=True".to_owned()),
        ];
        (run.into_iter().flatten()).fold(self.python(), |call, kw| message::Call(call).with(&kw))
    }

    /// The command that makes the same job.
    #[must_use]
    pub fn command(&self) -> String {
        let options = self.options();
        let options: Vec<&str> = options.iter().map(|(_, command)| &**command).collect();
        command("ingest", &self.path.display().to_string(), &options)
    }
}

/// The option that asks for times in `unit`, as Python takes it and as the command does.
pub(crate) fn unit_option(unit: TimeUnit) -> (String, String) {
    let unit = unit.name();
    (
        format!("time_unit=\"{unit}\""),
        format!("--time-unit {unit}"),
    )
}

/// How the text that is `asked` for, which a call of `budget` bytes opened before, is read, by
/// its first lines; `None` when they refuse it. What that holds is given back before it
/// returns.
pub(crate) fn settled(asked: &Asked, budget: u64) -> Option<Layout> {
    let memory = Memory::from(Arc::new(Budget::new(opening(budget))));
    let (source, _) = native::open_input(&asked.path).ok()?;
    let reader = TextReader::open_again(ReadBack::Stream(source), &asked.text, &memory).ok()?;
    Some(reader.layout().clone())
}

/// The option that asks for the column `column`, a name or a position, as `name`: as Python
/// takes it, and as the command does.
pub(crate) fn column_option(name: &str, column: &str) -> (String, String) {
    // `03` is no number in Python.
    let number = column
        .parse::<usize>()
        .is_ok_and(|n| n.to_string() == column);
    let python = match number {
        true => column.to_owned(),
        false => python_string(column),
    };
    (format!("{name}={python}"), option(name, column))
}

/// The input of a build, opened, and what follows from its first lines.
#[derive(Debug)]
pub struct Prepared {
    /// The input as an edge list; of a compressed one, its text is read from its plain copy
    /// once the job holds it ([`copied`](Self::copied)).
    pub reader: TextReader<ReadBack>,
    /// The input's canonical path, which names the job.
    path: String,
    /// The input's identity (R-6), taken once, when it was opened.
    pub identity: Input,
    /// The graph the build makes.
    pub graph: GraphOptions,
    /// Where `graph.directed` came from.
    pub from: DirectedFrom,
    /// The parameters its build records (`build::parameters`): the cache's key, with the
    /// input's identity.
    pub parameters: BTreeMap<String, String>,
}

/// Why the input of a build could not be prepared.
#[derive(Debug)]
pub enum PrepareError {
    /// The input cannot be opened or read.
    Open(io::Error),
    /// Its first lines are not an edge list that `text` can read.
    Text(TextError),
    /// It is a Parquet file (`everygraph_ingest::parquet::is_parquet`), which the build
    /// does not read yet.
    Parquet,
}

/// Opens the input that is `asked` for and reads its first lines: their layout and, unless
/// that was said, whether the graph is directed (`build::infer_direction`). What it holds is
/// reserved in `memory`, a budget of [`opening`] bytes.
///
/// # Errors
///
/// [`PrepareError::Open`] for an input that cannot be opened or read;
/// [`PrepareError::Parquet`] for a Parquet file; [`PrepareError::Text`] for one whose
/// first lines cannot be read.
pub fn prepare(asked: &Asked, memory: &Memory) -> Result<Prepared, PrepareError> {
    let (source, identity) = crate::no_file(&asked.path)
        .and_then(|()| native::open_input(&asked.path))
        .map_err(PrepareError::Open)?;
    if parquet::is_parquet(&asked.path, &source) {
        return Err(PrepareError::Parquet);
    }
    let source = ReadBack::Stream(source);
    let reader =
        TextReader::open_within(source, &asked.text, memory).map_err(PrepareError::Text)?;
    let (directed, from) = build::infer_direction(reader.layout(), asked.directed);
    let graph = GraphOptions {
        directed,
        self_loops: asked.self_loops,
        duplicates: asked.duplicates,
    };
    let parameters = build::parameters(&graph, reader.layout());
    Ok(Prepared {
        reader,
        path: native::canonical(&asked.path).display().to_string(),
        identity,
        graph,
        from,
        parameters,
    })
}

impl Prepared {
    /// Whether the input is compressed and its plain copy is not written yet.
    #[must_use]
    pub fn compressed(&self) -> bool {
        self.reader.compressed()
    }

    /// The bytes of the input's plain text, as they are guessed for a compressed one.
    #[must_use]
    pub fn plain_bytes(&self) -> u64 {
        match self.compressed() {
            true => (self.identity.bytes).saturating_mul(MODEL_COMPRESSION_RATIO),
            false => self.reader.text_len(),
        }
    }

    /// The options of its build on `threads` threads: the graph, and the kind of the
    /// identifiers its user gave.
    #[must_use]
    pub fn options(&self, threads: NonZeroUsize) -> BuildOptions {
        let mut options = BuildOptions::new(self.graph, threads);
        if self.parameters["ids"] == "string" {
            options.ids = options.ids.with_kind(KeyKind::Bytes);
        }
        options
    }

    /// What the start of the input says about its rows: the build's sample, taken within
    /// `memory`, and whether its count of rows is exact (`docs/ux-contract.md` N-1). A
    /// compressed input, which has no blocks to sample, gets the model's guess.
    ///
    /// # Errors
    ///
    /// The start of the input cannot be read, or `memory` does not hold the sample.
    pub fn sample(&self, memory: &Memory) -> Result<(Sample, bool), TextError> {
        Ok(
            if let Some(sample) = Sample::within(&self.reader, memory)? {
                let exact = sample.blocks <= 1;
                (sample, exact)
            } else {
                let block = u64::try_from(self.reader.block_bytes()).unwrap_or(u64::MAX);
                let (rows, blocks) = (
                    self.plain_bytes() / MODEL_LINE_BYTES,
                    self.plain_bytes().div_ceil(block),
                );
                (Sample::new(&self.reader, rows, blocks), false)
            },
        )
    }

    /// Takes the budget of `plan` from `ledger` in one reservation (ADR 0031, "The guarantee of
    /// memory"; `BuildPlan::admit`), which it gives back when it is dropped. What the reader
    /// held is given back first: the build reserves that in its own budget, and so does the
    /// reader until a compressed input has its plain copy.
    ///
    /// # Errors
    ///
    /// [`NotAdmitted`] when the ledger cannot give the least the plan needs.
    ///
    /// # Panics
    ///
    /// Never: a plan that is not admitted carries its refusal, and one that is counts what
    /// the reader holds.
    pub fn admit(
        &mut self,
        plan: &BuildPlan,
        ledger: &Arc<Budget>,
    ) -> Result<Admitted, Box<NotAdmitted>> {
        self.reader.release();
        let held = ledger.used();
        let (plan, budget) = plan.admit(ledger).map_err(|plan| {
            let refusal = plan
                .refusal()
                .expect("a plan that was not admitted")
                .clone();
            Box::new(NotAdmitted {
                plan,
                refusal,
                held,
            })
        })?;
        if self.compressed() {
            (self.reader.hold_in(&Memory::from(Arc::clone(&budget))))
                .expect("a budget that holds what its plan counts");
        }
        Ok(Admitted { plan, budget, held })
    }

    /// Makes the plain copy of the compressed input in `job`, or finds the one it kept, in
    /// the budget `admitted` on the guess of its text; reads the text from it from here on;
    /// and samples it for the plan of its build. A copy in scratch that is held in memory is
    /// a holder of that budget, beside the sample (`docs/ux-contract.md` P-18), and of every
    /// stage of the plan made on the sample.
    ///
    /// Where the budget does not hold the two, no plan on that sample fits but one on fewer
    /// threads. The copy that was written for nothing is then given back, and the sample is
    /// the same, taken in the budget `opening` from the parts of the text it reads: the plan
    /// names the budget that works. The input stays [`compressed`](Self::compressed): a
    /// caller whose plan is admitted copies it again, in the room of that plan.
    ///
    /// # Errors
    ///
    /// As `Job::plain_copy`, and when the sample cannot be read, or `opening` does not hold
    /// it.
    pub fn copied(
        &mut self,
        job: &Job,
        admitted: &Admitted,
        opening: &Memory,
        progress: &dyn Progress,
    ) -> Result<Sample, WriteError> {
        let Admitted { plan, budget, .. } = admitted;
        let memory = Memory::from(Arc::clone(budget));
        // No thread of the build works yet: what the claim's reserve has for them is the
        // copy's, but for the one that writes it, and then the sample's.
        let reserve_only = |threads| {
            let reserve = everygraph_core::reserve(threads, FileBytes::NONE, 0);
            budget.trim_claim(Claim {
                ledger: u64::MAX,
                reserve: reserve - PROCESS_RESERVE,
            });
            budget.raise_to(plan.budget().saturating_sub(reserve));
        };
        reserve_only(1);
        let too_large = match job.plain_copy(&self.reader, &memory, progress)? {
            Copied::TooLarge(bytes) => Some(bytes),
            Copied::Whole(copy) => {
                self.reader.read_copy(copy);
                reserve_only(0);
                match self.sample(&memory) {
                    Err(TextError::Budget(_)) => {}
                    taken => return Ok(taken?.0),
                }
                let bytes = self.reader.text_len();
                self.reader.release();
                job.give_up_copy()?.then_some(bytes)
            }
        };
        budget.trim_claim(Claim::from(0));
        if let Some(bytes) = too_large {
            let parts = native::sampled_copy(&self.reader, bytes, opening, progress)?;
            self.reader.read_copy(parts);
        }
        Ok(self.sample(opening)?.0)
    }

    /// The refusal of the build of `input` in `job`, which has its plain text, for a call
    /// asked as `asked`: at a checkpoint (`docs/ux-contract.md` P-22). Its document says what
    /// the copy of a compressed input showed when that is more than was `guessed`; and where
    /// the scratch is held in memory, a disk is the first way forward (P-18).
    #[must_use]
    pub fn refused(
        &self,
        job: &Job,
        refusal: Refusal,
        asked: PythonCall<'_>,
        input: &Path,
        guessed: Option<u64>,
    ) -> (Refusal, Value) {
        let refusal = Refusal {
            when: RefusedAt::Checkpoint,
            ..refusal
        };
        let bytes = self.reader.text_len();
        let input = input.display().to_string();
        let copy = guessed.filter(|&guess| bytes > guess);
        let copy = copy.map(|guessed| PlainCopy {
            input: &input,
            bytes,
            guessed,
        });
        let document = message::refused_read(&refusal, asked, copy, job.in_memory());
        (refusal, document)
    }

    /// What the file at `out` holds for this build (`native::held`).
    #[must_use]
    pub fn held(&self, out: &Path) -> Held {
        native::held(out, &self.identity, &self.parameters)
    }

    /// The job of this build into `output`, a canonical path or `memory`: what names it
    /// (`Spec::fingerprint`). The caller adds the call, the budget and the threads.
    #[must_use]
    pub fn spec(&self, output: String) -> Spec {
        Spec {
            operation: "ingest",
            input: Input {
                name: self.path.clone(),
                ..self.identity.clone()
            },
            output,
            parameters: self.parameters.clone(),
            ..Spec::default()
        }
    }
}

/// The identifier of the job `spec` (`docs/ux-contract.md` R-4, G-19): the first 16
/// hexadecimal digits of its fingerprint.
#[must_use]
pub fn job_id(spec: &Spec) -> String {
    spec.job_id()
}

/// The directory a file goes in: its parent, or the working directory.
#[must_use]
pub fn directory(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// The directory a build into the file `output` keeps its scratch in: `temp_dir`, else
/// the [`directory`] of `output`.
#[must_use]
pub fn scratch_root(temp_dir: Option<&Path>, output: &Path) -> PathBuf {
    temp_dir.unwrap_or_else(|| directory(output)).to_path_buf()
}

/// `sample`, of a build whose scratch root is `root`: on a file system held in memory, its
/// scratch counts against the budget (`docs/ux-contract.md` P-18).
#[must_use]
pub fn with_scratch(sample: Sample, root: &Path) -> Sample {
    if everygraph_io::memory_backed(root) {
        sample.scratch_in_memory()
    } else {
        sample
    }
}

/// The error document of `refusal`, of a build asked as `asked` before any work of it: where
/// its scratch root `root` is held in memory, a disk is the first way forward
/// (`docs/ux-contract.md` P-18).
#[must_use]
pub fn refused(refusal: &Refusal, asked: PythonCall<'_>, root: &Path) -> Value {
    message::refused_read(refusal, asked, None, everygraph_io::memory_backed(root))
}

/// The plan of the build with `options` of the plain text sampled as `sample`, on
/// `machine`, as `request` asks (`planner::build`).
///
/// # Errors
///
/// As `planner::build`: a budget asked for above the machine's memory (P-16).
pub fn plan(
    sample: Sample,
    options: BuildOptions,
    machine: &Machine,
    request: &Request,
) -> Result<BuildPlan, Box<Refusal>> {
    planner::build(&BuildInput { sample, options }, machine, request)
}

/// A build admitted ([`Prepared::admit`]).
#[derive(Debug)]
pub struct Admitted {
    /// The plan, as it was admitted.
    pub plan: BuildPlan,
    /// Its budget, which gives the ledger back what it took when it is dropped.
    pub budget: Arc<Budget>,
    /// What the ledger held before, of others and of the process.
    pub held: u64,
}

/// A plan that its ledger did not admit, and its refusal.
#[derive(Debug)]
pub struct NotAdmitted {
    /// The plan, as the ledger left it.
    pub plan: Box<BuildPlan>,
    /// Why it was not admitted.
    pub refusal: Refusal,
    /// What the ledger held, of others and of the process.
    pub held: u64,
}

/// What a stopped or refused build left that the same call goes on from, in the words of
/// its last line and of its stop block: the plain copy of a compressed input, then the
/// phases.
#[must_use]
pub fn kept(left: &Leftover) -> Vec<&'static str> {
    let copy = left.copy.then_some("the plain copy");
    let phases = left.kept.iter().map(|phase| phase.name());
    copy.into_iter().chain(phases).collect()
}

/// The last line of a refusal that `left` work for the same call on `surface`
/// (`docs/ux-contract.md` C-8); `None` where nothing is kept.
#[must_use]
pub fn kept_line(left: &Leftover, surface: Surface) -> Option<String> {
    let again = match surface {
        Surface::Command => "run the same command again",
        Surface::Python => "make the same call again",
    };
    let dir = left.scratch.as_deref().map(shown)?;
    let kept = kept(left).join(", ");
    Some(format!(
        "Kept {kept} in {dir}: once there is room, {again}."
    ))
}

/// `path` relative to the working directory when it is inside it, absolute otherwise
/// (`docs/ux-contract.md` § 5.4, `discard:`).
#[must_use]
pub fn shown(path: &Path) -> String {
    let path = native::canonical(path);
    std::env::current_dir()
        .ok()
        .map(|cwd| native::canonical(&cwd))
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The summary `summary` of a build's input (a headline, then its lines) as a build that
/// finds kept work prints it (`docs/ux-contract.md` § 5.4, "On continuing"): the headline
/// and the line that says it continues, in place of the rest; or for each piece of kept
/// work it cannot use, the line that says why it starts again, before the rest. A new job
/// prints the summary as it is. The lines are wrapped to `width`.
#[must_use]
pub fn resumed(summary: &str, found: &ResumePoint, width: usize) -> String {
    let (headline, rest) = summary.split_once('\n').unwrap_or((summary, ""));
    let ago = crate::text::age(found.stopped.map_or(0, seconds_since));
    let wrapped = |line: &str| crate::text::wrap("  ", 2, line, width);
    if !found.restarts.is_empty() {
        let lines: Vec<String> = found
            .restarts
            .iter()
            .map(|restart| wrapped(&restart_line(*restart, &ago)))
            .collect();
        return format!("{headline}\n{}\n{rest}", lines.join("\n"));
    }
    if found.kept.is_empty() {
        return summary.to_owned();
    }
    let line = format!("Continuing the run stopped {ago}: the file has not changed since.");
    format!("{headline}\n{}\n", wrapped(&line))
}

/// The seconds since `ns`, nanoseconds since 1970-01-01 UTC; 0 where the clock does
/// not say.
#[must_use]
pub fn seconds_since(ns: i64) -> u64 {
    let now = everygraph_io::now_ns().unwrap_or(ns);
    u64::try_from(now.saturating_sub(ns) / 1_000_000_000).unwrap_or(0)
}

/// The line of § 5.4 that says why kept work is not used.
fn restart_line(restart: Restart, ago: &str) -> String {
    match restart {
        Restart::InputChanged => {
            format!("The file has changed since the run stopped {ago}: starting again.")
        }
        Restart::Version(p) => format!(
            "Everygraph has changed since the run stopped {ago}: starting again from {}.",
            p.name()
        ),
        Restart::Layout(p) => format!(
            "The kept {} was laid out for a larger memory budget: starting again from {}.",
            p.name(),
            p.name()
        ),
        Restart::Missing(p) => format!(
            "Part of the scratch from the run stopped {ago} is missing: starting again \
             from {}.",
            p.name()
        ),
    }
}
