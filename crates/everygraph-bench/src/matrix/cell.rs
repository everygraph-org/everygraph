// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One cell of the matrix: an operation on a graph file at one budget, planned by
//! `everygraph_engine::planner::plan`, admitted by `Plan::admit` into the ledger of a
//! process of that budget, and carried out by `run::execute`, as the Python package runs
//! it (`crates/everygraph-py/src/kernels.rs`). A choice can be forced, so
//! that the chosen plan can be timed against the others in the same run (its regret).
//!
//! The cell never serves or keeps a stored result: every repetition computes.
//!
//! [`sweep`] plans the operation at budgets 1% apart from the smallest that fits to
//! twice the in-memory need, runs nothing, and checks that the estimates are monotone in
//! the budget.

use std::fs::File;
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use everygraph_core::{
    Budget, Memory, MemoryAccountant, MemoryKind, NodeArray, ReadMode, ReadModes, SystemMemory,
};
use everygraph_engine::planner::{
    self, Force, GraphFacts, Machine, Origin, Plan, Refusal, Regime, Request, WayNote,
};
use everygraph_engine::run::{self, Call, Column, FileAdjacency, RunError, Session, Table};
use everygraph_format::container::Container;
use everygraph_host::message::{self, PythonCall, refused_document};
use everygraph_host::{FileError, GraphFile, MapError};
use everygraph_ingest::graph::Graph;
use everygraph_io::{FileRange, MmapSource};
use everygraph_kernels::operation::Value as Arg;
use everygraph_kernels::result::regime_name;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::reserve;
use super::throttle::{Throttled, Traffic};
use crate::harness::cache;

/// The iterations of `PageRank` in a cell unless it asks for others: as the runner probe
/// ran it.
pub const ITERATIONS: u32 = 20;

/// The operations of the matrix, each with fixed work: `PageRank` runs its iterations
/// whatever its change (`tol` 0), so that every cell of a series does the same work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Op {
    /// `PageRank`, f64, damping 0.85, every pair counts 1.
    Pagerank,
    /// The same with f32 state.
    Pagerank32,
    /// Weak components.
    Wcc,
    /// Core numbers.
    Kcore,
    /// Triangles and clustering coefficients.
    Triangles,
    /// Strong components, of a directed graph.
    Strong,
    /// Degrees.
    Degrees,
    /// Communities, with their defaults: one iteration.
    Communities,
}

impl Op {
    /// Whether the operation iterates a set number of times: its result depends on it.
    #[must_use]
    pub fn iterates(self) -> bool {
        matches!(self, Self::Pagerank | Self::Pagerank32)
    }

    fn operation(self, iterations: u32) -> Call {
        let fixed = || {
            vec![
                ("tol", Arg::Real(0.0)),
                ("max_iter", Arg::Count(iterations)),
            ]
        };
        let (name, given) = match self {
            Self::Pagerank => ("pagerank", fixed()),
            Self::Pagerank32 => {
                let mut given = fixed();
                given.push(("precision", Arg::Choice("low")));
                ("pagerank", given)
            }
            Self::Wcc => ("components", Vec::new()),
            Self::Kcore => ("kcore", Vec::new()),
            Self::Triangles => ("triangles", Vec::new()),
            Self::Strong => ("components", vec![("strong", Arg::Bool(true))]),
            Self::Degrees => ("degrees", Vec::new()),
            Self::Communities => ("communities", Vec::new()),
        };
        everygraph_engine::call(name, given).expect("an operation of the registry")
    }
}

/// A regime to force, as the plan document names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum Forced {
    /// [`Regime::InMemory`].
    InMemory,
    /// [`Regime::Mapped`].
    Mapped,
    /// [`Regime::Streamed`].
    Streamed,
}

impl Forced {
    fn regime(self) -> Regime {
        match self {
            Self::InMemory => Regime::InMemory,
            Self::Mapped => Regime::Mapped,
            Self::Streamed => Regime::Streamed,
        }
    }
}

/// A read mode to force on a streamed plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Read {
    /// Positional reads through the page cache.
    Buffered,
    /// Positional reads that bypass the page cache, where the platform can.
    Direct,
    /// Reads from the memory map.
    Map,
}

impl Read {
    fn mode(self) -> ReadMode {
        match self {
            Self::Buffered => ReadMode::Buffered,
            Self::Direct => ReadMode::Direct,
            Self::Map => ReadMode::Mapped,
        }
    }
}

/// One cell.
#[derive(Clone, Debug)]
pub struct Cell {
    /// The `.eg` file.
    pub graph: PathBuf,
    /// The operation.
    pub op: Op,
    /// The iterations of an operation that [iterates](Op::iterates).
    pub iterations: u32,
    /// The budget; `None`: the planner's default.
    pub memory: Option<u64>,
    /// The most threads; `None`: the planner's choice.
    pub threads: Option<NonZeroUsize>,
    /// A regime forced instead of the planner's choice.
    pub regime: Option<Forced>,
    /// A read mode forced on a streamed plan instead of the planner's choice.
    pub read: Option<Read>,
    /// The slow drive: bytes per second for a streamed plan's positional reads.
    pub read_rate: Option<u64>,
    /// Every run starts with the graph file out of the page cache ([`run()`]).
    pub cold: bool,
    /// The memory limit that the cell plans under, whatever limit its process runs
    /// under: a tight-limit run keeps the plan of the cell's first run, whose limit was
    /// its budget, under a limit below it. `None`: the limit of the process.
    pub plan_limit: Option<u64>,
    /// Records the peaks of what the ledger and the page backend hold, by a thread that
    /// wakes every millisecond: not for a cell whose seconds are a result.
    pub held_peaks: bool,
    /// Runs in the process, each timed and hashed.
    pub repetitions: u32,
}

/// The graph file, opened under the budget as the Python package opens it
/// (`everygraph_host`), with what the planner reads of it and of the machine.
struct Opened {
    file: GraphFile<MmapSource>,
    facts: GraphFacts,
    machine: Machine,
}

fn fail(what: &str, path: &Path) -> impl Fn(&dyn std::fmt::Display) -> String {
    let at = format!("{what} {}", path.display());
    move |e| format!("{at}: {e}")
}

/// The file at `path`, held open, and the commit that it is now, memory-mapped.
fn map(path: &Path) -> Result<(File, Container<MmapSource>), String> {
    everygraph_host::map(path).map_err(|e| match e {
        MapError::Io(e) => fail("cannot open", path)(&e),
        MapError::Container(e) => fail("cannot read", path)(&e),
    })
}

/// The graph file at `path`, its committed part memory-mapped, opened under `memory`.
pub(crate) fn open_graph(path: &Path, memory: &Memory) -> Result<Graph<MmapSource>, String> {
    let (_, file) = map(path)?;
    Graph::of(file, memory).map_err(|e| fail("cannot open", path)(&e))
}

fn open(path: &Path, memory: &Memory) -> Result<Opened, String> {
    let (on, file) = map(path)?;
    let file =
        GraphFile::open(file, Some((path.to_path_buf(), on)), memory).map_err(|e| match e {
            FileError::Open(e) => fail("cannot open", path)(&e),
            FileError::Io(e) => fail("cannot read", path)(&e),
        })?;
    let facts = GraphFacts {
        stored: file.stream().map(|s| planner::Stored::of(s)),
        ..file.facts().clone()
    };
    Ok(Opened {
        machine: everygraph_host::machine(path.parent()),
        file,
        facts,
    })
}

fn request(
    memory: Option<u64>,
    threads: Option<NonZeroUsize>,
    regime: Option<Forced>,
    read: Option<Read>,
) -> Request {
    Request {
        memory: memory.map(|m| (m, Origin::Argument)),
        threads: threads.map(|t| (t, Origin::Argument)),
        force: Force {
            regime: regime.map(Forced::regime),
            read_mode: read.map(Read::mode),
            ..Force::default()
        },
        ..Request::default()
    }
}

/// The refusal of `op` in a record: its class, its message and its smallest budget.
fn refusal_json(r: &planner::Refusal, op: &Call) -> Value {
    json!({
        "error": r.error,
        "message": refused_document(r, PythonCall::Call(op))["message"],
        "smallest_budget_bytes": r.shortfall.as_ref().and_then(|s| s.smallest_budget_bytes),
    })
}

/// The words of a run's error, from the host's catalogue.
fn error_words(e: &RunError, op: &Call) -> String {
    match e {
        RunError::Unsupported(c) => message::cannot(*c).to_owned(),
        RunError::Refused(r) => {
            let document = refused_document(r, PythonCall::Call(op));
            let text = |key: &str| document[key].as_str().unwrap_or_default().to_owned();
            format!("{} {}", text("message"), text("why"))
        }
        other => other.to_string(),
    }
}

/// SHA-256 of a result: each column's name, then its values as little-endian words.
fn hash(output: &Table) -> String {
    fn words<T: Copy, const N: usize>(
        h: &mut Sha256,
        values: &NodeArray<T>,
        le: impl Fn(T) -> [u8; N],
    ) {
        for s in values.segments() {
            s.iter().for_each(|&v| h.update(le(v)));
        }
    }
    let mut h = Sha256::new();
    for (spec, column, _) in output.columns() {
        h.update(spec.name.as_bytes());
        h.update([0]);
        match column {
            Column::Node(v) | Column::U32(v) => words(&mut h, v, u32::to_le_bytes),
            Column::U64(v) => words(&mut h, v, u64::to_le_bytes),
            Column::I64(v) => words(&mut h, v, i64::to_le_bytes),
            Column::F64(v) => words(&mut h, v, |x| x.to_bits().to_le_bytes()),
            Column::F32(v) => words(&mut h, v, |x| x.to_bits().to_le_bytes()),
            Column::Bool(v) => words(&mut h, v, |x| [u8::from(x)]),
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The process's peak as its system counts it (`everygraph_io::process_peak`: resident
/// memory on Linux and macOS, commit charge on Windows), beside the ledger's peak of the
/// record; and on Linux its page tables now (`VmPTE`).
fn process() -> Value {
    let peak = everygraph_io::process_peak();
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kv = crate::harness::procfs::parse_meminfo(&status);
    json!({
        "peak_kind": peak.map(|p| p.kind.name()),
        "peak_bytes": peak.map(|p| p.bytes),
        "page_tables_bytes": kv.get("VmPTE"),
    })
}

/// The file at `path` dropped from the page cache: the start of a cold run, made while
/// no page of it is mapped by this process. With the bytes of the file that the page
/// cache still holds (`None` where the system does not say), or why the file could not
/// be dropped.
fn dropped(path: &Path) -> Result<Option<u64>, String> {
    let left = cache::evict(path).and_then(|()| {
        let file = File::open(path).map_err(|e| fail("cannot open", path)(&e))?;
        let len = file
            .metadata()
            .map_err(|e| fail("cannot read", path)(&e))?
            .len();
        let whole = FileRange::new(&file, 0..len).map_err(|e| fail("cannot read", path)(&e))?;
        Ok(whole.cached_bytes())
    });
    let said = match &left {
        Ok(Some(bytes)) => format!("cold start: {bytes} bytes of the file cached"),
        Ok(None) => "cold start: the system does not say what is cached".to_owned(),
        Err(e) => format!("not a cold start: {e}"),
    };
    // A cell killed for memory prints no record; its row keeps the end of its stderr.
    let _ = writeln!(std::io::stderr(), "{said}");
    left
}

/// How cold the runs of a file started, from what [`dropped`] left of it each time.
fn cache(path: &Path, left: Vec<Result<Option<u64>, String>>) -> Value {
    match left.into_iter().collect::<Result<Vec<_>, _>>() {
        Ok(resident) => json!({
            "evicted": true,
            "file_bytes": std::fs::metadata(path).map(|m| m.len()).ok(),
            "resident_bytes": resident,
        }),
        Err(e) => json!({"evicted": false, "error": e}),
    }
}

/// The file at `path` dropped from the page cache, as a cold cell starts, and how cold
/// that left it, as the cell records it (`cache`): the start of a cold run of a command
/// that does not drop its file itself (a build).
#[must_use]
pub fn evicted(path: &Path) -> Value {
    cache(path, vec![dropped(path)])
}

/// Runs `cell` and returns its record (`bench/README.md`, "The validation matrix").
///
/// A cold cell (`cold`) drops the file from the page cache (`dropped`) before it opens
/// it, so that it plans as a cold process does (the planner reads what is cached), and
/// again before each further run, with its map closed: the run's group is the first to
/// read the file, and the kernel charges the page cache's index of a file to that group
/// (ADR 0030). The record says how much of the file was still cached each time. On the slow drive (`read_rate`) only positional reads go
/// through the rate limiter: mapped reads cannot be slowed from user space without
/// copying the file into anonymous memory, which the budget would then count; a cold
/// mapped run reads from the drive at the drive's own speed.
///
/// # Errors
///
/// The graph file cannot be opened or read; the threads cannot start; the kernel failed;
/// two repetitions gave different results.
pub fn run(cell: &Cell) -> Result<Value, String> {
    let start = everygraph_host::kernel_json();
    let opened_under = Memory::from(Arc::new(budget(cell.memory.unwrap_or(u64::MAX))));
    let mut left = Vec::new();
    if cell.cold {
        left.push(dropped(&cell.graph));
    }
    let mut g = open(&cell.graph, &opened_under)?;
    if let Some(limit) = cell.plan_limit {
        g.machine = limited(g.machine, limit, own(&g.machine));
    }
    let op = cell.op.operation(cell.iterations);
    let mut record = json!({
        "graph": cell.graph.display().to_string(),
        "op": op.name(),
        "iterations": cell.op.iterates().then_some(cell.iterations),
        "nodes": g.file.graph().nodes(),
        "edges": g.file.graph().edges(),
        "directed": g.file.graph().directed(),
        "asked": {
            "memory_bytes": cell.memory,
            "threads": cell.threads,
            "regime": cell.regime.map(|r| regime_name(r.regime())),
            "read": cell.read.map(|r| format!("{r:?}").to_lowercase()),
            "read_rate": cell.read_rate,
            "cold": cell.cold,
            "plan_limit": cell.plan_limit,
        },
        "machine": {
            "available_bytes": g.machine.memory.map(|m| m.available()),
            "total_bytes": g.machine.memory.map(|m| m.total()),
        },
        "system": everygraph_host::system_json(&cell.graph, None, g.machine.pages.page),
        "kernel": {"start": start, "end": null},
    });
    let plan = match planner::plan(
        &op,
        &g.facts,
        &g.machine,
        &request(cell.memory, cell.threads, cell.regime, cell.read),
    ) {
        Ok(p) => p,
        Err(r) => {
            record["status"] = json!("usage");
            record["refusal"] = refusal_json(&r, &op);
            return Ok(record);
        }
    };
    record["budget_bytes"] = json!(plan.budget());
    record["regime"] = json!(regime_name(plan.regime()));
    record["threads"] = json!(plan.threads());
    record["estimated_peak_bytes"] = json!(plan.peak_bytes());
    record["reserve"] = reserve::terms(plan.threads().get(), plan.files(), plan.reserve());
    record["bounded"] = json!(plan.bounded());
    if let Some(r) = plan.refusal() {
        record["status"] = json!(if r.error == "Unsupported" {
            "unsupported"
        } else {
            "refused"
        });
        record["refusal"] = refusal_json(r, &op);
        return Ok(record);
    }
    let (mut seconds, mut hashes) = (Vec::new(), Vec::new());
    let (mut ledger, mut peaks) = (0_u64, cell.held_peaks.then(HeldPeaks::default));
    let mut traffic = Traffic::default();
    for repetition in 0..cell.repetitions.max(1) {
        if cell.cold && repetition > 0 {
            drop(g);
            left.push(dropped(&cell.graph));
            g = open(&cell.graph, &opened_under)?;
        }
        let graph = g.file.graph();
        let data = graph
            .data()
            .map_err(|e| fail("cannot read", &cell.graph)(&e))?;
        // A graph opened from a file always has its data part there.
        let part = g
            .file
            .stream()
            .ok_or_else(|| format!("{}: no data part in the file", cell.graph.display()))?;
        let throttled = Throttled::new(part, cell.read_rate);
        let inn = match graph.in_index() {
            Some(_) => Some(
                graph
                    .in_data()
                    .map_err(|e| fail("cannot read", &cell.graph)(&e))?,
            ),
            None => None,
        };
        let lists = FileAdjacency {
            file: graph.container(),
            index: graph.index(),
            data: data.data_part(),
            stream: Some(&throttled),
            inn: graph
                .in_index()
                .zip(inn.as_ref())
                .map(|(i, d)| (i, d.data_part())),
            events: [None, None],
            pairs: None,
            directed: graph.directed(),
        };
        // The ledger of a process of the plan's budget, which holds the open graph's
        // indexes as the plan counts them.
        let root = planner::process_ledger(plan.budget(), everygraph_io::PAGES)
            .and_then(|root| {
                root.try_reserve("the open graph", MemoryKind::Anonymous, g.facts.held)?;
                Ok(root)
            })
            .map_err(|e| e.to_string())?;
        let mut session = Session::new();
        let grant = match plan.admit(&root, &mut session) {
            Ok(grant) => grant,
            Err(refused) => {
                record["status"] = json!("refused");
                let refusal = refused.refusal();
                record["refusal"] = refusal.map_or(Value::Null, |r| refusal_json(r, &op));
                return Ok(record);
            }
        };
        let memory = grant.memory();
        // What the ledger holds beside the run's own budget, still unused: the open graph.
        let beside = grant.peak();
        let ledger_now = || beside + grant.budget().used();
        let mut run = || {
            let started = Instant::now();
            let output = run::execute(grant.plan(), &lists, &memory, &mut session, &|_| {}, None);
            (output, started.elapsed().as_secs_f64())
        };
        let (output, took) = match &mut peaks {
            Some(peaks) => with_held_peaks(peaks, ledger_now, run),
            None => run(),
        };
        seconds.push(took);
        let output = match output {
            Ok(o) => o,
            Err(e) => {
                record["status"] = json!("error");
                record["error"] = json!(error_words(&e, &op));
                return Ok(record);
            }
        };
        record["read_mode"] = json!(output.run.read_mode.map(ReadMode::name));
        hashes.push(hash(&output));
        // What the kernel holds at the end of the run, its maps and its result still
        // held: a run too short for its parent's samples has it too.
        record["kernel"]["end"] = everygraph_host::kernel_json();
        ledger = ledger.max(grant.peak());
        traffic += throttled.traffic();
    }
    if hashes.windows(2).any(|w| w[0] != w[1]) {
        return Err(format!(
            "the repetitions gave different results: {hashes:?}"
        ));
    }
    record["status"] = json!("ok");
    record["hash"] = json!(hashes[0]);
    record["seconds_all"] = json!(seconds);
    record["ledger_peak_bytes"] = json!(ledger);
    record["held_peak_bytes"] = json!(peaks.map(|p| p.held));
    record["kept_peak_bytes"] = json!(peaks.map(|p| p.kept));
    record["read"] = json!({
        "bytes": traffic.bytes,
        "reads": traffic.reads,
        "seconds": traffic.seconds,
        "rate": traffic.rate(),
    });
    if cell.cold {
        record["cache"] = cache(&cell.graph, left);
        record["cache"]["part_bytes"] = json!(
            g.file
                .stream()
                .map(|p| p.stream(ReadMode::Buffered).0.len())
        );
    }
    record["process"] = process();
    Ok(record)
}

/// The most bytes counted while a run went.
#[derive(Clone, Copy, Debug, Default)]
struct HeldPeaks {
    /// What is reserved in the root, and the freed blocks that the page backend kept, at
    /// one moment.
    held: u64,
    /// The kept blocks alone.
    kept: u64,
}

/// What `run` returns; raises `peaks` to what is held while it runs, the ledger as
/// `ledger` reads it: sampled every millisecond and at its end.
fn with_held_peaks<R>(
    peaks: &mut HeldPeaks,
    ledger: impl Fn() -> u64 + Sync,
    run: impl FnOnce() -> R,
) -> R {
    /// Ends the sampler, also when the run panics: the scope waits for it.
    struct Ended<'a>(&'a AtomicBool);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            loop {
                let last = done.load(Relaxed);
                let kept = everygraph_io::kept_blocks();
                peaks.held = peaks.held.max(ledger() + kept);
                peaks.kept = peaks.kept.max(kept);
                if last {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let _ended = Ended(&done);
        run()
    })
}

/// The budget of a run: its large buffers on pages of their own, as the Python package
/// gives them (ADR 0031).
pub(crate) fn budget(limit: u64) -> Budget {
    Budget::new(limit).with_pages(everygraph_io::PAGES)
}

/// What one plan of a sweep says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Point {
    budget: u64,
    fits: bool,
    regime: Regime,
    threads: usize,
    peak: u64,
    read: u64,
}

impl Point {
    /// What the planner chose: a switch is a change of it.
    fn choice(self) -> (Regime, usize, bool) {
        (self.regime, self.threads, self.fits)
    }
}

/// What the process holds of its own memory limit, as the probe counts it (the anonymous
/// and kernel memory of its control group); 0 with no limit.
fn own(machine: &Machine) -> u64 {
    machine
        .memory
        .and_then(|m| Some(m.limit?.saturating_sub(m.limit_available?)))
        .unwrap_or(0)
}

/// `machine` as a process sees it whose memory limit is `limit` bytes, of which it holds
/// `own`. The limit moves the planner's regime: the page cache beside the run is what
/// the limit leaves (M of ADR 0031).
fn limited(mut machine: Machine, limit: u64, own: u64) -> Machine {
    if let Some(m) = machine.memory {
        machine.memory = Some(SystemMemory::new(
            m.machine_total,
            m.machine_available,
            Some(limit),
            Some(limit.saturating_sub(own)),
        ));
    }
    machine
}

/// How a sweep plans: an operation on a graph, on at most `threads` threads, on the
/// machine as a cell's process sees it.
struct Planner<'a> {
    op: &'a Call,
    g: &'a Opened,
    threads: Option<NonZeroUsize>,
    /// `(slack, own)`: plan each budget as a process whose memory limit is the budget
    /// plus `slack`, rounded up to a page, of which it holds `own` already, as
    /// `tools/matrix.py` runs a cell under `MemoryMax`.
    limited: Option<(u64, u64)>,
}

impl Planner<'_> {
    fn machine(&self, budget: u64) -> Machine {
        let machine = self.g.machine;
        let Some((slack, own)) = self.limited else {
            return machine;
        };
        let page = machine.pages.page.max(1);
        let limit = budget
            .saturating_add(slack)
            .div_ceil(page)
            .saturating_mul(page);
        limited(machine, limit, own)
    }

    fn plan(&self, facts: &GraphFacts, budget: u64, regime: Option<Forced>) -> Option<Plan> {
        let asked = request(Some(budget), self.threads, regime, None);
        planner::plan(self.op, facts, &self.machine(budget), &asked).ok()
    }

    fn fits(&self, facts: &GraphFacts, budget: u64, regime: Option<Forced>) -> bool {
        self.plan(facts, budget, regime).is_some_and(|p| p.fits())
    }

    fn point(&self, budget: u64) -> Option<Point> {
        let p = self.plan(&self.g.facts, budget, None)?;
        let read = p
            .phases()
            .iter()
            .filter_map(|ph| ph.bytes_read.map(|e| e.value))
            .sum();
        Some(Point {
            budget,
            fits: p.fits(),
            regime: p.regime(),
            threads: p.threads().get(),
            peak: p.peak_bytes(),
            read,
        })
    }

    /// The smallest budget that works, by the refusal at a budget of 1 byte (P-14); of an
    /// operation that counts what it needs on the way, the one that is enough whatever it
    /// counts. Or that refusal, when it names none.
    fn smallest(&self, facts: &GraphFacts, regime: Option<Forced>) -> Result<u64, Value> {
        let asked = request(Some(1), self.threads, regime, None);
        match planner::plan(self.op, facts, &self.g.machine, &asked) {
            Err(r) => Err(refusal_json(&r, self.op)),
            Ok(p) => {
                let refusal = p.refusal();
                let enough = |r: &Refusal| {
                    let mut ways = r.ways_forward.iter();
                    let way = ways.find(|w| matches!(w.note, WayNote::Enough(_)));
                    way?.needs_bytes
                };
                refusal
                    .and_then(|r| {
                        let smallest = r.shortfall.as_ref()?.smallest_budget_bytes;
                        smallest.or_else(|| enough(r))
                    })
                    .ok_or_else(|| refusal.map_or(Value::Null, |r| refusal_json(r, self.op)))
            }
        }
    }

    /// Whether [`smallest`](Self::smallest) is exact: an operation that is decided at a
    /// checkpoint runs in less when it counts less there.
    fn exact(&self) -> bool {
        self.op.entry().checkpoint.is_none()
    }

    /// What is wrong with `smallest` as that budget of the plan: it does not
    /// fit, or it is [`exact`](Self::exact) and one byte less fits.
    fn inexact(&self, smallest: u64, regime: Option<Forced>) -> Option<&'static str> {
        if !self.fits(&self.g.facts, smallest, regime) {
            Some("the smallest budget a refusal names does not fit")
        } else if self.exact() && self.fits(&self.g.facts, smallest - 1, regime) {
            Some("a budget below the smallest a refusal names fits")
        } else {
            None
        }
    }

    /// The exact budget where the choice of `a` changes on the way to `z`, a larger
    /// budget of another choice: the smallest above `a` whose choice is not `a`'s.
    fn change(&self, a: Point, z: Point) -> u64 {
        let (mut low, mut high) = (a.budget, z.budget);
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if self.point(mid).is_some_and(|m| m.choice() == a.choice()) {
                low = mid;
            } else {
                high = mid;
            }
        }
        high
    }
}

/// Two views of `g` (ADR 0010) as the planner sees them: masks over the open file, whose
/// indexes stay held and whose data part they read, one of half the entries (an edge
/// filter), one of half the nodes and a quarter of the entries (a node filter). Each
/// keeps the longest list, the most a view's can be, and the largest component, a bound
/// of a view's; the levels of a search do not carry to a sub-graph.
fn views(g: &GraphFacts) -> [(&'static str, GraphFacts); 2] {
    let view = |node_share: u32, entry_share: u64| {
        let mut v = GraphFacts {
            nodes: g.nodes / node_share,
            edges: g.edges / entry_share,
            entries: g.entries / entry_share,
            kept: false,
            ..g.clone()
        };
        v.hints.levels = None;
        v
    };
    [("edge view", view(1, 2)), ("node view", view(2, 4))]
}

/// One threshold of a sweep: a budget where the planner's choice changes, with the plan
/// there. A cell runs at it when `at`, and one byte below it, refused, when `below`.
fn threshold(name: String, role: &str, q: &Point, below: bool, at: bool) -> Value {
    json!({"name": name, "role": role, "bytes": q.budget, "below": below, "at": at,
           "regime": regime_name(q.regime), "threads": q.threads})
}

/// The forced regime of `r`.
fn forced(r: Regime) -> Forced {
    match r {
        Regime::InMemory => Forced::InMemory,
        Regime::Mapped => Forced::Mapped,
        Regime::Streamed => Forced::Streamed,
    }
}

/// Plans `op` on `graph` at budgets 1% apart, from the smallest that fits to twice the
/// smallest that runs in memory (or the machine's memory, if lower), with the
/// `iterations` of the cells it places (the plan's time counts its passes), and checks each
/// step: a plan that fits still fits at a larger budget, its peak stays within its
/// budget and the bytes it reads do not grow. With `limited`, each budget is planned as
/// a cell's process sees it under a memory limit of the budget plus `limited` bytes.
///
/// Returns the smallest budget, the in-memory need and the thresholds, each with the
/// plan there: the smallest budget of the chosen plan and of each regime forced, each
/// checked to be exact (it fits, one byte less does not) when `op` has no checkpoint; of each regime the chosen plan
/// changes to, the change on the fewest threads and the one on the most, each found to
/// the byte and checked to be where the named plan starts; and at the change into memory
/// on the most threads, the in-memory plan and the regime it changes from, both forced.
/// Checks too that a view's estimate needs no more than its parent's: no larger smallest
/// budget, and it fits at every budget where its parent fits. Returns every violation,
/// and as findings the steps where the thread count falls.
///
/// # Errors
///
/// The graph file cannot be opened.
pub fn sweep(
    graph: &Path,
    op: Op,
    iterations: u32,
    threads: Option<NonZeroUsize>,
    limited: Option<u64>,
) -> Result<Value, String> {
    let g = open(graph, &Memory::from(Arc::new(budget(u64::MAX))))?;
    let iterated = op.iterates().then_some(iterations);
    let op = op.operation(iterations);
    let ceiling = g.machine.memory.map_or(u64::MAX, |m| m.total());
    // About what a cell holds when it plans, having opened the same graph alike.
    let own = own(&g.machine);
    let p = Planner {
        op: &op,
        g: &g,
        threads,
        limited: limited.map(|slack| (slack, own)),
    };
    let mut record = json!({
        "graph": graph.display().to_string(),
        "op": op.name(),
        "iterations": iterated,
        "limited": limited.map(|slack| json!({"slack_bytes": slack, "own_bytes": own})),
    });
    // A smallest budget above this machine's memory names a larger machine (P-15).
    let smallest = match p.smallest(&g.facts, None) {
        Ok(s) if s <= ceiling => s,
        Ok(s) => {
            record["refusal"] = json!({"smallest_budget_bytes": s, "beyond_machine": true});
            return Ok(record);
        }
        Err(refusal) => {
            record["refusal"] = refusal;
            return Ok(record);
        }
    };
    let mut points = Vec::new();
    let mut b = smallest;
    let mut in_memory = None;
    while let Some(pt) = p.point(b.min(ceiling)) {
        if in_memory.is_none() && pt.fits && pt.regime == Regime::InMemory {
            in_memory = Some(b);
        }
        points.push(pt);
        let end = in_memory.map_or(ceiling, |m| m.saturating_mul(2).min(ceiling));
        if b >= end {
            break;
        }
        b = (b + b.div_ceil(100)).min(end);
    }
    let mut violations = Vec::new();
    if let Some(what) = p.inexact(smallest, None) {
        violations.push(json!({"from": smallest, "to": smallest, "what": what}));
    }
    // Every change of the chosen plan, to the byte, with the plan below it and the plan at
    // it. Where one thread's step is under the 1% between two points, the changes between
    // them are found one after the other.
    let mut changes: Vec<(Point, Point)> = Vec::new();
    let mut findings = Vec::new();
    for w in points.windows(2) {
        let (mut a, z) = (w[0], w[1]);
        let mut bad =
            |what: &str| violations.push(json!({"from": a.budget, "to": z.budget, "what": what}));
        if a.fits && !z.fits {
            bad("a plan that fits is refused at a larger budget");
        }
        if a.fits && z.fits && z.threads < a.threads {
            findings.push(json!({"from": a.budget, "to": z.budget, "what": format!(
                "the thread count falls from {} to {} as the budget grows", a.threads, z.threads)}));
        }
        if a.fits && z.fits && z.read > a.read {
            bad("the bytes read grow with the budget");
        }
        while a.choice() != z.choice() {
            let Some(q) = p.point(p.change(a, z)) else {
                break;
            };
            changes.push((a, q));
            a = q;
        }
    }
    let most = points
        .iter()
        .chain(changes.iter().map(|c| &c.1))
        .filter(|q| q.fits)
        .map(|q| q.threads)
        .max();
    // Where the chosen plan changes regime or first takes its most threads; its smallest
    // budget first. Of each regime, the change to it on the fewest threads and the one on
    // the most: between them the plans differ in their thread count only, whose part of
    // the estimate grows by the same bytes with each thread.
    let candidates: Vec<Point> = points
        .first()
        .copied()
        .into_iter()
        .chain(changes.iter().filter_map(|&(below, q)| {
            let more = Some(q.threads) == most && below.threads != q.threads;
            (q.fits && (below.regime != q.regime || more)).then_some(q)
        }))
        .collect();
    let mut chosen: Vec<Point> = Vec::new();
    for r in [Regime::InMemory, Regime::Mapped, Regime::Streamed] {
        let of = || candidates.iter().copied().filter(|q| q.regime == r);
        let ends = [
            of().min_by_key(|q| (q.threads, q.budget)),
            of().max_by_key(|q| (q.threads, std::cmp::Reverse(q.budget))),
        ];
        for end in ends.into_iter().flatten() {
            if !chosen.contains(&end) {
                chosen.push(end);
            }
        }
    }
    chosen.sort_by_key(|q| q.budget);
    let mut thresholds = Vec::new();
    for q in &chosen {
        let name = if q.budget == smallest {
            "smallest".to_owned()
        } else {
            format!("{} on {} threads", regime_name(q.regime), q.threads)
        };
        let at_smallest = q.budget == smallest;
        let below = at_smallest && p.exact();
        thresholds.push(threshold(name, "chosen", q, below, true));
        // The plan at a threshold is the one it names; one byte below, another.
        let named = |b: u64| p.point(b).is_some_and(|o| o.choice() == q.choice());
        if !named(q.budget) || (!at_smallest && named(q.budget - 1)) {
            violations.push(json!({"from": q.budget - 1, "to": q.budget,
                "what": "the plan at a threshold is not the one it names, or is one byte below"}));
        }
    }
    let forced_point = |r: Forced, budget: u64| {
        let plan = p.plan(&g.facts, budget, Some(r))?;
        Some(Point {
            budget,
            fits: plan.fits(),
            regime: r.regime(),
            threads: plan.threads().get(),
            peak: plan.peak_bytes(),
            read: 0,
        })
    };
    for r in [Forced::InMemory, Forced::Mapped, Forced::Streamed] {
        let name = regime_name(r.regime());
        let Some(s) = p.smallest(&g.facts, Some(r)).ok().filter(|&s| s <= ceiling) else {
            continue;
        };
        if let Some(what) = p.inexact(s, Some(r)) {
            let what = format!("{what} ({name} forced)");
            violations.push(json!({"from": s, "to": s, "what": what}));
        }
        // A chosen threshold at the same budget in this regime runs the same plan.
        let same = chosen
            .iter()
            .any(|q| q.budget == s && q.regime == r.regime());
        if let Some(q) = forced_point(r, s) {
            let role = format!("forced:{name}");
            thresholds.push(threshold("smallest".into(), &role, &q, p.exact(), !same));
        }
    }
    // At the change into memory on the most threads, the regime it changes from runs at
    // the largest budget the planner gives it, where a stream's readers have their widest
    // window; and the in-memory plan, forced, since a process's own memory decides which
    // of the two the chosen plan is.
    let into_memory = changes
        .iter()
        .filter(|(below, q)| q.fits && q.regime == Regime::InMemory && below.regime != q.regime)
        .max_by_key(|(_, q)| (q.threads, std::cmp::Reverse(q.budget)));
    if let Some(&(below, q)) = into_memory {
        for r in [Forced::InMemory, forced(below.regime)] {
            if let Some(f) = forced_point(r, q.budget) {
                let name = format!("into memory on {} threads", q.threads);
                let role = format!("forced:{}", regime_name(r.regime()));
                thresholds.push(threshold(name, &role, &f, false, true));
            }
        }
    }
    for q in points.iter().filter(|q| q.fits && q.peak > q.budget) {
        violations.push(json!({"from": q.budget, "to": q.budget, "what": "the estimated peak is above the budget"}));
    }
    let mut view_violations = Vec::new();
    for (name, v) in views(&g.facts) {
        match p.smallest(&v, None) {
            Ok(s) if s > smallest => view_violations.push(json!({"view": name,
                "from": smallest, "to": s, "what": "its smallest budget is above its parent's"})),
            Ok(_) => {}
            Err(refusal) => view_violations.push(json!({"view": name, "from": smallest,
                "to": null, "what": format!("it names no smallest budget: {refusal}")})),
        }
        if let Some(q) = points
            .iter()
            .find(|q| q.fits && !p.fits(&v, q.budget, None))
        {
            view_violations.push(json!({"view": name, "from": q.budget, "to": q.budget,
                "what": "it does not fit where its parent fits"}));
        }
    }
    record["smallest_bytes"] = json!(smallest);
    record["in_memory_bytes"] = json!(in_memory);
    record["machine_bytes"] = json!(g.machine.memory.map(|m| m.total()));
    record["steps"] = json!(points.len());
    record["thresholds"] = json!(thresholds);
    record["violations"] = json!(violations);
    record["view_violations"] = json!(view_violations);
    record["findings"] = json!(findings);
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::{HeldPeaks, SystemMemory, limited, own, with_held_peaks};

    /// A process under a limit sees as available what the limit leaves beside what it
    /// holds of it already, and the planner's regime follows that figure (M of ADR
    /// 0031): a second run that plans as under the first run's limit takes off what it
    /// holds of its own.
    #[test]
    fn a_limited_machine_has_available_what_its_limit_leaves_beside_the_process() {
        let mut machine = everygraph_host::machine(None);
        machine.memory = Some(SystemMemory::new(1000, 900, Some(500), Some(350)));
        assert_eq!(own(&machine), 150);
        let seen = limited(machine, 400, own(&machine))
            .memory
            .expect("a memory figure");
        assert_eq!((seen.limit, seen.limit_available), (Some(400), Some(250)));
        assert_eq!((seen.machine_total, seen.machine_available), (1000, 900));
    }

    /// The bytes of a buffer freed during the run are in its peaks, beside the ledger's:
    /// the page backend keeps the buffer, still there at the run's end.
    #[test]
    fn the_peaks_of_a_run_hold_the_buffers_it_freed() {
        const BYTES: usize = 64 << 20;
        let mut peaks = HeldPeaks::default();
        let len = with_held_peaks(
            &mut peaks,
            || 7,
            || {
                let mut buffer: Vec<u8, _> = Vec::new_in(everygraph_io::PAGES.allocator());
                buffer.try_reserve_exact(BYTES).expect("the memory");
                buffer.capacity()
            },
        );
        assert!(len >= BYTES);
        assert!(!cfg!(unix) || peaks.kept >= BYTES as u64, "{peaks:?}");
        assert!(peaks.held >= peaks.kept + 7, "{peaks:?}");
    }

    /// A run that panics ends with its panic: a sampler that went on would hold the cell
    /// until its timeout, and the crash would read as a slow run.
    #[test]
    #[should_panic(expected = "a kernel's crash")]
    fn a_run_that_panics_ends_its_sampler() {
        with_held_peaks(
            &mut HeldPeaks::default(),
            || 0,
            || panic!("a kernel's crash"),
        );
    }
}
