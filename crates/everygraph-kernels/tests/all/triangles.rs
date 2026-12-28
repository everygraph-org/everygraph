// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Triangles and clustering coefficients on generated graphs of every family of
//! the oracle, with kept loops and without, on raw arrays at 1 thread and on the
//! compressed format at 16 threads, both with the same bits:
//!
//! - **Oracle.** Per-node triangles, clustering and transitivity equal the oracle's
//!   reference, under a random permutation of the ids too (degree order could hide an id
//!   order bug). The directed clustering equals a count of arcs among each node's
//!   neighbours, pair by pair.
//! - **Certificate.** The per-node counts add up to three times the total, and each
//!   node's count equals the edges among its neighbours, found by a merge of their
//!   lists.
//! - **Adding an edge** `{a, b}` (R4) adds exactly the common neighbours `c` of `a` and
//!   `b`: one triangle to each of them, `c` to `a`, to `b` and to the total.
//! - **Skewed lists.** A graph whose triangle is found by galloping, at the last entry of
//!   the long list.
//! - **The way of counting.** Short lists in memory are counted where they are, long ones and
//!   those of a stream by a copy, with the same bits.

#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods, clippy::cast_possible_truncation)]

use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use std::sync::Arc;

use everygraph_core::{Budget, Memory, par};
use everygraph_format::adjacency::{Adjacency, Encoded, encode};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Raw, Settings, Source};
use everygraph_kernels::triangles::{Triangles, directed_clustering, triangles};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::reference;
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::strategies::{arb_graph, arb_undirected_graph};
use proptest::prelude::*;

use crate::stream::Counted;
use crate::support;

/// Sorted lists, a kept loop as the node's own entry.
#[derive(Clone, Debug, PartialEq)]
struct Lists {
    offsets: Vec<u64>,
    targets: Vec<u32>,
}

impl Lists {
    fn n(&self) -> u32 {
        self.offsets.len() as u32 - 1
    }

    fn list(&self, v: u32) -> &[u32] {
        &self.targets[self.offsets[v as usize] as usize..self.offsets[v as usize + 1] as usize]
    }

    fn from_lists(lists: impl Iterator<Item = Vec<u32>>) -> Self {
        let mut out = Self {
            offsets: vec![0],
            targets: Vec::new(),
        };
        for mut l in lists {
            l.sort_unstable();
            l.dedup();
            out.targets.extend(l);
            out.offsets.push(out.targets.len() as u64);
        }
        out
    }

    fn of(l: &support::Lists) -> Self {
        Self {
            offsets: l.offsets.clone(),
            targets: l.targets.clone(),
        }
    }

    /// Node `v` becomes `to[v]`.
    fn relabel(&self, to: &[u32]) -> Self {
        let mut from = vec![0; to.len()];
        for (v, &t) in to.iter().enumerate() {
            from[t as usize] = v as u32;
        }
        Self::from_lists(
            from.iter()
                .map(|&v| self.list(v).iter().map(|&u| to[u as usize]).collect()),
        )
    }

    /// The same with the pair `{a, b}`.
    fn with_edge(&self, a: u32, b: u32) -> Self {
        Self::from_lists((0..self.n()).map(|v| {
            let mut l = self.list(v).to_vec();
            if v == a {
                l.push(b);
            }
            if v == b {
                l.push(a);
            }
            l
        }))
    }

    /// Neighbours other than `v`.
    fn others(&self, v: u32) -> Vec<u32> {
        self.list(v).iter().copied().filter(|&u| u != v).collect()
    }
}

/// What the kernel gives, by its bits where they are reals.
#[derive(Clone, Debug, PartialEq)]
struct Got {
    triangles: Vec<u64>,
    clustering: Vec<u64>,
    total: u64,
    transitivity: u64,
}

impl Got {
    fn of(t: &Triangles) -> Self {
        Self {
            triangles: t.triangles.iter().copied().collect(),
            clustering: t.clustering.iter().map(|x| x.to_bits()).collect(),
            total: t.total,
            transitivity: t.transitivity.to_bits(),
        }
    }
}

fn run<S: Source>(source: &S, threads: usize, chunk: u64) -> Got {
    let memory = Memory::unlimited();
    let settings = Settings {
        chunk_entries: chunk,
        ..Settings::default()
    };
    let t = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
        EdgeMap::with(source, &memory, settings, |p| {
            triangles(&p, &memory, settings)
        })
    })
    .unwrap()
    .unwrap();
    Got::of(&t)
}

/// The runs each kernel is checked at, both with the same bits: (compressed, threads,
/// entries per chunk).
const RUNS: [(bool, usize, u64); 2] = [(false, 1, 1 << 16), (true, 16, 64)];

/// `l` in the compressed format.
fn encoded(l: &Lists) -> Encoded {
    encode(&l.offsets, &l.targets).unwrap()
}

/// `f` over the compressed source of `e`.
fn with<T>(e: &Encoded, f: impl FnOnce(&Compressed<'_>) -> T) -> T {
    f(&Compressed::new(Adjacency::new(&e.index, &e.data).unwrap()))
}

/// The kernel at each of [`RUNS`]: both the same.
fn count(l: &Lists) -> Got {
    let raw = Raw::new(&l.offsets, &l.targets).unwrap();
    let encoded = encoded(l);
    let [first, rest @ ..] = RUNS.map(|(compressed, threads, chunk)| {
        if compressed {
            with(&encoded, |c| run(c, threads, chunk))
        } else {
            run(&raw, threads, chunk)
        }
    });
    for other in &rest {
        assert_eq!(other, &first);
    }
    first
}

/// The certificate: `Σ T = 3 total`, and `T(v)` is the edges among `v`'s neighbours.
fn certify(l: &Lists, got: &Got) {
    assert_eq!(got.triangles.iter().sum::<u64>(), 3 * got.total);
    for v in 0..l.n() {
        let near = l.others(v);
        let mut joined = 0;
        for &u in &near {
            let theirs = l.others(u);
            joined += near
                .iter()
                .filter(|w| theirs.binary_search(w).is_ok())
                .count() as u64;
        }
        assert_eq!(got.triangles[v as usize], joined / 2, "node {v}");
    }
}

/// The directed clustering of the out-lists `out` and in-lists `inn` on `source`s of one
/// kind, by its bits.
fn directed<S: Source>(out: &S, inn: &S, threads: usize, chunk: u64) -> Vec<u64> {
    let memory = Memory::unlimited();
    let settings = Settings {
        chunk_entries: chunk,
        ..Settings::default()
    };
    par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
        EdgeMap::with_pair(out, inn, &memory, settings, |po, pi| {
            directed_clustering(&po, &pi, &memory, settings)
        })
    })
    .unwrap()
    .unwrap()
    .unwrap()
    .iter()
    .map(|x| x.to_bits())
    .collect()
}

/// A 40-clique whose node `i` has `2 i` leaves besides, so its ranks follow the ids, and
/// a node `v` joined to the first and the last of them. The triangle of `v` is found from
/// `v`, by galloping its one node above the first in the forward list of the first: 39
/// nodes, with the last at its end.
#[test]
fn galloping_finds_a_triangle_at_the_end_of_the_long_list() {
    const K: u32 = 40;
    let leaves: u32 = (0..K).map(|i| 2 * i).sum();
    let v = K + leaves;
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); v as usize + 1];
    let mut join = |a: u32, b: u32| {
        lists[a as usize].push(b);
        lists[b as usize].push(a);
    };
    let mut leaf = K;
    for i in 0..K {
        for j in i + 1..K {
            join(i, j);
        }
        for _ in 0..2 * i {
            join(i, leaf);
            leaf += 1;
        }
    }
    join(v, 0);
    join(v, K - 1);
    let l = Lists::from_lists(lists.into_iter());
    let got = count(&l);
    certify(&l, &got);
    assert_eq!(got.triangles[v as usize], 1);
    assert_eq!(got.total, u64::from(K * (K - 1) * (K - 2) / 6 + 1));
}

/// The partial sums of the wedges, one `u128` per chunk of 2^14 nodes, are reserved
/// before they are allocated: 16 bytes a chunk, the last one short. On a ring of
/// triangles of `2^15 + 1` nodes: 3 chunks, a triangle per three nodes.
#[test]
fn the_partial_sums_are_reserved_chunk_by_chunk() {
    let n = (1_u32 << 15) + 1;
    let lists = (0..n).map(|v| {
        let t = v / 3 * 3;
        (t..t + 3).filter(|&u| u != v).collect()
    });
    let l = Lists::from_lists(lists);
    let raw = Raw::new(&l.offsets, &l.targets).unwrap();
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(Arc::clone(&budget));
    let t = EdgeMap::with(&raw, &memory, Settings::default(), |p| {
        triangles(&p, &memory, Settings::default())
    })
    .unwrap();
    assert_eq!(t.total, u64::from(n / 3));
    let sums = budget
        .report()
        .purposes
        .into_iter()
        .find(|p| p.purpose == "triangle sums");
    assert_eq!(sums.map(|p| p.peak), Some(3 * 16));
}

/// Triangles are counted on the lists themselves where they are short and in memory: no rank
/// is made. A few long lists, or lists that are read from a stream, are oriented, also where
/// the one long list has a thousandth of the entries: a count by id decodes it again for each
/// of its nodes. Each way gives the bits of the others and of the certificate. Kills a count by
/// id of a stream, one of long lists, one that never runs, and a mean degree that takes a hub
/// for less than it is.
#[test]
fn short_lists_in_memory_are_counted_where_they_are() {
    // Each of `n` nodes with the 2 on each side, and in the middle a hub of every `step`-th.
    let ring = |n: u32, step: u32| {
        let hub = n / 2;
        let joined = move |v: u32| step > 0 && v.is_multiple_of(step) && v != hub;
        Lists::from_lists((0..n).map(|v| {
            let near = (1..3).flat_map(|d| [(v + d) % n, (v + n - d) % n]);
            let all = if v == hub { n } else { 0 };
            let far = (0..all).filter(|&u| joined(u));
            near.chain(far).chain(joined(v).then_some(hub)).collect()
        }))
    };
    let short = ring(20_000, 0);
    let long = ring(20_000, 1);
    let hub = ring(1_120_000, 260);
    let counted = |source: &Compressed<'_>, threads: usize| {
        let budget = Arc::new(Budget::unlimited());
        let memory = Memory::from(Arc::clone(&budget));
        let settings = source.settings();
        let t = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
            EdgeMap::with(source, &memory, settings, |p| {
                triangles(&p, &memory, settings)
            })
        });
        let got = Got::of(&t.unwrap().unwrap());
        let ranked = budget
            .report()
            .purposes
            .iter()
            .any(|p| p.purpose == "triangle ranks");
        (got, ranked)
    };
    for (l, name, by_rank) in [
        (&short, "short", false),
        (&long, "long", true),
        (&hub, "one long", true),
    ] {
        let e = encoded(l);
        let data = Counted::new(&e.data);
        let stream = Compressed::streamed(&e.index, &data, 0).unwrap();
        let first = with(&e, |c| counted(c, 1));
        certify(l, &first.0);
        assert_eq!(first.1, by_rank, "{name}");
        assert_eq!(with(&e, |c| counted(c, 4)), first, "{name}, 4 threads");
        for threads in [1, 4] {
            let got = counted(&stream, threads);
            assert_eq!(got, (first.0.clone(), true), "{name}, a stream");
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(48))]

    #[test]
    fn counts_match_the_oracle_under_a_permutation(g in arb_undirected_graph(60), seed: u64) {
        let p = Projection::new(&g);
        let l = Lists::of(&support::with_loops(&p.undirected, &p));
        let got = count(&l);
        let want: Vec<u64> = reference::triangles(&p.undirected);
        prop_assert_eq!(&got.triangles, &want);
        let clustering: Vec<u64> =
            reference::clustering(&p.undirected).iter().map(|x| x.to_bits()).collect();
        prop_assert_eq!(&got.clustering, &clustering);
        prop_assert_eq!(got.transitivity, reference::transitivity(&p.undirected).to_bits());
        certify(&l, &got);
        // Under a permutation, every value moves with its node.
        let to = SplitMix64::new(seed).permutation(l.n());
        let moved = count(&l.relabel(&to));
        for v in 0..l.n() as usize {
            let t = to[v] as usize;
            prop_assert_eq!(moved.triangles[t], got.triangles[v]);
            prop_assert_eq!(moved.clustering[t], got.clustering[v]);
        }
        prop_assert_eq!((moved.total, moved.transitivity), (got.total, got.transitivity));
    }

    #[test]
    fn an_edge_adds_its_common_neighbours(g in arb_undirected_graph(60), seed: u64) {
        let p = Projection::new(&g);
        let l = Lists::of(&support::with_loops(&p.undirected, &p));
        let n = l.n();
        prop_assume!(n >= 2);
        let mut rng = SplitMix64::new(seed);
        let (a, b) = (rng.below(n.into()) as u32, rng.below(n.into()) as u32);
        prop_assume!(a != b && !l.list(a).contains(&b));
        let before = count(&l);
        let after = count(&l.with_edge(a, b));
        let (na, nb) = (l.others(a), l.others(b));
        let common: BTreeSet<u32> = na.iter().copied().filter(|u| nb.contains(u)).collect();
        let c = common.len() as u64;
        for v in 0..n {
            let added = if v == a || v == b { c } else { u64::from(common.contains(&v)) };
            prop_assert_eq!(after.triangles[v as usize], before.triangles[v as usize] + added);
        }
        prop_assert_eq!(after.total, before.total + c);
    }

    #[test]
    fn directed_clustering_counts_the_arcs_among_neighbours(g in arb_graph(60)) {
        let p = Projection::new(&g);
        prop_assume!(p.directed);
        let out = support::with_loops(&p.out, &p);
        let (io, it) = support::in_lists(&out.offsets, &out.targets);
        let out = Lists::of(&out);
        let inn = Lists { offsets: io, targets: it };
        let arcs: BTreeSet<(u32, u32)> = (0..out.n())
            .flat_map(|v| out.list(v).iter().map(move |&u| (v, u)))
            .collect();
        let want: Vec<u64> = (0..out.n())
            .map(|v| {
                let near: BTreeSet<u32> =
                    out.others(v).into_iter().chain(inn.others(v)).collect();
                let k = near.len() as u64;
                let among = near
                    .iter()
                    .flat_map(|&a| near.iter().map(move |&b| (a, b)))
                    .filter(|&(a, b)| a != b && arcs.contains(&(a, b)))
                    .count() as u64;
                let c = if k < 2 { 0.0 } else { among as f64 / (k * (k - 1)) as f64 };
                c.to_bits()
            })
            .collect();
        let (ro, ri) = (
            Raw::new(&out.offsets, &out.targets).unwrap(),
            Raw::new(&inn.offsets, &inn.targets).unwrap(),
        );
        let (eo, ei) = (encoded(&out), encoded(&inn));
        for (compressed, threads, chunk) in RUNS {
            let got = if compressed {
                with(&eo, |co| with(&ei, |ci| directed(co, ci, threads, chunk)))
            } else {
                directed(&ro, &ri, threads, chunk)
            };
            prop_assert_eq!(&got, &want, "compressed {} threads {} chunk {}", compressed, threads, chunk);
        }
    }
}
