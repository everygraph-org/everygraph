// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The operations under test, each called as the command line and the Python module call
//! it, on an [`Input`] prepared from a [`Recipe`]: the files a user would have (the edge
//! list, the graph file) and the arrays a streamed run reads from.

use std::fmt::Debug;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{
    Budget, ByteSource, Claim, FileBytes, Memory, MemoryAccountant, MemoryError, MemoryProbe as _,
    PROCESS_RESERVE, ReadMode, ReadModes, Reservation, SystemMemory, widen,
};
use everygraph_engine::planner;
use everygraph_engine::run::{self, Call, FileAdjacency, RunError, Session};
use everygraph_format::adjacency::AdjacencyEvents;
use everygraph_format::container::{
    Container, Entry as ContainerEntry, Kind, Provenance, Writer, compact,
};
use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::{
    BuildError, BuildOptions, GraphOptions, OUT_DATA, Progress, Sample, Silent,
};
use everygraph_ingest::graph::{Graph, OpenError, Stats};
use everygraph_ingest::ids::{Batches, DictionaryError, IdColumnType, KeySource, Keys, build_set};
use everygraph_ingest::native::{Job, JobScratch, Output, Spec, WriteError, write};
use everygraph_ingest::text::{Delimiter, Header, TextError, TextOptions, TextReader};
use everygraph_io::{FileRange, FileSink, MmapSource};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Error, Settings};
use everygraph_kernels::operation::{Entry, Representation, Value};
use everygraph_kernels::sssp::{Sssp, sssp};
use everygraph_kernels::weights::Weights;

use crate::graphs::Recipe;
use crate::ledger::Ledger;

/// Threads of every operation, so that per-thread buffers are the same at every size.
pub const THREADS: NonZeroUsize = NonZeroUsize::new(4).unwrap();

/// An `everygraph ingest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ingest {
    /// The threads of the build and of its pool.
    pub threads: NonZeroUsize,
    /// Whether the graph is directed, with an in-adjacency.
    pub directed: bool,
    /// Whether the two columns are two types of node, each with its set of identifiers.
    pub types: bool,
}

/// An ingest on `threads` threads, of a directed graph or not, of one type of node.
const fn ingest(threads: usize, directed: bool) -> Ingest {
    Ingest {
        threads: NonZeroUsize::new(threads).unwrap(),
        directed,
        types: false,
    }
}

/// `ingest`, of two types of node.
const fn of_two_types(ingest: Ingest) -> Ingest {
    Ingest {
        types: true,
        ..ingest
    }
}

/// The ingests beside that of [`ops`], which runs on [`THREADS`] threads: on the other
/// thread counts from 1 to 16, since what the threads free must go back whatever their
/// number, and on 16 threads the blocks in flight, one per thread, are most of the
/// smallest budget; and of a directed graph, whose in-adjacency reads blocks of
/// out-lists, one per thread, after the out-adjacency is written; and of two types of node.
pub const INGESTS: [Op; 8] = [
    Op::Ingest(ingest(1, false)),
    Op::Ingest(ingest(2, false)),
    Op::Ingest(ingest(8, false)),
    Op::Ingest(ingest(16, false)),
    Op::Ingest(ingest(THREADS.get(), true)),
    Op::Ingest(ingest(16, true)),
    Op::Ingest(of_two_types(ingest(THREADS.get(), false))),
    Op::Ingest(of_two_types(ingest(16, true))),
];

/// Rows per chunk of the dictionary's key source.
const KEY_CHUNK: usize = 1 << 12;

const EDGES: &str = "edges.txt";
const GRAPH: &str = "graph.eg";
const DIRECTED: &str = "directed.eg";
const NO_IN_LISTS: &str = "no-in-lists.eg";

/// A graph file, mapped as the command line maps it, and its data part for the
/// positional reads of a streamed plan.
#[derive(Debug)]
struct GraphFile {
    map: MmapSource,
    part: FileRange,
}

impl GraphFile {
    fn open(path: &Path) -> Self {
        let map = MmapSource::open(path).expect("the graph file");
        let file = std::fs::File::open(path).expect("the graph file");
        let data = Container::open(&map)
            .and_then(|c| {
                c.section(OUT_DATA)
                    .map(|d| d.offset()..d.offset() + d.len())
            })
            .expect("the data part");
        let part = FileRange::new(&file, data).expect("the data part");
        Self { map, part }
    }
}

/// What an operation reads: files in a directory, opened. Made outside the measurement.
#[derive(Debug)]
pub struct Input {
    /// The directory of the files.
    pub dir: PathBuf,
    /// Nodes of the graph.
    pub nodes: u32,
    text: MmapSource,
    /// The graph, undirected.
    graph: GraphFile,
    /// The same edges, directed, with the in-adjacency a build writes.
    directed: GraphFile,
    /// The directed graph without its in-adjacency.
    no_in_lists: GraphFile,
    costs: Vec<f64>,
    lines: Vec<usize>,
}

impl Input {
    /// Writes the files of `recipe` into `dir` (made if needed) and opens them.
    ///
    /// # Panics
    ///
    /// If a file cannot be written or the graph cannot be built: the test's own setup.
    pub fn prepare(recipe: &Recipe, dir: &Path) -> Self {
        Self::of_text(&recipe.text(), dir)
    }

    /// Writes the edge list `text` and the graph files made from it, undirected and
    /// directed, into `dir` (made if needed) and opens them.
    ///
    /// # Panics
    ///
    /// If a file cannot be written or the graph cannot be built: the test's own setup.
    pub fn of_text(text: &[u8], dir: &Path) -> Self {
        std::fs::create_dir_all(dir).expect("the input directory");
        std::fs::write(dir.join(EDGES), text).expect("the edge list");
        let text = MmapSource::open(dir.join(EDGES)).expect("the edge list");
        let scratch = dir.join("scratch");
        std::fs::create_dir_all(&scratch).expect("the scratch directory");
        for (name, directed) in [(GRAPH, false), (DIRECTED, true)] {
            ingest_into(
                &text,
                &Memory::unlimited(),
                None,
                &scratch,
                &dir.join(name),
                ingest(THREADS.get(), directed),
            )
            .expect("the build");
        }
        std::fs::remove_dir(&scratch).expect("an empty scratch directory");
        without_in_lists(&dir.join(DIRECTED), &dir.join(NO_IN_LISTS));
        Self::reopen(dir)
    }

    /// Opens the files [`prepare`](Self::prepare) wrote into `dir`.
    ///
    /// # Panics
    ///
    /// If its files cannot be read.
    pub fn reopen(dir: &Path) -> Self {
        let text = MmapSource::open(dir.join(EDGES)).expect("the edge list");
        let graph = GraphFile::open(&dir.join(GRAPH));
        let g = Graph::open(&graph.map, &Memory::unlimited()).expect("the graph");
        let (nodes, entries) = (g.nodes(), g.index().entries());
        drop(g);
        Self {
            dir: dir.to_path_buf(),
            nodes,
            lines: line_starts(text.as_slice().unwrap_or_default()),
            text,
            graph,
            directed: GraphFile::open(&dir.join(DIRECTED)),
            no_in_lists: GraphFile::open(&dir.join(NO_IN_LISTS)),
            costs: (0..entries).map(|e| 1.0 + (e % 7) as f64).collect(),
        }
    }

    /// The graph file `op` reads: the directed one for a call that runs on it alone.
    fn graph_of(&self, op: Op) -> &GraphFile {
        match self.file_name(op) {
            DIRECTED => &self.directed,
            NO_IN_LISTS => &self.no_in_lists,
            _ => &self.graph,
        }
    }

    /// The name of that file in the directory of the input.
    #[must_use]
    pub const fn file_name(&self, op: Op) -> &'static str {
        match op {
            Op::Call(
                Called {
                    on: On::Directed, ..
                },
                _,
            ) => DIRECTED,
            Op::Call(
                Called {
                    on: On::NoInLists, ..
                },
                _,
            ) => NO_IN_LISTS,
            _ => GRAPH,
        }
    }

    /// The budget in which `op` on this input has `ledger` bytes for its ledger, beside
    /// its reserve (`docs/ux-contract.md` P-21).
    #[must_use]
    pub fn budget_for(&self, ledger: u64, op: Op) -> u64 {
        ledger.saturating_add(everygraph_core::reserve(
            op.threads().get(),
            self.files(op),
            ledger,
        ))
    }

    /// The ledger of `op` on this input within `budget`.
    #[must_use]
    pub fn ledger_within(&self, budget: u64, op: Op) -> u64 {
        everygraph_core::ledger_within(budget, op.threads().get(), self.files(op))
    }

    /// The ledger of `op` in a process whose budget is `budget` bytes (`None`: no limit), and
    /// the process's root. The operation runs as every call does, inside the root, on a claim
    /// of its whole ledger and of its part of the reserve, so that its reservations take the
    /// claim's path (`Budget::within`).
    ///
    /// # Panics
    ///
    /// Never: the root is made for the claim.
    #[must_use]
    pub fn admit(&self, op: Op, budget: Option<u64>) -> (Arc<Budget>, Arc<Ledger>) {
        let limit = budget.map_or(u64::MAX, |b| self.ledger_within(b, op));
        let claim = budget.map_or(Claim::from(0), |b| Claim {
            ledger: limit,
            reserve: b.saturating_sub(PROCESS_RESERVE + limit),
        });
        let room = budget.map_or(u64::MAX, |_| claim.ledger + claim.reserve);
        let root = Arc::new(Budget::new(room).with_pages(everygraph_io::PAGES));
        let call = Budget::within(&root, limit, claim).expect("the root holds the claim");
        (root, Arc::new(Ledger::over(call)))
    }

    /// The graph file that `op` reads through its map.
    fn files(&self, op: Op) -> FileBytes {
        FileBytes::mapped(self.graph_of(op).map.len())
    }

    /// Heap bytes the input holds: what a child process holds before the operation.
    #[must_use]
    pub fn heap_bytes(&self) -> u64 {
        ((self.costs.len() + self.lines.len()) * 8) as u64
    }
}

/// Copies the graph file `from` to `to` without the sections of its in-adjacency, as a
/// file built without them. The copy replaces `to` whole, as a build does, so that a map
/// of an earlier `to` stays as it was.
fn without_in_lists(from: &Path, to: &Path) {
    let map = MmapSource::open(from).expect("the directed graph file");
    let from = Container::open(&map).expect("the directed graph file");
    let written = to.with_extension("partial");
    let sink = FileSink::create(&written).expect("a file");
    let mut writer = Writer::create(sink).expect("a writer");
    let mut order: Vec<&ContainerEntry> = from.entries().iter().collect();
    order.sort_by_key(|e| (e.kind != Kind::PROVENANCE, e.offset));
    for entry in order
        .iter()
        .filter(|e| !e.name.starts_with("adjacency.in."))
    {
        writer.copy_section(&from, &entry.name).expect("a section");
    }
    writer.commit().expect("the file");
    std::fs::rename(&written, to).expect("the copy in place");
}

/// Where each chunk of [`KEY_CHUNK`] lines starts, and the end.
fn line_starts(text: &[u8]) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(
        text.iter()
            .enumerate()
            .filter(|&(_, &b)| b == b'\n')
            .map(|(i, _)| i + 1)
            .skip(KEY_CHUNK - 1)
            .step_by(KEY_CHUNK)
            .filter(|&i| i < text.len()),
    );
    starts.push(text.len());
    starts
}

/// The text options of every build here: tab-separated, no header, of two types of node or not.
fn text_options(types: bool) -> TextOptions {
    TextOptions {
        node_types: types.then(|| ["from", "to"].map(str::to_owned)),
        delimiter: Delimiter::Byte(b'\t'),
        header: Header::Absent,
        ..TextOptions::default()
    }
}

/// Builds the graph of the edge list `text` into the file `out`, as `everygraph ingest`
/// does: planned in the budget whose ledger is that of `ledger`, on the threads of `ingest` or
/// the most it holds, and decided at its checkpoints. Without a ledger, in `memory` with no
/// plan.
fn ingest_into<S: ByteSource + Sync>(
    text: S,
    memory: &Memory,
    ledger: Option<&Budget>,
    scratch: &Path,
    out: &Path,
    ingest: Ingest,
) -> Result<(), Failure> {
    let options = text_options(ingest.types);
    let mut reader = match TextReader::open_within(text, &options, memory) {
        Ok(reader) => reader,
        Err(TextError::Budget(e)) => return Err(Failure::Budget(format!("{e:?}"))),
        Err(e) => return Err(other(e)),
    };
    // The build reserves what the reader holds.
    reader.release();
    let sample =
        Sample::within(&reader, memory, &Silent).map_err(|e| Failure::of(build_refused(&e), e))?;
    let ledger = ledger.filter(|ledger| ledger.limit() < u64::MAX);
    let planned = sample.zip(ledger).and_then(|(sample, ledger)| {
        let limit = ledger.limit();
        let reserve = everygraph_core::reserve(ingest.threads.get(), FileBytes::NONE, limit);
        let budget = limit.saturating_add(reserve);
        let plan = ingest_plan(sample, ingest, Some(budget))?;
        // On fewer threads the ledger has more of the budget.
        ledger.trim_claim(Claim {
            ledger: plan.ledger(),
            reserve: budget.saturating_sub(plan.ledger() + PROCESS_RESERVE),
        });
        ledger.raise_to(plan.ledger());
        Some((plan, ledger))
    });
    let checkpoint =
        (planned.as_ref()).map(|(plan, ledger)| planner::Checkpoint::new(plan, ledger, &Silent));
    let options = planned
        .as_ref()
        .map_or_else(|| ingest.options(), |(plan, _)| *plan.options());
    let progress: &dyn Progress = checkpoint.as_ref().map_or(&Silent, |c| c);
    let spec = Spec {
        operation: "memtest",
        output: out.display().to_string(),
        ..Spec::default()
    };
    let job = Job::open(scratch, &spec, &Silent).map_err(other)?;
    let provenance = Provenance {
        engine: "everygraph-memtest".into(),
        ..Provenance::default()
    };
    match write(
        &reader,
        &options,
        memory,
        job.scratch(),
        &job,
        Output::File(out),
        provenance,
        progress,
        &|| true,
    ) {
        Ok(_) => Ok(()),
        Err(WriteError::Build(e)) => Err(Failure::of(build_refused(&e), e)),
        Err(e) => Err(other(e)),
    }
}

/// The plan of `ingest` of the input `sample` gives, as the command line makes it on a machine
/// whose memory is not known: on its threads at the most in a budget of `budget` bytes, or on all
/// of them in the least that holds them.
fn ingest_plan(sample: Sample, ingest: Ingest, budget: Option<u64>) -> Option<planner::BuildPlan> {
    let threads = ingest.threads;
    let input = planner::BuildInput {
        sample,
        options: ingest.options(),
    };
    let request = planner::Request {
        threads: Some((threads, planner::Origin::Argument)),
        memory: budget.map(|b| (b, planner::Origin::Argument)),
        ..planner::Request::default()
    };
    let unknown = planner::Machine {
        cores: threads,
        hardware_threads: threads,
        memory: None,
        storage: None,
        pages: everygraph_io::PAGES.rounding(),
    };
    planner::build(&input, &unknown, &request).ok()
}

/// Why an operation did not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The budget was too small: the variant of the operation's error type that says
    /// so (ADR 0002), written out.
    Budget(String),
    /// Any other error, written out.
    Other(String),
}

impl Failure {
    fn of(budget: bool, e: impl Debug) -> Self {
        if budget {
            Self::Budget(format!("{e:?}"))
        } else {
            Self::Other(format!("{e:?}"))
        }
    }
}

fn other(e: impl Debug) -> Failure {
    Failure::Other(format!("{e:?}"))
}

fn build_refused(e: &BuildError) -> bool {
    match e {
        BuildError::Budget(_) => true,
        BuildError::Memory(e) => memory_refused(e),
        BuildError::Dictionary(e) => matches!(e, DictionaryError::Budget(_)),
        _ => false,
    }
}

fn memory_refused(e: &MemoryError) -> bool {
    matches!(e, MemoryError::Budget(_))
}

fn kernel(e: Error) -> Failure {
    Failure::of(matches!(&e, Error::Memory(m) if memory_refused(m)), e)
}

/// The identifiers of the edge list, both ends of each row, as the dictionary reads them.
struct Ends<'a> {
    input: &'a Input,
}

impl KeySource for Ends<'_> {
    fn column(&self) -> IdColumnType {
        IdColumnType::Utf8
    }

    fn chunks(&self) -> usize {
        self.input.lines.len() - 1
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let text = self.input.text.as_slice().unwrap_or_default();
        let lines = &text[self.input.lines[chunk]..self.input.lines[chunk + 1]];
        let first = (chunk * KEY_CHUNK * 2) as u64;
        let keys = lines
            .split(|&b| b == b'\n')
            .flat_map(|line| line.split(|&b| b == b'\t'))
            .filter(|key| !key.is_empty());
        for (i, key) in keys.enumerate() {
            let key = Keys::Bytes {
                bytes: key,
                first: 0,
                ends: &[key.len()],
            };
            f(first + i as u64, &[key])?;
        }
        Ok(())
    }
}

/// How a call reads its lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Regime {
    /// The compressed lists of the graph file, mapped (ADR 0011).
    Mapped,
    /// The compressed lists of the graph file, read by buffered positional reads in
    /// windows (the semi-external mode).
    Streamed,
}

impl Regime {
    /// The planner's regime.
    const fn planned(self) -> planner::Regime {
        match self {
            Self::Mapped => planner::Regime::Mapped,
            Self::Streamed => planner::Regime::Streamed,
        }
    }
}

/// The graph file a call runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    /// The graph, undirected.
    Undirected,
    /// The same edges, directed, with the in-adjacency a build writes.
    Directed,
    /// The directed graph without its in-adjacency: a call that reads the in-lists or the
    /// projection builds them (`transpose`, `merge`).
    NoInLists,
}

/// A call of an operation of the registry: the `variant`-th call of its entry's
/// [`Entry::variants`] (each choice, each flag both ways, a node parameter at node 0), on
/// the graph file `on`.
#[derive(Clone, Copy)]
pub struct Called {
    entry: &'static Entry,
    variant: usize,
    on: On,
}

impl PartialEq for Called {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.entry, other.entry)
            && (self.variant, self.on) == (other.variant, other.on)
    }
}

impl Eq for Called {}

impl Debug for Called {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

impl Called {
    /// Its call.
    fn call(self) -> Call {
        self.entry.variants(0).swap_remove(self.variant)
    }

    /// Its operation's name, with its entry's flag, the values it gives that are not its
    /// defaults, and its graph: `communities deterministic=false on directed`.
    fn name(self) -> String {
        let mut name = self.entry.name.to_owned();
        if let Some(flag) = self.entry.flag {
            name.push_str(&format!(" {flag}"));
        }
        for (param, value) in changed(&self.call()) {
            name.push_str(&format!(" {param}={value}"));
        }
        let on = match self.on {
            On::Undirected => "undirected",
            On::Directed => "directed",
            On::NoInLists => "directed without in-lists",
        };
        format!("{name} on {on}")
    }
}

/// The parameters of `call` whose values are not its entry's defaults, written out.
fn changed(call: &Call) -> Vec<(&'static str, String)> {
    let defaults = call.entry().variants(0);
    let first = |p: &str| {
        defaults
            .iter()
            .flat_map(|c| c.args().iter())
            .find(|(q, _)| q.name == p)
            .map(|(_, v)| v.clone())
    };
    call.args()
        .iter()
        .filter(|(p, v)| {
            p.default
                .map(Value::from)
                .or_else(|| first(p.name))
                .as_ref()
                != Some(*v)
        })
        .map(|(p, v)| {
            let text = match v {
                Value::Bool(b) => b.to_string(),
                Value::Choice(c) => (*c).to_owned(),
                other => format!("{other:?}"),
            };
            (p.name, text)
        })
        .collect()
}

/// An operation under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `everygraph ingest`: the edge list to a graph file, checked.
    Ingest(Ingest),
    /// The identifier dictionary of the edge list's keys.
    Dictionary,
    /// A call of the registry on the graph file, planned and run as `everygraph run`
    /// runs it, in a regime its entry supports.
    Call(Called, Regime),
    /// The shortest distances from node 0, by the kernel: SSSP has no entry yet
    /// (#440).
    Sssp(Regime),
    /// `everygraph verify --deep`.
    Verify,
    /// `everygraph compact`: a copy of the graph file with its live sections.
    Compact,
}

/// Untracked heap that an operation holds outside the ledger, in some of its
/// phases, with the issue that removes it. The suite exempts those phases only, and
/// checks that they still hold it, so that the entry goes with the fix.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    /// The operation.
    pub op: Op,
    /// The phases exempt: those whose purpose, the last reservation before them
    /// ([`untracked_by_phase`](crate::counting::untracked_by_phase)), starts with one of
    /// these.
    pub phases: &'static [&'static str],
    /// The most anonymous bytes these phases can add to the control group's peak, which
    /// cannot be split by phase.
    pub bound: u64,
    /// The most bytes the counting allocator can find beyond the ledger and the
    /// reserve's part for the heap (`untracked`, `docs/ux-contract.md` P-21).
    pub untracked: u64,
    /// What is held, and the issue.
    pub why: &'static str,
}

/// The known findings.
pub const KNOWN: [Known; 0] = [];

/// The known finding of `op`, if there is one: its own entry, or for an ingest the first
/// ingest's.
#[must_use]
pub fn known(op: Op) -> Option<&'static Known> {
    let ingest = |op| matches!(op, Op::Ingest(_));
    KNOWN
        .iter()
        .find(|k| k.op == op)
        .or_else(|| KNOWN.iter().find(|k| ingest(k.op) && ingest(op)))
}

/// Every operation: the build, the dictionary, the calls of the registry, SSSP in both
/// regimes, `verify` and `compact`.
///
/// Of each entry, mapped: each call of [`Entry::variants`] on the undirected graph, or on
/// the directed one where the entry runs only there. Its call at its defaults also:
/// streamed there, unless it reads in-lists, which a stream does not read
/// (`run::FileAdjacency::inn`); mapped on the directed graph when it reads the
/// projection or each node's degree in it (`merge`, `union_degrees`); and mapped on the
/// directed graph without in-lists when it needs them or the projection (`transpose`,
/// and `merge` after it). The regime that holds the lists in memory, which the command
/// line never chooses for a graph file, does not run.
///
/// # Panics
///
/// When the suite cannot call an entry: a parameter without a default that is not a
/// node, which it does not know what to give.
#[must_use]
pub fn ops() -> Vec<Op> {
    let calls = everygraph_engine::operations()
        .into_iter()
        .flat_map(|entry| {
            let variants = entry.variants(0);
            assert!(
                !variants.is_empty(),
                "the no-OOM suite cannot call {}",
                entry.name
            );
            let first = if variants[0].needs(false).is_ok() {
                On::Undirected
            } else {
                On::Directed
            };
            let default = variants
                .iter()
                .position(|c| changed(c).is_empty())
                .expect("a call at the defaults");
            let directed = variants[default].needs(true).ok();
            let reads = |rep| directed.is_some_and(|n| n.reads(rep));
            let called = |variant, on| Called { entry, variant, on };
            let mut calls: Vec<Op> = (0..variants.len())
                .map(|v| Op::Call(called(v, first), Regime::Mapped))
                .collect();
            let streams = first == On::Undirected || !directed.is_some_and(|n| n.reads_in());
            if streams {
                calls.push(Op::Call(called(default, first), Regime::Streamed));
            }
            if first == On::Undirected
                && (reads(Representation::Projection) || reads(Representation::Degrees))
            {
                calls.push(Op::Call(called(default, On::Directed), Regime::Mapped));
            }
            if directed.is_some_and(|n| n.requires_in()) {
                calls.push(Op::Call(called(default, On::NoInLists), Regime::Mapped));
            }
            calls
        });
    [Op::Ingest(ingest(THREADS.get(), false)), Op::Dictionary]
        .into_iter()
        .chain(calls)
        .chain([Regime::Mapped, Regime::Streamed].map(Op::Sssp))
        .chain([Op::Verify, Op::Compact])
        .collect()
}

impl Ingest {
    /// What it builds, on all its threads.
    fn options(self) -> BuildOptions {
        let graph = GraphOptions {
            directed: self.directed,
            ..GraphOptions::default()
        };
        BuildOptions::new(graph, self.threads)
    }
}

impl Op {
    /// A name for reports and for the command line of a child process.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Ingest(ingest) => {
                let mut name = String::from("ingest");
                if ingest.types {
                    name.push_str("/two-types");
                }
                if ingest.directed {
                    name.push_str("/directed");
                }
                if ingest.threads != THREADS {
                    name.push_str(&format!("/{}-threads", ingest.threads));
                }
                name
            }
            Self::Call(c, r) => format!("{}/{r:?}", c.name()).to_lowercase(),
            Self::Sssp(r) => format!("sssp/{r:?}").to_lowercase(),
            other => format!("{other:?}").to_lowercase(),
        }
    }

    /// The operation of [`name`](Self::name).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        ops()
            .into_iter()
            .chain(INGESTS)
            .find(|op| op.name() == name)
    }

    /// The same call on the directed graph with both its lists.
    ///
    /// # Panics
    ///
    /// When it is not a call.
    #[must_use]
    pub fn on_directed(self) -> Self {
        let Self::Call(called, regime) = self else {
            panic!("{} is not a call", self.name())
        };
        let on = On::Directed;
        Self::Call(Called { on, ..called }, regime)
    }

    /// The threads the operation runs on.
    #[must_use]
    pub const fn threads(self) -> NonZeroUsize {
        match self {
            Self::Ingest(ingest) => ingest.threads,
            _ => THREADS,
        }
    }

    /// The most heap that the threads of the pools an operation makes hold, in the reserve
    /// and not in the ledger: an ingest makes a pool for each of its parts, one can
    /// still end while the next starts, and rayon frees the state of ended threads later
    /// (exploratory: at most 146 KiB on 4 threads).
    #[must_use]
    pub fn pools(self) -> u64 {
        match self {
            Self::Ingest(ingest) => widen(ingest.threads.get()) * (40 << 10),
            _ => 0,
        }
    }

    /// The most that a ledger of `limit` bytes gets of the operation's reserve: that of all
    /// its threads but one, which an ingest gives back where it goes on with fewer.
    #[must_use]
    pub fn given_back(self, limit: u64) -> u64 {
        let reserve = |threads| everygraph_core::reserve(threads, FileBytes::NONE, limit);
        match self {
            Self::Ingest(ingest) => reserve(ingest.threads.get()) - reserve(1),
            _ => 0,
        }
    }

    /// The smallest budget the engine declares for the operation on `input` before it
    /// runs, below which it refuses before any work, in the ledger: the least of the
    /// build's plan (`everygraph_engine::planner::build`) for an ingest, and the planner's
    /// for a call. `None` where nothing is declared yet.
    ///
    /// # Panics
    ///
    /// If the edge list or the graph file cannot be read.
    #[must_use]
    pub fn declared_minimum(self, input: &Input) -> Option<u64> {
        match self {
            Self::Ingest(ingest) => {
                let options = text_options(ingest.types);
                let reader = TextReader::open_within(&input.text, &options, &Memory::unlimited())
                    .expect("the edge list");
                let sample =
                    Sample::within(&reader, &Memory::unlimited(), &Silent).expect("a sample")?;
                // The least of the plan, in the ledger: its budget less the reserve.
                let least = ingest_plan(sample, ingest, None)?.peak_bytes();
                Some(everygraph_core::ledger_within(
                    least,
                    ingest.threads.get(),
                    FileBytes::NONE,
                ))
            }
            // A stream's plan holds a window as large as its budget allows: the least
            // budget it runs in is found by a search.
            Self::Call(c, Regime::Mapped) => {
                let file = input.graph_of(self);
                let memory = Memory::unlimited();
                let mut g = Opened::open(file, &memory).expect("the graph file");
                events(c, &g.graph, &mut g.facts, &memory).ok()?;
                let plan = plan(c, Regime::Mapped, &g.facts, u64::MAX >> 2, None).ok()?;
                Some(plan.peak_bytes() - plan.reserve())
            }
            _ => None,
        }
    }

    /// What the operation holds in the ledger before it knows what it needs, and so before it
    /// can be refused: an ingest, the text's first 64 KiB and one byte, which tell its layout
    /// (`TextReader::open_within`); a call, the indexes of its graph and their statistics.
    ///
    /// # Panics
    ///
    /// If the graph file cannot be read.
    #[must_use]
    pub fn opened(self, input: &Input) -> u64 {
        if matches!(self, Self::Ingest(_)) {
            return (64 << 10) + 1;
        }
        let memory = Memory::unlimited();
        let g = Opened::open(input.graph_of(self), &memory).expect("the graph file");
        g.facts.held
    }

    /// Runs the call as [`run`](Self::run) does in a ledger of `ledger` bytes, planned for the
    /// memory that the system says it has now, as the product plans it. Returns what its plan
    /// said that it reads again.
    ///
    /// # Panics
    ///
    /// If the operation is not a call, the system does not say its memory, or the run fails.
    #[must_use]
    pub fn run_here(self, input: &Input, ledger: u64) -> Option<planner::ReadAgain> {
        let Self::Call(called, regime) = self else {
            panic!("{} is not a call", self.name())
        };
        let system = everygraph_io::SystemMemoryProbe::new().probe();
        let system = system.expect("the system's memory");
        let ledger = Arc::new(Ledger::new(Some(ledger), everygraph_io::PAGES, None));
        let plan = run_call(called, regime, input, &ledger, Some(system)).expect("the run");
        plan.read_again()
    }

    /// Whether the operation takes a budget. One that does not is still checked: all
    /// its heap is untracked, which must stay bounded.
    #[must_use]
    pub const fn budgeted(self) -> bool {
        !matches!(self, Self::Compact)
    }

    /// Runs the operation on `input` within `ledger`, with `scratch` (an empty
    /// directory) for its files. A file it leaves there is a leak.
    ///
    /// # Errors
    ///
    /// The operation's error: [`Failure::Budget`] for the error that says the budget is
    /// too small, and for a report of `verify` that leaves a check undone for want of
    /// memory.
    pub fn run(self, input: &Input, ledger: &Arc<Ledger>, scratch: &Path) -> Result<(), Failure> {
        let memory = &Memory::from(Arc::clone(ledger));
        match self {
            Self::Ingest(ingest) => {
                let out = scratch.join(GRAPH);
                let within = Some(ledger.budget());
                let built = ingest_into(&input.text, memory, within, scratch, &out, ingest);
                let _ = std::fs::remove_file(out);
                built
            }
            Self::Dictionary => {
                // The reader of a text says that its identifiers are integers: a dictionary takes
                // no text for them.
                let text = input.text.as_slice().unwrap_or_default();
                let are_integers = text.first().is_some_and(u8::is_ascii_digit);
                let mut options = everygraph_ingest::ids::BuildOptions::default();
                options.kind = are_integers.then_some(everygraph_ingest::ids::KeyKind::Integers);
                let job = JobScratch::create(scratch, "dictionary").map_err(other)?;
                match build_set(&Ends { input }, &options, memory.accountant(), &job) {
                    Ok(built) if !built.set.is_empty() => Ok(()),
                    Ok(built) => Err(other(format!("no keys, {} invalid", built.invalid.count))),
                    Err(e) => Err(Failure::of(matches!(e, DictionaryError::Budget(_)), e)),
                }
            }
            Self::Call(c, r) => run_call(c, r, input, ledger, None).map(drop),
            Self::Sssp(r) => {
                let g = Graph::open(&input.graph.map, memory)
                    .map_err(|e| Failure::of(matches!(e, OpenError::Budget(_)), e))?;
                let data = g.data().map_err(other)?;
                let lists = match r {
                    Regime::Mapped => Compressed::mapped(g.index(), &data),
                    Regime::Streamed => {
                        let (part, _) = input.graph.part.stream(ReadMode::Buffered);
                        Compressed::streamed(g.index(), part, 0)
                    }
                }
                .map_err(other)?;
                EdgeMap::with(&lists, memory, Settings::default(), |plan| {
                    let costs = Weights::check(&input.costs)?;
                    sssp(&plan, costs, 0, &Sssp::default(), memory).map(drop)
                })
                .map_err(kernel)
            }
            Self::Verify => {
                let report = verify(&input.graph.map, Depth::Deep, memory).map_err(other)?;
                if !report.is_intact() {
                    Err(other(report.problems))
                } else if report.unchecked.is_empty() {
                    Ok(())
                } else {
                    let short = |u: &String| u.contains("not enough memory");
                    Err(Failure::of(
                        report.unchecked.iter().all(short),
                        report.unchecked,
                    ))
                }
            }
            Self::Compact => {
                let from = Container::open(&input.graph.map).map_err(other)?;
                let out = scratch.join(GRAPH);
                let sink = FileSink::create(&out).map_err(other)?;
                let done = compact(&from, sink, |_| true).map(drop).map_err(other);
                let _ = std::fs::remove_file(out);
                done
            }
        }
    }
}

/// A graph file opened under a budget, as the command line opens it: its indexes, their
/// statistics and what checks its blocks held in the budget, and what the planner reads of it.
struct Opened<'a> {
    graph: Graph<&'a MmapSource>,
    facts: planner::GraphFacts,
    _stats: (Stats, Option<Stats>),
}

impl<'a> Opened<'a> {
    fn open(file: &'a GraphFile, memory: &Memory) -> Result<Self, OpenError> {
        let graph = Graph::open(&file.map, memory)?;
        let stats = graph.stats(memory)?;
        let in_stats = graph.in_stats(memory)?;
        let mut facts = planner::GraphFacts {
            directed: graph.directed(),
            stored: Some(planner::Stored::of(&file.part)),
            ..planner::GraphFacts::of(
                graph.index(),
                &stats.profile,
                None,
                file.map.len(),
                graph.edges(),
            )
        }
        .with_in_size(stats.in_lists);
        if let (Some(inn), Some(s)) = (graph.in_index(), &in_stats) {
            facts = facts.with_in(inn, &s.profile);
        }
        facts.held += graph.container().held_bytes();
        Ok(Self {
            graph,
            facts,
            _stats: (stats, in_stats),
        })
    }
}

/// The events of the entries of `graph` that `called` counts, held for the whole call, which
/// `facts` then says, as the host does (`everygraph-host`, `DataParts`).
fn events<'g>(
    called: Called,
    graph: &'g Graph<&MmapSource>,
    facts: &mut planner::GraphFacts,
    memory: &Memory,
) -> Result<[Option<(AdjacencyEvents<'g>, Reservation)>; 2], Failure> {
    let needs = called.call().needs(graph.directed());
    if !needs.is_ok_and(|n| n.counts_edges()) {
        return Ok([None, None]);
    }
    let open =
        |e: Result<_, OpenError>| e.map_err(|e| Failure::of(matches!(e, OpenError::Budget(_)), e));
    let events = [open(graph.events(memory))?, open(graph.in_events(memory))?];
    let held: u64 = events.iter().flatten().map(|(_, held)| held.bytes()).sum();
    facts.held += held;
    Ok(events)
}

/// The plan of `called` in `regime` on the graph of `facts` within `budget`, on
/// [`THREADS`] threads, read by buffered reads when it streams, on a machine whose memory is
/// `system`.
fn plan(
    called: Called,
    regime: Regime,
    facts: &planner::GraphFacts,
    budget: u64,
    system: Option<SystemMemory>,
) -> Result<planner::Plan, Failure> {
    let call = called.call();
    let machine = planner::Machine {
        cores: THREADS,
        hardware_threads: THREADS,
        memory: system,
        storage: None,
        pages: everygraph_io::PAGES.rounding(),
    };
    let request = planner::Request {
        memory: Some((budget, planner::Origin::Argument)),
        force: planner::Force {
            regime: Some(regime.planned()),
            threads: Some(THREADS),
            read_mode: (regime == Regime::Streamed).then_some(ReadMode::Buffered),
            ..planner::Force::default()
        },
        ..planner::Request::default()
    };
    planner::plan(&call, facts, &machine, &request).map_err(other)
}

/// Runs `called` in `regime` on its graph file of `input` within `ledger`, as `everygraph
/// run` does: the graph opened in it, the call planned in the budget whose ledger it is
/// (refused before any work below the plan's peak), then carried out. Returns the plan.
fn run_call(
    called: Called,
    regime: Regime,
    input: &Input,
    ledger: &Arc<Ledger>,
    system: Option<SystemMemory>,
) -> Result<planner::Plan, Failure> {
    let op = Op::Call(called, regime);
    let memory = &Memory::from(Arc::clone(ledger));
    let file = input.graph_of(op);
    let mut g = Opened::open(file, memory)
        .map_err(|e| Failure::of(matches!(e, OpenError::Budget(_)), e))?;
    let graph = &g.graph;
    let events = events(called, graph, &mut g.facts, memory)?;
    ledger.holds_open(g.facts.held);
    // The ledger is what is left and what the open file holds.
    let budget = input.budget_for(memory.available().saturating_add(g.facts.held), op);
    let plan = plan(called, regime, &g.facts, budget, system)?;
    if let Some(r) = plan.refusal() {
        let budget = r.error != "Unsupported";
        return Err(Failure::of(budget, r));
    }
    let data = graph.data().map_err(other)?;
    let inn = match graph.in_index() {
        Some(_) => Some(graph.in_data().map_err(other)?),
        None => None,
    };
    let lists = FileAdjacency {
        file: graph.container(),
        index: graph.index(),
        data: data.data_part(),
        stream: Some(&file.part),
        inn: graph
            .in_index()
            .zip(inn.as_ref())
            .map(|(i, d)| (i, d.data_part())),
        events: [0, 1].map(|i| events[i].as_ref().map(|(e, _)| e)),
        pairs: None,
        directed: graph.directed(),
    };
    let mut session = Session::new();
    match run::execute(&plan, &lists, memory, &mut session, &|_| {}, None) {
        Ok(_) => Ok(plan),
        Err(RunError::Kernel(e)) => Err(kernel(e)),
        Err(e @ RunError::BeyondPlan { .. }) => Err(Failure::Budget(e.to_string())),
        Err(RunError::Refused(r)) => Err(Failure::Budget(format!("{r:?}"))),
        Err(e) => Err(other(e)),
    }
}
