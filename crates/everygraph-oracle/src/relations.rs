// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Metamorphic relations: the kernel runs
//! again on a transformed graph, or from another source, and the two answers must relate
//! as the relation says. A relation needs no reference answer, so it also checks graphs
//! that no reference reaches (above [`crate::corpus::PYTHON_MAX_NODES`]).
//!
//! The harness ([`crate::plugin::run`]) applies every relation to every kernel it covers,
//! under one configuration of each source (storage and regime) the plug-in declares.
//! `π` is a fixed pseudo-random permutation of the node ids; `V1` is the half of the ids
//! that holds the source (the lower half for kernels without a source).
//!
//! | Relation | Run on | Kernels | Expected |
//! |---|---|---|---|
//! | `relabel` | `π(G)` | all but adjacency | `out'(π v) = out(v)`; partitions equal as partitions |
//! | `union` | `G ⊔ π(G)`, the copy on ids `n..2n` | degrees, components, BFS, SSSP, core numbers, triangles, clustering, transitivity, PageRank, ingest report | `G`'s answer on both parts (unreachable in the copy for BFS and SSSP); PageRank `x / 2` on both parts, or `x` and 0 when personalized; totals doubled |
//! | `cut` | `G[V1]`, every node kept | degrees, core numbers, triangles, components, BFS, SSSP | on `V1`: counts not larger, distances not smaller, classes inside `G`'s classes; outside `V1`: 0, unreachable, alone |
//! | `reverse` | every row reversed | undirected: all; directed: those of the undirected projection, SCC, in- and out-degree swapped | equal |
//! | `scale` | every weight × 2^5 (1 where there is no weight column) | SSSP, weighted PageRank, modularity and eigenvector centrality | distances × 2^5, the rest equal |
//! | `zero-arc` | a row `s → v` of weight 0, `v` not a neighbour of the source `s` | BFS, SSSP | `d'(v)` = 1 (BFS) or 0 (SSSP), `d' ≤ d` everywhere |
//! | `reroot` | the same graph, from `t`, the farthest node from `s` | BFS, SSSP | `d_s(x) ≤ d_s(t) + d_t(x)`, `d_t(x) ≤ d_t(s) + d_s(x)`; undirected: `d_t(s) = d_s(t)` |
//! | `diagonal` | a kept loop of weight 1 at every node, the input's loops removed | eigenvector centrality | equal: `A + cI` has the eigenvectors of `A` |
//! | `summed` | the same rows, those of a pair summed into one edge, or kept as events when they were summed | all but SSSP and the ingest report | equal |
//! | `undirected` | the rows of a directed graph read as undirected | those of the undirected projection | equal |
//!
//! Integers, labels and counts are compared exactly, reals with the kernel's tolerance
//! ([`crate::compare`]): a relation is not a claim of bit identity.

use serde_json::json;

use crate::compare::{canonical_labels, compare, tolerance};
use crate::graph::{Duplicates, Graph, SelfLoops};
use crate::ix;
use crate::kernel::{Kernel, Output};
use crate::projection::Projection;
use crate::rng::SplitMix64;

/// A metamorphic relation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Relation {
    /// Relabel the nodes by `π`.
    Relabel,
    /// The disjoint union with a relabelled copy.
    Union,
    /// The subgraph induced by half of the nodes.
    Cut,
    /// Every row reversed.
    Reverse,
    /// Every weight scaled by a power of two.
    Scale,
    /// An arc of weight 0 from the source.
    ZeroArc,
    /// Distances from another source.
    Reroot,
    /// A loop of the same weight at every node (eigenvector centrality).
    Diagonal,
    /// The repeated rows summed into one edge, or kept as events when they were summed.
    Summed,
    /// The rows of a directed graph read as undirected.
    Undirected,
}

/// The factor of [`Relation::Scale`]: a power of two, so that scaled sums are exact.
pub const SCALE: f64 = 32.0;

/// Checks the answer on a transformed case.
type Check = Box<dyn Fn(&Output) -> Result<(), String>>;

/// A transformed case: what to run, and how to check its answer.
pub struct Derived {
    /// The transformed graph; `None` when the relation runs on the same graph.
    pub graph: Option<Graph>,
    /// The kernel to run on it.
    pub kernel: Kernel,
    check: Check,
}

impl std::fmt::Debug for Derived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Derived")
            .field("graph", &self.graph.as_ref().map(|g| &g.name))
            .field("kernel", &self.kernel)
            .finish_non_exhaustive()
    }
}

impl Derived {
    /// Checks the answer on the transformed case.
    ///
    /// # Errors
    ///
    /// How the answer breaks the relation.
    pub fn check(&self, got: &Output) -> Result<(), String> {
        (self.check)(got)
    }
}

impl Relation {
    /// Every relation.
    pub const ALL: [Self; 10] = [
        Self::Relabel,
        Self::Union,
        Self::Cut,
        Self::Reverse,
        Self::Scale,
        Self::ZeroArc,
        Self::Reroot,
        Self::Diagonal,
        Self::Summed,
        Self::Undirected,
    ];

    /// The name in reports.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Relabel => "relabel",
            Self::Union => "union",
            Self::Cut => "cut",
            Self::Reverse => "reverse",
            Self::Scale => "scale",
            Self::ZeroArc => "zero-arc",
            Self::Reroot => "reroot",
            Self::Diagonal => "diagonal",
            Self::Summed => "summed",
            Self::Undirected => "undirected",
        }
    }

    /// The case this relation derives from `kernel`'s answer `out` on `g`, or `None` when
    /// the relation says nothing about this kernel on this graph.
    #[must_use]
    pub fn derive(
        self,
        g: &Graph,
        p: &Projection,
        kernel: &Kernel,
        out: &Output,
    ) -> Option<Derived> {
        if output_len(out).is_some_and(|len| len != p.len()) {
            return None; // A shape error, reported by the invariants.
        }
        match self {
            Self::Relabel => relabel(g, kernel, out),
            Self::Union => union(g, kernel, out),
            Self::Cut => cut(g, kernel, out),
            Self::Reverse => reverse(g, kernel, out),
            Self::Scale => scale(g, kernel, out),
            Self::ZeroArc => zero_arc(g, p, kernel, out),
            Self::Reroot => reroot(p, kernel, out),
            Self::Diagonal => diagonal(g, kernel, out),
            Self::Summed => same_on(summed(g)?, kernel, out, |k| {
                !matches!(k, Kernel::IngestReport | Kernel::Sssp { .. })
            }),
            Self::Undirected => same_on(undirected(g)?, kernel, out, ignores_direction),
        }
    }
}

/// `g` with its repeated rows summed into one edge, or with every row an event when `g`
/// sums them; `None` when it drops them.
///
/// The two are one analytic graph for every operation on pairs
/// (`docs/spec/graph-semantics.md` § 2.4): a pair weighs the number of its rows, or the sum
/// of their weights, under both. The exceptions are those of § 2.4 alone: windows, a path's
/// cost (the smallest event weight, or the stored sum) and the counts of events.
#[must_use]
pub fn summed(g: &Graph) -> Option<Graph> {
    let duplicates = match g.semantics.duplicates {
        Duplicates::Events => Duplicates::Sum,
        Duplicates::Sum => Duplicates::Events,
        Duplicates::Collapse => return None,
    };
    let mut h = renamed(g, "summed");
    h.semantics.duplicates = duplicates;
    Some(h)
}

/// The rows of the directed graph `g` read as undirected; `None` when it is undirected, or
/// when it drops repeated rows, since two opposite rows are then one pair more in one
/// reading and a repeated row in the other (`docs/spec/graph-semantics.md` § 2.3).
///
/// An operation that ignores the direction gives the same result on both: it reads the
/// undirected projection, where a pair weighs `w(u, v) + w(v, u)` (§ 3). The two weights are
/// rounded before they are added, so the results are equal to the bit only where every sum of
/// weights is exact, as with counts and multiples of 1/4.
#[must_use]
pub fn undirected(g: &Graph) -> Option<Graph> {
    if !g.directed || g.semantics.duplicates == Duplicates::Collapse {
        return None;
    }
    let mut h = renamed(g, "undirected");
    h.directed = false;
    Some(h)
}

/// The kernels that read the undirected projection of a directed graph
/// (`docs/spec/graph-semantics.md` § 6).
const fn ignores_direction(kernel: &Kernel) -> bool {
    matches!(
        kernel,
        Kernel::Degree
            | Kernel::Wcc
            | Kernel::CoreNumber
            | Kernel::Triangles
            | Kernel::TriangleTotal
            | Kernel::Clustering
            | Kernel::Transitivity
            | Kernel::Modularity { .. }
            | Kernel::Quotient
    )
}

/// `kernel` run on `h`, whose answer must be `out`, when it `applies`.
fn same_on(
    h: Graph,
    kernel: &Kernel,
    out: &Output,
    applies: impl Fn(&Kernel) -> bool,
) -> Option<Derived> {
    applies(kernel).then(|| Derived {
        check: equal(kernel.clone(), h.n, out.clone()),
        kernel: kernel.clone(),
        graph: Some(h),
    })
}

/// Length of a per-node output; `None` for any other shape.
fn output_len(out: &Output) -> Option<usize> {
    match out {
        Output::Ints(x) => Some(x.len()),
        Output::Reals(x) => Some(x.len()),
        Output::Labels(x) => Some(x.len()),
        _ => None,
    }
}

fn u32_of(x: usize) -> u32 {
    u32::try_from(x).expect("u32 node ids")
}

/// `g` under a new name, with a provenance that says where it came from.
fn renamed(g: &Graph, tag: &str) -> Graph {
    let mut h = g.clone();
    h.name = format!("{}~{tag}", g.name);
    h.provenance = json!({ "relation": tag, "of": g.name });
    h
}

/// A fixed pseudo-random permutation of `0..n`.
fn permutation(n: u32) -> Vec<u32> {
    let mut pi: Vec<u32> = (0..n).collect();
    let mut rng = SplitMix64::new(0x5EED_0000_0000_0001 ^ u64::from(n));
    for i in (1..pi.len()).rev() {
        pi.swap(i, ix(rng.below_u32(u32_of(i + 1))));
    }
    pi
}

/// Checks `got` against `want` with the comparator of `kernel` on `n` nodes.
fn equal(kernel: Kernel, n: u32, want: Output) -> Check {
    Box::new(move |got| compare(&kernel, n, got, &want))
}

/// `out` with node `v`'s value moved to `at(v)`, in an output of `len` nodes.
fn moved(out: &Output, len: usize, at: impl Fn(usize) -> usize) -> Output {
    match out {
        Output::Ints(x) => {
            let mut y = vec![None; len];
            for (v, &a) in x.iter().enumerate() {
                y[at(v)] = a;
            }
            Output::Ints(y)
        }
        Output::Reals(x) => {
            let mut y = vec![None; len];
            for (v, &a) in x.iter().enumerate() {
                y[at(v)] = a;
            }
            Output::Reals(y)
        }
        Output::Labels(x) => {
            let mut y = vec![0; len];
            for (v, &a) in x.iter().enumerate() {
                y[at(v)] = a;
            }
            Output::Labels(y)
        }
        other => other.clone(),
    }
}

fn relabel(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    if matches!(
        kernel,
        Kernel::Adjacency | Kernel::CommonNeighbors { .. } | Kernel::EdgesBetween { .. }
    ) {
        return None;
    }
    let pi = permutation(g.n);
    let at = |v: u32| pi[ix(v)];
    let mut h = renamed(g, "relabel");
    h.src = g.src.iter().map(|&v| at(v)).collect();
    h.dst = g.dst.iter().map(|&v| at(v)).collect();
    if let Some(part) = &g.partition {
        let mut moved_part = vec![0; part.len()];
        for (v, &c) in part.iter().enumerate() {
            moved_part[ix(pi[v])] = c;
        }
        h.partition = Some(moved_part);
    }
    let k = match kernel {
        Kernel::HasEdge { node } => Kernel::HasEdge { node: at(*node) },
        Kernel::Bfs { source } => Kernel::Bfs {
            source: at(*source),
        },
        Kernel::Sssp { source } => Kernel::Sssp {
            source: at(*source),
        },
        Kernel::PageRank {
            damping,
            weighted,
            personalize,
        } => {
            let mut seeds: Vec<u32> = personalize.iter().map(|&s| at(s)).collect();
            seeds.sort_unstable();
            Kernel::PageRank {
                damping: *damping,
                weighted: *weighted,
                personalize: seeds,
            }
        }
        other => other.clone(),
    };
    let want = moved(out, ix(g.n), |v| ix(pi[v]));
    Some(Derived {
        graph: Some(h),
        check: equal(k.clone(), g.n, want),
        kernel: k,
    })
}

fn union(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let applies = matches!(
        kernel,
        Kernel::Degree
            | Kernel::DegreeOut
            | Kernel::DegreeIn
            | Kernel::Wcc
            | Kernel::Scc
            | Kernel::Bfs { .. }
            | Kernel::Sssp { .. }
            | Kernel::CoreNumber
            | Kernel::Triangles
            | Kernel::TriangleTotal
            | Kernel::Clustering
            | Kernel::Transitivity
            | Kernel::PageRank { .. }
            | Kernel::IngestReport
    );
    if !applies || g.n == 0 || g.n > u32::MAX / 2 {
        return None;
    }
    let n = ix(g.n);
    let pi = permutation(g.n);
    let copy = |v: u32| g.n + pi[ix(v)];
    let mut h = renamed(g, "union");
    h.n = 2 * g.n;
    h.src.extend(g.src.iter().map(|&v| copy(v)));
    h.dst.extend(g.dst.iter().map(|&v| copy(v)));
    if let Some(w) = &mut h.weight {
        w.extend_from_within(..);
    }
    if let Some(t) = &mut h.time {
        t.extend_from_within(..);
    }
    if let Some(part) = &mut h.partition {
        let next = part.iter().max().map_or(0, |&c| c + 1);
        let mut second = vec![0; n];
        for (v, &c) in part.iter().enumerate() {
            second[ix(pi[v])] = next + c;
        }
        part.extend(second);
    }
    // Reals on both parts: `first(x)` on G, `second(x)` on the copy.
    type Map<'a> = &'a dyn Fn(Option<f64>) -> Option<f64>;
    let both = |x: &Output, first: Map<'_>, second: Map<'_>| match x {
        Output::Reals(x) => {
            let mut y = vec![None; 2 * n];
            for (v, &a) in x.iter().enumerate() {
                y[v] = first(a);
                y[n + ix(pi[v])] = second(a);
            }
            Output::Reals(y)
        }
        x => x.clone(),
    };
    let want = match (kernel, out) {
        (Kernel::PageRank { personalize, .. }, x) if personalize.is_empty() => {
            both(x, &|a| a.map(|a| a / 2.0), &|a| a.map(|a| a / 2.0))
        }
        // Teleport and dangling mass go to the seeds, all in the first part.
        (Kernel::PageRank { .. }, x) => both(x, &|a| a, &|_| Some(0.0)),
        (Kernel::Bfs { .. }, Output::Ints(x)) => Output::Ints(
            x.iter()
                .copied()
                .chain(std::iter::repeat_n(None, n))
                .collect(),
        ),
        (Kernel::Sssp { .. }, x) => both(x, &|a| a, &|_| None),
        (_, Output::Ints(x)) => {
            let mut y = x.clone();
            y.extend(std::iter::repeat_n(None, n));
            for (v, &a) in x.iter().enumerate() {
                y[n + ix(pi[v])] = a;
            }
            Output::Ints(y)
        }
        (_, Output::Reals(x)) => both(&Output::Reals(x.clone()), &|a| a, &|a| a),
        (_, Output::Labels(x)) => {
            let mut y = x.clone();
            y.extend(std::iter::repeat_n(0, n));
            for (v, &a) in x.iter().enumerate() {
                y[n + ix(pi[v])] = g.n + a;
            }
            Output::Labels(y)
        }
        (_, Output::Count(c)) => Output::Count(2 * c),
        (_, Output::Counts(c)) => {
            Output::Counts(c.iter().map(|(k, v)| (k.clone(), 2 * v)).collect())
        }
        (_, x) => x.clone(),
    };
    Some(Derived {
        graph: Some(h),
        check: equal(kernel.clone(), 2 * g.n, want),
        kernel: kernel.clone(),
    })
}

/// The source of a traversal kernel.
const fn source(kernel: &Kernel) -> Option<u32> {
    match kernel {
        Kernel::Bfs { source } | Kernel::Sssp { source } => Some(*source),
        _ => None,
    }
}

/// A per-node distance as a real: `None` is unreachable.
fn distances(out: &Output) -> Option<Vec<Option<f64>>> {
    match out {
        Output::Ints(x) => Some(x.iter().map(|d| d.map(crate::exact_f64)).collect()),
        Output::Reals(x) => Some(x.clone()),
        _ => None,
    }
}

/// Where `got` breaks a relation: the first few nodes and their count.
fn failures(bad: &[String], what: &str) -> Result<(), String> {
    if bad.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = bad.iter().take(5).map(String::as_str).collect();
    Err(format!("{what}: {} nodes, {}", bad.len(), shown.join("; ")))
}

fn cut(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let applies = matches!(
        kernel,
        Kernel::Degree
            | Kernel::DegreeOut
            | Kernel::DegreeIn
            | Kernel::CoreNumber
            | Kernel::Triangles
            | Kernel::Wcc
            | Kernel::Scc
            | Kernel::Bfs { .. }
            | Kernel::Sssp { .. }
    );
    if !applies || g.n < 2 {
        return None;
    }
    let half = g.n.div_ceil(2);
    let low = source(kernel).is_none_or(|s| s < half);
    let inside = move |v: u32| (v < half) == low;
    let mut h = renamed(g, if low { "cut-low" } else { "cut-high" });
    let keep: Vec<bool> = (0..g.rows())
        .map(|i| inside(g.src[i]) && inside(g.dst[i]))
        .collect();
    let pick =
        |x: &[u32]| -> Vec<u32> { x.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect() };
    h.src = pick(&g.src);
    h.dst = pick(&g.dst);
    if let Some(w) = &g.weight {
        h.weight = Some(w.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect());
    }
    if let Some(t) = &g.time {
        h.time = Some(t.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect());
    }
    let out = out.clone();
    let tol = tolerance(kernel.name());
    let n = g.n;
    let check: Check = match kernel {
        Kernel::Bfs { .. } | Kernel::Sssp { .. } => Box::new(move |got| {
            let (Some(d), Some(e)) = (distances(&out), distances(got)) else {
                return Err(format!("output shape {}", got.shape()));
            };
            let bad: Vec<String> = (0..d.len().min(e.len()))
                .filter(|&v| match (inside(u32_of(v)), d[v], e[v]) {
                    (false, _, x) => x.is_some(),
                    (true, _, None) => false,
                    (true, None, Some(_)) => true,
                    (true, Some(a), Some(b)) => b < a - tol.bound(a, n),
                })
                .map(|v| format!("node {v}: {:?} in G, {:?} in the cut", d[v], e[v]))
                .collect();
            failures(&bad, "distances shrink or the other half is reached")
        }),
        Kernel::Wcc | Kernel::Scc => Box::new(move |got| {
            let (Output::Labels(l), Output::Labels(m)) = (&out, got) else {
                return Err(format!("output shape {}", got.shape()));
            };
            let len = l.len().min(m.len());
            let first = canonical_labels(&m[..len]);
            let mut size = vec![0u32; len];
            for &f in &first {
                size[ix(f)] += 1;
            }
            let bad: Vec<String> = (0..len)
                .filter(|&v| {
                    let f = ix(first[v]);
                    if inside(u32_of(v)) {
                        l[f] != l[v]
                    } else {
                        size[f] != 1
                    }
                })
                .map(|v| format!("node {v}: class {} in the cut, {} in G", m[v], l[v]))
                .collect();
            failures(
                &bad,
                "a class of the cut is not inside one of G, or the other half is joined",
            )
        }),
        _ => Box::new(move |got| {
            let (Output::Ints(a), Output::Ints(b)) = (&out, got) else {
                return Err(format!("output shape {}", got.shape()));
            };
            let bad: Vec<String> = (0..a.len().min(b.len()))
                .filter(|&v| {
                    if inside(u32_of(v)) {
                        b[v].is_none() || b[v] > a[v]
                    } else {
                        b[v] != Some(0)
                    }
                })
                .map(|v| format!("node {v}: {:?} in G, {:?} in the cut", a[v], b[v]))
                .collect();
            failures(&bad, "a count grows, or is not 0 in the other half")
        }),
    };
    Some(Derived {
        graph: Some(h),
        kernel: kernel.clone(),
        check,
    })
}

fn reverse(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let k = match kernel {
        _ if !g.directed => kernel.clone(),
        Kernel::DegreeOut => Kernel::DegreeIn,
        Kernel::DegreeIn => Kernel::DegreeOut,
        Kernel::Degree
        | Kernel::CommonNeighbors { .. }
        | Kernel::Wcc
        | Kernel::Scc
        | Kernel::CoreNumber
        | Kernel::Triangles
        | Kernel::TriangleTotal
        | Kernel::Clustering
        | Kernel::Transitivity
        | Kernel::Modularity { .. }
        | Kernel::Quotient
        | Kernel::IngestReport => kernel.clone(),
        _ => return None,
    };
    let mut h = renamed(g, "reverse");
    std::mem::swap(&mut h.src, &mut h.dst);
    Some(Derived {
        graph: Some(h),
        check: equal(k.clone(), g.n, out.clone()),
        kernel: k,
    })
}

fn scale(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let want = match (kernel, out) {
        (Kernel::Sssp { .. }, Output::Reals(x)) => {
            Output::Reals(x.iter().map(|d| d.map(|d| d * SCALE)).collect())
        }
        (
            Kernel::PageRank { weighted: true, .. }
            | Kernel::Modularity { weighted: true, .. }
            | Kernel::Eigenvector { weighted: true },
            x,
        ) => x.clone(),
        _ => return None,
    };
    let mut h = renamed(g, "scale");
    h.weight = Some(match &g.weight {
        Some(w) => w.iter().map(|w| w * SCALE).collect(),
        None => vec![SCALE; g.rows()],
    });
    Some(Derived {
        graph: Some(h),
        check: equal(kernel.clone(), g.n, want),
        kernel: kernel.clone(),
    })
}

/// The farthest node from the source (smallest id on ties) other than the source.
fn farthest(d: &[Option<f64>], s: usize) -> Option<usize> {
    (0..d.len())
        .filter(|&v| v != s)
        .filter_map(|v| d[v].map(|x| (x, v)))
        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
        .map(|(_, v)| v)
}

/// `d'(x) ≤ d(x)` (with `None` as infinite) for every node, within the tolerance.
fn not_longer(
    d: &[Option<f64>],
    e: &[Option<f64>],
    tol: crate::compare::Tolerance,
    n: u32,
) -> Vec<String> {
    (0..d.len().min(e.len()))
        .filter(|&v| match (d[v], e[v]) {
            (Some(_), None) => true,
            (Some(a), Some(b)) => b > a + tol.bound(a, n),
            (None, _) => false,
        })
        .map(|v| format!("node {v}: {:?}, {:?} with the arc", d[v], e[v]))
        .collect()
}

fn zero_arc(g: &Graph, p: &Projection, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let s = source(kernel)?;
    let d = distances(out)?;
    let si = ix(s);
    if si >= d.len() {
        return None;
    }
    // Not the source and not already its neighbour: unreachable if possible, else the
    // farthest.
    let candidate = |v: usize| v != si && !p.out.has(si, u32_of(v));
    let v = match (0..d.len()).find(|&v| candidate(v) && d[v].is_none()) {
        Some(v) => v,
        None => {
            let open: Vec<Option<f64>> = (0..d.len())
                .map(|v| d[v].filter(|_| candidate(v)))
                .collect();
            farthest(&open, si)?
        }
    };
    let mut h = renamed(g, &format!("zero-arc-{s}-{v}"));
    h.src.push(s);
    h.dst.push(u32_of(v));
    let mut w = g.weight.clone().unwrap_or_else(|| vec![1.0; g.rows()]);
    w.push(0.0);
    h.weight = Some(w);
    if let Some(t) = &mut h.time {
        t.push(0);
    }
    let at_v = if matches!(kernel, Kernel::Bfs { .. }) {
        1.0
    } else {
        0.0
    };
    let tol = tolerance(kernel.name());
    let n = g.n;
    Some(Derived {
        graph: Some(h),
        kernel: kernel.clone(),
        check: Box::new(move |got| {
            let Some(e) = distances(got) else {
                return Err(format!("output shape {}", got.shape()));
            };
            if e.get(v).copied().flatten() != Some(at_v) {
                return Err(format!(
                    "node {v} behind an arc of weight 0 from the source: {:?}, expected {at_v}",
                    e.get(v)
                ));
            }
            failures(&not_longer(&d, &e, tol, n), "an arc made a distance longer")
        }),
    })
}

fn reroot(p: &Projection, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let s = ix(source(kernel)?);
    let ds = distances(out)?;
    let t = farthest(&ds, s)?;
    let k = match kernel {
        Kernel::Bfs { .. } => Kernel::Bfs { source: u32_of(t) },
        _ => Kernel::Sssp { source: u32_of(t) },
    };
    let tol = tolerance(kernel.name());
    let (n, directed) = (p.n, p.directed);
    Some(Derived {
        graph: None,
        kernel: k,
        check: Box::new(move |got| {
            let Some(dt) = distances(got) else {
                return Err(format!("output shape {}", got.shape()));
            };
            if dt.len() != ds.len() || dt[t] != Some(0.0) {
                return Err(format!("the new source {t} is at {:?}", dt.get(t)));
            }
            let st = ds[t].expect("t is reached from s");
            let mut bad = Vec::new();
            for x in 0..ds.len() {
                // d_s(x) ≤ d_s(t) + d_t(x), and the same from t through s.
                if let Some(b) = dt[x] {
                    let via = st + b;
                    if ds[x].is_none_or(|a| a > via + tol.bound(via, n)) {
                        bad.push(format!(
                            "node {x}: d_s = {:?} > d_s(t) + d_t = {via}",
                            ds[x]
                        ));
                    }
                }
                if let (Some(ts), Some(a)) = (dt[s], ds[x]) {
                    let via = ts + a;
                    if dt[x].is_none_or(|b| b > via + tol.bound(via, n)) {
                        bad.push(format!(
                            "node {x}: d_t = {:?} > d_t(s) + d_s = {via}",
                            dt[x]
                        ));
                    }
                }
            }
            if !directed && !dt[s].is_some_and(|ts| tol.close(ts, st, n)) {
                bad.push(format!(
                    "undirected, but d_t(s) = {:?} and d_s(t) = {st}",
                    dt[s]
                ));
            }
            failures(&bad, "the triangle inequality fails")
        }),
    })
}

fn diagonal(g: &Graph, kernel: &Kernel, out: &Output) -> Option<Derived> {
    let has_loops = g.src.iter().zip(&g.dst).any(|(u, v)| u == v);
    if !matches!(kernel, Kernel::Eigenvector { .. })
        || (has_loops && g.semantics.self_loops == SelfLoops::Keep)
    {
        return None;
    }
    let mut h = renamed(g, "diagonal");
    let keep: Vec<bool> = g.src.iter().zip(&g.dst).map(|(u, v)| u != v).collect();
    let pick =
        |x: &[u32]| -> Vec<u32> { x.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect() };
    h.src = pick(&g.src);
    h.dst = pick(&g.dst);
    h.src.extend(0..g.n);
    h.dst.extend(0..g.n);
    if let Some(w) = &g.weight {
        let mut w: Vec<f64> = w.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect();
        w.resize(h.src.len(), 1.0);
        h.weight = Some(w);
    }
    if let Some(t) = &g.time {
        let mut t: Vec<i64> = t.iter().zip(&keep).filter(|e| *e.1).map(|e| *e.0).collect();
        t.resize(h.src.len(), 0);
        h.time = Some(t);
    }
    h.semantics.self_loops = SelfLoops::Keep;
    Some(Derived {
        graph: Some(h),
        check: equal(kernel.clone(), g.n, out.clone()),
        kernel: kernel.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::permutation;

    #[test]
    fn permutation_is_one() {
        for n in [0, 1, 2, 17, 1000] {
            let mut p = permutation(n);
            p.sort_unstable();
            assert_eq!(p, (0..n).collect::<Vec<_>>());
        }
    }
}
