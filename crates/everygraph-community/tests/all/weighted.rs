// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Communities of graphs with weights, directions or repeated pairs, kept in the file.
//!
//! - Oracle: on every graph of the oracle's corpus, by its column, by its numbers of
//!   edges and with its directions, the table and the modularity read back are those of the
//!   run bit for bit, every quotient graph is that of the weights in floating point, and
//!   `check` makes the hierarchy and the map tree again from the lists and the column.
//! - A tree of weights that are all one, or all four, is that of no weights, and a region
//!   whose weights alone hold two groups is split into them.
//! - A unit more in one weight of a quotient or sibling graph, a unit moved between two skews
//!   and another scale are found.
//! - The keys and the records name the weights, and nothing is stored under a key that names
//!   others; the bytes are the same at 1, 4 and 16 threads.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]

use std::collections::BTreeMap;

use everygraph_community::hierarchy::{self, Hierarchy, HierarchyError, PairWeight};
use everygraph_community::map::measure::{self, Counted};
use everygraph_community::map::{self, MapOptions, MapTree, StoredMap};
use everygraph_community::{
    Communities, CommunityTable, EdgeWeights, Objective, Options, leiden_weighted, weighted_table,
};
use everygraph_core::{ByteSource, Memory, MemorySource, NodeArray};
use everygraph_format::columns::ColumnType;
use everygraph_format::container::{Container, Provenance, ResultKey, Writer};
use everygraph_kernels::edge_map::{Raw, Settings};
use everygraph_oracle::corpus::{Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{Duplicates, Graph};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::reference;

use crate::hierarchy::{edges, forged, quotient_parts, replaced};
use crate::map::{Parts, rewritten, stored_siblings};
use crate::regions::{File, KEPT_LOOPS, Weights, graph, rows_of, with_ones, written};
use crate::support::{Lists, Plain, about, checked, nested, weighted_planted};
use crate::weights::on;

fn opened(bytes: &[u8]) -> Container<MemorySource<&[u8]>> {
    Container::open(MemorySource::new(bytes)).unwrap()
}

/// The graph of a file as Leiden reads it for a run.
struct Read<'a> {
    file: &'a [u8],
    lists: Lists,
    weight: PairWeight<'a>,
    options: Options,
}

impl<'a> Read<'a> {
    /// `file` is that of `g`, with `columns`.
    fn of(
        file: &'a [u8],
        g: &Graph,
        columns: &[(&str, &Weights)],
        weight: PairWeight<'a>,
        use_direction: bool,
    ) -> Self {
        let value = |rows: &[usize]| match weight {
            PairWeight::Edges => rows.len() as f64,
            PairWeight::Column(name) => {
                let column = columns.iter().find(|c| c.0 == name).unwrap();
                column.1.sum(rows).0
            }
        };
        let rows = rows_of(g);
        let (pairs, weights) = rows.iter().map(|(&p, rows)| (p, value(rows))).unzip();
        Self {
            file,
            lists: Lists::new(&(g.n, pairs, weights), use_direction),
            weight,
            options: Options {
                use_direction,
                ..Options::default()
            },
        }
    }

    fn graph(&self) -> (Raw<'_>, EdgeWeights<'_>) {
        let lists = Raw::new(&self.lists.offsets, &self.lists.targets).unwrap();
        let (out, inn) = (&self.lists.out[..], &self.lists.inn[..]);
        let weights = if self.options.use_direction {
            EdgeWeights::Directed { out, inn }
        } else {
            EdgeWeights::Pairs(out)
        };
        (lists, weights)
    }

    fn table(&self, membership: &[u32]) -> CommunityTable {
        let ((lists, weights), free) = (self.graph(), Memory::unlimited());
        weighted_table(&lists, weights, &free, Settings::default(), membership).unwrap()
    }

    /// A run, its hierarchy and its map tree in the file.
    fn kept(&self) -> Kept {
        let ((lists, weights), free) = (self.graph(), Memory::unlimited());
        let s = Settings::default();
        let found = leiden_weighted(&lists, weights, &free, s, &self.options).unwrap();
        let options = small(self.options, Objective::Modularity);
        let partition = values(&found.membership);
        let tree = map::build_weighted((&lists, weights), &free, s, &partition, &options).unwrap();
        let mut w = Writer::update(MemorySource::new(self.file.to_vec())).unwrap();
        let of = w.graph_identity().unwrap();
        let hierarchy = hierarchy::weighted_key(of, &self.options, self.weight).unwrap();
        let map = map::weighted_key(of, &options, self.weight).unwrap();
        let (about, g) = (self.about(), (&lists, weights));
        hierarchy::store_weighted(&mut w, &hierarchy, &about, g, &free, s, &found).unwrap();
        map::store_weighted(&mut w, &map, &about, g, &free, s, &tree).unwrap();
        w.commit().unwrap();
        Kept {
            bytes: w.into_sink().into_inner(),
            hierarchy,
            map,
            found,
        }
    }

    fn about(&self) -> Provenance {
        let file = opened(self.file);
        let mut about = about();
        about.inputs.extend(self.weight.input(&file).unwrap());
        about
    }
}

/// The options of a map tree that splits small regions.
fn small(leiden: Options, region_objective: Objective) -> MapOptions {
    MapOptions {
        leiden,
        region_objective,
        fan_out: 2..=8,
        leaf: 16,
        ..MapOptions::default()
    }
}

/// A graph file with the hierarchy and the map tree of one run.
struct Kept {
    bytes: Vec<u8>,
    hierarchy: ResultKey,
    map: ResultKey,
    found: Communities,
}

fn values<T: Copy>(of: &NodeArray<T>) -> Vec<T> {
    of.iter().copied().collect()
}

/// All that a table holds: its columns and its scale.
fn all(t: &CommunityTable) -> (Vec<Vec<i128>>, Option<i32>) {
    fn wide<T: Copy + Into<i128>>(of: &NodeArray<T>) -> Vec<i128> {
        of.iter().map(|&x| x.into()).collect()
    }
    let mut columns = vec![wide(&t.nodes), wide(&t.internal), wide(&t.volume)];
    columns.extend(t.skew.as_ref().map(wide));
    (columns, t.weight_scale)
}

/// The problems that the strictest readers find in `bytes`, one with `what` among them.
#[track_caller]
fn refused(bytes: &[u8], what: &str) {
    let report = checked(bytes);
    let found = report.problems.iter().any(|p| p.what.contains(what));
    assert!(found, "no {what:?} in {report:?}");
}

/// The names of the results that `check` could not compare with all that they come from.
fn unchecked(bytes: &[u8]) -> Vec<String> {
    let mut unchecked = checked(bytes).unchecked;
    unchecked.retain(|u| u.starts_with("results/"));
    unchecked
}

fn floats(weights: &[f64]) -> Weights {
    Weights::Float(ColumnType::Float64, weights.to_vec())
}

/// The weight of each pair of communities of `partition`, a kept loop inside.
fn quotient(p: &Projection, partition: &[u32]) -> BTreeMap<(u32, u32), f64> {
    let mut sums = BTreeMap::new();
    for u in 0..p.undirected.n() {
        let mut add = |v: usize, w: f64| {
            let (a, b) = (partition[u], partition[v]);
            *sums.entry((a.min(b), a.max(b))).or_insert(0.0) += w;
        };
        for e in p.undirected.range(u) {
            let v = p.undirected.targets[e] as usize;
            if v > u {
                add(v, p.undirected.weight_sum[e]);
            }
        }
        if p.kept_loops(u) > 0 {
            add(u, p.loop_weight[u]);
        }
    }
    sums
}

/// `kept` against the run it comes from and against `p`, the graph with the same weights.
fn compared(name: &str, read: &Read<'_>, kept: &Kept, p: &Projection) {
    let memory = Memory::unlimited();
    let file = opened(&kept.bytes);
    let report = checked(&kept.bytes);
    assert!(report.is_intact(), "{name}: {report:?}");
    assert_eq!(unchecked(&kept.bytes), [""; 0], "{name}");

    let h = Hierarchy::find(&file, &kept.hierarchy).unwrap().unwrap();
    let scale = kept.found.weight_scale.unwrap();
    for level in 1..=h.levels() {
        let membership = values(&h.membership(level, &memory).unwrap());
        let table = h.table(level, &memory).unwrap();
        assert_eq!(
            all(&table),
            all(&read.table(&membership)),
            "{name}, level {level}"
        );
        let mine = edges(&h, level);
        let sums = quotient(p, &membership);
        assert_eq!(mine.len(), sums.len(), "{name}, level {level}");
        for ((a, b, w), (pair, sum)) in mine.into_iter().zip(sums) {
            let w = w as f64 * 2_f64.powi(-scale);
            assert_eq!((a, b), pair, "{name}, level {level}");
            assert!((w - sum).abs() <= 1e-12 * sum, "{name}: {w} against {sum}");
        }
        let modularity = if read.options.use_direction {
            table.directed_modularity(1.0).unwrap()
        } else {
            let found = table.modularity(1.0);
            let oracle = reference::modularity(p, &membership, 1.0, true);
            assert!((found - oracle).abs() < 1e-12, "{name}: {found} {oracle}");
            found
        };
        if level == 1 {
            let run = kept.found.modularity;
            assert_eq!(modularity.to_bits(), run.to_bits(), "{name}");
        }
    }

    let tree = StoredMap::find(&file, &kept.map).unwrap().unwrap();
    let table = tree.table(&memory).unwrap();
    assert_eq!(table.weight_scale, Some(scale), "{name}");
    let leaf = values(&tree.membership(&memory).unwrap());
    let mut leaves = leaf.clone();
    leaves.sort_unstable();
    leaves.dedup();
    let dense = |l: &u32| leaves.binary_search(l).unwrap() as u32;
    let made = read.table(&leaf.iter().map(dense).collect::<Vec<_>>());
    for (at, &l) in leaves.iter().enumerate() {
        let of = |t: &CommunityTable, x: usize| (t.nodes[x], t.internal[x], t.volume[x]);
        assert_eq!(of(&table, l as usize), of(&made, at), "{name}, leaf {l}");
    }
    // It finds each pair of siblings that a pair of nodes joins, one of weight 0 too.
    let settings = Settings::default();
    measure::measure(&file, &tree, &Counted::Pairs, &memory, settings).unwrap();
}

#[test]
fn every_graph_of_the_oracle_gives_back_its_weighted_runs() {
    let (mut loops, mut both, mut repeated, mut zero, mut summed) = (0, 0, 0, 0, 0);
    for g in specs(Tier::Ci).iter().map(generate) {
        let rows = rows_of(&g);
        let ones = g.weight.is_none() && !g.directed && rows.values().all(|r| r.len() == 1);
        if g.n == 0 || ones {
            continue;
        }
        let column = floats(g.weight.as_deref().unwrap_or(&[]));
        let columns = [("w", &column)];
        let columns = &columns[..usize::from(g.weight.is_some())];
        let file = written(&g, columns).into_sink().into_inner();
        loops += usize::from(rows.keys().any(|&(u, v)| u == v));
        both += usize::from(
            g.directed
                && rows
                    .keys()
                    .any(|&(u, v)| u < v && rows.contains_key(&(v, u))),
        );
        repeated += usize::from(rows.values().any(|rows| rows.len() > 1));
        zero +=
            usize::from(!columns.is_empty() && rows.values().any(|rows| column.sum(rows).0 == 0.0));
        summed += usize::from(g.semantics.duplicates == Duplicates::Sum);
        let column = columns.iter().map(|&(name, _)| PairWeight::Column(name));
        for by in column.chain([PairWeight::Edges]) {
            let same = Graph {
                weight: g.weight.clone().filter(|_| by != PairWeight::Edges),
                ..g.clone()
            };
            let p = Projection::new(&same);
            for use_direction in [false, true] {
                if use_direction && !g.directed {
                    continue;
                }
                let read = Read::of(&file, &g, columns, by, use_direction);
                let name = format!("{} by {by}, directions {use_direction}", g.name);
                compared(&name, &read, &read.kept(), &p);
            }
        }
    }
    for seen in [loops, both, repeated, zero, summed] {
        assert!(seen > 0, "{:?}", [loops, both, repeated, zero, summed]);
    }
}

/// Two cliques that a pair of weight 0 joins, and a third that is joined to both.
fn a_pair_of_no_weight() -> (Graph, Vec<f64>) {
    let clique = |c: u32| (0..6).flat_map(move |i| (0..i).map(move |j| (6 * c + j, 6 * c + i)));
    let mut rows: Vec<(u32, u32)> = (0..3).flat_map(clique).collect();
    let mut weights = vec![1.5; rows.len()];
    rows.extend([(0, 6), (1, 12), (7, 13)]);
    weights.extend([0.0, 0.25, 0.25]);
    (graph(18, false, KEPT_LOOPS, &rows), weights)
}

#[test]
fn siblings_that_a_pair_of_weight_zero_joins_have_an_entry() {
    let (g, weights) = a_pair_of_no_weight();
    let column = floats(&weights);
    let columns = [("w", &column)];
    let file = written(&g, &columns).into_sink().into_inner();
    let read = Read::of(&file, &g, &columns, PairWeight::Column("w"), false);
    let kept = read.kept();
    let file = opened(&kept.bytes);
    let tree = StoredMap::find(&file, &kept.map).unwrap().unwrap();
    let siblings = stored_siblings(&tree);
    let quarter = 2_u64.pow(kept.found.weight_scale.unwrap().cast_unsigned() - 2);
    let mut weights: Vec<u64> = siblings.values().copied().collect();
    weights.sort_unstable();
    assert_eq!(weights, [0, 0, quarter, quarter, quarter, quarter]);
    let (free, settings) = (Memory::unlimited(), Settings::default());
    let m = measure::measure(&file, &tree, &Counted::Pairs, &free, settings).unwrap();
    let matrix = &m.parts.iter().find(|p| p.0 == "matrix").unwrap().1;
    assert_eq!(values(matrix), [1, 1, 1]);
}

/// The graph of the tests of damage and of threads: directed, with real weights, pairs that
/// repeat and kept loops, and its two weight columns.
fn directed() -> (Graph, [Weights; 2]) {
    let (n, mut rows, mut weights) = weighted_planted(12, 40, 200, 6, 5, true);
    rows.extend([(3, 3), (3, 3), (50, 50), (0, 1), (0, 1), (1, 0)]);
    weights.extend([0.3, 0.7, 1.1, 0.1, 0.2, 0.4]);
    let other = weights.iter().map(|w| w * 0.77 + 0.01).collect::<Vec<_>>();
    let g = graph(n, true, KEPT_LOOPS, &rows);
    (g, [floats(&weights), floats(&other)])
}

#[test]
fn a_unit_more_in_one_weight_is_found() {
    let (g, [a, _]) = directed();
    let columns = [("a", &a)];
    let file = written(&g, &columns).into_sink().into_inner();
    let memory = Memory::unlimited();
    let mut same_table = 0;
    for (by, use_direction) in [
        (PairWeight::Column("a"), false),
        (PairWeight::Column("a"), true),
        (PairWeight::Edges, false),
    ] {
        let kept = Read::of(&file, &g, &columns, by, use_direction).kept();
        let file = opened(&kept.bytes);
        let h = Hierarchy::find(&file, &kept.hierarchy).unwrap().unwrap();
        assert!(h.levels() > 1);
        for level in 1..=h.levels() {
            let nodes = h.count(level).unwrap();
            // An entry of the file has an event beyond its weight.
            let stored: BTreeMap<(u32, u32), u64> = edges(&h, level)
                .into_iter()
                .map(|(a, b, w)| ((a, b), w + 1))
                .collect();
            let with = |edges| {
                replaced(
                    &kept.bytes,
                    &kept.hierarchy,
                    &quotient_parts(level, nodes, edges),
                )
            };
            assert!(checked(&with(&stored)).is_intact());
            let mut changed = stored.clone();
            *changed.values_mut().next().unwrap() += 1;
            refused(
                &with(&changed),
                "its quotient graph does not hold its table",
            );
            // The same table: two units around a cycle of four communities.
            let cycle = |&(a, c): &(u32, u32)| {
                let next = |v: u32| (v + 1) % nodes;
                let ends = [(a, next(a)), (c, next(c)), (a, next(c)), (c, next(a))];
                let mut four = ends.map(|(x, y)| (x.min(y), x.max(y)));
                four.sort_unstable();
                let apart = four.windows(2).all(|w| w[0] != w[1]);
                let joined = ends.map(|(x, y)| (x.min(y), x.max(y)));
                (apart
                    && joined
                        .iter()
                        .all(|&(x, y)| x != y && stored.contains_key(&(x, y))))
                .then_some(joined)
            };
            if let Some(ends) = stored.keys().find_map(cycle) {
                same_table += 1;
                let mut changed = stored.clone();
                for (pair, more) in ends.iter().zip([true, true, false, false]) {
                    let w = changed.get_mut(pair).unwrap();
                    *w = if more { *w + 1 } else { *w - 1 };
                }
                refused(&with(&changed), "is not what its partition makes");
            }
            if use_direction {
                let skew = h.table(level, &memory).unwrap().skew.unwrap();
                let mut bits: Vec<u64> = skew.iter().map(|x| x.cast_unsigned()).collect();
                (bits[0], bits[1]) = (bits[0].wrapping_add(1), bits[1].wrapping_sub(1));
                let bytes = forged(
                    &kept.bytes,
                    &kept.hierarchy,
                    &format!("{level}/skew"),
                    &bits,
                );
                refused(&bytes, "skews that do not add up");
            }
        }
        let tree = StoredMap::find(&file, &kept.map).unwrap().unwrap();
        let mut parts = Parts::of(&tree, &file, &kept.map);
        assert!(checked(&parts.written(&kept.bytes, &kept.map)).is_intact());
        // The last region is a leaf.
        let mut wrapped = parts.clone();
        for x in crate::map::Read::path(&parts.parent, parts.parent.len() as u32 - 1) {
            wrapped.internal[x as usize] += 1 << 63;
        }
        let bytes = wrapped.written(&kept.bytes, &kept.map);
        refused(&bytes, "leaves whose counts are not those of the graph");
        *parts.siblings.values_mut().next().unwrap() += 1;
        let bytes = parts.written(&kept.bytes, &kept.map);
        refused(&bytes, "not what the tree makes of the graph");
    }
    assert!(same_table > 0);
}

#[test]
fn a_scale_that_is_not_that_of_the_weights_is_found() {
    let (g, [a, _]) = directed();
    let columns = [("a", &a)];
    let file = written(&g, &columns).into_sink().into_inner();
    let kept = Read::of(&file, &g, &columns, PairWeight::Column("a"), false).kept();
    let scale = kept.found.weight_scale.unwrap();
    for key in [&kept.hierarchy, &kept.map] {
        let with = |scale: Option<i32>| {
            let change = |about: &mut Provenance| match scale {
                Some(s) => about.parameters.insert(SCALE.into(), s.to_string()),
                None => about.parameters.remove(SCALE),
            };
            rewritten(&kept.bytes, key, |about, _| drop(change(about)), |_, _| {})
        };
        assert!(checked(&with(Some(scale))).is_intact());
        refused(
            &with(Some(scale - 1)),
            "a scale that is not that of its weights",
        );
        for none in [None, Some(i32::MAX)] {
            refused(&with(none), "no scale of its weights in its record");
        }
    }
}

const SCALE: &str = "run.weight_scale";

/// Files whose graph is not one that Leiden can have read for the result, each stored as if it
/// were: neither the hierarchy nor the map tree is checked against it.
#[test]
fn a_graph_whose_weights_cannot_be_read_is_refused() {
    let (g, [a, _]) = directed();
    let good = written(&g, &[("a", &a)]).into_sink().into_inner();
    let pairs = rows_of(&g).len();
    let column = PairWeight::Column("a");
    let Weights::Float(_, weights) = &a else {
        unreachable!("a column of floats")
    };
    let first = |x: f64| {
        let mut weights = weights.clone();
        weights[0] = x;
        written(&g, &[("a", &floats(&weights))])
            .into_sink()
            .into_inner()
    };
    let larger = Graph {
        n: g.n + 1,
        ..g.clone()
    };
    let larger = written(&larger, &[]).into_sink().into_inner();
    let undirected = Graph {
        directed: false,
        ..g.clone()
    };
    let cases = [
        (
            &g,
            with_sections(
                &good,
                "adjacency.in",
                &["index", "data", "events"],
                |name| section(&larger, name),
            ),
            PairWeight::Edges,
            false,
            "in-lists of another graph than the out-lists",
        ),
        (
            &g,
            with_ones(&good, "adjacency.out.pair", "a", pairs + 1),
            column,
            false,
            "a column of another length than the pairs",
        ),
        (
            &g,
            with_ones(&good, "adjacency.in.pair", "a", pairs - 1),
            column,
            true,
            "a column of another length than the pairs",
        ),
        (&g, first(-1.0), column, false, NO_WEIGHT),
        (&g, first(-1.0), column, true, NO_WEIGHT),
        (&g, first(f64::NAN), column, true, NO_WEIGHT),
        (&g, first(f64::INFINITY), column, false, NO_WEIGHT),
        (
            &undirected,
            written(&undirected, &[]).into_sink().into_inner(),
            PairWeight::Edges,
            true,
            "directions of a graph that has none",
        ),
        (
            &g,
            with_sections(&good, "adjacency.in", &["events"], |name| {
                // The padding after the offsets is not zero.
                let mut events = section(&good, name);
                *events.last_mut().unwrap() ^= 0xff;
                events
            }),
            PairWeight::Edges,
            false,
            "padding bits are not zero",
        ),
    ];
    for (g, file, weight, use_direction, what) in cases {
        let kept = Read::of(&file, g, &[("a", &a)], weight, use_direction).kept();
        let report = checked(&kept.bytes);
        for result in ["results/communities/", "results/map/"] {
            let named = report.problems.iter().any(|p| {
                let of = p.section.as_deref().is_some_and(|s| s.starts_with(result));
                of && p.what.contains(what)
            });
            assert!(named, "{result}: no {what:?} in {report:?}");
        }
    }
}

const NO_WEIGHT: &str = "a weight that is negative or not finite";

fn section(bytes: &[u8], name: &str) -> Vec<u8> {
    let file = opened(bytes);
    let mut section = vec![0; file.get(name).unwrap().len as usize];
    let whole = file.section(name).unwrap();
    whole.read_at(0, &mut section).unwrap();
    section
}

/// `bytes` with these sections of the adjacency `scope` made by `change`.
fn with_sections(
    bytes: &[u8],
    scope: &str,
    names: &[&str],
    change: impl Fn(&str) -> Vec<u8>,
) -> Vec<u8> {
    let mut w = Writer::update(MemorySource::new(bytes.to_vec())).unwrap();
    for name in names {
        let name = format!("{scope}.{name}");
        let old = w.remove(&name).unwrap();
        let record = old.provenance.as_deref();
        w.add_section(&name, old.kind, &change(&name), record)
            .unwrap();
    }
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// Two columns, the numbers of edges and the directions are results of their own, all in one
/// file; a column that changes takes away those that come from it.
#[test]
fn what_a_pair_weighs_and_the_directions_are_in_the_key() {
    let (g, [a, b]) = directed();
    let columns = [("a", &a), ("b", &b)];
    let mut bytes = written(&g, &columns).into_sink().into_inner();
    let mut keys = Vec::new();
    let weights = [
        PairWeight::Edges,
        PairWeight::Column("a"),
        PairWeight::Column("b"),
    ];
    for weight in weights {
        for use_direction in [false, true] {
            let kept = Read::of(&bytes, &g, &columns, weight, use_direction).kept();
            for key in [&kept.hierarchy, &kept.map] {
                assert_eq!(key.parameters()["weight"], weight.to_string());
                let direction = use_direction.to_string();
                assert_eq!(key.parameters()["use_direction"], direction);
            }
            keys.extend([kept.hierarchy, kept.map]);
            bytes = kept.bytes;
        }
    }
    let file = opened(&bytes);
    for key in &keys {
        assert!(file.find_result(key).unwrap().is_some());
    }
    assert_eq!(file.results().unwrap().len(), keys.len());
    let of = file.graph_identity().unwrap();
    let plain = hierarchy::key(of, &Options::default()).unwrap();
    assert!(!plain.parameters().contains_key("weight"));

    let changed = ["adjacency.out.pair", "adjacency.in.pair"]
        .iter()
        .fold(bytes, |b, scope| {
            with_ones(&b, scope, "a", rows_of(&g).len())
        });
    let file = opened(&changed);
    for key in &keys {
        let kept = key.parameters()["weight"] != "column a";
        assert_eq!(file.find_result(key).unwrap().is_some(), kept, "{key:?}");
    }
    let report = checked(&changed);
    assert!(report.is_intact(), "{report:?}");
}

/// Nothing is stored of weights that the key, the record or the communities do not have.
#[test]
fn a_result_is_stored_under_the_name_of_its_weights_alone() {
    let (g, [a, _]) = directed();
    let columns = [("a", &a)];
    let file = written(&g, &columns).into_sink().into_inner();
    let column = PairWeight::Column("a");
    let read = Read::of(&file, &g, &columns, column, false);
    let (lists, weights) = read.graph();
    let (free, s) = (Memory::unlimited(), Settings::default());
    let found = leiden_weighted(&lists, weights, &free, s, &read.options).unwrap();
    let mut w = Writer::update(MemorySource::new(file.clone())).unwrap();
    let of = w.graph_identity().unwrap();
    let store = |w: &mut File, key: &ResultKey, about: &Provenance, weights| {
        hierarchy::store_weighted(w, key, about, (&lists, weights), &free, s, &found)
    };
    let key = |o: &Options| hierarchy::weighted_key(of, o, column).unwrap();
    let directions = Options {
        use_direction: true,
        ..read.options
    };
    let about = read.about();
    for (key, about, what) in [
        (
            hierarchy::key(of, &read.options).unwrap(),
            &about,
            "does not name the weight",
        ),
        (key(&directions), &about, "one alone has directions"),
        (
            key(&read.options),
            &crate::support::about(),
            "does not name the column",
        ),
    ] {
        match store(&mut w, &key, about, weights) {
            Err(HierarchyError::Argument(e)) => assert!(e.contains(what), "{e}"),
            other => panic!("{what}: {other:?}"),
        }
    }
    match store(&mut w, &key(&read.options), &about, EdgeWeights::Unit) {
        Err(HierarchyError::Invalid(e)) => assert!(e.contains("other weights"), "{e}"),
        other => panic!("{other:?}"),
    }
    let one = leiden_weighted(&lists, EdgeWeights::Unit, &free, s, &read.options).unwrap();
    let (named, plain) = (
        key(&read.options),
        hierarchy::key(of, &read.options).unwrap(),
    );
    let mut unweighted = |key: &ResultKey, c: &Communities| {
        let stored = hierarchy::store(&mut w, key, &about, &lists, &free, s, c);
        stored.unwrap_err().to_string()
    };
    assert!(unweighted(&named, &one).contains("each pair weighs 1"));
    assert!(unweighted(&plain, &found).contains("other weights"));
    // A refusal leaves the writer as it was.
    store(&mut w, &key(&read.options), &about, weights).unwrap();

    // The numbers of edges of a graph that adds up its repeated pairs are a column.
    let mut g = g;
    g.semantics.duplicates = Duplicates::Sum;
    let file = written(&g, &[]).into_sink().into_inner();
    let read = Read::of(&file, &g, &[], PairWeight::Edges, false);
    let (lists, weights) = read.graph();
    let mut w = Writer::update(MemorySource::new(file.clone())).unwrap();
    let of = w.graph_identity().unwrap();
    let key = hierarchy::weighted_key(of, &read.options, PairWeight::Edges).unwrap();
    let found = leiden_weighted(&lists, weights, &free, s, &read.options).unwrap();
    let mut store = |about: &Provenance| {
        hierarchy::store_weighted(&mut w, &key, about, (&lists, weights), &free, s, &found)
    };
    let refused = store(&crate::support::about()).unwrap_err().to_string();
    assert!(refused.contains("does not name the column"), "{refused}");
    store(&read.about()).unwrap();
}

#[test]
fn a_weighted_result_has_the_same_bytes_on_any_number_of_threads() {
    let (g, [a, _]) = directed();
    let columns = [("a", &a)];
    let file = written(&g, &columns).into_sink().into_inner();
    for use_direction in [false, true] {
        let read = Read::of(&file, &g, &columns, PairWeight::Column("a"), use_direction);
        let one = on(1, || read.kept().bytes);
        for threads in [4, 16] {
            assert!(
                on(threads, || read.kept().bytes) == one,
                "{threads} threads"
            );
        }
    }
}

#[test]
fn a_tree_is_made_of_the_weights() {
    let (memory, s) = (Memory::unlimited(), Settings::default());
    let (n, mut rows) = nested(&[8, 6, 10], &[4, 2, 1, 0], 3);
    rows.extend((0..n).step_by(2).map(|v| (v, v)));
    let listed = Plain::from_pairs(n, &rows);
    let lists = listed.csr();
    let blocks: Vec<u32> = (0..n).map(|v| v / 48).collect();
    let all = (0..32)
        .flat_map(|v| (0..v).map(move |u| (u, v)))
        .collect::<Vec<_>>();
    let clique = Plain::from_pairs(32, &all);
    let clique = clique.csr();
    let halves: Vec<f64> = (0..32_u32)
        .flat_map(|v| (0..32).filter(move |&u| u != v).map(move |u| (u, v)))
        .map(|(u, v)| if u / 16 == v / 16 { 1.0 } else { 0.125 })
        .collect();
    for objective in [Objective::Modularity, Objective::Cpm] {
        let o = small(Options::default(), objective);
        let of = |t: &MapTree| {
            (
                t.parent.iter().copied().collect::<Vec<_>>(),
                values(&t.leaf),
            )
        };
        let plain = map::build(&lists, &memory, s, &blocks, &o).unwrap();
        assert!(plain.parent.len() > 60, "no region was split");
        for weight in [1.0, 4.0] {
            let weights = vec![weight; listed.targets.len()];
            let graph = (&lists, EdgeWeights::Pairs(&weights));
            let t = map::build_weighted(graph, &memory, s, &blocks, &o).unwrap();
            assert_eq!(of(&t), of(&plain), "{objective:?}, {weight}");
        }
        let one = map::build(&clique, &memory, s, &[0; 32], &o).unwrap();
        // At its own density the nodes of a clique gain nothing by being together, and nothing by
        // being apart: it is not cut.
        assert_eq!(one.parent.len(), 2, "{objective:?}");
        let graph = (&clique, EdgeWeights::Pairs(&halves));
        let two = map::build_weighted(graph, &memory, s, &[0; 32], &o).unwrap();
        let leaf = values(&two.leaf);
        assert_eq!(two.parent.len(), 4);
        assert!(
            (0..32).all(|v| (leaf[v] == leaf[0]) == (v < 16)),
            "{leaf:?}"
        );
    }
}
