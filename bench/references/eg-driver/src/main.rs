// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Everygraph's kernels as bench/specs/references.toml compares them with the reference
//! tools: the product functions, unchanged, on plain arrays in the heap, with searches
//! from a list of sources and the result written out.
//!
//! ```text
//! eg-driver --graph DIR --kernel pr64|cc|kcore|tc|bfs|sssp|strong|tarjan --threads T
//!     [--reps R] [--sources FILE] [--dump FILE]
//! ```
//!
//! - `pr64`: PageRank in f64, damping 0.85, 20 iterations, tol 0 (strength included);
//! - `cc`: components;
//! - `kcore`: core numbers (Liu et al. SIGMOD 2025);
//! - `tc`: triangles per node, clustering and transitivity; the result is the per-node
//!   counts, and `triangles` in the line their total, as GAP and GBBS print it;
//! - `bfs`: direction-optimizing BFS with parents (the output of GAP's and GBBS's BFS),
//!   from each source of the file;
//! - `sssp`: Δ-stepping from each source, the bucket width of the data rule (computed
//!   once, before the timed searches), on the costs of the undirected pairs: an integer
//!   from 1 to 255 drawn from {min(u, v), max(u, v)}, as `run.py pair_costs` gives every
//!   other tool;
//! - `strong`, `tarjan`: the strong components of a directed graph (`strong.rs`).
//!
//! Prints one JSON line: `load_seconds` (reading the arrays into the heap),
//! `seconds_all`, and `seconds`: the median of `--reps` runs for the whole-graph
//! kernels (`seconds_min` beside it), the mean over the sources for the searches.
//! `hash` is the FNV-1a hash of the last result. `--dump` writes the last result, or the
//! first source's, as little-endian words: ranks and SSSP distances as f64, labels, core
//! numbers and BFS distances as u32.

#![forbid(unsafe_code)]
#![allow(clippy::print_stdout, clippy::cast_precision_loss)]

use std::collections::HashMap;
use std::io::Read;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

use everygraph_core::{Memory, par};
use everygraph_kernels::components::wcc;
use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings, Source};
use everygraph_kernels::kcore::kcore;
use everygraph_kernels::pagerank::{PageRank, PullLists, pagerank, strength};
use everygraph_kernels::sssp::{Sssp, delta, sssp};
use everygraph_kernels::traversal::{Bfs, bfs};
use everygraph_kernels::triangles::triangles;
use everygraph_kernels::weights::Weights;

mod strong;

/// Reads little-endian words in blocks, so the peak is the array and one block.
fn read_words<const W: usize, T>(path: &Path, from: fn([u8; W]) -> T) -> Vec<T> {
    let fail = |e: std::io::Error| -> ! { panic!("{}: {e}", path.display()) };
    let mut file = std::fs::File::open(path).unwrap_or_else(|e| fail(e));
    let len = file.metadata().unwrap_or_else(|e| fail(e)).len();
    let mut out = Vec::with_capacity(usize::try_from(len).expect("a file in memory") / W);
    let mut block = vec![0_u8; W << 20];
    loop {
        let mut got = 0;
        while got < block.len() {
            match file.read(&mut block[got..]).unwrap_or_else(|e| fail(e)) {
                0 => break,
                k => got += k,
            }
        }
        out.extend(block[..got].as_chunks::<W>().0.iter().map(|&c| from(c)));
        if got < block.len() {
            return out;
        }
    }
}

const FNV_START: u64 = 0xCBF2_9CE4_8422_2325;

/// A result: its words, for the hash, and their width in bytes, for the dump.
struct Output {
    words: Vec<u64>,
    width: usize,
}

fn load(cell: &AtomicU32) -> u32 {
    cell.load(Relaxed)
}

impl Output {
    fn u32s(cells: impl Iterator<Item = u32>) -> Self {
        let words = cells.map(u64::from).collect();
        Self { words, width: 4 }
    }

    fn hash(&self) -> u64 {
        self.words.iter().fold(FNV_START, |h, &w| {
            (h ^ w).wrapping_mul(0x0000_0100_0000_01B3)
        })
    }

    fn dump(&self, path: &str) {
        let bytes: Vec<u8> = self
            .words
            .iter()
            .flat_map(|w| w.to_le_bytes()[..self.width].to_vec())
            .collect();
        std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
}

/// The bits drawn for the pair {u, v}.
fn mix(u: u32, v: u32) -> u64 {
    let key = (u64::from(u.min(v)) << 32) | u64::from(u.max(v));
    let mut z = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The cost of the pair {u, v}: `pair_costs` of `bench/runners/run.py`.
fn cost(u: u32, v: u32) -> f64 {
    (1 + mix(u, v) % 255) as f64
}

/// One run of a whole-graph kernel.
fn whole<S: Source>(plan: &EdgeMap<'_, '_, S>, kernel: &str, memory: &Memory) -> Output {
    match kernel {
        "pr64" => {
            let s = strength(plan, None, false, memory).expect("strength");
            let p = PageRank {
                tol: 0.0,
                max_iter: 20,
                ..PageRank::default()
            };
            let g = PullLists {
                lists: plan,
                weights: None,
                directed: false,
            };
            let r = pagerank::<_, f64>(&g, s.as_slice().expect("one segment"), &p, memory)
                .expect("pagerank");
            let words = r.values.iter().map(|x| x.to_bits()).collect();
            Output { words, width: 8 }
        }
        "cc" => Output::u32s(wcc(plan, memory, true).expect("wcc").iter().map(load)),
        "kcore" => Output::u32s(kcore(plan, true, memory).expect("kcore").iter().copied()),
        "tc" => {
            let t = triangles(plan, memory, Settings::default()).expect("triangles");
            let words = t.triangles.iter().copied().collect();
            Output { words, width: 8 }
        }
        other => panic!("unknown --kernel {other}"),
    }
}

/// `reps` runs of a kernel of the symmetric lists, or one from each source: the seconds of
/// each, and the last result or that of the first source.
fn undirected(
    offsets: &[u64],
    targets: &[u32],
    kernel: &str,
    threads: NonZeroUsize,
    reps: usize,
    sources: &[u32],
) -> (Vec<f64>, Option<Output>) {
    let search = matches!(kernel, "bfs" | "sssp");
    let csr = Raw::new(offsets, targets).expect("a CSR");
    let costs: Vec<f64> = if kernel == "sssp" {
        let rows = offsets.windows(2).zip(0_u32..);
        rows.flat_map(|(w, u)| {
            let list = &targets[usize::try_from(w[0]).expect("an offset")
                ..usize::try_from(w[1]).expect("an offset")];
            list.iter().map(move |&v| cost(u, v))
        })
        .collect()
    } else {
        Vec::new()
    };

    let memory = Memory::unlimited();
    par::with_threads(threads, || {
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let mut secs = Vec::new();
            let mut out = None;
            if !search {
                for _ in 0..reps {
                    let t = Instant::now();
                    let o = whole(&plan, kernel, &memory);
                    secs.push(t.elapsed().as_secs_f64());
                    out = Some(o);
                }
                return (secs, out);
            }
            let width = (kernel == "sssp").then(|| delta(&plan, &costs));
            let checked = Weights::check(&costs).expect("costs");
            for &s in sources {
                let t = Instant::now();
                let o = if kernel == "bfs" {
                    let p = Bfs {
                        parents: true,
                        ..Bfs::default()
                    };
                    let hops = bfs(&plan, Some(&plan), s, &p, &memory).expect("bfs");
                    secs.push(t.elapsed().as_secs_f64());
                    Output::u32s(hops.distance.iter().copied())
                } else {
                    let d = sssp(&plan, checked, s, &Sssp { delta: width }, &memory).expect("sssp");
                    secs.push(t.elapsed().as_secs_f64());
                    let words = d.bits.iter().map(|b| b.load(Relaxed)).collect();
                    Output { words, width: 8 }
                };
                out.get_or_insert(o);
            }
            (secs, out)
        })
    })
    .expect("a thread pool")
}

fn main() {
    let a: HashMap<String, String> = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .chunks(2)
        .map(|kv| {
            (
                kv[0].trim_start_matches("--").to_owned(),
                kv.get(1).cloned().unwrap_or_default(),
            )
        })
        .collect();
    let graph = Path::new(&a["graph"]);
    let kernel = a["kernel"].as_str();
    let threads =
        NonZeroUsize::new(a["threads"].parse().expect("--threads")).expect("--threads > 0");
    let reps: usize = a.get("reps").map_or(5, |r| r.parse().expect("--reps"));
    let search = matches!(kernel, "bfs" | "sssp");
    let sources: Vec<u32> = if search {
        std::fs::read_to_string(&a["sources"])
            .expect("--sources FILE")
            .split_whitespace()
            .map(|s| s.parse().expect("a node id"))
            .collect()
    } else {
        Vec::new()
    };

    let t = Instant::now();
    let offsets = read_words(&graph.join("offsets.u64"), u64::from_le_bytes);
    let targets = read_words(&graph.join("targets.u32"), u32::from_le_bytes);
    let load = t.elapsed().as_secs_f64();
    let (secs, out) = if matches!(kernel, "strong" | "tarjan") {
        strong::run((offsets, targets), kernel, threads, reps, &a)
    } else {
        undirected(&offsets, &targets, kernel, threads, reps, &sources)
    };
    let out = out.expect("at least one run");
    if let Some(path) = a.get("dump") {
        out.dump(path);
    }
    let mut sorted = secs.clone();
    sorted.sort_by(f64::total_cmp);
    let seconds = if search {
        secs.iter().sum::<f64>() / secs.len() as f64
    } else {
        sorted[sorted.len() / 2]
    };
    let all: Vec<String> = secs.iter().map(f64::to_string).collect();
    println!(
        "{{\"tool\": \"everygraph\", \"kernel\": \"{kernel}\", \"graph\": \"{}\", \"threads\": {threads}, \
         \"sources\": {}, \"load_seconds\": {load}, \"seconds\": {seconds}, \"seconds_min\": {}, \
         \"seconds_all\": [{}], \"hash\": \"{:016x}\"{}}}",
        graph.file_name().unwrap_or_default().to_string_lossy(),
        sources.len(),
        sorted[0],
        all.join(", "),
        out.hash(),
        if kernel == "tc" {
            format!(", \"triangles\": {}", out.words.iter().sum::<u64>() / 3)
        } else {
            String::new()
        }
    );
}
