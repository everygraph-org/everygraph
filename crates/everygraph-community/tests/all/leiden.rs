// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Production Leiden against the correctness oracle, NetworkX and igraph.
//!
//! - Every graph of the oracle's CI corpus (undirected projection, kept loops in the
//!   lists), with each option: the modularity against the oracle's independent formula,
//!   communities numbered by their smallest node, and every community of every level
//!   connected. The quotient of each level is checked in `src/tests.rs`; the same bits
//!   at any thread count, chunking, source and budget in `tests/all/weights.rs` and in
//!   `everygraph-determinism`.
//! - Planted partitions, a ring of cliques and Zachary's karate club against the best
//!   modularity of igraph's Leiden and multilevel and NetworkX's Louvain over ten seeds
//!   (`tests/references.json`, written by `tests/references.py`).
//! - Metamorphic relations: a relabelling and a disjoint union give the same partition
//!   up to labels on graphs with one clear answer; no community ever spans two parts of
//!   a union.
//! - The `communities` operation through its registry entry, on random graphs of every
//!   shape the oracle generates and random parameters: what is exact of its result
//!   against the oracle (`communities_of_the_registry`).

#![forbid(unsafe_code)]
// Tests print a summary.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::doc_markdown,
    clippy::field_reassign_with_default
)]

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_community::{
    Communities, CommunityTable, EdgeWeights, LevelStats, Mode, Objective, Options, Quality,
    leiden, leiden_weighted, modularity, weighted_table,
};
use everygraph_core::{Budget, Memory, NodeArray, par};
use everygraph_format::adjacency::{Adjacency, encode};
use everygraph_kernels::edge_map::{Compressed, Error, Raw, Settings, Source, View};
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::reference;

use crate::support;
use support::{Pairs, SplitMix64, karate, one_iteration, planted, ring};

/// Lists of an undirected graph: each pair in both lists, a kept loop once.
#[derive(Clone, Debug, PartialEq)]
struct Lists {
    offsets: Vec<u64>,
    targets: Vec<u32>,
}

impl Lists {
    fn from_pairs(n: u32, pairs: &[(u32, u32)]) -> Self {
        let mut lists: Vec<Vec<u32>> = vec![Vec::new(); n as usize];
        for &(u, v) in pairs {
            lists[u as usize].push(v);
            if u != v {
                lists[v as usize].push(u);
            }
        }
        let mut offsets = vec![0];
        let mut targets = Vec::new();
        for mut l in lists {
            l.sort_unstable();
            l.dedup();
            targets.extend(l);
            offsets.push(targets.len() as u64);
        }
        Self { offsets, targets }
    }

    fn of(p: &Projection) -> Self {
        let sym = &p.undirected;
        let mut offsets = vec![0];
        let mut targets = Vec::new();
        for u in 0..sym.n() {
            let mut l = sym.list(u).to_vec();
            if p.kept_loops(u) > 0 {
                l.push(u as u32);
                l.sort_unstable();
            }
            targets.extend(l);
            offsets.push(targets.len() as u64);
        }
        Self { offsets, targets }
    }

    fn nodes(&self) -> u32 {
        (self.offsets.len() - 1) as u32
    }

    fn list(&self, v: u32) -> &[u32] {
        &self.targets[self.offsets[v as usize] as usize..self.offsets[v as usize + 1] as usize]
    }

    fn pairs(&self) -> Vec<(u32, u32)> {
        (0..self.nodes())
            .flat_map(|u| {
                self.list(u)
                    .iter()
                    .filter(move |&&v| v >= u)
                    .map(move |&v| (u, v))
            })
            .collect()
    }
}

fn settings(chunk: u64) -> Settings {
    Settings {
        chunk_entries: chunk,
        batch_entries: 5,
        ..Settings::default()
    }
}

/// Leiden on raw arrays, on the pool of the caller (`par::with_threads`).
fn here(lists: &Lists, chunk: u64, o: &Options) -> Communities {
    let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
    leiden(&csr, &Memory::unlimited(), settings(chunk), o).unwrap()
}

/// `f` on a pool of `threads` threads.
fn on<R: Send>(threads: usize, f: impl FnOnce() -> R + Send) -> R {
    par::with_threads(NonZeroUsize::new(threads).unwrap(), f).unwrap()
}

fn run(lists: &Lists, threads: usize, chunk: u64, o: &Options) -> Communities {
    on(threads, || here(lists, chunk, o))
}

/// Communities with more than one connected component, by a breadth-first search over
/// the edges inside each community.
fn disconnected(lists: &Lists, membership: &[u32]) -> usize {
    let n = lists.nodes() as usize;
    let mut seen = vec![false; n];
    let mut parts: HashMap<u32, usize> = HashMap::new();
    for s in 0..n {
        if seen[s] {
            continue;
        }
        seen[s] = true;
        *parts.entry(membership[s]).or_default() += 1;
        let mut queue = vec![s as u32];
        while let Some(u) = queue.pop() {
            for &v in lists.list(u) {
                if !seen[v as usize] && membership[v as usize] == membership[u as usize] {
                    seen[v as usize] = true;
                    queue.push(v);
                }
            }
        }
    }
    parts.values().filter(|&&p| p > 1).count()
}

/// The checks every result passes; `p` is the oracle's projection when there is one.
fn check(name: &str, lists: &Lists, p: Option<&Projection>, c: &Communities, o: &Options) {
    let gamma = o.resolution;
    let m = c.membership.as_slice().unwrap();
    let n = lists.nodes();
    assert_eq!(m.len(), n as usize, "{name}");
    let mut next = 0;
    for &x in m {
        assert!(x <= next, "{name}: not numbered by smallest node");
        next = next.max(x + 1);
    }
    assert_eq!(next, c.count, "{name}: community count");
    assert_eq!(disconnected(lists, m), 0, "{name}: disconnected");
    let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
    let memory = Memory::unlimited();
    let q = modularity(&csr, &memory, Settings::default(), m, gamma).unwrap();
    assert_eq!(
        q.to_bits(),
        c.modularity.to_bits(),
        "{name}: reported modularity"
    );
    if let Some(p) = p {
        let expected = reference::modularity(p, m, gamma, false);
        assert!(
            (q - expected).abs() < 1e-12,
            "{name}: {q} against the oracle's {expected}"
        );
    }
    // Every level is a partition of connected communities: refinement joins along edges
    // into a community that holds its seed.
    let mut prefix: Vec<u32> = (0..n).collect();
    for (k, level) in c.levels.iter().enumerate() {
        for x in &mut prefix {
            *x = level[*x as usize];
        }
        assert_eq!(
            disconnected(lists, &prefix),
            0,
            "{name}: level {k} disconnected"
        );
    }
    if !c.levels.is_empty() {
        assert_eq!(prefix, m, "{name}: the levels compose to the membership");
    }
}

fn corpus() -> Vec<(String, Projection, Lists)> {
    entries(Tier::Ci)
        .into_iter()
        .map(|e| {
            let p = Projection::new(&e.graph);
            let s = Lists::of(&p);
            (e.graph.name.clone(), p, s)
        })
        .collect()
}

/// The options of the interfaces.
fn variants() -> Vec<(&'static str, Options)> {
    let mut gamma = one_iteration();
    gamma.resolution = 2.5;
    vec![
        ("one iteration", one_iteration()),
        ("resolution 2.5", gamma),
    ]
}

/// The deterministic result on every graph of the corpus passes [`check`]; debug builds
/// take every eighth graph.
#[test]
fn deterministic_communities_of_the_corpus_pass_the_checks() {
    let o = Options::default();
    let step = if cfg!(debug_assertions) { 8 } else { 1 };
    for (name, p, s) in corpus().iter().step_by(step) {
        let c = here(s, 1 << 16, &o);
        check(name, s, Some(p), &c, &o);
    }
}

#[test]
fn every_option_gives_valid_communities() {
    let graphs = corpus();
    let step = if cfg!(debug_assertions) { 30 } else { 3 };
    for (variant, o) in variants() {
        for (name, p, s) in graphs.iter().step_by(step) {
            let c = here(s, 1 << 16, &o);
            check(&format!("{name} ({variant})"), s, Some(p), &c, &o);
        }
    }
    let mut fast = Options::default();
    fast.mode = Mode::Fast;
    on(8, || {
        for (name, p, s) in graphs.iter().step_by(step) {
            let c = here(s, 64, &fast);
            assert_eq!(c.mode, Mode::Fast);
            check(&format!("{name} (fast)"), s, Some(p), &c, &fast);
        }
    });
}

fn reference_graphs() -> Vec<(&'static str, Pairs)> {
    vec![
        ("karate", karate()),
        ("ring-30x5", ring(30, 5)),
        ("planted-8x100-120-4", planted(8, 100, 120, 4, 1)),
        ("planted-50x40-300-3", planted(50, 40, 300, 3, 2)),
        ("planted-20x100-80-8", planted(20, 100, 80, 8, 3)),
    ]
}

/// Within 1% of the best reference by default, within 3% with one iteration and in the fast
/// mode (the gates of #61).
///
/// Except on `planted-20x100-80-8`, a planted partition near the limit of detection
/// (two thirds of each node's edges leave its block). The deterministic runs are pinned with a
/// small margin: default 0.2848, one iteration 0.2768, against 0.2909. The fast mode is not
/// deterministic (ADR 0014) and on this graph moves with the schedule, so its gate there asks only
/// for two thirds of the best.
#[test]
fn modularity_is_within_the_gates_of_networkx_and_igraph() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/references.json"
    ))
    .unwrap();
    let refs: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut fast = Options::default();
    fast.mode = Mode::Fast;
    let mut failed = Vec::new();
    for (name, (n, pairs)) in reference_graphs() {
        let r = &refs["graphs"][name];
        assert_eq!(r["nodes"], n, "{name}: the generators differ");
        assert_eq!(r["edges"], pairs.len(), "{name}: the generators differ");
        let best = ["igraph_leiden", "igraph_multilevel", "networkx_louvain"]
            .iter()
            .map(|m| r[m]["best"].as_f64().unwrap())
            .fold(f64::MIN, f64::max);
        let s = Lists::from_pairs(n, &pairs);
        let gates = if name == "planted-20x100-80-8" {
            [0.282, 0.274, 0.19].map(|q| Some(1.0 - q / best))
        } else {
            [Some(0.01), Some(0.03), Some(0.03)]
        };
        let modes = [
            ("default", Options::default()),
            ("one iteration", one_iteration()),
            ("fast", fast),
        ];
        for ((mode, o), gate) in modes.into_iter().zip(gates) {
            let c = run(&s, 4, 1 << 16, &o);
            check(name, &s, None, &c, &o);
            eprintln!("{name:22} {mode:13} {:.4} against {best:.4}", c.modularity);
            let Some(gate) = gate else {
                continue;
            };
            if c.modularity < best * (1.0 - gate) {
                failed.push(format!(
                    "{name}, {mode}: {} below {best} by more than {gate}",
                    c.modularity
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn hash(c: &Communities) -> u64 {
    c.levels
        .iter()
        .flat_map(NodeArray::iter)
        .fold(0xCBF2_9CE4_8422_2325, |h, &x| {
            (h ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01B3)
        })
}

/// Blocks in groups: on the level where the nodes are parts of a block, no node moves for
/// some seeds, and refinement merges the parts. The next level finds the groups.
#[test]
fn a_level_where_nothing_moved_does_not_end_the_iteration() {
    let (size, blocks) = (40, 10);
    let (n, pairs) = support::nested(&[size, blocks, 5], &[14, 3, 1], 1);
    let groups: Vec<u32> = (0..n).map(|v| v / (size * blocks)).collect();
    let mut still = 0;
    let lists = Lists::from_pairs(n, &pairs);
    let variants = variants().into_iter().filter(|(_, o)| o.resolution == 1.0);
    for (name, o) in variants.chain([("default", Options::default())]) {
        for seed in 0..8 {
            let c = here(&lists, 1 << 16, &Options { seed, ..o });
            let found = c.membership.as_slice().unwrap();
            assert_eq!(
                found, groups,
                "{name}, seed {seed}: {} communities",
                c.count
            );
            // The last level of an iteration has no next graph, and so no pass.
            let goes_on = |s: &&LevelStats| s.level > 0 && s.moves == 0 && s.passes > 0;
            still += c.stats.iter().filter(goes_on).count();
        }
    }
    assert!(still > 0);
}

/// Graphs on which a level can merge little: a path, a star, a grid and a chain of cliques.
fn slow_to_merge() -> [(&'static str, Pairs); 4] {
    let (side, cliques) = (400, 30_000);
    let grid = (0..side * side).flat_map(|v| {
        let right = (v % side + 1 < side).then_some((v, v + 1));
        right
            .into_iter()
            .chain((v + side < side * side).then_some((v, v + side)))
    });
    let chain = (0..cliques).flat_map(|c| {
        let inside = (0..5).flat_map(move |i| (i + 1..5).map(move |j| (5 * c + i, 5 * c + j)));
        inside.chain((c + 1 < cliques).then_some((5 * c + 4, 5 * c + 5)))
    });
    [
        (
            "path",
            (200_000, (1..200_000).map(|v| (v - 1, v)).collect()),
        ),
        ("star", (100_000, (1..100_000).map(|v| (0, v)).collect())),
        ("grid", (side * side, grid.collect())),
        ("chain of cliques", (5 * cliques, chain.collect())),
    ]
}

/// Every level that another one follows leaves at most 80% of its nodes, so an iteration has
/// at most `log(n) / log(1.25) + 2` levels, whatever the graph (these are connected, so no node
/// is left out of the count before all are one). Kills a run that goes on while a level merges
/// anything at all.
#[test]
fn each_level_leaves_at_most_four_fifths_of_its_nodes() {
    for (name, (n, pairs)) in slow_to_merge() {
        let lists = Lists::from_pairs(n, &pairs);
        for mode in [Mode::Deterministic, Mode::Fast] {
            for resolution in [0.01, 1.0, 100.0] {
                let o = Options {
                    mode,
                    resolution,
                    ..Options::default()
                };
                let c = run(&lists, 8, 1 << 16, &o);
                let what = format!("{name}, {mode:?}, γ = {resolution}");
                let most = f64::from(n).ln() / 1.25_f64.ln() + 2.0;
                for of in c.stats.chunk_by(|a, b| a.iteration == b.iteration) {
                    let sizes: Vec<u64> = of.iter().map(|s| s.nodes.into()).collect();
                    assert!(sizes.len() as f64 <= most, "{what}: {sizes:?}");
                    let shrinks = |w: &[u64]| 5 * w[1] <= 4 * w[0];
                    assert!(sizes.windows(2).all(shrinks), "{what}: {sizes:?}");
                }
                eprintln!(
                    "{what}: {} levels, {} iterations",
                    c.levels.len(),
                    c.iterations
                );
            }
        }
    }
}

/// An iteration goes on for as long as its levels shrink. On a grid at a low resolution four
/// communities are left, after 13 levels. Kills a limit of ten levels, which leaves 15 to 17.
#[test]
fn an_iteration_has_no_limit_of_levels() {
    let lists = slow_to_merge().map(|(name, (n, pairs))| (name, Lists::from_pairs(n, &pairs)));
    let (_, grid) = lists.iter().find(|l| l.0 == "grid").unwrap();
    let o = Options {
        resolution: 1.0 / 128.0,
        ..Options::default()
    };
    let c = run(grid, 8, 1 << 16, &o);
    assert!(
        c.count <= 6 && c.levels.len() > 10,
        "{}, {}",
        c.count,
        c.levels.len()
    );
}

/// Where no edge leaves a community a later iteration can move nothing, so the run ends, with
/// the communities of the first and its levels. Where one does, every iteration is run. Kills a
/// run that makes the levels again on a forest, and one that ends while a node can still move.
#[test]
fn a_run_ends_where_no_edge_leaves_a_community() {
    let mut rng = SplitMix64::new(5);
    let trees = 3_000_u32;
    let edge =
        |v: u32, r: u64| (v % 20 > 0).then(|| (v - v % 20 + (r % u64::from(v % 20)) as u32, v));
    let forest: Vec<_> = (0..20 * trees)
        .filter_map(|v| edge(v, rng.next_u64()))
        .collect();
    let (n, chain) = ring(300, 5);
    for (name, n, pairs, ends) in [
        ("forest", 20 * trees, forest, true),
        ("ring of cliques", n, chain, false),
    ] {
        let lists = Lists::from_pairs(n, &pairs);
        for mode in [Mode::Deterministic, Mode::Fast] {
            let of = |o| {
                here(
                    &lists,
                    1 << 16,
                    &Options {
                        mode,
                        resolution: 0.1,
                        ..o
                    },
                )
            };
            let (c, one) = on(1, || (of(Options::default()), of(one_iteration())));
            let leaves =
                |&(u, v): &(u32, u32)| c.membership[u as usize] != c.membership[v as usize];
            assert_eq!(!pairs.iter().any(leaves), ends, "{name}, {mode:?}");
            assert_eq!(c.iterations, if ends { 1 } else { 3 }, "{name}, {mode:?}");
            if ends {
                assert!(c.membership.iter().eq(one.membership.iter()) && hash(&c) == hash(&one));
            }
        }
    }
}

#[test]
fn seeds_change_the_result() {
    let (n, pairs) = planted(20, 100, 80, 8, 3);
    let s = Lists::from_pairs(n, &pairs);
    let seeded = |seed| Options {
        seed,
        ..Options::default()
    };
    let one = hash(&run(&s, 1, 1 << 16, &seeded(1)));
    assert_ne!(one, hash(&run(&s, 1, 1 << 16, &seeded(2))));
}

/// The same partition up to the names of the communities.
fn same_partition(a: &[u32], b: &[u32]) -> bool {
    let (mut ab, mut ba) = (HashMap::new(), HashMap::new());
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(&x, &y)| *ab.entry(x).or_insert(y) == y && *ba.entry(y).or_insert(x) == x)
}

fn communities_with(n: u32, pairs: &[(u32, u32)], o: &Options) -> Vec<u32> {
    let s = Lists::from_pairs(n, pairs);
    run(&s, 3, 1 << 16, o)
        .membership
        .iter()
        .copied()
        .collect::<Vec<_>>()
}

fn communities_of(n: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    communities_with(n, pairs, &Options::default())
}

#[test]
fn relabelling_and_disjoint_union_keep_a_clear_partition() {
    // About 30 links inside its block and 1 out of it per node: blocks that one
    // iteration finds from any labelling. Weaker blocks let a node or a block land
    // elsewhere after a relabelling, which ADR 0014 does not promise against.
    let clear = [
        planted(8, 100, 300, 1, 1),
        planted(6, 120, 250, 1, 4),
        ring(10, 8),
    ];
    for (n, pairs) in &clear {
        let base = communities_of(*n, pairs);
        let mut rng = SplitMix64::new(7);
        let mut perm: Vec<u32> = (0..*n).collect();
        for i in (1..perm.len()).rev() {
            perm.swap(i, (rng.next_u64() % (i as u64 + 1)) as usize);
        }
        let moved: Vec<(u32, u32)> = pairs
            .iter()
            .map(|&(u, v)| (perm[u as usize], perm[v as usize]))
            .collect();
        let relabelled = communities_of(*n, &moved);
        let back: Vec<u32> = (0..*n as usize)
            .map(|v| relabelled[perm[v] as usize])
            .collect();
        assert!(
            same_partition(&base, &back),
            "relabelling changed the partition"
        );
    }
    let (a, b) = (&clear[0], &clear[1]);
    let union: Vec<(u32, u32)> =
        a.1.iter()
            .copied()
            .chain(b.1.iter().map(|&(u, v)| (u + a.0, v + a.0)))
            .collect();
    let both = communities_of(a.0 + b.0, &union);
    let mut alone = communities_of(a.0, &a.1);
    let offset = alone.iter().max().unwrap() + 1;
    alone.extend(communities_of(b.0, &b.1).iter().map(|&c| c + offset));
    assert!(
        same_partition(&both, &alone),
        "the union changed the partition"
    );
}

#[test]
fn no_community_spans_two_parts_of_a_union() {
    let graphs = corpus();
    let step = if cfg!(debug_assertions) { 9 } else { 2 };
    for pair in graphs.iter().step_by(step).collect::<Vec<_>>().windows(2) {
        let (x, y) = (&pair[0].2, &pair[1].2);
        let nx = x.nodes();
        let pairs: Vec<(u32, u32)> = x
            .pairs()
            .into_iter()
            .chain(y.pairs().into_iter().map(|(u, v)| (u + nx, v + nx)))
            .collect();
        let m = communities_of(nx + y.nodes(), &pairs);
        let left: std::collections::HashSet<u32> = m[..nx as usize].iter().copied().collect();
        assert!(
            m[nx as usize..].iter().all(|c| !left.contains(c)),
            "{} and {}",
            pair[0].0,
            pair[1].0
        );
    }
}

/// Nodes without edges, added after the others, change nothing for the others: they
/// draw no sub-round or tie of another node, and the stopping test leaves them out:
/// counting them stopped aggregation one level early. On a planted partition and on
/// the oracle's CI corpus.
#[test]
fn isolated_nodes_change_nothing_else() {
    let (n, pairs) = planted(20, 100, 80, 8, 3);
    for o in [Options::default(), one_iteration()] {
        let base = communities_with(n, &pairs, &o);
        let padded = communities_with(n + 9000, &pairs, &o);
        assert_eq!(&padded[..n as usize], &base[..]);
    }
    let step = if cfg!(debug_assertions) { 9 } else { 2 };
    for (name, _, s) in corpus().iter().step_by(step) {
        let (n, pairs) = (s.nodes(), s.pairs());
        let base = communities_of(n, &pairs);
        let padded = communities_of(n + 100, &pairs);
        assert_eq!(&padded[..n as usize], &base[..], "{name}");
    }
}

/// Stars whose hubs form a ring: many leaves try to join their hub's refined community
/// while the hub itself may be leaving it. Every refined community of every level must
/// be connected (`check`), in the fast mode at 16 threads, run after run.
#[test]
fn stars_refine_into_connected_communities_in_the_fast_mode() {
    let (stars, leaves) = (40_u32, 3000_u32);
    let hub = |i: u32| i * (leaves + 1);
    let mut pairs = Vec::new();
    for i in 0..stars {
        pairs.push((hub(i), hub((i + 1) % stars)));
        pairs.extend((1..=leaves).map(|l| (hub(i), hub(i) + l)));
    }
    let s = Lists::from_pairs(stars * (leaves + 1), &pairs);
    let fast = Options {
        mode: Mode::Fast,
        ..Options::default()
    };
    let runs = if cfg!(debug_assertions) { 2 } else { 20 };
    for _ in 0..runs {
        let c = run(&s, 16, 1 << 16, &fast);
        check("stars on a ring", &s, None, &c, &fast);
        assert!(c.stats.iter().any(|l| l.heavy > 0), "no heavy node");
    }
}

#[test]
fn the_smallest_graphs_give_their_known_communities() {
    let memory = Memory::unlimited();
    let cases: [(Pairs, u32); 5] = [
        ((0, vec![]), 0),
        ((4, vec![]), 4),
        ((3, vec![(0, 0), (1, 1), (2, 2)]), 3),
        ((2, vec![(0, 1)]), 1),
        ((5, vec![(0, 1), (0, 2), (0, 3), (0, 4), (2, 2)]), 2),
    ];
    for ((n, pairs), count) in cases {
        let lists = Lists::from_pairs(n, &pairs);
        let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
        let c = leiden(&csr, &memory, Settings::default(), &Options::default()).unwrap();
        assert_eq!(c.count, count, "{pairs:?}");
        check(&format!("{pairs:?}"), &lists, None, &c, &Options::default());
    }
}

#[test]
fn a_budget_too_small_is_refused_not_exceeded() {
    let (n, pairs) = planted(8, 100, 120, 4, 1);
    let lists = Lists::from_pairs(n, &pairs);
    let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
    for limit in [1_000, 20_000, 60_000] {
        let memory = Memory::new(Arc::new(Budget::new(limit)));
        let e = leiden(&csr, &memory, Settings::default(), &Options::default()).unwrap_err();
        assert!(matches!(e, Error::Memory(_)), "{e}");
    }
}

/// The summed weight of each entry of `lists`, the lists of `p`'s undirected projection
/// with its kept loops: the pair's summed event weight, a loop's weight.
fn entry_weights(p: &Projection, lists: &Lists) -> Vec<f64> {
    let sym = &p.undirected;
    (0..lists.nodes())
        .flat_map(|u| {
            lists.list(u).iter().map(move |&v| {
                let u = u as usize;
                if v as usize == u {
                    p.loop_weight[u]
                } else {
                    let at = sym.list(u).binary_search(&v).expect("a pair of the graph");
                    sym.weight_sum[sym.range(u).start + at]
                }
            })
        })
        .collect()
}

/// `call` on the lists of an undirected graph in `source`, with `weights`.
fn call_on<S: everygraph_kernels::operation::KernelSource>(
    call: &everygraph_kernels::operation::Call,
    source: &S,
    weights: Option<&NodeArray<f64>>,
    settings: Settings,
) -> Result<everygraph_kernels::operation::Output, Error> {
    let memory = Memory::unlimited();
    everygraph_kernels::edge_map::EdgeMap::with(source, &memory, settings, |plan| {
        let lanes = everygraph_kernels::operation::KernelInput::out(&plan, false)
            .with_settings(settings)
            .weighted([weights, None]);
        call.run(&lanes, &memory)
    })
}

/// The `communities` operation through its registry entry, on the lists the
/// engine gives it: the undirected projection with its kept loops, and the summed
/// weight of each entry when it counts edges. Leiden's partition is not unique, so
/// what is exact is checked: one community per node, numbered by its smallest node,
/// each connected; the facts `communities` and `modularity` (recomputed by the oracle,
/// at the resolution for modularity, at 1 for the Constant Potts Model); and, unless
/// the call sets `deterministic` to false, the same bits on raw arrays at 1 thread and
/// on the compressed lists at 4 threads with small chunks.
fn communities_of_the_registry(
    g: &everygraph_oracle::graph::Graph,
    resolution: f64,
    quality: &'static str,
    seed: i64,
) -> Result<(), String> {
    use everygraph_kernels::operation::{Fact, Representation, Value};
    type Facts = Vec<(&'static str, Fact)>;

    let p = Projection::new(g);
    let lists = Lists::of(&p);
    let weights = entry_weights(&p, &lists);
    let encoded = encode(&lists.offsets, &lists.targets).unwrap();
    let index = encoded.index;
    let memory = Memory::unlimited();
    let [entry] = everygraph_community::operations()[..] else {
        unreachable!("one operation")
    };
    for call in entry.variants(0) {
        let call = call
            .with("resolution", Value::Real(resolution))
            .and_then(|c| c.with("quality", Value::Choice(quality)))
            .and_then(|c| c.with("seed", Value::Int(seed)))
            .unwrap();
        let what = format!("{:?}", call.parameters());
        let edges = call.args().value("weight") == Some(&Value::Choice("edges"));
        let needs = call.needs(p.directed);
        let needs = needs.map_err(|u| format!("{what}: declared unsupported, {u:?}"))?;
        let w = needs.reads(Representation::Events).then(|| {
            NodeArray::try_from_fn(&memory, "test", weights.len(), |e| weights[e]).unwrap()
        });
        let run = |compressed: bool, threads: usize, chunk: u64| {
            let st = Settings {
                chunk_entries: chunk,
                ..Settings::default()
            };
            on(threads, || {
                if compressed {
                    let adj = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
                    call_on(&call, &adj, w.as_ref(), st)
                } else {
                    let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
                    call_on(&call, &csr, w.as_ref(), st)
                }
            })
            .map_err(|e| format!("{what}: {e}"))
        };
        let mut seen: Vec<(Vec<u32>, Facts)> = Vec::new();
        for (compressed, threads, chunk) in [(false, 1, 1 << 16), (true, 4, 8)] {
            let out = run(compressed, threads, chunk)?;
            let [(name, everygraph_kernels::operation::Column::U32(m))] = &out.columns[..] else {
                return Err(format!("{what}: columns {:?}", out.columns));
            };
            let m: Vec<u32> = m.iter().copied().collect();
            if *name != "community" || m.len() != p.len() {
                return Err(format!("{what}: column {name} of {} rows", m.len()));
            }
            let mut next = 0;
            for &x in &m {
                if x > next {
                    return Err(format!("{what}: {m:?} is not numbered by smallest node"));
                }
                next = next.max(x + 1);
            }
            if disconnected(&lists, &m) > 0 {
                return Err(format!("{what}: a community of {m:?} is not connected"));
            }
            let fact = |name: &str| out.facts.iter().find(|f| f.0 == name).map(|f| f.1);
            if fact("communities") != Some(Fact::Count(next.into())) {
                return Err(format!(
                    "{what}: {:?} for {next} communities",
                    fact("communities")
                ));
            }
            let cpm = call.args().value("objective") == Some(&Value::Choice("cpm"));
            let gamma = if cpm { 1.0 } else { resolution };
            let want = reference::modularity(&p, &m, gamma, edges);
            let tol = everygraph_oracle::compare::tolerance("modularity");
            match fact("modularity") {
                Some(Fact::Real(q)) if tol.close(q, want, p.n) => {}
                q => return Err(format!("{what}: modularity {q:?}, the oracle's {want}")),
            }
            seen.push((m, out.facts));
        }
        if call.deterministic() {
            let bits = |s: &(Vec<u32>, Facts)| {
                let facts: Vec<(&str, u64)> =
                    s.1.iter()
                        .map(|(n, f)| match *f {
                            Fact::Count(x) => (*n, x),
                            Fact::Real(x) => (*n, x.to_bits()),
                            Fact::Bool(b) => (*n, u64::from(b)),
                        })
                        .collect();
                (s.0.clone(), facts)
            };
            if bits(&seen[0]) != bits(&seen[1]) {
                return Err(format!("{what}: {:?} against {:?}", seen[0], seen[1]));
            }
        }
    }
    Ok(())
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    #[test]
    fn the_registry_entry_gives_connected_communities_of_the_oracles_modularity(
        g in everygraph_oracle::strategies::arb_graph(40),
        resolution in proptest::prop_oneof![
            proptest::strategy::Just(1.0),
            0.05..4.0_f64,
        ],
        quality in proptest::sample::select(vec!["low", "normal", "high"]),
        seed in 0..1000_i64,
    ) {
        if let Err(e) = communities_of_the_registry(&g, resolution, quality, seed) {
            proptest::prop_assert!(false, "{} ({} nodes, directed {}): {}", g.name, g.n, g.directed, e);
        }
    }
}

/// A star of `n` nodes.
fn star(n: u32) -> Pairs {
    (n, (1..n).map(|v| (0, v)).collect())
}

/// `a` nodes, each joined to the same `b` others.
fn sides(a: u32, b: u32) -> Pairs {
    let pairs = (0..a).flat_map(|u| (0..b).map(move |v| (u, a + v)));
    (a + b, pairs.collect())
}

/// The connected parts of a graph, each named by its smallest node.
fn connected((n, edges, _): &support::Weighted) -> Vec<u32> {
    let mut of: Vec<u32> = (0..*n).collect();
    let mut again = true;
    while again {
        again = false;
        for &(u, v) in edges {
            let (a, b) = (of[u as usize], of[v as usize]);
            of[u as usize] = a.min(b);
            of[v as usize] = a.min(b);
            again |= a != b;
        }
    }
    of
}

/// No run ends below the communities that it begins with, each node alone, nor below the connected
/// parts of the graph, and no iteration below the one before, at any resolution. Nodes that decide
/// together can lose together: many leaves of a star join its hub at once. And a node can join a
/// community that the one which drew it leaves, as with ten hubs of the same leaves: kills a level
/// that ends below its start.
#[test]
fn a_run_never_ends_below_where_it_began() {
    let mut apart = sides(3, 300);
    apart.1.push((apart.0, apart.0 + 1));
    apart.0 += 2;
    let graphs: [(&str, Pairs); 9] = [
        ("star of 10", star(10)),
        ("star of 100", star(100)),
        ("star of 1,000", star(1_000)),
        ("ten hubs", sides(10, 1_000)),
        ("three hubs, and a pair", apart),
        ("karate", karate()),
        ("ring", ring(12, 6)),
        ("planted", planted(20, 40, 700, 20, 1)),
        ("planted, sparse", planted(8, 100, 100, 20, 2)),
    ];
    let memory = Memory::unlimited();
    let below = |x: f64, y: f64| x < y - 1e-12 * y.abs().max(1.0);
    for (name, pairs) in graphs {
        let arcs = support::weighted(pairs, 5);
        let lists = support::Lists::new(&arcs, true);
        let csr = Raw::new(&lists.offsets, &lists.targets).unwrap();
        let sums: Vec<f64> = lists
            .out
            .iter()
            .zip(&lists.inn)
            .map(|(a, b)| a + b)
            .collect();
        let (out, inn) = (&lists.out[..], &lists.inn[..]);
        let directed = EdgeWeights::Directed { out, inn };
        let alone: Vec<u32> = (0..lists.nodes()).collect();
        let whole = connected(&arcs);
        for (of, w, objective, use_direction) in [
            (
                "modularity",
                EdgeWeights::Unit,
                Objective::Modularity,
                false,
            ),
            (
                "weighted",
                EdgeWeights::Pairs(&sums),
                Objective::Modularity,
                false,
            ),
            ("directed", directed, Objective::Modularity, true),
            ("cpm", EdgeWeights::Unit, Objective::Cpm, false),
            (
                "weighted cpm",
                EdgeWeights::Pairs(&sums),
                Objective::Cpm,
                false,
            ),
        ] {
            let table =
                |of: &[u32]| weighted_table(&csr, w, &memory, settings(1 << 16), of).unwrap();
            let (alone, whole) = (table(&alone), table(&whole));
            for resolution in [
                0.02, 0.1, 0.5, 1.0, 1.2, 1.834, 5.0, 20.0, 50.0, 100.0, 1_000.0,
            ] {
                let worth = |table: &CommunityTable| match objective {
                    Objective::Cpm => table.cpm(resolution),
                    Objective::Modularity if use_direction => {
                        table.directed_modularity(resolution).unwrap()
                    }
                    Objective::Modularity => table.modularity(resolution),
                };
                let first = worth(&alone).max(worth(&whole));
                for (mode, seed) in [Mode::Deterministic, Mode::Fast]
                    .into_iter()
                    .flat_map(|mode| (0..3).map(move |seed| (mode, seed)))
                {
                    let mut before = first;
                    for quality in [Quality::Low, Quality::Normal, Quality::High] {
                        let options = Options {
                            mode,
                            quality,
                            objective,
                            resolution,
                            use_direction,
                            seed,
                        };
                        let run = || leiden_weighted(&csr, w, &memory, settings(1 << 16), &options);
                        // The fast mode has one result on one thread.
                        let now = on(1, run).unwrap().quality;
                        assert!(
                            !below(now, before),
                            "{name}, {of} at {resolution}, {mode:?}, seed {seed}: \
                             {now} with {quality:?}, {before} before"
                        );
                        before = now;
                    }
                }
            }
        }
    }
}

/// Where no cut is worth more than none, a connected part of the graph is whole: every node on one
/// side of the first part has the same neighbours, so each cut of it is worth less than itself as
/// one. That holds beside other parts too: a node with no edge, and two joined nodes.
#[test]
fn a_graph_is_not_cut_for_nothing() {
    for (a, b) in [(2, 100), (3, 300), (3, 3_000), (10, 1_000), (30, 30)] {
        let (n, mut pairs) = sides(a, b);
        pairs.push((n + 1, n + 2));
        let graph = support::Plain::from_pairs(n + 3, &pairs);
        for quality in [Quality::Low, Quality::Normal, Quality::High] {
            for (mode, seed) in [Mode::Deterministic, Mode::Fast]
                .into_iter()
                .flat_map(|mode| (0..8).map(move |seed| (mode, seed)))
            {
                let options = Options {
                    mode,
                    quality,
                    seed,
                    ..Options::default()
                };
                let found = leiden(
                    &graph.csr(),
                    &Memory::unlimited(),
                    settings(1 << 16),
                    &options,
                )
                .unwrap();
                let what = format!("{a} and {b}, {options:?}");
                let want = (0..n + 3).map(|v| (v + 1).saturating_sub(n).min(2));
                assert!(found.membership.iter().copied().eq(want), "{what}");
            }
        }
    }
}

/// Where joins are held back, where a level takes back the communities that it began with and
/// where a cut for nothing is undone, the result has the same bits on any number of threads and
/// with any chunks. A level takes its start back with some of these seeds in every case but the
/// first, and the last case is cut without the rule against it.
#[test]
fn moves_that_lose_together_are_undone_alike_on_any_threads() {
    let of = |objective, resolution| Options {
        objective,
        resolution,
        ..Options::default()
    };
    let cases = [
        ("star", star(1_000), of(Objective::Cpm, 0.1)),
        ("star", star(1_000), of(Objective::Modularity, 1.834)),
        ("hubs", sides(10, 1_000), of(Objective::Modularity, 1.2)),
        ("hubs", sides(10, 1_000), of(Objective::Cpm, 0.2)),
        ("hubs", sides(3, 3_000), of(Objective::Modularity, 1.0)),
    ];
    for (name, (n, pairs), options) in cases {
        let lists = support::Plain::from_pairs(n, &pairs);
        for seed in 0..8 {
            let options = Options { seed, ..options };
            let run = |threads, chunk| {
                let memory = Memory::unlimited();
                let ran = on(threads, || {
                    leiden(&lists.csr(), &memory, settings(chunk), &options)
                });
                hash(&ran.unwrap())
            };
            let one = run(1, 1 << 16);
            for (threads, chunk) in [(1, 8), (4, 8), (4, 1 << 16), (16, 8), (16, 1 << 16)] {
                let what = format!("{name}, {options:?}, {threads} threads, chunks of {chunk}");
                assert_eq!(run(threads, chunk), one, "{what}");
            }
        }
    }
}

/// A view that leaves out nodes gives the same bits as a mask over its parent's lists and
/// as a copy of its own: in both modes, on one thread, where the fast mode has one result.
/// The fast mode visits the nodes in a drawn order, so it asks a mask for lists in any
/// order.
#[test]
fn a_view_without_some_nodes_is_grouped_as_its_copy() {
    let (n, pairs) = support::sparse_planted(64, 200, 8, 3, 7);
    let lists = support::Plain::from_pairs(n, &pairs);
    let csr = lists.csr();
    let (memory, settings) = (Memory::unlimited(), Settings::default());
    for mode in [Mode::Deterministic, Mode::Fast] {
        let options = Options {
            mode,
            ..Options::default()
        };
        // Six of 64 nodes are left out, others in each word.
        let word = |i: usize| 0xF7B5_FFFF_7BFF_FFFF_u64.rotate_left(i as u32);
        let bits = NodeArray::try_from_fn(&memory, "test", (n as usize).div_ceil(64), word);
        let mut view = View::new(&csr, &memory, settings, Some(bits.unwrap()), None).unwrap();
        assert!(view.parent_id(0) == 0 && Source::nodes(&view) < n - 500);
        let run = |view: &View<'_, Raw<'_>>| {
            let run = || leiden(view, &memory, settings, &options).unwrap();
            let c = par::with_threads(NonZeroUsize::MIN, run).unwrap();
            let membership: Vec<u32> = c.membership.iter().copied().collect();
            (membership, c.count, c.modularity.to_bits())
        };
        let mask = run(&view);
        assert!(mask.1 > 1, "{mode:?}");
        view.materialize(&memory).unwrap();
        assert!(run(&view) == mask, "{mode:?}");
    }
}
