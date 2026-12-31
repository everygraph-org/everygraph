// SPDX-License-Identifier: Apache-2.0 OR MIT

//! ADR 0014 across threads, chunkings, sources and repetition: the graph build, every
//! whole-graph kernel, weighted `PageRank`, eigenvector and SSSP with weights over 2^-20
//! to 2^21, and Leiden, also with those weights; and order probes of the reduction
//! primitives.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::cast_possible_truncation,
    clippy::print_stderr
)]

use std::collections::BTreeSet;
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_community::{Objective, Options, Quality};
use everygraph_core::{Budget, ByteSource, Memory, MemorySource, par};
use everygraph_determinism::{
    Config, Directed, Lists, Stored, THREADS, calls, communities, communities_hash, corpus,
    directed_corpus, full, grid, kernels, on, operation, planted, same, weighted_communities,
    with_source,
};
use everygraph_format::container::Provenance;
use everygraph_ingest::build::{
    BuildError, BuildOptions, Duplicates, GraphOptions, Regime, SelfLoops, Silent,
};
use everygraph_ingest::native::{self, Job, Output, Spec, Written};

static JOBS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
use everygraph_ingest::text::{TextError, TextOptions, TextReader};
use everygraph_io::{FileSource, MmapSource};
use everygraph_kernels::edge_map::{EdgeMap, Reduce, all};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::{TestTier, tier};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("determinism")
}

/// The graphs of the kernel and Leiden checks, in parts that a test each runs: a grid over
/// a graph of more than 2^16 nodes takes minutes of a CI runner's cores.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Every 12th graph of the CI corpus (every third with [`full`]) of at most 2^16
    /// nodes, and planted partitions with wide weights. 10,000 nodes give four sub-rounds
    /// of about 2,500 nodes on Leiden's level 0, which run on every thread.
    Small,
    /// The corpus's graph of sparse identifiers, 2^21 nodes. None at the pull-request
    /// tier: it took 75 s of the kernels' 86 there.
    SparseIds,
    /// With [`full`], a planted partition of 328,000 nodes, just above the 5 · 2^16 that
    /// give Leiden eight sub-rounds and the 2^18 that give reduction blocks of 128 nodes.
    Planted,
}

/// The graphs of `part`, each with its turn of the [`grid`].
fn graphs(part: Part) -> Vec<(usize, String, Stored)> {
    let corpus = |large: bool| {
        corpus(if full() { 3 } else { 12 })
            .into_iter()
            .filter(move |(_, lists)| (lists.offsets.len() > 1 << 16) == large)
    };
    let out: Vec<(String, Lists)> = match part {
        Part::Small => corpus(false)
            .chain([
                ("planted 3,000".into(), planted(30, 100, 6, 2, 1)),
                ("planted 10,000".into(), planted(40, 250, 8, 2, 5)),
            ])
            .collect(),
        Part::SparseIds if tier() != TestTier::Pr => corpus(true).collect(),
        Part::Planted if full() => {
            vec![("planted 328,000".into(), planted(328, 1000, 8, 2, 9))]
        }
        Part::SparseIds | Part::Planted => Vec::new(),
    };
    // The planted partition streams at two threads, not at the first turn's one.
    let first = usize::from(part == Part::Planted);
    out.into_iter()
        .enumerate()
        .map(|(i, (name, lists))| (first + i, name, Stored::new(lists, &dir())))
        .collect()
}

/// Every kernel on each graph of `part` at the configurations of the grid: on the large graphs
/// all but the communities, which [`leiden_on`] runs there at the same configurations. So no
/// large graph has them with `quality=high`, or with the Constant Potts Model without weights:
/// the small ones do.
fn kernels_on(part: Part) {
    let but = (part != Part::Small).then_some("communities");
    let mut runs = 0;
    for (turn, name, g) in &graphs(part) {
        let configs = grid(*turn);
        same(name, &configs, |c: Config| {
            with_source!(g.source(c.kind), |s| kernels(
                &s,
                c.settings(),
                &g.lists.weights,
                but
            ))
        });
        runs += configs.len();
    }
    eprintln!("{runs} runs of every kernel, each identical to the first of its graph");
}

#[test]
fn kernels_give_the_same_bits_everywhere() {
    kernels_on(Part::Small);
}

#[test]
fn kernels_give_the_same_bits_everywhere_on_sparse_identifiers() {
    kernels_on(Part::SparseIds);
}

#[test]
fn kernels_give_the_same_bits_everywhere_on_a_large_partition() {
    kernels_on(Part::Planted);
}

/// Every call that runs on a directed graph's out- and in-lists, strong components and
/// the directed clustering coefficient among them, on each directed graph of every 12th
/// graph of the CI corpus (every third with [`full`]), at the configurations of the grid.
#[test]
fn directed_kernels_give_the_same_bits_everywhere() {
    let step = if full() { 3 } else { 12 };
    let mut runs = 0;
    for (i, (name, out, inn)) in directed_corpus(step).into_iter().enumerate() {
        let g = Directed {
            out: Stored::new(out, &dir()),
            inn: Stored::new(inn, &dir()),
        };
        let configs = grid(i);
        same(&name, &configs, |c: Config| g.kernels(c));
        runs += configs.len();
    }
    eprintln!("{runs} runs of the directed kernels, each identical to the first of its graph");
}

/// The grid runs every deterministic operation of the registry: each gives an output on
/// the undirected lists of a planted partition or on the out- and in-lists of a directed
/// graph of the corpus, as the tests above run them.
#[test]
fn the_grid_runs_every_deterministic_operation() {
    let operations = |hashes: Vec<(String, String)>| -> BTreeSet<String> {
        hashes
            .into_iter()
            .filter_map(|(label, _)| Some(label.split_once(": ")?.0.to_owned()))
            .collect()
    };
    let one = grid(0)[0];
    let g = Stored::new(planted(30, 100, 6, 2, 1), &dir());
    let mut ran = operations(on(1, || {
        with_source!(g.source(one.kind), |s| kernels(
            &s,
            one.settings(),
            &g.lists.weights,
            None
        ))
    }));
    let (_, out, inn) = directed_corpus(1)
        .into_iter()
        .find(|(_, out, _)| out.targets.len() > 100)
        .expect("a directed graph with edges");
    let d = Directed {
        out: Stored::new(out, &dir()),
        inn: Stored::new(inn, &dir()),
    };
    ran.extend(operations(on(1, || d.kernels(one))));
    let registry: BTreeSet<String> = calls().iter().map(operation).collect();
    assert_eq!(ran, registry);
}

/// Leiden with each of its variants on each graph of `part` at the configurations of the
/// grid; below [`full`], a third of the pairs of graph and variant.
fn leiden_on(part: Part) {
    let one = Options {
        quality: Quality::Low,
        seed: 7,
        ..Options::default()
    };
    let cpm = Options {
        objective: Objective::Cpm,
        resolution: 0.05,
        ..Options::default()
    };
    // The last two read the graph's weights: 1.0 on the corpus, wide on the planted
    // partitions.
    let variants = [
        ("default", Options::default()),
        ("one iteration", one),
        ("weighted", Options::default()),
        ("weighted, CPM", cpm),
    ];
    let mut runs = 0;
    for (turn, name, g) in &graphs(part) {
        for (k, (variant, o)) in variants.iter().enumerate() {
            if !full() && (turn + k) % 3 != 0 {
                continue;
            }
            let configs = grid(turn + k);
            let weights = (k >= 2).then_some(&g.lists.weights[..]);
            same(&format!("{name}, {variant}"), &configs, |c: Config| {
                with_source!(g.source(c.kind), |s| communities_hash(&match weights {
                    None => communities(&s, c.settings(), o),
                    Some(w) => weighted_communities(&s, w, c.settings(), o),
                }))
            });
            runs += configs.len();
        }
    }
    eprintln!("{runs} runs of Leiden, each identical to the first of its graph and options");
}

#[test]
fn leiden_gives_the_same_bits_everywhere() {
    leiden_on(Part::Small);
}

#[test]
fn leiden_gives_the_same_bits_everywhere_on_sparse_identifiers() {
    leiden_on(Part::SparseIds);
}

#[test]
fn leiden_gives_the_same_bits_everywhere_on_a_large_partition() {
    leiden_on(Part::Planted);
}

/// How the build reads its input.
#[derive(Clone, Copy, Debug)]
enum Input {
    Memory,
    File,
    Mapped,
    Gzip,
    Zstd,
}

/// An edge list of `rows` rows over sparse integer ids, with repeated rows and loops.
fn edge_list(rows: u64, seed: u64) -> Vec<u8> {
    let mut rng = SplitMix64::new(seed);
    let mut text = Vec::new();
    let nodes = rows / 4;
    for _ in 0..rows {
        let u = rng.below(nodes);
        let v = match rng.below(20) {
            0 => u,
            1..=4 => (u + 1) % nodes,
            _ => rng.below(nodes),
        };
        writeln!(text, "{}\t{}", u * 7 + 3, v * 7 + 3).unwrap();
    }
    text
}

/// Writes `bytes` to a file of its own and returns its path.
fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let d = dir();
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join(format!("{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The bytes of the graph built from `reader` on the current pool, and the regime.
fn build<S: ByteSource + Sync>(
    reader: &TextReader<S>,
    graph: GraphOptions,
    threads: usize,
    memory: &Memory,
    job: &Job,
) -> Option<(Vec<u8>, Regime)> {
    let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
    let provenance = Provenance {
        engine: "everygraph determinism suite".into(),
        ..Provenance::default()
    };
    match native::write(
        reader,
        &options,
        memory,
        job.scratch(),
        job,
        Output::Memory,
        provenance,
        &Silent,
        &|| true,
    ) {
        Ok((Written::Memory(bytes), report, _)) => Some((bytes, report.regime)),
        Ok(_) => unreachable!("built in memory"),
        Err(native::WriteError::Build(BuildError::Budget(_))) => None,
        Err(e) => panic!("{e:?}"),
    }
}

/// A plain-text reader of `input`, through a copy in `scratch` when it is compressed.
fn reader_and_build(
    input: Input,
    paths: &Paths,
    graph: GraphOptions,
    threads: usize,
    memory: &Memory,
) -> Option<(Vec<u8>, Regime)> {
    let options = TextOptions::default();
    let spec = Spec {
        operation: "determinism",
        // One job per call: calls run at once on other threads.
        output: format!(
            "{}",
            JOBS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ),
        ..Spec::default()
    };
    let scratch = Job::open(&dir(), &spec, &Silent).unwrap();
    let open = |p: &Path| {
        TextReader::open_within(FileSource::open(p).unwrap(), &options, &Memory::unlimited())
            .unwrap()
    };
    match input {
        Input::Memory => {
            let r = TextReader::open_within(
                MemorySource::new(&paths.text[..]),
                &options,
                &Memory::unlimited(),
            )
            .unwrap();
            build(&r, graph, threads, memory, &scratch)
        }
        Input::File => build(&open(&paths.plain), graph, threads, memory, &scratch),
        Input::Mapped => {
            let r = TextReader::open_within(
                MmapSource::open(&paths.plain).unwrap(),
                &options,
                &Memory::unlimited(),
            )
            .unwrap();
            build(&r, graph, threads, memory, &scratch)
        }
        Input::Gzip | Input::Zstd => {
            let p = if matches!(input, Input::Gzip) {
                &paths.gzip
            } else {
                &paths.zstd
            };
            let copy = match scratch.plain_copy(&open(p), memory, &Silent) {
                Err(native::WriteError::Build(BuildError::Text(TextError::Budget(_)))) => {
                    return None;
                }
                copy => copy.unwrap().into_source().unwrap(),
            };
            let plain = TextReader::open_within(copy, &options, memory).unwrap();
            build(&plain, graph, threads, memory, &scratch)
        }
    }
}

struct Paths {
    text: Vec<u8>,
    plain: PathBuf,
    gzip: PathBuf,
    zstd: PathBuf,
}

impl Drop for Paths {
    fn drop(&mut self) {
        for p in [&self.plain, &self.gzip, &self.zstd] {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The `.eg` bytes are the same from plain text in memory, in a file or mapped, and
/// from gzip and zstd, at every thread count, without a budget and at the smallest
/// that builds. Spilling needs smaller buffers than the public build has at these
/// sizes; `everygraph-ingest`'s own test `output_does_not_depend_on_threads_or_budget`
/// covers it with its test tuning.
#[test]
fn the_build_gives_the_same_bytes_everywhere() {
    let rows = if full() { 400_000 } else { 30_000 };
    let text = edge_list(rows, 3);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&text).unwrap();
    let paths = Paths {
        plain: file("edges.tsv", &text),
        gzip: file("edges.tsv.gz", &gz.finish().unwrap()),
        zstd: file(
            "edges.tsv.zst",
            &ruzstd::encoding::compress_to_vec(
                &text[..],
                ruzstd::encoding::CompressionLevel::Fastest,
            ),
        ),
        text,
    };
    let inputs = [
        Input::Memory,
        Input::File,
        Input::Mapped,
        Input::Gzip,
        Input::Zstd,
    ];
    let undirected = GraphOptions {
        directed: false,
        self_loops: SelfLoops::Keep,
        duplicates: Duplicates::Events,
    };
    let directed = GraphOptions {
        directed: true,
        self_loops: SelfLoops::Drop,
        duplicates: Duplicates::Collapse,
    };
    for graph in [undirected, directed] {
        let unlimited = Memory::unlimited();
        let (expected, _) = on(1, || {
            reader_and_build(Input::Memory, &paths, graph, 1, &unlimited)
        })
        .unwrap();
        // The smallest power of two that builds on one thread. More threads hold more
        // buffers, and may be refused there.
        let small = (20..)
            .map(|shift| 1_u64 << shift)
            .find(|&b| {
                let memory = Memory::from(Arc::new(Budget::new(b)));
                on(1, || {
                    reader_and_build(Input::Memory, &paths, graph, 1, &memory)
                })
                .is_some()
            })
            .unwrap();
        let (mut spilled, mut refused) = (0, 0);
        for (i, threads) in THREADS.into_iter().enumerate() {
            for (k, input) in inputs.into_iter().enumerate() {
                for budget in [None, Some(small)] {
                    if !full() && (i + k) % inputs.len() != 0 {
                        continue;
                    }
                    let memory = budget.map_or_else(Memory::unlimited, |b| {
                        Memory::from(Arc::new(Budget::new(b)))
                    });
                    let what =
                        format!("{graph:?}, {input:?}, {threads} threads, budget {budget:?}");
                    let Some((bytes, regime)) = on(threads, || {
                        reader_and_build(input, &paths, graph, threads, &memory)
                    }) else {
                        assert!(budget.is_some(), "{what}: refused without a budget");
                        refused += 1;
                        continue;
                    };
                    spilled += usize::from(regime == Regime::OnDisk);
                    assert!(bytes == expected, "{what}: other bytes");
                }
            }
        }
        eprintln!("{graph:?}: budget {small}, {spilled} builds spilled, {refused} refused");
    }
}

/// Lanes of an order probe: one sum per pair `(i, j)` under test.
const LANES: usize = 64;
/// The large value of `FPRev` (Xie et al., ATC'25): its unit in the last place is 4,096, so
/// adding a count of ones below 2,048 to it leaves it unchanged. A sum of ones with
/// `+M` at `i` and `−M` at `j` is then the number of ones added after the subtree that
/// joins `i` and `j`: the results over all pairs reveal the summation tree.
const M: f64 = 18_446_744_073_709_551_616.0;

#[derive(Clone, Copy)]
struct Lanes([f64; LANES]);

impl Reduce for Lanes {
    const ZERO: Self = Self([0.0; LANES]);
    fn add(mut self, other: Self) -> Self {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a += b;
        }
        self
    }
}

/// Adds the probe input at position `v` to each lane: `+M` where `v` is the lane's
/// `i`, `−M` where it is its `j`, 1 otherwise.
fn add_probe(acc: &mut Lanes, pairs: &[(usize, usize)], v: usize) {
    for (k, x) in acc.0.iter_mut().enumerate() {
        *x += match pairs.get(k) {
            Some(&(i, _)) if v == i => M,
            Some(&(_, j)) if v == j => -M,
            _ => 1.0,
        };
    }
}

/// Every pair `i < j` below `n` (with [`full`]) or a seventh of them, in lanes.
fn probe_pairs(n: usize) -> Vec<Vec<(usize, usize)>> {
    let all = (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j)));
    let pairs: Vec<_> = all.filter(|(i, j)| full() || (i + j) % 7 == 0).collect();
    pairs.chunks(LANES).map(<[_]>::to_vec).collect()
}

/// The specified tree of a sum over blocks of consecutive values: a left fold from +0.0
/// inside each block, then a left fold of the blocks' sums from +0.0
/// (`everygraph_kernels::edge_map`, "Reduction blocks"; `par::map_ranges`).
fn specified(pairs: &[(usize, usize)], blocks: impl IntoIterator<Item = Range<usize>>) -> Lanes {
    let mut total = Lanes::ZERO;
    for block in blocks {
        let mut acc = Lanes::ZERO;
        for v in block {
            add_probe(&mut acc, pairs, v);
        }
        total = total.add(acc);
    }
    total
}

/// The reduction blocks of the edge-map framework: a block ends after `block` nodes, or
/// after the node whose list takes it past the entries of four times `block` nodes of
/// average degree.
fn reduction_blocks(offsets: &[u64], block: usize) -> Vec<Range<usize>> {
    let n = offsets.len() - 1;
    let most = (offsets[n] * 4 * block as u64).div_ceil(n.max(1) as u64);
    let mut out = Vec::new();
    let mut start = 0;
    while start < n {
        let mut end = start;
        while end < (start + block).min(n) && offsets[end] - offsets[start] <= most {
            end += 1;
        }
        out.push(start..end);
        start = end;
    }
    out
}

fn bits(l: &Lanes) -> Vec<u64> {
    l.0.iter().map(|x| x.to_bits()).collect()
}

/// R15b of `docs/spec/numerics.md`: the summation tree of the edge-map
/// framework's reduction (every scan, as `PageRank`'s float sums would use it) and of
/// `par::map_ranges` is the specified one at every thread count, chunking and source.
#[test]
fn order_probes_reveal_the_specified_summation_tree() {
    let n = 1000;
    // A path and a hub, node 100 adjacent to every node: the hub's block ends early.
    let pairs = (0..n as u32 - 1)
        .map(|v| (v, v + 1, 1.0))
        .chain((0..n as u32).filter(|&v| v != 100).map(|v| (100, v, 1.0)));
    let g = Stored::new(Lists::undirected(n as u32, pairs), &dir());
    let lanes = probe_pairs(n);
    let configs: Vec<Config> = if full() {
        grid(0)
    } else {
        grid(0).into_iter().chain(grid(3)).collect()
    };
    for c in configs {
        let wrong = on(c.threads, || {
            with_source!(g.source(c.kind), |s| {
                EdgeMap::with(&s, &Memory::unlimited(), c.settings(), |plan| {
                    let blocks = reduction_blocks(&g.lists.offsets, plan.block_nodes() as usize);
                    assert!(blocks.iter().any(|b| b.contains(&100) && b.end == 101));
                    lanes
                        .iter()
                        .filter(|pairs| {
                            let sum: Lanes = plan
                                .scan((), all, |acc: &mut Lanes, (), _, row, _| {
                                    add_probe(acc, pairs, row.node.index());
                                })
                                .unwrap();
                            bits(&sum) != bits(&specified(pairs, blocks.iter().cloned()))
                        })
                        .count()
                })
            })
        });
        assert_eq!(wrong, 0, "edge-map reduction, {c:?}");
    }
    for threads in THREADS {
        for grain in [1, 7, 64] {
            let g = NonZeroUsize::new(grain).unwrap();
            let wrong = on(threads, || {
                lanes
                    .iter()
                    .filter(|pairs| {
                        let parts = par::map_ranges(n, g, |r| {
                            let mut acc = Lanes::ZERO;
                            for v in r {
                                add_probe(&mut acc, pairs, v);
                            }
                            acc
                        });
                        let sum = parts.into_iter().fold(Lanes::ZERO, Lanes::add);
                        bits(&sum)
                            != bits(&specified(
                                pairs,
                                (0..n).step_by(grain).map(|s| s..(s + grain).min(n)),
                            ))
                    })
                    .count()
            });
            assert_eq!(wrong, 0, "map_ranges, {threads} threads, grain {grain}");
        }
    }
}
