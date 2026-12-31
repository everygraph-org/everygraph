// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of the private steps of a level.

// Small generated graphs and draws: casts cannot truncate, and counts are exact floats.
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Budget, InsufficientBudget, MemoryAccountant, MemoryKind};
use everygraph_kernels::edge_map::{Raw, Settings};
use everygraph_kernels::operation::Counts;

use super::moving::{Gain, Move, commit, heavy};
use super::schedule::{Block, blocks_bytes, most_nodes};
use super::*;
use crate::aggregate::{dense, quotient_with};
use crate::entry::{pieces, steps};
use crate::quality::tally;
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

/// The nodes with an entry of each block, and the draw of each block for `purpose`, from the
/// module documentation: blocks of `2^b` entries cut from the prefix sums of `degree`. The
/// draw counts by the number of the block of entries, or by its place among those with a
/// node when it is `placed`. A sub-round ends before the block, or the node where it is not
/// `placed`, that would give it more nodes than [`most_nodes`].
fn reference_rounds(
    degree: &[u64],
    seed: u64,
    purpose: Purpose,
    placed: bool,
) -> Vec<Vec<Vec<u32>>> {
    let alive = degree.iter().filter(|&&d| d > 0).count() as u32;
    let rounds = (alive / 65_536).next_power_of_two().clamp(4, 1024);
    let b = (degree.iter().sum::<u64>() / (u64::from(rounds) * 32))
        .ilog2()
        .min(14);
    let mut blocks = std::collections::BTreeMap::<u64, Vec<u32>>::new();
    let mut at = 0;
    for (u, &d) in (0..).zip(degree) {
        if d > 0 {
            blocks.entry(at >> b).or_default().push(u);
        }
        at += d;
    }
    let mut round: Vec<Vec<Vec<u32>>> = (0..rounds).map(|_| Vec::new()).collect();
    for (place, (block, nodes)) in (0..).zip(blocks) {
        let counter = if placed { place } else { block as u32 };
        let r = draw(seed, purpose, [counter, 0, 0, 0]) >> (64 - rounds.ilog2());
        if placed {
            round[r as usize].push(nodes);
        } else {
            round[r as usize].extend(nodes.into_iter().map(|u| vec![u]));
        }
    }
    let most = most_nodes(alive.into()) as usize;
    let mut cut: Vec<Vec<Vec<u32>>> = Vec::new();
    for blocks in round {
        let mut nodes = usize::MAX;
        for block in blocks {
            nodes = nodes.saturating_add(block.len());
            if nodes > most {
                cut.push(Vec::new());
                nodes = block.len();
            }
            cut.last_mut().expect("one began").push(block);
        }
    }
    cut
}

/// The refined communities of the reference: the one of each node, and of each its mass, its
/// skew and its cut, the weight between it and the rest of its community.
#[derive(Clone)]
struct Refined {
    of: Vec<u32>,
    sums: Vec<(u64, i64, i64)>,
}

impl Refined {
    /// `u`, of this mass and skew, joins `d`, whose cut changes by `change`.
    fn join(&mut self, u: u32, (d, change): (u32, i64), (mass, skew): (u64, i64)) {
        self.of[u as usize] = d;
        let to = &mut self.sums[d as usize];
        *to = (to.0 + mass, to.1 + skew, to.2 + change);
        let left = &mut self.sums[u as usize];
        (left.0, left.1) = (left.0 - mass, left.1 - skew);
    }

    fn alone(&self, u: u32, mass: u64) -> bool {
        self.of[u as usize] == u && self.sums[u as usize].0 == mass
    }
}

/// What the reference of refinement met: a test asks that its graphs hold the case it is for.
#[derive(Debug, Default)]
struct Met {
    joins: usize,
    /// The joins into a node that another block moved in the same sub-round.
    undone: usize,
    /// The nodes that have a neighbour and stayed alone.
    alone: usize,
    /// The nodes too wide for a table that joined another, and those that another had joined
    /// since they were set aside.
    wide: usize,
    joined_since: usize,
}

/// Refinement with every node in one community of local moving, against a sequential
/// reference written from the module documentation: in a sub-round each block visits its
/// nodes on a copy of the state at the sub-round's start, where every node still alone joins
/// the refined community that it picks; then the joins of all blocks are made, but for those
/// into a node that also joined another; then the nodes that found more refined communities
/// than a table holds pick one after another. A node well connected to the rest of its
/// community picks the best positive gain among the refined communities that are. With
/// `use_direction` for directed modularity, on a graph whose pairs are arcs from their smaller
/// node, a fifth of them both ways.
fn refinement_against_a_reference(
    (offsets, targets): &(Vec<u64>, Vec<u32>),
    options: &Options,
) -> Met {
    let n = offsets.len() as u32 - 1;
    let csr = Raw::new(offsets, targets).unwrap();
    let memory = Memory::unlimited();
    let skews = options.use_direction;
    let list = |u: u32| &targets[offsets[u as usize] as usize..offsets[u as usize + 1] as usize];
    let arc = |u: u32, v: u32| u < v || (u + v) % 5 == 0;
    let side = |out: bool| -> Vec<f64> {
        let of = |u, v| if out { arc(u, v) } else { arc(v, u) };
        (0..n)
            .flat_map(|u| list(u).iter().map(move |&v| f64::from(u8::from(of(u, v)))))
            .collect()
    };
    let (out, inn) = (side(true), side(false));
    let w = if skews {
        Weights::Directed {
            out: &out,
            inn: &inn,
            unit: 1.0,
        }
    } else {
        Weights::Unit
    };
    let weight = |u: u32, v: u32| {
        if skews {
            u64::from(arc(u, v)) + u64::from(arc(v, u))
        } else {
            1
        }
    };
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let k = strengths(&plan, &memory, w, options).unwrap();
        let ctx = Ctx {
            options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
        };
        let ranks = Ranks::new(k.of.whole());
        let one: Vec<u32> = (0..n).map(|_| 0).collect();
        let st = Moving::new(&plan, &memory, &k, &ranks, Some(&one), &ctx).unwrap();
        let g = LevelGraph::new(&plan, w, &k);
        let schedule = Schedule::refining(g, &ranks, &memory, &ctx).unwrap();
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        let refining = Refining::new(g, &memory, &st).unwrap();
        let rcomm = refine(g, &memory, &st, refining, schedule, &tables, &ctx).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| rcomm.load(v, Relaxed).get())
            .collect();

        let degree: Vec<u64> = (0..n).map(|u| list(u).len() as u64).collect();
        let rounds = reference_rounds(&degree, options.seed, Purpose::LEIDEN_REFINE_ROUND, true);
        let gamma = options.resolution * (1.0 / k.total as f64);
        let own = |u: u32| {
            let skew = k.skew.as_ref().map_or(0, |s| s[u as usize]);
            (k.of[u as usize], skew)
        };
        // The penalty between a set of this mass and skew and the rest of the community, which
        // is the whole graph: as many arcs leave its nodes as enter them, so its skew is 0.
        let penalty = |(mass, skew): (u64, i64)| {
            let (mass, skew) = (mass as f64, skew as f64);
            gamma * mass * (k.total as f64 - mass) + gamma * skew * skew
        };
        // What `u` picks, with the change of the cut, and how many communities it found.
        let pick = |state: &Refined, u: u32| -> (Option<(u32, i64)>, usize) {
            let mut sums = std::collections::BTreeMap::new();
            for &v in list(u) {
                *sums.entry(state.of[v as usize]).or_insert(0_u64) += weight(u, v);
            }
            let inside: u64 = sums.values().sum();
            if (inside as f64) < penalty(own(u)) {
                return (None, sums.len());
            }
            let (mass, skew) = own(u);
            let (f, h) = (gamma * mass as f64, gamma * skew as f64);
            let salt = st.salt.whole();
            let mut best: Option<(f64, u32, u64)> = None;
            for (&d, &kud) in &sums {
                let (mass, skew, cut) = state.sums[d as usize];
                let mut value = kud as f64 - f * mass as f64;
                if skews {
                    value += h * skew as f64;
                }
                let may = value > 0.0 && cut as f64 >= penalty((mass, skew));
                let better = best.is_none_or(|(b, bd, _)| {
                    value > b || (value == b && before(salt, salt[u as usize], d, bd))
                });
                if may && better {
                    best = Some((value, d, kud));
                }
            }
            let change = |kud: u64| inside.cast_signed() - 2 * kud.cast_signed();
            (best.map(|(_, d, kud)| (d, change(kud))), sums.len())
        };
        let mut state = Refined {
            of: (0..n).collect(),
            sums: (0..n)
                .map(|u| {
                    let cut: u64 = list(u).iter().map(|&v| weight(u, v)).sum();
                    (own(u).0, own(u).1, cut.cast_signed())
                })
                .collect(),
        };
        let mut met = Met::default();
        for round in &rounds {
            let mut picks = std::collections::BTreeMap::new();
            let mut aside = std::collections::BTreeSet::new();
            for block in round {
                let mut seen = state.clone();
                for &u in block {
                    if !seen.alone(u, own(u).0) {
                        continue;
                    }
                    match pick(&seen, u) {
                        (_, found) if found > 1 << 15 => {
                            aside.insert(u);
                        }
                        (Some(picked), _) => {
                            picks.insert(u, picked);
                            seen.join(u, picked, own(u));
                        }
                        (None, _) => {}
                    }
                }
            }
            for (&u, &picked) in &picks {
                if picks.contains_key(&picked.0) {
                    met.undone += 1;
                } else {
                    state.join(u, picked, own(u));
                }
            }
            for u in aside {
                if !state.alone(u, own(u).0) {
                    met.joined_since += 1;
                } else if let (Some(picked), _) = pick(&state, u) {
                    state.join(u, picked, own(u));
                    met.wide += 1;
                }
            }
        }
        assert_eq!(got, state.of, "{n} nodes, {options:?}");
        met.joins = (0..n).filter(|&v| got[v as usize] != v).count();
        let stayed = |v: u32| got[v as usize] == v && !list(v).is_empty();
        met.alone = (0..n).filter(|&v| stayed(v)).count();
        met
    })
}

/// The options of a refinement on these draws, for modularity or for directed modularity.
fn refined_by(seed: u64, resolution: f64, use_direction: bool) -> Options {
    Options {
        seed,
        resolution,
        use_direction,
        ..Options::default()
    }
}

/// Kills a block that does not count what its own joins added to a refined community (the
/// skews matter only where the gains are close, so many small graphs are asked), and a cut
/// that does not follow the joins, in a block and after the sub-round: a refined community
/// that is not well connected takes no node.
#[test]
fn refinement_follows_its_sequential_reference() {
    for (n, seed, resolution) in [(300, 1, 1.0), (300, 2, 0.5), (2000, 3, 0.2), (2000, 4, 1.0)] {
        for skews in [false, true] {
            let options = refined_by(seed, resolution, skews);
            let met = refinement_against_a_reference(&random_lists(n, seed), &options);
            assert!(
                met.joins > 0 && met.undone > 0 && met.alone > 0,
                "{n}, {seed}, {skews}: {met:?}"
            );
        }
    }
    for seed in 5..120 {
        for (n, resolution, skews) in [(300, 1.0, true), (900, 1.0, true), (2000, 0.7, false)] {
            let options = refined_by(seed, resolution, skews);
            refinement_against_a_reference(&random_lists(n, seed), &options);
        }
    }
}

/// In a clique of 17 nodes at a resolution of 17/16 every node is well connected to the rest, and
/// two of them gain exactly 0 together: `1 - 17/16 * 16 * 16 / 272`. A join of no gain is none.
#[test]
fn refinement_joins_nothing_for_a_gain_of_zero() {
    let pairs = (0..17).flat_map(|u| (u + 1..17).map(move |v| (u, v, 1)));
    let (offsets, targets, _) = weighted_lists(17, &pairs.collect::<Vec<_>>());
    let lists = (offsets, targets);
    for (resolution, joins) in [(17.0 / 16.0, false), (1.0, true)] {
        let met = refinement_against_a_reference(&lists, &refined_by(1, resolution, false));
        assert_eq!(met.joins > 0, joins, "{resolution}: {met:?}");
    }
}

/// Eight hubs, each joined to one node of each of 33,000 triangles and to a leaf: with every
/// node in one community, a hub finds more refined communities than a table holds. A leaf can
/// only join its hub, and the leaves have the last ids. Kills a hub that never joins another,
/// and one that leaves a leaf that joined it in the sub-round.
#[test]
fn refinement_of_rows_too_wide_for_a_table_follows_its_sequential_reference() {
    let (hubs, triangles) = (8, 33_000);
    let corner = |t: u32, i: u32| hubs + 3 * t + i;
    let mut pairs = Vec::new();
    for t in 0..triangles {
        pairs.extend([(0, 1), (0, 2), (1, 2)].map(|(a, b)| (corner(t, a), corner(t, b), 1)));
        pairs.extend((0..hubs).map(|h| (h, corner(t, h % 3), 1)));
    }
    pairs.extend((0..hubs).map(|h| (h, corner(triangles, h), 1)));
    let (offsets, targets, _) = weighted_lists(2 * hubs + 3 * triangles, &pairs);
    let lists = (offsets, targets);
    let cases = [refined_by(3, 1.0, false), refined_by(3, 1.0, true)];
    for options in &cases {
        let met = refinement_against_a_reference(&lists, options);
        assert!(met.wide > 0 && met.joined_since > 0, "{options:?}: {met:?}");
    }
}

/// Deterministic local moving, from singletons or from all nodes in one community when they are
/// `together`, against a sequential reference written from the module documentation: blocks of `2^b` entries cut from the prefix sums of
/// the degrees, a sub-round drawn per block, every active node of a sub-round deciding
/// against the state at its start, its own label when nobody has it, the singleton rule, swap
/// prevention (of two opposite directions between two communities, the one of larger total gain
/// stays), the moves into one community that lose together held back, a node that stays for one
/// of the two still active, the neighbours of a deciding node woken, and sweeps until one
/// gains at most the share `stop` of what the first one gained. Returns the moves made, those
/// cancelled, those held back and those to a community of the node's own.
fn local_moving_against_a_reference(
    (n, seed, resolution, together): (u32, u64, f64, bool),
    stop: f64,
) -> [u64; 4] {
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
        };
        let ranks = Ranks::new(k.of.whole());
        let mut comm: Vec<u32> = (0..n).map(|v| if together { 0 } else { v }).collect();
        let bound = together.then_some(&comm[..]);
        let st = Moving::new(&plan, &memory, &k, &ranks, bound, &ctx).unwrap();
        let g = LevelGraph::new(&plan, Weights::Unit, &k);
        let schedule = Schedule::moving(g, &ranks, &memory, &ctx).unwrap();
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        let moved = local_move(g, &memory, &st, &schedule, &tables, &ctx, stop).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| st.comm.load(v, Relaxed).get())
            .collect();

        let degree = |u: u32| offsets[u as usize + 1] - offsets[u as usize];
        let degrees: Vec<u64> = (0..n).map(degree).collect();
        let round = reference_rounds(&degrees, seed, Purpose::LEIDEN_ROUND, false);
        let round: Vec<Vec<u32>> = round.iter().map(|blocks| blocks.concat()).collect();
        let list =
            |u: u32| &targets[offsets[u as usize] as usize..offsets[u as usize + 1] as usize];
        let mut sigma: Vec<u64> = (0..n).map(|_| 0).collect();
        let mut size: Vec<u32> = (0..n).map(|_| 0).collect();
        for (&c, k) in comm.iter().zip(k.of.iter()) {
            sigma[c as usize] += k;
            size[c as usize] += 1;
        }
        let mut active: Vec<bool> = (0..n).map(|_| true).collect();
        let (mut made, mut cancelled, mut held, mut left, mut sweeps) = (0, 0, 0, 0, 0);
        let mut first = None;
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
                    let own = (u != c && sigma[u as usize] == 0).then_some((u, 0));
                    for (d, kud) in sums.iter().map(|(&d, &kud)| (d, kud)).chain(own) {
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
                let mut joining = std::collections::BTreeMap::<u32, Vec<_>>::new();
                for (c, d, u, g) in moves {
                    let own = sums[&(c, d)];
                    let back = sums.get(&(d, c));
                    if back.is_some_and(|&b| b > own || (b == own && d > c)) {
                        cancelled += 1;
                        active[u as usize] = true;
                        continue;
                    }
                    joining.entry(d).or_default().push((c, d, u, g));
                }
                let mut moves = Vec::new();
                for mut of in joining.into_values() {
                    of.sort_by_key(|&(_, _, u, g)| (std::cmp::Reverse(g), u));
                    // What the first `i` gain, less `2·γ·c·m·m` for each two of them.
                    let worth = |i: usize| {
                        let mass = |j: usize| k.of[of[j].2 as usize] as f64;
                        let pairs = (0..i).flat_map(|a| (0..a).map(move |b| (a, b)));
                        let pairs: f64 = pairs.map(|(a, b)| mass(a) * mass(b)).sum();
                        let gain: u64 = of[..i].iter().map(|m| m.3).sum();
                        let lost = 2.0 * resolution * pairs * ctx.coefficient * ctx.inv_total();
                        gain as f64 - lost * super::GAIN_SCALE
                    };
                    let kept = (1..=of.len()).rev().find(|&i| worth(i) >= 0.0);
                    for m in of.split_off(kept.expect("one alone gains")) {
                        held += 1;
                        active[m.2 as usize] = true;
                    }
                    moves.append(&mut of);
                }
                for (c, d, u, g) in moves {
                    made += 1;
                    left += u64::from(sigma[d as usize] == 0);
                    gain += g;
                    comm[u as usize] = d;
                    sigma[c as usize] -= k.of[u as usize];
                    sigma[d as usize] += k.of[u as usize];
                    size[c as usize] -= 1;
                    size[d as usize] += 1;
                }
            }
            let first = *first.get_or_insert(gain);
            if processed == 0 || gain as f64 <= stop * first as f64 {
                break;
            }
        }
        assert_eq!(
            moved.sweeps, sweeps,
            "{n} nodes, seed {seed}, resolution {resolution}"
        );
        assert_eq!(
            got, comm,
            "{n} nodes, seed {seed}, resolution {resolution}, {together}"
        );
        assert_eq!(moved.moves, made);
        [made, cancelled, held, left]
    })
}

#[test]
fn local_moving_follows_its_sequential_reference() {
    let mut met = [0; 4];
    for case in [
        (2000, 1, 1.0, false),
        (2000, 2, 4.0, false),
        (2000, 2, 4.0, true),
        (20_000, 3, 1.0, false),
    ] {
        for stop in [1.0, 0.5, 0.2, 0.1, 0.03, 0.0] {
            let of = local_moving_against_a_reference(case, stop);
            // From one community, the first sweep only takes nodes out.
            assert!(
                of[0] > 0 && (case.3 || of[1] > 0),
                "{case:?}, {stop}: {of:?}"
            );
            met.iter_mut().zip(of).for_each(|(sum, x)| *sum += x);
        }
    }
    assert!(met.iter().all(|&x| x > 0), "{met:?}");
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
        let (gain, made) = commit(
            LevelGraph::new(&plan, Weights::Unit, &k),
            &st,
            &mut list,
            &ctx,
        );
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

/// Of the nodes that join one community at once, only as many as gain together, the largest gain
/// first: two nodes of degree 2 of the cycle lose 2·2·2/20² = 0.02 between them.
#[test]
fn commit_holds_back_the_moves_that_lose_together() {
    let alone: Vec<u32> = (0..10).collect();
    let units = |gain: f64| Gain::of(gain).0;
    let into_9 = |node: u32, gain: f64| (node, 9, node, units(gain));
    for (gains, joined) in [
        // One alone always goes.
        (&[0.001][..], 1),
        (&[0.001, 0.02], 2),
        (&[0.001, 0.018], 1),
        // Three lose 0.06 and four 0.12: here the third loses what two gain.
        (&[0.009, 0.025, 0.025], 2),
        (&[0.011, 0.025, 0.025], 3),
        (&[0.03, 0.03, 0.031, 0.031], 4),
    ] {
        let moves = gains
            .iter()
            .zip(1..)
            .map(|(&gain, node)| into_9(node, gain));
        // A move elsewhere is not theirs to pay for.
        let moves: Vec<_> = moves.chain([(7, 6, 7, units(0.001))]).collect();
        let (comm, active, (gain, made)) = commit_case(&alone, &moves);
        let mut kept: Vec<_> = moves[..gains.len()].iter().collect();
        kept.sort_by_key(|m| std::cmp::Reverse(m.3));
        kept.truncate(joined);
        let mut want = alone.clone();
        want[7] = 6;
        kept.iter().for_each(|m| want[m.2 as usize] = 9);
        assert_eq!(comm, want, "{gains:?}");
        assert_eq!(made, joined as u64 + 1, "{gains:?}");
        let sum: u64 = kept.iter().map(|m| m.3).sum();
        assert_eq!(gain, sum + units(0.001), "{gains:?}");
        // Those held back look again.
        for m in &moves {
            assert_eq!(
                active[m.2 as usize],
                !(kept.contains(&m) || m.2 == 7),
                "{gains:?}"
            );
        }
    }
}

/// The sub-rounds of the deterministic mode, of local moving or of refinement, as
/// `(sub-round, node)`; and the most bytes that their schedule took.
fn rounds_drawn(
    offsets: &[u64],
    targets: &[u32],
    weights: &[u64],
    seed: u64,
    refining: bool,
) -> (Vec<(usize, u32)>, u64) {
    let csr = Raw::new(offsets, targets).unwrap();
    let free = Memory::unlimited();
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(Arc::clone(&budget));
    let options = Options {
        seed,
        ..Options::default()
    };
    let rounds = EdgeMap::with(&csr, &free, Settings::default(), |plan| {
        let w = Weights::Entries(weights);
        let k = strengths(&plan, &free, w, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
        };
        let ranks = Ranks::new(k.of.whole());
        let g = LevelGraph::new(&plan, w, &k);
        let schedule = if refining {
            Schedule::refining(g, &ranks, &memory, &ctx)
        } else {
            Schedule::moving(g, &ranks, &memory, &ctx)
        };
        // The nodes of `at` of the schedule.
        let (starts, nodes): (Vec<usize>, Vec<Vec<u32>>) = match schedule.unwrap() {
            Schedule::Rounds { ids, starts } => (starts, ids.iter().map(|&v| vec![v]).collect()),
            Schedule::Blocks { blocks, starts } => {
                let alive = |b: &Block| b.nodes().filter(|&v| k.of[v as usize] > 0).collect();
                (starts, blocks.iter().map(alive).collect())
            }
            Schedule::Order { .. } => unreachable!("the deterministic mode"),
        };
        let rounds = starts.windows(2).enumerate();
        let nodes = rounds.flat_map(|(r, of)| {
            nodes[of[0]..of[1]]
                .concat()
                .into_iter()
                .map(move |v| (r, v))
        });
        nodes.collect()
    });
    (rounds, budget.peak())
}

/// 163,000 pairs, then a clique of 1,400 nodes: five entries of six are the clique's, so nearly
/// all of the nodes are in 20 of the 140 blocks, the most that a block can hold.
fn crowded() -> (Vec<u64>, Vec<u32>) {
    let pairs = (0..163_000).map(|i| (2 * i, 2 * i + 1, 1));
    let clique = 326_000..327_400;
    let clique = clique.flat_map(|u| (u + 1..327_400).map(move |v| (u, v, 1)));
    let (offsets, targets, _) = weighted_lists(327_400, &pairs.chain(clique).collect::<Vec<_>>());
    (offsets, targets)
}

/// Seeds that draw one of the four sub-rounds for 17 of the 20 blocks of pairs of
/// [`crowded`], in refinement and in local moving: one seed in ten million does.
const CROWDS_REFINEMENT: u64 = 2_338_417;
const CROWDS_MOVING: u64 = 14_029_869;

/// 300 separate pairs, each 1,000 nodes after the one before: the nodes between have no entry.
fn apart() -> (Vec<u64>, Vec<u32>) {
    let pairs = (0..300).map(|v| (1000 * v, 1000 * v + 1, 1));
    let (offsets, targets, _) = weighted_lists(300_000, &pairs.collect::<Vec<_>>());
    (offsets, targets)
}

/// Two hubs joined to each other and to both nodes of 36,000 pairs. At a resolution near 0 the
/// fast mode moves all into one community and refines each node with the other of its pair: the
/// rows of the hubs, still alone, have more communities than a table takes. After them come
/// `alone` nodes without an entry.
fn hubs_of_pairs(alone: u32) -> (Vec<u64>, Vec<u32>) {
    let pairs = (1..=36_000).map(|p| (2 * p, 2 * p + 1));
    let edges = pairs.flat_map(|(a, b)| [(a, b), (0, a), (1, a), (0, b), (1, b)]);
    let edges = edges.chain([(0, 1)]).map(|(a, b)| (a, b, 1));
    let (offsets, targets, _) = weighted_lists(72_002 + alone, &edges.collect::<Vec<_>>());
    (offsets, targets)
}

/// Kills a sub-round that is not cut, one cut in the middle of a block, one cut for the nodes of
/// all sub-rounds before it, and one cut for the nodes without an entry between its own.
#[test]
fn a_sub_round_that_drew_too_many_nodes_is_cut() {
    let (offsets, targets) = crowded();
    let ones: Vec<u64> = targets.iter().map(|_| 1).collect();
    let most = most_nodes(327_400) as usize;
    let sizes = |seed, refining| -> Vec<usize> {
        let (rounds, _) = rounds_drawn(&offsets, &targets, &ones, seed, refining);
        let rounds = rounds.chunk_by(|a, b| a.0 == b.0);
        rounds.map(<[_]>::len).collect()
    };
    for (crowds, refining) in [(CROWDS_MOVING, false), (CROWDS_REFINEMENT, true)] {
        let (cut, drawn) = (sizes(crowds, refining), sizes(0, refining));
        assert_eq!((cut.len(), drawn.len()), (5, 4), "{cut:?}, {drawn:?}");
        let largest = cut.iter().copied().max().unwrap();
        // The blocks of the refinement are whole.
        let whole = if refining { 1 << 14 } else { 0 };
        assert!((most - whole..=most).contains(&largest), "{cut:?}");
    }
    let (offsets, targets) = apart();
    let ones: Vec<u64> = targets.iter().map(|_| 1).collect();
    for refining in [false, true] {
        let (rounds, _) = rounds_drawn(&offsets, &targets, &ones, 0, refining);
        assert_eq!(rounds.chunk_by(|a, b| a.0 == b.0).count(), 4);
    }
    let lists = crowded();
    let met = refinement_against_a_reference(&lists, &refined_by(CROWDS_REFINEMENT, 1.0, false));
    assert!(met.joins >= 163_000, "{met:?}");
}

/// The schedule of refinement holds what the plan has for its blocks, nearly all of it on a
/// cycle whose entries make the most blocks. Kills a plan without the first nodes, which are
/// there while the blocks are made.
#[test]
fn the_schedule_of_refinement_holds_what_its_plan_says() {
    for (n, tight) in [
        (16_383_u32, true),
        (16_385, false),
        (150_016, false),
        (3, false),
    ] {
        let pairs: Vec<_> = (0..n).map(|v| (v, (v + 1) % n, 1)).collect();
        let (offsets, targets, ones) = weighted_lists(n, &pairs);
        let (_, held) = rounds_drawn(&offsets, &targets, &ones, 1, true);
        let of_the_plan = blocks_bytes(n.into(), targets.len() as u64);
        assert!(held <= of_the_plan, "{n}: {held} of {of_the_plan}");
        assert!(
            !tight || held * 100 >= of_the_plan * 99,
            "{n}: {held} of {of_the_plan}"
        );
    }
}

/// The memory of a level: what it holds besides its quotient graph, and the most since the last
/// step.
#[derive(Default)]
struct Held(Mutex<(u64, u64)>);

impl Held {
    /// The arrays of a quotient graph, or their rows (`aggregate::bytes_for`).
    const QUOTIENT: [&str; 8] = [
        "quotient rows",
        "quotient room",
        "quotient offsets",
        "quotient targets",
        "quotient weights",
        "strengths",
        "positive entries",
        "starting communities",
    ];

    /// The most that the step held which ends here.
    fn step(&self) -> u64 {
        let mut held = self.0.lock().unwrap();
        let (now, most) = *held;
        held.1 = now;
        most
    }
}

impl MemoryAccountant for Held {
    fn try_reserve(
        &self,
        purpose: &'static str,
        _: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        if !Self::QUOTIENT.contains(&purpose) {
            let mut held = self.0.lock().unwrap();
            held.0 += bytes;
            held.1 = held.1.max(held.0);
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, _: MemoryKind, bytes: u64) {
        if !Self::QUOTIENT.contains(&purpose) {
            self.0.lock().unwrap().0 -= bytes;
        }
    }

    fn available(&self) -> u64 {
        u64::MAX
    }
}

/// Each step of a level holds what the plan of a run has for it, and never more: nearly all of it
/// on the graph that asks for the most. For local moving and refinement that is the seed that
/// puts most nodes in one sub-round; for the build of the quotient graph, a row too wide for a
/// table among nodes that nothing merges; for the last level, any graph. Also of nodes without
/// an entry between the others, and of a few nodes that all drew one sub-round.
/// Kills a plan without the nodes of a sub-round or without the blocks, one of an average
/// sub-round, a fast mode that keeps its order while it refines, a build without the places of a
/// wide row, and a last level without the smallest nodes of its parts.
#[test]
fn a_level_holds_what_its_plan_says_on_the_graph_that_asks_for_the_most() {
    let pairs = (0..4).map(|i| (2 * i, 2 * i + 1, 1));
    let (few_offsets, few_targets, _) = weighted_lists(8, &pairs.collect::<Vec<_>>());
    let few = (few_offsets, few_targets);
    // Of a list of one entry, each is a block.
    let round = |seed, b| draw(seed, Purpose::LEIDEN_REFINE_ROUND, [b, 0, 0, 0]) >> 62;
    let all_in_one = (0..).find(|&seed| (1..8).all(|b| round(seed, b) == round(seed, 0)));
    let all_in_one = all_in_one.unwrap();
    let cases = [
        (crowded(), CROWDS_REFINEMENT),
        (crowded(), CROWDS_MOVING),
        (apart(), 1),
        (few, all_in_one),
        (random_lists(300, 1), 1),
        (hubs_of_pairs(0), 1),
        (hubs_of_pairs(1_000_000), 1),
    ];
    for ((offsets, targets), seed) in cases {
        let csr = Raw::new(&offsets, &targets).unwrap();
        let counts = Counts {
            nodes: csr.nodes(),
            entries: csr.entries(),
            max_degree: 0,
            directed: false,
            in_lists: false,
            weighted: false,
            repeats: false,
            workers: 1,
        };
        let (free, n) = (Memory::unlimited(), u64::from(counts.nodes));
        for mode in [Mode::Deterministic, Mode::Fast] {
            let options = Options {
                mode,
                seed,
                resolution: 1e-5,
                ..Options::default()
            };
            let held = Arc::new(Held::default());
            let memory = Memory::from(Arc::clone(&held));
            let of_the_steps = EdgeMap::with(&csr, &free, Settings::default(), |plan| {
                let k = strengths(&plan, &free, Weights::Unit, &options).unwrap();
                let ctx = Ctx {
                    options: &options,
                    total: k.total,
                    coefficient: 1.0 / k.total as f64,
                    weight_scale: None,
                    level: 0,
                    iteration: 0,
                };
                let ranks = Ranks::new(k.of.whole());
                let g = LevelGraph::new(&plan, Weights::Unit, &k);
                let tables = Tables::new(&free, plan.nodes(), csr.entries()).unwrap();
                let schedule = Schedule::moving(g, &ranks, &memory, &ctx).unwrap();
                let mut st = Moving::new(&plan, &memory, &k, &ranks, None, &ctx).unwrap();
                local_move(g, &memory, &st, &schedule, &tables, &ctx, 0.1).unwrap();
                st.end(&memory).unwrap();
                let schedule = match schedule {
                    Schedule::Rounds { .. } => {
                        drop(schedule);
                        Schedule::refining(g, &ranks, &memory, &ctx).unwrap()
                    }
                    order => order,
                };
                let refining = Refining::new(g, &memory, &st).unwrap();
                let refined = refine(g, &memory, &st, refining, schedule, &tables, &ctx).unwrap();
                let refining = held.step();

                let comm = st.into_communities();
                let d = dense(&plan, &memory, |v| refined.load(v, Relaxed).get()).unwrap();
                drop(refined);
                let (w, all) = (Weights::Unit, |_, _| Ok(()));
                drop(quotient_with(&plan, &memory, w, d.parts(), &tables, true, &all).unwrap());
                drop(d);
                let merging = held.step();

                let parts = split(g, &memory, &comm, ctx.unit()).unwrap();
                drop(comm);
                let d = dense(&plan, &memory, |v| parts.load(v, Relaxed).get()).unwrap();
                drop(parts);
                drop(tally(&plan, &memory, w, Some(&k), None, d.map.whole(), d.count).unwrap());
                [refining, merging, held.step()]
            });
            // What the plan has for a row too wide for a table, where there is none. (Of the
            // refinement: in the fast mode what asks for the most has none.)
            let widest = offsets.windows(2).map(|of| of[1] - of[0]).max().unwrap();
            let none = widest <= 1 << 15 && crate::table::wide(n, counts.entries) > 0;
            let wide = match mode {
                Mode::Deterministic if none => 8 * n + pieces(counts.entries),
                _ => 0,
            };
            let most = steps(mode == Mode::Deterministic, &counts).map(|step| step.of(&counts));
            let most = [most[0] - wide, most[1], most[2]];
            let what = format!("{n} nodes, seed {seed}, {mode:?}: {of_the_steps:?} of {most:?}");
            let nearly = |step: usize, of: u64| of_the_steps[step] * 100 >= most[step] * of;
            assert!(
                (0..3).all(|step| of_the_steps[step] <= most[step]),
                "{what}"
            );
            if (seed, mode) == (CROWDS_REFINEMENT, Mode::Deterministic) {
                assert!(nearly(0, 99), "{what}");
            }
            // One node in 30 joins another there, and the arrays per community are shorter.
            assert!(nearly(1, 97) || n < 1_000_000, "{what}");
            assert!(nearly(2, 99) || n < 1_000, "{what}");
        }
    }
}

/// The build of a quotient graph holds what the plan has for it where the pieces of a row are the
/// most: 100 nodes joined to all others are one community, and each other node is alone. Kills
/// a step without the pieces.
#[test]
fn the_build_of_a_quotient_graph_holds_the_pieces_of_its_row() {
    let (n, hubs) = ((1_u32 << 15) + 1, 100);
    let list = |v: u32| if v < hubs { 0..n } else { 0..hubs };
    let targets: Vec<u32> = (0..n).flat_map(list).collect();
    let mut offsets = vec![0];
    offsets.extend((0..n).scan(0, |at, v| {
        *at += u64::from(list(v).end);
        Some(*at)
    }));
    let csr = Raw::new(&offsets, &targets).unwrap();
    let counts = Counts {
        nodes: n,
        entries: csr.entries(),
        max_degree: n,
        directed: false,
        in_lists: false,
        weighted: false,
        repeats: false,
        workers: 1,
    };
    let (free, held) = (Memory::unlimited(), Arc::new(Held::default()));
    let memory = Memory::from(Arc::clone(&held));
    EdgeMap::with(&csr, &free, Settings::default(), |plan| {
        let tables = Tables::new(&free, n, csr.entries()).unwrap();
        // The communities of local moving are there too.
        let _comm = plan.node_cells(&memory).unwrap();
        let d = dense(&plan, &memory, |v| if v.get() < hubs { 0 } else { v.get() }).unwrap();
        let (w, all) = (Weights::Unit, |_, _| Ok(()));
        drop(quotient_with(&plan, &memory, w, d.parts(), &tables, true, &all).unwrap());
    });
    let (held, most) = (held.step(), steps(true, &counts)[1].of(&counts));
    let what = format!("{held} of {most}, {} for pieces", pieces(counts.entries));
    assert!(held <= most, "{what}");
    assert!(held + pieces(counts.entries) > most, "{what}");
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
        let a = rounds_drawn(&base.0, &base.1, &base.2, 0, false).0;
        assert_eq!(
            a,
            rounds_drawn(&padded.0, &padded.1, &padded.2, 0, false).0,
            "{n} nodes"
        );
        let rounds: std::collections::BTreeSet<usize> = a.iter().map(|p| p.0).collect();
        assert!(rounds.len() > 1, "{n} nodes: one sub-round");
    }
}

/// Two triangles joined by a pair of weight 0, in one community, and a path of three nodes, in
/// two: the split follows only entries of positive weight, so it gives the two triangles. The
/// path is one community where a cut of it is worth no more, and stays in two where it is worth
/// more, whatever the triangles are worth.
#[test]
fn the_split_follows_positive_weights_and_joins_what_was_cut_for_nothing() {
    let pairs = [
        (0, 1, 1),
        (0, 2, 1),
        (1, 2, 1),
        (2, 3, 0),
        (3, 4, 1),
        (3, 5, 1),
        (4, 5, 1),
        (6, 7, 1),
        (7, 8, 1),
    ];
    let (offsets, targets, weights) = weighted_lists(9, &pairs);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let w = Weights::Entries(&weights);
        let k = strengths(&plan, &memory, w, &Options::default()).unwrap();
        let g = LevelGraph::new(&plan, w, &k);
        let cut = plan.node_cells(&memory).unwrap();
        plan.vertices((), |(): &mut (), (), _, v, _| {
            let first = [0, 0, 0, 0, 0, 0, 6, 6, 8][v.index()];
            cut.store(v, plan.node(first).unwrap(), Relaxed);
        })
        .unwrap();
        // The cut of the path loses 2 of the weight, and 4² − 3² − 1² = 6 of the squares.
        for (unit, path) in [(0.1, 6), (1.0 / 3.0, 6), (0.34, 8)] {
            let parts = split(g, &memory, &cut, unit).unwrap();
            let got: Vec<u32> = (0..plan.nodes())
                .filter_map(|v| plan.node(v))
                .map(|v| parts.load(v, Relaxed).get())
                .collect();
            assert_eq!(got, [0, 0, 0, 3, 3, 3, 6, 6, path], "a square costs {unit}");
        }
    });
}

/// Node 0 is in the community of node 3, where it gains nothing, and node 1 has its label. So it
/// has no community of its own to go to: with node 1, no neighbour of it, it would lose more.
#[test]
fn a_label_that_others_hold_is_not_a_community_of_ones_own() {
    let (offsets, targets, _) = weighted_lists(4, &[(0, 3, 1), (1, 2, 1)]);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let options = Options {
        resolution: 8.0,
        ..Options::default()
    };
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let w = Weights::Unit;
        let k = strengths(&plan, &memory, w, &options).unwrap();
        let ctx = Ctx {
            options: &options,
            total: k.total,
            coefficient: 1.0 / k.total as f64,
            weight_scale: None,
            level: 0,
            iteration: 0,
        };
        let ranks = Ranks::new(k.of.whole());
        let st = Moving::new(&plan, &memory, &k, &ranks, None, &ctx).unwrap();
        let g = LevelGraph::new(&plan, w, &k);
        for (node, to) in [(0, 3), (1, 0)] {
            let mut one = [Move::new(node, node, to, Gain(1))];
            commit(g, &st, &mut one, &ctx);
        }
        let schedule = Schedule::moving(g, &ranks, &memory, &ctx).unwrap();
        let tables = Tables::new(&memory, plan.nodes(), csr.entries()).unwrap();
        local_move(g, &memory, &st, &schedule, &tables, &ctx, 0.0).unwrap();
        let got: Vec<u32> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .map(|v| st.comm.load(v, Relaxed).get())
            .collect();
        assert_eq!(got, [3, 0, 2, 3]);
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
