// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The benchmark of the layout, on graph files.
//!
//! ```text
//! layout_bench encode --csr DIR | --hubs DEGREE --out FILE.eg
//! layout_bench tree --eg FILE.eg [--from SAME.eg] [--threads T] [--leaf L] [--fan-out F]
//! layout_bench run --eg FILE.eg [--threads T] [--leaf L] [--fan-out F] [--reps R]
//!     [--source mmap|file|direct] [--window BYTES] [--budget-mib M | --budget B]
//!     [--plan 1] [--store 1] [--places FILE.f32] [--levels DIR]
//! ```
//!
//! `encode` writes a graph file from a symmetric CSR directory (`offsets.u64`,
//! `targets.u32`), or of the oracle's hub-heavy graph: three hubs of DEGREE neighbours in
//! a sparse body of 1.5 times as many nodes. `tree` runs Leiden and builds and stores the
//! map tree with the default options, but for `--leaf` and `--fan-out`; it reads the graph
//! from the map of `--from`, another copy of the file, or else from its bytes in memory,
//! and prints the time and the peaks of each phase and the bytes that the tree added.
//! `run` lays that tree out and prints one JSON line (with `--plan`, only its plan): the
//! plan and the budget of a process that runs it (`process_plan`: with the index and the
//! reserve), the times of the plan and of every repetition, the peak of the ledger, of the
//! process and of its control group, the bytes that the layout asked the graph's lists for
//! and those that the system read from storage, and a hash of the layout's bits. The
//! budget is the ledger's (bytes with `--budget`), and holds the graph's index too.
//!
//! `--places` writes the absolute centre of every node (`f32` pairs), what the measures of
//! ADR 0017 read, and prints the share of the map that the discs of the nodes cover.
//! `--levels DIR` writes the region that holds each node at each depth (`depth_D.u32`).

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
use std::num::NonZeroUsize;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{Options, leiden};
use everygraph_core::{
    Budget, ByteSource, FileBytes, Memory, MemoryKind, MemorySource, par, reserve,
};
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_io::{FileSink, FileSource, MmapSource};
use everygraph_kernels::edge_map::{Compressed, Settings, Source};
use everygraph_map::layout::{self, Layout, Plan};
use everygraph_oracle::generators::{Decorations, Family, GraphSpec, generate};
use everygraph_oracle::graph::Semantics;
use everygraph_oracle::projection::Projection;

type Args = HashMap<String, String>;

fn number<T: std::str::FromStr>(a: &Args, name: &str, default: T) -> T {
    a.get(name).map_or(default, |s| {
        (s.parse().ok()).unwrap_or_else(|| panic!("--{name} {s}: not a number"))
    })
}

fn words<const W: usize, T>(path: &Path, from: fn([u8; W]) -> T) -> Vec<T> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let words = bytes.chunks_exact(W);
    words
        .map(|c| from(c.try_into().expect("W bytes")))
        .collect()
}

fn options(a: &Args) -> MapOptions {
    let o = MapOptions::default();
    MapOptions {
        leaf: number(a, "leaf", o.leaf),
        fan_out: *o.fan_out.start()..=number(a, "fan-out", *o.fan_out.end()),
        ..o
    }
}

fn about() -> Provenance {
    Provenance {
        engine: "layout_bench".into(),
        ..Provenance::default()
    }
}

/// The lists of the oracle's hub-heavy graph.
fn hubs(degree: u32) -> (Vec<u64>, Vec<u32>) {
    let body = degree + degree / 2;
    let graph = generate(&GraphSpec {
        name: "hubs".into(),
        family: Family::HubHeavy {
            hubs: 3,
            degree,
            body,
        },
        directed: false,
        decorations: Decorations {
            shuffle_ids: true,
            ..Decorations::default()
        },
        semantics: Semantics::default(),
        seed: 1,
    });
    let lists = Projection::new(&graph).undirected;
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for v in 0..lists.n() {
        targets.extend_from_slice(lists.list(v));
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

fn encode(a: &Args) {
    let (offsets, targets) = if let Some(csr) = a.get("csr").map(Path::new) {
        let offsets = words(&csr.join("offsets.u64"), u64::from_le_bytes);
        (offsets, words(&csr.join("targets.u32"), u32::from_le_bytes))
    } else {
        hubs(number(a, "hubs", 0))
    };
    let w = everygraph_fixtures::file::undirected(&offsets, &targets);
    std::fs::write(&a["out"], w.into_sink().into_inner()).expect("the graph file");
}

/// The index of the graph's lists.
fn index_of<S: ByteSource>(file: &Container<S>) -> AdjacencyIndex {
    let part = file
        .section("adjacency.out.index")
        .expect("an undirected graph");
    let mut held = vec![0; part.len() as usize];
    part.read_at(0, &mut held).expect("the index");
    AdjacencyIndex::parse(&held).expect("an index")
}

fn tree(a: &Args) {
    // The file cannot be mapped while the tree is committed to it.
    if let Some(from) = a.get("from") {
        grown(a, &MmapSource::open(from).expect("the graph file"));
    } else {
        let bytes = std::fs::read(&a["eg"]).expect("the graph file");
        grown(a, &MemorySource::new(&bytes[..]));
    }
}

fn grown<S: ByteSource + Sync>(a: &Args, source: &S) {
    let (settings, o) = (Settings::default(), options(a));
    let file = Container::open(source).expect("a container");
    let index = index_of(&file);
    let data = file.section("adjacency.out.data").expect("the lists");
    let lists = Compressed::mapped(&index, &data).expect("the lists");
    let found = phase("leiden", |memory| {
        leiden(&lists, memory, settings, &Options::default()).expect("Leiden")
    });
    let partition = found.membership.as_slice().expect("one segment");
    let t = phase("map::build", |memory| {
        map::build(&lists, memory, settings, partition, &o).expect("the tree")
    });
    let size = || std::fs::metadata(&a["eg"]).map_or(0, |m| m.len());
    let before = size();
    phase("map::store", |memory| {
        let sink = FileSink::open(&a["eg"]).expect("the file");
        let mut w = Writer::update(sink).expect("a container");
        let key = map::key(w.graph_identity().expect("an identity"), &o).expect("a key");
        map::store(&mut w, &key, &about(), &lists, memory, settings, &t).expect("stored");
        w.commit().expect("a commit");
    });
    println!(
        "{{\"stored_bytes\": {}, \"regions\": {}, \"depth\": {}, \"cover\": {}, \"binned\": {:?}}}",
        size() - before,
        t.parent.len(),
        t.shape.depth,
        t.shape.cover,
        [u64::from(t.shape.binned.0), t.shape.binned.1],
    );
}

/// Runs one phase of `tree` with a ledger of its own, and prints its time, the peak of
/// that ledger, and the peak of the process's anonymous memory while it ran: what the
/// phases before it still hold is in the second, not in the first.
fn phase<T>(name: &str, work: impl FnOnce(&Memory) -> T) -> T {
    let ledger = Arc::new(Budget::new(u64::MAX));
    let memory = Memory::from(Arc::clone(&ledger));
    let (start, done) = (Instant::now(), AtomicBool::new(false));
    let (made, anonymous) = std::thread::scope(|s| {
        let watch = s.spawn(|| {
            let mut most = 0;
            while !done.load(Ordering::Relaxed) {
                most = most.max(anonymous());
                std::thread::sleep(Duration::from_millis(20));
            }
            most.max(anonymous())
        });
        let ended = Ended(&done);
        let made = work(&memory);
        drop(ended);
        (made, watch.join().expect("the watch"))
    });
    println!(
        "{{\"phase\": \"{name}\", \"seconds\": {}, \"ledger_peak\": {}, \"anonymous_peak\": {anonymous}}}",
        start.elapsed().as_secs_f64(),
        ledger.peak(),
    );
    made
}

/// Tells the watch of a phase to stop, also when the phase panics: the scope would wait
/// for it for ever.
struct Ended<'a>(&'a AtomicBool);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The anonymous memory of the process now, 0 where the system does not say.
fn anonymous() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("RssAnon:"));
    let kib = line.and_then(|l| l.trim().trim_end_matches(" kB").parse::<u64>().ok());
    kib.unwrap_or(0) << 10
}

fn run(a: &Args) {
    let path = &a["eg"];
    match a.get("source").map_or("mmap", String::as_str) {
        "mmap" => laid(a, &MmapSource::open(path).expect("the file")),
        "file" => laid(a, &FileSource::open(path).expect("the file")),
        "direct" => laid(a, &FileSource::open_direct(path).expect("the file")),
        other => panic!("--source {other}: mmap, file or direct"),
    }
}

fn laid<S: ByteSource + Sync>(a: &Args, source: &S) {
    let threads = number(a, "threads", 1);
    let budget = number(a, "budget", number(a, "budget-mib", u64::MAX >> 20) << 20);
    let budget = Arc::new(Budget::new(budget).with_pages(everygraph_io::PAGES));
    let memory = Memory::from(Arc::clone(&budget));
    let file = Container::open(source).expect("a container");
    let index = index_of(&file);
    let held = memory.reserve(
        "graph index",
        MemoryKind::Anonymous,
        index.heap_bytes() as u64,
    );
    let _held = held.expect("the graph's index");
    let data = file.section("adjacency.out.data").expect("the lists");
    let window = number(a, "window", Compressed::window_for(budget.limit(), threads));
    let lists = Compressed::streamed(&index, &data, window).expect("the lists");
    let settings = lists.settings();
    let key = map::key(file.graph_identity().expect("an identity"), &options(a)).expect("a key");
    let tree = StoredMap::find(&file, &key)
        .expect("a tree")
        .expect("run `tree` first");
    let longest = (0..index.nodes())
        .map(|v| lists.degree(v))
        .max()
        .unwrap_or(0);
    let reader = Compressed::reader_bytes(
        index.nodes(),
        index.entries(),
        index.data_bytes(),
        longest,
        window,
        settings.batch_entries,
    );
    let start = Instant::now();
    let plan = match Plan::new(&tree, &memory, threads, reader, window) {
        Ok(plan) => plan,
        Err(e) => return println!("{{\"refused\": \"{e}\"}}"),
    };
    let planned = start.elapsed().as_secs_f64();
    let files = FileBytes {
        mapped: if source.as_slice().is_some() {
            source.len()
        } else {
            0
        },
        cached: source.len(),
    };
    let bytes = plan.peak() + index.heap_bytes() as u64;
    let bytes = bytes + reserve(threads, files, bytes);
    if a.contains_key("plan") {
        return println!(
            "{{\"pairs\": {}, \"passes\": {}, \"window\": {window}, \"plan_peak\": {}, \"index\": {}, \"process_plan\": {bytes}}}",
            plan.pairs,
            plan.passes,
            plan.peak(),
            index.heap_bytes(),
        );
    }
    let before = storage_read();
    let (mut seconds, mut made) = (Vec::new(), None);
    for _ in 0..number(a, "reps", 1) {
        drop(made.take());
        let start = Instant::now();
        let workers = NonZeroUsize::new(threads).expect("--threads > 0");
        let layout = par::with_threads(workers, || {
            layout::build(&tree, &lists, &memory, settings, &plan)
        });
        made = Some(layout.expect("a pool").expect("a layout"));
        seconds.push(start.elapsed().as_secs_f64());
    }
    let made = made.expect("one repetition");
    let (ledger, storage) = (budget.peak(), storage_read() - before);
    let process = everygraph_io::process_peak().map_or(0, |p| p.bytes);
    let group = group_peak();
    let leaf = tree.membership(&Memory::unlimited()).expect("the leaves");
    let leaf = leaf.as_slice().expect("one segment");
    let hash = hash(&made, leaf);
    println!(
        "{{\"threads\": {threads}, \"window\": {window}, \"regions\": {}, \"nodes\": {}, \
         \"index\": {}, \"stage_bytes\": {:?}, \"pairs\": {}, \"passes\": {}, \"plan_peak\": {}, \"process_plan\": {bytes}, \
         \"ledger_peak\": {ledger}, \"process_peak\": {process}, \"group_peak\": {group}, \
         \"plan_seconds\": {planned}, \"seconds\": {seconds:?}, \"lists_bytes\": {}, \
         \"lists_read\": {}, \"storage_read\": {storage}, \"hash\": \"{hash:016x}\"}}",
        tree.regions(),
        tree.nodes(),
        index.heap_bytes(),
        plan.stages.map(|s| [s.state, s.workers]),
        plan.pairs,
        plan.passes,
        plan.peak(),
        index.data_bytes(),
        lists.bytes_read(),
    );
    if a.contains_key("store") {
        let mut w = Writer::update(FileSink::open(&a["eg"]).expect("the file")).expect("open");
        let key = layout::key(key.graph(), &key).expect("a key");
        layout::store(&mut w, &key, &about(), &tree, &made).expect("stored");
        w.commit().expect("a commit");
    }
    let parents = tree.parents(&Memory::unlimited()).expect("the parents");
    let parents = parents.as_slice().expect("one segment");
    if let Some(out) = a.get("places") {
        places(&made, parents, leaf, Path::new(out));
        println!("{{\"node_area\": {:.4}}}", node_area(&made, parents, leaf));
    }
    if let Some(dir) = a.get("levels") {
        levels(parents, leaf, Path::new(dir));
    }
}

/// The bytes that the process read from storage so far, 0 where the system does not say.
fn storage_read() -> u64 {
    let io = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let line = io.lines().find_map(|l| l.strip_prefix("read_bytes: "));
    line.and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// The peak memory of the process's control group, the page cache included; 0 where there
/// is none.
fn group_peak() -> u64 {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let group = read("/proc/self/cgroup");
    let group = group.lines().find_map(|l| l.strip_prefix("0::"));
    let peak = group.map(|g| read(&format!("/sys/fs/cgroup{g}/memory.peak")));
    peak.and_then(|p| p.trim().parse().ok()).unwrap_or(0)
}

/// A hash (FNV-1a) of the bits of every disc.
fn hash(made: &Layout, leaf: &[u32]) -> u64 {
    let nodes = (0..).zip(leaf).map(|(v, &l)| made.node(v, l));
    let discs = made.discs().iter().copied().chain(nodes);
    discs.flatten().fold(0xCBF2_9CE4_8422_2325, |h, x| {
        (h ^ u64::from(x.to_bits())).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The disc of every region on the map, whose disc is the unit disc.
fn on_map(made: &Layout, parents: &[u32]) -> Vec<[f64; 3]> {
    let mut discs = vec![[0.0, 0.0, 1.0]; parents.len()];
    for x in 1..parents.len() {
        discs[x] = inside(discs[parents[x] as usize], made.discs()[x]);
    }
    discs
}

/// The disc `d` in the frame of the disc `[a, b, c]`.
fn inside([a, b, c]: [f64; 3], d: [f32; 3]) -> [f64; 3] {
    let [x, y, r] = d.map(f64::from);
    [a + c * x, b + c * y, c * r]
}

/// The share of the map that the discs of the nodes cover.
fn node_area(made: &Layout, parents: &[u32], leaf: &[u32]) -> f64 {
    let discs = on_map(made, parents);
    let radii = (0..).zip(leaf);
    radii
        .map(|(v, &l)| inside(discs[l as usize], made.node(v, l))[2].powi(2))
        .sum()
}

/// Writes the centre of every node on the map.
fn places(made: &Layout, parents: &[u32], leaf: &[u32], out: &Path) {
    let discs = on_map(made, parents);
    let mut bytes = Vec::with_capacity(8 * leaf.len());
    for (v, &l) in (0..).zip(leaf) {
        let [x, y, _] = inside(discs[l as usize], made.node(v, l));
        bytes.extend((x as f32).to_le_bytes());
        bytes.extend((y as f32).to_le_bytes());
    }
    std::fs::write(out, bytes).expect("the places");
}

/// Writes, for each depth, the region that holds each node there, or its leaf above it.
fn levels(parents: &[u32], leaf: &[u32], dir: &Path) {
    let mut depth = vec![0_u32; parents.len()];
    for x in 1..parents.len() {
        depth[x] = depth[parents[x] as usize] + 1;
    }
    let mut at: Vec<u32> = leaf.to_vec();
    std::fs::create_dir_all(dir).expect("the directory");
    for d in (1..=depth.iter().copied().max().unwrap_or(0)).rev() {
        let mut bytes = Vec::with_capacity(4 * at.len());
        for x in &mut at {
            if depth[*x as usize] > d {
                *x = parents[*x as usize];
            }
            bytes.extend(x.to_le_bytes());
        }
        std::fs::write(dir.join(format!("depth_{d}.u32")), bytes).expect("a depth");
    }
}

fn main() -> ExitCode {
    let mut it = std::env::args().skip(1);
    let command = it.next().unwrap_or_default();
    let mut a = HashMap::new();
    while let Some(k) = it.next() {
        a.insert(
            k.trim_start_matches("--").to_owned(),
            it.next().unwrap_or_default(),
        );
    }
    let threads = NonZeroUsize::new(number(&a, "threads", 1)).expect("--threads > 0");
    match command.as_str() {
        "encode" => encode(&a),
        "tree" => par::with_threads(threads, || tree(&a)).expect("a pool"),
        "run" => run(&a),
        _ => {
            eprintln!("usage: layout_bench encode|tree|run ... (see the source)");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
