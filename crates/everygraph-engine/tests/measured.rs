// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a run measures (`docs/ux-contract.md` P-20): a streamed `PageRank` and a streamed
//! components run report the passes their kernel made, the bytes their stream read —
//! the bytes their source served —, the time their readers waited, their processor time
//! and their fixed cost. The facts are kept with the result, and the plan that serves
//! the result shows them in its document, valid against the plan schema, and in its
//! text.
//!
//! The times come from a fake clock that counts its readings, so the tests assert what
//! is counted, never how long anything took: the clock is read twice per read of the
//! stream and, on each thread of the run's pool, twice per run, never per list. With
//! the native clock, a stream of a file in either read mode reads the bytes the same run
//! reads from memory; the read modes job of `ci.yml` runs this file on macOS, Windows
//! and Linux aarch64.

#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code: small graphs, and files for the streamed source"
)]

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{
    ByteSource, Clock, Memory, MemorySource, NoDirect, ReadError, ReadMode, ReadModes, Rounding,
    Storage,
};
use everygraph_engine::call;
use everygraph_engine::planner::{self, Force, GraphFacts, Machine, Origin, Regime, Request};
use everygraph_engine::run::{self, Call, FileAdjacency, RunFacts, Session, Table, execute};
use everygraph_fixtures::file;
use everygraph_format::adjacency::{AdjacencyIndex, DegreeProfile};
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_io::{CallClock, FileRange};
use everygraph_kernels::operation::{Fact, Value as Arg};
use serde_json::Value;

mod schema;
use schema::check_schema;

/// Nanoseconds a reading of [`Ticks`] moves its wall time on.
const TICK: u64 = 1_000;
/// Nanoseconds a reading of [`Ticks`] moves its processor time on.
const CPU_TICK: u64 = 7_000;

/// A clock that moves on by a fixed step at each reading, and counts its readings.
#[derive(Default)]
struct Ticks {
    wall: AtomicU64,
    cpu: AtomicU64,
}

impl Clock for Ticks {
    fn now_ns(&self) -> u64 {
        (self.wall.fetch_add(1, Relaxed) + 1) * TICK
    }

    fn thread_cpu_ns(&self) -> Option<u64> {
        Some((self.cpu.fetch_add(1, Relaxed) + 1) * CPU_TICK)
    }
}

/// A data part on a pretend disk: streamed buffered, never in memory, and counting the
/// reads it serves and their bytes, apart from the stream's own count.
struct Disk {
    data: MemorySource<Vec<u8>>,
    reads: AtomicU64,
    bytes: AtomicU64,
}

impl ByteSource for Disk {
    fn len(&self) -> u64 {
        self.data.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.reads.fetch_add(1, Relaxed);
        self.bytes.fetch_add(buf.len() as u64, Relaxed);
        self.data.read_at(offset, buf)
    }
}

impl ReadModes for Disk {
    fn cached_bytes(&self) -> Option<u64> {
        None
    }

    fn direct(&self) -> Result<(), NoDirect> {
        Err(NoDirect::Platform)
    }

    fn stream(&self, _: ReadMode) -> (&(dyn ByteSource + Sync), ReadMode) {
        (self, ReadMode::Buffered)
    }
}

/// Offsets and targets of lists.
type Csr = (Vec<u64>, Vec<u32>);

/// The sorted, distinct, symmetric lists of the undirected edges `edges` of `n` nodes.
fn lists(n: u32, edges: impl IntoIterator<Item = (u32, u32)>) -> Csr {
    let mut adj = vec![Vec::new(); n as usize];
    for (u, v) in edges {
        if u != v {
            adj[u as usize].push(v);
            adj[v as usize].push(u);
        }
    }
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for list in &mut adj {
        list.sort_unstable();
        list.dedup();
        targets.extend_from_slice(list);
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// Three families, each with a data part of several windows: a grid (a road network's
/// shape), a skewed random graph (a social network's), and paths in pieces (many
/// components).
fn graphs() -> Vec<(&'static str, Csr)> {
    let side = 120;
    let grid = lists(
        side * side,
        (0..side * side).flat_map(|v| {
            let right = (v % side + 1 < side).then_some((v, v + 1));
            let down = (v + side < side * side).then_some((v, v + side));
            right.into_iter().chain(down)
        }),
    );
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let n = 6000;
    let skewed = lists(
        n,
        (0..60_000).map(|_| {
            // The product of two uniform draws leans towards low ids.
            let (a, b) = (next() % u64::from(n), next() % u64::from(n));
            (
                (a * b / u64::from(n)) as u32,
                (next() % u64::from(n)) as u32,
            )
        }),
    );
    let pieces = lists(
        20_000,
        (0..20_000_u32).filter(|v| v % 97 != 0).map(|v| (v - 1, v)),
    );
    vec![("grid", grid), ("skewed", skewed), ("pieces", pieces)]
}

/// A graph file read from memory.
type File<'a> = Container<&'a MemorySource<Vec<u8>>>;

/// The bytes of section `name` of `file`.
fn section(file: &File<'_>, name: &str) -> Vec<u8> {
    let s = file.section(name).unwrap();
    let mut bytes = vec![0; s.len() as usize];
    s.read_at(0, &mut bytes).unwrap();
    bytes
}

fn index_of(file: &File<'_>) -> AdjacencyIndex {
    AdjacencyIndex::parse(&section(file, "adjacency.out.index")).unwrap()
}

fn one() -> NonZeroUsize {
    NonZeroUsize::MIN
}

fn machine() -> Machine {
    Machine {
        cores: one(),
        hardware_threads: one(),
        memory: None,
        storage: Some(Storage {
            memory_backed: false,
            free_bytes: Some(1 << 40),
        }),
        pages: Rounding::NONE,
    }
}

fn operations() -> [Call; 2] {
    [
        call("pagerank", vec![("precision", Arg::Choice("full"))]).unwrap(),
        call("components", vec![]).unwrap(),
    ]
}

/// The plan of `op` streamed on one thread at its smallest budget, so that a pass reads
/// its data part in several windows, on the graph of `index` whose data part is `part`,
/// with `kept` saying whether the file serves its result.
fn plan(op: &Call, index: &AdjacencyIndex, part: &dyn ReadModes, kept: bool) -> planner::Plan {
    let graph = GraphFacts {
        stored: Some(planner::Stored::of(part)),
        kept,
        ..GraphFacts::of(
            index,
            &DegreeProfile::of(index),
            Some("graphs/test.eg".into()),
            index.data_bytes(),
            index.entries(),
        )
    };
    let at = |budget| {
        let request = Request {
            memory: Some((budget, Origin::Argument)),
            force: Force {
                regime: Some(Regime::Streamed),
                threads: Some(one()),
                read_mode: Some(ReadMode::Direct),
                ..Force::default()
            },
            ..Request::default()
        };
        planner::plan(op, &graph, &machine(), &request).unwrap()
    };
    let refused = at(1);
    let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
    let smallest = shortfall.smallest_budget_bytes.unwrap();
    let plan = at(smallest);
    assert!(plan.refusal().is_none() && plan.window() as u64 * 4 <= index.data_bytes());
    plan
}

/// Runs the plan of `op` on the graph of `file`, its data part streamed from `part`,
/// timed by `clock`.
fn streamed(op: &Call, file: &File<'_>, part: &dyn ReadModes, clock: &dyn Clock) -> Table {
    let index = index_of(file);
    let data = file.section("adjacency.out.data").unwrap();
    let plan = plan(op, &index, part, false);
    assert_eq!(plan.regime(), Regime::Streamed);
    let lists = FileAdjacency {
        file,
        index: &index,
        data: data.data_part(),
        stream: Some(part),
        inn: None,
        events: [None, None],
        pairs: None,
        directed: false,
    };
    let memory = Memory::unlimited();
    execute(
        &plan,
        &lists,
        &memory,
        &mut Session::new(),
        &|_| {},
        Some(clock),
    )
    .unwrap()
}

#[test]
fn a_streamed_run_reports_what_it_counted_and_its_plan_shows_it() {
    for (name, (offsets, targets)) in graphs() {
        for op in operations() {
            let at = format!("{name}, {}", op.name());
            let source = file::undirected(&offsets, &targets).into_sink();
            let file = Container::open(&source).unwrap();
            let bytes = section(&file, "adjacency.out.data");
            let disk = Disk {
                data: MemorySource::new(bytes.clone()),
                reads: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
            };
            let clock = Ticks::default();
            let table = streamed(&op, &file, &disk, &clock);
            let run = &table.run;
            let (reads, served) = (disk.reads.load(Relaxed), disk.bytes.load(Relaxed));

            // The bytes read are the bytes the source served: every pass reads the data
            // part at least once.
            assert_eq!(run.bytes_read, Some(served), "{at}");
            assert!(served >= bytes.len() as u64, "{at}");
            assert_eq!(run.read_mode, Some(ReadMode::Buffered), "{at}");
            let passes = run.passes.unwrap();
            assert!(passes >= 1, "{at}");
            if let Some(Fact::Count(iterations)) = table.fact("iterations") {
                assert!(passes >= iterations, "{at}: {passes} passes");
            }
            // The clock was read when the first phase began, at the end, and twice per
            // read; on one thread each read waits one step.
            assert_eq!(clock.wall.load(Relaxed), 2 + 2 * reads, "{at}");
            assert_eq!(clock.cpu.load(Relaxed), 2, "{at}");
            assert_eq!(run.read_ns, Some(reads * TICK), "{at}");
            assert_eq!(run.fixed_ns, Some(TICK), "{at}");
            assert_eq!(run.wall_ns, Some((2 + 2 * reads) * TICK), "{at}");
            assert_eq!(run.cpu_ns, Some(CPU_TICK), "{at}");
            let rate = served as f64 * 1e9 / (reads * TICK) as f64;
            assert_eq!(run.read_rate(), Some(rate), "{at}");
            assert_eq!(run.compute_per_gb(), Some(CPU_TICK as f64 / served as f64));

            // Kept with the result, the facts read back as they were.
            let memory = Memory::unlimited();
            let graph = file.graph_identity().unwrap();
            let copy = MemorySource::new(source.as_slice().unwrap().to_vec());
            let mut w = Writer::update(copy).unwrap();
            run::store(
                &mut w,
                &op,
                (graph, false),
                &Provenance::default(),
                &table,
                &memory,
            )
            .unwrap();
            w.commit().unwrap();
            let source = w.into_sink();
            let file = Container::open(&source).unwrap();
            let kept = run::kept(&file, &op, false, table.rows() as u32).unwrap();
            assert_eq!(kept.as_ref(), Some(run), "{at}");

            // The plan that serves the result shows them.
            let plan = plan(&op, &index_of(&file), &disk, true).with_measured(kept);
            let doc: Value = serde_json::from_str(&plan.to_json()).unwrap();
            check_schema("plan:1", &doc);
            let m = &doc["measured"];
            assert_eq!(m["passes"], passes, "{at}");
            assert_eq!(m["bytes_read"], served, "{at}");
            assert_eq!(m["read_bytes_per_second"], rate, "{at}");
            assert_eq!(m["fixed_seconds"], TICK as f64 / 1e9, "{at}");
            assert_eq!(m["elapsed_seconds"], ((2 + 2 * reads) * TICK) as f64 / 1e9);
            assert!(m["compute_seconds_per_gb"].as_f64().unwrap() > 0.0, "{at}");
            assert_eq!(m["changes"], Value::Array(Vec::new()), "{at}");
        }
    }
}

/// The same plan without its run's facts shows nothing measured: `null` in its document,
/// no line in its text. A run without a clock measures no time, and its plan shows none.
#[test]
fn nothing_is_measured_without_a_run_or_a_clock() {
    let (_, (offsets, targets)) = graphs().swap_remove(0);
    let source = file::undirected(&offsets, &targets).into_sink();
    let file = Container::open(&source).unwrap();
    let index = index_of(&file);
    let data = file.section("adjacency.out.data").unwrap();
    let disk = Disk {
        data: MemorySource::new(section(&file, "adjacency.out.data")),
        reads: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
    };
    let [op, _] = operations();
    let plan = plan(&op, &index, &disk, false);
    let lists = FileAdjacency {
        file: &file,
        index: &index,
        data: data.data_part(),
        stream: Some(&disk),
        inn: None,
        events: [None, None],
        pairs: None,
        directed: false,
    };
    let memory = Memory::unlimited();
    let table = execute(&plan, &lists, &memory, &mut Session::new(), &|_| {}, None).unwrap();
    let run = &table.run;
    assert_eq!(run.bytes_read, Some(disk.bytes.load(Relaxed)));
    assert!(run.passes.is_some());
    let times = [run.read_ns, run.fixed_ns, run.wall_ns, run.cpu_ns];
    assert_eq!(times, [None; 4]);
    assert_eq!((run.read_rate(), run.compute_per_gb()), (None, None));
    for measured in [None, Some(run.clone())] {
        let plan = plan.clone().with_measured(measured);
        let doc: Value = serde_json::from_str(&plan.to_json()).unwrap();
        check_schema("plan:1", &doc);
        assert_eq!(doc["measured"], Value::Null);
    }
}

/// With the native clock, a stream of a file reads in each read mode the bytes that
/// the same run reads from memory, and reports every time it measures. Each pass reads
/// the data part at most once and one window more, whatever the passes and the window.
#[test]
fn a_stream_of_a_file_reads_in_each_mode_what_memory_reads() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("measured");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, (offsets, targets)) in graphs() {
        let source = file::undirected(&offsets, &targets).into_sink();
        let file = Container::open(&source).unwrap();
        let bytes = section(&file, "adjacency.out.data");
        let path = dir.join(format!("{name}-{}.data", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let part =
            FileRange::new(&std::fs::File::open(&path).unwrap(), 0..bytes.len() as u64).unwrap();
        for op in &operations() {
            let disk = Disk {
                data: MemorySource::new(bytes.clone()),
                reads: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
            };
            let run = streamed(op, &file, &disk, &Ticks::default()).run;
            let counted = run.bytes_read;
            let window = plan(op, &index_of(&file), &disk, false).window() as u64;
            let len = bytes.len() as u64;
            let most = run.passes.unwrap() * (len + window);
            assert!(
                (len..=most).contains(&counted.unwrap()),
                "{name}, {}: {counted:?} of {most}",
                op.name()
            );
            for mode in [ReadMode::Buffered, ReadMode::Direct] {
                let forced = ForcedMode { part: &part, mode };
                let run: RunFacts = streamed(op, &file, &forced, &CallClock::start()).run;
                let at = format!("{name}, {}, {mode}", op.name());
                assert_eq!(run.bytes_read, counted, "{at}");
                assert!(run.read_ns.is_some() && run.fixed_ns.is_some(), "{at}");
                assert!(run.wall_ns >= run.fixed_ns, "{at}");
                assert_eq!(run.cpu_ns.is_some(), cfg!(any(unix, windows)), "{at}");
            }
        }
        // Windows removes no file that is open.
        drop(part);
        std::fs::remove_file(&path).unwrap();
    }
}

/// A file's data part streamed in `mode`, whatever the plan asks.
struct ForcedMode<'a> {
    part: &'a FileRange,
    mode: ReadMode,
}

impl ReadModes for ForcedMode<'_> {
    fn cached_bytes(&self) -> Option<u64> {
        self.part.cached_bytes()
    }

    fn direct(&self) -> Result<(), NoDirect> {
        self.part.direct()
    }

    fn stream(&self, _: ReadMode) -> (&(dyn ByteSource + Sync), ReadMode) {
        self.part.stream(self.mode)
    }
}
