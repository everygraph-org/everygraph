// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The strong components beside Tarjan's algorithm alone (`bench/references/strong.sh`):
//! `--kernel strong` is the product's, `--kernel tarjan` the other, on one thread and plain
//! arrays. `--graph` holds the out-lists, from which the in-lists are made.
//!
//! - `--form file`: the encoded lists of the graph file, in memory, in place of the arrays;
//! - `--one-way true`: a quarter of the pairs with both arcs keep one of them, drawn by the
//!   pair, as a road graph with one-way streets has;
//! - `--adjacency FILE`: writes the out-lists as the text that PASGAL and GBBS read.

use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicU32;
use std::time::Instant;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_format::adjacency::{Adjacency, encode};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Raw, Settings, Source};
use everygraph_kernels::scc::scc;

use crate::{Output, load, mix};

/// Lists as plain arrays: offsets and targets.
type Lists = (Vec<u64>, Vec<u32>);

fn at(x: u64) -> usize {
    usize::try_from(x).expect("an offset in memory")
}

/// Runs `kernel` on the out-lists `out`, `reps` times: the seconds of each and the result.
pub fn run(
    mut out: Lists,
    kernel: &str,
    threads: NonZeroUsize,
    reps: usize,
    a: &HashMap<String, String>,
) -> (Vec<f64>, Option<Output>) {
    if a.contains_key("one-way") {
        out = one_way(&out);
    }
    if let Some(path) = a.get("adjacency") {
        write_adjacency(&out, path).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    if kernel == "tarjan" {
        return repeat(reps, || tarjan(&out), |l| Output::u32s(l.into_iter()));
    }
    let inn = reversed(&out);
    par::with_threads(threads, || {
        if a.get("form").is_some_and(|f| f == "file") {
            let [o, i] = [&out, &inn].map(|l| encode(&l.0, &l.1).expect("lists"));
            let [o, i] = [&o, &i]
                .map(|e| Compressed::new(Adjacency::new(&e.index, &e.data).expect("lists")));
            strong(&o, &i, reps)
        } else {
            let [o, i] = [&out, &inn].map(|l| Raw::new(&l.0, &l.1).expect("a CSR"));
            strong(&o, &i, reps)
        }
    })
    .expect("a thread pool")
}

/// The seconds of each of `reps` calls of `f`, and the last result.
fn repeat<T>(
    reps: usize,
    mut f: impl FnMut() -> T,
    words: impl Fn(T) -> Output,
) -> (Vec<f64>, Option<Output>) {
    let (mut secs, mut last) = (Vec::new(), None);
    for _ in 0..reps {
        let t = Instant::now();
        let labels = f();
        secs.push(t.elapsed().as_secs_f64());
        last = Some(labels);
    }
    (secs, last.map(words))
}

fn strong<S: Source>(out: &S, inn: &S, reps: usize) -> (Vec<f64>, Option<Output>) {
    let memory = Memory::unlimited();
    EdgeMap::with_pair(out, inn, &memory, Settings::default(), |out, inn| {
        let words = |l: NodeArray<AtomicU32>| Output::u32s(l.iter().map(load));
        repeat(reps, || scc(&out, &inn, &memory).expect("scc"), words)
    })
    .expect("two lists of one graph")
}

/// The lists by target.
fn reversed((offsets, targets): &Lists) -> Lists {
    let mut starts = vec![0_u64; offsets.len()];
    for &u in targets {
        starts[at(u.into()) + 1] += 1;
    }
    for v in 1..starts.len() {
        starts[v] += starts[v - 1];
    }
    let mut next = starts.clone();
    let mut sources = vec![0; targets.len()];
    for (w, v) in offsets.windows(2).zip(0_u32..) {
        for &u in &targets[at(w[0])..at(w[1])] {
            let slot = &mut next[at(u.into())];
            sources[at(*slot)] = v;
            *slot += 1;
        }
    }
    (starts, sources)
}

/// The symmetric lists with one arc of each fourth pair, drawn by the pair.
fn one_way((offsets, targets): &Lists) -> Lists {
    let mut kept = (vec![0], Vec::new());
    for (w, v) in offsets.windows(2).zip(0_u32..) {
        let list = &targets[at(w[0])..at(w[1])];
        kept.1.extend(list.iter().filter(|&&u| {
            let drawn = mix(u, v);
            drawn % 4 != 0 || (drawn >> 2 & 1 == 1) == (v < u)
        }));
        kept.0.push(kept.1.len() as u64);
    }
    kept
}

fn write_adjacency((offsets, targets): &Lists, path: &str) -> std::io::Result<()> {
    let mut f = BufWriter::new(std::fs::File::create(path)?);
    let n = offsets.len() - 1;
    writeln!(f, "AdjacencyGraph\n{n}\n{}", targets.len())?;
    offsets[..n].iter().try_for_each(|x| writeln!(f, "{x}"))?;
    targets.iter().try_for_each(|x| writeln!(f, "{x}"))?;
    f.flush()
}

/// Tarjan's algorithm (SIAM J. Comput. 1972) without recursion: each node with the smallest
/// node of its component.
fn tarjan((offsets, targets): &Lists) -> Vec<u32> {
    let n = offsets.len() - 1;
    // The first visit of a node, then the lowest it reaches; 0 before, the top once done.
    let (mut low, mut label) = (vec![0_u32; n], vec![u32::MAX; n]);
    let mut next = offsets[..n].to_vec();
    let (mut open, mut path) = (Vec::<u32>::new(), Vec::new());
    let mut visits = 0;
    for root in (0_u32..).take(n) {
        if low[at(root.into())] != 0 {
            continue;
        }
        visits += 1;
        low[at(root.into())] = visits;
        open.push(root);
        path.push((root, visits));
        while let Some(&(node, first)) = path.last() {
            let v = at(node.into());
            if next[v] < offsets[v + 1] {
                let u = targets[at(next[v])];
                next[v] += 1;
                let reached = low[at(u.into())];
                if reached == 0 {
                    visits += 1;
                    low[at(u.into())] = visits;
                    open.push(u);
                    path.push((u, visits));
                } else {
                    low[v] = low[v].min(reached);
                }
                continue;
            }
            path.pop();
            if let Some(&(parent, _)) = path.last() {
                let p = at(parent.into());
                low[p] = low[p].min(low[v]);
            }
            if low[v] == first {
                let from = open.iter().rposition(|&u| u == node).expect("open");
                let smallest = *open[from..].iter().min().expect("not empty");
                for &u in &open[from..] {
                    low[at(u.into())] = u32::MAX;
                    label[at(u.into())] = smallest;
                }
                open.truncate(from);
            }
        }
    }
    label
}
