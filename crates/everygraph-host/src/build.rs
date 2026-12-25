// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build of a text edge list into a graph, as both surfaces drive it
//! (`docs/api-sketch.md` § 3.1, § 5): [`prepare`] opens the input and reads what its
//! first lines say, [`plan`] plans the build with the input's [`Prepared::options`] on its
//! [`Prepared::sample`], [`Prepared::admit`] takes the plan's budget from a ledger, and
//! [`Prepared::spec`] names the job that `native::Job::open` opens. A compressed input is
//! planned on a guess; once the job holds its plain copy ([`Prepared::copied`]) it is
//! sampled, planned and admitted again. The input is opened and sampled in a budget of
//! [`opening`] bytes. Each surface calls these steps in its own order: that order is its
//! memory promise (ADR 0031, "Promise 2").

use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource, Memory, PROCESS_RESERVE};
use everygraph_engine::planner::{
    self, BuildInput, BuildPlan, Machine, Refusal, RefusedAt, Request,
};
use everygraph_format::container::Input;
use everygraph_ingest::build::{
    self, BuildOptions, DirectedFrom, Duplicates, GraphOptions, Sample, SelfLoops,
};
use everygraph_ingest::ids::KeyKind;
use everygraph_ingest::native::{self, Held, ReadBack, Restart, ResumePoint, Spec};
use everygraph_ingest::parquet;
use everygraph_ingest::text::{Compression, TextError, TextOptions, TextReader};
use serde_json::Value;

use crate::message::{self, PlainCopy, PythonCall};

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

/// The input of a build, opened, and what follows from its first lines.
#[derive(Debug)]
pub struct Prepared {
    /// The input as an edge list; of a compressed one, its plain copy once the job holds
    /// it ([`copied`](Self::copied)).
    pub reader: TextReader<ReadBack>,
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

/// Opens the input at `path` and reads its first lines as `text` asks: their layout
/// and, unless `directed` is asked, whether the graph is directed
/// (`build::infer_direction`). The graph keeps `self_loops` and `duplicates`. What it
/// holds is reserved in `memory`, a budget of [`opening`] bytes.
///
/// # Errors
///
/// [`PrepareError::Open`] for an input that cannot be opened or read;
/// [`PrepareError::Parquet`] for a Parquet file; [`PrepareError::Text`] for one whose
/// first lines cannot be read.
pub fn prepare(
    path: &Path,
    text: &TextOptions,
    directed: Option<bool>,
    self_loops: SelfLoops,
    duplicates: Duplicates,
    memory: &Memory,
) -> Result<Prepared, PrepareError> {
    let (source, identity) = native::open_input(path).map_err(PrepareError::Open)?;
    if parquet::is_parquet(path, &source) {
        return Err(PrepareError::Parquet);
    }
    let source = ReadBack::Stream(source);
    let reader = TextReader::open_within(source, text, memory).map_err(PrepareError::Text)?;
    let (directed, from) = build::infer_direction(reader.layout(), directed);
    let graph = GraphOptions {
        directed,
        self_loops,
        duplicates,
    };
    let parameters = build::parameters(&graph, reader.layout());
    Ok(Prepared {
        reader,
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
        self.reader.layout().compression != Compression::None
    }

    /// The bytes of the input's plain text, as they are guessed for a compressed one.
    #[must_use]
    pub fn plain_bytes(&self) -> u64 {
        match self.compressed() {
            true => (self.identity.bytes).saturating_mul(MODEL_COMPRESSION_RATIO),
            false => self.reader.source().len(),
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

    /// Takes the budget of `plan` from `ledger` in one reservation (ADR 0031, "Promise 2";
    /// `BuildPlan::admit`): the plan admitted and its budget, which gives the rest back to
    /// the ledger when it is dropped. What the reader holds is in that budget from here
    /// on, where the build reserves it.
    ///
    /// # Errors
    ///
    /// [`NotAdmitted`] when the ledger cannot give the least the plan needs.
    ///
    /// # Panics
    ///
    /// Never: a plan that is not admitted carries its refusal.
    pub fn admit(
        &mut self,
        plan: &BuildPlan,
        ledger: &Arc<Budget>,
    ) -> Result<(BuildPlan, Arc<Budget>), Box<NotAdmitted>> {
        self.reader.release();
        plan.admit(ledger).map_err(|plan| {
            let refusal = plan
                .refusal()
                .expect("a plan that was not admitted")
                .clone();
            Box::new(NotAdmitted { plan, refusal })
        })
    }

    /// Reads `copy`, the plain copy of the compressed input (`Job::plain_copy`), from here
    /// on, as `text` asks: opened within `memory`, as [`prepare`] does.
    ///
    /// # Errors
    ///
    /// The start of the copy cannot be read, or `memory` does not hold it.
    pub fn copied(
        &mut self,
        copy: ReadBack,
        text: &TextOptions,
        memory: &Memory,
    ) -> Result<(), TextError> {
        self.reader = TextReader::open_within(copy, text, memory)?;
        Ok(())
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
            input: self.identity.clone(),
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

/// A plan that its ledger did not admit, and its refusal.
#[derive(Debug)]
pub struct NotAdmitted {
    /// The plan, as the ledger left it.
    pub plan: Box<BuildPlan>,
    /// Why it was not admitted.
    pub refusal: Refusal,
}

/// The refusal of the build of `input` planned again once its plain copy of `bytes` bytes
/// was written, `guessed` bytes as its first plan took it, for a call asked as `asked`:
/// it comes at a checkpoint (`docs/ux-contract.md` P-22), and its document says what the
/// copy showed when that is more than the guess.
#[must_use]
pub fn refused_after_copy(
    refusal: Refusal,
    asked: PythonCall<'_>,
    input: &Path,
    (bytes, guessed): (u64, u64),
) -> (Refusal, Value) {
    let refusal = Refusal {
        when: RefusedAt::Checkpoint,
        ..refusal
    };
    let document = if bytes > guessed {
        let copy = PlainCopy {
            input: &input.display().to_string(),
            bytes,
            guessed,
        };
        message::refused_after_copy(&refusal, asked, copy)
    } else {
        message::refused_document(&refusal, asked)
    };
    (refusal, document)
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
