// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The benchmark of production Leiden (`bench/specs/leiden.toml`) on a CSR directory
//! of the dataset registry (`offsets.u64`, `targets.u32`), over one source, timed inside
//! the process: the time excludes loading and the evaluation.
//!
//! ```text
//! leiden_bench encode --graph DIR --out STORE
//! leiden_bench arcs --text FILE --out DIR
//! leiden_bench run --graph DIR [--store STORE]
//!     [--source raw|compressed|mmap|streamed|eg]
//!     [--threads T] [--reps R] [--mode det|fast] [--iterations K|converge]
//!     [--seed S] [--refine greedy|random] [--theta X] [--prolong 1]
//!     [--split last|every] [--gamma X] [--objective modularity|cpm]
//!     [--weights ones|wide|f32]
//!     [--chunk ENTRIES] [--budget-gib G | --budget-mib M] [--pages heap|io]
//!     [--check 1] [--hier FILE]
//!     [--direct 1] [--window BYTES] [--prefetch 1] [--refined 1] [--directed 1]
//!     [--stop-step BYTES]
//! ```
//!
//! `encode` writes the store list by list: it never holds the graph. `arcs` reads the arcs of
//! a text file (two ids a line, `#` before a comment) and writes the undirected projection of
//! their graph as a CSR directory, with `arcs.u8`: for each entry, 1 for the arc from the
//! list's node, plus 2 for the arc to it. `--directed 1` maximizes directed modularity on it.
//!
//! `--source streamed` reads the store's data part by positional reads in windows of
//! `--window` bytes (4 KiB at least), from the file opened for direct reads with
//! `--direct 1`, and reports what each step read: `step_bytes` holds the bytes asked for
//! before the first sweep, in each sweep of local moving, in the refinement of the level and
//! after it, level after level; `step_begins` the seconds, the bytes read from storage and the
//! entries read at the first read of each. `model_sweep_bytes` is what a sweep of level 0 reads when it reads
//! each block of the schedule once, in whole pages of 4 KiB. `--refined 1` stops after the
//! refinement of level 0 and gives its communities; for a stream it then says what the build
//! of their quotient graph reads by its model: `model_quotient`, a walk over the lists in the
//! order of the members, once each. Its fields: the bytes; the bytes when each list is read
//! alone; the bytes and the entries of the rows of more than 2^18 entries, which are set aside
//! untried; and the bytes of the others of more than 2^15 entries, which may be too wide for a
//! table. `model_first` holds the bytes and the entries of the rows that are not set aside
//! untried, after each of the first stores that they read. `--stop-step BYTES` ends a run once one step has read so many, and gives its steps
//! and `entries`, the entries that it had read. `--advise random`
//! gives the memory map `MADV_RANDOM` for the whole run. Every run reports `read_bytes`,
//! the process's bytes read from storage while Leiden ran (`/proc/self/io`, Linux),
//! `peak_reserved`, the budget's peak, and `rss_peak`, the process's peak resident
//! memory (`VmHWM`).
//!
//! `--weights` gives each pair a weight drawn from a hash of the pair: 1.0, log-uniform
//! over 2^-20 to 2^20, or an `f32` in (0, 1].
//!
//! `run` prints one JSON line: the times of every repetition, the modularity, the
//! number of communities, the hash of the levels (the same for every source, thread
//! count and chunking in the deterministic mode), the statistics of each level, and with
//! `--check 1` the modularity and the quality evaluated again on the result and the number of
//! disconnected communities. `--budget-gib` bounds what Leiden reserves (not the graph,
//! which is loaded first). `--pages io` allocates Leiden's arrays from the page backend
//! of the command line (`everygraph_io::PAGES`) instead of the heap. `--hier FILE` then stores the hierarchy in a new
//! container `FILE` and reports its time, its bytes, the budget's peak while Leiden ran
//! and while the hierarchy was written, and the time to read the table of each level.
//! With `--source eg`, Leiden reads the `adjacency.out` of the graph file `--hier FILE`
//! (built by `everygraph ingest`, undirected), and the hierarchy is stored in it.

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation
)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use everygraph_community::hierarchy::{self, Hierarchy, PairWeight};
use everygraph_community::{
    Communities, EdgeWeights, Mode, Objective, Options, Refinement, STEPS, SplitAt, Stop,
    leiden_weighted, weighted_table,
};
use everygraph_core::{AccessHint, Budget, ByteSource, Memory, MemorySource, ReadError, par};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, ListWriter};
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_io::{FileSink, FileSource, MmapSource};
use everygraph_kernels::edge_map::{Compressed, Raw, Settings, Source};

type Args = HashMap<String, String>;

fn args() -> (String, Args) {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().unwrap_or_default();
    let mut a = HashMap::new();
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_default();
        a.insert(k.trim_start_matches("--").to_owned(), v);
    }
    (cmd, a)
}

fn read_words<const W: usize, T>(path: &Path, from: fn([u8; W]) -> T) -> Vec<T> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    bytes
        .chunks_exact(W)
        .map(|c| from(c.try_into().expect("W bytes")))
        .collect()
}

fn fnv(h: u64, words: impl Iterator<Item = u32>) -> u64 {
    words.fold(h, |h, w| {
        (h ^ u64::from(w)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

fn options(a: &Args) -> Options {
    let mut o = Options::default();
    if a.get("mode").is_some_and(|m| m == "fast") {
        o.mode = Mode::Fast;
    }
    match a.get("iterations").map(String::as_str) {
        None => {}
        Some("converge") => {
            o.iterations = NonZeroU32::new(50).expect("non-zero");
            o.arms.converge = true;
        }
        Some(k) => o.iterations = k.parse().expect("--iterations"),
    }
    if let Some(s) = a.get("seed") {
        o.seed = s.parse().expect("--seed");
    }
    if a.get("refine").is_some_and(|r| r == "random") {
        let theta = a.get("theta").map_or(0.01, |t| t.parse().expect("--theta"));
        o.arms.refinement = Refinement::Randomized { theta };
    }
    if a.get("refine").is_some_and(|r| r == "connected") {
        o.arms.refinement = Refinement::Connected;
    }
    o.arms.prolong_but_last = a.get("but-last").is_some();
    o.arms.flat = a.get("flat").is_some();
    o.arms.prolong_last = a.get("prolong").is_some_and(|p| p == "last");
    o.arms.prolong = a.get("prolong").is_some_and(|p| p == "1");
    if a.get("split").is_some_and(|s| s == "every") {
        o.arms.split = SplitAt::EveryLevel;
    }
    let number = |k: &str| a.get(k).map_or(0, |x| x.parse::<u32>().expect("a count"));
    (o.arms.sweeps, o.arms.levels, o.arms.keep) =
        (number("sweeps"), number("levels"), number("keep"));
    o.arms.whole = number("whole") == 1;
    if let Some((rule, x)) = a.get("stop").map(|s| s.split_once(':').expect("RULE:X")) {
        let x = x.parse().expect("--stop");
        o.arms.stop = match rule {
            "fixed" => Stop::Fixed(x),
            "first" => Stop::First(x),
            "quality" => Stop::Quality(x),
            "sum" => Stop::Sum(x),
            other => panic!("--stop {other}"),
        };
    }
    o.arms.refined = a.get("refined").is_some_and(|r| r == "1");
    o.use_direction = a.get("directed").is_some_and(|d| d == "1");
    if let Some(g) = a.get("gamma") {
        o.resolution = g.parse().expect("--gamma");
    }
    if a.get("objective").is_some_and(|x| x == "cpm") {
        o.objective = Objective::Cpm;
    }
    o
}

/// The process's bytes read from storage so far (`read_bytes` of `/proc/self/io`), 0
/// where that file does not exist.
fn read_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/io")
        .ok()
        .and_then(|io| {
            io.lines()
                .find_map(|l| l.strip_prefix("read_bytes: "))
                .and_then(|n| n.trim().parse().ok())
        })
        .unwrap_or(0)
}

/// Communities with more than one component, by a union-find over the edges inside.
fn disconnected<S: Source>(source: &S, membership: &[u32]) -> usize {
    let n = source.nodes() as usize;
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    let memory = Memory::unlimited();
    let mut reader = source.reader(&memory, 1 << 16, 1).expect("a reader");
    for u in 0..n as u32 {
        let (_, list) = source.list(&mut reader, u).expect("a list");
        let list = list.to_vec();
        for v in list {
            if membership[u as usize] == membership[v as usize] {
                let (a, b) = (find(&mut parent, u), find(&mut parent, v));
                if a != b {
                    parent[a.max(b) as usize] = a.min(b);
                }
            }
        }
    }
    let mut roots: HashMap<u32, u32> = HashMap::new();
    for v in 0..n as u32 {
        if find(&mut parent, v) == v {
            *roots.entry(membership[v as usize]).or_default() += 1;
        }
    }
    roots.values().filter(|&&r| r > 1).count()
}

/// Stores the hierarchy of `c` in a new container at `path` and reads it back. The weights of
/// `--weights` are of no column, so no key names them.
fn stored<S: Source>(
    (source, weights): (&S, EdgeWeights<'_>),
    path: &Path,
    o: &Options,
    c: &Communities,
    settings: Settings,
) -> String {
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::new(budget.clone());
    let t = Instant::now();
    // Into the graph file itself when Leiden read it (`--source eg`), else a new file.
    let mut w = if path.extension().is_some_and(|e| e == "eg") && path.exists() {
        Writer::update(FileSink::open(path).expect("the graph file")).expect("a container")
    } else {
        Writer::create(FileSink::create(path).expect("the hierarchy file")).expect("a container")
    };
    let graph = w.graph_identity().expect("an identity");
    let key = match weights {
        // An arc of the graph is one edge.
        EdgeWeights::Directed { .. } => hierarchy::weighted_key(graph, o, PairWeight::Edges),
        _ => hierarchy::key(graph, o),
    }
    .expect("a key");
    let about = Provenance {
        engine: "leiden_bench".into(),
        ..Provenance::default()
    };
    let graph = (source, weights);
    hierarchy::store_weighted(&mut w, &key, &about, graph, &memory, settings, c)
        .expect("the hierarchy is stored");
    w.commit().expect("commit");
    drop(w);
    let write = t.elapsed().as_secs_f64();
    let map = MmapSource::open(path).expect("map");
    let file = Container::open(&map).expect("a container");
    let bytes = file.results().expect("results")[0].bytes;
    let h = Hierarchy::find(&file, &key).expect("read").expect("found");
    let reads: Vec<String> = (1..=h.levels())
        .map(|level| {
            let t = Instant::now();
            let table = h.table(level, &memory).expect("a table");
            format!("[{}, {}]", table.nodes.len(), t.elapsed().as_secs_f64())
        })
        .collect();
    format!(
        ", \"hier_write_seconds\": {write}, \"hier_bytes\": {bytes}, \"hier_peak_reserved\": {}, \
         \"hier_table_read_seconds\": [{}]",
        budget.peak(),
        reads.join(", ")
    )
}

/// One weight per entry, a function of its pair: 1.0 (`ones`), log-uniform over 2^-20 to
/// 2^20 (`wide`), or an `f32` in (0, 1] (`f32`).
fn pair_weights<S: Source>(source: &S, kind: &str) -> Vec<f64> {
    let memory = Memory::unlimited();
    let mut reader = source.reader(&memory, 1 << 16, 1).expect("a reader");
    let mut out = Vec::with_capacity(source.entries() as usize);
    for u in 0..source.nodes() {
        let (_, list) = source.list(&mut reader, u).expect("a list");
        for &v in list {
            let pair = u64::from(u.min(v)) << 32 | u64::from(u.max(v));
            let h = fnv(
                0xCBF2_9CE4_8422_2325,
                [pair as u32, (pair >> 32) as u32].into_iter(),
            );
            let h = h ^ (h >> 29);
            out.push(match kind {
                "ones" => 1.0,
                "wide" => f64::from_bits((1023 - 20 + h % 40) << 52 | (h >> 12)),
                "f32" => f64::from((1 + (h >> 40)) as f32 / 16_777_216.0),
                other => panic!("unknown --weights {other}"),
            });
        }
    }
    out
}

/// The budget of `--budget-mib` or `--budget-gib`, unlimited without either; its
/// buffers from the page backend the command line uses with `--pages io`, else from
/// the heap.
fn budget(a: &Args) -> Arc<Budget> {
    let mib = |m: &String| m.parse::<u64>().expect("--budget-mib") << 20;
    let gib = |g: &String| g.parse::<u64>().expect("--budget-gib") << 30;
    let budget = a
        .get("budget-mib")
        .map(mib)
        .or_else(|| a.get("budget-gib").map(gib))
        .map_or_else(Budget::unlimited, Budget::new);
    Arc::new(match a.get("pages").map(String::as_str) {
        None | Some("heap") => budget,
        Some("io") => budget.with_pages(everygraph_io::PAGES),
        Some(other) => panic!("--pages {other}: heap or io"),
    })
}

/// The process's peak resident memory so far (`VmHWM` of `/proc/self/status`), in
/// bytes; 0 where that file does not exist.
fn rss_peak() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .map_or(0, |kb| kb << 10)
}

fn time<S: Source>(source: &S, a: &Args, settings: Settings) -> (String, Communities) {
    let budget = &budget(a);
    let memory = Memory::new(budget.clone());
    let reps: usize = a.get("reps").map_or(1, |s| s.parse().expect("--reps"));
    let o = options(a);
    let weights = a.get("weights").map(|kind| match kind.as_str() {
        "file" => read_words(
            &Path::new(&a["graph"]).join("weights.f64"),
            f64::from_le_bytes,
        ),
        kind => pair_weights(source, kind),
    });
    // `perf stat --control fifo:CTL,ACK -D -1` counts between the two.
    let counting = |on: &str| {
        if let Some(ctl) = a.get("ctl") {
            std::fs::OpenOptions::new()
                .write(true)
                .open(ctl)
                .expect("ctl")
                .write_all(on.as_bytes())
                .expect("ctl");
            let mut ack = [0; 5];
            std::fs::File::open(format!("{ctl}.ack"))
                .expect("ack")
                .read_exact(&mut ack)
                .expect("ack");
        }
    };
    let arcs = o.use_direction.then(|| {
        let arcs = std::fs::read(Path::new(&a["graph"]).join("arcs.u8")).expect("arcs.u8");
        let of = |bit| arcs.iter().map(|x| f64::from((x >> bit) & 1_u8)).collect();
        let sides: [Vec<f64>; 2] = [of(0), of(1)];
        sides
    });
    let w = match (&arcs, &weights) {
        (Some([out, inn]), _) => EdgeWeights::Directed { out, inn },
        (None, Some(w)) => EdgeWeights::Pairs(w),
        (None, None) => EdgeWeights::Unit,
    };
    let mut secs = Vec::new();
    let mut last: Option<Communities> = None;
    let read_before = read_bytes();
    for _ in 0..reps {
        drop(last.take());
        let t = Instant::now();
        counting("enable\n");
        let c = leiden_weighted(source, w, &memory, settings, &o).expect("leiden");
        counting("disable\n");
        secs.push(t.elapsed().as_secs_f64());
        last = Some(c);
    }
    let read = read_bytes() - read_before;
    let c = last.expect("one repetition");
    let levels = c
        .levels
        .iter()
        .fold(0xCBF2_9CE4_8422_2325, |h, l| fnv(h, l.iter().copied()));
    let flat = fnv(0xCBF2_9CE4_8422_2325, c.membership.iter().copied());
    let mut of = vec![0_u32; c.count as usize];
    c.membership.iter().for_each(|&x| of[x as usize] += 1);
    let small = of.iter().filter(|&&x| x < 10).count();
    let sizes: Vec<String> = c.levels.iter().map(|l| l.len().to_string()).collect();
    let stats: Vec<String> = c
        .stats
        .iter()
        .map(|s| {
            format!(
                "{{\"iteration\": {}, \"level\": {}, \"nodes\": {}, \"entries\": {}, \"sweeps\": {}, \
                 \"moves\": {}, \"parallel_rounds\": {}, \"serial_rounds\": {}, \"communities\": {}, \
                 \"heavy\": {}, \"passes\": {}}}",
                s.iteration,
                s.level,
                s.nodes,
                s.entries,
                s.sweeps,
                s.moves,
                s.parallel_rounds,
                s.serial_rounds,
                s.communities,
                s.heavy,
                s.passes
            )
        })
        .collect();
    let check = if a.get("check").is_some_and(|c| c == "1") {
        let t = weighted_table(
            source,
            w,
            &memory,
            settings,
            c.membership.as_slice().unwrap(),
        )
        .expect("q");
        // As `Communities::modularity` and `quality`.
        let (m, q) = match o.objective {
            Objective::Modularity => (t.modularity(o.resolution), t.modularity(o.resolution)),
            Objective::Cpm => (t.modularity(1.0), t.cpm(o.resolution)),
        };
        format!(
            ", \"check_modularity\": {m}, \"check_quality\": {q}, \"disconnected\": {}",
            disconnected(source, c.membership.as_slice().unwrap())
        )
    } else {
        String::new()
    };
    let hier = a.get("hier").map_or_else(String::new, |path| {
        format!(
            ", \"leiden_peak_reserved\": {}{}",
            budget.peak(),
            stored((source, w), Path::new(path), &o, &c, settings)
        )
    });
    let all: Vec<String> = secs.iter().map(f64::to_string).collect();
    let row = format!(
        "\"small\": {small}, \"mode\": \"{:?}\", \"iterations\": \"{}{}\", \"iterations_run\": {}, \"seed\": {}, \
         \"refinement\": \"{:?}\", \"prolong\": {}, \"split\": \"{:?}\", \
         \"seconds_all\": [{}], \"modularity\": {}, \"quality\": {}, \"weight_scale\": {}, \
         \"communities\": {}, \"level_sizes\": [{}], \
         \"hash_levels\": \"{levels:016x}\", \"hash_levels_low53\": {}, \"hash_membership\": \
         \"{flat:016x}\", \"read_bytes\": {read}, \"peak_reserved\": {}, \"rss_peak\": {}, \
         \"stats\": [{}]{check}{hier}",
        c.mode,
        if o.arms.converge { "converge " } else { "" },
        o.iterations,
        c.iterations,
        o.seed,
        o.arms.refinement,
        o.arms.prolong,
        o.arms.split,
        all.join(", "),
        c.modularity,
        c.quality,
        c.weight_scale.map_or("null".to_owned(), |s| s.to_string()),
        c.count,
        sizes.join(", "),
        levels & ((1 << 53) - 1),
        budget.peak(),
        rss_peak(),
        stats.join(", "),
    );
    (row, c)
}

/// The steps that [`Steps`] tells apart: 50 iterations of 10 levels would have more.
const MOST_STEPS: usize = 1 << 13;

/// What each step of a run asked of the data part of a store.
struct Steps {
    file: FileSource,
    start: Instant,
    bytes: Vec<AtomicU64>,
    /// The seconds, the bytes read from storage and the entries read at the first read of each
    /// step.
    begins: Vec<OnceLock<(f64, u64, u64)>>,
    /// The run's, asked to stop once a step has read `most` bytes.
    watch: Arc<par::Watch>,
    most: u64,
}

impl Steps {
    fn new(file: FileSource, watch: &Arc<par::Watch>, most: u64) -> Self {
        Self {
            file,
            start: Instant::now(),
            bytes: (0..MOST_STEPS).map(|_| AtomicU64::new(0)).collect(),
            begins: (0..MOST_STEPS).map(|_| OnceLock::new()).collect(),
            watch: Arc::clone(watch),
            most,
        }
    }

    /// As two fields of the JSON line.
    fn report(&self) -> String {
        let steps = (STEPS.load(Relaxed) + 1).min(MOST_STEPS);
        let bytes: Vec<String> = self.bytes[..steps]
            .iter()
            .map(|b| b.load(Relaxed).to_string())
            .collect();
        let begins: Vec<String> = self.begins[..steps]
            .iter()
            .map(|b| {
                b.get().map_or("null".into(), |(t, read, e)| {
                    format!("[{t:.3}, {read}, {e}]")
                })
            })
            .collect();
        format!(
            "\"step_bytes\": [{}], \"step_begins\": [{}]",
            bytes.join(", "),
            begins.join(", ")
        )
    }
}

impl ByteSource for Steps {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let step = STEPS.load(Relaxed).min(MOST_STEPS - 1);
        self.begins[step].get_or_init(|| {
            let seconds = self.start.elapsed().as_secs_f64();
            (seconds, read_bytes(), self.watch.read())
        });
        let before = self.bytes[step].fetch_add(buf.len() as u64, Relaxed);
        if before >= self.most {
            self.watch.stop();
        }
        self.file.read_at(offset, buf)
    }

    fn advise(&self, range: std::ops::Range<u64>, hint: AccessHint) {
        self.file.advise(range, hint);
    }
}

/// The bytes of a sweep of level 0 over every node, each block of the schedule read once in
/// whole pages: the blocks as the documentation of `everygraph_community`'s levels cuts them,
/// for a graph without weights.
fn model_sweep_bytes(index: &AdjacencyIndex) -> u64 {
    let n = index.nodes();
    let alive = index.degrees(0..n).filter(|&d| d > 0).count() as u64;
    let rounds = (alive / 65_536).next_power_of_two().clamp(4, 1024);
    let shift = (index.entries() / (32 * rounds))
        .checked_ilog2()
        .map_or(0, |s| s.min(14));
    let pages = |nodes: std::ops::Range<u32>| -> u64 {
        let ranges = index.data_ranges(nodes);
        let whole = |r: &std::ops::Range<u64>| match r.end.div_ceil(4096) - r.start / 4096 {
            _ if r.is_empty() => 0,
            pages => pages * 4096,
        };
        ranges.iter().map(whole).sum()
    };
    let (mut at, mut block, mut first, mut end, mut sum) = (0_u64, 0, 0, 0, 0);
    for (v, d) in (0..n).zip(index.degrees(0..n)) {
        if d == 0 {
            continue;
        }
        if at >> shift != block {
            sum += pages(first..end);
            (block, first) = (at >> shift, v);
        }
        (at, end) = (at + u64::from(d), v + 1);
    }
    sum + pages(first..end)
}

/// What the build of the quotient graph of the partition `of` reads in a pass, in the order of
/// the members of its `count` communities, by one reader that keeps the
/// pages of 4 KiB of the last list (`Compressed`'s read of one list): the fields that the
/// documentation of this program names.
fn model_quotient(index: &AdjacencyIndex, of: &[u32], count: u32) -> ([u64; 5], Vec<[u64; 2]>) {
    let mut at = vec![0_u32; count as usize + 1];
    of.iter().for_each(|&c| at[c as usize + 1] += 1);
    for c in 0..count as usize {
        at[c + 1] += at[c];
    }
    let mut members = vec![0_u32; of.len()];
    for (v, &c) in (0..).zip(of) {
        members[at[c as usize] as usize] = v;
        at[c as usize] += 1;
    }
    let (mut held, [mut bytes, mut alone, mut long, mut entries, mut maybe]) =
        ([0..0, 0..0], [0; 5]);
    let (mut row, mut first, mut degrees) = (0, 0, 0);
    let (mut tried, mut stores) = ([0; 2], Vec::new());
    for (i, &v) in members.iter().enumerate() {
        for (held, need) in held.iter_mut().zip(index.data_ranges(v..v + 1)) {
            if need.is_empty() {
                continue;
            }
            let pages = need.start / 4096 * 4096..need.end.next_multiple_of(4096);
            alone += pages.end - pages.start;
            if held.start <= need.start && need.end <= held.end {
                continue;
            }
            let from = if held.contains(&pages.start) {
                held.end
            } else {
                pages.start
            };
            bytes += pages.end - from;
            *held = pages;
        }
        degrees += u64::from(index.degrees(v..v + 1).next().expect("a node"));
        // Each place is now the end of its community.
        if i + 1 == at[row] as usize {
            match degrees {
                0..=0x8000 => {}
                0x8001..=0x4_0000 => maybe += bytes - first,
                _ => (long, entries) = (long + bytes - first, entries + degrees),
            }
            if degrees <= 0x4_0000 {
                tried = [tried[0] + bytes - first, tried[1] + degrees];
                if stores.len() < 8 && tried[0] > (stores.len() as u64 + 1) * index.data_bytes() {
                    stores.push(tried);
                }
            }
            (row, first, degrees) = (row + 1, bytes, 0);
        }
    }
    ([bytes, alone, long, entries, maybe], stores)
}

fn store_paths(store: &Path) -> (PathBuf, PathBuf) {
    (store.join("adjacency.index"), store.join("adjacency.data"))
}

fn run(a: &Args) {
    let graph = PathBuf::from(&a["graph"]);
    let source = a.get("source").map_or("raw", String::as_str);
    let threads = NonZeroUsize::new(
        a.get("threads")
            .map_or(1, |s| s.parse().expect("--threads")),
    )
    .expect("--threads > 0");
    let settings = Settings {
        chunk_entries: a
            .get("chunk")
            .map_or(1 << 16, |s| s.parse().expect("--chunk")),
        prefetch: a.get("prefetch").is_some_and(|p| p == "1"),
        ..Settings::default()
    };
    let t = Instant::now();
    let watch = Arc::new(par::Watch::default());
    let steps = OnceLock::new();
    let done = par::with_threads_until(threads, &watch, || match source {
        "raw" => {
            let offsets = read_words(&graph.join("offsets.u64"), u64::from_le_bytes);
            let targets = read_words(&graph.join("targets.u32"), u32::from_le_bytes);
            let csr = Raw::new(&offsets, &targets).expect("a CSR");
            (t.elapsed().as_secs_f64(), time(&csr, a, settings).0)
        }
        "compressed" | "mmap" => {
            let (index, data) = store_paths(Path::new(&a["store"]));
            let index = std::fs::read(&index)
                .unwrap_or_else(|e| panic!("{}: {e} (run `encode` first)", index.display()));
            let index = AdjacencyIndex::parse(&index).expect("an index");
            let map = MmapSource::open(&data).expect("map");
            if a.get("advise").is_some_and(|x| x == "random") {
                map.advise(0..map.len(), AccessHint::Random);
            }
            let heap = if source == "mmap" {
                Vec::new()
            } else {
                std::fs::read(&data).expect("data")
            };
            let adj = if source == "mmap" {
                Compressed::mapped(&index, &map).expect("data part")
            } else {
                Compressed::new(Adjacency::new(&index, &heap).expect("data part"))
            };
            (t.elapsed().as_secs_f64(), time(&adj, a, settings).0)
        }
        "eg" => {
            // The undirected `adjacency.out` of a graph file, read into memory: the file
            // cannot be mapped while the hierarchy is committed to it.
            let bytes = std::fs::read(&a["hier"]).expect("the graph file");
            let held = MemorySource::new(&bytes[..]);
            let file = Container::open(&held).expect("a container");
            let part = |name: &str| {
                let e = file.get(name).expect("an undirected adjacency");
                file.source()
                    .slice(e.offset..e.offset + e.len)
                    .expect("mapped")
            };
            let index = AdjacencyIndex::parse(part("adjacency.out.index")).expect("an index");
            let adj = Compressed::new(
                Adjacency::new(&index, part("adjacency.out.data")).expect("data part"),
            );
            (t.elapsed().as_secs_f64(), time(&adj, a, settings).0)
        }
        "streamed" => {
            let (index, data) = store_paths(Path::new(&a["store"]));
            let index = std::fs::read(&index)
                .unwrap_or_else(|e| panic!("{}: {e} (run `encode` first)", index.display()));
            let index = AdjacencyIndex::parse(&index).expect("an index");
            let file = if a.get("direct").is_some_and(|d| d == "1") {
                FileSource::open_direct(&data)
            } else {
                FileSource::open(&data)
            }
            .expect("data");
            let window = a.get("window").map_or(0, |w| w.parse().expect("--window"));
            let most = a
                .get("stop-step")
                .map_or(u64::MAX, |m| m.parse().expect("--stop-step"));
            let steps = steps.get_or_init(|| Steps::new(file, &watch, most));
            let stream = Compressed::streamed(&index, steps, window).expect("data part");
            let settings = Settings {
                prefetch: settings.prefetch,
                ..stream.settings()
            };
            let load = t.elapsed().as_secs_f64();
            let (result, c) = time(&stream, a, settings);
            let mut store = format!(
                "\"store_bytes\": {}, \"index_bytes\": {}, \"model_sweep_bytes\": {}",
                index.data_bytes(),
                index.heap_bytes(),
                model_sweep_bytes(&index)
            );
            if a.get("refined").is_some_and(|r| r == "1") {
                let of = c.membership.as_slice().expect("one segment");
                let (model, first) = model_quotient(&index, of, c.count);
                store += &format!(", \"model_quotient\": {model:?}, \"model_first\": {first:?}");
            }
            (load, format!("{result}, {store}, {}", steps.report()))
        }
        other => panic!("unknown --source {other}"),
    })
    .expect("a thread pool");
    let Ok((load, result)) = done else {
        let steps = steps.get().expect("only a stream is stopped").report();
        println!(
            "{{\"stopped\": true, \"entries\": {}, \"peak_rss\": {}, {steps}}}",
            watch.read(),
            rss_peak()
        );
        return;
    };
    println!(
        "{{\"graph\": \"{}\", \"source\": \"{source}\", \"threads\": {threads}, \"chunk\": {}, \
         \"load_seconds\": {load}, {result}}}",
        graph.file_name().unwrap_or_default().to_string_lossy(),
        settings.chunk_entries,
    );
}

fn encode_store(a: &Args) {
    let graph = PathBuf::from(&a["graph"]);
    let out = PathBuf::from(&a["out"]);
    let offsets = read_words(&graph.join("offsets.u64"), u64::from_le_bytes);
    let targets = std::fs::File::open(graph.join("targets.u32")).expect("targets.u32");
    let mut targets = BufReader::with_capacity(1 << 20, targets);
    std::fs::create_dir_all(&out).expect("store directory");
    let (index_path, data_path) = store_paths(&out);
    let mut data_file = std::fs::File::create(data_path).expect("the data part");
    let mut writer = ListWriter::new(&Memory::unlimited(), 0).expect("a writer");
    let (mut data, mut bytes) = (Vec::new(), Vec::new());
    for list in offsets.windows(2) {
        bytes.resize(4 * (list[1] - list[0]) as usize, 0);
        targets.read_exact(&mut bytes).expect("a list");
        let list = bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().expect("4 bytes")));
        writer.push(list, &mut data).expect("an increasing list");
        if data.len() > 1 << 23 {
            data_file.write_all(&data).expect("write the data part");
            data.clear();
        }
    }
    let index = writer.finish(false, &mut data).expect("an index");
    data_file.write_all(&data).expect("write the data part");
    data_file.sync_all().expect("the data part is on the drive");
    std::fs::write(index_path, index.as_bytes()).expect("write the index");
    println!(
        "{{\"entries\": {}, \"data_bytes\": {}}}",
        index.entries(),
        index.data_bytes()
    );
}

/// The undirected projection of the arcs of a text file, and the arcs of each entry.
fn arcs(a: &Args) {
    let out = PathBuf::from(&a["out"]);
    let text = BufReader::new(std::fs::File::open(&a["text"]).expect("the arcs"));
    let mut pairs = Vec::new();
    for line in text.lines() {
        let line = line.expect("a line");
        let mut ids = line.split([' ', '\t', ',']).map(str::parse::<u32>);
        if let (Some(Ok(u)), Some(Ok(v))) = (ids.next(), ids.next()) {
            if u != v {
                pairs.extend([(u, v, 1_u8), (v, u, 2)]);
            }
        }
    }
    let mut ids: Vec<u32> = pairs.iter().map(|p| p.0).collect();
    ids.sort_unstable();
    ids.dedup();
    let dense = |x| ids.binary_search(&x).expect("an id") as u32;
    for p in &mut pairs {
        (p.0, p.1) = (dense(p.0), dense(p.1));
    }
    pairs.sort_unstable();
    pairs.dedup_by(|b, a| {
        let same = (a.0, a.1) == (b.0, b.1);
        if same {
            a.2 |= b.2;
        }
        same
    });
    let mut degrees = vec![0_u64; ids.len()];
    pairs.iter().for_each(|p| degrees[p.0 as usize] += 1);
    let ends = degrees.iter().scan(0, |at, d| {
        *at += d;
        Some(*at)
    });
    let offsets: Vec<u8> = std::iter::once(0)
        .chain(ends)
        .flat_map(u64::to_le_bytes)
        .collect();
    let targets: Vec<u8> = pairs.iter().flat_map(|p| p.1.to_le_bytes()).collect();
    let sides: Vec<u8> = pairs.iter().map(|p| p.2).collect();
    std::fs::create_dir_all(&out).expect("the directory");
    for (name, bytes) in [
        ("offsets.u64", offsets),
        ("targets.u32", targets),
        ("arcs.u8", sides),
    ] {
        std::fs::write(out.join(name), bytes).expect("write");
    }
    println!("{{\"nodes\": {}, \"entries\": {}}}", ids.len(), pairs.len());
}

fn main() -> ExitCode {
    let (cmd, a) = args();
    match cmd.as_str() {
        "run" => run(&a),
        "encode" => encode_store(&a),
        "arcs" => arcs(&a),
        _ => {
            eprintln!("usage: leiden_bench encode|arcs|run --graph DIR ... (see the source)");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
