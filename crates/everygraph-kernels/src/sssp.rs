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
//! Bucket fusion: in a round of at most [`FUSE`] nodes, a worker that lowers a node into
//! bucket `k` relaxes it at once, from a local queue, instead of in the next round.
//! That saves rounds where they are many and small: on road graphs (`GraphIt` reports
//! up to 3.4×). A node of more than [`PART_ENTRIES`] entries still waits for the next
//! round: there the driver cuts its list into parts that run in parallel, where the
//! queue would read it whole into one worker's buffer, which no budget bounds.
//!
//! # Choosing Δ
//!
//! [`delta`] takes the median `M` of 1,024 costs at fixed entry positions and the mean
//! degree `d = m / n`: `Δ = M / d` when `d > 8`, else `16·M / d`. This is `AdaMW`'s rule
//! (D'Antonio et al., FCPC'25, § 4.1) with its thread count `T` replaced by 16, the
//! thread count of our reference machine, so that `Δ` depends on the data only.

use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{Memory, MemoryKind, NodeArray, Reservation, usize_of};

use crate::edge_map::{
    Buckets, EdgeMap, Error, Frontier, Node, NodeSet, PART_ENTRIES, PerNode, Row, Source,
    one_segment,
};
use crate::weights::Weights;

/// Nodes a worker may hold in its local queue for bucket fusion (`GraphIt`'s 1,000).
/// First in, first out: a stack would make the order depth-first, whose repeated
/// relaxations grow exponentially in the worst case when one bucket holds most of the
/// graph.
pub const FUSE: usize = 1024;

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
/// the frontier's two node sets and the [`Buckets`]' 34, all made before the search. A
/// worker's fusion queue ([`FUSE`] ids) is reserved too, and left out when it does not
/// fit. A node set keeps the list of its tasks once a pass cuts it, and any of the 36
/// may (`edge_map::set_tasks_bytes::<()>(n, 36)`, which also counts the values of a
/// round's tasks); a round's list of long lists is reserved as it runs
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
    buckets.insert(source);
    let per_width = 1.0 / width;
    // The last bucket done: its nodes, and those of the buckets below, have their
    // distance and were relaxed with it. A copy of them in the buckets is out of date.
    let mut done = None;
    let key = |v: Node<'g>, done: Option<u32>| {
        let k = bucket(dist[v].load(Relaxed), per_width);
        done.is_none_or(|d| k > d).then_some(k)
    };
    while let Some(k) = buckets.pop(|v| key(v, done), &mut frontier)? {
        frontier.rounds(|now, next| {
            // Fusion pays where rounds are small (high diameter); in a large round it
            // only repeats relaxations that the round itself is about to do. A round of
            // more than 1,024 marked words, which `small_len` does not count, has more
            // than `FUSE` nodes.
            let small = now.small_len();
            let fuse = small.is_some_and(|len| len <= FUSE as u64);
            let step = Step {
                plan: out,
                dist,
                costs,
                per_width,
                k,
                next,
                buckets: &buckets,
            };
            // `fetch_min` commutes, so a hub's list may be cut into parts.
            out.push_set(
                now,
                small.unwrap_or(n.into()),
                || Queue::new(fuse, memory),
                |(): &mut (), row, w| {
                    step.relax(row, w.scratch);
                    while let Some(v) = w.scratch.nodes.pop_front() {
                        match w.lists.get(v) {
                            Ok(row) => step.relax(row, w.scratch),
                            Err(e) => {
                                w.scratch.nodes.clear();
                                return ControlFlow::Break(e);
                            }
                        }
                    }
                    ControlFlow::Continue(())
                },
            )?;
            Ok(ControlFlow::Continue(()))
        })?;
        done = Some(k);
    }
    Ok(Distances { bits, delta: width })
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

/// A worker's local queue of bucket fusion.
struct Queue<'g> {
    nodes: VecDeque<Node<'g>>,
    /// Nodes it may hold: [`FUSE`] in a round that fuses, while its reservation is held.
    room: usize,
    _held: Option<Reservation>,
}

impl Queue<'_> {
    /// An empty queue. A worker whose queue does not fit in the budget relaxes without
    /// one: fusion changes the order of the relaxations, never the result.
    fn new(fuse: bool, memory: &Memory) -> Self {
        let held = fuse
            .then(|| {
                // The queue grows by doubling, up to the power of two above FUSE.
                let bytes = FUSE.next_power_of_two() * size_of::<Node<'_>>();
                let bytes = bytes as u64;
                memory.reserve("sssp fusion queue", MemoryKind::Anonymous, bytes)
            })
            .and_then(Result::ok);
        Self {
            nodes: VecDeque::new(),
            room: if held.is_some() { FUSE } else { 0 },
            _held: held,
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
    next: &'a NodeSet<'g>,
    buckets: &'a Buckets<'g>,
}

impl<'g, S: Source> Step<'_, '_, 'g, S> {
    /// Lowers the distances of the list of `row`'s node through it. A node lowered into
    /// bucket `k` goes on `queue` while it has room and its list is not cut into parts
    /// (bucket fusion), else into the next round; any other node waits in its bucket. A
    /// node of a later bucket that had a distance was told to the buckets when it got
    /// it, as every node of a later bucket is: its key went down.
    ///
    /// Inlined into the body: a call takes the row through a copy, which the body makes
    /// with 16-byte loads of a row that the driver wrote with 8-byte stores. The core
    /// cannot forward such a load, so each row waits until the rows before it retire,
    /// and their misses no longer overlap: on web-google at one thread, 2.4× the
    /// store-to-load conflicts and 1.3× the time (FINDINGS § F2-22).
    #[inline(always)]
    fn relax(&self, row: Row<'_, 'g>, queue: &mut Queue<'g>) {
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
                if queue.nodes.len() < queue.room && self.plan.degree(v) as usize <= PART_ENTRIES {
                    queue.nodes.push_back(v);
                } else {
                    self.next.insert(v);
                }
            } else if f64::from_bits(old).is_finite() {
                self.buckets.decreased(v, bucket(old, self.per_width), k);
            } else {
                self.buckets.insert(v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;

    use super::*;
    use crate::edge_map::{Raw, Settings};

    /// A queue that does not fit takes no node; one that fits is in the ledger.
    #[test]
    fn a_queue_is_reserved_or_takes_nothing() {
        let none = Memory::from(Arc::new(Budget::new(0)));
        assert_eq!(Queue::new(true, &none).room, 0);
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let queue = Queue::new(true, &memory);
        assert_eq!(queue.room, FUSE);
        assert!(budget.used() >= (FUSE * size_of::<Node<'_>>()) as u64);
        assert_eq!(Queue::new(false, &memory).room, 0);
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
                next: &next,
                buckets: &buckets,
            };
            let list = [1, 2].map(|v| plan.node(v).unwrap());
            let row = Row {
                node: zero,
                list: &list,
                first_entry: 0,
            };
            let mut queue = Queue::new(true, &memory);
            step.relax(row, &mut queue);
            assert_eq!(queue.nodes, [plan.node(1).unwrap()]);
            assert!(next.contains(plan.node(2).unwrap()));
        });
    }
}
