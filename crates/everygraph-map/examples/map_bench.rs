// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The benchmark of the layout and of the builder of a map, on graph files.
//!
//! ```text
//! map_bench encode --csr DIR | --hubs DEGREE --out FILE.eg
//! map_bench tree --eg FILE.eg [--from SAME.eg] [--threads T] [--leaf L] [--fan-out F]
//! map_bench measures --eg FILE.eg [--threads T] [--leaf L] [--fan-out F] [--sums A,B]
//! map_bench layout --eg FILE.eg [--threads T] [--leaf L] [--fan-out F] [--reps R]
//!     [--source mmap|file|direct] [--window BYTES] [--budget-mib M | --budget B]
//!     [--plan 1] [--store 1] [--places FILE.f32] [--levels DIR]
//! map_bench map --eg FILE.eg --out FILE.egmap [--scratch FILE] [--threads T]
//!     [--leaf L] [--fan-out F] [--source mmap|file|direct] [--budget-mib M | --budget B]
//!     [--plan 1] [--counted events,pairs,A] [--names CHARACTERS|ids|hex] [--no-search 1]
//! map_bench about|check --map FILE.egmap
//! map_bench find --map FILE.egmap --texts A,B
//! ```
//!
//! `encode` writes a graph file from a symmetric CSR directory (`offsets.u64`,
//! `targets.u32`), or of the oracle's hub-heavy graph: three hubs of DEGREE neighbours in
//! a sparse body of 1.5 times as many nodes. `tree` runs Leiden and builds and stores the
//! map tree with the default options, but for `--leaf` and `--fan-out`; it reads the graph
//! from the map of `--from`, another copy of the file, or else from its bytes in memory,
//! a directed one as its undirected projection,
//! and prints the time and the peaks of each phase and the bytes that the tree added.
//!
//! `measures` stores what the map counts: the pairs, which the layout reads too, the events and
//! the columns of `--sums`.
//!
//! `layout` lays that tree out and prints one JSON line (with `--plan`, only its plan): the
//! plan and the budget of a process that runs it (`process_plan`: with the index and the
//! reserve), the times of the plan and of every repetition, the peak of the ledger, of the
//! process and of its control group, the bytes that the layout asked the graph's lists for
//! and those that the system read from storage, and a hash of the layout's bits. The
//! budget is the ledger's (bytes with `--budget`), and holds the graph's index too.
//! `--places` writes the absolute centre of every node (`f32` pairs), what the measures of
//! ADR 0017 read, and prints the share of the map that the discs of the nodes cover.
//! `--levels DIR` writes the region that holds each node at each depth (`depth_D.u32`).
//!
//! `map` builds the map file of the stored tree, layout and measures, with the numbers of the
//! nodes as their names, filled up to `--names` characters, or their identifiers in the graph
//! file, or addresses of 40 hexadecimal digits, and prints one JSON line: as `layout`, the seconds
//! of each stage, the bytes that it read of the lists, and the peak of the stage of the names.
//! `about` prints what is in a map file: the bytes of its arrays and its tiles, what the labels leave
//! out, and which regions the rule of 9/10 (ADR 0043) does not draw. `check` runs the
//! whole-file check. `find` looks each of `--texts` up, as a whole identifier and as the first
//! letters of others, and prints the requests and the bytes of the open and of each step.

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use everygraph_community::map::measure::{self, Counted};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{Options, leiden};
use everygraph_core::{
    AccessHint, Budget, ByteSource, FileBytes, InsufficientBudget, Memory, MemoryAccountant,
    MemoryKind, MemorySource, Pages, ReadError, par, reserve,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex};
use everygraph_format::container::{Container, Provenance, Writer};
use everygraph_io::{FileSink, FileSource, MmapSource};
use everygraph_kernels::edge_map::{Compressed, Raw, Settings, Source};
use everygraph_map::builder;
use everygraph_map::egmap::{MapReader, Node, RegionKind, Tile};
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
        engine: "map_bench".into(),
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

fn directed<S: ByteSource>(file: &Container<S>) -> bool {
    let record = file.provenance("adjacency.out.index").expect("a record");
    record.is_some_and(|r| r.parameters.get("directed").is_some_and(|d| d == "true"))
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
    let file = Container::open(source).expect("a container");
    let index = index_of(&file);
    let data = file.section("adjacency.out.data").expect("the lists");
    let lists = Compressed::mapped(&index, &data).expect("the lists");
    if directed(&file) {
        let bytes = data.as_slice().expect("the file in memory");
        let (offsets, targets) = projection(&Adjacency::new(&index, bytes).expect("the lists"));
        rooted(a, &Raw::new(&offsets, &targets).expect("the projection"));
    } else {
        rooted(a, &lists);
    }
}

/// The lists of the undirected projection of a directed graph.
fn projection(lists: &Adjacency<'_>) -> (Vec<u64>, Vec<u32>) {
    let index = lists.index();
    let n = index.nodes() as usize;
    let (mut offsets, mut targets) = (vec![0; n + 1], vec![0; index.entries() as usize]);
    lists
        .decode_all(&mut offsets, &mut targets)
        .expect("the lists");
    let mut both = Vec::with_capacity(2 * targets.len());
    for u in 0..n {
        for &v in &targets[offsets[u] as usize..offsets[u + 1] as usize] {
            both.extend([(u as u32, v), (v, u as u32)]);
        }
    }
    both.sort_unstable();
    both.dedup();
    let mut offsets = vec![0_u64; n + 1];
    both.iter().for_each(|&(u, _)| offsets[u as usize + 1] += 1);
    (0..n).for_each(|u| offsets[u + 1] += offsets[u]);
    (offsets, both.into_iter().map(|(_, v)| v).collect())
}

/// Finds the communities of `lists`, and stores their map tree.
fn rooted<G: Source>(a: &Args, lists: &G) {
    let (settings, o) = (Settings::default(), options(a));
    let found = phase("leiden", |memory| {
        leiden(lists, memory, settings, &Options::default()).expect("Leiden")
    });
    let partition = found.membership.as_slice().expect("one segment");
    let t = phase("map::build", |memory| {
        map::build(lists, memory, settings, partition, &o).expect("the tree")
    });
    let size = || std::fs::metadata(&a["eg"]).map_or(0, |m| m.len());
    let before = size();
    phase("map::store", |memory| {
        let sink = FileSink::open(&a["eg"]).expect("the file");
        let mut w = Writer::update(sink).expect("a container");
        let key = map::key(w.graph_identity().expect("an identity"), &o).expect("a key");
        map::store(&mut w, &key, &about(), lists, memory, settings, &t).expect("stored");
        w.commit().expect("a commit");
    });
    println!(
        "{{\"stored_bytes\": {}, \"regions\": {}, \"depth\": {}, \"cover\": {}, \"whole\": {:?}}}",
        size() - before,
        t.parent.len(),
        t.shape.depth,
        t.shape.cover,
        [u64::from(t.shape.whole.0), t.shape.whole.1],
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

/// What runs on the graph file, whatever reads it.
trait Run {
    fn run<S: ByteSource + Sync>(a: &Args, source: &S);
}

struct LayOut;

impl Run for LayOut {
    fn run<S: ByteSource + Sync>(a: &Args, source: &S) {
        laid(a, source);
    }
}

fn run<R: Run>(a: &Args) {
    let path = &a["eg"];
    match a.get("source").map_or("mmap", String::as_str) {
        // What writes to the file does not map it.
        "mmap" if !a.contains_key("store") => R::run(a, &MmapSource::open(path).expect("the file")),
        "mmap" | "file" => R::run(a, &FileSource::open(path).expect("the file")),
        "direct" => R::run(a, &FileSource::open_direct(path).expect("the file")),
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
    let held = memory.reserve("graph index", MemoryKind::Anonymous, index.heap_bytes());
    let _held = held.expect("the graph's index");
    let data = file.section("adjacency.out.data").expect("the lists");
    let window = number(a, "window", Compressed::window_for(budget.limit(), threads));
    let lists = Compressed::streamed(&index, &data, window).expect("the lists");
    let (settings, directed) = (lists.settings(), directed(&file));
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
    let bytes = plan.peak() + index.heap_bytes();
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
            layout::build(&tree, &lists, directed, &memory, settings, &plan)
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

/// Stores the measures that a map counts.
fn measures(a: &Args) {
    let bytes = std::fs::read(&a["eg"]).expect("the graph file");
    let file = Container::open(MemorySource::new(&bytes[..])).expect("a container");
    let id = file.graph_identity().expect("an identity");
    let key = map::key(id, &options(a)).expect("a key");
    let tree = StoredMap::find(&file, &key).expect("a tree");
    let tree = tree.expect("run `tree` first");
    let mut w = Writer::update(FileSink::open(&a["eg"]).expect("the file")).expect("open");
    for of in counted(a, "sums", vec![Counted::Pairs, Counted::Events]) {
        let start = Instant::now();
        let memory = Memory::unlimited();
        let made = measure::measure(&file, &tree, &of, &memory, Settings::default());
        let made = made.expect("a measure");
        let key = measure::key(id, &key, &of).expect("a key");
        measure::store(&mut w, &key, &about(), &made).expect("stored");
        let seconds = start.elapsed().as_secs_f64();
        println!("{{\"measure\": \"{of}\", \"seconds\": {seconds}}}");
    }
    w.commit().expect("a commit");
}

/// `all`, and what the option `name` lists.
fn counted(a: &Args, name: &str, mut all: Vec<Counted>) -> Vec<Counted> {
    let names = a.get(name).into_iter().flat_map(|names| names.split(','));
    all.extend(names.map(|name| match name {
        "pairs" => Counted::Pairs,
        "events" => Counted::Events,
        column => Counted::Sum(column.to_owned()),
    }));
    all
}

/// A source that counts the bytes that are read from the lists of the graph, unless it is
/// mapped.
struct Watched<'a, S> {
    source: &'a S,
    lists: Range<u64>,
    read: Arc<AtomicU64>,
    requests: AtomicU64,
}

impl<S: ByteSource> ByteSource for Watched<'_, S> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<(), ReadError> {
        if self.lists.contains(&offset) {
            self.read.fetch_add(out.len() as u64, Ordering::Relaxed);
            self.requests.fetch_add(1, Ordering::Relaxed);
        }
        self.source.read_at(offset, out)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.source.as_slice()
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        self.source.advise(range, hint);
    }
}

struct Built;

impl Run for Built {
    fn run<S: ByteSource + Sync>(a: &Args, source: &S) {
        let file = Container::open(source).expect("a container");
        let data = file.get("adjacency.out.data").expect("the lists");
        let lists = data.offset..data.offset + data.len;
        drop(file);
        let read = Arc::default();
        built(
            a,
            &Watched {
                source,
                lists,
                read,
                requests: AtomicU64::new(0),
            },
        );
    }
}

/// The ledger of a build, with when each of its stages after the first began, at the first
/// buffer that the stage alone has, and what was read of the lists until then. The first stage is
/// that of the names, which has its peak apart.
struct Staged {
    ledger: Budget,
    read: Arc<AtomicU64>,
    began: Mutex<[Option<(Instant, u64)>; 6]>,
    names_peak: AtomicU64,
}

impl MemoryAccountant for Staged {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let first = [
            &["map order"][..],
            &["map events", "map degrees"],
            &["map matrix"],
            &["map discs"],
            &["map tile pairs"],
            &["map metadata"],
        ];
        if let Some(stage) = first.iter().position(|of| of.contains(&purpose)) {
            let mut began = self.began.lock().expect("no panic");
            if stage == 0 && began[0].is_none() {
                let peak = self.ledger.peak();
                self.names_peak.store(peak, Ordering::Relaxed);
            }
            began[stage].get_or_insert_with(|| self.now());
        }
        self.ledger.try_reserve(purpose, kind, bytes)
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        self.ledger.release(purpose, kind, bytes);
    }

    fn available(&self) -> u64 {
        self.ledger.available()
    }

    fn pages(&self) -> Pages {
        self.ledger.pages()
    }
}

impl Staged {
    fn now(&self) -> (Instant, u64) {
        (Instant::now(), self.read.load(Ordering::Relaxed))
    }

    /// The seconds of each stage of a build that ran from `start` to `end`, and the bytes that
    /// it read of the lists.
    fn stages(&self, start: (Instant, u64), end: (Instant, u64)) -> (Vec<f64>, Vec<u64>) {
        let began = *self.began.lock().expect("no panic");
        let at = std::iter::once(start).chain(began.into_iter().flatten());
        let at: Vec<(Instant, u64)> = at.chain([end]).collect();
        let stages = at.windows(2);
        stages
            .map(|w| ((w[1].0 - w[0].0).as_secs_f64(), w[1].1 - w[0].1))
            .unzip()
    }
}

/// What the nodes of a graph are identified by (`docs/spec/eg-ids.md`).
enum Texts {
    Bytes { ends: Vec<u64>, bytes: Vec<u8> },
    Numbers(Vec<u64>),
}

impl Texts {
    /// Those in `file`.
    ///
    /// # Panics
    ///
    /// For identifiers that are neither texts nor numbers of a dense set.
    fn of<S: ByteSource>(file: &Container<S>) -> Self {
        let read = |name: &str| {
            let section = file.section(name).ok()?;
            let mut bytes = vec![0; section.len() as usize];
            section.read_at(0, &mut bytes).expect("the identifiers");
            Some(bytes)
        };
        let words = |bytes: Vec<u8>| -> Vec<u64> {
            let words = bytes.chunks_exact(8);
            words
                .map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes")))
                .collect()
        };
        if let Some(dense) = read("ids.dense") {
            let words = words(dense);
            let bits = (0..words.len() * 64).filter(|k| words[k / 64] >> (k % 64) & 1 == 1);
            return Self::Numbers(bits.map(|k| k as u64).collect());
        }
        Self::Bytes {
            ends: words(read("ids.key_offsets").expect("texts or a dense set")),
            bytes: read("ids.keys").expect("the keys"),
        }
    }

    fn of_node(&self, v: u32) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Numbers(keys) => keys[v as usize].to_string().into(),
            Self::Bytes { ends, bytes } => {
                let [from, to] = [0, 1].map(|i| ends[v as usize + i] as usize);
                String::from_utf8_lossy(&bytes[from..to])
            }
        }
    }
}

fn built<S: ByteSource + Sync>(a: &Args, source: &Watched<'_, S>) {
    use std::fmt::Write as _;

    let threads = number(a, "threads", 1);
    let budget = number(a, "budget", number(a, "budget-mib", u64::MAX >> 20) << 20);
    let staged = Arc::new(Staged {
        ledger: Budget::new(budget).with_pages(everygraph_io::PAGES),
        read: Arc::clone(&source.read),
        began: Mutex::default(),
        names_peak: AtomicU64::new(0),
    });
    let memory = Memory::from(Arc::clone(&staged));
    let file = Container::open(source).expect("a container");
    let index = index_of(&file);
    let held = index.heap_bytes();
    let _held = memory.reserve("graph index", MemoryKind::Anonymous, held);
    let key = map::key(file.graph_identity().expect("an identity"), &options(a)).expect("a key");
    let asked = a.get("names").map(String::as_str);
    let texts = (asked == Some("ids")).then(|| Texts::of(&file));
    let filled: usize = match asked {
        Some("ids" | "hex") => 1,
        _ => number(a, "names", 1),
    };
    // No path: a map says nothing of the machine that made it.
    let name = Path::new(&a["eg"]).file_stem().expect("a file");
    let request = builder::Request {
        file: &file,
        lists: &index,
        tree: &key,
        counted: &counted(a, "counted", Vec::new()),
        // `tree` runs Leiden without weights.
        weight: &Counted::Pairs,
        layers: &[],
        label: None,
        stored: true,
        names: &|v, out| {
            if let Some(texts) = &texts {
                out.push_str(&texts.of_node(v));
            } else if asked == Some("hex") {
                // 40 digits that nothing compresses, as an address has.
                let mixed = |i: u64| {
                    let z = (u64::from(v) * 3 + i + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    let z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
                    z ^ z >> 31
                };
                let [a, b, c] = [mixed(0), mixed(1), mixed(2) >> 32];
                write!(out, "0x{a:016x}{b:016x}{c:08x}").expect("a text");
            } else {
                write!(out, "{v:0filled$}").expect("a text");
            }
            Ok(())
        },
        types: &[],
        search: !a.contains_key("no-search"),
        name: name.to_str().expect("a name in UTF-8"),
        description: "",
        attribution: "",
        engine: "map_bench",
        seed: 0,
        stop: &|| false,
    };
    let start = Instant::now();
    let plan = match builder::Plan::new(&request, &memory, threads) {
        Ok(plan) => plan,
        Err(e) => return println!("{{\"refused\": \"{e}\"}}"),
    };
    let planned = start.elapsed().as_secs_f64();
    for stage in &plan.stages {
        println!(
            "{{\"stage\": \"{}\", \"state\": {}, \"workers\": {}, \"part\": {}}}",
            stage.name, stage.state, stage.workers, stage.part,
        );
    }
    println!(
        "{{\"peak\": {}, \"search\": {}, \"scratch\": {}, \"ranges\": {}, \"passes\": {}, \"tiles\": {}, \"plan_seconds\": {planned}}}",
        plan.peak(),
        plan.search,
        plan.scratch,
        plan.ranges,
        plan.passes,
        plan.tiles,
    );
    if a.contains_key("plan") {
        return;
    }
    let before = storage_read();
    let mut out = FileSink::create(&a["out"]).expect("the map file");
    let mut scratch = a
        .get("scratch")
        .map(|path| FileSink::create(path).expect("the scratch"));
    let start = staged.now();
    let workers = NonZeroUsize::new(threads).expect("--threads > 0");
    let left = par::with_threads(workers, || {
        builder::build(&request, &memory, &plan, &mut out, scratch.as_mut())
    });
    let end = staged.now();
    let left = match left.expect("a pool") {
        Ok(left) => left,
        Err(e) => return println!("{{\"failed\": \"{e}\"}}"),
    };
    let (ledger, storage) = (staged.ledger.peak() - held, storage_read() - before);
    let process = everygraph_io::process_peak().map_or(0, |p| p.bytes);
    let (seconds, read) = staged.stages(start, end);
    println!(
        "{{\"threads\": {threads}, \"seconds\": {}, \"stage_seconds\": {seconds:.2?}, \"index\": {held}, \"ledger_peak\": {ledger}, \
         \"names_peak\": {}, \"process_peak\": {process}, \"group_peak\": {}, \"scratch\": {}, \"left_out\": {}, \"lists_bytes\": {}, \
         \"stage_lists_read\": {read:?}, \"storage_read\": {storage}, \"hash\": \"{:016x}\"}}",
        (end.0 - start.0).as_secs_f64(),
        staged.names_peak.load(Ordering::Relaxed) - held,
        group_peak(),
        scratch.map_or(0, |s| s.len()),
        left.len(),
        index.data_bytes(),
        hash_of(&std::fs::read(&a["out"]).expect("the map")),
    );
}

/// A hash (FNV-1a) of `bytes`, 8 at a time.
fn hash_of(bytes: &[u8]) -> u64 {
    let words = bytes.chunks(8).map(|c| {
        let mut word = [0; 8];
        word[..c.len()].copy_from_slice(c);
        u64::from_le_bytes(word)
    });
    words.fold(0xCBF2_9CE4_8422_2325, |h, x| {
        (h ^ x).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The values of the array `name` of a map.
fn array<const W: usize, T>(
    map: &MapReader<FileSource>,
    name: &str,
    from: fn([u8; W]) -> T,
) -> Vec<T> {
    let Some(section) = map.section(name).cloned() else {
        return Vec::new();
    };
    let chunks = section.count.div_ceil(section.chunk.into());
    let bytes = (0..chunks).map(|i| map.chunk(&section, i).expect("a chunk"));
    let of = |b: Vec<u8>| -> Vec<T> { b.as_chunks().0.iter().map(|b| from(*b)).collect() };
    bytes.flat_map(of).collect()
}

/// The median and the largest.
fn spread(mut all: Vec<usize>) -> [usize; 2] {
    all.sort_unstable();
    [all.get(all.len() / 2), all.last()].map(|v| v.copied().unwrap_or(0))
}

fn about_map(a: &Args) {
    let map = MapReader::open(FileSource::open(&a["map"]).expect("the file")).expect("a map");
    let info = map.info();
    println!(
        "{{\"nodes\": {}, \"regions\": {}, \"pairs\": {}, \"tiles\": {}, \"deepest\": {}, \"undrawn\": {}}}",
        info.nodes,
        info.regions,
        info.edges,
        map.tile_count(),
        map.max_zoom(),
        map.metadata().undrawn_nodes,
    );
    for s in map.sections() {
        println!(
            "{{\"array\": \"{}\", \"count\": {}, \"bytes\": {}, \"in_file\": {}}}",
            s.name,
            s.count,
            s.count * s.element.width() as u64,
            s.len,
        );
    }
    about_tiles(&map);
    about_rule(&map);
}

/// The sizes of the tiles, zoom by zoom and all together, and the names that no view shows.
fn about_tiles(map: &MapReader<FileSource>) {
    #[derive(Default)]
    struct Of {
        entities: Vec<usize>,
        bytes: Vec<usize>,
        gzip: Vec<usize>,
        /// Tiles that hold the edges of regions, and no node.
        outlines: usize,
        /// Tiles that hold one region, which covers them.
        inside: usize,
    }
    let mut zooms: BTreeMap<u8, Of> = BTreeMap::new();
    let deepest = map.max_zoom();
    // The nodes with at least twice the least radius, and the others; and of each those whose
    // name is not on at the deepest zoom, nor 1, 2, 3 and 4 zooms past it.
    let mut unnamed = [[0_u64; 6]; 2];
    let mut all = Of::default();
    let least = |t: &Tile| t.nodes.iter().map(|v| v.r).fold(1.0, f32::min);
    let mut smallest = 1.0_f32;
    let each = |t: Tile| {
        smallest = smallest.min(least(&t));
        Ok::<(), everygraph_map::egmap::EgmapError>(())
    };
    map.for_each_tile(each).expect("the tiles");
    let each = |t: Tile| {
        let bytes = t.encode().expect("a tile");
        // As the writer does.
        let gzip = flate2::Compression::new(9);
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), gzip);
        gzip.write_all(&bytes).expect("a buffer");
        let gzip = gzip.finish().expect("a buffer").len();
        let bare = t.nodes.is_empty();
        let inside = t.regions.len() == 1 && t.regions[0].id == t.cover;
        for of in [&mut all, zooms.entry(t.z).or_default()] {
            of.entities.push(t.regions.len() + t.nodes.len());
            of.bytes.push(bytes.len());
            of.gzip.push(gzip);
            of.outlines += usize::from(bare && !inside);
            of.inside += usize::from(bare && inside);
        }
        // A node is counted in the tile of its first zoom that holds its centre.
        let at = |v: f32| (f64::from(v) * f64::from(1_u32 << t.z)) as u32;
        let own = |v: &&Node| v.zmin == t.z && (at(v.x), at(v.y)) == (t.x, t.y);
        for v in t.nodes.iter().filter(own) {
            let of = &mut unnamed[usize::from(v.r < 2.0 * smallest)];
            of[0] += 1;
            for (count, zoom) in of[1..].iter_mut().zip(deepest..) {
                *count += u64::from(v.z_on.is_none_or(|q| q > 4 * zoom));
            }
        }
        Ok::<(), everygraph_map::egmap::EgmapError>(())
    };
    map.for_each_tile(each).expect("the tiles");
    let print = |name: String, of: Of| {
        println!(
            "{{\"zoom\": {name}, \"tiles\": {}, \"gzip_bytes\": {}, \"entities\": {:?}, \"decoded\": {:?}, \"gzip\": {:?}, \"outlines_alone\": {}, \"inside_one\": {}}}",
            of.bytes.len(),
            of.gzip.iter().sum::<usize>(),
            spread(of.entities),
            spread(of.bytes),
            spread(of.gzip),
            of.outlines,
            of.inside,
        );
    };
    zooms
        .into_iter()
        .for_each(|(z, of)| print(z.to_string(), of));
    print("\"all\"".into(), all);
    for (name, [nodes, past @ ..]) in ["larger", "smallest"].iter().zip(unnamed) {
        println!("{{\"{name}_nodes\": {nodes}, \"unnamed_at_deepest_and_1_to_4_past\": {past:?}}}");
    }
}

/// The regions that are not drawn because they fill the region around them.
fn about_rule(map: &MapReader<FileSource>) {
    let parent = array(map, "regions.parent", u32::from_le_bytes);
    let kind = array(map, "regions.kind", |[k]: [u8; 1]| k);
    let nodes = array(map, "regions.nodes", u64::from_le_bytes);
    let disc = array(map, "regions.disc", f32::from_le_bytes);
    let main = array(map, "regions.main", u32::from_le_bytes);
    let main = |g: usize| &main[3 * g..3 * g + 3];
    let r = |g: usize| f64::from(disc[3 * g + 2]);
    let (mut children, mut drawn) = (vec![0; parent.len()], vec![0.0; parent.len()]);
    parent
        .iter()
        .skip(1)
        .for_each(|&p| children[p as usize] += 1);
    let aggregate = |g: usize| kind[g] == RegionKind::Aggregate.code();
    // What is not drawn: aggregates in aggregates, only children, and those with siblings.
    let (mut folded, mut only, mut others) = (0, 0, Vec::new());
    // Of the last, those whose main members are not all those of the region around them.
    let mut unnamed = 0;
    for g in 1..parent.len() {
        let p = parent[g] as usize;
        let fills = drawn[p] > 0.0 && 10.0 * r(g) > 9.0 * drawn[p];
        drawn[g] = drawn[p];
        if aggregate(g) && aggregate(p) {
            folded += 1;
        } else if !fills {
            drawn[g] = r(g);
        } else if children[p] == 1 {
            only += 1;
        } else {
            others.push((nodes[g], nodes[p], children[p] - 1, r(g) / r(p), g));
            unnamed += usize::from(main(g) != main(p));
        }
    }
    others.sort_unstable_by(|a, b| b.partial_cmp(a).expect("finite"));
    println!(
        "{{\"regions\": {}, \"folded_aggregates\": {folded}, \"hidden\": {}, \"only_children\": {only}, \"with_siblings\": {}, \"of_them_other_main_members\": {unnamed}, \"largest\": {:?}}}",
        parent.len() - 1,
        only + others.len(),
        others.len(),
        &others[..others.len().min(9)],
    );
}

/// What each of `--texts` finds, one after the other in one search, as the requests of a reader
/// and their bytes.
fn find(a: &Args) {
    let file = FileSource::open(&a["map"]).expect("the file");
    let read = Arc::new(AtomicU64::new(0));
    let watched = Watched {
        lists: 0..file.len(),
        source: &file,
        read: Arc::clone(&read),
        requests: AtomicU64::new(0),
    };
    let requests = &watched.requests;
    let map = MapReader::open(&watched).expect("a map");
    let taken = || {
        (
            requests.swap(0, Ordering::Relaxed),
            read.swap(0, Ordering::Relaxed),
        )
    };
    println!("{{\"open\": {:?}}}", taken());
    let Some(mut search) = map.search() else {
        return println!("{{\"search\": null}}");
    };
    println!("{{\"levels\": {}}}", search.levels());
    for text in a["texts"].split(',') {
        let exact = search.exact(text).expect("a search");
        let of_exact = taken();
        let begin = search.beginning(text).expect("a search");
        let of_beginning = taken();
        let first = search.names(begin.start..begin.end.min(begin.start + 5));
        let first = first.expect("the names");
        let first: Vec<_> = first.iter().map(|n| (&n.text, n.node)).collect();
        println!(
            "{{\"text\": \"{text}\", \"exact\": {exact:?}, \"of_exact\": {of_exact:?}, \"begin\": {}, \
             \"of_beginning\": {of_beginning:?}, \"first\": {first:?}, \"of_first\": {:?}}}",
            begin.end - begin.start,
            taken(),
        );
    }
}

/// The whole-file check, and what it counts.
fn check(a: &Args) {
    let map = MapReader::open(FileSource::open(&a["map"]).expect("the file")).expect("a map");
    let budget = Arc::new(Budget::new(u64::MAX).with_pages(everygraph_io::PAGES));
    let start = Instant::now();
    let found = map.verify(&Memory::from(Arc::clone(&budget)));
    let seconds = start.elapsed().as_secs_f64();
    let process = everygraph_io::process_peak().map_or(0, |p| p.bytes);
    println!(
        "{{\"seconds\": {seconds}, \"ledger_peak\": {}, \"process_peak\": {process}, \"found\": \"{found:?}\"}}",
        budget.peak(),
    );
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
        "layout" => run::<LayOut>(&a),
        "measures" => par::with_threads(threads, || measures(&a)).expect("a pool"),
        "map" => run::<Built>(&a),
        "about" => about_map(&a),
        "find" => find(&a),
        "check" => par::with_threads(threads, || check(&a)).expect("a pool"),
        _ => {
            eprintln!(
                "usage: map_bench encode|tree|layout|measures|map|about|find|check ... (see the source)"
            );
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
