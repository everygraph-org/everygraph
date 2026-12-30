// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A small graph looks like what it is: places that a person can judge by eye, by what is known
//! of each graph. A cut that the graph does not have, a group that is not turned toward its
//! links, or a hub pushed out of the middle fails here.
//!
//! - Crossings of straight links, counted pair by pair, and the stress of the places at their
//!   best scale (`Σ (α·|p_u − p_v| − d_uv)² / d_uv²` over the pairs of nodes, by the mean), with
//!   the distances `d` in the graph from a breadth-first search of every node.
//! - The places of hubs, and the regions of graphs with one community.

use everygraph_community::map::MapOptions;
use everygraph_core::Memory;

use crate::graphs::{Plain, karate};
use crate::layout::{Mapped, Read};

type Pairs = Vec<(u32, u32)>;

/// The co-appearances of the 77 characters of Les Misérables (Knuth, The Stanford `GraphBase`,
/// 1993), in the order of `NetworkX`: a node, then its neighbours of larger number.
const LES_MISERABLES: &str = "\
0: 1
1: 2..10
2: 3 10
3: 10
10: 11..15 23..29 31..38 43..44 48..49 51 55 58 64 68..72
12: 23
16: 17..23
17: 18..23 26 55
18: 19..23
19: 20..23
20: 21..23
21: 22..23
22: 23
23: 24..25 27 29..31
24: 25..27 41..42 50 68..70
25: 26..27 39..42 48 55 68..71 75
26: 27 43 49 51 54..55 72
27: 28..29 31 33 43 48 58 68..72
28: 44..45
29: 34..38
30: 31
34: 35..38
35: 36..38
36: 37..38
37: 38
39: 52 55
41: 42 55 57 62 68..71 75
46: 47..48
48: 55 57..66 68..69 71 73..76
49: 50..51 54..56
51: 52..55
54: 55
55: 56..59 61..65
57: 58..59 61..65 67
58: 59..66 70 76
59: 60..66
60: 61..66
61: 62..66
62: 63..66 76
63: 64..66 76
64: 65..66 76
65: 66 76
66: 76
68: 69..71 75
69: 70..71 75
70: 71 75
71: 75
73: 74";

fn les_miserables() -> (u32, Pairs) {
    let number = |x: &str| x.parse::<u32>().unwrap();
    let mut pairs = Vec::new();
    for row in LES_MISERABLES.lines() {
        let (a, others) = row.split_once(": ").unwrap();
        for some in others.split(' ') {
            let (from, to) = some.split_once("..").unwrap_or((some, some));
            pairs.extend((number(from)..=number(to)).map(|b| (number(a), b)));
        }
    }
    assert_eq!(pairs.len(), 254);
    (77, pairs)
}

/// The places of the nodes of a graph on its map, whose radius is 1.
struct Map {
    pairs: Pairs,
    at: Vec<[f64; 2]>,
    read: Read,
}

impl Map {
    fn new(name: &str, (n, pairs): (u32, Pairs)) -> Self {
        let lists = Plain::from_pairs(n, &pairs);
        let m = Mapped::new(name, lists, None, &MapOptions::default());
        let read = Read::of(&m, &m.laid(&Memory::unlimited(), 2).0);
        let mut discs = vec![[0.0, 0.0, 1.0]; read.parent.len()];
        let inside = |[a, b, c]: [f64; 3], [x, y, r]: [f32; 3]| {
            let [x, y, r] = [x, y, r].map(f64::from);
            [a + c * x, b + c * y, c * r]
        };
        for x in 1..discs.len() {
            discs[x] = inside(discs[read.parent[x] as usize], read.discs[x]);
        }
        let at = |(&leaf, &[x, y]): (&u32, &[f32; 2])| {
            let [x, y, _] = inside(discs[leaf as usize], [x, y, 0.0]);
            [x, y]
        };
        let at = read.leaf.iter().zip(&read.places).map(at).collect();
        Self { pairs, at, read }
    }

    /// Whether all nodes are in one leaf.
    fn whole(&self) -> bool {
        self.read.leaf.iter().all(|&l| l == self.read.leaf[0])
    }

    /// How far node `v` is from the centre of its leaf, whose radius is 1.
    fn off_centre(&self, v: usize) -> f64 {
        let [x, y] = self.read.places[v].map(f64::from);
        x.hypot(y)
    }

    /// The pairs of links that cross, those with a common node aside.
    fn crossings(&self) -> usize {
        let side = |a: u32, b: u32, c: u32| {
            let [a, b, c] = [a, b, c].map(|v| self.at[v as usize]);
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.0
        };
        let cross = |&(a, b): &(u32, u32), &(c, d): &(u32, u32)| {
            ![c, d].contains(&a)
                && ![c, d].contains(&b)
                && side(a, b, c) != side(a, b, d)
                && side(c, d, a) != side(c, d, b)
        };
        let of = |(i, p)| self.pairs[..i].iter().filter(|q| cross(p, q)).count();
        self.pairs.iter().enumerate().map(of).sum()
    }

    /// The stress of a connected graph.
    fn stress(&self) -> f64 {
        let n = self.at.len();
        let mut near = vec![Vec::new(); n];
        for &(a, b) in &self.pairs {
            near[a as usize].push(b as usize);
            near[b as usize].push(a as usize);
        }
        let (mut of_one, mut of_two, mut terms) = (0.0, 0.0, 0.0);
        for from in 0..n {
            let (mut hops, mut queue) = (vec![0_u32; n], vec![from]);
            let mut next = 0;
            while let Some(&u) = queue.get(next) {
                next += 1;
                for &v in &near[u] {
                    if v != from && hops[v] == 0 {
                        hops[v] = hops[u] + 1;
                        queue.push(v);
                    }
                }
            }
            assert_eq!(queue.len(), n, "a connected graph");
            for &to in &queue[1..] {
                let ([a, b], [c, d]) = (self.at[from], self.at[to]);
                let ratio = (a - c).hypot(b - d) / f64::from(hops[to]);
                (of_one, of_two, terms) = (of_one + ratio, of_two + ratio * ratio, terms + 1.0);
            }
        }
        // The best scale is `Σ ratio / Σ ratio²`.
        1.0 - of_one * of_one / of_two / terms
    }
}

/// A path of `spine` nodes, each with `legs` more of its own.
fn caterpillar(spine: u32, legs: u32) -> (u32, Pairs) {
    let along = (1..spine).map(|v| (v - 1, v));
    let beside = (0..spine * legs).map(|i| (i / legs, spine + i));
    (spine * (1 + legs), along.chain(beside).collect())
}

fn path(n: u32) -> (u32, Pairs) {
    (n, (1..n).map(|v| (v - 1, v)).collect())
}

fn cycle(n: u32) -> (u32, Pairs) {
    let (n, mut pairs) = path(n);
    pairs.push((n - 1, 0));
    (n, pairs)
}

fn grid(side: u32) -> (u32, Pairs) {
    let right = (0..side * side).filter(|v| v % side < side - 1);
    let down = 0..side * (side - 1);
    let pairs = right.map(|v| (v, v + 1)).chain(down.map(|v| (v, v + side)));
    (side * side, pairs.collect())
}

/// `count` nodes linked to each other, from the number `first` on.
fn clique(first: u32, count: u32) -> impl Iterator<Item = (u32, u32)> {
    (first..first + count).flat_map(move |a| (a + 1..first + count).map(move |b| (a, b)))
}

#[test]
fn a_star_has_its_hub_in_the_middle_at_any_size() {
    for leaves in [60, 300, 3_000, 100_000] {
        let map = Map::new("star", (leaves + 1, (1..=leaves).map(|v| (0, v)).collect()));
        assert!(map.whole(), "{leaves} leaves are cut");
        let hub = map.off_centre(0);
        assert!(hub < 0.001, "{leaves} leaves: the hub is at {hub}");
    }
}

#[test]
fn a_clique_and_hubs_with_the_same_neighbours_are_one_region() {
    for n in [100, 2_000] {
        let map = Map::new("clique", (n, clique(0, n).collect()));
        assert!(map.whole(), "a clique of {n} is cut");
    }
    let shared = (0..3).flat_map(|hub| (3..3_003).map(move |v| (hub, v)));
    let map = Map::new("hubs", (3_003, shared.collect()));
    assert!(map.whole(), "three hubs are cut");
    for hub in 0..3 {
        let at = map.off_centre(hub);
        assert!(at < 0.05, "hub {hub} is at {at}");
    }
}

#[test]
fn a_graph_that_can_be_drawn_without_crossings_has_none() {
    for (name, graph, most) in [
        ("path", path(100), 0.05),
        ("cycle", cycle(100), 0.05),
        ("caterpillar", caterpillar(25, 3), 0.06),
    ] {
        let map = Map::new(name, graph);
        assert_eq!(map.crossings(), 0, "{name}");
        let stress = map.stress();
        assert!(
            stress > 0.0 && stress < most,
            "{name}: a stress of {stress}"
        );
    }
}

/// Of the grids of 10 to 30 nodes a side, at most one in four has a crossing: a grid is cut
/// into regions, and a few of the links between those cross, on other grids with each seed.
#[test]
fn few_grids_have_a_crossing() {
    let (mut crossed, mut sides) = (Vec::new(), 0);
    for side in 10..=30 {
        let map = Map::new("grid", grid(side));
        let (crossings, stress) = (map.crossings(), map.stress());
        assert!(stress > 0.0 && stress < 0.1, "{side}: a stress of {stress}");
        if crossings > 0 {
            crossed.push((side, crossings));
        }
        sides += 1;
    }
    assert!(4 * crossed.len() <= sides, "{crossed:?} of {sides}");
}

/// Prints how many of the paths and cycles of 3 to 700 nodes cross themselves, and the smallest.
#[test]
#[ignore = "a count, no check: cargo test -p everygraph-map --test all cross_themselves -- --ignored --nocapture"]
#[expect(clippy::print_stderr, reason = "what it counts")]
fn paths_and_cycles_that_cross_themselves() {
    for (name, graph) in [("path", path as fn(u32) -> _), ("cycle", cycle)] {
        let crossed = |n| Some((n, Map::new(name, graph(n)).crossings())).filter(|c| c.1 > 0);
        let sizes: Vec<_> = (3..=700).filter_map(crossed).collect();
        eprintln!(
            "{name}: {} of 698 sizes, the smallest (nodes, crossings): {:?}",
            sizes.len(),
            sizes.first()
        );
    }
}

#[test]
fn groups_are_turned_toward_the_links_between_them() {
    for (name, graph, most) in [
        ("karate", karate(), 110),
        ("Les Misérables", les_miserables(), 1_000),
    ] {
        let map = Map::new(name, graph);
        let found = map.crossings();
        assert!(found <= most, "{name}: {found} crossings");
    }
    // The two ends of the one link between two cliques, against the centres of the two.
    let pairs = clique(0, 12)
        .chain(clique(12, 12))
        .chain([(0, 12)])
        .collect();
    let map = Map::new("two cliques", (24, pairs));
    let centre = |from: usize| {
        let sum = |i: usize| map.at[from..from + 12].iter().map(|p| p[i]).sum::<f64>() / 12.0;
        [sum(0), sum(1)]
    };
    let ([a, b], [c, d]) = (centre(0), centre(12));
    let between = (c - a).hypot(d - b);
    for end in [0, 12] {
        let [x, y] = map.at[end];
        let off = ((c - a) * (y - b) - (d - b) * (x - a)).abs() / between;
        let along = ((c - a) * (x - a) + (d - b) * (y - b)) / (between * between);
        assert!(
            off < 0.02 * between,
            "{end} is {off} beside the line of {between}"
        );
        assert!(
            (0.1..0.9).contains(&along),
            "{end} is not between the two: {along}"
        );
    }
}
