// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of the private steps of a level.

// Small generated graphs and draws: casts cannot truncate, and counts are exact floats.
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]

use everygraph_core::rng::{Purpose, draw};
use everygraph_kernels::edge_map::{Raw, Settings};

use super::moving::{Gain, Move, commit, heavy};
use super::*;
use crate::table::Tables;

/// The heavy nodes of a star with `leaves` leaves, and of a cycle of `n` nodes.
fn heavy_ids(offsets: &[u64], targets: &[u32]) -> Vec<u32> {
    let csr = Raw::new(offsets, targets).unwrap();
    let memory = Memory::unlimited();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let k = strengths(&plan, &memory, Weights::Unit, &Options::default()).unwrap();
        let g = LevelGraph::new(&plan, Weights::Unit, &k);
        heavy(g, k.total).iter().map(|v| v.get()).collect()
    })
}

#[test]
fn heavy_nodes_hold_more_than_a_thousandth_of_the_volume() {
    // A star: the hub holds half of 2W, a leaf 1 / (2 * leaves).
    for leaves in [10_u32, 600, 3000] {
        let offsets: Vec<u64> = std::iter::once(0)
            .chain((0..=leaves).map(|i| u64::from(leaves + i)))
            .collect();
        let targets: Vec<u32> = (1..=leaves)
            .chain(std::iter::repeat_n(0, leaves as usize))
            .collect();
        let heavy = heavy_ids(&offsets, &targets);
        let expected: Vec<u32> = if leaves < 500 {
            (0..=leaves).collect()
        } else {
            vec![0]
        };
        assert_eq!(heavy, expected, "{leaves} leaves");
    }
    // A cycle of n nodes: each holds 1 / n of 2W, heavy only below 1,000 nodes.
    for (n, count) in [(999_u32, 999), (1000, 0), (4000, 0)] {
        let offsets: Vec<u64> = (0..=u64::from(n)).map(|i| 2 * i).collect();
        let targets: Vec<u32> = (0..n)
            .flat_map(|v| {
                let mut l = [(v + n - 1) % n, (v + 1) % n];
                l.sort_unstable();
                l
            })
            .collect();
        assert_eq!(heavy_ids(&offsets, &targets).len(), count, "cycle of {n}");
    }
}

/// A 64-bit linear congruential step, for test data.
fn step(x: &mut u64) -> u64 {
    *x = x
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *x >> 33
}

#[test]
fn ranks_count_the_nodes_with_an_entry_across_blocks() {
    // Five and a half blocks: block 2 has no entry at all, the others random holes.
    let n = 5 * RANK_BLOCK.get() + RANK_BLOCK.get() / 2;
    let mut x = 7;
    let k: Vec<u64> = (0..n)
        .map(|v| {
            let draw = step(&mut x);
            if (120_000..270_000).contains(&v) || draw.is_multiple_of(5) {
                0
            } else {
                1 + draw % 3
            }
        })
        .collect();
    let mut next = 0;
    let expected: Vec<Option<u32>> = k
        .iter()
        .map(|&s| {
            (s > 0).then(|| {
                next += 1;
                next - 1
            })
        })
        .collect();
    let ranks = Ranks::new(&k);
    assert_eq!(ranks.count(), next);
    assert_eq!(ranks.blocks(), n.div_ceil(RANK_BLOCK.get()));
    let mut seen: Vec<Option<u32>> = (0..n).map(|_| None).collect();
    for b in 0..ranks.blocks() {
        ranks.each(b, |v, r| {
            assert!(seen[v as usize].replace(r).is_none(), "node {v} twice");
        });
    }
    assert_eq!(seen, expected);
    let column = ranks
        .column(&Memory::unlimited(), "ranks", |r| r + 1)
        .unwrap();
    let plus_one: Vec<u32> = expected.iter().map(|r| r.map_or(0, |r| r + 1)).collect();
    assert_eq!(column.whole(), plus_one);
}

/// Sorted lists of a random graph of `n` nodes and about `3n` pairs, loops dropped.
fn random_lists(n: u32, seed: u64) -> (Vec<u64>, Vec<u32>) {
    let mut x = seed;
    let mut lists: Vec<Vec<u32>> = (0..n).map(|_| Vec::new()).collect();
    for _ in 0..3 * n {
        let (u, v) = (step(&mut x) as u32 % n, step(&mut x) as u32 % n);
        if u != v {
            lists[u as usize].push(v);
            lists[v as usize].push(u);
        }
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

/// Greedy refinement with every node in one community of local moving, against a
/// sequential reference of its sub-rounds: in each, every node still alone picks the
/// refined community of best positive gain against the state at the sub-round's start,
/// and joins it unless that community's node also picked one. Returns the joins and the
/// nodes that stayed alone with a neighbour.
fn refinement_against_a_reference(n: u32, seed: u64, resolution: f64) -> (usize, usize) {
    let (offsets, targets) = random_lists(n, seed);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options {
        resolution,
        ..Options::default()
    };
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let k = strengths(&plan, &memory, Weights::Unit, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
            stage: 0,
            coarsening: crate::leiden::Coarsening::USUAL,
        };
        let ranks = Ranks::new(k.of.whole());
        let one: Vec<u32> = (0..n).map(|_| 0).collect();
        let st = Moving::new(&plan, &memory, &k, &ranks, Some(&one), &ctx).unwrap();
        let schedule = Schedule::refining(&ranks, &memory, &ctx).unwrap();
        let g = LevelGraph::new(&plan, Weights::Unit, &k);
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        let rcomm = refine(g, &memory, &st, &schedule, &tables, &ctx).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| rcomm.load(v, Relaxed).get())
            .collect();

        let Schedule::Rounds { ids, starts } = &schedule else {
            unreachable!("the deterministic mode")
        };
        let list =
            |u: u32| &targets[offsets[u as usize] as usize..offsets[u as usize + 1] as usize];
        let gamma = resolution * (1.0 / k.total as f64);
        let mut rcomm: Vec<u32> = (0..n).collect();
        let mut rsigma: Vec<u64> = k.of.iter().copied().collect();
        for w in starts.windows(2) {
            let picks: Vec<(u32, u32)> = ids.whole()[w[0]..w[1]]
                .iter()
                .filter_map(|&u| {
                    let ku = k.of[u as usize];
                    if rcomm[u as usize] != u || rsigma[u as usize] != ku {
                        return None;
                    }
                    let mut sums = std::collections::BTreeMap::new();
                    for &v in list(u) {
                        *sums.entry(rcomm[v as usize]).or_insert(0_u64) += 1;
                    }
                    let f = gamma * ku as f64;
                    let mut best = None::<(f64, u32)>;
                    for (&d, &kud) in &sums {
                        let value = kud as f64 - f * rsigma[d as usize] as f64;
                        let better = best.is_none_or(|(b, bd)| {
                            value > b
                                || (value == b
                                    && before(st.salt.whole(), st.salt[u as usize], d, bd))
                        });
                        if value > 0.0 && d != u && better {
                            best = Some((value, d));
                        }
                    }
                    best.map(|(_, d)| (u, d))
                })
                .collect();
            let picked: std::collections::BTreeSet<u32> = picks.iter().map(|p| p.0).collect();
            for (u, d) in picks {
                if !picked.contains(&d) {
                    let ku = k.of[u as usize];
                    rcomm[u as usize] = d;
                    rsigma[d as usize] += ku;
                    rsigma[u as usize] -= ku;
                }
            }
        }
        assert_eq!(
            got, rcomm,
            "{n} nodes, seed {seed}, resolution {resolution}"
        );
        let joins = (0..n).filter(|&v| rcomm[v as usize] != v).count();
        let alone = (0..n)
            .filter(|&v| rcomm[v as usize] == v && !list(v).is_empty())
            .count();
        (joins, alone)
    })
}

#[test]
fn greedy_refinement_follows_its_sequential_reference() {
    for (n, seed, resolution) in [(300, 1, 1.0), (300, 2, 4.0), (2000, 3, 1.0), (2000, 4, 8.0)] {
        let (joins, alone) = refinement_against_a_reference(n, seed, resolution);
        assert!(
            joins > 0 && alone > 0,
            "{n}, {seed}: {joins} joins, {alone} alone"
        );
    }
}

/// Deterministic local moving from singletons, against a sequential reference written
/// from the module documentation: blocks of `2^b` entries cut from the prefix sums of
/// the degrees, a sub-round drawn per block, every active node of a sub-round deciding
/// against the state at its start, the singleton rule, swap prevention (of two opposite
/// directions between two communities, the one of larger total gain stays; a cancelled
/// node stays active), the neighbours of a deciding node woken, and sweeps until one
/// gains at most `tol`. Returns the moves made and the moves cancelled.
fn local_moving_against_a_reference(n: u32, seed: u64, resolution: f64, tol: f64) -> (u64, u64) {
    let (offsets, targets) = random_lists(n, seed);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options {
        resolution,
        seed,
        ..Options::default()
    };
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let k = strengths(&plan, &memory, Weights::Unit, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
            stage: 0,
            coarsening: crate::leiden::Coarsening::USUAL,
        };
        let ranks = Ranks::new(k.of.whole());
        let st = Moving::new(&plan, &memory, &k, &ranks, None, &ctx).unwrap();
        let g = LevelGraph::new(&plan, Weights::Unit, &k);
        let schedule = Schedule::moving(g, &ranks, &memory, &ctx).unwrap();
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        let moved = local_move(g, &memory, &st, &schedule, &tables, &ctx, tol).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| st.comm.load(v, Relaxed).get())
            .collect();

        let degree = |u: u32| offsets[u as usize + 1] - offsets[u as usize];
        let with_entry: Vec<u32> = (0..n).filter(|&u| degree(u) > 0).collect();
        let rounds = (with_entry.len() as u32 / 65_536)
            .next_power_of_two()
            .clamp(4, 1024);
        let b = (offsets[n as usize] / (u64::from(rounds) * 32))
            .ilog2()
            .min(14);
        let mut round: Vec<Vec<u32>> = (0..rounds).map(|_| Vec::new()).collect();
        let mut at = 0;
        for &u in &with_entry {
            let block = u32::try_from(at >> b).unwrap();
            let r = draw(seed, Purpose::LEIDEN_ROUND, [block, 0, 0, 0]) >> (64 - rounds.ilog2());
            round[r as usize].push(u);
            at += degree(u);
        }
        let list =
            |u: u32| &targets[offsets[u as usize] as usize..offsets[u as usize + 1] as usize];
        let mut comm: Vec<u32> = (0..n).collect();
        let mut sigma: Vec<u64> = k.of.iter().copied().collect();
        let mut size: Vec<u32> = (0..n).map(|_| 1).collect();
        let mut active: Vec<bool> = (0..n).map(|_| true).collect();
        let (mut made, mut cancelled, mut sweeps) = (0, 0, 0);
        while sweeps < MAX_SWEEPS {
            sweeps += 1;
            let (mut gain, mut processed) = (0_u64, 0);
            for nodes in &round {
                let frontier: Vec<u32> = nodes
                    .iter()
                    .copied()
                    .filter(|&u| std::mem::replace(&mut active[u as usize], false))
                    .collect();
                processed += frontier.len();
                let mut moves = Vec::new();
                for u in frontier {
                    let (c, ku) = (comm[u as usize], k.of[u as usize]);
                    let mut sums = std::collections::BTreeMap::new();
                    for &v in list(u) {
                        *sums.entry(comm[v as usize]).or_insert(0_u64) += 1;
                    }
                    let f = resolution * ku as f64 * ctx.coefficient;
                    let value = |kud: u64, d: u32| {
                        let s = sigma[d as usize] - if d == c { ku } else { 0 };
                        kud as f64 - f * s as f64
                    };
                    let mut best = None::<(f64, u32)>;
                    for (&d, &kud) in &sums {
                        let x = value(kud, d);
                        let better = best.is_none_or(|(y, bd)| {
                            x > y || (x == y && before(st.salt.whole(), st.salt[u as usize], d, bd))
                        });
                        if d != c && better {
                            best = Some((x, d));
                        }
                    }
                    let Some((x, d)) = best else { continue };
                    let stay = value(sums.get(&c).copied().unwrap_or(0), c);
                    let singletons = size[c as usize] == 1 && size[d as usize] == 1;
                    if x > stay && !(d > c && singletons) {
                        let g = Gain::of(2.0 * (x - stay) * ctx.inv_total()).0;
                        moves.push((c, d, u, g));
                        for &v in list(u) {
                            active[v as usize] = true;
                        }
                    }
                }
                let mut sums = std::collections::BTreeMap::new();
                for &(c, d, _, g) in &moves {
                    *sums.entry((c, d)).or_insert(0_u64) += g;
                }
                for (c, d, u, g) in moves {
                    let own = sums[&(c, d)];
                    let back = sums.get(&(d, c));
                    if back.is_some_and(|&b| b > own || (b == own && d > c)) {
                        cancelled += 1;
                        active[u as usize] = true;
                        continue;
                    }
                    made += 1;
                    gain += g;
                    comm[u as usize] = d;
                    sigma[c as usize] -= k.of[u as usize];
                    sigma[d as usize] += k.of[u as usize];
                    size[c as usize] -= 1;
                    size[d as usize] += 1;
                }
            }
            if processed == 0 || gain as f64 <= tol * GAIN_SCALE {
                break;
            }
        }
        assert_eq!(
            moved.sweeps, sweeps,
            "{n} nodes, seed {seed}, resolution {resolution}"
        );
        assert_eq!(got, comm, "{n} nodes, seed {seed}, resolution {resolution}");
        assert_eq!(moved.moves, made);
        (made, cancelled)
    })
}

#[test]
fn local_moving_follows_its_sequential_reference() {
    for (n, seed, resolution) in [(2000, 1, 1.0), (2000, 2, 4.0), (20_000, 3, 1.0)] {
        for tol in [f64::INFINITY, 1e-2, 3e-3, 1e-3, 3e-4, 1e-4, 0.0] {
            let (made, cancelled) = local_moving_against_a_reference(n, seed, resolution, tol);
            assert!(
                made > 0 && cancelled > 0,
                "{n}, {seed}, {tol}: {made} moves, {cancelled} cancelled"
            );
        }
    }
}

/// Lists and per-entry weights in the units of `A` from weighted pairs `u < v`.
fn weighted_lists(n: u32, pairs: &[(u32, u32, u64)]) -> (Vec<u64>, Vec<u32>, Vec<u64>) {
    let mut lists: Vec<Vec<(u32, u64)>> = (0..n).map(|_| Vec::new()).collect();
    for &(u, v, w) in pairs {
        lists[u as usize].push((v, w));
        lists[v as usize].push((u, w));
    }
    let (mut offsets, mut targets, mut weights) = (vec![0], Vec::new(), Vec::new());
    for mut l in lists {
        l.sort_unstable();
        targets.extend(l.iter().map(|e| e.0));
        weights.extend(l.iter().map(|e| e.1));
        offsets.push(targets.len() as u64);
    }
    (offsets, targets, weights)
}

/// `commit` on a hand-made list of moves `(from, to, node, gain)` over a cycle of ten
/// nodes whose communities are `bound`, every node inactive first: the communities,
/// the active nodes and what `commit` returns.
fn commit_case(bound: &[u32], moves: &[(u32, u32, u32, u64)]) -> (Vec<u32>, Vec<bool>, (u64, u64)) {
    let n = 10_u32;
    let offsets: Vec<u64> = (0..=u64::from(n)).map(|i| 2 * i).collect();
    let targets: Vec<u32> = (0..n)
        .flat_map(|v| {
            let mut l = [(v + n - 1) % n, (v + 1) % n];
            l.sort_unstable();
            l
        })
        .collect();
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options::default();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let k = strengths(&plan, &memory, Weights::Unit, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
            stage: 0,
            coarsening: crate::leiden::Coarsening::USUAL,
        };
        let ranks = Ranks::new(k.of.whole());
        let st = Moving::new(&plan, &memory, &k, &ranks, Some(bound), &ctx).unwrap();
        for a in st.active.iter() {
            a.store(false, Relaxed);
        }
        let mut list: Vec<Move> = moves
            .iter()
            .map(|&(from, to, node, gain)| {
                assert_eq!(bound[node as usize], from);
                Move::new(node, from, to, Gain(gain))
            })
            .collect();
        let (gain, made) = commit(LevelGraph::new(&plan, Weights::Unit, &k), &st, &mut list);
        let comm = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| st.comm.load(v, Relaxed).get())
            .collect();
        let active = st.active.iter().map(|a| a.load(Relaxed)).collect();
        (comm, active, (gain.0, made))
    })
}

/// Swap prevention keeps the direction of larger total gain, and on a tie the moves to
/// the smaller label; a cancelled node stays put and active, and neither its gain nor
/// its move counts. Totals saturate.
#[test]
fn commit_keeps_the_stronger_direction() {
    let alone: Vec<u32> = (0..10).collect();
    // 0 -> 2 (5) against 2 -> 0 (3): 2 stays. 1 -> 3 (4) against 3 -> 1 (4): a tie, the
    // move to the larger label, 3, is cancelled. 6 -> 7 (2) has no move back.
    let (comm, active, done) = commit_case(
        &alone,
        &[
            (0, 2, 0, 5),
            (2, 0, 2, 3),
            (1, 3, 1, 4),
            (3, 1, 3, 4),
            (6, 7, 6, 2),
        ],
    );
    assert_eq!(comm, [2, 1, 2, 1, 4, 5, 7, 7, 8, 9]);
    let cancelled: Vec<usize> = (0..10).filter(|&v| active[v]).collect();
    assert_eq!(cancelled, [1, 2]);
    assert_eq!(done, (5 + 4 + 2, 3));
    // Nodes 4 and 6 in community 4, node 5 in 5: 4 -> 5 twice, each 2^63, saturates and
    // beats 5 -> 4 at 2^64 - 2, which a wrapped sum would lose to.
    let mut bound = alone.clone();
    bound[6] = 4;
    let (comm, active, done) = commit_case(
        &bound,
        &[
            (4, 5, 4, 1 << 63),
            (4, 5, 6, 1 << 63),
            (5, 4, 5, u64::MAX - 1),
        ],
    );
    assert_eq!((comm[4], comm[5], comm[6]), (5, 5, 5));
    assert_eq!((active[4], active[5], active[6]), (false, true, false));
    assert_eq!(done, (u64::MAX, 2));
}

/// The sub-rounds of local moving in the deterministic mode, as `(sub-round, node)`.
fn moving_rounds(offsets: &[u64], targets: &[u32], weights: &[u64]) -> Vec<(usize, u32)> {
    let csr = Raw::new(offsets, targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options::default();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let w = Weights::Entries(weights);
        let k = strengths(&plan, &memory, w, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
            stage: 0,
            coarsening: crate::leiden::Coarsening::USUAL,
        };
        let ranks = Ranks::new(k.of.whole());
        let g = LevelGraph::new(&plan, w, &k);
        let Schedule::Rounds { ids, starts } = Schedule::moving(g, &ranks, &memory, &ctx).unwrap()
        else {
            unreachable!("the deterministic mode")
        };
        starts
            .windows(2)
            .enumerate()
            .flat_map(|(r, w)| ids.whole()[w[0]..w[1]].iter().map(move |&v| (r, v)))
            .collect()
    })
}

/// Entries of weight 0 are no edges: added between random pairs of a graph, and on
/// nodes that have no other entry, they leave every block and sub-round of local moving
/// as they were.
#[test]
fn zero_weights_change_no_block() {
    for (n, seed) in [(3000_u32, 1), (40_000, 2)] {
        let (offsets, targets) = random_lists(n, seed);
        let mut x = seed;
        let mut pairs = Vec::new();
        for u in 0..n {
            for &v in &targets[offsets[u as usize] as usize..offsets[u as usize + 1] as usize] {
                if u < v {
                    pairs.push((u, v, 1 + step(&mut x) % 3));
                }
            }
        }
        let base = weighted_lists(n + 100, &pairs);
        for _ in 0..n {
            let (u, v) = (
                step(&mut x) as u32 % (n + 100),
                step(&mut x) as u32 % (n + 100),
            );
            if u != v {
                pairs.push((u.min(v), u.max(v), 0));
            }
        }
        let padded = weighted_lists(n + 100, &pairs);
        let a = moving_rounds(&base.0, &base.1, &base.2);
        assert_eq!(
            a,
            moving_rounds(&padded.0, &padded.1, &padded.2),
            "{n} nodes"
        );
        let rounds: std::collections::BTreeSet<usize> = a.iter().map(|p| p.0).collect();
        assert!(rounds.len() > 1, "{n} nodes: one sub-round");
    }
}

/// Two triangles joined by a pair of weight 0, in one community: the split follows
/// only entries of positive weight, so it gives the two triangles.
#[test]
fn the_split_does_not_follow_zero_weights() {
    let pairs = [
        (0, 1, 1),
        (0, 2, 1),
        (1, 2, 1),
        (2, 3, 0),
        (3, 4, 1),
        (3, 5, 1),
        (4, 5, 1),
    ];
    let (offsets, targets, weights) = weighted_lists(6, &pairs);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let one = plan.node_cells(&memory).unwrap();
        plan.vertices((), |(): &mut (), (), _, v, _| {
            one.store(v, plan.node(0).unwrap(), Relaxed);
        })
        .unwrap();
        let parts = split(&plan, &memory, Weights::Entries(&weights), &one).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| parts.load(v, Relaxed).get())
            .collect();
        assert_eq!(got, [0, 0, 0, 3, 3, 3]);
    });
}

/// Node 0 is in a community it gains nothing from (at resolution 2 its value there is
/// negative), and its only other neighbour, node 6, is joined by weight 0: a community
/// of mass 0 and value 0 to it. Local moving skips that candidate, so node 0 stays.
#[test]
fn local_moving_skips_a_candidate_with_no_weight() {
    let mut pairs = vec![(0, 1, 1), (0, 6, 0)];
    for a in 1..6 {
        for b in a + 1..6 {
            pairs.push((a, b, 1));
        }
    }
    let (offsets, targets, weights) = weighted_lists(7, &pairs);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options {
        resolution: 2.0,
        ..Options::default()
    };
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let w = Weights::Entries(&weights);
        let k = strengths(&plan, &memory, w, &options).unwrap();
        assert_eq!(k.of[6], 0);
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
            stage: 0,
            coarsening: crate::leiden::Coarsening::USUAL,
        };
        let ranks = Ranks::new(k.of.whole());
        let bound = [0, 0, 0, 0, 0, 0, 6];
        let st = Moving::new(&plan, &memory, &k, &ranks, Some(&bound), &ctx).unwrap();
        let g = LevelGraph::new(&plan, w, &k);
        let schedule = Schedule::moving(g, &ranks, &memory, &ctx).unwrap();
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        local_move(g, &memory, &st, &schedule, &tables, &ctx, 0.0).unwrap();
        let zero = plan.node(0).unwrap();
        assert_ne!(st.comm.load(zero, Relaxed).get(), 6);
    });
}
