// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Single-source shortest paths over a per-entry cost column: Δ*-stepping (Dong,
//! Gu, Sun and Zhang, SPAA'21) with bucket fusion (Zhang et al., `GraphIt`, CGO'20).
//!
//! The cost of an entry is the pair's smallest event cost (`docs/spec/graph-semantics.md`
//! § 4.2, indexed by entry offset as ADR 0028). The distance of a node is the smallest,
//! over the paths from the source, of the path's costs added from the source in `f64`.
//! `fl(d + c)` never decreases as `d` grows, so this is the one fixpoint of
//! `d(v) = min_u fl(d(u) + c(u, v))` that any label-correcting order reaches: the bits
//! do not depend on the threads, the source or the schedule. Only the speed does, and
//! `Δ` only sets the speed. A kept loop never shortens a path.
//!
//! # The algorithm
//!
//! A node whose distance dropped waits in [`Buckets`], keyed by its bucket `⌊d / Δ⌋`.
//! A step pops the nodes of the smallest key `k` and relaxes their lists in parallel, in
//! rounds of a [`Frontier`]: a node lowered into bucket `k` joins the next round, any
//! other waits in the buckets. The step ends when a round finds no node of bucket `k`.
//! Distances of `2^32 Δ` and above share the last bucket, which is then relaxed in
//! rounds until nothing changes: slower, with the same result.
//!
//! Bucket fusion joins these rounds, which are many on a graph of high diameter (`GraphIt`
//! reports up to 3.4× on road graphs): a worker that lowers a node into bucket `k` keeps it
//! in a queue of its own and relaxes it in the same round. A node relaxed so may have a
//! distance that a node still to come in the round lowers, and is then relaxed again. Two
//! rules bound this. A worker takes at most `FUSE` nodes out of turn in a round: many
//! beside a small round, few beside one of most of the graph. And in a round of more than
//! `SMALL` nodes it relaxes its queue only when `BATCH` nodes wait there; what still
//! waits at the end is of the next round. A node that was lowered again since it was queued
//! is skipped: whoever lowered it has it to relax. A node of more than [`PART_ENTRIES`]
//! entries always waits for the next round: there the driver cuts its list into parts that
//! run in parallel, where the queue would read it whole into one worker's buffer, which no
//! budget bounds. A worker that finds no queue left relaxes without one: it changes the
//! number of rounds, never the distances.
//!
//! # Choosing Δ
//!
//! [`delta`] takes the median `M` of 1,024 costs at fixed entry positions and the mean
//! degree `d = m / n`: `Δ = M / d` when `d > 8`, else `16·M / d`. This is `AdaMW`'s rule
//! (D'Antonio et al., FCPC'25, § 4.1) with its thread count `T` replaced by 16, the
//! thread count of our reference machine, so that `Δ` depends on the data only.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use everygraph_core::{Memory, NodeArray, SegVec, usize_of};

use crate::edge_map::{
    Buckets, EdgeMap, Error, Frontier, Node, NodeSet, PART_ENTRIES, PerNode, Row, Source,
    one_segment,
};
use crate::weights::Weights;

/// The most nodes that a worker relaxes out of turn in a round (bucket fusion). It bounds
/// the relaxations that a round may repeat: without it, a round that holds most of the
/// graph follows its first nodes far ahead, over distances that its other nodes then lower,
/// and on a graph with a few wide buckets twice the entries are relaxed (FINDINGS § K).
/// The queue is first in, first out: a stack would make the order depth-first, whose
/// repeated relaxations grow exponentially in the worst case.
const FUSE: usize = 1024;

/// The queues of a search, made before it for all its workers: were each made by the worker
/// that first needs it, the schedule would decide whether a small budget holds them. Workers
/// beyond this number relax without one.
const QUEUES: usize = 64;

/// The nodes that each queue has room for on a graph of `n` nodes: [`FUSE`], or fewer on a
/// small graph, so that the queues hold at most 4 bytes a node of the graph.
fn queue_room(n: u32) -> usize {
    FUSE.min(usize_of(n) / (QUEUES * size_of::<(Node<'_>, u64)>() / 4))
}

/// The queues of a search on `n` nodes, each reserved full.
fn queues<'g>(n: u32, memory: &Memory) -> Result<Vec<Queued<'g>>, Error> {
    let queue = |_| -> Result<Queued<'g>, Error> {
        let mut queue = SegVec::new(memory, "sssp queues");
        queue.try_reserve(queue_room(n))?;
        Ok(queue)
    };
    (0..QUEUES).map(queue).collect()
}

/// The bytes that the queues of a search on `n` nodes hold.
#[must_use]
pub fn queues_bytes(n: u32) -> u64 {
    (QUEUES * queue_room(n) * size_of::<(Node<'_>, u64)>()) as u64
}

/// Nodes of a round up to which a worker relaxes a node as soon as it has queued it: so few
/// nodes hardly lower each other's (FINDINGS § K).
const SMALL: u64 = 1024;

/// Nodes in a worker's queue from which it relaxes them in a round of more than [`SMALL`]
/// nodes. More leaves more nodes to the next round, less relaxes more nodes twice
/// (FINDINGS § K).
const BATCH: usize = 64;

/// Costs sampled by [`delta`].
const SAMPLES: u64 = 1024;

/// The parameters of [`sssp`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Sssp {
    /// The bucket width; `None`: [`delta`] of the graph. A width that is not positive
    /// and finite is taken as `None`.
    pub delta: Option<f64>,
}

/// The result of [`sssp`].
#[derive(Debug)]
pub struct Distances {
    /// The bits of each node's distance as an `f64`: `f64::INFINITY` where the node is
    /// not reached. [`Distances::get`] reads one.
    pub bits: NodeArray<AtomicU64>,
    /// The bucket width used.
    pub delta: f64,
    /// The rounds run: parallel passes over the nodes to relax. Their number depends on the
    /// schedule, the distances do not.
    pub rounds: u64,
}

impl Distances {
    /// The distance of node `v`, if it is reached.
    ///
    /// # Panics
    ///
    /// If `v` is not a node.
    #[must_use]
    pub fn get(&self, v: u32) -> Option<f64> {
        let d = f64::from_bits(self.bits[usize_of(v)].load(Relaxed));
        d.is_finite().then_some(d)
    }
}

/// The bucket width chosen from the data alone (module documentation).
///
/// # Panics
///
/// If `costs` is shorter than the entries of `plan`'s source.
#[must_use]
pub fn delta<S: Source>(plan: &EdgeMap<'_, '_, S>, costs: &[f64]) -> f64 {
    let m = plan.source().entries();
    let k = m.min(SAMPLES);
    let at = |i: u64| usize::try_from(u128::from(i) * u128::from(m) / u128::from(k));
    let mut sample: Vec<f64> = (0..k)
        .map(|i| costs[at(i).expect("an entry index")])
        .collect();
    sample.sort_unstable_by(f64::total_cmp);
    let median = match sample.get(sample.len() / 2) {
        Some(&x) if x > 0.0 => x,
        _ => sample.last().copied().unwrap_or(0.0),
    };
    if !(median > 0.0 && median.is_finite()) {
        return 1.0;
    }
    #[expect(clippy::cast_precision_loss, reason = "a mean degree")]
    let degree = m as f64 / f64::from(plan.nodes().max(1));
    let width = if degree > 8.0 {
        median / degree
    } else {
        16.0 * median / degree
    };
    if width > 0.0 && width.is_finite() {
        width
    } else {
        median
    }
}

/// Distances from `source` along the lists of `out`, with one cost per entry of its
/// source (module documentation). It reads the costs of the entries it relaxes, and those
/// that [`delta`] samples.
///
/// # Errors
///
/// From the plan's source, or the state does not fit in the budget: 8 bytes per node,
/// the frontier's two node sets, the [`Buckets`]' 33 and the queues ([`queues_bytes`]), all
/// made before the search. A node set keeps the list of its tasks once a pass cuts it, and
/// any of the 35 may (`edge_map::set_tasks_bytes::<()>(n, 35)`, which also counts the values
/// of a round's tasks); a round's list of long lists is reserved as it runs
/// (`Counts::long_lists`);
/// [`Error::Invalid`] if `costs` are not one per entry; [`Error::Argument`] if `source` is
/// not a node.
pub fn sssp<'g, S: Source>(
    out: &EdgeMap<'_, 'g, S>,
    costs: Weights<'_>,
    source: u32,
    p: &Sssp,
    memory: &Memory,
) -> Result<Distances, Error> {
    let costs = costs.of_entries(out.source().entries())?;
    let source = out
        .node(source)
        .ok_or(Error::Argument("sssp source: not a node"))?;
    let width = match p.delta {
        Some(w) if w > 0.0 && w.is_finite() => w,
        _ => delta(out, costs),
    };
    let n = out.nodes();
    let infinity = f64::INFINITY.to_bits();
    let bits = NodeArray::try_from_fn(memory, "sssp distances", usize_of(n), |_| {
        AtomicU64::new(infinity)
    })?;
    let dist = out.per_node(one_segment(&bits)?)?;
    dist[source].store(0.0_f64.to_bits(), Relaxed);
    let mut buckets = Buckets::new(out, memory)?;
    let mut frontier = Frontier::new(out, memory)?;
    buckets.insert(source, 0);
    let per_width = 1.0 / width;
    // The last bucket done: its nodes, and those of the buckets below, have their
    // distance and were relaxed with it. A copy of them in the buckets is out of date.
    let mut done = None;
    let mut rounds = 0;
    let key = |v: Node<'g>, done: Option<u32>| {
        let k = bucket(dist[v].load(Relaxed), per_width);
        done.is_none_or(|d| k > d).then_some(k)
    };
    let mut queues = queues(n, memory)?;
    while let Some(k) = buckets.pop(|v| key(v, done), &mut frontier)? {
        frontier.rounds(|now, next| {
            rounds += 1;
            let most = now.small_len().unwrap_or(n.into());
            let batch = if most <= SMALL { 1 } else { BATCH };
            let step = Step {
                plan: out,
                dist,
                costs,
                per_width,
                k,
                buckets: &buckets,
            };
            let free = Mutex::new(queues.iter_mut());
            // `fetch_min` commutes, so a hub's list may be cut into parts.
            out.push_set(
                now,
                most,
                || {
                    let mut free = free.lock().unwrap_or_else(PoisonError::into_inner);
                    Queue::new(free.next(), next)
                },
                |(): &mut (), row, w| {
                    step.relax(row, w.scratch);
                    if w.scratch.waiting() < batch {
                        return ControlFlow::Continue(());
                    }
                    while let Some((v, bits)) = w.scratch.pop() {
                        // Lowered again since: whoever did it has it to relax.
                        if dist[v].load(Relaxed) < bits {
                            continue;
                        }
                        match w.lists.get(v) {
                            Ok(row) => step.relax(row, w.scratch),
                            Err(e) => return ControlFlow::Break(e),
                        }
                    }
                    ControlFlow::Continue(())
                },
            )?;
            Ok(ControlFlow::Continue(()))
        })?;
        done = Some(k);
    }
    Ok(Distances {
        bits,
        delta: width,
        rounds,
    })
}

/// The bucket of a distance, given by its bits, for buckets of width `1 / per_width`:
/// the largest for `2^32` widths and above. It never goes up as the distance goes down,
/// which is all the buckets need: a product, rounded, is cheaper than a quotient.
#[inline]
fn bucket(bits: u64, per_width: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a non-negative product, floored and saturated by the cast"
    )]
    let k = (f64::from_bits(bits) * per_width) as u32;
    k
}

/// The nodes of a queue, with the bits of the distance that each was lowered to.
type Queued<'g> = SegVec<(Node<'g>, u64)>;

/// A worker's queue of bucket fusion, for one round, in which it takes no more nodes than
/// it has room for. Those that still wait when it is dropped, at the end of the round, go to
/// the next one.
struct Queue<'a, 'g> {
    /// All it took, empty before and after the round; `None` for a worker without a queue.
    nodes: Option<&'a mut Queued<'g>>,
    /// How many of them were relaxed or skipped.
    done: usize,
    /// The nodes of the next round.
    next: &'a NodeSet<'g>,
}

impl<'a, 'g> Queue<'a, 'g> {
    fn new(nodes: Option<&'a mut Queued<'g>>, next: &'a NodeSet<'g>) -> Self {
        Self {
            nodes,
            done: 0,
            next,
        }
    }

    /// Adds `v`, lowered to the distance of these `bits`; it goes to the next round if there
    /// is no room.
    fn push(&mut self, v: Node<'g>, bits: u64) {
        let nodes = self.nodes.as_mut().filter(|q| q.len() < q.capacity());
        if !nodes.is_some_and(|q| q.try_push((v, bits)).is_ok()) {
            self.next.insert(v);
        }
    }

    /// The nodes that wait.
    fn waiting(&self) -> usize {
        self.nodes.as_ref().map_or(0, |q| q.len()) - self.done
    }

    /// The first node that waits, which waits no more.
    fn pop(&mut self) -> Option<(Node<'g>, u64)> {
        let first = *self.nodes.as_ref()?.get(self.done)?;
        self.done += 1;
        Some(first)
    }
}

impl Drop for Queue<'_, '_> {
    fn drop(&mut self) {
        while let Some((v, _)) = self.pop() {
            self.next.insert(v);
        }
        if let Some(nodes) = &mut self.nodes {
            nodes.clear();
        }
    }
}

/// What a relaxation reads and writes in one round of [`sssp`].
struct Step<'a, 'p, 'g, S: Source> {
    plan: &'a EdgeMap<'p, 'g, S>,
    dist: PerNode<'a, 'g, AtomicU64>,
    costs: &'a [f64],
    per_width: f64,
    /// The bucket of the step.
    k: u32,
    buckets: &'a Buckets<'g>,
}

impl<'g, S: Source> Step<'_, '_, 'g, S> {
    /// Lowers the distances of the list of `row`'s node through it. A node lowered into
    /// bucket `k` goes on `queue` while it has room and its list is not cut into parts
    /// (bucket fusion), else into the next round; any other node goes to its bucket, where
    /// one that had a distance already is.
    ///
    /// Inlined into the body: a call takes the row through a copy, which the body makes
    /// with 16-byte loads of a row that the driver wrote with 8-byte stores. The core
    /// cannot forward such a load, so each row waits until the rows before it retire,
    /// and their misses no longer overlap: on web-google at one thread, 2.4× the
    /// store-to-load conflicts and 1.3× the time (FINDINGS § F2-22).
    #[inline(always)]
    fn relax(&self, row: Row<'_, 'g>, queue: &mut Queue<'_, 'g>) {
        let d = f64::from_bits(self.dist[row.node].load(Relaxed));
        for (&v, &c) in row.list.iter().zip(&self.costs[row.entries()]) {
            let new = (d + c).to_bits();
            let to = &self.dist[v];
            if new >= to.load(Relaxed) {
                continue;
            }
            let old = to.fetch_min(new, Relaxed);
            if new >= old {
                continue;
            }
            let k = bucket(new, self.per_width);
            if k == self.k {
                if self.plan.degree(v) as usize <= PART_ENTRIES {
                    queue.push(v, new);
                } else {
                    queue.next.insert(v);
                }
            } else if f64::from_bits(old).is_finite() {
                self.buckets.decreased(v, bucket(old, self.per_width), k);
            } else {
                self.buckets.insert(v, k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use everygraph_core::{Budget, par};

    use super::*;
    use crate::edge_map::{Raw, Settings};

    /// The queues are in the ledger, or refused, before a search begins, and take at most 4
    /// bytes a node. A queue takes the nodes that it has room for, and gives them out in their
    /// order; the others, and those that wait at the end, go to the next round.
    #[test]
    fn the_queues_are_reserved_and_leave_nodes_to_the_next_round() {
        for (n, bytes) in [
            (255, 0),
            (1000, 3 << 10),
            (1 << 18, 1 << 20),
            (1 << 30, 1 << 20),
        ] {
            assert_eq!(queues_bytes(n), bytes, "{n} nodes");
        }
        let csr = Raw::new(&[0, 0, 0, 0, 0], &[]).unwrap();
        EdgeMap::with(&csr, &Memory::unlimited(), Settings::default(), |plan| {
            let bytes = queues_bytes(512);
            let short = Memory::from(Arc::new(Budget::new(bytes - 1)));
            let e = queues(512, &short).unwrap_err();
            assert!(matches!(e, Error::Memory(_)), "{e}");
            let budget = Arc::new(Budget::unlimited());
            let mut made = queues(512, &Memory::from(Arc::clone(&budget))).unwrap();
            assert_eq!((made.len(), made[0].capacity()), (QUEUES, 2));
            assert!(budget.used() >= bytes);
            let next = plan.node_set(&Memory::unlimited()).unwrap();
            let [a, b, c, d] = [0, 1, 2, 3].map(|v| plan.node(v).unwrap());
            let mut queue = Queue::new(made.first_mut(), &next);
            for v in [a, b, c] {
                queue.push(v, 7);
            }
            assert_eq!((queue.pop(), queue.waiting()), (Some((a, 7)), 1));
            drop(queue);
            assert_eq!(made[0].len(), 0);
            Queue::new(None, &next).push(d, 7);
            assert_eq!(
                [a, b, c, d].map(|v| next.contains(v)),
                [false, true, true, true]
            );
            assert_eq!(budget.used(), budget.peak());
        });
    }

    /// 3,000 chains of 200 nodes from one node, in one bucket, take a round per step without
    /// the queues, each of more than [`SMALL`] nodes. With them, a round takes nodes of the
    /// chains besides its own, as many as a queue has room for at the least.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn rounds_of_many_nodes_are_joined() {
        const CHAINS: u32 = 3000;
        const LENGTH: u32 = 200;
        let n = 1 + CHAINS * LENGTH;
        // Node 0, then the first node of each chain, then the second of each, and so on.
        let mut targets: Vec<u32> = (1..=CHAINS).collect();
        let mut offsets = vec![0, u64::from(CHAINS)];
        for v in 1..n {
            targets.extend((v + CHAINS < n).then_some(v + CHAINS));
            offsets.push(targets.len() as u64);
        }
        let csr = Raw::new(&offsets, &targets).unwrap();
        let costs: Vec<f64> = targets.iter().map(|_| 1.0).collect();
        let costs = Weights::check(&costs).unwrap();
        let memory = Memory::unlimited();
        for threads in [1, 4] {
            par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
                EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                    let p = Sssp { delta: Some(1e6) };
                    let d = sssp(&plan, costs, 0, &p, &memory).unwrap();
                    assert_eq!(d.get(n - 1), Some(f64::from(LENGTH)));
                    let wrong =
                        (1..n).filter(|v| d.get(*v) != Some(f64::from((v - 1) / CHAINS + 1)));
                    assert_eq!(wrong.count(), 0);
                    assert!(d.rounds < 180, "{} rounds, {threads} threads", d.rounds);
                });
            })
            .unwrap();
        }
    }

    /// Node 0 lowers a node of a short list and a node of a list the driver cuts into
    /// parts, both into its own bucket: only the first goes on the queue.
    #[test]
    fn a_long_list_waits_for_the_next_round() {
        let long = u32::try_from(PART_ENTRIES).unwrap() + 1;
        // 0 → 1 (short list), 0 → 2 (a hub of `long` leaves 3, 4, …).
        let mut targets = vec![1, 2, 0, 0];
        targets.extend(3..3 + long - 1);
        let n = 3 + long - 1;
        let mut offsets = vec![0_u64, 2, 3, 3 + u64::from(long)];
        offsets.extend((4..=n).map(|_| 3 + u64::from(long)));
        let csr = Raw::new(&offsets, &targets).unwrap();
        let costs: Vec<f64> = targets.iter().map(|_| 0.0).collect();
        let memory = Memory::unlimited();
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let bits: Vec<AtomicU64> = (0..n)
                .map(|_| AtomicU64::new(f64::INFINITY.to_bits()))
                .collect();
            let dist = plan.per_node(&bits).unwrap();
            let zero = plan.node(0).unwrap();
            dist[zero].store(0.0_f64.to_bits(), Relaxed);
            let next = plan.node_set(&memory).unwrap();
            let buckets = Buckets::new(&plan, &memory).unwrap();
            let step = Step {
                plan: &plan,
                dist,
                costs: &costs,
                per_width: 1.0,
                k: 0,
                buckets: &buckets,
            };
            let list = [1, 2].map(|v| plan.node(v).unwrap());
            let row = Row {
                node: zero,
                list: &list,
                first_entry: 0,
            };
            let mut made = queues(1 << 20, &memory).unwrap();
            let mut queue = Queue::new(made.first_mut(), &next);
            step.relax(row, &mut queue);
            assert_eq!(queue.waiting(), 1);
            assert_eq!(queue.pop(), Some((plan.node(1).unwrap(), 0)));
            assert!(next.contains(plan.node(2).unwrap()));
        });
    }
}
