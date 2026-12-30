// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Invariant checkers: properties every correct result has, checked without a reference
//! answer. Each one reads only the analytic graph (counted independently, in
//! [`crate::projection`]) and the result under test.
//!
//! Where a kernel has one, the checks form a certificate, as in LEDA's checkers
//! ("Certifying algorithms", Computer Science Review 5(2), 2011): a witness, derived here
//! from the result in linear time, that proves the result right, not only plausible. A
//! bound in one direction is not enough: ten wrong outputs pass such bounds
//! (`outputs_that_a_bound_accepts_are_rejected`, `tests/all/invariants.rs`).
//!
//! | Invariant | Applies to |
//! |---|---|
//! | `offsets_monotone`, `targets_in_range`, `lists_sorted_unique` | adjacency, common neighbours, edges between two sets |
//! | `edges_of_the_node_add_up` (as many as its degree, with its kept loop) | has edge |
//! | `paths_of_two_edges_add_up` (Σ list lengths = Σ of the degrees of the node's neighbours: each path of two edges from the node, once) | common neighbours |
//! | `ends_in_their_sets` (and an undirected edge in the list of its smaller end) | edges between two sets |
//! | `self_loop_exactly_where_kept` (a node lists itself, once, exactly when it has a kept loop) | adjacency |
//! | `adjacency_symmetric` | adjacency of an undirected graph |
//! | `entries_equal_m` (Σ list lengths = 2m + loops undirected, m + loops directed) | adjacency |
//! | `degree_sum` (Σ degree = 2m + 2·loops, m of the undirected projection; out/in: m + loops) | degrees |
//! | `pagerank_nonnegative`, `pagerank_sums_to_one` (kept loops included) | PageRank |
//! | `pagerank_fixed_point` (one step of the S1 equation, pushed along out-edges, moves the result by at most (1 + α) × its tolerance) | PageRank |
//! | certificate: `labels_constant_along_edges` (no edge joins two classes), `labels_are_smallest_ids`, `classes_connected` (a search from each class's smallest node, inside the class, reaches the whole class: a spanning forest) | weak components |
//! | certificate: `labels_are_smallest_ids`, `scc_classes_strongly_connected` (searches forward and backward from each class's smallest node, inside the class, reach the whole class), `scc_condensation_acyclic` (the graph of classes has no cycle) | strong components |
//! | certificate: `bfs_source_zero`, `bfs_levels_adjacent` (an edge changes the level by at most 1 forward), `bfs_has_parent` (a parent one level closer, so a path of the stated length) | BFS |
//! | certificate: `sssp_source_zero`, `sssp_edges_relaxed` (d(v) ≤ d(u) + w on every edge: no shorter path), `sssp_tight_tree` (every node with a distance is reached from the source along edges with d(u) + w = d(v), and that tree path has the stated length) | weighted distances |
//! | certificate: `core_is_supported` (v has ≥ core(v) neighbours with core ≥ core(v): the value is not too high), `core_peel_order` (by increasing core, each node can be removed when it has ≤ core(v) neighbours left: the value is not too low) | core numbers |
//! | `eigenvector_nonnegative`, `eigenvector_unit_norm` | eigenvector centrality |
//! | `triangles_sum_divisible_by_3`, `triangles_bounded_by_pairs` | triangles per node |
//! | `clustering_in_unit_interval`, `transitivity_in_unit_interval`, `modularity_in_range` | coefficients |
//! | `modularity_equals_quotient_modularity` (modularity of the partition = modularity of its quotient graph, loops on the diagonal, under singletons) | modularity |
//! | `community_sizes_sum_to_n`, `quotient_weights_sum_to_m` (m with kept loops) | quotient graphs |
//! | `report_rows_add_up` (rows = rejected + dropped loops + dropped duplicates + merged + edges), `report_edges_add_up` (edges = pairs + repeated) | ingest report |

use std::collections::BTreeMap;

use crate::compare::tolerance;
use crate::kernel::{Kernel, Output};
use crate::projection::{Adjacency, Projection};
use crate::{ix, to_u64};

/// A violated invariant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The invariant's name (see the table in the module documentation).
    pub invariant: &'static str,
    /// What was found.
    pub detail: String,
}

struct Checker {
    found: Vec<Violation>,
}

impl Checker {
    fn fail(&mut self, invariant: &'static str, detail: String) {
        if !self.found.iter().any(|v| v.invariant == invariant) {
            self.found.push(Violation { invariant, detail });
        }
    }

    fn require(&mut self, ok: bool, invariant: &'static str, detail: impl FnOnce() -> String) {
        if !ok {
            self.fail(invariant, detail());
        }
    }
}

/// Every invariant that applies to `output` as a result of `kernel` on `p`.
/// An output of the wrong shape or length is reported as `shape`.
#[must_use]
pub fn check(
    kernel: &Kernel,
    p: &Projection,
    partition: Option<&[u32]>,
    output: &Output,
) -> Vec<Violation> {
    let mut c = Checker { found: Vec::new() };
    let n = p.len();
    match (kernel, output) {
        (Kernel::Adjacency, Output::Csr { offsets, targets }) => {
            adjacency(&mut c, p, offsets, targets);
        }
        (Kernel::HasEdge { node }, Output::Ints(has)) if has.len() == n => {
            let node = ix(*node);
            let want = to_u64(p.out.degree(node)) + p.kept_loops(node);
            let found: u64 = has.iter().flatten().sum();
            c.require(found == want, "edges_of_the_node_add_up", || {
                format!("{found} edges of node {node}, its degree is {want}")
            });
        }
        (Kernel::CommonNeighbors { node }, Output::Csr { offsets, targets }) => {
            if well_formed(&mut c, n, offsets, targets).is_some() {
                let near = p.undirected.list(ix(*node)).iter();
                let want: u64 = near.map(|&u| to_u64(p.undirected.degree(ix(u)))).sum();
                c.require(
                    to_u64(targets.len()) == want,
                    "paths_of_two_edges_add_up",
                    || format!("{} entries, {want} paths from {node}", targets.len()),
                );
            }
        }
        (Kernel::EdgesBetween { a, b }, Output::Csr { offsets, targets }) => {
            let lists = well_formed(&mut c, n, offsets, targets).unwrap_or_default();
            for (u, v) in (0..p.n).zip(0..lists.n()) {
                let list = lists.list(v);
                let sound = |&v: &u32| {
                    let across = |a: u32, b: u32| u.is_multiple_of(a) && v.is_multiple_of(b);
                    (across(*a, *b) || across(*b, *a)) && (p.directed || u <= v)
                };
                c.require(list.iter().all(sound), "ends_in_their_sets", || {
                    format!("node {u}: {list:?}")
                });
            }
        }
        (Kernel::Degree | Kernel::DegreeOut | Kernel::DegreeIn, Output::Ints(d))
            if d.len() == n =>
        {
            degrees(&mut c, kernel, p, d);
        }
        (
            Kernel::PageRank {
                damping,
                weighted,
                personalize,
            },
            Output::Reals(r),
        ) if r.len() == n => {
            pagerank(&mut c, p, r);
            if r.iter().all(Option::is_some) {
                let x: Vec<f64> = r.iter().flatten().copied().collect();
                pagerank_fixed_point(&mut c, p, *damping, *weighted, personalize, &x);
            }
        }
        (Kernel::Eigenvector { .. }, Output::Reals(r)) if r.len() == n => eigenvector(&mut c, r),
        (Kernel::IngestReport, Output::Counts(r)) => report(&mut c, r),
        (Kernel::Wcc, Output::Labels(l)) if l.len() == n => {
            labels_smallest(&mut c, l);
            for u in 0..n {
                for &v in p.undirected.list(u) {
                    c.require(l[u] == l[ix(v)], "labels_constant_along_edges", || {
                        format!("edge {u}-{v} joins labels {} and {}", l[u], l[ix(v)])
                    });
                }
            }
            let reached = within_classes(&p.undirected, l);
            if let Some(v) = (0..n).find(|&v| !reached[v]) {
                c.fail(
                    "classes_connected",
                    format!(
                        "node {v} (label {}) is not joined to its class's smallest node",
                        l[v]
                    ),
                );
            }
        }
        (Kernel::Scc, Output::Labels(l)) if l.len() == n => scc(&mut c, p, l),
        (Kernel::Bfs { source }, Output::Ints(d)) if d.len() == n => bfs(&mut c, p, ix(*source), d),
        (Kernel::Sssp { source }, Output::Reals(d)) if d.len() == n => {
            sssp(&mut c, p, ix(*source), d);
        }
        (Kernel::CoreNumber, Output::Ints(k)) if k.len() == n => cores(&mut c, &p.undirected, k),
        (Kernel::Triangles, Output::Ints(t)) if t.len() == n => {
            let sum: u64 = t.iter().flatten().sum();
            c.require(t.iter().all(Option::is_some), "shape", || {
                "a node without a count".into()
            });
            c.require(
                sum.is_multiple_of(3),
                "triangles_sum_divisible_by_3",
                || format!("sum {sum}"),
            );
            for (v, x) in t.iter().enumerate() {
                let d = to_u64(p.undirected.degree(v));
                let pairs = d * d.saturating_sub(1) / 2;
                c.require(
                    x.unwrap_or(0) <= pairs,
                    "triangles_bounded_by_pairs",
                    || format!("node {v}: {x:?} triangles with degree {d}"),
                );
            }
        }
        (Kernel::TriangleTotal, Output::Count(_)) => {}
        (Kernel::Clustering, Output::Reals(r)) if r.len() == n => {
            for (v, x) in r.iter().enumerate() {
                let ok = x.is_some_and(|x| (0.0..=1.0).contains(&x))
                    && (p.undirected.degree(v) >= 2 || x == &Some(0.0));
                c.require(ok, "clustering_in_unit_interval", || {
                    format!("node {v}: {x:?}")
                });
            }
        }
        (Kernel::Transitivity, Output::Real(x)) => {
            c.require(
                (0.0..=1.0).contains(x),
                "transitivity_in_unit_interval",
                || format!("{x}"),
            );
        }
        (
            Kernel::Modularity {
                resolution,
                weighted,
            },
            Output::Real(q),
        ) => {
            // Q(γ) = Q(1) + (1 − γ) Σ_c (D_c / 2m)², with Q(1) ∈ [−1/2, 1] and the sum in
            // [0, 1]: so Q(γ) ∈ [−1/2 − max(0, γ − 1), 1] for γ ≥ 0, up to rounding.
            let low = -0.5 - (resolution - 1.0).max(0.0);
            let near = |bound| tolerance("modularity").close(*q, bound, p.n);
            let inside = (low..=1.0).contains(q) || near(low) || near(1.0);
            c.require(inside, "modularity_in_range", || {
                format!("{q} outside [{low}, 1] at resolution {resolution}")
            });
            if let Some(part) = partition.filter(|part| part.len() == n) {
                let via = quotient_modularity(p, part, *resolution, *weighted);
                c.require(
                    tolerance("modularity").close(*q, via, p.n),
                    "modularity_equals_quotient_modularity",
                    || format!("{q} vs {via} on the quotient graph"),
                );
            }
        }
        (Kernel::Quotient, Output::Quotient { sizes, edges }) => {
            let total: u64 = sizes.iter().sum();
            c.require(total == to_u64(n), "community_sizes_sum_to_n", || {
                format!("Σ sizes = {total}, n = {n}")
            });
            let w: f64 = edges.iter().map(|e| e.2).sum();
            let m = p.undirected_m() + (0..n).map(|v| p.kept_loops(v)).sum::<u64>();
            // By value: an empty sum is -0.0.
            c.require(
                w == crate::exact_f64(m),
                "quotient_weights_sum_to_m",
                || format!("Σ weights = {w}, m = {m}"),
            );
            if let Some(part) = partition {
                let k = sizes.len();
                c.require(
                    part.iter().all(|&l| ix(l) < k)
                        && edges.iter().all(|e| ix(e.0) < k && ix(e.1) < k),
                    "quotient_labels_in_range",
                    || format!("{k} communities"),
                );
            }
        }
        _ => c.fail(
            "shape",
            format!(
                "{} output of length {} for kernel {}",
                output.shape(),
                output_len(output),
                kernel.name()
            ),
        ),
    }
    c.found
}

fn output_len(o: &Output) -> usize {
    match o {
        Output::Ints(x) => x.len(),
        Output::Reals(x) => x.len(),
        Output::Labels(x) => x.len(),
        Output::Csr { offsets, .. } => offsets.len().saturating_sub(1),
        Output::Quotient { sizes, .. } => sizes.len(),
        Output::Counts(x) => x.len(),
        Output::Count(_) | Output::Real(_) => 1,
    }
}

/// The lists of `n` nodes, unless their offsets are wrong: each is checked to be sorted, without
/// a duplicate, of nodes of the graph.
fn well_formed(c: &mut Checker, n: usize, offsets: &[u64], targets: &[u32]) -> Option<Adjacency> {
    c.require(offsets.len() == n + 1, "shape", || {
        format!("{} offsets for n = {n}", offsets.len())
    });
    if offsets.len() != n + 1 {
        return None;
    }
    let monotone = offsets.first() == Some(&0)
        && offsets.windows(2).all(|w| w[0] <= w[1])
        && offsets.last().copied() == Some(to_u64(targets.len()));
    c.require(monotone, "offsets_monotone", || {
        let bad = offsets.windows(2).position(|w| w[0] > w[1]);
        format!(
            "first {:?}, last {:?}, entries {}, first decrease at node {bad:?}",
            offsets.first(),
            offsets.last(),
            targets.len()
        )
    });
    if !monotone {
        return None;
    }
    let adj = Adjacency {
        offsets: offsets.to_vec(),
        targets: targets.to_vec(),
        ..Adjacency::default()
    };
    for u in 0..n {
        let list = adj.list(u);
        c.require(list.iter().all(|&v| ix(v) < n), "targets_in_range", || {
            format!("node {u}: {list:?}")
        });
        c.require(
            list.windows(2).all(|w| w[0] < w[1]),
            "lists_sorted_unique",
            || format!("node {u}: {list:?}"),
        );
    }
    Some(adj)
}

fn adjacency(c: &mut Checker, p: &Projection, offsets: &[u64], targets: &[u32]) {
    let n = p.len();
    let Some(adj) = well_formed(c, n, offsets, targets) else {
        return;
    };
    let loops: u64 = (0..n).map(|v| p.kept_loops(v)).sum();
    let expected = loops + if p.directed { p.m() } else { 2 * p.m() };
    c.require(to_u64(targets.len()) == expected, "entries_equal_m", || {
        format!(
            "{} entries, expected {expected} (m = {}, kept loops = {loops})",
            targets.len(),
            p.m()
        )
    });
    for u in 0..n {
        let list = adj.list(u);
        let own = list
            .iter()
            .filter(|&&v| v == u32::try_from(u).unwrap_or(u32::MAX))
            .count();
        c.require(
            to_u64(own) == p.kept_loops(u),
            "self_loop_exactly_where_kept",
            || {
                format!(
                    "node {u} lists itself {own} times, kept loops: {}",
                    p.kept_loops(u)
                )
            },
        );
        if !p.directed {
            for &v in list {
                let back = ix(v) < n
                    && adj
                        .list(ix(v))
                        .contains(&u32::try_from(u).unwrap_or(u32::MAX));
                c.require(back, "adjacency_symmetric", || {
                    format!("{u} lists {v}, {v} does not list {u}")
                });
            }
        }
    }
}

fn degrees(c: &mut Checker, kernel: &Kernel, p: &Projection, d: &[Option<u64>]) {
    let loops: u64 = (0..p.len()).map(|v| p.kept_loops(v)).sum();
    let sum: u64 = d.iter().flatten().sum();
    let (expected, rule) = match kernel {
        Kernel::DegreeOut | Kernel::DegreeIn => (p.m() + loops, "m + loops"),
        // `degree` is taken in the undirected projection, directed graphs included.
        _ => (2 * p.undirected_m() + 2 * loops, "2m + 2·loops"),
    };
    c.require(d.iter().all(Option::is_some), "shape", || {
        "a node without a degree".into()
    });
    c.require(sum == expected, "degree_sum", || {
        format!(
            "Σ degree = {sum}, {rule} = {expected} (m = {}, kept loops = {loops})",
            if matches!(kernel, Kernel::Degree) {
                p.undirected_m()
            } else {
                p.m()
            }
        )
    });
}

fn pagerank(c: &mut Checker, p: &Projection, r: &[Option<f64>]) {
    c.require(
        r.iter()
            .all(|x| x.is_some_and(|x| x.is_finite() && x >= 0.0)),
        "pagerank_nonnegative",
        || {
            let v = r
                .iter()
                .position(|x| !x.is_some_and(|x| x.is_finite() && x >= 0.0));
            format!("node {v:?}: {:?}", v.map(|v| r[v]))
        },
    );
    if p.is_empty() {
        return;
    }
    let sum: f64 = r.iter().flatten().sum();
    let tol = tolerance("pagerank_sum");
    c.require(tol.close(sum, 1.0, p.n), "pagerank_sums_to_one", || {
        format!("Σ = {sum:.17}")
    });
}

/// One step of S1 (`docs/spec/graph-semantics.md` § 5.1), pushed along the out-lists
/// (the reference pulls along the in-lists). If every value is within the PageRank
/// tolerance `b(v)` of the fixed point, the step moves the vector by at most
/// `(1 + α) Σ b(v)` in L1, because the step's linear part is α times a stochastic matrix.
fn pagerank_fixed_point(
    c: &mut Checker,
    p: &Projection,
    damping: f64,
    weighted: bool,
    personalize: &[u32],
    x: &[f64],
) {
    let n = p.len();
    if n == 0 {
        return;
    }
    let t = p.teleport(personalize);
    let w = |e: usize| if weighted { p.out.weight_sum[e] } else { 1.0 };
    let diag = |v: usize| {
        let l = p.loop_pair_weight(v, weighted);
        if p.directed { l } else { 2.0 * l }
    };
    let s: Vec<f64> = (0..n)
        .map(|u| p.out.range(u).map(w).sum::<f64>() + diag(u))
        .collect();
    let dangling: f64 = (0..n).filter(|&u| s[u] == 0.0).map(|u| x[u]).sum();
    let mut next: Vec<f64> = t
        .iter()
        .map(|t| (1.0 - damping) * t + damping * dangling * t)
        .collect();
    for u in (0..n).filter(|&u| s[u] > 0.0) {
        let share = damping * x[u] / s[u];
        for e in p.out.range(u) {
            next[ix(p.out.targets[e])] += share * w(e);
        }
        next[u] += share * diag(u);
    }
    let moved: f64 = x.iter().zip(&next).map(|(a, b)| (a - b).abs()).sum();
    let tol = tolerance("pagerank");
    let limit = (1.0 + damping) * x.iter().map(|&v| tol.bound(v, p.n)).sum::<f64>();
    c.require(moved <= limit, "pagerank_fixed_point", || {
        format!("one step moves the result by {moved:e} in L1, more than {limit:e}")
    });
}

/// Eigenvector centrality: no negative value, unit L2 norm.
fn eigenvector(c: &mut Checker, r: &[Option<f64>]) {
    c.require(r.iter().all(Option::is_some), "shape", || {
        "a node without a value".into()
    });
    let x: Vec<f64> = r.iter().flatten().copied().collect();
    c.require(
        x.iter().all(|&v| v >= 0.0),
        "eigenvector_nonnegative",
        || "a negative value".into(),
    );
    if !x.is_empty() {
        let norm = x.iter().map(|v| v * v).sum::<f64>().sqrt();
        c.require((norm - 1.0).abs() <= 1e-12, "eigenvector_unit_norm", || {
            format!("L2 norm {norm:.17}")
        });
    }
}

/// Modularity of the quotient graph of `partition` (community pairs and loops, kept input
/// loops on the diagonal) under the singleton partition: `Σ_a [L(a)/W − γ (S(a)/2W)²]`.
fn quotient_modularity(p: &Projection, partition: &[u32], resolution: f64, weighted: bool) -> f64 {
    let sym = &p.undirected;
    let mut edges: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    for u in 0..sym.n() {
        let a = partition[u];
        for e in sym.range(u) {
            let v = ix(sym.targets[e]);
            if v > u {
                let b = partition[v];
                let w = if weighted { sym.weight_sum[e] } else { 1.0 };
                *edges.entry((a.min(b), a.max(b))).or_default() += w;
            }
        }
        *edges.entry((a, a)).or_default() += p.loop_pair_weight(u, weighted);
    }
    let mut inside: BTreeMap<u32, f64> = BTreeMap::new();
    let mut strength: BTreeMap<u32, f64> = BTreeMap::new();
    let mut total = 0.0;
    for (&(a, b), &w) in &edges {
        total += w;
        if a == b {
            *inside.entry(a).or_default() += w;
            *strength.entry(a).or_default() += 2.0 * w;
        } else {
            *strength.entry(a).or_default() += w;
            *strength.entry(b).or_default() += w;
        }
    }
    if total == 0.0 {
        return 0.0;
    }
    strength
        .iter()
        .map(|(a, &s)| {
            inside.get(a).copied().unwrap_or(0.0) / total - resolution * (s / (2.0 * total)).powi(2)
        })
        .sum()
}

/// The two identities of the ingest report (`docs/spec/graph-semantics.md` § 2.8).
fn report(c: &mut Checker, r: &BTreeMap<String, u64>) {
    let keys = [
        "counts.rows",
        "dropped.rejected",
        "dropped.self_loops",
        "dropped.duplicates",
        "counts.merged",
        "counts.edges",
        "counts.repeated",
        "counts.pairs",
    ];
    if let Some(k) = keys.iter().find(|k| !r.contains_key(**k)) {
        c.fail("shape", format!("no {k} in the report"));
        return;
    }
    let k = |name: &str| r[name];
    let parts = k("dropped.rejected")
        + k("dropped.self_loops")
        + k("dropped.duplicates")
        + k("counts.merged")
        + k("counts.edges");
    c.require(parts == k("counts.rows"), "report_rows_add_up", || {
        format!("{} rows, the outcomes add up to {parts}", k("counts.rows"))
    });
    let edges = k("counts.pairs") + k("counts.repeated");
    c.require(edges == k("counts.edges"), "report_edges_add_up", || {
        format!("{} edges, pairs + repeated = {edges}", k("counts.edges"))
    });
}

fn labels_smallest(c: &mut Checker, l: &[u32]) {
    for (v, &x) in l.iter().enumerate() {
        let ok = ix(x) <= v && l.get(ix(x)) == Some(&x);
        c.require(ok, "labels_are_smallest_ids", || {
            format!("node {v} has label {x}, which is not the smallest id of its class")
        });
    }
}

fn bfs(c: &mut Checker, p: &Projection, s: usize, d: &[Option<u64>]) {
    if s >= d.len() {
        c.fail("shape", format!("source {s} out of range"));
        return;
    }
    c.require(d[s] == Some(0), "bfs_source_zero", || {
        format!("source has {:?}", d[s])
    });
    for u in 0..d.len() {
        if let Some(du) = d[u] {
            for &v in p.out.list(u) {
                let ok = d[ix(v)].is_some_and(|dv| dv <= du + 1);
                c.require(ok, "bfs_levels_adjacent", || {
                    format!("edge {u}->{v}: {du} then {:?}", d[ix(v)])
                });
            }
            if u != s {
                let parent = p
                    .inn
                    .list(u)
                    .iter()
                    .any(|&w| d[ix(w)].is_some_and(|dw| dw + 1 == du));
                c.require(du > 0 && parent, "bfs_has_parent", || {
                    format!("node {u} at {du} has no parent")
                });
            }
        }
    }
}

fn sssp(c: &mut Checker, p: &Projection, s: usize, d: &[Option<f64>]) {
    if s >= d.len() {
        c.fail("shape", format!("source {s} out of range"));
        return;
    }
    let tol = tolerance("sssp");
    c.require(d[s] == Some(0.0), "sssp_source_zero", || {
        format!("source has {:?}", d[s])
    });
    let w = |e: usize| p.out.weight_min[e];
    for u in 0..d.len() {
        let Some(du) = d[u] else { continue };
        for e in p.out.range(u) {
            let v = ix(p.out.targets[e]);
            let via = du + w(e);
            let ok = d[v].is_some_and(|dv| dv <= via + tol.bound(via, p.n));
            c.require(ok, "sssp_edges_relaxed", || {
                format!("edge {u}->{v}: {du} + w > {:?}", d[v])
            });
        }
    }
    // The tree of tight edges, searched from the source. Each node it reaches gets the
    // exact length of its tree path. A node with a distance must be reached, and its
    // distance must be that length: on a cycle of zero weights, values below the truth
    // have tight edges around the cycle but none from the source into it.
    let mut length: Vec<Option<f64>> = vec![None; d.len()];
    length[s] = Some(0.0);
    let mut queue = std::collections::VecDeque::from([s]);
    while let Some(u) = queue.pop_front() {
        let (Some(du), Some(lu)) = (d[u], length[u]) else {
            continue;
        };
        for e in p.out.range(u) {
            let v = ix(p.out.targets[e]);
            let tight = d[v].is_some_and(|dv| tol.close(du + w(e), dv, p.n));
            if tight && length[v].is_none() {
                length[v] = Some(lu + w(e));
                queue.push_back(v);
            }
        }
    }
    for (v, (dv, lv)) in d.iter().zip(&length).enumerate() {
        let Some(dv) = *dv else { continue };
        c.require(
            lv.is_some_and(|lv| tol.close(dv, lv, p.n)),
            "sssp_tight_tree",
            || match lv {
                None => format!("node {v} at {dv} is not reached along tight edges"),
                Some(lv) => format!("node {v} at {dv}: its tight path has length {lv}"),
            },
        );
    }
}

/// Strong components: every class strongly connected, and no cycle between classes.
fn scc(c: &mut Checker, p: &Projection, l: &[u32]) {
    labels_smallest(c, l);
    let n = l.len();
    let forward = within_classes(&p.out, l);
    let backward = within_classes(&p.inn, l);
    if let Some(v) = (0..n).find(|&v| !(forward[v] && backward[v])) {
        c.fail(
            "scc_classes_strongly_connected",
            format!(
                "node {v} (label {}) is not on a cycle with its class's smallest node",
                l[v]
            ),
        );
    }
    // Kahn's algorithm on the graph of classes: every class must come out.
    let mut pending = vec![0usize; n];
    let mut class_edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    for u in 0..n {
        for &v in p.out.list(u) {
            let (a, b) = (ix(l[u]), ix(l[ix(v)]));
            if a != b && a < n && b < n {
                class_edges[a].push(b);
                pending[b] += 1;
            }
        }
    }
    let classes: Vec<usize> = (0..n).filter(|&v| ix(l[v]) == v).collect();
    let mut ready: Vec<usize> = classes
        .iter()
        .copied()
        .filter(|&a| pending[a] == 0)
        .collect();
    let mut done = 0;
    while let Some(a) = ready.pop() {
        done += 1;
        for &b in &class_edges[a] {
            pending[b] -= 1;
            if pending[b] == 0 {
                ready.push(b);
            }
        }
    }
    c.require(done == classes.len(), "scc_condensation_acyclic", || {
        format!(
            "{} of {} classes lie on a cycle of classes",
            classes.len() - done,
            classes.len()
        )
    });
}

/// The nodes that a search from each class's smallest node (`l[r] == r`), along `adj`
/// and inside the class, reaches.
fn within_classes(adj: &Adjacency, l: &[u32]) -> Vec<bool> {
    let n = l.len();
    let mut reached = vec![false; n];
    let mut stack = Vec::new();
    for r in (0..n).filter(|&r| ix(l[r]) == r) {
        reached[r] = true;
        stack.push(r);
        while let Some(u) = stack.pop() {
            for &v in adj.list(u) {
                let v = ix(v);
                if !reached[v] && l[v] == l[u] {
                    reached[v] = true;
                    stack.push(v);
                }
            }
        }
    }
    reached
}

fn cores(c: &mut Checker, sym: &Adjacency, k: &[Option<u64>]) {
    if let Some(v) = k.iter().position(Option::is_none) {
        c.fail("shape", format!("node {v} has no core number"));
        return;
    }
    let k: Vec<u64> = k.iter().flatten().copied().collect();
    for v in 0..k.len() {
        let support = sym.list(v).iter().filter(|&&u| k[ix(u)] >= k[v]).count();
        c.require(to_u64(support) >= k[v], "core_is_supported", || {
            format!(
                "node {v}: core {}, only {support} neighbours with core >= {}",
                k[v], k[v]
            )
        });
    }
    // Peel by increasing core: at level k, remove nodes of core k while they have at
    // most k neighbours left. If all go, no (k + 1)-core holds any of them.
    let mut order: Vec<usize> = (0..k.len()).collect();
    order.sort_by_key(|&v| k[v]);
    let mut left: Vec<u64> = (0..k.len()).map(|v| to_u64(sym.degree(v))).collect();
    let mut gone = vec![false; k.len()];
    let mut queue = Vec::new();
    for level in order.chunk_by(|&a, &b| k[a] == k[b]) {
        let kv = k[level[0]];
        queue.extend(level.iter().copied().filter(|&v| left[v] <= kv));
        while let Some(v) = queue.pop() {
            if gone[v] {
                continue;
            }
            gone[v] = true;
            for &u in sym.list(v) {
                let u = ix(u);
                if !gone[u] {
                    left[u] -= 1;
                    if k[u] == kv && left[u] == kv {
                        queue.push(u);
                    }
                }
            }
        }
        if let Some(&v) = level.iter().find(|&&v| !gone[v]) {
            c.fail(
                "core_peel_order",
                format!(
                    "node {v}: core {kv}, but {} neighbours with core >= {kv} remain",
                    left[v]
                ),
            );
            return;
        }
    }
}
