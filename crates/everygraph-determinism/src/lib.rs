// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The determinism suite (ADR 0014): a deterministic operation gives the same bits at any
//! thread count, chunking, source and repetition. A development crate
//! (`publish = false`): nothing shipped depends on it.
//!
//! - [`grid`]: the configurations a result must not depend on: 1, 2, 3, 8 and 32
//!   threads (32 oversubscribes a CI runner's 4 cores), tasks of 64 and 65,536 entries,
//!   and the sources of the edge-map framework in each read mode ([`Kind`]).
//! - [`same`] runs one operation at every configuration and fails with every
//!   configuration whose result differs from the first.
//! - [`kernels`], [`directed_kernels`] and [`communities`] hash the whole output (columns,
//!   validity and facts) of every call of every deterministic entry of the registry
//!   (`everygraph_engine::operations`, `Entry::variants`) on undirected lists, with
//!   weights for a call that reads them, and on the out- and in-lists of directed graphs,
//!   of the kernels the registry does not list yet,
//!   and of Leiden with its options (BLAKE3 over the little-endian bytes, floats by their
//!   bits).
//!
//! Below the release tier of the tests (`everygraph_oracle::tier`) the grid is a sample in
//! which every thread count, chunking and source appears; at `EVERYGRAPH_TIER=release`
//! (the nightly job of `.github/workflows/determinism.yml`) it is every combination for
//! the raw lists and the mapped codec, and each other source once per graph ([`grid`]
//! says why). Either way the first
//! configuration runs again at the end.

#![forbid(unsafe_code)]
// A test tool: small buffers outside any budget, and generated graphs whose ids fit u32.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::cast_possible_truncation,
    clippy::missing_panics_doc,
    missing_debug_implementations
)]

use std::fmt::Debug;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use everygraph_community::{Communities, EdgeWeights, Options, leiden, leiden_weighted};
use everygraph_core::{Memory, NodeArray, ReadMode, par};
use everygraph_engine::run::{self, Call, Column, KernelInput, Output, RunError};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Raw, Settings, Source};
use everygraph_kernels::operation::{KernelSource as Dispatched, Representation, Value};
use everygraph_kernels::pagerank::{self, Eigenvector};
use everygraph_kernels::result::Fact;
use everygraph_kernels::sssp::{Sssp, sssp};
use everygraph_kernels::weights::Weights;
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::{TestTier, tier};

/// Whether the whole grid runs: `EVERYGRAPH_TIER=release`.
#[must_use]
pub fn full() -> bool {
    tier() == TestTier::Release
}

/// Thread counts.
pub const THREADS: [usize; 5] = [1, 2, 3, 8, 32];
/// Entries per task; each comes with its own decode batch.
pub const CHUNKS: [(u64, usize); 2] = [(64, 7), (1 << 16, 8192)];

/// Where the lists come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Raw CSR arrays in memory.
    Raw,
    /// The adjacency codec over a heap buffer.
    Heap,
    /// The adjacency codec over a memory map: [`ReadMode::Mapped`].
    Mapped,
    /// The adjacency codec read from a file in windows through the page cache:
    /// [`ReadMode::Buffered`].
    Buffered,
    /// The adjacency codec read from a file in windows around the page cache where the
    /// platform can: [`ReadMode::Direct`].
    Direct,
}

/// Every kind.
pub const KINDS: [Kind; 5] = [
    Kind::Raw,
    Kind::Heap,
    Kind::Mapped,
    Kind::Buffered,
    Kind::Direct,
];

/// One way to run an operation.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Threads of the pool.
    pub threads: usize,
    /// Entries per task, and per decode batch.
    pub chunk: (u64, usize),
    /// The source.
    pub kind: Kind,
}

impl Config {
    /// The plan's settings.
    #[must_use]
    pub fn settings(&self) -> Settings {
        Settings {
            chunk_entries: self.chunk.0,
            batch_entries: self.chunk.1,
            ..Settings::default()
        }
    }
}

/// The configurations: when [`full`], every thread count and chunking for the raw lists
/// and the mapped codec, and each other kind once, at a thread count and chunking turned
/// by `turn`; else each thread count once, with the chunkings and kinds turned by `turn`
/// so that a test over many graphs meets every pair. Then the first configuration again:
/// a repeated run.
///
/// The codec decodes the bytes it is given, wherever they are: the heap and the map hold
/// the same bytes, and a stream reads them (`tests/read_modes.rs` runs every operation in
/// every read mode). What depends on the thread count and the chunking is the framework's,
/// which the raw lists and the mapped codec cover at every pair. A stream at every pair,
/// direct reads included, took the full grid past its time on the runners, whose drive
/// serves each direct read.
#[must_use]
pub fn grid(turn: usize) -> Vec<Config> {
    let mut out = Vec::new();
    for (i, threads) in THREADS.into_iter().enumerate() {
        if full() {
            for chunk in CHUNKS {
                for kind in [Kind::Raw, Kind::Mapped] {
                    out.push(Config {
                        threads,
                        chunk,
                        kind,
                    });
                }
            }
        } else {
            out.push(Config {
                threads,
                chunk: CHUNKS[(i + turn) % CHUNKS.len()],
                kind: KINDS[(i + turn / 2) % KINDS.len()],
            });
        }
    }
    if full() {
        for kind in [Kind::Heap, Kind::Buffered, Kind::Direct] {
            out.push(Config {
                threads: THREADS[turn % THREADS.len()],
                chunk: CHUNKS[turn / THREADS.len() % CHUNKS.len()],
                kind,
            });
        }
    }
    out.push(out[0]);
    out
}

/// `f` on a pool of `threads` threads.
pub fn on<R: Send>(threads: usize, f: impl FnOnce() -> R + Send) -> R {
    par::with_threads(NonZeroUsize::new(threads).expect("threads"), f).expect("a pool")
}

/// Runs `f` at every configuration of `grid`, each on its own pool, up to eight at once,
/// and returns the first result.
///
/// # Panics
///
/// With the name and configuration of every result that differs from the first, or with
/// the panic of a run.
pub fn same<T: PartialEq + Debug + Send>(
    what: &str,
    grid: &[Config],
    f: impl Fn(Config) -> T + Sync,
) -> T {
    let mut results = grid
        .iter()
        .copied()
        .zip(at_once(grid, |c| on(c.threads, || f(c))));
    let (first_config, first) = results.next().expect("a configuration");
    let differ: Vec<String> = results
        .filter(|(_, r)| *r != first)
        .map(|(c, r)| format!("{c:?}: {r:?}"))
        .collect();
    assert!(
        differ.is_empty(),
        "{what}: differs from {first_config:?} ({first:?}) at\n{}",
        differ.join("\n")
    );
    first
}

/// Configurations run at once by [`same`]: each holds its own copy of the working data,
/// so the cap bounds the memory of a release-tier test.
const AT_ONCE: usize = 8;

/// `f` of each configuration in order, at most [`AT_ONCE`] and the process's cores at
/// once.
fn at_once<T: Send>(grid: &[Config], f: impl Fn(Config) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(AT_ONCE));
    let mut out: Vec<Option<T>> = grid.iter().map(|_| None).collect();
    std::thread::scope(|s| {
        let runs: Vec<_> = (0..workers.min(grid.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&c) = grid.get(i) else { break done };
                        done.push((i, f(c)));
                    }
                })
            })
            .collect();
        for run in runs {
            let done = run.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
            for (i, r) in done {
                out[i] = Some(r);
            }
        }
    });
    out.into_iter()
        .map(|r| r.expect("every configuration ran"))
        .collect()
}

/// A weight log-uniform over 2^-20 to 2^21 from `rng`: a random exponent and mantissa.
/// Such weights make a float sum depend on its order, where unit weights do not
/// (`docs/spec/numerics.md`, R15a).
pub fn wide_weight(rng: &mut SplitMix64) -> f64 {
    let exponent = 1023 - 20 + rng.below(41);
    f64::from_bits(exponent << 52 | rng.next_u64() >> 12)
}

/// Lists with one weight per entry: of an undirected graph, each pair in both lists and a
/// kept loop once ([`Lists::undirected`]), or the out- or in-lists of a directed graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Lists {
    /// `n + 1` offsets.
    pub offsets: Vec<u64>,
    /// The neighbours, increasing in each list.
    pub targets: Vec<u32>,
    /// The weight of each entry: the pair's.
    pub weights: Vec<f64>,
}

impl Lists {
    /// From pairs and their weights; of a repeated pair the first is kept.
    #[must_use]
    pub fn undirected(n: u32, pairs: impl IntoIterator<Item = (u32, u32, f64)>) -> Self {
        let mut entries: Vec<(u32, u32, f64)> = pairs
            .into_iter()
            .flat_map(|(u, v, w)| [(u, v, w), (v, u, w)])
            .collect();
        entries.sort_by_key(|e| (e.0, e.1));
        entries.dedup_by_key(|e| (e.0, e.1));
        let mut offsets = vec![0_u64; n as usize + 1];
        for e in &entries {
            offsets[e.0 as usize + 1] += 1;
        }
        for v in 0..n as usize {
            offsets[v + 1] += offsets[v];
        }
        Self {
            offsets,
            targets: entries.iter().map(|e| e.1).collect(),
            weights: entries.iter().map(|e| e.2).collect(),
        }
    }

    /// The node count.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        (self.offsets.len() - 1) as u32
    }

    /// Each pair once (`u <= v`), with its weight.
    #[must_use]
    pub fn pairs(&self) -> Vec<(u32, u32, f64)> {
        let mut out = Vec::new();
        for u in 0..self.nodes() {
            let r = self.offsets[u as usize] as usize..self.offsets[u as usize + 1] as usize;
            for (&v, &w) in self.targets[r.clone()].iter().zip(&self.weights[r]) {
                if v >= u {
                    out.push((u, v, w));
                }
            }
        }
        out
    }

    /// The graph with node `v` renamed `to[v]`, over `n` nodes; the pairs of a node
    /// whose new name is `None` are dropped.
    #[must_use]
    pub fn renamed(&self, n: u32, to: &[Option<u32>]) -> Self {
        let pairs = self
            .pairs()
            .into_iter()
            .filter_map(|(u, v, w)| Some((to[u as usize]?, to[v as usize]?, w)));
        Self::undirected(n, pairs)
    }
}

/// `blocks` blocks of `size` nodes: each node draws `d_in` neighbours in its block and
/// `d_out` anywhere, loops dropped. Weighted with [`wide_weight`].
#[must_use]
pub fn planted(blocks: u32, size: u32, d_in: u32, d_out: u32, seed: u64) -> Lists {
    let mut rng = SplitMix64::new(seed);
    let n = blocks * size;
    let mut pairs = Vec::new();
    for u in 0..n {
        let block = u / size * size;
        for i in 0..d_in + d_out {
            let v = if i < d_in {
                block + rng.below(u64::from(size)) as u32
            } else {
                rng.below(u64::from(n)) as u32
            };
            let w = wide_weight(&mut rng);
            if v != u {
                pairs.push((u, v, w));
            }
        }
    }
    Lists::undirected(n, pairs)
}

/// The undirected projections of the oracle's CI corpus, kept loops in the lists, every
/// `step`-th graph; unit weights.
#[must_use]
pub fn corpus(step: usize) -> Vec<(String, Lists)> {
    entries(Tier::Ci)
        .into_iter()
        .step_by(step)
        .map(|e| {
            let p = Projection::new(&e.graph);
            let sym = &p.undirected;
            let pairs = (0..sym.n()).flat_map(|u| {
                let loops = (p.kept_loops(u) > 0).then_some((u as u32, u as u32, 1.0));
                sym.list(u)
                    .iter()
                    .filter(move |&&v| v as usize > u)
                    .map(move |&v| (u as u32, v, 1.0))
                    .chain(loops)
            });
            (
                e.graph.name.clone(),
                Lists::undirected(sym.n() as u32, pairs),
            )
        })
        .collect()
}

/// The directed graphs of the oracle's CI corpus, every `step`-th graph of it: the out-
/// and in-lists, kept loops in both; unit weights.
#[must_use]
pub fn directed_corpus(step: usize) -> Vec<(String, Lists, Lists)> {
    let lists = |(offsets, targets): (Vec<u64>, Vec<u32>)| Lists {
        weights: vec![1.0; targets.len()],
        offsets,
        targets,
    };
    entries(Tier::Ci)
        .into_iter()
        .step_by(step)
        .filter(|e| e.graph.directed)
        .map(|e| {
            let p = Projection::new(&e.graph);
            let out = lists(p.lists_with_loops(&p.out));
            let inn = lists(p.lists_with_loops(&p.inn));
            (e.graph.name.clone(), out, inn)
        })
        .collect()
}

/// One graph in every storage the sources read (`everygraph_fixtures::Stored`), with its
/// lists.
pub struct Stored {
    /// The lists.
    pub lists: Lists,
    stored: everygraph_fixtures::Stored,
}

impl Stored {
    /// Writes the files under `dir`.
    #[must_use]
    pub fn new(lists: Lists, dir: &Path) -> Self {
        let stored = everygraph_fixtures::Stored::new(&lists.offsets, &lists.targets, dir);
        Self { lists, stored }
    }

    /// The source of `kind`.
    #[must_use]
    pub fn source(&self, kind: Kind) -> Any<'_> {
        let (l, s) = (&self.lists, &self.stored);
        match kind {
            Kind::Raw => Any::Raw(Raw::new(&l.offsets, &l.targets).unwrap()),
            Kind::Heap => Any::Compressed(Compressed::new(s.adjacency())),
            Kind::Mapped => Any::Compressed(Compressed::mapped(s.index(), s.map()).unwrap()),
            Kind::Buffered => self.stream(ReadMode::Buffered).0,
            Kind::Direct => self.stream(ReadMode::Direct).0,
        }
    }

    /// The stream of the file in `mode`, and the read mode it reads in: a stream that
    /// cannot read direct reads buffered.
    #[must_use]
    pub fn stream(&self, mode: ReadMode) -> (Any<'_>, ReadMode) {
        let (data, got) = self.stored.stream(mode);
        let stream = Compressed::streamed(self.stored.index(), data, 0).unwrap();
        (Any::Compressed(stream), got)
    }
}

/// A source of any kind; [`with_source!`] runs code generic over [`Source`] on it.
pub enum Any<'a> {
    /// [`Kind::Raw`].
    Raw(Raw<'a>),
    /// [`Kind::Heap`], [`Kind::Mapped`], [`Kind::Buffered`] and [`Kind::Direct`].
    Compressed(Compressed<'a>),
}

/// `with_source!(any, |s| body)`: `body` with `s` bound to the source inside `any`.
#[macro_export]
macro_rules! with_source {
    ($any:expr, |$s:ident| $body:expr) => {
        match $any {
            $crate::Any::Raw($s) => $body,
            $crate::Any::Compressed($s) => $body,
        }
    };
}

/// A BLAKE3 hash of values in order, as hexadecimal digits.
#[derive(Default)]
pub struct Hash(blake3::Hasher);

impl Hash {
    /// Adds `u32`s.
    pub fn u32s(&mut self, values: impl IntoIterator<Item = u32>) -> &mut Self {
        for x in values {
            self.0.update(&x.to_le_bytes());
        }
        self
    }

    /// Adds `u64`s.
    pub fn u64s(&mut self, values: impl IntoIterator<Item = u64>) -> &mut Self {
        for x in values {
            self.0.update(&x.to_le_bytes());
        }
        self
    }

    /// Adds `f64`s by their bits.
    pub fn f64s(&mut self, values: impl IntoIterator<Item = f64>) -> &mut Self {
        self.u64s(values.into_iter().map(f64::to_bits))
    }

    /// The first 16 hexadecimal digits.
    #[must_use]
    pub fn hex(&self) -> String {
        self.0.finalize().to_hex()[..16].to_owned()
    }
}

/// The hash of a result column.
fn column_hash(c: &Column) -> String {
    let mut h = Hash::default();
    match c {
        Column::Node(values) | Column::U32(values) => h.u32s(values.iter().copied()),
        Column::U64(values) => h.u64s(values.iter().copied()),
        Column::I64(values) => h.u64s(values.iter().map(|x| x.cast_unsigned())),
        Column::F64(values) => h.f64s(values.iter().copied()),
        Column::F32(values) => h.u32s(values.iter().map(|x| x.to_bits())),
        Column::Bool(values) => h.u32s(values.iter().map(|&x| u32::from(x))),
    };
    h.hex()
}

/// The hashes of the output of `operation` ([`operation`]), each labelled
/// `operation: part`: of each
/// column, of the rows where each nullable column has a value (`column valid`), and of
/// each fact.
fn output_hashes(operation: &str, output: &Output) -> Vec<(String, String)> {
    let columns = output
        .columns
        .iter()
        .map(|(name, c)| ((*name).to_owned(), column_hash(c)));
    let valid = output.valid.iter().map(|(name, v)| {
        let rows = (0..v.len()).map(|i| u32::from(v.get(i)));
        (format!("{name} valid"), Hash::default().u32s(rows).hex())
    });
    let facts = output.facts.iter().map(|(name, fact)| {
        let mut h = Hash::default();
        match *fact {
            Fact::Count(x) => h.u64s([x]),
            Fact::Real(x) => h.f64s([x]),
            Fact::Bool(x) => h.u32s([u32::from(x)]),
        };
        ((*name).to_owned(), h.hex())
    });
    columns
        .chain(valid)
        .chain(facts)
        .map(|(part, hash)| (format!("{operation}: {part}"), hash))
        .collect()
}

/// Every call of every deterministic entry of the registry, the iterations of a convergence kernel
/// fixed (`tol` 0, `max_iter` 30) so that a difference has room to grow, a search from
/// node 0; none that gives up the same bits for speed (`Call::deterministic`).
#[must_use]
pub fn calls() -> Vec<Call> {
    let fixed = |call: Call| {
        let has = |name| call.entry().params.iter().any(|p| p.name == name);
        let mut call = call.clone();
        if has("tol") {
            call = call.with("tol", Value::Real(0.0)).unwrap();
        }
        if has("max_iter") {
            call = call.with("max_iter", Value::Count(30)).unwrap();
        }
        call
    };
    everygraph_engine::operations()
        .into_iter()
        .filter(|e| e.sheet.deterministic)
        .flat_map(|e| e.variants(0))
        .filter(Call::deterministic)
        .map(fixed)
        .collect()
}

/// The operation of `call` as the hashes name it: its name, and the flag that selects its
/// entry when one does.
#[must_use]
pub fn operation(call: &Call) -> String {
    let entry = call.entry();
    match entry.flag {
        Some(flag) => format!("{} {flag}", entry.name),
        None => entry.name.to_owned(),
    }
}

/// The hashes of the output of every call of [`calls`] that runs on `lanes`, but those of the
/// operation `but`; a call that reads the pairs' weights gets `weights`, as the engine gives it
/// their events.
fn registry<S: Dispatched>(
    lanes: &KernelInput<'_, '_, '_, S>,
    weights: Option<&NodeArray<f64>>,
    but: Option<&str>,
    memory: &Memory,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for call in calls() {
        if but == Some(call.name()) {
            continue;
        }
        let weighted = call
            .needs(lanes.directed)
            .is_ok_and(|n| n.reads(Representation::Events));
        let lanes = KernelInput {
            weights: [weights.filter(|_| weighted), None],
            ..*lanes
        };
        match run::run(&call, &lanes, memory) {
            Ok(output) => out.extend(output_hashes(&operation(&call), &output)),
            Err(RunError::Unsupported(_)) => {}
            Err(e) => panic!("{}: {e}", call.name()),
        }
    }
    out
}

/// The hashes of the output of every call of [`calls`] on the undirected lists `source`,
/// with the per-entry `weights` for a call that reads them (a call that cannot run on
/// them, as strong components, is left out, and so are those of the operation `but`), then of
/// weighted eigenvector centrality and SSSP from node 0, which have no entry yet.
#[must_use]
pub fn kernels<S: Dispatched>(
    source: &S,
    settings: Settings,
    weights: &[f64],
    but: Option<&str>,
) -> Vec<(String, String)> {
    let memory = Memory::unlimited();
    let w = NodeArray::try_from_fn(&memory, "weights", weights.len(), |i| weights[i]).unwrap();
    EdgeMap::with(source, &memory, settings, |plan| {
        if plan.nodes() == 0 {
            return Vec::new();
        }
        let lanes = KernelInput::out(&plan, false).with_settings(settings);
        let mut out = registry(&lanes, Some(&w), but, &memory);
        let weights = Weights::check(weights).unwrap();
        let g = pagerank::PullLists {
            lists: &plan,
            weights: Some(weights),
            directed: false,
        };
        let e = Eigenvector {
            tol: 0.0,
            max_iter: 30,
        };
        let eigen = pagerank::eigenvector(&g, &e, &memory).unwrap();
        let d = sssp(&plan, weights, 0, &Sssp::default(), &memory).unwrap();
        let bits = d.bits.iter().map(|b| b.load(Ordering::Relaxed));
        out.extend([
            (
                "weighted eigenvector".to_owned(),
                Hash::default().f64s(eigen.values.iter().copied()).hex(),
            ),
            ("sssp".to_owned(), Hash::default().u64s(bits).hex()),
        ]);
        out
    })
}

/// The hashes of the output of every call of [`calls`] on a directed graph, from its
/// out-lists `out` and its in-lists `inn`: a call that reads the undirected projection,
/// which the engine merges from both, is left out.
#[must_use]
pub fn directed_kernels<S: Dispatched>(
    out: &S,
    inn: &S,
    settings: Settings,
) -> Vec<(String, String)> {
    let memory = Memory::unlimited();
    EdgeMap::with_pair(out, inn, &memory, settings, |out, inn| {
        if out.nodes() == 0 {
            return Vec::new();
        }
        let lanes = KernelInput {
            inn: Some(&inn),
            ..KernelInput::out(&out, true).with_settings(settings)
        };
        registry(&lanes, None, None, &memory)
    })
    .unwrap()
}

/// A directed graph in every storage the sources read: its out-lists and its in-lists.
pub struct Directed {
    /// The out-lists.
    pub out: Stored,
    /// The in-lists.
    pub inn: Stored,
}

impl Directed {
    /// [`directed_kernels`] on the sources of `config`.
    #[must_use]
    pub fn kernels(&self, config: Config) -> Vec<(String, String)> {
        let sources = (self.out.source(config.kind), self.inn.source(config.kind));
        Self::on(sources, config.settings())
    }

    /// [`directed_kernels`] on the streams of both files in `mode`, at `settings`, and the
    /// read mode they read in.
    #[must_use]
    pub fn streamed(
        &self,
        mode: ReadMode,
        settings: Settings,
    ) -> (Vec<(String, String)>, ReadMode) {
        let ((out, got), (inn, _)) = (self.out.stream(mode), self.inn.stream(mode));
        (Self::on((out, inn), settings), got)
    }

    fn on(sources: (Any<'_>, Any<'_>), settings: Settings) -> Vec<(String, String)> {
        match sources {
            (Any::Raw(out), Any::Raw(inn)) => directed_kernels(&out, &inn, settings),
            (Any::Compressed(out), Any::Compressed(inn)) => directed_kernels(&out, &inn, settings),
            _ => unreachable!("both lists of one kind"),
        }
    }
}

/// The hash of what two deterministic runs of Leiden must share: the membership, every
/// level, the count, and the bits of the modularity and the quality.
#[must_use]
pub fn communities_hash(c: &Communities) -> String {
    let mut h = Hash::default();
    h.u32s(c.membership.iter().copied());
    for level in 0..c.levels.len() {
        let level = c.levels.map(level, &Memory::unlimited()).unwrap();
        h.u64s([level.len() as u64]).u32s(level.iter().copied());
    }
    h.u32s([c.count]).f64s([c.modularity, c.quality]);
    h.hex()
}

/// Leiden with `options` on `source`.
#[must_use]
pub fn communities<S: Source>(source: &S, settings: Settings, options: &Options) -> Communities {
    leiden(source, &Memory::unlimited(), settings, options).unwrap()
}

/// Leiden with `options` on `source`, with the per-entry `weights`.
#[must_use]
pub fn weighted_communities<S: Source>(
    source: &S,
    weights: &[f64],
    settings: Settings,
    options: &Options,
) -> Communities {
    let w = EdgeWeights::Pairs(weights);
    leiden_weighted(source, w, &Memory::unlimited(), settings, options).unwrap()
}
