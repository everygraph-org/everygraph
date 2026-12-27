// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Buckets`]: nodes ordered by an integer key whose values only go down while a node
//! is held, for peeling (k-core) and bucketed shortest paths (SSSP). The interface is
//! Julienne's (Dhulipala, Blelloch and Shun, SPAA 2017): the nodes of the smallest key
//! become a [`Frontier`].
//!
//! The kernel owns the keys; the buckets read them through a closure when they need
//! them. Bucket 0 holds the smallest key, `base`. Bucket `j ≥ 1` holds the keys whose
//! highest bit that differs from `base` is bit `j − 1`: `base + 1` (for an even base),
//! then ranges that double in width. This is the hierarchical bucketing structure of
//! Liu, Dong, Gu and Sun (SIGMOD 2025, § 5.2): a node moves down at most once per
//! bucket, so it costs `O(log key)` moves, where Julienne's fixed window of buckets costs
//! `O(key / b + b)`.
//!
//! When bucket 0 is empty, the lowest bucket `j` that holds a node is split in one pass:
//! `base` becomes the least key of bucket `j`'s range, not the least key held, and each
//! node of bucket `j` moves to the bucket below `j` that its key gives from there. So a
//! move reads a key once. Where keys are dense, as SSSP's, the two agree; elsewhere the
//! nodes of the least key take a few more splits to reach bucket 0, each a move down.
//!
//! A node goes to its bucket when the kernel tells its key ([`Buckets::insert`],
//! [`Buckets::decreased`]), from the worker that changed it: no pass applies the changes. A
//! node may then sit in several buckets at once: each copy is checked against the node's key
//! when its bucket is read, and dropped if it is out of date. A key below `base` is refused:
//! the buckets above would no longer hold the ranges they were filled for.
//!
//! **Memory.** Each bucket is a [`NodeSet`], a bit per node, made with the buckets: 33
//! node sets, about 4.2 bytes a node, whatever the keys and the copies. Reading a bucket
//! visits only the words that hold its nodes.
//!
//! **Determinism.** [`pop`](Buckets::pop) gives the nodes of the smallest key, each
//! once, in a node set, which lists them in increasing order, whatever the order of the
//! changes and the thread count.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use everygraph_core::Memory;

use super::{EdgeMap, Error, Frontier, Node, NodeSet, Source};

/// Buckets 0 to 32: one per bit position of a `u32` key, and one for `base` itself.
const BUCKETS: usize = 33;

const BELOW: Error = Error::Invalid("buckets: a key below the smallest key");

/// The bucket of `key`, at least `base`, when the smallest key is `base`.
fn bucket(key: u32, base: u32) -> usize {
    32 - (key ^ base).leading_zeros() as usize
}

/// Sets `flag` unless it is set; a load first, so that many workers that find it set
/// write nothing.
fn raise(flag: &AtomicBool) {
    if !flag.load(Relaxed) {
        flag.store(true, Relaxed);
    }
}

/// Nodes of the plan of brand `'g` by key (module documentation). Made by
/// [`Buckets::new`], empty.
#[derive(Debug)]
pub struct Buckets<'g> {
    base: u32,
    /// The nodes of each bucket, and old copies; in the struct, not on the heap, which
    /// the budget does not count.
    open: [NodeSet<'g>; BUCKETS],
    /// Whether each bucket may hold a node: set when one is added, cleared when the
    /// bucket is found empty.
    filled: [AtomicBool; BUCKETS],
    /// Some key told since the last `peek` is below `base`.
    below: AtomicBool,
    /// The last `peek` left bucket 0 holding nodes of key `base` only. A node added since
    /// has that key too.
    ready: bool,
}

impl<'g> Buckets<'g> {
    /// No nodes, smallest key 0, over the nodes of `plan`.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the node sets do not fit in the budget.
    #[expect(
        clippy::missing_panics_doc,
        reason = "the sets are taken once none failed"
    )]
    pub fn new<S: Source>(plan: &EdgeMap<'_, 'g, S>, memory: &Memory) -> Result<Self, Error> {
        // Made in place: a vector collected on the heap, which the budget does not count,
        // would hold up to three times their size while it doubles.
        let open = [(); BUCKETS].map(|()| plan.node_set(memory));
        if open.iter().any(Result::is_err) {
            return Err(open.into_iter().find_map(Result::err).expect("an error"));
        }
        Ok(Self {
            base: 0,
            open: open.map(|set| set.expect("no error")),
            filled: [const { AtomicBool::new(false) }; BUCKETS],
            below: AtomicBool::new(false),
            ready: false,
        })
    }

    /// The node sets the buckets hold.
    pub const NODE_SETS: u64 = BUCKETS as u64;

    /// The smallest key the buckets may hold: the last key [`peek`](Self::peek)
    /// returned, or 0.
    #[must_use]
    pub fn base(&self) -> u32 {
        self.base
    }

    /// Adds `v`, whose key is `key`, at least [`base`](Self::base): a smaller one is
    /// refused by the next [`peek`](Self::peek) or [`pop`](Self::pop). May be called from
    /// many workers.
    #[inline]
    pub fn insert(&self, v: Node<'g>, key: u32) {
        if key < self.base {
            raise(&self.below);
            return;
        }
        let b = bucket(key, self.base);
        self.open[b].add(v);
        raise(&self.filled[b]);
    }

    /// Tells that the key of `v`, which the buckets hold, went from `old` down to `new`,
    /// at least [`base`](Self::base). Cheap when the bucket stays the same, which is the
    /// usual case.
    #[inline]
    pub fn decreased(&self, v: Node<'g>, old: u32, new: u32) {
        if bucket(new, self.base) != bucket(old, self.base) {
            self.insert(v, new);
        }
    }

    /// The smallest key of the nodes held, where `key(v)` is the key of node `v`, or
    /// `None` if `v` is no longer held. `None` if no node is held.
    ///
    /// `key` must not change while this runs. Every change of key was told by
    /// [`insert`](Self::insert) or [`decreased`](Self::decreased), and a node of the key
    /// that the last call returned is held until a [`pop`](Self::pop).
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if a key is below [`base`](Self::base). The buckets may not be
    /// used after an error: a split may have moved some nodes already.
    pub fn peek(
        &mut self,
        key: impl Fn(Node<'g>) -> Option<u32> + Sync,
    ) -> Result<Option<u32>, Error> {
        if *self.below.get_mut() {
            return Err(BELOW);
        }
        if self.ready {
            return Ok(Some(self.base));
        }
        let base = self.base;
        if *self.filled[0].get_mut() && self.open[0].retain(|v| key(v) == Some(base)) == 0 {
            *self.filled[0].get_mut() = false;
        }
        loop {
            let Some(j) = self.filled.iter().position(|f| f.load(Relaxed)) else {
                return Ok(None);
            };
            let base = self.base;
            if j == 0 {
                self.ready = true;
                return Ok(Some(base));
            }
            // The least key bucket `j` may hold. Its keys agree with `least` from bit
            // `j − 1` up, so each node moves to a bucket below `j`, and a key above
            // bucket `j` is in the same bucket from `least` as from `base`. The filter
            // `bucket(k, base) == j` is needed: a node popped and added again with a
            // higher key leaves an old copy in a lower bucket, whose key is now above it.
            let least = (base >> (j - 1) | 1) << (j - 1);
            let below = &self.below;
            let (lower, rest) = self.open.split_at_mut(j);
            let filled = &self.filled;
            rest[0].retain(|v| {
                match key(v) {
                    Some(k) if k < base => raise(below),
                    Some(k) if bucket(k, base) == j => {
                        let b = bucket(k, least);
                        lower[b].add(v);
                        raise(&filled[b]);
                    }
                    _ => {}
                }
                false
            });
            if below.load(Relaxed) {
                return Err(BELOW);
            }
            self.filled[j].store(false, Relaxed);
            // A bucket of copies out of date moves nothing: the smallest key stays the
            // last one returned.
            if self.filled[..j].iter().any(|f| f.load(Relaxed)) {
                self.base = least;
            }
        }
    }

    /// The nodes of the smallest key become the nodes of `into`'s round; returns that
    /// key, or `None` if no node is held. They are no longer held: bucket 0 and the
    /// round's set, emptied, swap. It finds the key as [`peek`](Self::peek) does, and with
    /// the same rules for `key`; right after a `peek` it reads no bucket again.
    ///
    /// # Errors
    ///
    /// As [`peek`](Self::peek).
    pub fn pop(
        &mut self,
        key: impl Fn(Node<'g>) -> Option<u32> + Sync,
        into: &mut Frontier<'g>,
    ) -> Result<Option<u32>, Error> {
        let now = into.now();
        now.clear();
        let Some(k) = self.peek(key)? else {
            return Ok(None);
        };
        std::mem::swap(now, &mut self.open[0]);
        self.filled[0].store(false, Relaxed);
        self.ready = false;
        Ok(Some(k))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use super::*;
    use crate::edge_map::{NodeList, Raw, Settings};
    use everygraph_core::rng::{Purpose, below, draw};

    /// The nodes of `out`'s round, which it empties.
    fn listed(out: &mut Frontier<'_>) -> Vec<u32> {
        let mut list = NodeList::new(&Memory::unlimited());
        out.now().drain_into(&mut list).unwrap();
        list.as_slice().unwrap().iter().map(|v| v.get()).collect()
    }

    #[test]
    fn buckets_follow_the_hierarchy_of_liu_et_al() {
        // Figure 4 of the paper, rows k = 0, 2, 4, 8.
        let ids = |base, keys: &[u32]| keys.iter().map(|&k| bucket(k, base)).collect::<Vec<_>>();
        assert_eq!(ids(0, &[0, 1, 2, 3, 4, 7, 8, 15]), [0, 1, 2, 2, 3, 3, 4, 4]);
        assert_eq!(ids(2, &[2, 3, 4, 7, 8, 15]), [0, 1, 3, 3, 4, 4]);
        assert_eq!(ids(4, &[4, 5, 6, 7, 8, 15]), [0, 1, 2, 2, 4, 4]);
        assert_eq!(ids(8, &[8, 9, 10, 11, 12, 15, 16]), [0, 1, 2, 2, 3, 3, 5]);
        assert_eq!(bucket(u32::MAX, 0), 32);
    }

    /// A key below the smallest key is refused: one that is told, and one that a bucket's
    /// split reads, on the calling thread and in parallel tasks alike (the marks of 2,048
    /// words are read in parallel, `NodeSet`).
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the node tests reach"
    )]
    fn a_key_below_the_base_is_refused() {
        for (n, told) in [(4_u32, true), (4, false), (64 * 2048, false)] {
            let offsets: Vec<u64> = (0..=n).map(|_| 0).collect();
            let csr = Raw::new(&offsets, &[]).unwrap();
            let memory = Memory::unlimited();
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                let low = AtomicU32::new(20);
                let key = |v: Node<'_>| Some(if v.get() == 0 { low.load(Relaxed) } else { 20 });
                let mut b = Buckets::new(&plan, &memory).unwrap();
                let mut out = Frontier::new(&plan, &memory).unwrap();
                b.insert(plan.node(1).unwrap(), 10);
                assert_eq!(b.pop(|_| Some(10), &mut out).unwrap(), Some(10));
                if told {
                    b.insert(plan.node(0).unwrap(), 9);
                } else {
                    (0..plan.nodes())
                        .filter_map(|v| plan.node(v))
                        .for_each(|v| b.insert(v, 20));
                }
                low.store(9, Relaxed);
                let e = b.peek(key).unwrap_err();
                assert!(matches!(e, Error::Invalid(_)), "{e}");
            });
        }
    }

    /// Random decreases of random keys, popped against an ordered set of (key, node); on
    /// 70,000 nodes, the buckets are read in parallel too (more than 1,024 words).
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn pops_match_an_ordered_set() {
        for (n, seed) in [(3000_u32, 0), (3000, 1), (3000, 2), (70_000, 3)] {
            let offsets: Vec<u64> = (0..=n).map(|_| 0).collect();
            let csr = Raw::new(&offsets, &[]).unwrap();
            let memory = Memory::unlimited();
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                let r = |i: u32, j: u32, m: u64| below(draw(seed, Purpose::TEST, [i, j, 0, 0]), m);
                let keys: Vec<AtomicU32> = (0..n)
                    .map(|v| AtomicU32::new(u32::try_from(r(v, 0, 1 << (v % 20))).unwrap()))
                    .collect();
                let done: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(0)).collect();
                let key = |v: Node<'_>| {
                    (done[v.index()].load(Relaxed) == 0).then(|| keys[v.index()].load(Relaxed))
                };
                let mut want: BTreeSet<(u32, u32)> = (0..n)
                    .map(|v| (keys[v as usize].load(Relaxed), v))
                    .collect();
                let mut b = Buckets::new(&plan, &memory).unwrap();
                for v in (0..plan.nodes()).filter_map(|v| plan.node(v)) {
                    b.insert(v, keys[v.index()].load(Relaxed));
                }
                let mut out = Frontier::new(&plan, &memory).unwrap();
                let mut round = 0;
                let mut last = 0;
                while let Some(k) = b.pop(key, &mut out).unwrap() {
                    assert_eq!(b.base(), k, "seed {seed}");
                    last = k;
                    let expect: Vec<u32> =
                        want.iter().take_while(|e| e.0 == k).map(|e| e.1).collect();
                    let got = listed(&mut out);
                    assert_eq!(got, expect, "seed {seed}, key {k}");
                    for &v in &expect {
                        want.remove(&(k, v));
                        done[v as usize].store(1, Relaxed);
                    }
                    // Lower some keys, never below the current one.
                    for i in 0..50 {
                        let v = u32::try_from(r(round, i, u64::from(n))).unwrap();
                        let old = keys[v as usize].load(Relaxed);
                        if done[v as usize].load(Relaxed) != 0 || old == k {
                            continue;
                        }
                        let new =
                            k + u32::try_from(r(round, i + 1000, u64::from(old - k))).unwrap();
                        keys[v as usize].store(new, Relaxed);
                        want.remove(&(old, v));
                        want.insert((new, v));
                        b.decreased(plan.node(v).unwrap(), old, new);
                    }
                    round += 1;
                }
                assert!(want.is_empty(), "{} nodes never popped", want.len());
                // Only out-of-date copies were left: the smallest key did not move.
                assert_eq!(b.base(), last, "seed {seed}");
            });
        }
    }

    /// A node put back with the current key comes out again with that key; one that is no
    /// longer held does not.
    #[test]
    fn a_node_inserted_at_the_base_comes_out_again() {
        let offsets = [0_u64; 5];
        let csr = Raw::new(&offsets, &[]).unwrap();
        let memory = Memory::unlimited();
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let keys = [5_u32, 9, 9, 40].map(AtomicU32::new);
            let node = |v: usize| plan.node(u32::try_from(v).unwrap()).unwrap();
            let mut b = Buckets::new(&plan, &memory).unwrap();
            (0..4).for_each(|v| b.insert(node(v), keys[v].load(Relaxed)));
            let mut out = Frontier::new(&plan, &memory).unwrap();
            let live = AtomicU32::new(0b1111);
            let key = |v: Node<'_>| {
                (live.load(Relaxed) >> v.get() & 1 == 1).then(|| keys[v.index()].load(Relaxed))
            };
            assert_eq!(b.peek(key).unwrap(), Some(5));
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(5));
            b.insert(node(0), 5);
            // Node 1 goes down, between a peek and the pop, to the key that the peek returned.
            assert_eq!(b.peek(key).unwrap(), Some(5));
            keys[1].store(5, Relaxed);
            b.decreased(node(1), 9, 5);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(5));
            assert_eq!(listed(&mut out), [0, 1]);
            live.fetch_and(!0b10, Relaxed);
            b.insert(node(0), 5);
            live.fetch_and(!1, Relaxed);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(9));
            assert_eq!(listed(&mut out), [2]);
            live.fetch_and(!0b100, Relaxed);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(40));
            live.store(0, Relaxed);
            assert_eq!(b.pop(key, &mut out).unwrap(), None);
            assert!(out.now().is_empty());
        });
    }

    /// A node added again after its pop, with a key above an old copy's, comes out with
    /// its new key: the split filter is needed.
    #[test]
    fn a_node_added_again_with_a_higher_key_leaves_its_old_copy() {
        let offsets = [0_u64; 4];
        let csr = Raw::new(&offsets, &[]).unwrap();
        let memory = Memory::unlimited();
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let keys = [AtomicU32::new(8), AtomicU32::new(100), AtomicU32::new(1)];
            let live = AtomicU32::new(0b111);
            let key = |v: Node<'_>| {
                (live.load(Relaxed) >> v.get() & 1 == 1).then(|| keys[v.index()].load(Relaxed))
            };
            let mut b = Buckets::new(&plan, &memory).unwrap();
            (0..plan.nodes())
                .filter_map(|v| plan.node(v))
                .for_each(|v| b.insert(v, keys[v.index()].load(Relaxed)));
            let mut out = Frontier::new(&plan, &memory).unwrap();
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(1));
            live.fetch_and(!0b100, Relaxed);
            keys[0].store(2, Relaxed);
            b.decreased(plan.node(0).unwrap(), 8, 2);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(2));
            // Node 0 is added again with 50; its copy of key 8 is still in bucket 4.
            keys[0].store(50, Relaxed);
            b.insert(plan.node(0).unwrap(), 50);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(50));
            live.fetch_and(!0b001, Relaxed);
            assert_eq!(b.pop(key, &mut out).unwrap(), Some(100));
        });
    }
}
