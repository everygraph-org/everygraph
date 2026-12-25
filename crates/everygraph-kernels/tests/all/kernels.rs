// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `PageRank`, eigenvector centrality, BFS, multi-source BFS and SSSP on generated
//! graphs: the probe values of `docs/spec/graph-semantics.md` § 5.1, metamorphic
//! relations (relabelling, disjoint union, one traversal against another), each with
//! one side read another way ([`Read`]), and the refusals. The oracle test
//! (`tests/oracle.rs`) compares the same kernels with the references on the corpus.

#![forbid(unsafe_code)]
// Test graphs and their expected values are small buffers outside the budget.
#![allow(clippy::disallowed_methods)]
// Small generated graphs: casts cannot truncate; expected values are exact.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::float_cmp
)]

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource, NodeArray, par};
use everygraph_format::adjacency::{AdjacencyIndex, encode};
use everygraph_io::faults::{self, Faulty};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Error, Raw, Settings, Source};
use everygraph_kernels::pagerank::{
    self, Eigenvector, PageRank, PullLists, Real, eigenvector, strength,
};
use everygraph_kernels::sssp::{self, Sssp, sssp};
use everygraph_kernels::traversal::{BATCH, Bfs, UNREACHED, bfs, multi_bfs};
use everygraph_oracle::rng::SplitMix64;

/// Lists in node order with one weight per entry.
#[derive(Clone, Debug, PartialEq)]
struct Lists {
    offsets: Vec<u64>,
    targets: Vec<u32>,
    weight: Vec<f64>,
}

impl Lists {
    /// From `(source, target, weight)` arcs, sorted and without repeats.
    fn new(n: u32, mut arcs: Vec<(u32, u32, f64)>) -> Self {
        arcs.sort_by_key(|a| (a.0, a.1));
        arcs.dedup_by_key(|a| (a.0, a.1));
        let mut offsets = vec![0_u64; n as usize + 1];
        for a in &arcs {
            offsets[a.0 as usize + 1] += 1;
        }
        for v in 0..n as usize {
            offsets[v + 1] += offsets[v];
        }
        Self {
            offsets,
            targets: arcs.iter().map(|a| a.1).collect(),
            weight: arcs.iter().map(|a| a.2).collect(),
        }
    }

    fn csr(&self) -> Raw<'_> {
        Raw::new(&self.offsets, &self.targets).unwrap()
    }
}

/// A graph as the kernels read it: out-lists and in-lists, a kept loop being the entry
/// `v` in the list of `v`. Undirected: both are the symmetric lists.
#[derive(Clone, Debug)]
struct G {
    n: u32,
    directed: bool,
    arcs: Vec<(u32, u32, f64)>,
    out: Lists,
    inn: Lists,
}

impl G {
    /// `arcs` are the pairs: each once for an undirected graph.
    fn new(n: u32, directed: bool, mut arcs: Vec<(u32, u32, f64)>) -> Self {
        if !directed {
            arcs = arcs
                .into_iter()
                .map(|(u, v, w)| (u.min(v), u.max(v), w))
                .collect();
        }
        // Stable: of repeated pairs the first one given is kept, whatever the labels.
        arcs.sort_by_key(|a| (a.0, a.1));
        arcs.dedup_by_key(|a| (a.0, a.1));
        let both: Vec<_> = if directed {
            arcs.clone()
        } else {
            arcs.iter()
                .flat_map(|&(u, v, w)| [(u, v, w), (v, u, w)])
                .collect()
        };
        let rev = both.iter().map(|&(u, v, w)| (v, u, w)).collect();
        Self {
            n,
            directed,
            out: Lists::new(n, both),
            inn: Lists::new(n, rev),
            arcs,
        }
    }

    /// `m` random pairs over `n` nodes, some of them loops, with weights from 0 to 10
    /// over 2^-20 to 2^20 in magnitude.
    fn random(n: u32, m: usize, seed: u64, directed: bool) -> Self {
        let mut s = SplitMix64::new(seed);
        let arcs = (0..m)
            .map(|_| {
                let u = (s.next_u64() % u64::from(n)) as u32;
                let r = s.next_u64();
                // Skewed: low ids get more edges, and a few nodes have none.
                let v = if r.is_multiple_of(11) {
                    u
                } else {
                    ((r >> 8) % u64::from(n / 2 + 1)) as u32
                };
                let w = match s.next_u64() % 9 {
                    0 => 0.0,
                    k => (1 + k) as f64 * 2_f64.powi((s.next_u64() % 41) as i32 - 20),
                };
                (u, v, w)
            })
            .collect();
        Self::new(n, directed, arcs)
    }

    /// The graph with node `v` renamed `perm[v]`.
    fn relabel(&self, perm: &[u32]) -> Self {
        let arcs = self
            .arcs
            .iter()
            .map(|&(u, v, w)| (perm[u as usize], perm[v as usize], w))
            .collect();
        Self::new(self.n, self.directed, arcs)
    }

    /// The disjoint union: `other`'s nodes after this graph's.
    fn union(&self, other: &Self) -> Self {
        let shift = |&(u, v, w): &(u32, u32, f64)| (u + self.n, v + self.n, w);
        let arcs = self
            .arcs
            .iter()
            .copied()
            .chain(other.arcs.iter().map(shift))
            .collect();
        Self::new(self.n + other.n, self.directed, arcs)
    }
}

fn values(cells: NodeArray<u32>) -> Vec<u32> {
    cells.iter().copied().collect()
}

/// The compressed form of some lists, streamed in the smallest window from bytes that
/// lend no slice, as from a file.
struct Stream {
    index: AdjacencyIndex,
    data: Faulty<MemorySource>,
}

impl Stream {
    fn new(l: &Lists) -> Self {
        let e = encode(&l.offsets, &l.targets).unwrap();
        Self {
            index: AdjacencyIndex::parse(&e.index).unwrap(),
            data: Faulty::new(MemorySource::new(e.data), faults::FaultPlan::NONE),
        }
    }

    fn source(&self) -> Compressed<'_> {
        Compressed::streamed(&self.index, &self.data, 0).unwrap()
    }
}

/// How a kernel reads a graph. A relation runs one side `Plain` and the other `Spread`,
/// so a relation that holds bit for bit also holds across sources, threads, chunks,
/// scan orders and budgets (DESIGN D14).
#[derive(Clone, Copy, Debug)]
enum Read {
    /// Raw arrays, on 1 thread, with the default settings.
    Plain,
    /// [`Stream`], on 4 threads, in tasks of 64 entries, every second scan in reverse,
    /// under a budget of 4 MiB.
    Spread,
}

impl Read {
    fn memory(self) -> Memory {
        match self {
            Self::Plain => Memory::unlimited(),
            Self::Spread => Memory::from(Arc::new(Budget::new(4 << 20))),
        }
    }

    fn threads(self) -> NonZeroUsize {
        NonZeroUsize::new(match self {
            Self::Plain => 1,
            Self::Spread => 4,
        })
        .unwrap()
    }

    fn settings(self) -> Settings {
        match self {
            Self::Plain => Settings::default(),
            Self::Spread => Settings {
                chunk_entries: 64,
                batch_entries: 7,
                prefetch: false,
                alternate: true,
            },
        }
    }
}

/// `PageRank` of a graph's lists, to convergence, as `f64`s.
fn ranks(g: &G, weighted: bool, personalize: Option<&[u32]>) -> Vec<f64> {
    let memory = Memory::unlimited();
    let w = |l: &Lists| weighted.then_some(&l.weight[..]).map(<[f64]>::to_vec);
    let (w_out, w_in) = (w(&g.out), w(&g.inn));
    EdgeMap::with_pair(
        &g.out.csr(),
        &g.inn.csr(),
        &memory,
        Settings::default(),
        |po, pi| {
            let s = strength(&po, w_out.as_deref(), g.directed, &memory).unwrap();
            let graph = PullLists {
                lists: &pi,
                weights: w_in.as_deref(),
                directed: g.directed,
            };
            let p = PageRank {
                tol: 1e-15,
                max_iter: 2000,
                personalize,
                ..PageRank::default()
            };
            let r =
                pagerank::pagerank::<_, f64>(&graph, s.as_slice().unwrap(), &p, &memory).unwrap();
            assert!(r.change < 1e-15, "converged: {r:?}");
            r.values.iter().copied().collect()
        },
    )
    .unwrap()
}

/// Equal within `tol` at every node: ranks sum to 1, so an absolute bound.
fn close(a: &[f64], b: &[f64], tol: f64) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

/// The probe of `docs/spec/graph-semantics.md` § 5.6: the triangle 0-1-2 with a loop at
/// 0, undirected (`A[0][0] = 2w`) and with the loop's weight 3; and the directed 3-cycle
/// with a loop at 0.
#[test]
fn pagerank_probe_values_with_a_kept_loop() {
    let tri = |directed, loop_w| {
        G::new(
            3,
            directed,
            vec![(0, 0, loop_w), (0, 1, 1.0), (1, 2, 1.0), (2, 0, 1.0)],
        )
    };
    let got = ranks(&tri(false, 1.0), false, None);
    assert!(close(&got, &[0.475, 0.2625, 0.2625], 1e-12), "{got:?}");
    let got = ranks(&tri(false, 3.0), true, None);
    assert!(
        close(&got, &[38.0 / 63.0, 25.0 / 126.0, 25.0 / 126.0], 1e-12),
        "{got:?}"
    );
    let got = ranks(&tri(true, 1.0), false, None);
    assert!(
        close(&got, &[0.480_056, 0.254_024, 0.265_920], 1e-5),
        "{got:?}"
    );
}

/// Renaming the nodes renames the results: exactly for distances, which do not depend
/// on summation order, and within rounding for the power iterations.
#[test]
fn results_follow_a_relabelling() {
    for directed in [false, true] {
        let g = G::random(500, 2500, 9, directed);
        let perm = SplitMix64::new(3).permutation(g.n);
        let h = g.relabel(&perm);
        let renamed = |x: &[f64]| {
            (0..g.n as usize)
                .map(|v| x[perm[v] as usize])
                .collect::<Vec<_>>()
        };
        let seeds_h: Vec<u32> = [3, 4].iter().map(|&s| perm[s as usize]).collect();
        for weighted in [false, true] {
            let a = ranks(&g, weighted, Some(&[3, 4]));
            let b = renamed(&ranks(&h, weighted, Some(&seeds_h)));
            assert!(close(&a, &b, 1e-12), "pagerank, directed {directed}");
        }
        let (a, b) = (eigen(&g, Read::Plain), renamed(&eigen(&h, Read::Spread)));
        assert!(close(&a, &b, 1e-9), "eigenvector, directed {directed}");
        let s = 5;
        let (ta, tb) = (
            traversals(&g, s, Read::Plain),
            traversals(&h, perm[s as usize], Read::Spread),
        );
        for v in 0..g.n as usize {
            let w = perm[v] as usize;
            assert_eq!(ta.depth[v], tb.depth[w], "bfs, node {v}");
            assert_eq!(ta.sssp[v].to_bits(), tb.sssp[w].to_bits(), "sssp, node {v}");
        }
    }
}

/// On a disjoint union, `PageRank` seeded inside one part is that part's own `PageRank`
/// and 0 on the other (the dangling mass follows the seeds), and a traversal stays in
/// its part.
#[test]
fn results_on_a_disjoint_union() {
    for directed in [false, true] {
        let (a, b) = (
            G::random(300, 1200, 1, directed),
            G::random(200, 900, 2, directed),
        );
        let u = a.union(&b);
        for weighted in [false, true] {
            let alone = ranks(&a, weighted, Some(&[0, 7]));
            let joint = ranks(&u, weighted, Some(&[0, 7]));
            assert!(close(&joint[..300], &alone, 1e-12), "directed {directed}");
            // The other part's start decays by α per iteration, to the stopping rule.
            assert!(joint[300..].iter().all(|&x| x < 1e-12));
        }
        let (ta, tu) = (
            traversals(&a, 4, Read::Plain),
            traversals(&u, 4, Read::Spread),
        );
        assert_eq!(tu.depth[..300], ta.depth[..]);
        assert!(tu.depth[300..].iter().all(|&d| d == UNREACHED));
        assert_eq!(
            tu.sssp[..300]
                .iter()
                .map(|d| d.to_bits())
                .collect::<Vec<_>>(),
            ta.sssp.iter().map(|d| d.to_bits()).collect::<Vec<_>>()
        );
    }
}

fn eigen(g: &G, read: Read) -> Vec<f64> {
    fn on<S: Source>(g: &G, inn: &S, read: Read) -> Vec<f64> {
        let memory = read.memory();
        EdgeMap::with(inn, &memory, read.settings(), |pi| {
            let graph = PullLists {
                lists: &pi,
                weights: Some(&g.inn.weight),
                directed: g.directed,
            };
            let p = Eigenvector {
                tol: 1e-15,
                max_iter: 20_000,
            };
            par::with_threads(read.threads(), || {
                let r = eigenvector(&graph, &p, &memory).unwrap();
                r.values.iter().copied().collect()
            })
            .unwrap()
        })
    }
    match read {
        Read::Plain => on(g, &g.inn.csr(), read),
        Read::Spread => on(g, &Stream::new(&g.inn).source(), read),
    }
}

struct Traversals {
    depth: Vec<u32>,
    sssp: Vec<f64>,
}

fn traversals(g: &G, source: u32, read: Read) -> Traversals {
    fn on<S: Source>(g: &G, (out, inn): (&S, &S), source: u32, read: Read) -> Traversals {
        let memory = read.memory();
        EdgeMap::with_pair(out, inn, &memory, read.settings(), |po, pi| {
            par::with_threads(read.threads(), || {
                let hops = bfs(&po, Some(&pi), source, &Bfs::default(), &memory).unwrap();
                let d = sssp(&po, &g.out.weight, source, &Sssp::default(), &memory).unwrap();
                Traversals {
                    depth: values(hops.distance),
                    sssp: (0..g.n)
                        .map(|v| d.get(v).unwrap_or(f64::INFINITY))
                        .collect(),
                }
            })
            .unwrap()
        })
        .unwrap()
    }
    match read {
        Read::Plain => on(g, (&g.out.csr(), &g.inn.csr()), source, read),
        Read::Spread => {
            let (out, inn) = (Stream::new(&g.out), Stream::new(&g.inn));
            on(g, (&out.source(), &inn.source()), source, read)
        }
    }
}

/// Dijkstra over the out-lists, adding costs from the source as the kernel does.
fn dijkstra(l: &Lists, n: u32, source: u32) -> Vec<f64> {
    let mut dist = vec![f64::INFINITY; n as usize];
    dist[source as usize] = 0.0;
    let mut heap = BinaryHeap::from([Reverse((0_u64, source))]);
    while let Some(Reverse((bits, u))) = heap.pop() {
        let d = f64::from_bits(bits);
        if d > dist[u as usize] {
            continue;
        }
        let r = l.offsets[u as usize] as usize..l.offsets[u as usize + 1] as usize;
        for (&v, &c) in l.targets[r.clone()].iter().zip(&l.weight[r]) {
            let nd = d + c;
            if nd < dist[v as usize] {
                dist[v as usize] = nd;
                heap.push(Reverse((nd.to_bits(), v)));
            }
        }
    }
    dist
}

/// SSSP equals Dijkstra bit for bit, whatever the bucket width, with and without bucket
/// fusion's reach (a width far below every cost leaves nothing to fuse).
#[test]
fn sssp_equals_dijkstra_for_every_bucket_width() {
    for directed in [false, true] {
        let g = G::random(2000, 9000, 4, directed);
        let want = dijkstra(&g.out, g.n, 0);
        let memory = Memory::unlimited();
        EdgeMap::with(&g.out.csr(), &memory, Settings::default(), |plan| {
            let rule = sssp::delta(&plan, &g.out.weight);
            assert!(rule > 0.0 && rule.is_finite());
            for width in [None, Some(1e-12), Some(rule / 8.0), Some(1e12)] {
                let p = Sssp { delta: width };
                let d = sssp(&plan, &g.out.weight, 0, &p, &memory).unwrap();
                let got: Vec<f64> = (0..g.n)
                    .map(|v| d.get(v).unwrap_or(f64::INFINITY))
                    .collect();
                let bits = |x: &[f64]| x.iter().map(|d| d.to_bits()).collect::<Vec<_>>();
                assert_eq!(
                    bits(&got),
                    bits(&want),
                    "directed {directed}, width {width:?}"
                );
            }
        });
    }
}

/// The level sizes of each source, and each node's summed distance and sources, of a
/// bit-parallel BFS along the in-lists of `g`.
fn multi(g: &G, sources: &[u32], max_hops: Option<u32>, read: Read) -> Multi {
    fn on<S: Source>(inn: &S, sources: &[u32], max_hops: Option<u32>, read: Read) -> Multi {
        let memory = read.memory();
        EdgeMap::with(inn, &memory, read.settings(), |pi| {
            par::with_threads(read.threads(), || {
                let m = multi_bfs(&pi, sources, max_hops, &memory).unwrap();
                let level = |d| (0..sources.len()).map(|k| m.count(d, k).unwrap()).collect();
                assert_eq!(m.count(m.levels(), 0), None);
                assert_eq!(m.count(0, sources.len()), None);
                Multi {
                    levels: (0..m.levels()).map(level).collect(),
                    distance_sum: m.distance_sum.iter().copied().collect(),
                    reached: m.reached.iter().copied().collect(),
                }
            })
            .unwrap()
        })
    }
    match read {
        Read::Plain => on(&g.inn.csr(), sources, max_hops, read),
        Read::Spread => on(&Stream::new(&g.inn).source(), sources, max_hops, read),
    }
}

struct Multi {
    levels: Vec<Vec<u64>>,
    distance_sum: Vec<u64>,
    reached: Vec<u32>,
}

/// Bit-parallel BFS from 70 sources (two batches, one source twice), read spread,
/// equals 70 BFS runs read plain: the level sizes of each source, and each node's summed
/// distance and sources.
#[test]
fn multi_source_bfs_equals_one_bfs_per_source() {
    for directed in [false, true] {
        let g = G::random(1500, 5000, 8, directed);
        let mut sources: Vec<u32> = (0..70).map(|k| k * 13 % g.n).collect();
        sources[69] = sources[3];
        assert!(sources.len() > BATCH);
        let all = multi(&g, &sources, None, Read::Spread);
        let mut sum = vec![0_u64; g.n as usize];
        let mut reached = vec![0_u32; g.n as usize];
        for (k, &s) in sources.iter().enumerate() {
            let depth = traversals(&g, s, Read::Plain).depth;
            let mut levels = vec![0; all.levels.len()];
            for (v, d) in depth.into_iter().enumerate() {
                if d != UNREACHED {
                    levels[d as usize] += 1;
                    sum[v] += u64::from(d);
                    reached[v] += 1;
                }
            }
            for (d, count) in levels.into_iter().enumerate() {
                assert_eq!(all.levels[d][k], count, "source {k}, level {d}");
            }
        }
        assert_eq!(all.distance_sum, sum);
        assert_eq!(all.reached, reached);
        let two = multi(&g, &sources, Some(2), Read::Spread);
        assert_eq!(two.levels[..], all.levels[..3]);
    }
}

/// BFS without in-lists (top-down only) equals direction-optimizing BFS; `max_hops`
/// cuts the distances; parents follow the rule of `docs/api-sketch.md`
/// § 2.12.
#[test]
fn bfs_variants_agree() {
    for directed in [false, true] {
        let g = G::random(4000, 30_000, 6, directed);
        let memory = Memory::unlimited();
        EdgeMap::with_pair(
            &g.out.csr(),
            &g.inn.csr(),
            &memory,
            Settings::default(),
            |po, pi| {
                let p = Bfs {
                    parents: true,
                    ..Bfs::default()
                };
                let full = bfs(&po, Some(&pi), 0, &p, &memory).unwrap();
                let push = bfs(&po, None, 0, &p, &memory).unwrap();
                let (depth, parent) = (values(full.distance), values(full.parent.unwrap()));
                assert_eq!(values(push.distance), depth);
                assert_eq!(values(push.parent.unwrap()), parent);
                for v in 0..g.n as usize {
                    let r = g.inn.offsets[v] as usize..g.inn.offsets[v + 1] as usize;
                    let want = match depth[v] {
                        0 | UNREACHED => UNREACHED,
                        d => g.inn.targets[r]
                            .iter()
                            .copied()
                            .filter(|&u| depth[u as usize] == d - 1)
                            .min()
                            .unwrap(),
                    };
                    assert_eq!(parent[v], want, "node {v}");
                }
                let cut = Bfs {
                    max_hops: Some(2),
                    parents: false,
                };
                let near = bfs(&po, Some(&pi), 0, &cut, &memory).unwrap();
                let want: Vec<u32> = depth
                    .iter()
                    .map(|&d| if d <= 2 { d } else { UNREACHED })
                    .collect();
                assert_eq!(values(near.distance), want);
            },
        )
        .unwrap();
    }
}

/// A top-down step keeps the smallest frontier node with an edge to a node, whichever
/// claim lands first. The source reaches `0 < i <= N`; node `N + 1 + j` is reached from
/// `H - j` and `H + 1 + j`, `H = N / 2`. Pushing on several workers, the second half of
/// the frontier starts on another worker while the first half runs, so the larger of
/// the two nodes with an edge to `N + 1 + j` often claims it first.
#[test]
fn bfs_parents_do_not_depend_on_which_claim_lands_first() {
    const N: u32 = 40_000;
    const H: u32 = N / 2;
    let mut offsets = vec![0_u64, u64::from(N)];
    let mut targets: Vec<u32> = (1..=N).collect();
    for i in 1..=N {
        let j = if i <= H { H - i } else { i - H - 1 };
        targets.push(N + 1 + j);
        offsets.push(targets.len() as u64);
    }
    offsets.extend(std::iter::repeat_n(targets.len() as u64, H as usize));
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    let p = Bfs {
        parents: true,
        ..Bfs::default()
    };
    // Repeated, so that some search runs while the workers are awake at once.
    for threads in [1, 4, 4, 4, 4, 16, 16, 16, 16] {
        par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                for _ in 0..8 {
                    let parent = bfs(&plan, None, 0, &p, &memory).unwrap().parent.unwrap();
                    let wrong = (0..H).filter(|&j| parent[(N + 1 + j) as usize] != H - j);
                    assert_eq!(wrong.count(), 0, "{threads} threads");
                }
            });
        })
        .unwrap();
    }
}

/// A call, what it returned, and whether its error is the one it must be.
type Refusal = (String, Result<(), Error>, fn(&Error) -> bool);

/// Bad weights and arguments are refused before any work.
#[test]
fn bad_weights_and_arguments_are_refused() {
    let weight = |e: &Error| matches!(e, Error::Weight { entry: 17, .. });
    let argument = |e: &Error| matches!(e, Error::Argument(_));
    let invalid = |e: &Error| matches!(e, Error::Invalid(_));
    let g = G::random(50, 200, 3, true);
    let memory = Memory::unlimited();
    let csr = g.out.csr();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let unweighted = PullLists {
            lists: &plan,
            weights: None,
            directed: true,
        };
        let s = vec![1.0; 50];
        let rank = |weights: Option<&[f64]>, s: &[f64], p: &PageRank<'_>| {
            let g = PullLists {
                lists: &plan,
                weights,
                directed: true,
            };
            pagerank::pagerank::<_, f64>(&g, s, p, &memory).map(drop)
        };
        let mut cases: Vec<Refusal> = Vec::new();
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            let mut w = g.out.weight.clone();
            w[17] = bad;
            let strength = strength(&plan, Some(&w), true, &memory).map(drop);
            let pr = rank(Some(&w), &s, &PageRank::default());
            let sssp = sssp(&plan, &w, 0, &Sssp::default(), &memory).map(drop);
            cases.push((format!("strength, weight {bad}"), strength, weight));
            cases.push((format!("pagerank, weight {bad}"), pr, weight));
            cases.push((format!("sssp, weight {bad}"), sssp, weight));
        }
        for seeds in [&[][..], &[50]] {
            let p = PageRank {
                personalize: Some(seeds),
                ..PageRank::default()
            };
            cases.push((
                format!("pagerank, seeds {seeds:?}"),
                rank(None, &s, &p),
                argument,
            ));
        }
        for tol in [f64::NAN, -1e-9] {
            let p = PageRank {
                tol,
                ..PageRank::default()
            };
            let e = Eigenvector { tol, max_iter: 10 };
            let eigen = eigenvector(&unweighted, &e, &memory).map(drop);
            cases.push((format!("pagerank, tol {tol}"), rank(None, &s, &p), argument));
            cases.push((format!("eigenvector, tol {tol}"), eigen, argument));
        }
        let fewer = rank(None, &s[..49], &PageRank::default());
        let bfs = bfs(&plan, None, 50, &Bfs::default(), &memory).map(drop);
        let multi = multi_bfs(&plan, &[0, 50], None, &memory).map(drop);
        let short = sssp(&plan, &g.out.weight[1..], 0, &Sssp::default(), &memory).map(drop);
        cases.push(("pagerank, 49 strengths".into(), fewer, invalid));
        cases.push(("bfs from node 50".into(), bfs, argument));
        cases.push(("multi-source bfs from node 50".into(), multi, argument));
        cases.push(("sssp, one cost short".into(), short, invalid));
        for (what, got, refused) in cases {
            let e = got.expect_err(&what);
            assert!(refused(&e), "{what}: {e}");
        }
    });
}

/// In-lists with another number of entries than the out-lists are not the same graph's.
#[test]
fn bfs_refuses_in_lists_of_another_graph() {
    let (a, b) = (G::random(50, 200, 3, true), G::random(50, 300, 4, true));
    let memory = Memory::unlimited();
    let (out, inn) = (a.out.csr(), b.inn.csr());
    EdgeMap::with_pair(&out, &inn, &memory, Settings::default(), |po, pi| {
        let e = bfs(&po, Some(&pi), 0, &Bfs::default(), &memory).unwrap_err();
        assert!(matches!(e, Error::Invalid(_)), "{e}");
    })
    .unwrap();
}

/// `PageRank` with state `F` of the directed graph `0→1 (w), 0→2 (w), 1→2 (u), 2→0 (1)`.
fn cycle<F: Real>(w: f64, u: f64) -> Result<Vec<f64>, Error> {
    let g = G::new(3, true, vec![(0, 1, w), (0, 2, w), (1, 2, u), (2, 0, 1.0)]);
    let memory = Memory::unlimited();
    let (out, inn) = (g.out.csr(), g.inn.csr());
    EdgeMap::with_pair(&out, &inn, &memory, Settings::default(), |po, pi| {
        let s = strength(&po, Some(&g.out.weight), true, &memory)?;
        let graph = PullLists {
            lists: &pi,
            weights: Some(&g.inn.weight),
            directed: true,
        };
        let p = PageRank {
            tol: 1e-13,
            max_iter: 1000,
            ..PageRank::default()
        };
        let r = pagerank::pagerank::<_, F>(&graph, s.as_slice().unwrap(), &p, &memory)?;
        Ok(r.values.iter().map(|x| x.to_f64()).collect())
    })
    .unwrap()
}

/// Weights that are finite and positive but whose strengths or contributions leave the
/// state's range are scaled by one power of two: the ranks are those of `w = 1`, since
/// node 0 splits its rank evenly whatever `w`. A column no power of two can fit is
/// refused.
#[test]
fn extreme_weights_are_rescaled_or_refused() {
    let want = cycle::<f64>(1.0, 1.0).unwrap();
    for w in [1e39, 1e-40] {
        let got = cycle::<f32>(w, 1.0).unwrap();
        assert!(close(&got, &want, 1e-6), "f32, w = {w}: {got:?}");
    }
    for w in [1e-310, 1e308] {
        let got = cycle::<f64>(w, 1.0).unwrap();
        assert!(close(&got, &want, 1e-12), "f64, w = {w}: {got:?}");
    }
    for (w, u) in [(1e-300, 1.0), (5e-324, 1e308)] {
        let refused = cycle::<f32>(w, u);
        assert!(matches!(refused, Err(Error::Spread)), "{refused:?}");
    }
    let refused = cycle::<f64>(5e-324, 1e308);
    assert!(matches!(refused, Err(Error::Spread)), "{refused:?}");
}

/// `tol = 0` (no change computed, the ranks kept after the last iteration only) gives
/// the bits of a `tol` that never stops early, after the same iterations, and not those
/// of one iteration fewer.
#[test]
fn fixed_iterations_keep_the_last_iterate() {
    let g = G::random(400, 2000, 12, true);
    let memory = Memory::unlimited();
    let run = |tol: f64, max_iter: u32| -> Vec<u64> {
        EdgeMap::with_pair(
            &g.out.csr(),
            &g.inn.csr(),
            &memory,
            Settings::default(),
            |po, pi| {
                let s = strength(&po, Some(&g.out.weight), true, &memory).unwrap();
                let graph = PullLists {
                    lists: &pi,
                    weights: Some(&g.inn.weight),
                    directed: true,
                };
                let p = PageRank {
                    tol,
                    max_iter,
                    ..PageRank::default()
                };
                let r = pagerank::pagerank::<_, f64>(&graph, s.as_slice().unwrap(), &p, &memory)
                    .unwrap();
                assert_eq!(r.iterations, max_iter);
                r.values.iter().map(|x| x.to_bits()).collect()
            },
        )
        .unwrap()
    };
    let fixed = run(0.0, 12);
    assert_eq!(fixed, run(1e-300, 12));
    assert_ne!(fixed, run(0.0, 11));
}

/// A graph without edges: every node `1/n`, after one iteration as after many.
#[test]
fn pagerank_without_edges_is_uniform_or_its_seeds() {
    let g = G::new(4, true, Vec::new());
    assert_eq!(ranks(&g, false, None), vec![0.25; 4]);
    let seeded = ranks(&g, false, Some(&[2]));
    assert_eq!(seeded, vec![0.0, 0.0, 1.0, 0.0]);
}
