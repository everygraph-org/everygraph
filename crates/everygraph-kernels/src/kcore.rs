// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Core numbers, after Liu, Dong, Gu and Sun, "Parallel k-Core Decomposition:
//! Theory and Practice" (SIGMOD 2025). Round `k` peels every node whose induced degree
//! (its neighbours not yet peeled) is at most `k`; such a node has core number `k`.
//!
//! - **Active set.** Nodes wait in [`Buckets`] by induced degree, so a round starts from
//!   the nodes of the smallest degree and no round scans the nodes left (§ 3, § 5).
//! - **Local queues** (vertical granularity control, § 4.2). A task peels its node, then,
//!   in the same subround, the neighbours whose degree that drops to `k`, through a
//!   queue that takes up to 128 nodes. What does not fit waits for the next subround, as
//!   does a node of more than 16 × [`PART_ENTRIES`] entries: there its list is cut into
//!   parts that run in parallel (`EdgeMap::push_set`).
//! - **Sampled hubs** (§ 4.1). A node of high degree does not count its peeled
//!   neighbours one by one, which would make every worker update one counter. Each
//!   peeled neighbour adds to a sample counter with a small probability, drawn by a
//!   counter-based hash of the edge. When the samples say the degree may have fallen
//!   near `k`, the node counts its neighbours exactly and leaves sample mode. Every node
//!   counts exactly before it is peeled. A count that shows the node stayed in sample
//!   mode past its round is a miss, and the kernel starts again without sampling. Liu et
//!   al. bound the probability of a miss for their parameters (§ 4.1.3); here every miss
//!   is detected, so it costs time and never gives a wrong core number.
//!
//! Core numbers are unique, so the result does not depend on the threads, the order in
//! which updates land, or the draws (ADR 0014). Lists are those of the undirected
//! projection: symmetric, one entry per pair.
//!
//! A node's own entry (a kept loop) is not a neighbour (`docs/spec/graph-semantics.md`
//! § 5.2), so a pass over the lists counts the degrees without it. Of lists that are said to
//! hold none, the index gives the degrees and no pass is made. The peel, which reads each
//! list, still looks for one: if it sees one, it starts again and counts.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Memory, NodeArray, par};

use crate::edge_map::{
    Buckets, EdgeMap, Error, Frontier, Node, NodeList, NodeSet, PART_ENTRIES, PerNode, Source, all,
    ix, one_segment, one_segment_mut,
};

mod entry;
pub(crate) use entry::ENTRY;

/// A node without a core number yet.
const UNSET: u32 = u32::MAX;

/// Nodes a task takes into its local queue before it leaves the rest to the next
/// subround (Liu et al. § 4.2: 128; time "relatively stable" from hundreds to thousands).
const QUEUE: usize = 128;

/// Entries of a list that a local queue does not take: 16 parts of [`PART_ENTRIES`].
/// Lower, the subrounds add up to more than the parts save (`docs/FINDINGS.md`,
/// "Constants of the code").
const LONG: usize = 16 * PART_ENTRIES;

/// Nodes per task of the passes outside the drivers.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// The seed of the sampling's draws. Core numbers do not depend on it.
const SEED: u64 = 0;

/// The sampling parameters of Liu et al. § 4.1, with `r = 1/10`: a node leaves sample
/// mode when its degree may have dropped to a tenth.
#[derive(Clone, Copy, Debug)]
struct Sampler {
    /// Samples to take before an exact count: `μ = 4 (c + 2) ln n` with `c = 1`, taken
    /// as `9 log2 n`, which is above `12 ln n`.
    mu: u32,
    /// Smallest degree in sample mode: 20,000, the authors' code (`sample_threshold =
    /// 2000` on `r d`, `KCore/kcore.h` of github.com/ucrparlay/Parallel-KCore). Below it
    /// the exact counts cost more than the contention they save.
    min_degree: u32,
}

impl Sampler {
    fn for_nodes(n: u32) -> Self {
        let mu = 9 * (32 - n.leading_zeros()).max(1);
        Self {
            mu,
            min_degree: 20_000,
        }
    }

    /// The sample rate for degree `d`, times 2^32, if a node of degree `d` samples in
    /// round `k`: when `r d > k` and `d` is large enough.
    fn rate(self, d: u32, k: u32) -> Option<u32> {
        let rate = (u64::from(self.mu) << 32) * 10 / (9 * u64::from(d.max(1)));
        (d >= self.min_degree && u64::from(d) > 10 * u64::from(k))
            .then(|| u32::try_from(rate).unwrap_or(u32::MAX))
    }

    /// Whether a node that entered sample mode at degree `d` with `rate` and has taken
    /// `samples` since may stay in sample mode through round `k` (Liu et al.'s
    /// `Validate`): `r d > k`, and fewer samples than a quarter of those expected if
    /// `d − k` neighbours were peeled.
    fn safe(d: u32, rate: u32, samples: u32, k: u32) -> bool {
        u64::from(d) > 10 * u64::from(k)
            && (u128::from(samples) << 34) < u128::from(d - k) * u128::from(rate)
    }
}

/// Core numbers of the undirected graph whose lists `plan` reads: `core[v]` is the
/// largest `k` such that `v` is in the largest induced subgraph whose nodes all have at
/// least `k` neighbours in it. `loopless` says that no node is in its own list, which
/// spares a pass over the lists; if it is not so, the peel is lost and made again.
///
/// The state has a size that the node count sets, made before the peel: degrees and core
/// numbers (4 bytes a node each) and 36 node sets: the [`Buckets`]', the frontier's two
/// and the hubs to count again. A graph with hubs to sample adds 8 bytes a node and four
/// lists with room for the hubs.
///
/// # Errors
///
/// From the plan's source, or the state does not fit in the budget.
pub fn kcore<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    loopless: bool,
    memory: &Memory,
) -> Result<NodeArray<u32>, Error> {
    let start = Start {
        sampler: Some(Sampler::for_nodes(plan.nodes())),
        loopless,
    };
    decompose(plan, memory, start)
}

/// How a peel starts.
#[derive(Clone, Copy, Debug)]
struct Start {
    /// Without a sampler every degree is exact.
    sampler: Option<Sampler>,
    /// Whether the degrees are the lengths of the lists.
    loopless: bool,
}

/// The core numbers by a peel that starts as `start` says, and again when it was wrong:
/// without the sampler if it missed a round, with counted degrees if a node is in its own
/// list. So at most three peels.
fn decompose<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    mut start: Start,
) -> Result<NodeArray<u32>, Error> {
    loop {
        match peel(plan, memory, start)? {
            ControlFlow::Break(core) => return Ok(core),
            ControlFlow::Continue(again) => start = again,
        }
    }
}

/// Set in the degree word of a node in sample mode; the other bits hold its degree when
/// it entered. A peel then reads one word per entry, sampled or not.
const SAMPLED: u32 = 1 << 31;

/// The sampling's per-node state: rate times 2^32, and samples taken.
#[derive(Clone, Copy)]
struct Samples<'a, 'g> {
    sampler: Sampler,
    rate: PerNode<'a, 'g, AtomicU32>,
    taken: PerNode<'a, 'g, AtomicU32>,
}

/// The state of one peel.
struct Peel<'p, 'a, 'g, S: Source> {
    plan: &'p EdgeMap<'p, 'g, S>,
    start: Start,
    /// Induced degree, or [`SAMPLED`] and the degree at entry.
    degree: PerNode<'a, 'g, AtomicU32>,
    core: PerNode<'a, 'g, AtomicU32>,
    samples: Option<Samples<'a, 'g>>,
    /// Nodes in sample mode that took their last sample.
    recount: NodeSet<'g>,
    /// An exact count found that the sampling missed a round.
    missed: AtomicBool,
    /// A node peeled is in its own list, and its degree counted it.
    looped: AtomicBool,
}

impl<'g, S: Source> Peel<'_, '_, 'g, S> {
    /// How to start again, if the start was wrong.
    fn again(&self) -> Option<Start> {
        let (missed, looped) = (self.missed.load(Relaxed), self.looped.load(Relaxed));
        (missed || looped).then_some(Start {
            sampler: self.start.sampler.filter(|_| !missed),
            loopless: self.start.loopless && !looped,
        })
    }

    /// The key of `v` in the buckets: its degree, while it is neither peeled nor sampled.
    fn key(&self, v: Node<'g>) -> Option<u32> {
        let d = self.degree[v].load(Relaxed);
        (self.core[v].load(Relaxed) == UNSET && d & SAMPLED == 0).then_some(d)
    }

    /// Splits the nodes of `sampled` still in sample mode into those that may not stay in
    /// it through round `k` (`late`) and the others (`safe`).
    fn at_risk(
        &self,
        sampled: &NodeList<'g>,
        k: u32,
        late: &mut NodeList<'g>,
        safe: &mut NodeList<'g>,
    ) -> Result<(), Error> {
        late.clear();
        safe.clear();
        if let Some(s) = self.samples {
            for &v in sampled.as_slice()? {
                let d = self.degree[v].load(Relaxed);
                if d & SAMPLED != 0 {
                    let (rate, taken) = (s.rate[v].load(Relaxed), s.taken[v].load(Relaxed));
                    if Sampler::safe(d & !SAMPLED, rate, taken, k) {
                        safe.push(v)?;
                    } else {
                        late.push(v)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Counts the neighbours of each node of `nodes` (all in sample mode) exactly, and
    /// takes it out of sample mode. During round `k` (`peeling`) a node whose degree is
    /// at most `k` goes to the next subround, `next`. Otherwise it samples again if its
    /// degree allows it in round `k`, or goes to the buckets. It is a miss if the node
    /// should have been peeled already: it has fewer than `floor` neighbours not peeled
    /// before round `floor`, or, between rounds, its degree is below the buckets'
    /// smallest key, a round that has been passed.
    fn exact(
        &self,
        buckets: &Buckets<'g>,
        nodes: &[Node<'g>],
        next: &NodeSet<'g>,
        floor: u32,
        k: u32,
        peeling: bool,
    ) -> Result<(), Error> {
        let Some(s) = self.samples.filter(|_| !nodes.is_empty()) else {
            return Ok(());
        };
        let passed = buckets.base();
        self.plan.frontier(nodes, |(): &mut (), row, _| {
            let v = row.node;
            // Hub lists: a few nodes of millions of entries are split between workers.
            let counts = par::map_ranges(row.list.len(), GRAIN, |r| {
                let (mut alive, mut kept) = (0_u32, 0_u32);
                for &u in row.list[r].iter().filter(|&&u| u != v) {
                    let c = self.core[u].load(Relaxed);
                    alive += u32::from(c == UNSET);
                    kept += u32::from(c == UNSET || c >= floor);
                }
                (alive, kept)
            });
            let (alive, kept) = counts
                .into_iter()
                .fold((0, 0), |s, c| (s.0 + c.0, s.1 + c.1));
            if kept < floor || (!peeling && alive < passed) {
                self.missed.store(true, Relaxed);
                return;
            }
            s.taken[v].store(0, Relaxed);
            if peeling && alive <= k {
                self.degree[v].store(alive, Relaxed);
                next.insert(v);
            } else if let Some(rate) = s.sampler.rate(alive, k) {
                s.rate[v].store(rate, Relaxed);
                self.degree[v].store(SAMPLED | alive, Relaxed);
            } else {
                self.degree[v].store(alive, Relaxed);
                buckets.insert(v, alive);
            }
        })
    }

    /// Peels the nodes of `frontier` in round `k`, each task with its local queue, and
    /// empties it; what the queues do not take goes to the next subround, `next`.
    fn subround(
        &self,
        buckets: &Buckets<'g>,
        frontier: &mut NodeSet<'g>,
        next: &NodeSet<'g>,
        k: u32,
    ) -> Result<(), Error> {
        let peel_one = |v: Node<'g>, list: &[Node<'g>], queue: &mut Vec<Node<'g>>| {
            self.core[v].store(k, Relaxed);
            for &u in list {
                let d = &self.degree[u];
                let now = d.load(Relaxed);
                if now <= k {
                    // The degree of `v`, which is peeled, is not above `k`.
                    if u == v && self.start.loopless {
                        self.looped.store(true, Relaxed);
                    }
                    continue;
                }
                if now & SAMPLED != 0 {
                    if let Some(s) = self.samples {
                        let coin = draw(SEED, Purpose::CORE_SAMPLE, [u.get(), v.get(), 0, 0]) >> 32;
                        let hit = coin < u64::from(s.rate[u].load(Relaxed));
                        if hit && s.taken[u].fetch_add(1, Relaxed) + 1 == s.sampler.mu {
                            self.recount.insert(u);
                        }
                    }
                    continue;
                }
                let old = d.fetch_sub(1, Relaxed);
                if old == k + 1 {
                    if queue.len() < QUEUE && ix(self.plan.degree(u).into()) <= LONG {
                        queue.push(u);
                    } else {
                        next.insert(u);
                    }
                } else if old > k + 1 {
                    buckets.decreased(u, old, old - 1);
                }
            }
        };
        // `fetch_sub` commutes, so a hub's list may be cut into parts.
        let most = frontier.small_len().unwrap_or(self.plan.nodes().into());
        self.plan
            .push_set(frontier, most, Vec::new, |(): &mut (), row, w| {
                // A FIFO that takes at most `QUEUE` nodes in all, so that one task's
                // work stays bounded (Liu et al.'s `rear < local_queue_size`).
                w.scratch.clear();
                peel_one(row.node, row.list, w.scratch);
                let mut at = 0;
                while let Some(&u) = w.scratch.get(at) {
                    at += 1;
                    match w.lists.get(u) {
                        Ok(r) => peel_one(u, r.list, w.scratch),
                        Err(e) => return ControlFlow::Break(e),
                    }
                }
                ControlFlow::Continue(())
            })
    }
}

/// One peel: the core numbers, or how to start again.
fn peel<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    start: Start,
) -> Result<ControlFlow<NodeArray<u32>, Start>, Error> {
    let n = ix(plan.nodes().into());
    let atomics = |purpose, value: u32| -> Result<NodeArray<AtomicU32>, Error> {
        Ok(NodeArray::try_from_fn(memory, purpose, n, |_| {
            AtomicU32::new(value)
        })?)
    };
    let mut degree = atomics("k-core degrees", 0)?;
    let out = one_segment_mut(&mut degree)?;
    if start.loopless {
        plan.vertices(out, |(): &mut (), out, i, _, degree| {
            *out[i].get_mut() = degree;
        })?;
    } else {
        plan.scan(out, all, |(): &mut (), out, i, row, _| {
            let own = row.list.iter().filter(|&&u| u == row.node).count();
            *out[i].get_mut() = u32::try_from(row.list.len() - own).expect("a degree below 2^32");
        })?;
    }
    let degrees = one_segment(&degree)?;
    let max = par::map_ranges(n, GRAIN, |r| {
        degrees[r].iter().map(|d| d.load(Relaxed)).max()
    })
    .into_iter()
    .flatten()
    .max()
    .unwrap_or(0);
    let sampler = start
        .sampler
        .filter(|s| max >= s.min_degree && max < SAMPLED);
    let sampling = match sampler {
        Some(_) => Some((
            atomics("k-core sample rates", 0)?,
            atomics("k-core samples", 0)?,
        )),
        None => None,
    };
    let mut core = NodeArray::try_from_fn(memory, "core numbers", n, |_| UNSET)?;
    let samples = match (sampler, &sampling) {
        (Some(sampler), Some((rate, taken))) => Some(Samples {
            sampler,
            rate: plan.per_node(one_segment(rate)?)?,
            taken: plan.per_node(one_segment(taken)?)?,
        }),
        _ => None,
    };
    let mut p = Peel {
        plan,
        start,
        degree: plan.per_node(degrees)?,
        core: plan.per_node(AtomicU32::from_mut_slice(one_segment_mut(&mut core)?))?,
        samples,
        recount: plan.node_set(memory)?,
        missed: AtomicBool::new(false),
        looped: AtomicBool::new(false),
    };

    let mut buckets = Buckets::new(plan, memory)?;
    let hubs = plan.vertices((), |hubs: &mut u64, (), _, v, _| {
        let d = p.degree[v].load(Relaxed);
        if let Some(s) = p.samples {
            if let Some(rate) = s.sampler.rate(d, 0) {
                s.rate[v].store(rate, Relaxed);
                p.degree[v].store(SAMPLED | d, Relaxed);
                p.recount.insert(v);
                *hubs += 1;
                return;
            }
        }
        buckets.insert(v, d);
    })?;
    // Only these nodes are ever in sample mode, so each list of them has room for all.
    let room = u32::try_from(hubs).expect("at most the nodes");
    let list = || NodeList::with_room(memory, "k-core nodes in sample mode", room);
    let [mut sampled, mut counted, mut late, mut safe] = [list()?, list()?, list()?, list()?];
    p.recount.drain_into(&mut sampled)?;

    let mut frontier = Frontier::new(plan, memory)?;
    // The smallest round not finished: every node not peeled has at least `floor`
    // neighbours not peeled before round `floor`.
    let mut floor = 0_u32;
    loop {
        // The round: the smallest key, once no node in sample mode may be below it.
        let k = loop {
            let k = buckets.peek(|v| p.key(v))?;
            p.at_risk(&sampled, k.unwrap_or(UNSET), &mut late, &mut safe)?;
            if late.is_empty() {
                break k;
            }
            let (nodes, next) = (late.as_slice()?, frontier.next());
            p.exact(&buckets, nodes, next, floor, k.unwrap_or(UNSET), false)?;
            std::mem::swap(&mut sampled, &mut safe);
            sampled.extend_from_slice(late.as_slice()?)?;
            if let Some(again) = p.again() {
                return Ok(ControlFlow::Continue(again));
            }
        };
        let Some(k) = k else {
            break;
        };
        buckets.pop(|v| p.key(v), &mut frontier)?;
        loop {
            frontier.rounds(|now, next| {
                p.subround(&buckets, now, next, k)?;
                p.recount.drain_into(&mut counted)?;
                p.exact(&buckets, counted.as_slice()?, next, k, k, true)?;
                // A missed node stays in sample mode, so the round would not end.
                Ok(match p.again() {
                    Some(_) => ControlFlow::Break(()),
                    None => ControlFlow::Continue(()),
                })
            })?;
            if let Some(again) = p.again() {
                return Ok(ControlFlow::Continue(again));
            }
            // Nodes in sample mode whose degree may have fallen to `k` in this round.
            p.at_risk(&sampled, k, &mut late, &mut safe)?;
            if late.is_empty() {
                break;
            }
            p.exact(&buckets, late.as_slice()?, frontier.next(), k, k, true)?;
            if let Some(again) = p.again() {
                return Ok(ControlFlow::Continue(again));
            }
            std::mem::swap(&mut sampled, &mut safe);
            sampled.extend_from_slice(late.as_slice()?)?;
            frontier.advance();
        }
        floor = k + 1;
    }
    drop(p);
    Ok(ControlFlow::Break(core))
}

#[cfg(test)]
mod tests;
