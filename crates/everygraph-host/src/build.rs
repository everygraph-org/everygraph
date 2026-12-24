// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build of a text edge list into a graph, as both surfaces drive it
//! (`docs/api-sketch.md` § 3.1, § 5): [`prepare`] opens the input and reads what its
//! first lines say, [`plan`] plans the build on the input's [`sample`], [`admit`] takes
//! the plan's budget from a ledger, and [`Prepared::spec`] names the job that
//! `native::Job::open` opens. Each surface calls these steps in its own order: that order
//! is its memory promise (ADR 0031, "Promise 2").

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource};
use everygraph_engine::planner::{self, BuildInput, BuildPlan, Machine, Refusal, Request};
use everygraph_format::container::Input;
use everygraph_ingest::build::{
    self, BuildOptions, DirectedFrom, Duplicates, GraphOptions, Sample, SelfLoops,
};
use everygraph_ingest::native::{self, Held, Restart, ResumePoint, Spec};
use everygraph_ingest::parquet;
use everygraph_ingest::text::{TextError, TextOptions, TextReader};
use everygraph_io::FileSource;

/// A compressed edge list holds about this many times its size in text, in lines of
/// about this many bytes: placeholders until a compressed input is sampled before it is
/// decompressed.
pub const MODEL_COMPRESSION_RATIO: u64 = 4;
const MODEL_LINE_BYTES: u64 = 15;

/// What the start of a text input says about its rows: the build's sample, and whether
/// its count of rows is exact (`docs/ux-contract.md` N-1). A compressed input, which is
/// not sampled, gets the model's guess.
///
/// # Errors
///
/// The start of the input cannot be read.
pub fn sample<S: ByteSource + Sync>(reader: &TextReader<S>) -> Result<(Sample, bool), TextError> {
    Ok(rows(reader, Sample::of(reader)?))
}

/// [`sample`] of `reader`, from the build's own `sampled` (`build::Sample::of`), so that
/// the input is sampled once.
#[must_use]
pub fn rows<S: ByteSource + Sync>(
    reader: &TextReader<S>,
    sampled: Option<Sample>,
) -> (Sample, bool) {
    let bytes = reader.source().len();
    let block_bytes = u64::try_from(reader.block_bytes()).unwrap_or(u64::MAX);
    match sampled {
        Some(sample) => {
            let exact = sample.blocks <= 1;
            (sample, exact)
        }
        None => {
            let rows = bytes * MODEL_COMPRESSION_RATIO / MODEL_LINE_BYTES;
            let blocks = (bytes * MODEL_COMPRESSION_RATIO).div_ceil(block_bytes);
            (Sample::new(reader, rows, blocks), false)
        }
    }
}

/// The input of a build, opened, and what follows from its first lines.
#[derive(Debug)]
pub struct Prepared {
    /// The input as an edge list.
    pub reader: TextReader<FileSource>,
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
/// (`build::infer_direction`). The graph keeps `self_loops` and `duplicates`.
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
) -> Result<Prepared, PrepareError> {
    let (source, identity) = native::open_input(path).map_err(PrepareError::Open)?;
    if parquet::is_parquet(path, &source) {
        return Err(PrepareError::Parquet);
    }
    let reader = TextReader::open(source, text).map_err(PrepareError::Text)?;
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

/// Takes the budget of `plan` from `ledger` in one reservation (ADR 0031, "Promise 2";
/// `BuildPlan::admit`): the plan admitted and its budget, which gives the rest back to
/// the ledger when it is dropped.
///
/// # Errors
///
/// [`NotAdmitted`] when the ledger cannot give the least the plan needs.
///
/// # Panics
///
/// Never: a plan that is not admitted carries its refusal.
pub fn admit(
    plan: &BuildPlan,
    ledger: &Arc<Budget>,
) -> Result<(BuildPlan, Arc<Budget>), Box<NotAdmitted>> {
    plan.admit(ledger).map_err(|plan| {
        let refusal = plan
            .refusal()
            .expect("a plan that was not admitted")
            .clone();
        Box::new(NotAdmitted { plan, refusal })
    })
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
