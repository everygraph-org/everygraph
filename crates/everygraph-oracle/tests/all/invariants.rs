// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every invariant can fail: for each one, a hand-made wrong output that it must reject,
//! next to the reference output, which no invariant may reject.

#![forbid(unsafe_code)]

use everygraph_oracle::graph::{Graph, SelfLoops};
use everygraph_oracle::invariants::check;
use everygraph_oracle::kernel::{Kernel, Output};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::reference;

fn graph(n: u32, edges: &[(u32, u32)], directed: bool) -> Graph {
    let mut g = Graph::with_nodes("t", n, directed);
    for &(u, v) in edges {
        g.src.push(u);
        g.dst.push(v);
    }
    g
}

/// Triangle 0-1-2, pendant 2-3, isolated 4; partition {0,1}, {2,3,4}.
fn sample() -> Graph {
    let mut g = graph(5, &[(0, 1), (1, 2), (2, 0), (2, 3)], false);
    g.partition = Some(vec![0, 0, 1, 1, 1]);
    g
}

fn path() -> Graph {
    graph(4, &[(0, 1), (1, 2), (2, 3)], false)
}

/// The reference output of `kernel` on `g`, after checking that it violates nothing.
fn good(g: &Graph, kernel: &Kernel) -> Output {
    let p = Projection::new(g);
    let out = reference::compute(g, &p, kernel).expect("a reference answer");
    let v = check(kernel, &p, g.partition.as_deref(), &out);
    assert!(v.is_empty(), "the reference output violates {v:?}");
    out
}

/// Asserts that `wrong` violates `invariant` (other invariants may fire too).
fn rejects(g: &Graph, kernel: &Kernel, wrong: &Output, invariant: &str) {
    let p = Projection::new(g);
    let v = check(kernel, &p, g.partition.as_deref(), wrong);
    assert!(
        v.iter().any(|x| x.invariant == invariant),
        "{invariant} did not fire on {wrong:?}; fired: {v:?}"
    );
}

fn csr(g: &Graph) -> (Vec<u64>, Vec<u32>) {
    match good(g, &Kernel::Adjacency) {
        Output::Csr { offsets, targets } => (offsets, targets),
        other => panic!("{other:?}"),
    }
}

fn ints(o: Output) -> Vec<Option<u64>> {
    match o {
        Output::Ints(v) => v,
        other => panic!("{other:?}"),
    }
}

fn reals(o: Output) -> Vec<Option<f64>> {
    match o {
        Output::Reals(v) => v,
        other => panic!("{other:?}"),
    }
}

#[test]
fn shape() {
    let g = sample();
    rejects(&g, &Kernel::Degree, &Output::Ints(vec![Some(1)]), "shape");
}

#[test]
fn offsets_monotone() {
    let g = sample();
    let (mut o, t) = csr(&g);
    o.swap(1, 2);
    rejects(
        &g,
        &Kernel::Adjacency,
        &Output::Csr {
            offsets: o,
            targets: t,
        },
        "offsets_monotone",
    );
}

#[test]
fn targets_in_range() {
    let g = sample();
    let (o, mut t) = csr(&g);
    t[0] = 99;
    rejects(
        &g,
        &Kernel::Adjacency,
        &Output::Csr {
            offsets: o,
            targets: t,
        },
        "targets_in_range",
    );
}

#[test]
fn lists_sorted_unique() {
    let g = sample();
    let (o, mut t) = csr(&g);
    t.swap(0, 1); // node 0's list [1, 2] becomes [2, 1]
    rejects(
        &g,
        &Kernel::Adjacency,
        &Output::Csr {
            offsets: o,
            targets: t,
        },
        "lists_sorted_unique",
    );
}

/// `sample()` with two loop rows at 0, kept, and one dropped-or-kept at 4.
fn looped() -> Graph {
    let mut g = sample();
    for v in [0, 0, 4] {
        g.src.push(v);
        g.dst.push(v);
    }
    g.semantics.self_loops = SelfLoops::Keep;
    g
}

#[test]
fn self_loop_exactly_where_kept() {
    let g = sample();
    let (o, mut t) = csr(&g);
    t[0] = 0; // node 0 lists itself
    let wrong = Output::Csr {
        offsets: o,
        targets: t,
    };
    rejects(
        &g,
        &Kernel::Adjacency,
        &wrong,
        "self_loop_exactly_where_kept",
    );
    // Kept loops are listed once: leaving node 4's out fails too.
    let g = looped();
    let (mut o, mut t) = csr(&g);
    assert_eq!(&t[..3], &[0, 1, 2], "node 0 lists itself first");
    assert_eq!(t.last(), Some(&4));
    t.pop();
    *o.last_mut().expect("offsets") -= 1;
    let wrong = Output::Csr {
        offsets: o,
        targets: t,
    };
    rejects(
        &g,
        &Kernel::Adjacency,
        &wrong,
        "self_loop_exactly_where_kept",
    );
}

#[test]
fn adjacency_symmetric() {
    let g = sample();
    // Node 3 lists 4 instead of 2: 3→4 has no 4→3, and 2→3 has no 3→2.
    let (o, mut t) = csr(&g);
    let last = t.len() - 1;
    t[last] = 4;
    rejects(
        &g,
        &Kernel::Adjacency,
        &Output::Csr {
            offsets: o,
            targets: t,
        },
        "adjacency_symmetric",
    );
}

#[test]
fn entries_equal_m() {
    let g = sample();
    // Drop the pair 2-3 in both directions: still symmetric and sorted, one pair short.
    let offsets = vec![0, 2, 4, 6, 6, 6];
    let targets = vec![1, 2, 0, 2, 0, 1];
    rejects(
        &g,
        &Kernel::Adjacency,
        &Output::Csr { offsets, targets },
        "entries_equal_m",
    );
}

#[test]
fn degree_sum() {
    let g = sample();
    let mut d = ints(good(&g, &Kernel::Degree));
    d[4] = Some(1);
    rejects(&g, &Kernel::Degree, &Output::Ints(d), "degree_sum");
}

const PR: Kernel = Kernel::PageRank {
    damping: 0.85,
    weighted: false,
    personalize: Vec::new(),
};

#[test]
fn pagerank_fixed_point() {
    // NetworkX's convention on an undirected loop (A[v][v] = 1, not 2) is a PageRank that
    // sums to 1: only the fixed-point equation of S1 tells it from the right one.
    let g = looped();
    let right = reals(good(&g, &PR));
    // Move mass from node 0 to node 1 by a little more than the tolerance allows.
    let mut r = right;
    let d = 1e-6;
    r[0] = r[0].map(|x| x - d);
    r[1] = r[1].map(|x| x + d);
    rejects(&g, &PR, &Output::Reals(r), "pagerank_fixed_point");
    // With loops dropped the same graph has another answer, which fails on the kept graph.
    let mut dropped = g.clone();
    dropped.semantics.self_loops = SelfLoops::Drop;
    let other = good(&dropped, &PR);
    rejects(&g, &PR, &other, "pagerank_fixed_point");
}

#[test]
fn pagerank_nonnegative() {
    let g = sample();
    let mut r = reals(good(&g, &PR));
    let x = r[0].expect("value");
    r[0] = Some(-x);
    r[1] = r[1].map(|y| y + 2.0 * x); // keep the sum at 1
    rejects(&g, &PR, &Output::Reals(r), "pagerank_nonnegative");
}

#[test]
fn pagerank_sums_to_one() {
    let g = sample();
    let r: Vec<Option<f64>> = reals(good(&g, &PR))
        .into_iter()
        .map(|x| x.map(|y| y * 1.01))
        .collect();
    rejects(&g, &PR, &Output::Reals(r), "pagerank_sums_to_one");
}

#[test]
fn labels_constant_along_edges() {
    let g = sample();
    good(&g, &Kernel::Wcc);
    // Node 3 gets a class of its own, although 2-3 is an edge.
    rejects(
        &g,
        &Kernel::Wcc,
        &Output::Labels(vec![0, 0, 0, 3, 4]),
        "labels_constant_along_edges",
    );
}

#[test]
fn labels_are_smallest_ids() {
    let g = sample();
    // The right classes, labelled by their largest member.
    rejects(
        &g,
        &Kernel::Wcc,
        &Output::Labels(vec![3, 3, 3, 3, 4]),
        "labels_are_smallest_ids",
    );
}

#[test]
fn bfs_source_zero() {
    let g = path();
    let k = Kernel::Bfs { source: 0 };
    good(&g, &k);
    rejects(
        &g,
        &k,
        &Output::Ints(vec![Some(1), Some(2), Some(3), Some(4)]),
        "bfs_source_zero",
    );
}

#[test]
fn bfs_levels_adjacent() {
    let g = path();
    rejects(
        &g,
        &Kernel::Bfs { source: 0 },
        &Output::Ints(vec![Some(0), Some(1), Some(2), Some(5)]),
        "bfs_levels_adjacent",
    );
}

#[test]
fn bfs_has_parent() {
    let g = path();
    // Node 3 at level 2 like node 2: no neighbour at level 1.
    rejects(
        &g,
        &Kernel::Bfs { source: 0 },
        &Output::Ints(vec![Some(0), Some(1), Some(2), Some(2)]),
        "bfs_has_parent",
    );
}

fn weighted_path() -> Graph {
    let mut g = path();
    g.weight = Some(vec![1.0, 2.0, 0.5]);
    g
}

#[test]
fn sssp_source_zero() {
    let g = weighted_path();
    let k = Kernel::Sssp { source: 0 };
    good(&g, &k);
    rejects(
        &g,
        &k,
        &Output::Reals(vec![Some(0.5), Some(1.0), Some(3.0), Some(3.5)]),
        "sssp_source_zero",
    );
}

#[test]
fn sssp_edges_relaxed() {
    let g = weighted_path();
    // d(3) = 10 > d(2) + 0.5.
    rejects(
        &g,
        &Kernel::Sssp { source: 0 },
        &Output::Reals(vec![Some(0.0), Some(1.0), Some(3.0), Some(10.0)]),
        "sssp_edges_relaxed",
    );
}

#[test]
fn sssp_tight_tree() {
    let g = weighted_path();
    // d(3) = 2 is reachable by no edge.
    rejects(
        &g,
        &Kernel::Sssp { source: 0 },
        &Output::Reals(vec![Some(0.0), Some(1.0), Some(3.0), Some(2.0)]),
        "sssp_tight_tree",
    );
}

fn k4() -> Graph {
    graph(4, &[(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)], false)
}

#[test]
fn core_peel_order() {
    // K4: core 3 everywhere; 2 is too low, and every other check accepts it.
    let g = k4();
    good(&g, &Kernel::CoreNumber);
    rejects(
        &g,
        &Kernel::CoreNumber,
        &Output::Ints(vec![Some(2); 4]),
        "core_peel_order",
    );
}

#[test]
fn classes_connected() {
    // {0, 1} and {2, 3} merged into one class: no edge leaves a class.
    let g = graph(4, &[(0, 1), (2, 3)], false);
    good(&g, &Kernel::Wcc);
    rejects(
        &g,
        &Kernel::Wcc,
        &Output::Labels(vec![0, 0, 0, 0]),
        "classes_connected",
    );
}

/// Cycle 0 -> 1 -> 0, arc 1 -> 2, cycle 2 -> 3 -> 2: classes {0, 1} and {2, 3}.
fn two_cycles() -> Graph {
    graph(4, &[(0, 1), (1, 0), (1, 2), (2, 3), (3, 2)], true)
}

#[test]
fn scc_classes_strongly_connected() {
    let g = two_cycles();
    good(&g, &Kernel::Scc);
    // Over-merged: 2 cannot reach 0.
    rejects(
        &g,
        &Kernel::Scc,
        &Output::Labels(vec![0, 0, 0, 0]),
        "scc_classes_strongly_connected",
    );
}

#[test]
fn scc_condensation_acyclic() {
    let g = two_cycles();
    // Under-merged: {0} and {1} form a cycle of classes.
    rejects(
        &g,
        &Kernel::Scc,
        &Output::Labels(vec![0, 1, 2, 2]),
        "scc_condensation_acyclic",
    );
}

/// Ten wrong outputs that a bound in one direction accepts, and four controls.
/// Each must be rejected, and the right answer must pass.
#[test]
fn outputs_that_a_bound_accepts_are_rejected() {
    let weighted = |n, edges: &[(u32, u32)], w: &[f64]| {
        let mut g = graph(n, edges, true);
        g.weight = Some(w.to_vec());
        g
    };
    let r = |x: &[Option<f64>]| Output::Reals(x.to_vec());
    let i = |x: &[u64]| Output::Ints(x.iter().map(|&x| Some(x)).collect());
    // 0 -> 1 (1), cycle 1 <-> 2 of weight w, 2 -> 3 (1).
    let cycle = |w| weighted(4, &[(0, 1), (1, 2), (2, 1), (2, 3)], &[1.0, w, w, 1.0]);
    // 0 -> 1 (1), unreachable cycle 2 <-> 3 of weight w.
    let apart = |w| weighted(4, &[(0, 1), (2, 3), (3, 2)], &[1.0, w, w]);
    let two = graph(4, &[(0, 1), (2, 3)], false);
    let pendant = graph(5, &[(0, 1), (1, 2), (2, 0), (2, 3)], false);
    let (s, w, k) = (Kernel::Sssp { source: 0 }, Kernel::Wcc, Kernel::CoreNumber);
    let cases = [
        (
            "sssp, zero cycle, 0.5 too low",
            cycle(0.0),
            &s,
            r(&[Some(0.0), Some(0.5), Some(0.5), Some(1.5)]),
        ),
        (
            "sssp, zero cycle, 1 too low",
            cycle(0.0),
            &s,
            r(&[Some(0.0), Some(0.0), Some(0.0), Some(1.0)]),
        ),
        (
            "sssp, 1e-13 cycle, 0.5 too low",
            cycle(1e-13),
            &s,
            r(&[Some(0.0), Some(0.5), Some(0.5), Some(1.5)]),
        ),
        (
            "sssp, unreachable zero cycle at 0",
            apart(0.0),
            &s,
            r(&[Some(0.0), Some(1.0), Some(0.0), Some(0.0)]),
        ),
        (
            "sssp, positive cycle, 0.5 too low (control)",
            cycle(1.0),
            &s,
            r(&[Some(0.0), Some(0.5), Some(1.5), Some(2.5)]),
        ),
        (
            "sssp, unreachable positive cycle (control)",
            apart(1.0),
            &s,
            r(&[Some(0.0), Some(1.0), Some(0.0), Some(1.0)]),
        ),
        (
            "wcc, over-merged",
            two.clone(),
            &w,
            Output::Labels(vec![0; 4]),
        ),
        (
            "wcc, over-merged, directed input",
            graph(4, &[(0, 1), (2, 3)], true),
            &w,
            Output::Labels(vec![0; 4]),
        ),
        (
            "wcc, isolated node merged",
            graph(3, &[(0, 1)], false),
            &w,
            Output::Labels(vec![0; 3]),
        ),
        (
            "wcc, under-merged (control)",
            two,
            &w,
            Output::Labels(vec![0, 1, 2, 2]),
        ),
        ("cores, all 0", pendant.clone(), &k, i(&[0; 5])),
        (
            "cores, triangle 1 too low",
            pendant.clone(),
            &k,
            i(&[1, 1, 1, 1, 0]),
        ),
        ("cores, K4 at 2", k4(), &k, i(&[2; 4])),
        (
            "cores, too high (control)",
            pendant,
            &k,
            i(&[2, 2, 2, 2, 0]),
        ),
    ];
    for (name, g, kernel, wrong) in cases {
        assert_ne!(good(&g, kernel), wrong, "{name}: not wrong");
        let fired = check(kernel, &Projection::new(&g), None, &wrong);
        assert!(!fired.is_empty(), "{name}: {wrong:?} accepted");
    }
}

#[test]
fn core_is_supported() {
    let g = path();
    good(&g, &Kernel::CoreNumber);
    // Node 1 has degree 2, but no neighbour with core >= 2.
    rejects(
        &g,
        &Kernel::CoreNumber,
        &Output::Ints(vec![Some(1), Some(2), Some(1), Some(1)]),
        "core_is_supported",
    );
}

#[test]
fn triangles_sum_divisible_by_3() {
    let g = sample();
    good(&g, &Kernel::Triangles);
    rejects(
        &g,
        &Kernel::Triangles,
        &Output::Ints(vec![Some(1), Some(1), Some(0), Some(0), Some(0)]),
        "triangles_sum_divisible_by_3",
    );
}

#[test]
fn triangles_bounded_by_pairs() {
    let g = path();
    // Node 0 has one neighbour, so no pair to close.
    rejects(
        &g,
        &Kernel::Triangles,
        &Output::Ints(vec![Some(3), Some(0), Some(0), Some(0)]),
        "triangles_bounded_by_pairs",
    );
}

#[test]
fn clustering_in_unit_interval() {
    let g = sample();
    let mut c = reals(good(&g, &Kernel::Clustering));
    c[0] = Some(1.5);
    rejects(
        &g,
        &Kernel::Clustering,
        &Output::Reals(c),
        "clustering_in_unit_interval",
    );
    // Degree below 2 must give exactly 0.
    let mut c = reals(good(&g, &Kernel::Clustering));
    c[3] = Some(0.5);
    rejects(
        &g,
        &Kernel::Clustering,
        &Output::Reals(c),
        "clustering_in_unit_interval",
    );
}

#[test]
fn transitivity_in_unit_interval() {
    let g = sample();
    good(&g, &Kernel::Transitivity);
    rejects(
        &g,
        &Kernel::Transitivity,
        &Output::Real(1.5),
        "transitivity_in_unit_interval",
    );
}

#[test]
fn modularity_equals_quotient_modularity() {
    let g = looped();
    for weighted in [false, true] {
        let k = Kernel::Modularity {
            resolution: 1.0,
            weighted,
        };
        let Output::Real(q) = good(&g, &k) else {
            panic!("a real")
        };
        // Leaving the loops out of L(c) (but not of the strengths) is the classic mistake.
        rejects(
            &g,
            &k,
            &Output::Real(q - 0.05),
            "modularity_equals_quotient_modularity",
        );
    }
}

#[test]
fn report_rows_add_up() {
    let g = looped();
    let Output::Counts(mut r) = good(&g, &Kernel::IngestReport) else {
        panic!("counts")
    };
    *r.get_mut("dropped.duplicates").expect("key") += 1;
    rejects(
        &g,
        &Kernel::IngestReport,
        &Output::Counts(r),
        "report_rows_add_up",
    );
}

#[test]
fn report_edges_add_up() {
    let g = looped();
    let Output::Counts(mut r) = good(&g, &Kernel::IngestReport) else {
        panic!("counts")
    };
    *r.get_mut("counts.pairs").expect("key") += 1;
    rejects(
        &g,
        &Kernel::IngestReport,
        &Output::Counts(r),
        "report_edges_add_up",
    );
}

#[test]
fn modularity_in_range() {
    let g = sample();
    let k = Kernel::Modularity {
        resolution: 1.0,
        weighted: false,
    };
    good(&g, &k);
    rejects(&g, &k, &Output::Real(1.5), "modularity_in_range");
    rejects(&g, &k, &Output::Real(-0.6), "modularity_in_range");
    // At resolution 2 the bound is −1.5: −1.2 is possible, −1.6 is not.
    let k2 = Kernel::Modularity {
        resolution: 2.0,
        weighted: false,
    };
    good(&g, &k2);
    // Rounding can take a value just out of the range.
    let p = Projection::new(&g);
    for (k, q) in [(&k2, -1.2), (&k, -0.500_000_000_000_000_2)] {
        assert!(
            !check(k, &p, g.partition.as_deref(), &Output::Real(q))
                .iter()
                .any(|v| v.invariant == "modularity_in_range")
        );
    }
    rejects(&g, &k2, &Output::Real(-1.6), "modularity_in_range");
}

fn quotient(g: &Graph) -> (Vec<u64>, Vec<(u32, u32, f64)>) {
    match good(g, &Kernel::Quotient) {
        Output::Quotient { sizes, edges } => (sizes, edges),
        other => panic!("{other:?}"),
    }
}

#[test]
fn community_sizes_sum_to_n() {
    let g = sample();
    let (mut sizes, edges) = quotient(&g);
    sizes[1] -= 1;
    rejects(
        &g,
        &Kernel::Quotient,
        &Output::Quotient { sizes, edges },
        "community_sizes_sum_to_n",
    );
}

#[test]
fn quotient_weights_sum_to_m() {
    let g = sample();
    let (sizes, mut edges) = quotient(&g);
    edges[0].2 += 1.0;
    rejects(
        &g,
        &Kernel::Quotient,
        &Output::Quotient { sizes, edges },
        "quotient_weights_sum_to_m",
    );
}

#[test]
fn quotient_labels_in_range() {
    let g = sample();
    let (sizes, mut edges) = quotient(&g);
    edges[0].1 = 7;
    rejects(
        &g,
        &Kernel::Quotient,
        &Output::Quotient { sizes, edges },
        "quotient_labels_in_range",
    );
}

const EIGEN: Kernel = Kernel::Eigenvector { weighted: false };

#[test]
fn eigenvector_nonnegative() {
    let g = sample();
    let mut r = reals(good(&g, &EIGEN));
    r[0] = r[0].map(|x| -x);
    rejects(&g, &EIGEN, &Output::Reals(r), "eigenvector_nonnegative");
}

#[test]
fn eigenvector_unit_norm() {
    let g = sample();
    let r = reals(good(&g, &EIGEN));
    let doubled = r.iter().map(|x| x.map(|x| 2.0 * x)).collect();
    rejects(&g, &EIGEN, &Output::Reals(doubled), "eigenvector_unit_norm");
}

#[test]
fn edges_of_the_node_add_up() {
    let g = sample();
    let kernel = Kernel::HasEdge { node: 0 };
    let mut has = ints(good(&g, &kernel));
    let at = has.iter().position(|h| *h == Some(0)).unwrap();
    has[at] = Some(1);
    rejects(&g, &kernel, &Output::Ints(has), "edges_of_the_node_add_up");
}

/// The lists of `n` nodes that `offsets` and `targets` hold, without the last entry.
fn one_less(o: Output) -> Output {
    let Output::Csr {
        mut offsets,
        mut targets,
    } = o
    else {
        panic!("{o:?}")
    };
    targets.pop().expect("an entry");
    for at in &mut offsets {
        *at = (*at).min(targets.len() as u64);
    }
    Output::Csr { offsets, targets }
}

#[test]
fn paths_of_two_edges_add_up() {
    let g = sample();
    let kernel = Kernel::CommonNeighbors { node: 0 };
    let wrong = one_less(good(&g, &kernel));
    rejects(&g, &kernel, &wrong, "paths_of_two_edges_add_up");
}

#[test]
fn ends_in_their_sets() {
    let g = sample();
    // All edges, where those between the multiples of 2 and of 3 are asked for.
    let all = good(&g, &Kernel::EdgesBetween { a: 1, b: 1 });
    let kernel = Kernel::EdgesBetween { a: 2, b: 3 };
    good(&g, &kernel);
    rejects(&g, &kernel, &all, "ends_in_their_sets");
}

/// The list of invariants above is complete: every name the checker can report has a test.
#[test]
fn every_invariant_has_a_negative_test() {
    let source = include_str!("../../src/invariants.rs");
    let this = include_str!("invariants.rs");
    let mut names: Vec<&str> = source
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .filter(|s| !["pagerank_sum", "sssp", "pagerank", "modularity"].contains(s)) // tolerance names
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 40, "39 invariants plus `shape`: {names:?}");
    for name in names {
        assert!(
            this.contains(&format!("fn {name}()")),
            "no negative test for {name}"
        );
    }
}
