// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The results of the deterministic mode as they are recorded in `recorded.hashes`: the
//! membership, every level and the bits of the modularity and of the quality of a run, and
//! the arrays of the quotient graph of each of its levels, entry for entry. At 1, 4 and 16
//! threads, on every graph of the oracle's CI corpus and on graphs made here whose rows are
//! too wide for a worker's table and whose groups are too large for one task.
//!
//! A change of the memory, the tasks or the passes of a run changes no hash. A change that
//! is meant to change a result records the new hashes, and ADR 0015 says so: the lines that
//! the test prints in a release build, which runs every graph: `determinism.yml` does,
//! nightly.

use std::collections::BTreeMap;
use std::iter::once_with;
use std::num::NonZeroUsize;

use everygraph_core::{Memory, par};
use everygraph_kernels::edge_map::{Raw, Settings};
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::rng::SplitMix64;

use crate::array::Whole;
use crate::tests::{lists, quotient_of, wide};
use crate::{EdgeWeights, Objective, Options, leiden_weighted};

/// Offsets and targets.
type Csr = (Vec<u64>, Vec<u32>);

/// The lists of `n` nodes joined by `pairs`: each pair in both lists, once, increasing.
fn symmetric(n: u32, pairs: impl IntoIterator<Item = (u32, u32)>) -> Csr {
    let mut lists: Vec<Vec<u32>> = (0..n).map(|_| Vec::new()).collect();
    for (u, v) in pairs {
        lists[u as usize].push(v);
        lists[v as usize].push(u);
    }
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for mut l in lists {
        l.sort_unstable();
        l.dedup();
        targets.extend(l);
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// `hubs` nodes, each joined to one node of each of `triangles` triangles: the row of a
/// hub finds as many communities as there are triangles, in local moving, in refinement
/// and in the quotient graph.
pub(crate) fn hubs(hubs: u32, triangles: u32) -> Csr {
    let corner = |t: u32, i: u32| hubs + 3 * t + i;
    let sides = (0..triangles).flat_map(|t| [(0, 1), (0, 2), (1, 2)].map(|(a, b)| (t, a, b)));
    let sides = sides.map(|(t, a, b)| (corner(t, a), corner(t, b)));
    let spokes = (0..hubs).flat_map(|h| (0..triangles).map(move |t| (h, corner(t, h % 3))));
    symmetric(hubs + 3 * triangles, sides.chain(spokes))
}

/// Blocks of `sizes` nodes, each node joined to every other of its block and to `out`
/// nodes drawn anywhere: a block's lists hold the square of its size.
pub(crate) fn cliques(sizes: &[u32], out: u32, seed: u64) -> Csr {
    let mut rng = SplitMix64::new(seed);
    let n: u32 = sizes.iter().sum();
    let (mut pairs, mut first) = (Vec::new(), 0);
    for &size in sizes {
        for u in first..first + size {
            pairs.extend((u + 1..first + size).map(|v| (u, v)));
            let drawn = (0..out).map(|_| u32::try_from(rng.below(n.into())).unwrap());
            pairs.extend(drawn.filter(|&v| v != u).map(|v| (u, v)));
        }
        first += size;
    }
    symmetric(n, pairs)
}

/// The graphs, by name: each is made when its turn comes, and one is held at a time.
fn graphs() -> impl Iterator<Item = (String, Csr)> {
    let step = if cfg!(debug_assertions) { 7 } else { 1 };
    let corpus = entries(Tier::Ci)
        .into_iter()
        .step_by(step)
        .map(|e| (e.graph.name.clone(), lists(&Projection::new(&e.graph))));
    let blocks = || {
        let sizes: Vec<u32> = (0..3000).map(|b| 3 + b % 23).collect();
        ("blocks".into(), cliques(&sizes, 2, 9))
    };
    corpus
        .chain(once_with(|| ("hubs".into(), hubs(3, 36_000))))
        .chain(once_with(|| {
            ("cliques".into(), cliques(&[700, 90, 80, 70, 40, 30], 3, 5))
        }))
        .chain(once_with(blocks))
}

/// FNV-1a over 64-bit words.
struct Hash(u64);

impl Hash {
    fn words(&mut self, words: impl IntoIterator<Item = u64>) {
        for w in words {
            for b in w.to_le_bytes() {
                self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
}

/// The hash of the run of `options` on `csr`, and of the quotient graph of each level.
fn hash((offsets, targets): &Csr, weights: EdgeWeights<'_>, options: &Options) -> String {
    let csr = Raw::new(offsets, targets).unwrap();
    let (memory, settings) = (Memory::unlimited(), Settings::default());
    let c = leiden_weighted(&csr, weights, &memory, settings, options).unwrap();
    let mut h = Hash(0xcbf2_9ce4_8422_2325);
    h.words(c.membership.iter().map(|&x| x.into()));
    h.words([c.count.into(), c.modularity.to_bits(), c.quality.to_bits()]);
    let mut prefix: Vec<u32> = (0..u32::try_from(offsets.len() - 1).unwrap()).collect();
    for level in &c.levels {
        h.words(level.iter().map(|&x| x.into()));
        for x in &mut prefix {
            *x = level[*x as usize];
        }
        let q = quotient_of(&csr, weights, &memory, settings, &prefix).unwrap();
        h.words(q.offsets.whole().iter().copied());
        h.words(q.targets.whole().iter().map(|&x| x.into()));
        let rows = (0..q.offsets.len() - 1).flat_map(|c| q.row(c));
        h.words(rows.map(|(_, x)| x));
    }
    format!("{:016x}", h.0)
}

#[test]
fn the_results_have_the_same_bits_as_the_recorded_ones() {
    let cpm = Options {
        objective: Objective::Cpm,
        resolution: 0.05,
        ..Options::default()
    };
    let variants = [
        ("default", Options::default(), false),
        ("quality", Options::quality(), false),
        ("weighted", Options::default(), true),
        ("weighted cpm", cpm, true),
    ];
    let mut found = BTreeMap::new();
    for (name, csr) in graphs() {
        let real = wide(&csr.0, &csr.1);
        for (variant, options, weighted) in &variants {
            let weights = if *weighted {
                EdgeWeights::Pairs(&real)
            } else {
                EdgeWeights::Unit
            };
            let on = |threads| {
                let threads = NonZeroUsize::new(threads).unwrap();
                par::with_threads(threads, || hash(&csr, weights, options)).unwrap()
            };
            let one = on(1);
            for threads in [4, 16] {
                assert_eq!(on(threads), one, "{name}, {variant}, {threads} threads");
            }
            found.insert(format!("{name}\t{variant}"), one);
        }
    }
    let recorded: BTreeMap<&str, &str> = include_str!("recorded.hashes")
        .lines()
        .map(|l| l.rsplit_once('\t').unwrap())
        .collect();
    let changed: Vec<_> = found
        .iter()
        .filter(|(k, h)| recorded.get(&***k) != Some(&&***h))
        .map(|(k, h)| format!("{k}\t{h}\n"))
        .collect();
    assert!(changed.is_empty(), "changed:\n{}", changed.concat());
}
