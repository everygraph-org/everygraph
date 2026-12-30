// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every point query against a model of its graph, on generated graphs with repeated
//! pairs, kept loops and a hub, directed and undirected, on five sources that must agree
//! (raw arrays, the raw copy, the compressed lists in the heap and memory-mapped, the
//! compressed lists streamed in the smallest window). The model
//! answers from the specification's wording (`docs/api-sketch.md` § 2.12,
//! `docs/spec/graph-semantics.md` § 6), not from the engine's algorithm: `khop`'s order
//! is a sort by each node's parent and its position in the parent's list.

#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code on small graphs"
)]

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::num::NonZeroUsize;

use everygraph_core::{Memory, par};
use everygraph_kernels::edge_map::{Error, Source};
use everygraph_kernels::operation::{Asked, Cut, First, PairValues, Reached, Shown, Truncated};
use everygraph_query::{Common, Direction, EdgeRows, Hops, QueryGraph};
use proptest::prelude::*;
use support::{Agg, Fixture, Model, Query, on_every_source};

use crate::support;

/// Graphs of up to 24 nodes whose node 0 is a hub, with repeated rows and loops.
fn graphs() -> impl Strategy<Value = Model> {
    (2_u32..24, any::<bool>()).prop_flat_map(|(n, directed)| {
        let row = (0..n, 0..n, 1_u32..8, -20_i64..20, any::<bool>());
        proptest::collection::vec(row, 0..90).prop_map(move |rows| {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|(s, d, w, t, hub)| (if hub { 0 } else { s }, d, f64::from(w) / 2.0, t))
                .collect();
            Model::new(n, directed, &rows)
        })
    })
}

/// Graphs of up to 400 nodes and two hubs, whose lists are longer than a first prefix
/// and overlap, so that `khop` decodes longer prefixes of a hub whose first neighbours
/// it has seen, and a search of a hub reads several parts of it.
fn hub_graphs() -> impl Strategy<Value = Model> {
    (50_u32..400, any::<bool>()).prop_flat_map(|(n, directed)| {
        let row = (0..n, 0..n, 0_u32..4);
        proptest::collection::vec(row, 0..1500).prop_map(move |rows| {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|(s, d, hub)| (if hub < 2 { hub } else { s }, d, f64::from(d), i64::from(s)))
                .collect();
            Model::new(n, directed, &rows)
        })
    })
}

fn directions() -> impl Strategy<Value = Direction> {
    prop_oneof![
        Just(Direction::Out),
        Just(Direction::In),
        Just(Direction::Both)
    ]
}

/// A deadline that never passes.
const NEVER: fn() -> bool = || false;

type Row = (u32, u32, u64, f64, i64, i64);

fn rows(e: &EdgeRows) -> Vec<Row> {
    let (w, f, l) = (e.weight.as_ref(), e.first.as_ref(), e.last.as_ref());
    (0..e.len())
        .map(|i| {
            (
                e.source[i],
                e.target[i],
                e.edges[i],
                w.unwrap()[i],
                f.unwrap()[i],
                l.unwrap()[i],
            )
        })
        .collect()
}

fn row(s: u32, t: u32, a: Agg) -> Row {
    (s, t, a.edges, a.weight, a.first, a.last)
}

/// The neighbours of `v` in `direction`, as the specification lists them.
fn near(m: &Model, v: u32, d: Direction) -> Vec<(u32, Agg)> {
    match d {
        _ if !m.directed => m.list(v, false),
        Direction::Out => m.list(v, false),
        Direction::In => m.list(v, true),
        Direction::Both => m.both(v),
    }
}

fn limit_cut(limit: u64, rows: usize, total: Option<u64>, reached: Option<Reached>) -> Truncated {
    Truncated {
        by: Cut::Limit,
        limit,
        rows: rows as u64,
        reached,
        total,
    }
}

/// The first `n` of `rows` by the column `by` (`edges`, `weight`, `first` or `last`), the highest
/// or the `lowest`, a tie for the one that comes first; in the order of `rows`.
fn first_of(rows: Vec<Row>, (by, lowest): (usize, bool), n: usize) -> Vec<Row> {
    let key = |r: &Row| [r.2 as f64, r.3, r.4 as f64, r.5 as f64][by];
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|&a, &b| {
        let order = key(&rows[b]).total_cmp(&key(&rows[a]));
        if lowest { order.reverse() } else { order }
    });
    order.truncate(n);
    order.sort_unstable();
    order.into_iter().map(|i| rows[i]).collect()
}

/// The order of the rows that nobody asked for another one of: the highest weight.
const HIGHEST: (usize, bool) = (1, false);

struct Neighbors {
    nodes: Vec<u32>,
    direction: Direction,
    limit: u64,
}

impl Query for Neighbors {
    type Out = (Vec<Row>, Option<Truncated>);
    fn run<S: Source>(&self, g: &QueryGraph<'_, S>) -> Self::Out {
        let mut r = g.reader(&Memory::unlimited()).unwrap();
        let e = r
            .neighbors(Asked::Many(&self.nodes), self.direction, self.limit, &NEVER)
            .unwrap();
        (rows(&e), e.truncated)
    }
}

fn neighbors_of(m: &Model, q: &Neighbors) -> (Vec<Row>, Option<Truncated>) {
    let (mut out, mut cut, mut done, mut all) = (Vec::new(), 0, BTreeSet::new(), 0);
    for &v in &q.nodes {
        if !done.insert(v) {
            continue;
        }
        let list = near(m, v, q.direction);
        cut += u64::from(list.len() as u64 > q.limit);
        all += list.len() as u64;
        let list = list.into_iter().map(|(u, a)| row(v, u, a)).collect();
        out.extend(first_of(list, HIGHEST, q.limit as usize));
    }
    let of = q.nodes.len() as u64;
    let nodes = Some(Reached::Nodes { cut, of });
    let truncated = (cut > 0).then(|| limit_cut(q.limit, out.len(), Some(all), nodes));
    (out, truncated)
}

struct Khop {
    node: u32,
    k: u32,
    direction: Direction,
    limit: u64,
}

impl Query for Khop {
    type Out = (Vec<(u32, u32)>, Option<Truncated>);
    fn run<S: Source>(&self, g: &QueryGraph<'_, S>) -> Self::Out {
        let mut r = g.reader(&Memory::unlimited()).unwrap();
        let h = r
            .khop(self.node, self.k, self.direction, self.limit, &NEVER)
            .unwrap();
        (hops(&h), h.truncated)
    }
}

fn hops(h: &Hops) -> Vec<(u32, u32)> {
    h.node
        .iter()
        .copied()
        .zip(h.distance.iter().copied())
        .collect()
}

/// Every node within `k` hops, ordered as § 2.12 says: by distance, then by the
/// position of the node's parent — the first node of the previous distance, in that
/// distance's order, with an edge to it — then by its position in the parent's list.
fn khop_order(m: &Model, q: &Khop) -> Vec<(u32, u32)> {
    let lists = |u| -> Vec<u32> {
        near(m, u, q.direction)
            .into_iter()
            .map(|(x, _)| x)
            .collect()
    };
    let mut dist = HashMap::from([(q.node, 0)]);
    let mut queue = VecDeque::from([q.node]);
    while let Some(u) = queue.pop_front() {
        let d = dist[&u];
        for x in lists(u) {
            if d < q.k && !dist.contains_key(&x) {
                dist.insert(x, d + 1);
                queue.push_back(x);
            }
        }
    }
    let mut levels = vec![vec![q.node]];
    for d in 1..=q.k {
        let previous = &levels[d as usize - 1];
        let mut level: Vec<(usize, usize, u32)> = dist
            .iter()
            .filter(|&(_, &e)| e == d)
            .map(|(&x, _)| {
                let (p, parent) = previous
                    .iter()
                    .enumerate()
                    .find(|(_, p)| lists(**p).contains(&x))
                    .unwrap();
                (p, lists(*parent).iter().position(|&y| y == x).unwrap(), x)
            })
            .collect();
        if level.is_empty() {
            break;
        }
        level.sort_unstable();
        levels.push(level.into_iter().map(|(_, _, x)| x).collect());
    }
    levels
        .iter()
        .enumerate()
        .flat_map(|(d, l)| l.iter().map(move |&x| (x, d as u32)))
        .collect()
}

fn khop_of(m: &Model, q: &Khop) -> (Vec<(u32, u32)>, Option<Truncated>) {
    let mut all = khop_order(m, q);
    let truncated = (all.len() as u64 > q.limit).then(|| {
        let hop = all[q.limit as usize].1;
        limit_cut(q.limit, q.limit as usize, None, Some(Reached::Hop(hop)))
    });
    all.truncate(q.limit as usize);
    (all, truncated)
}

struct Pairs {
    a: Vec<u32>,
    b: Vec<u32>,
    limit: u64,
}

impl Query for Pairs {
    type Out = (
        Vec<Row>,
        Option<Truncated>,
        Vec<bool>,
        Vec<(u32, u64, u64)>,
        Option<Truncated>,
    );
    fn run<S: Source>(&self, g: &QueryGraph<'_, S>) -> Self::Out {
        let mut r = g.reader(&Memory::unlimited()).unwrap();
        let e = r
            .edges_between(&self.a, &self.b, self.limit, &NEVER)
            .unwrap();
        let (x, y) = (self.a[0], self.b[0]);
        let common: Common = r.common_neighbors(x, y, self.limit).unwrap();
        let n = self.a.len().min(self.b.len());
        let ends = self.a[..n].iter().zip(&self.b);
        let has = ends.map(|(&a, &b)| r.has_edge(a, b).unwrap()).collect();
        let c = (0..common.neighbor.len())
            .map(|i| (common.neighbor[i], common.edges_a[i], common.edges_b[i]))
            .collect();
        (rows(&e), e.truncated, has, c, common.truncated)
    }
}

fn pairs_of(m: &Model, q: &Pairs) -> <Pairs as Query>::Out {
    let (a, b): (BTreeSet<u32>, BTreeSet<u32>) =
        (q.a.iter().copied().collect(), q.b.iter().copied().collect());
    let all: Vec<Row> = m
        .out
        .iter()
        .filter(|&(&(u, t), _)| {
            ((a.contains(&u) && b.contains(&t)) || (b.contains(&u) && a.contains(&t)))
                && (m.directed || u <= t)
        })
        .map(|(&(u, t), &g)| row(u, t, g))
        .collect();
    let total = all.len() as u64;
    let between =
        (total > q.limit).then(|| limit_cut(q.limit, q.limit as usize, Some(total), None));
    let n = q.a.len().min(q.b.len());
    let has = (0..n)
        .map(|i| m.out.contains_key(&(q.a[i], q.b[i])))
        .collect();
    let (x, y) = (q.a[0], q.b[0]);
    let (nx, ny) = (near(m, x, Direction::Both), near(m, y, Direction::Both));
    let common: Vec<(u32, u64, u64)> = nx
        .iter()
        .filter_map(|&(u, ax)| {
            let ay = ny.iter().find(|(w, _)| *w == u)?.1;
            (u != x && u != y).then_some((u, ax.edges, ay.edges))
        })
        .collect();
    let cut =
        (common.len() as u64 > q.limit).then(|| limit_cut(q.limit, q.limit as usize, None, None));
    let (all, mut common) = (first_of(all, HIGHEST, q.limit as usize), common);
    common.truncate(q.limit as usize);
    (all, between, has, common, cut)
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(48))]

    /// One reader and one set of rows reused for a run of queries answer each as a
    /// fresh reader does: what a query keeps for the next changes no answer.
    #[test]
    fn a_reused_reader_answers_as_a_fresh_one(
        m in hub_graphs(),
        asks in proptest::collection::vec((0_u32..400, 0_u32..4, directions(), 1_u64..300), 1..12),
    ) {
        let f = Fixture::new(m);
        let (out, inn) = (f.out.heap(), f.inn.as_ref().map(support::Stored::heap));
        let g = f.graph(&out, inn.as_ref());
        let memory = Memory::unlimited();
        let mut r = g.reader(&memory).unwrap();
        let (mut edges, mut ball) = (r.rows(), Hops::new(&memory));
        for (pick, k, direction, limit) in asks {
            let node = pick % f.model.n;
            let fresh = Khop { node, k, direction, limit }.run(&g);
            r.khop_into(node, k, direction, limit, &NEVER, &mut ball).unwrap();
            prop_assert_eq!((hops(&ball), ball.truncated), fresh);
            let nodes = [node, 0, 1, node];
            let fresh = Neighbors { nodes: nodes.to_vec(), direction, limit }.run(&g);
            r.neighbors_into(Asked::Many(&nodes), direction, limit, &NEVER, &mut edges).unwrap();
            prop_assert_eq!((rows(&edges), edges.truncated), fresh);
        }
    }

    #[test]
    fn neighbors_follow_the_model(
        m in graphs(),
        picks in proptest::collection::vec(any::<u32>(), 1..50),
        direction in directions(),
        limit in 1_u64..12,
    ) {
        let nodes: Vec<u32> = picks.iter().map(|p| p % m.n).collect();
        let f = Fixture::new(m);
        let q = Neighbors { nodes, direction, limit };
        prop_assert_eq!(on_every_source(&f, &q), neighbors_of(&f.model, &q));
    }

    #[test]
    fn khop_follows_the_order_of_the_specification(
        m in graphs(),
        pick in any::<u32>(),
        k in 0_u32..4,
        direction in directions(),
        limit in 1_u64..30,
    ) {
        let f = Fixture::new(m);
        let q = Khop { node: pick % f.model.n, k, direction, limit };
        let got = on_every_source(&f, &q);
        prop_assert_eq!(&got, &khop_of(&f.model, &q));
    }

    #[test]
    fn khop_on_hubs_follows_the_order_of_the_specification(
        m in hub_graphs(),
        pick in 0_u32..3,
        k in 1_u32..4,
        direction in directions(),
        limit in 1_u64..400,
    ) {
        let f = Fixture::new(m);
        let q = Khop { node: pick, k, direction, limit };
        prop_assert_eq!(on_every_source(&f, &q), khop_of(&f.model, &q));
        let n = Neighbors { nodes: vec![0, 1, pick], direction, limit: limit / 4 + 1 };
        prop_assert_eq!(on_every_source(&f, &n), neighbors_of(&f.model, &n));
    }

    #[test]
    fn pairs_follow_the_model(
        m in graphs(),
        a in proptest::collection::vec(any::<u32>(), 1..6),
        b in proptest::collection::vec(any::<u32>(), 1..6),
        limit in 1_u64..20,
    ) {
        let n = m.n;
        let q = Pairs {
            a: a.iter().map(|x| x % n).collect(),
            b: b.iter().map(|x| x % n).collect(),
            limit,
        };
        let f = Fixture::new(m);
        prop_assert_eq!(on_every_source(&f, &q), pairs_of(&f.model, &q));
    }

    #[test]
    fn pairs_on_hubs_follow_the_model(
        m in hub_graphs(),
        a in proptest::collection::vec(any::<u32>(), 0..200),
        b in proptest::collection::vec(any::<u32>(), 0..200),
        (x, y) in (0_u32..3, 0_u32..3),
        limit in 1_u64..400,
    ) {
        let n = m.n;
        let nodes = |hub: u32, more: &[u32]| {
            std::iter::once(hub).chain(more.iter().map(|x| x % n)).collect()
        };
        let q = Pairs { a: nodes(x, &a), b: nodes(y, &b), limit };
        let f = Fixture::new(m);
        prop_assert_eq!(on_every_source(&f, &q), pairs_of(&f.model, &q));
    }

    #[test]
    fn a_timeout_returns_a_prefix_of_the_rows(
        m in graphs(),
        pick in any::<u32>(),
        after in 0_u32..6,
    ) {
        let f = Fixture::new(m);
        let q = Khop { node: pick % f.model.n, k: 3, direction: Direction::Both, limit: 1000 };
        let (all, _) = khop_of(&f.model, &q);
        let source = f.out.heap();
        let inn = f.inn.as_ref().map(support::Stored::heap);
        let g = f.graph(&source, inn.as_ref());
        let asked = Cell::new(0);
        let deadline = || {
            asked.set(asked.get() + 1);
            asked.get() > after
        };
        let h = g.reader(&Memory::unlimited()).unwrap().khop(q.node, q.k, q.direction, q.limit, &deadline).unwrap();
        let got = hops(&h);
        prop_assert_eq!(&got[..], &all[..got.len()]);
        match h.truncated {
            Some(t) => prop_assert!(t.by == Cut::Timeout && t.rows == got.len() as u64),
            None => prop_assert_eq!(got.len(), all.len()),
        }
    }
}

/// Readers on 8 threads query one graph at once and answer as one reader does.
#[test]
fn many_threads_query_one_graph() {
    let edges: Vec<_> = (0..2000_u32)
        .map(|i| (i % 7, (i * 31 + 5) % 300, 1.0, 0))
        .collect();
    let f = Fixture::new(Model::new(300, true, &edges));
    let (out, inn) = (f.out.heap(), f.inn.as_ref().unwrap().heap());
    let g = f.graph(&out, Some(&inn));
    let ask = |r: &mut everygraph_query::Reader<'_, '_, _>, v: u32| {
        let h = r.khop(v, 2, Direction::Both, 50, &NEVER).unwrap();
        let e = r
            .neighbors(Asked::One(v), Direction::In, 9, &NEVER)
            .unwrap();
        (hops(&h), rows(&e))
    };
    let memory = Memory::unlimited();
    let mut one = g.reader(&memory).unwrap();
    let alone: Vec<_> = (0..300).map(|v| ask(&mut one, v)).collect();
    let together = par::with_threads(NonZeroUsize::new(8).unwrap(), || {
        par::map_ranges(300, NonZeroUsize::new(7).unwrap(), |range| {
            let mut r = g.reader(&memory).unwrap();
            range.map(|v| ask(&mut r, v as u32)).collect::<Vec<_>>()
        })
    })
    .unwrap();
    assert_eq!(together.concat(), alone);
}

#[test]
fn queries_refuse_what_they_cannot_do() {
    let m = Model::new(3, true, &[(0, 1, 1.0, 0), (1, 1, 1.0, 0)]);
    let f = Fixture::new(m);
    let out = f.out.heap();
    let lists = (&out, PairValues::default());
    let g = QueryGraph::new(lists, None, true).unwrap();
    let mut r = g.reader(&Memory::unlimited()).unwrap();
    let refused = [
        r.neighbors(Asked::One(0), Direction::In, 5, &NEVER).err(),
        r.neighbors(Asked::One(3), Direction::Out, 5, &NEVER).err(),
        r.neighbors(Asked::One(0), Direction::Out, 0, &NEVER).err(),
        r.edges_between(&[0], &[3], 5, &NEVER).err(),
        r.common_neighbors(0, 1, 5).err(),
        r.khop(7, 1, Direction::Out, 5, &NEVER).err(),
        r.has_edge(0, 3).err(),
        // Every list and what it says of its pairs is that of the same graph.
        QueryGraph::new((&out, f.out.pairs()), Some(lists), true).err(),
    ];
    for (i, error) in refused.into_iter().enumerate() {
        assert!(matches!(error, Some(Error::Invalid(_))), "{i}: {error:?}");
    }
    // A loop: `has_edge(a, a)`, and `v` its own neighbour once.
    assert!(r.has_edge(1, 1).unwrap() && !r.has_edge(0, 0).unwrap());
    let e = r.neighbors(Asked::One(1), Direction::Out, 5, &NEVER);
    let e = e.unwrap();
    assert_eq!(e.target.iter().copied().collect::<Vec<_>>(), [1]);
}

/// One node says how many neighbours it has in all; the rows of several say how many of them
/// have more, and a node that the graph does not have is a row without a value.
#[test]
fn a_cut_says_what_was_left_out_and_an_unknown_node_is_a_null_row() {
    let hub = (1..9).map(|v| (0, v, 1.0, 0)).chain([(3, 0, 1.0, 0)]);
    let f = Fixture::new(Model::new(9, true, &hub.collect::<Vec<_>>()));
    let (out, inn) = (f.out.heap(), f.inn.as_ref().unwrap().heap());
    let g = f.graph(&out, Some(&inn));
    let mut r = g.reader(&Memory::unlimited()).unwrap();
    let mut ask = |nodes, direction, limit| {
        let e = r.neighbors(nodes, direction, limit, &NEVER).unwrap();
        (
            rows(&e),
            (0..e.len())
                .filter(|&i| e.edges[i] == 0)
                .collect::<Vec<_>>(),
            e.truncated,
        )
    };
    let one = ask(Asked::One(0), Direction::Out, 3).2;
    assert_eq!(one, Some(limit_cut(3, 3, Some(8), None)));
    // The two directions share a neighbour, which is counted once.
    let both = ask(Asked::One(0), Direction::Both, 3).2;
    assert_eq!(both, Some(limit_cut(3, 3, Some(8), None)));
    let given = [Asked::UNKNOWN, 0, 3, Asked::UNKNOWN];
    let (all, nulls, cut) = ask(Asked::Many(&given), Direction::Out, 3);
    assert_eq!((all.len(), nulls), (6, vec![0, 5]));
    assert_eq!((all[4].0, all[4].1), (3, 0));
    let nodes = Some(Reached::Nodes { cut: 1, of: 4 });
    assert_eq!(cut, Some(limit_cut(3, 6, Some(11), nodes)));
    let none = r.edges_between(&[Asked::UNKNOWN, 3], &[0, Asked::UNKNOWN], 9, &NEVER);
    assert_eq!(rows(&none.unwrap()).len(), 2);
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(96))]

    /// The rows that are kept as they are read are the first ones of all the rows sorted, by any
    /// column and from either end, a tie in the order of the rows: the first of each node by its
    /// limit, and of these those that are shown. More of them than the buffer holds are dropped
    /// many times.
    #[test]
    fn ranked_rows_are_the_first_of_all_the_rows(
        m in hub_graphs(),
        keep in proptest::option::of(0_usize..600),
        by in 0_usize..4,
        lowest in any::<bool>(),
        limit in prop_oneof![Just(u64::MAX), 1_u64..300],
    ) {
        let f = Fixture::new(m);
        let (out, inn) = (f.out.heap(), f.inn.as_ref().map(support::Stored::heap));
        let g = f.graph(&out, inn.as_ref());
        let mut r = g.reader(&Memory::unlimited()).unwrap();
        let column = ["edges", "weight", "first", "last"][by];
        let by_column = if lowest { First::Lowest(column) } else { First::Highest(column) };
        let shown = Shown { by: by_column, rows: keep };
        let all: Vec<u32> = std::iter::once(Asked::UNKNOWN).chain(0..f.model.n).collect();
        let of = |v| near(&f.model, v, Direction::Both);
        let of = |v| of(v).into_iter().map(|(u, a)| row(v, u, a)).collect::<Vec<_>>();
        let every: Vec<Vec<Row>> = (0..f.model.n).map(of).collect();
        let (total, most) = (every.iter().map(Vec::len).sum::<usize>(), limit as usize);
        let cut = every.iter().filter(|rows| rows.len() > most).count() as u64;
        let left = every.into_iter().flat_map(|rows| first_of(rows, (by, lowest), most));
        let mut want: Vec<Row> = left.collect();
        // The node that the graph does not have is a row too, which none that is shown is.
        let rows_left = want.len() + 1;
        match keep.filter(|&keep| keep <= most) {
            Some(keep) => want = first_of(want, (by, lowest), keep),
            None => want.insert(0, (0, 0, 0, 0.0, 0, 0)),
        }
        let reached = Some(Reached::Nodes { cut, of: all.len() as u64 });
        let want_cut = (cut > 0).then(|| limit_cut(limit, rows_left, Some(total as u64 + 1), reached));
        let mut few = r.rows().showing(shown).unwrap();
        // Rows that are reused rank anew.
        for _ in 0..2 {
            r.neighbors_into(Asked::Many(&all), Direction::Both, limit, &NEVER, &mut few).unwrap();
            prop_assert_eq!(&rows(&few), &want);
            prop_assert_eq!(few.truncated, want_cut);
        }
    }
}
