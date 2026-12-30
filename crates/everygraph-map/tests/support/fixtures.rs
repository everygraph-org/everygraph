// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The maps that every reader opens, and those that every reader refuses: for the tests,
//! and for `tools/check_egmap_readers.py` through the example `egmap_sample`.

use std::iter::repeat_n;

use everygraph_core::math::{cos, sin};
use everygraph_map::egmap::{LayerType, Node, Origin, Region, RegionKind, Tile, Weight, tile_id};
use serde_json::{Value, json};

use super::labels::pixels;
use super::map::{
    Map, Shape, TINY, add_category, add_layers, add_numbers, bare, chain, choose, city, corners,
    crowd, map_of, once, pyramid, pyramid_of, set_names, summary,
};
use super::raw::{Raw, gzip};
use super::search::{PAGE, Page};
use super::tree::{ROOT, Tree, is_new};
use super::{Disc, RULE, framing, sort_strings};

const SHAPE: Shape = Shape {
    seed: 1,
    directed: false,
    groups: false,
    nested: true,
    measures: &[0, 1, 2, 3, 4],
    names: None,
};

fn outside() -> Origin {
    Origin::Outside {
        name: "risk list".into(),
        kind: "dictionary".into(),
        digest: Some([0x77; 32]),
    }
}

/// An undirected graph with every array of a map of a whole graph: names, measures and
/// their links, a layer of each type.
pub fn full() -> Map {
    let mut map = pyramid_of(Shape {
        names: Some(|i, _| format!("région {i}")),
        ..SHAPE
    });
    // A weight that no measure of the map has.
    map.metadata.source.weight = Some(Weight::Sum("rating".into()));
    add_splits(&mut map);
    add_layers(&mut map);
    map
}

/// The strength of each split, with numbers that nobody computed.
fn add_splits(map: &mut Map) {
    let parents = map.u32s("regions.parent").clone();
    let is_split = |g: usize| (1..parents.len()).any(|i| parents[i] as usize == g);
    let of = |v: &dyn Fn(usize) -> f64| -> Vec<f64> {
        let all = 0..parents.len();
        all.map(|g| if is_split(g) { v(g) } else { 0.0 }).collect()
    };
    let weak = (0..parents.len()).map(|g| u8::from(is_split(g) && g % 2 == 1));
    map.set("regions.split.weak", weak.collect::<Vec<_>>());
    map.set("regions.split.with", of(&|g| 1000.5 + g as f64));
    map.set("regions.split.without", of(&|g| 1200.25 - g as f64));
}

/// A view of a directed graph, a chosen set of nodes among its steps.
pub fn directed() -> Map {
    let mut map = pyramid_of(Shape {
        seed: 7,
        directed: true,
        ..SHAPE
    });
    map.metadata.source.weight = Some(Weight::Events);
    choose(&mut map);
    map
}

/// A grouping by a column with nulls, and layers from outside the graph; some groups hold
/// nodes outside their children. Its main measure counts events.
pub fn grouped() -> Map {
    let mut map = pyramid_of(Shape {
        seed: 4,
        groups: true,
        measures: &[2, 1],
        names: Some(city),
        ..SHAPE
    });
    add_category(&mut map, "l1", outside(), |p| {
        [None, Some("low"), Some("high")][p as usize % 3]
    });
    let far = |p| (p % 4 != 2).then_some((p as i64 * 7919) % 1000 - 500);
    add_numbers(&mut map, "l2", LayerType::Int64, outside(), far, &[-500, 0]);
    add_numbers(&mut map, "l3", LayerType::Float32, outside(), far, &[]);
    map
}

/// A map of nodes at coordinates of their own.
pub fn placed() -> Map {
    pyramid_of(Shape {
        seed: 6,
        nested: false,
        ..SHAPE
    })
}

/// A small map with one layer of numbers and one of categories: what the edits of the
/// tests start from.
pub fn small() -> Map {
    let mut map = pyramid(3);
    add_numbers(
        &mut map,
        "l1",
        LayerType::Int32,
        outside(),
        |p| (p % 5 != 1).then_some(p as i64 - 9),
        &[-9, 0, 4],
    );
    add_category(&mut map, "l2", outside(), |p| {
        Some(["a", "b", "a"][p as usize % 3])
    });
    map
}

const KIND: [RegionKind; 4] = [
    RegionKind::Root,
    RegionKind::Community,
    RegionKind::Subcommunity,
    RegionKind::Aggregate,
];

/// A community that is the whole graph, and in it `nodes`.
pub fn alone(nodes: &[Disc], pairs: &[(usize, usize)]) -> Map {
    let names: Vec<String> = (1..=nodes.len()).map(|i| i.to_string()).collect();
    let nodes = nodes.iter().zip(&names).map(|(&d, name)| (1, d, &name[..]));
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.5, 0.5, 63.0 / 128.0))];
    let tree = Tree::of(&regions, &nodes.collect::<Vec<_>>());
    map_of(&tree, &once(pairs), Shape::default())
}

/// A community that is the whole graph, and in it a node with each of `names`.
fn named(names: &[String]) -> Map {
    let at = |i: usize| 0.2 + 0.1 * i as f32;
    let nodes = names.iter().enumerate();
    let nodes = nodes.map(|(i, name)| (1, (at(i % 7), at(i / 7), 0.02), &name[..]));
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.5, 0.5, 63.0 / 128.0))];
    let tree = Tree::of(&regions, &nodes.collect::<Vec<_>>());
    map_of(&tree, &once(&[(0, 1)]), Shape::default())
}

/// Names of every kind: of other spellings of one word, of one text for three nodes, of an address,
/// without a letter, of characters of 2, 3 and 4 bytes, and of more bytes than the search has: two
/// of them differ in the last, and one has a character over the place of the cut.
pub fn titles() -> Vec<String> {
    let long = |end: &str| format!("{}{end}", "Ä long title ".repeat(150));
    let short = [
        "Roma",
        "roma",
        "ROMA",
        "Romania",
        "roman",
        "",
        "Zürich",
        "Zu",
        "zürich",
        "名前",
        "😀 smile",
        "0x52908400098527886e0f7030069857d2e4169ee7",
        "same",
        "same",
        "same",
        "a b",
        "a",
        "\u{1}",
    ];
    let mut names: Vec<String> = short.map(str::to_owned).into();
    names.extend(["a", "b"].map(long));
    names.extend([1024, 1025].map(|n| "x".repeat(n)));
    names.push(format!("{}a", "名".repeat(400)));
    names
}

/// Of two types whose names are one letter in two cases, nodes that a text finds in several ways: up
/// to where the search cuts them, `a:a:…` is the same with a type before it and without. And letters
/// of two bytes, of which the first is the same.
fn alike() -> Raw {
    let long = "a:".repeat(800);
    let names = [&long, "a", &long, "è", "é", "ê"].map(str::to_owned);
    let types = json!([{"name": "a", "nodes": 2}, {"name": "A", "nodes": 4}]);
    let raw = Raw::of(&named(&names), 64).json(|m| m["node_types"] = types);
    raw.searched(&names, 2, |_, _, _| ())
}

/// Of a graph with the users 1, 2, 3 and 10, no place, and the films 1 to 4.
pub fn numbers() -> Vec<String> {
    [1, 2, 3, 10, 1, 2, 3, 4].map(|n: u32| n.to_string()).into()
}

/// These numbers, with their types, in chunks of `chunk` values.
pub fn typed(chunk: u32) -> Raw {
    let types = json!([
        {"name": "user", "nodes": 4}, {"name": "place", "nodes": 0}, {"name": "film", "nodes": 4}
    ]);
    Raw::of(&named(&numbers()), chunk).json(|m| m["node_types"] = types)
}

/// The search of a map with the names of [`titles`], in chunks of `chunk` values, with what `edit`
/// changes.
pub fn searched(chunk: u32, edit: impl FnMut(usize, usize, &mut Page)) -> Raw {
    let names = titles();
    Raw::of(&named(&names), chunk).searched(&names, 3, edit)
}

/// A community that is the whole graph and opens at zoom 1. Its nodes are drawn from zoom 2:
/// until there it has its count and its outline, and neither from there on.
pub fn opening() -> Map {
    let node = |i: usize| (1, (0.47 + 0.02 * i as f32, 0.5, 0.002), "node");
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.5, 0.5, 0.045))];
    let tree = Tree::of(&regions, &[node(0), node(1), node(2), node(3)]);
    map_of(&tree, &once(&[(0, 1), (2, 3)]), Shape::default())
}

/// The same, so small that no zoom draws its nodes: its outline stays.
pub fn closed() -> Map {
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.3, 0.6, 4e-7))];
    let node = |name| (1, (0.3, 0.6, 5e-8), name);
    let tree = Tree::of(&regions, &[node("a"), node("b")]);
    map_of(&tree, &once(&[(0, 1)]), Shape::default())
}

/// Two communities of one radius, one of two nodes and one of one. The nodes are drawn from
/// zoom 2, where the label and the outline of the second end; the first keeps its own.
pub fn lone() -> Map {
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], (0.3, 0.5, 0.1)),
        (0, KIND[1], (0.7, 0.5, 0.1)),
    ];
    let nodes = [
        (1, (0.25, 0.5, 0.002), "left"),
        (1, (0.35, 0.5, 0.002), "right"),
        (2, (0.7, 0.55, 0.002), "alone"),
    ];
    let pairs = once(&[(0, 1), (1, 2)]);
    map_of(&Tree::of(&regions, &nodes), &pairs, Shape::default())
}

/// The names of the nodes of [`grid`].
fn crossings() -> Vec<String> {
    (0..144).map(|v| format!("crossing {v}")).collect()
}

/// A road network of 12 by 12 crossings: four communities, each cut into four. No node
/// stands out, so each region has its count alone.
pub fn grid() -> Map {
    let mut regions = vec![(0, KIND[0], ROOT)];
    // The centre of a quarter of a square of half its side `s`.
    let quarter = |(x, y): (f32, f32), s: f32, q: usize| {
        let side = |odd: usize| if odd == 1 { s / 2.0 } else { -s / 2.0 };
        (x + side(q % 2), y + side(q / 2))
    };
    let centre = |q| quarter((0.5, 0.5), 0.34, q);
    regions.extend((0..4).map(|q| {
        let (x, y) = centre(q);
        (0, KIND[1], (x, y, 0.16))
    }));
    let part = |k: usize| quarter(centre(k / 4), 0.14, k % 4);
    regions.extend((0..16).map(|k| {
        let (x, y) = part(k);
        (1 + k / 4, KIND[2], (x, y, 0.045))
    }));
    let mut nodes = Vec::new();
    let mut pairs = Vec::new();
    for v in 0..144_usize {
        let (column, row) = (v % 12, v / 12);
        let k = row / 6 * 8 + column / 6 * 4 + row / 3 % 2 * 2 + column / 3 % 2;
        let (x, y) = part(k);
        let step = |i: usize| (i % 3) as f32 * 0.024 - 0.024;
        nodes.push((5 + k, (x + step(column), y + step(row), 0.008)));
        if column < 11 {
            pairs.push((v, v + 1));
        }
        if row < 11 {
            pairs.push((v, v + 12));
        }
    }
    let names = crossings();
    let nodes: Vec<(usize, Disc, &str)> = nodes
        .iter()
        .zip(&names)
        .map(|(&(home, disc), name)| (home, disc, &name[..]))
        .collect();
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// Two communities. In the first a sub-community of two parts: the nodes of the left one are
/// drawn from zoom 3, those of the right one from zoom 5. So the label of the sub-community
/// goes off at zoom 3, also in the tiles that hold none of these nodes, and that of the
/// community, which is larger, stays there.
pub fn uneven() -> Map {
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], (0.27, 0.5, 0.15)),
        (0, KIND[1], (0.75, 0.5, 0.2)),
        (1, KIND[2], (0.27, 0.5, 0.12)),
        (3, KIND[2], (0.21, 0.5, 0.05)),
        (3, KIND[2], (0.33, 0.5, 0.05)),
    ];
    let row = |home: usize, x: f32, r: f32, count: usize| {
        (0..count).map(move |i| (home, (x + (i as f32 - 1.0) * 0.03, 0.5, r)))
    };
    let nodes = row(4, 0.21, 0.001, 3).chain(row(5, 0.33, 0.000_3, 3));
    let mut nodes: Vec<(usize, Disc)> = nodes.chain(row(2, 0.75, 0.01, 2)).collect();
    // The last node of the left part is smaller, and drawn from zoom 4.
    nodes[2].1.2 = 0.000_5;
    let names: Vec<String> = (0..nodes.len()).map(|v| format!("node {v}")).collect();
    let nodes = nodes
        .iter()
        .zip(&names)
        .map(|(&(g, d), name)| (g, d, &name[..]));
    let tree = Tree::of(&regions, &nodes.collect::<Vec<_>>());
    let pairs = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (0, 6), (6, 7)];
    map_of(&tree, &once(&pairs), Shape::default())
}

/// A star of 40 nodes in one community, which has the name of its hub, with an only child
/// that fills it, and an aggregate that holds another one: the child and the inner aggregate
/// are not drawn, and what they hold is, but for one node that is too small for every zoom.
pub fn folded() -> Map {
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], (0.3, 0.5, 0.28)),
        (0, KIND[3], (0.8, 0.5, 0.18)),
        (1, KIND[2], (0.3, 0.5, 0.275)),
        (2, KIND[3], (0.75, 0.5, 0.1)),
        (2, KIND[1], (0.93, 0.5, 0.04)),
        (4, KIND[1], (0.7, 0.5, 0.04)),
        (4, KIND[1], (0.8, 0.5, 0.04)),
    ];
    let mut nodes = vec![(3, (0.3, 0.5, 0.05), "hub".to_owned())];
    for i in 1..40_usize {
        let (ring, place) = ((i - 1) / 13, (i - 1) % 13);
        let along = place as f32 * 0.03 - 0.18;
        let y = 0.6 + ring as f32 * 0.04;
        nodes.push((3, (0.3 + along, y, 0.009), format!("spoke {i}")));
    }
    for (home, x, count) in [(6, 0.7, 3), (5, 0.93, 2), (7, 0.8, 1)] {
        for i in 0..count {
            let disc = (x, 0.48 + i as f32 * 0.02, 0.006);
            nodes.push((home, disc, format!("0x{home}{i}{}", "a".repeat(38))));
        }
    }
    nodes.push((3, (0.3, 0.76, TINY.2), "lost".into()));
    let nodes: Vec<_> = nodes.iter().map(|(h, d, n)| (*h, *d, &n[..])).collect();
    let mut pairs: Vec<(usize, usize)> = (1..40).map(|v| (0, v)).collect();
    pairs.extend([(40, 41), (41, 42), (43, 44), (0, 45), (1, 43)]);
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// A community with its main node in the middle of 18 others: where its name comes, it covers 12
/// of them.
pub fn middle() -> Map {
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.5, 0.5, 0.3))];
    let mut nodes = vec![(1, (0.5, 0.5, 0.012), "in the middle".to_owned())];
    for (row, count) in [(-2_i8, 3_u8), (-1, 4), (0, 5), (1, 4), (2, 3)] {
        for i in 0..count {
            let x = f32::from(i) - f32::from(count - 1) / 2.0;
            if (row, x) != (0, 0.0) {
                let disc = (0.5 + 0.03 * x, 0.5 + 0.026 * f32::from(row), 0.012);
                nodes.push((1, disc, format!("around {}", nodes.len())));
            }
        }
    }
    let nodes: Vec<_> = nodes.iter().map(|(h, d, n)| (*h, *d, &n[..])).collect();
    let pairs: Vec<(usize, usize)> = (1..nodes.len()).map(|v| (0, v)).collect();
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// Two communities, each with its main node at the edge where the other is: the two names overlap
/// when that of the left one, which has the higher degree, comes, and the nodes of the right
/// community wait with theirs.
pub fn meeting() -> Map {
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], (0.27, 0.5, 0.22)),
        (0, KIND[1], (0.73, 0.5, 0.22)),
    ];
    let mut nodes = vec![
        (1, (0.44, 0.5, 0.02), "first of the left".to_owned()),
        (2, (0.56, 0.5, 0.02), "first of the right".to_owned()),
    ];
    let mut pairs = vec![(0, 1)];
    for i in 0..13_u8 {
        let (column, row) = (f32::from(i / 4 % 4), f32::from(i / 2 % 2));
        let (x, y) = (0.15 + 0.08 * column, 0.42 + 0.16 * row);
        let (home, x) = if i % 2 == 0 { (1, x) } else { (2, 1.0 - x) };
        pairs.push((home - 1, nodes.len()));
        nodes.push((home, (x, y, 0.02), format!("node {i}")));
    }
    let nodes: Vec<_> = nodes.iter().map(|(h, d, n)| (*h, *d, &n[..])).collect();
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// 300 communities of one node: those after the 256th have no hue (§ 3.2).
fn tops() -> Map {
    let disc = |i: usize, r| {
        (
            0.12 + 0.04 * (i % 20) as f32,
            0.2 + 0.04 * (i / 20) as f32,
            r,
        )
    };
    let mut regions = vec![(0, KIND[0], ROOT)];
    regions.extend((0..300).map(|i| (0, KIND[1], disc(i, 0.01))));
    let nodes: Vec<_> = (0..300).map(|i| (i + 1, disc(i, 0.005), "node")).collect();
    map_of(&Tree::of(&regions, &nodes), &[], Shape::default())
}

/// Three communities. The names of all stand in the middle before what they hold is seen. Then that of
/// the first goes to its outline. That of the second has no room there, for a node of the third is
/// right above it: it goes to the top. The third is small.
pub fn outlines() -> Map {
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], (0.26, 0.6, 0.2)),
        (0, KIND[1], (0.72, 0.6, 0.2)),
        (0, KIND[1], (0.72, 0.31, 0.09)),
    ];
    let mut nodes = Vec::new();
    for (home, (x, y, r)) in regions.iter().map(|g| g.2).enumerate().skip(1) {
        nodes.push((home, (x, y, 0.006), format!("hub {home}")));
        // The last one has a node more in the place of one, below.
        for i in 0..if home == 3 { 11 } else { 12_u8 } {
            let turn = std::f64::consts::TAU * f64::from(i) / 12.0;
            let [across, down] = [cos(turn), sin(turn)].map(|part| 0.7 * r * part as f32);
            let place = (x - across, y + down, 0.004);
            nodes.push((home, place, format!("node {home}-{i}")));
        }
    }
    nodes.push((3, (0.72, 0.393, 0.004), "node 3-11".to_owned()));
    let first = |home: usize| (home - 1) * 13;
    let mut pairs = vec![(first(1), first(2)), (first(2), first(3))];
    pairs.extend((1..=3).flat_map(|g| (1..13).map(move |i| (first(g), first(g) + i))));
    let nodes: Vec<_> = nodes.iter().map(|(h, d, n)| (*h, *d, &n[..])).collect();
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// Four pairs of nodes, each beside the other, whose names come as soon as both have room. Drawn as
/// wide as their characters are, most of them lie on each other: the fonts of the viewer do not have
/// all of these, and a figure has another width for each character than the builder counts.
pub fn beside() -> Map {
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], (0.5, 0.5, 0.4))];
    let names = [
        ["中文维基百科:1911-11-21", "中央电视台台:2011-11-21"],
        ["😀😀😀😀😀😀-1111111111", "😀😀😀😀😀😀-1111111112"],
        ["↮⇎↮⇎↮⇎↮⇎", "😀😀😀😀😀😀😀😀"],
        ["ⓐⓑⓒ-1111111111", "WWWWWWWW"],
    ];
    let mut nodes = Vec::new();
    for (y, pair) in [0.35, 0.45, 0.55, 0.65].into_iter().zip(names) {
        nodes.extend([(1, (0.44, y, 0.01), pair[0]), (1, (0.56, y, 0.01), pair[1])]);
    }
    let pairs: Vec<(usize, usize)> = (1..nodes.len()).map(|v| (0, v)).collect();
    map_of(&Tree::of(&regions, &nodes), &once(&pairs), Shape::default())
}

/// Discs that touch, and do not overlap: at the corner of a tile that one of them covers and the
/// other is not in, two communities, and a part and a node of one; and two nodes of that part.
pub fn touching() -> Map {
    touch(None)
}

/// The same, with one step more of radius in the second community, the node beside the part or a
/// node in the part, the first to the third.
fn touch(over: Option<usize>) -> Map {
    // A disc of radius `5 k` that ends at (x, y), above it on the left or below on the right.
    let above = |x: f32, y: f32, k: f32| (x - 3.0 * k, y - 4.0 * k, 5.0 * k);
    let below = |x: f32, y: f32, k: f32| (x + 3.0 * k, y + 4.0 * k, 5.0 * k);
    let below = |x, y, k, i| {
        let (x, y, r) = below(x, y, k);
        (x, y, if over == Some(i) { r.next_up() } else { r })
    };
    let (corner, inner, small) = ((0.5, 0.5), (15.0 / 32.0, 14.0 / 32.0), 1.0 / 16_384.0);
    let regions = [
        (0, KIND[0], ROOT),
        (0, KIND[1], above(corner.0, corner.1, 1.0 / 64.0)),
        (0, KIND[1], below(corner.0, corner.1, 1.0 / 64.0, 0)),
        (1, KIND[2], above(inner.0, inner.1, 1.0 / 128.0)),
    ];
    let nodes = [
        (3, above(0.4375, 0.40625, small), "a"),
        (3, below(0.4375, 0.40625, small, 2), "b"),
        (1, below(inner.0, inner.1, 1.0 / 512.0, 1), "touches"),
        (2, (0.55, 0.56, 0.0003), "c"),
    ];
    map_of(&Tree::of(&regions, &nodes), &[], Shape::default())
}

/// A root over 1,500 communities of three nodes: arrays of several of the least chunks.
pub fn siblings() -> Map {
    let mut rows = vec![(0, RegionKind::Root, 4500)];
    rows.extend(repeat_n((0, RegionKind::Community, 3), 1500));
    let mut map = bare(&rows);
    let names: Vec<String> = (0..1501).map(|i| format!("№ {i}")).collect();
    set_names(&mut map, &names);
    // Some regions have no value, and their 0 is no least value of the root.
    let ages = |p: u64| (p / 3 % 5 != 4).then_some((p * 7919 % 1000) as i64 + 1);
    add_numbers(
        &mut map,
        "l1",
        LayerType::Float32,
        outside(),
        ages,
        &[1, 300, 500],
    );
    // Bins above 0, and no value.
    add_numbers(
        &mut map,
        "l3",
        LayerType::Int32,
        outside(),
        |_| None,
        &[5, 6],
    );
    add_category(&mut map, "l2", outside(), |p| {
        Some(["b", "a", "b"][p as usize % 3])
    });
    map
}

/// A community cut into three, a pair between each two of them, and three nodes of its own,
/// one of which a pair joins to the first part: the matrix has less than what crosses the
/// edge of that one. Each has two siblings of as many pairs.
pub fn equals() -> Map {
    let part = (1, KIND[2], TINY);
    let regions = [(0, KIND[0], ROOT), (0, KIND[1], TINY), part, part, part];
    let nodes: Vec<_> = (0..12)
        .map(|v| ([2, 3, 4, 1][v / 3], TINY, "far"))
        .collect();
    let pairs = once(&[(0, 3), (0, 6), (3, 6), (0, 9)]);
    map_of(&Tree::of(&regions, &nodes), &pairs, Shape::default())
}

/// More arrays than the first 16 KiB can list.
pub fn many() -> Map {
    let mut map = bare(&[(0, RegionKind::Root, 9), (0, RegionKind::Community, 9)]);
    for i in 0..60 {
        // One name has every kind of character, and one layer the most bins there may be.
        let name = if i == 1 {
            "l_1-a".into()
        } else {
            format!("l{i}")
        };
        let bins: Vec<i64> = (0..if i == 0 { 256 } else { 0 }).collect();
        add_numbers(
            &mut map,
            &name,
            LayerType::Uint8,
            outside(),
            |p| Some(p as i64 + i),
            &bins,
        );
    }
    map
}

/// The maps that every reader opens.
pub fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    let mut full = Raw::of(&full(), 7)
        .json(|m| {
            m["time"] = json!({"unit": "days", "buckets": [1, 2]});
            m["layers"]["l7"]["approximate"] = true.into();
            m["layers"]["l12"]["approximate"] = false.into();
        })
        .with("attributes.age", 1, Some("attributes"))
        .with("time.events", 1, Some("time"))
        .with("search.tokens", 1, None);
    // Block 4: the values of a layer, one byte for each node of the tile.
    for (_, payload) in &mut full.tiles {
        payload.extend(4_u32.to_le_bytes());
        payload.extend(1_u32.to_le_bytes());
        payload.extend(8_u64.to_le_bytes());
        payload.extend([3, 0, 0, 0, 0, 0, 0, 0]);
    }
    let directed_pairs = Shape {
        seed: 9,
        directed: true,
        measures: &[1],
        ..SHAPE
    };
    let mut two_levels = Raw::of(&pyramid(1), 64);
    two_levels.leaves = (16, 5);
    let node = |x, r| (x, 0.5, r);
    vec![
        ("full", full.build()),
        ("directed", directed().write(7)),
        ("directed-pairs", pyramid_of(directed_pairs).write(7)),
        ("grouped", grouped().write(5)),
        ("placed", placed().write(9)),
        ("summary", summary(self::full(), 5).write(7)),
        (
            "summary-of-a-view",
            without_rows(summary(directed(), 3)).write(7),
        ),
        ("later", later().build()),
        ("many", many().write(4)),
        ("siblings", siblings().write(1)),
        ("equals", equals().write(8)),
        ("folded", folded().write(64)),
        ("middle", middle().write(64)),
        ("meeting", meeting().write(64)),
        ("beside", beside().write(64)),
        ("touching", touching().write(64)),
        ("outlines", outlines().write(64)),
        ("tops", tops().write(64)),
        ("uneven", uneven().write(64)),
        ("crowd", crowd(65_536).write(1 << 14)),
        (
            "grid",
            Raw::of(&grid(), 256)
                .searched(&crossings(), 8, |_, _, _| ())
                .build(),
        ),
        ("one-node", alone(&[node(0.5, 0.3)], &[]).write(64)),
        (
            "two-nodes",
            alone(&[node(0.27, 0.2), node(0.73, 0.2)], &[(0, 1)]).write(64),
        ),
        (
            "no-edge",
            alone(&[node(0.2, 0.1), node(0.5, 0.1), node(0.8, 0.1)], &[]).write(64),
        ),
        ("opening", opening().write(64)),
        // No node is drawn, so neither the outline nor the label ends.
        ("summary-of-one", summary(opening(), 5).write(64)),
        ("closed", closed().write(64)),
        (
            "lone",
            Raw::of(&lone(), 64)
                .searched(
                    &["left", "right", "alone"].map(str::to_owned),
                    2,
                    |_, _, _| (),
                )
                .build(),
        ),
        ("leaves", corners(100, 10).write(1024)),
        ("two-levels", two_levels.build()),
        ("deep", chain(255).write(100)),
        ("searched", searched(64, |_, _, _| ()).build()),
        (
            "typed",
            typed(64).searched(&numbers(), 2, |_, _, _| ()).build(),
        ),
        ("alike", alike().build()),
        // A map may say the types of its nodes and have no search.
        ("typed-without-search", typed(64).build()),
        ("empty", bare(&[(0, RegionKind::Root, 0)]).write(1)),
    ]
}

/// A summary map without the amounts between its regions, which it may leave out (§ 7).
fn without_rows(mut map: Map) -> Map {
    let rows = |name: &str| name.contains("matrix") || name.contains("outer");
    map.arrays.retain(|name, _| !rows(name));
    for m in &mut map.metadata.measures {
        m.between_regions = None;
    }
    map
}

/// A map with a name of each open list that no reader knows yet (§ 2.2), the main measure
/// and the layout among them, and an array of an element code that it does not know.
pub fn later() -> Raw {
    let mut map = pyramid_of(Shape { seed: 5, ..SHAPE });
    choose(&mut map);
    add_layers(&mut map);
    // One region of a kind to come, wherever a tile draws it.
    let odd = map.info.regions as usize - 1;
    map.u8s("regions.kind")[odd] = 9;
    for t in &mut map.tiles {
        for g in t.regions.iter_mut().filter(|g| g.id as usize == odd) {
            g.kind = RegionKind::Later(9);
        }
        uncover(t);
    }
    map.tiles.retain(is_new);
    let raw = Raw::of(&map, 7).json(|m| {
        let s = &mut m["source"];
        s["layout"] = json!({"kind": "hyperbolic", "curvature": -1});
        s["hierarchy"] = json!({"from": "federation", "digest": 7});
        s["weight"] = json!({"kind": "product", "of": ["a", "b"]});
        s["view"][0]["window"]["unit"] = "days".into();
        s["view"][0]["window"]["from"] = json!(2.5);
        s["view"][2] = json!({"sample": {"of": "edges", "share": 1e-2}});
        // The arrays of the measures and layers keep their names.
        m["measures"][0]["kind"] = "median".into();
        m["measures"][3]["type"] = "decimal512".into();
        m["layers"]["l3"] = json!({"type": "timestamp[us]", "origin": 1});
        m["layers"]["l4"]["origin"]["from"] = "oracle".into();
        m["layers"]["l5"]["origin"] = json!({"from": "outside", "name": "v", "type": "list(int8)"});
        m["future"] = json!([[], {}]);
    });
    raw.with("search.index", 200, None)
        .with("measures.m1.quantiles", 201, Some("measures"))
        .with("layers.l3.node.more", 202, Some("layers"))
        // Arrays that the metadata does not describe.
        .with("measures.m9.internal", 1, Some("measures"))
        .with("layers.l99.hist", 203, Some("layers"))
        .with("layers.l99.node", 1, Some("layers"))
        .with("glyphs", 1, None)
        .with("icons.shape", 1, Some("icons"))
}

/// Takes the covering region out of a tile.
pub fn uncover(t: &mut Tile) {
    let cover = std::mem::take(&mut t.cover);
    take_region(t, cover);
}

/// Takes the region `id` out of a tile, if it is there.
pub fn take_region(t: &mut Tile, id: u32) {
    t.regions.retain(|g| g.id != id);
    sort_strings(t);
}

/// What a map of another version is called.
pub const OTHER: &str = "another version of Everygraph wrote this map";

/// A name, a part of the error, and the file.
pub type Refused = Vec<(String, &'static str, Vec<u8>)>;

/// The maps that every reader refuses, each with words that every reader's error holds
/// and that name the rule: one that the open checks unless the name starts with `whole-`,
/// which only the whole-file check sees. Each map keeps the other rules.
pub fn refused() -> Refused {
    let mut out = Refused::new();
    let small = Raw::of(&small(), 5);
    let directed = Raw::of(&directed(), 64);
    let grouped = Raw::of(&grouped(), 64);
    let summary = Raw::of(&summary(full(), 5), 64);
    sourced(&mut out, &small);
    counted(&mut out, &small);
    misplaced(&mut out, &directed, &summary);
    written(&mut out, &small);
    listed(&mut out, &small, &directed, &grouped, &summary);
    whole(&mut out, &small, &directed, &grouped);
    disagreeing(&mut out, &small, &directed, &grouped, &summary);
    outside_the_children(&mut out, &grouped);
    typed_wrong(&mut out, &small, &summary);
    searched_wrong(&mut out, &summary);
    out.extend(framing::refused());
    out
}

/// `raw` with another value at `path` of its metadata, or none.
fn edited(
    raw: &Raw,
    name: &str,
    what: &'static str,
    path: &str,
    value: Option<Value>,
) -> (String, &'static str, Vec<u8>) {
    let raw = raw.clone().json(|m| put(m, path, value));
    (name.into(), what, raw.build())
}

fn digest() -> Value {
    json!("5c".repeat(32))
}

/// Metadata without a required key, or of another source.
fn sourced(out: &mut Refused, small: &Raw) {
    for key in [
        "format",
        "version",
        "name",
        "description",
        "attribution",
        "zoom",
        "undrawn_nodes",
        "source",
        "measures",
        "levels",
        "source/graph",
        "source/nodes",
        "source/edges",
        "source/directed",
        "source/view",
        "source/hierarchy",
        "source/weight",
        "source/layout",
        "source/engine",
        "source/seed",
        "measures/0/scale",
        "measures/1/between_regions",
        "measures/1/between_nodes",
        "measures/1/between_nodes/least",
        "measures/4/between_regions/most",
        "levels/0/weak",
        "layers/l1/title",
    ] {
        let name = format!("no-{}", key.replace('/', "-"));
        out.push(edited(small, &name, "has no", key, None));
    }
    let window = |unit: Value, from: Value, to: Value| json!([{"window": {"column": "at", "unit": unit, "from": from, "to": to}}]);
    let nodes = small.info.nodes;
    for (name, what, path, value) in [
        ("format-other", "format is not", "format", json!("egmap")),
        ("version-1", OTHER, "version", json!("1.0")),
        ("version-after", OTHER, "version", json!("0.5")),
        ("version-0x", "version is not", "version", json!("0.x")),
        (
            "undrawn-more",
            "undrawn_nodes is not",
            "undrawn_nodes",
            json!(nodes + 1),
        ),
        ("zoom-text", "node_px is not", "zoom/node_px", json!("1")),
        ("graph-short", "graph is not", "source/graph", json!("ab")),
        (
            "graph-capital",
            "graph is not",
            "source/graph",
            json!("A7".repeat(32)),
        ),
        (
            "nodes-float",
            "nodes is not",
            "source/nodes",
            json!(nodes as f64),
        ),
        ("nodes-fewer", "fewer", "source/nodes", json!(1)),
        (
            "step-empty",
            "a step of the view",
            "source/view",
            json!([{}]),
        ),
        ("time-not-an-object", "time is not", "time", json!([])),
        (
            "scale-of-an-integer",
            "scale does not go with its type",
            "layers/l1/scale",
            json!(2),
        ),
        // A key that a JSON library may take for its own (§ 2.2), in a step that is kept
        // as its text.
        (
            "reserved-key",
            "is reserved",
            "source/view",
            json!([{"sample": [{"$serde_json::private::RawValue": "1"}]}]),
        ),
        ("nodes-more", "fewer", "source/nodes", json!(nodes + 1)),
        ("edges-fewer", "fewer", "source/edges", json!(0)),
        (
            "directed-text",
            "directed is not",
            "source/directed",
            json!("no"),
        ),
        ("seed-number", "seed is not", "source/seed", json!(1)),
        ("seed-zeros", "seed is not", "source/seed", json!("007")),
        ("seed-plus", "seed is not", "source/seed", json!("+7")),
        ("seed-minus-zero", "seed is not", "source/seed", json!("-0")),
        (
            "seed-large",
            "seed is not",
            "source/seed",
            json!("18446744073709551616"),
        ),
        ("view-empty", "view is not", "source/view", json!([])),
        (
            "view-two-keys",
            "one key",
            "source/view",
            json!([{"edges": "a", "nodes": "b"}]),
        ),
        (
            "window-open",
            "from is not",
            "source/view",
            window(json!("s"), Value::Null, Value::Null),
        ),
        (
            "window-backwards",
            "from is not",
            "source/view",
            window(Value::Null, json!("3"), json!("2")),
        ),
        (
            "window-number",
            "from is not",
            "source/view",
            window(Value::Null, json!(3), Value::Null),
        ),
        (
            "window-unit-number",
            "unit is not",
            "source/view",
            window(json!(1), json!("3"), Value::Null),
        ),
        (
            "node-set-no-digest",
            "has no",
            "source/view",
            json!([{"node_set": {"nodes": nodes}}]),
        ),
        (
            "node-set-fewer",
            "nodes of the map",
            "source/view",
            json!([{"node_set": {"nodes": nodes - 1, "digest": digest()}}]),
        ),
        (
            "node-set-more",
            "nodes of the map",
            "source/view",
            json!([{"node_set": {"nodes": nodes + 1, "digest": digest()}}]),
        ),
        (
            "layer-approximate-text",
            "approximate is not",
            "layers/l1/approximate",
            json!("yes"),
        ),
        (
            "origin-no-digest",
            "has no",
            "source/hierarchy",
            json!({"from": "column", "name": "city"}),
        ),
        (
            "origin-short-key",
            "key is not",
            "source/hierarchy/key",
            json!("00"),
        ),
        (
            "weight-text",
            "weight is not",
            "source/weight",
            json!("pairs"),
        ),
        (
            "weight-of-no-column",
            "has no ",
            "source/weight",
            json!({"kind": "sum"}),
        ),
        (
            "weight-of-pairs-with-a-column",
            "column does not go with its",
            "source/weight/column",
            json!("rating"),
        ),
        ("weak-number", "weak is not", "levels/0/weak", json!(0)),
        (
            "layout-text",
            "layout is not",
            "source/layout",
            json!("nested-discs"),
        ),
    ] {
        out.push(edited(small, name, what, path, Some(value)));
    }
}

/// Other types of the nodes.
fn typed_wrong(out: &mut Refused, small: &Raw, summary: &Raw) {
    let types = |types: &[(&str, u64)]| {
        let types = types.iter();
        types
            .map(|(name, nodes)| json!({"name": name, "nodes": nodes}))
            .collect()
    };
    let all = small.info.nodes;
    for (name, what, value) in [
        ("none", "one type or more", types(&[])),
        (
            "fewer",
            "have the nodes of the map",
            types(&[("user", all - 1)]),
        ),
        (
            "more",
            "have the nodes of the map",
            types(&[("user", all), ("film", 1)]),
        ),
        (
            "past-64-bits",
            "have the nodes of the map",
            types(&[("a", u64::MAX), ("b", all + 1)]),
        ),
        ("twice", "a name each", types(&[("user", all), ("user", 0)])),
        ("colon", "names of types", types(&[("a:b", all)])),
        ("comma", "names of types", types(&[("a,b", all)])),
        ("control", "names of types", types(&[("a\u{85}", all)])),
        ("empty", "names of types", types(&[("", all)])),
        ("long", "names of types", types(&[(&"a".repeat(256), all)])),
        ("number", "name is not", json!([{"name": 1, "nodes": all}])),
        ("no-nodes", "nodes", json!([{"name": "user"}])),
    ] {
        let name = format!("types-{name}");
        out.push(edited(small, &name, what, "node_types", Some(value)));
    }
    let of_summary = types(&[("user", summary.info.nodes)]);
    out.push(edited(
        summary,
        "types-in-a-summary",
        "node_types",
        "node_types",
        Some(of_summary),
    ));
}

/// A search with another form, or whose pages disagree (§ 5.7).
fn searched_wrong(out: &mut Refused, summary: &Raw) {
    // The readers find what is wrong with the index from its two sides.
    const ANY: &str = "a page of search";
    let good = searched(64, |_, _, _| ());
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((name.into(), what, raw.build()));
    };
    let without = |level: usize| {
        let mut raw = good.clone();
        raw.arrays.retain(|a| a.name != format!("search.{level}"));
        raw
    };
    raw("search-without-names", "is missing", without(0));
    raw("search-without-a-level", "is missing", without(1));
    raw(
        "search-without-its-root",
        "no level of an index",
        without(2),
    );
    raw(
        "search-of-wide-values",
        "search.0",
        good.clone().array("search.0", |a| {
            (a.code, a.width, a.chunk) = (2, 2, a.chunk / 2);
            let odd = a.bytes.len() % 2;
            a.bytes.extend(vec![0; odd]);
        }),
    );
    raw(
        "search-of-small-pages",
        "has no pages",
        good.clone().array("search.0", |a| a.chunk = 4095),
    );
    raw(
        "search-of-an-unknown-type",
        "is missing",
        good.clone().array("search.1", |a| a.code = 200),
    );
    let mut above = good.clone();
    let root = above.data("search.2").to_vec();
    above = above.with("search.3", 1, None).array("search.3", |a| {
        (a.chunk, a.bytes) = (4096, root);
    });
    raw("search-of-two-roots", "no level of an index", above);
    let mut many = good.clone();
    for k in 3..17 {
        many = many.with(&format!("search.{k}"), 1, None);
    }
    raw("search-of-17-levels", "more than 16 levels", many);
    let empty = Raw::of(&bare(&[(0, RegionKind::Root, 0)]), 4);
    raw(
        "search-without-nodes",
        "search.",
        empty.searched(&["a".into()], 1, |_, _, _| ()),
    );
    raw(
        "search-in-a-summary",
        "a summary map holds the array",
        summary.clone().searched(&["a".into()], 1, |_, _, _| ()),
    );
    raw(
        "search-of-equal-levels",
        "no level of an index",
        good.clone()
            .array("search.1", |a| a.bytes.resize(8 * PAGE, 0)),
    );
    // A page that no index names, after the last one of a level, which is then as long as the
    // others; and one between two others.
    for (name, level, last) in [("names", 0, 7), ("index", 1, 2)] {
        let mut wrong = searched(64, |k, page, of| {
            if (k, page) == (level, last) {
                of.after = vec![0; PAGE - of.bytes(true).len()];
            }
        });
        wrong = wrong.array(&format!("search.{level}"), |a| {
            a.bytes.extend(b"no page of any kind");
        });
        raw(&format!("whole-search-unnamed-{name}"), ANY, wrong);
    }
    let mut page = b"no page of any kind".to_vec();
    page.resize(PAGE, 0);
    let len = gzip(&page).len() as u64;
    let wrong = searched(64, |level, i, of| {
        if level == 1 && i > 0 {
            of.head[2] += 1;
            of.head[3] += len;
        }
    });
    raw(
        "whole-search-unnamed-between",
        ANY,
        wrong.array("search.0", |a| {
            a.bytes.splice(3 * PAGE..3 * PAGE, page);
        }),
    );
    // Of two nodes with one name, the second is on the next page.
    raw(
        "whole-typed-search-goes-on",
        "whether its last text goes on",
        typed(64).searched(&numbers(), 2, |level, page, of| {
            if (level, page) == (0, 1) {
                assert_eq!(std::mem::take(&mut of.head[2]), 1);
            }
        }),
    );
    let short = good.data("search.1").len() - 1;
    raw(
        "whole-search-cut",
        "a page of search",
        good.clone().array("search.1", |a| a.bytes.truncate(short)),
    );

    type Edit = fn(&mut Page);
    let pages: [(&str, &'static str, (usize, usize), Edit); 40] = [
        ("before", "other names", (0, 1), |p| p.head[0] += 1),
        ("count", ANY, (0, 1), |p| p.head[1] -= 1),
        ("no-name", "no text", (0, 1), |p| p.head[1] = 0),
        ("many-names", "no text, or more", (0, 1), |p| {
            p.head[1] = 1 << 60;
        }),
        ("more-is-2", "goes on or not", (0, 1), |p| p.head[2] = 2),
        ("goes-on", "its last", (0, 1), |p| p.head[2] ^= 1),
        ("the-end-goes-on", "goes on", (0, 7), |p| p.head[2] = 1),
        ("bytes", "the bytes that it says", (0, 1), |p| {
            p.head[3] += 1;
        }),
        ("length", "the bytes that it says", (0, 1), |p| {
            p.parts[1][0] += 1;
        }),
        // Without its last letter the name is in order, and all others are as they were.
        ("last-length", "the bytes that it says", (0, 1), |p| {
            p.parts.last_mut().unwrap()[0] -= 1;
        }),
        ("shares-more", "shares more", (0, 1), |p| {
            p.parts[1][1] = 1 << 40;
        }),
        ("shares-before-it", "shares more", (0, 1), |p| {
            p.parts[0][1] = 1;
        }),
        ("too-long", "too long", (0, 1), |p| p.parts[0] = [1029, 0]),
        ("beginning-too-long", "longer than the least", (0, 5), |p| {
            p.parts[1][0] += 1;
            p.head[3] += 1;
            p.texts.insert(1024, b'x');
        }),
        // One length more and the next one less: no name of the page is as it was.
        ("lengths-shift", ANY, (0, 1), |p| {
            p.parts[0][0] += 1;
            p.parts[1][0] -= 1;
        }),
        ("not-utf-8", "not UTF-8", (0, 7), |p| {
            *p.texts.last_mut().unwrap() = 0xFF;
        }),
        // The names around it are in order and as they were.
        ("not-utf-8-within", "not UTF-8", (0, 2), |p| {
            assert_eq!(std::mem::replace(&mut p.texts[3], 0xFF), 0xBC);
        }),
        ("bytes-after", "after its content", (0, 1), |p| {
            p.after = vec![0, 1];
        }),
        ("cut", ANY, (0, 7), |p| p.beside.clear()),
        ("names-order", "not in order", (0, 0), |p| p.texts[0] = b'z'),
        ("below-its-page", "not in order", (0, 1), |p| {
            p.texts[0] = b'!';
        }),
        ("past-its-bound", ANY, (0, 0), |p| p.texts[1] = b'S'),
        // Of three nodes of one name.
        ("nodes-order", "not in order", (0, 4), |p| {
            p.beside = vec![26, 1, 4];
        }),
        ("no-such-node", "does not have", (0, 1), |p| {
            p.beside[2] = 2000;
        }),
        ("node-below-0", "does not have", (0, 1), |p| p.beside[0] = 1),
        ("node-twice", "is twice in search.0", (0, 1), |p| {
            p.beside = vec![0, 0, 6];
        }),
        ("name-of-another", "another name", (0, 1), |p| {
            p.texts[1] = b'\'';
        }),
        ("index-before", ANY, (1, 1), |p| p.head[0] += 1),
        ("index-child", ANY, (1, 1), |p| p.head[2] -= 1),
        ("index-start", ANY, (1, 0), |p| p.head[3] += 1),
        ("index-place", ANY, (1, 2), |p| p.beside[0] -= 1),
        ("index-shifts", ANY, (1, 0), |p| {
            p.beside[0] -= 1;
            p.beside[2] += 1;
        }),
        ("index-names", ANY, (1, 0), |p| {
            p.beside[1] += 1;
            p.beside[3] -= 1;
        }),
        ("index-bound", ANY, (1, 1), |p| {
            *p.texts.last_mut().unwrap() = 0;
        }),
        ("index-below-its-page", ANY, (1, 1), |p| p.texts[0] = b'!'),
        ("index-bounds-order", ANY, (1, 1), |p| p.texts[0] = 0xFF),
        // Fewer names than the root says, up to the last page below it.
        ("index-names-fewer", ANY, (1, 0), |p| p.beside[5] -= 1),
        // The first name after a page is its bound.
        ("index-bound-is-a-name", "a bound is", (1, 0), |p| {
            p.texts.splice(1..1, *b"OMA");
            p.parts[0][0] += 3;
            p.head[4] += 3;
        }),
        ("root-names", ANY, (2, 0), |p| p.beside[1] += 1),
        // Between the names as well, but another than that of the page below.
        ("root-bound", "its bound is not that", (2, 0), |p| {
            p.texts[2] = 0xC0;
        }),
    ];
    for (name, what, at, change) in pages {
        let mut changed = false;
        let wrong = searched(64, |level, page, of| {
            if (level, page) == at {
                changed = true;
                change(of);
            }
        });
        assert!(changed, "{name}");
        raw(&format!("whole-search-{name}"), what, wrong);
    }
    // The last bound, on both pages that say it.
    let wrong = searched(64, |level, page, of| {
        if [(1, 2), (2, 0)].contains(&(level, page)) {
            of.texts.push(b'!');
            of.parts.last_mut().unwrap()[0] += 1;
            of.head[4] += 1;
        }
    });
    raw("whole-search-last-bound", ANY, wrong);
}

/// Other measures and layers.
fn counted(out: &mut Refused, small: &Raw) {
    for (name, what, path, value) in [
        (
            "measure-name",
            "does not name a",
            "measures/0/name",
            json!("M1"),
        ),
        (
            "measure-long-name",
            "does not name a",
            "measures/0/name",
            json!("a123456789012"),
        ),
        ("measure-twice", "twice", "measures/2/name", json!("m1")),
        (
            "measure-same-column",
            "twice",
            "measures/3/column",
            json!("value"),
        ),
        (
            "events-twice",
            "twice",
            "measures/0",
            json!({"name": "m9", "kind": "events", "type": "uint64",
                   "between_regions": null, "between_nodes": null}),
        ),
        (
            "measure-type",
            "type is not",
            "measures/1/type",
            json!("float64"),
        ),
        (
            "measure-kind-number",
            "kind is not",
            "measures/0/kind",
            json!(3),
        ),
        (
            "measure-scale-77",
            "scale is not",
            "measures/0/scale",
            json!(77),
        ),
        (
            "measure-scale-float",
            "scale is not",
            "measures/0/scale",
            json!(18.0),
        ),
        (
            "measure-float-scale",
            "does not go",
            "measures/4/scale",
            json!(0),
        ),
        (
            "pairs-column",
            "does not go",
            "measures/1/column",
            json!("x"),
        ),
        // The amounts between two regions and two nodes.
        (
            "extent-of-numbers",
            "least is not",
            "measures/1/between_regions/least",
            json!(1),
        ),
        (
            "extent-of-text",
            "most is not",
            "measures/4/between_nodes/most",
            json!("1"),
        ),
        (
            "extent-with-a-zero-first",
            "least is not",
            "measures/1/between_regions/least",
            json!("01"),
        ),
        (
            "extent-past-32-bytes",
            "most is not",
            "measures/0/between_nodes/most",
            json!("9".repeat(77)),
        ),
        (
            "extent-backwards",
            "least is not",
            "measures/0/between_nodes",
            json!({"least": "1", "most": "-1"}),
        ),
        (
            "extent-of-floats-backwards",
            "least is not",
            "measures/4/between_regions",
            json!({"least": 0.5, "most": -0.5}),
        ),
        // A wide decimal's arrays do not hold a narrow one's amounts.
        (
            "measure-narrower",
            "wrong type",
            "measures/0/type",
            json!("decimal128"),
        ),
        ("layers-array", "layers is not", "layers", json!([])),
        (
            "layer-name",
            "does not name a",
            "layers/L1",
            json!({"type": "later"}),
        ),
        (
            "layer-legend-on-numbers",
            "does not go",
            "layers/l1/legend",
            json!([]),
        ),
        (
            "category-twice",
            "legend is not",
            "layers/l2/legend",
            json!(["a", "a"]),
        ),
        (
            "category-long",
            "legend is not",
            "layers/l2/legend",
            json!(["a", "b".repeat(1025)]),
        ),
        (
            "category-257",
            "legend is not",
            "layers/l2/legend",
            (0..257).map(|i| i.to_string()).collect(),
        ),
        (
            "category-more-kinds",
            "wrong type",
            "layers/l2/legend",
            json!(["a", "b", "c"]),
        ),
    ] {
        out.push(edited(small, name, what, path, Some(value)));
    }
    out.push(edited(small, "no-pairs", "pairs", "measures/1", None));
    let fewer = small.clone().json(|m| {
        m["source"]["view"] = json!([{"edges": "true"}]);
        m["source"]["nodes"] = json!(small.info.nodes - 1);
    });
    out.push(("view-of-fewer-nodes".into(), "fewer", fewer.build()));
    let more = json!({"name": "more", "kind": "pairs", "type": "uint64",
                      "between_regions": null, "between_nodes": null});
    let mut two = small
        .clone()
        .json(|m| m["measures"].as_array_mut().unwrap().push(more));
    for array in ["internal", "external", "matrix", "outer"] {
        let bytes = two.data(&format!("measures.m2.{array}")).to_vec();
        two = with_data(&two, &format!("measures.more.{array}"), 4, 8, &bytes);
    }
    out.push((
        "two-of-pairs".into(),
        "one measure of kind pairs",
        two.build(),
    ));
}

/// Metadata that does not go with the kind of map.
fn misplaced(out: &mut Refused, directed: &Raw, summary: &Raw) {
    for (name, path, value) in [
        ("summary-graph", "source/graph", json!("0")),
        (
            "summary-key",
            "source/hierarchy/key",
            json!("1b".repeat(16)),
        ),
        (
            "summary-node-set",
            "source/view",
            json!([{"node_set": {"nodes": summary.info.nodes, "digest": digest()}}]),
        ),
        ("summary-measure", "measures/0/digest", digest()),
        ("summary-layer", "layers/l3/origin/digest", digest()),
        ("summary-deep", "source/layout/of", json!([{"digest": 1}])),
    ] {
        let what = "an identity, a key or a digest";
        out.push(edited(summary, name, what, path, Some(value)));
    }
    let one = json!({"least": "1", "most": "1"});
    for (name, what, path, value) in [
        (
            "summary-undrawn",
            "undrawn_nodes is not",
            "undrawn_nodes",
            json!(0),
        ),
        (
            "summary-between-nodes",
            "between_nodes is not",
            "measures/1/between_nodes",
            one,
        ),
    ] {
        out.push(edited(summary, name, what, path, Some(value)));
    }
    out.push(edited(
        directed,
        "view-null-with-graph-ids",
        "fewer",
        "source/view",
        Some(Value::Null),
    ));
    out.push(edited(
        directed,
        "direction",
        "is not of this map",
        "source/directed",
        Some(json!(false)),
    ));
}

/// Metadata of another text.
fn written(out: &mut Refused, small: &Raw) {
    let mut text = |name: &str, what: &'static str, edit: &dyn Fn(&str) -> String| {
        let mut raw = small.clone();
        raw.metadata = edit(&raw.metadata);
        out.push((name.into(), what, raw.build()));
    };
    text("repeated-key", "twice", &|m| {
        m.replacen("\"directed\":", "\"directed\":true,\"directed\":", 1)
    });
    text("repeated-key-unread", "twice", &|m| {
        m.replacen('{', "{\"later\":[{\"a\":1,\"a\":1}],", 1)
    });
    text("nested-65", "64 deep", &|m| {
        let deep = "[".repeat(64) + &"]".repeat(64);
        m.replacen('{', &format!("{{\"later\":{deep},"), 1)
    });
    text("number-large", "not the JSON", &|m| {
        m.replacen('{', "{\"later\":1e999,", 1)
    });
    text("half-surrogate", "not the JSON", &|m| {
        m.replacen('{', "{\"later\":\"\\ud83d\",", 1)
    });
    text("nodes-minus-zero", "edges is not", &|m| {
        let at = m.find("\"edges\":").unwrap() + 8;
        let end = at + m[at..].find([',', '}']).unwrap();
        format!("{}-0{}", &m[..at], &m[end..])
    });
    text("not-json", "not the JSON", &|_| "not json at all".into());
    text("json-array", "an object", &|_| "[]".into());
    text("after-the-end", "not the JSON", &|m| format!("{m} 1"));
}

/// Other arrays than the counts and the metadata say.
fn listed(out: &mut Refused, small: &Raw, directed: &Raw, grouped: &Raw, summary: &Raw) {
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((name.into(), what, raw.build()));
    };
    raw(
        "known-name-unknown-code",
        "unknown element type",
        small.clone().array("positions", |a| a.code = 200),
    );
    raw(
        "known-name-unknown-code-in-a-table",
        "unknown element type",
        small.clone().array("layers.l1.node", |a| a.code = 200),
    );
    raw(
        "family-in-the-section-table",
        "in its second-level table",
        small
            .clone()
            .array("measures.m1.internal", |a| a.table = None),
    );
    raw(
        "array-of-another-family",
        "in its second-level table",
        small.clone().with("layers.l9.node", 1, Some("measures")),
    );
    raw(
        "table-in-a-table",
        "in its second-level table",
        with_data(small, "measures.more", 9, 64, &[0; 64]),
    );
    raw(
        "family-of-bytes",
        "in its second-level table",
        small.clone().with("attributes", 1, None),
    );
    let mut two = small.clone();
    two.arrays.push(super::raw::Array {
        name: "attributes".into(),
        code: 9,
        width: 64,
        chunk: 16,
        bytes: vec![b'a'; 17 * 64],
        table: None,
    });
    raw("table-of-two-chunks", "not one chunk", two);
    let without = |from: &Raw, name: &str| {
        let mut r = from.clone();
        r.arrays.retain(|a| a.name != name);
        r
    };
    for name in [
        "regions.merged",
        "regions.disc",
        "regions.first",
        "regions.main",
        "order.map",
        "positions",
        "measures.m1.internal",
        "measures.m2.external",
        "measures.m3.matrix",
        "measures.m2.outer",
        "measures.m1.links",
        "adjacency.offsets",
        "adjacency.targets",
        "matrix.pairs",
        "matrix.offsets",
        "outer.regions",
        "outer.offsets",
        "layers.l1.node",
        "layers.l1.region.count",
        "layers.l1.region.m2",
        "layers.l1.hist",
        "layers.l2.hist",
    ] {
        let name_of = format!("no-array-{name}");
        raw(&name_of, "is missing", without(small, name));
    }
    for name in ["nodes.graph", "adjacency.dir", "measures.m2.outer.in"] {
        let name_of = format!("no-array-{name}-of-a-directed-view");
        raw(&name_of, "is missing", without(directed, name));
    }
    raw(
        "loops-of-no-node",
        "wrong type or length",
        small.clone().array("adjacency.loops", |a| a.bytes.clear()),
    );
    let weak = vec![0; small.info.regions as usize];
    raw(
        "half-the-splits",
        "is missing",
        with_data(small, "regions.split.weak", 1, 1, &weak),
    );
    raw(
        "lengths-without-a-weak-flag",
        "is not of this map",
        with_data(small, "regions.split.with", 8, 8, &weak.repeat(8)),
    );
    raw(
        "weight-of-a-column",
        "weight",
        grouped
            .clone()
            .json(|m| m["source"]["weight"] = json!({"kind": "pairs"})),
    );
    raw(
        "half-the-names",
        "is not of this map",
        without(grouped, "regions.name.bytes"),
    );
    raw(
        "graph-ids-of-a-whole-graph",
        "is not of this map",
        with_data(small, "nodes.graph", 3, 4, &[0; 4]),
    );
    raw(
        "direction-of-undirected-links",
        "is not of this map",
        small
            .clone()
            .with("adjacency.dir", 1, None)
            .array("adjacency.dir", |a| {
                a.bytes = vec![3; small.data("adjacency.targets").len() / 4];
            }),
    );
    raw(
        "links-of-pairs",
        "is not of this map",
        with_data(small, "measures.m2.links", 4, 8, &[0; 8]),
    );
    raw(
        "links-of-another-measure",
        "is not of this map",
        with_data(small, "measures.m3.links", 4, 8, &[0; 8]),
    );
    for (name, array) in [
        ("links-that-leave", "measures.m1.links.in"),
        ("links-that-enter", "measures.m1.links.out"),
    ] {
        raw(name, "is missing", without(directed, array));
    }
    raw(
        "summary-with-nodes",
        "a summary map holds the array",
        with_data(summary, "layers.l99.node", 1, 1, &[0; 1]),
    );
    raw(
        "summary-with-main-members",
        "a summary map holds the array",
        with_data(summary, "regions.main", 3, 4, &[0; 4]),
    );
    raw(
        "no-bins",
        "1 to 256 bins",
        small
            .clone()
            .array("layers.l1.bins", |a| a.bytes.clear())
            .array("layers.l1.hist", |a| a.bytes.clear()),
    );
    let regions = small.info.regions as usize;
    raw(
        "bins-257",
        "1 to 256 bins",
        small
            .clone()
            .array("layers.l1.bins", |a| a.bytes.resize(257 * 4, 0))
            .array("layers.l1.hist", |a| a.bytes.resize(257 * 8 * regions, 0)),
    );
}

/// Puts `value` at `path` in the JSON `m`, keys and places with `/` between them.
fn put(m: &mut Value, path: &str, value: Option<Value>) {
    let (above, last) = path.rsplit_once('/').unwrap_or(("", path));
    let above = above
        .split('/')
        .filter(|k| !k.is_empty())
        .fold(m, |at, key| {
            if at.is_array() {
                &mut at[key.parse::<usize>().unwrap()]
            } else {
                &mut at[key]
            }
        });
    match (above, value) {
        (Value::Array(a), None) => drop(a.remove(last.parse().unwrap())),
        (Value::Array(a), Some(v)) => a[last.parse::<usize>().unwrap()] = v,
        (Value::Object(o), None) => drop(o.remove(last).unwrap()),
        (Value::Object(o), Some(v)) => drop(o.insert(last.into(), v)),
        (at, v) => panic!("{path}: {at} {v:?}"),
    }
}

/// `from` with one more array.
fn with_data(from: &Raw, name: &str, code: u8, width: usize, bytes: &[u8]) -> Raw {
    let family = name.split('.').next().unwrap();
    let table = ["layers", "measures"].contains(&family).then_some(family);
    from.clone().with(name, code, table).array(name, |a| {
        a.width = width;
        a.bytes = bytes.to_vec();
    })
}

/// What only the whole-file check sees.
fn whole(out: &mut Refused, small: &Raw, directed: &Raw, grouped: &Raw) {
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((format!("whole-{name}"), what, raw.build()));
    };
    // The same tiles and arrays under the rules of nested discs.
    raw(
        "coordinates-as-nested-discs",
        "no disc in that of its parent",
        Raw::of(&placed(), 64).json(|m| m["source"]["layout"]["kind"] = "nested-discs".into()),
    );
    raw(
        "coordinates-with-a-cover",
        "the layout is not of nested discs",
        Raw::of(&pyramid(1), 64).json(|m| m["source"]["layout"]["kind"] = "coordinates".into()),
    );
    let mut both = bare(&[
        (0, RegionKind::Root, 9),
        (0, RegionKind::Community, 5),
        (0, RegionKind::Ungrouped, 4),
    ]);
    raw(
        "communities-and-groups",
        "communities beside groups",
        Raw::of(&both, 4),
    );
    both.u8s("regions.kind")[2] = RegionKind::Community.code();
    raw(
        "communities-of-a-column",
        "communities beside groups",
        Raw::of(&both, 4).json(|m| {
            m["source"]["hierarchy"] =
                json!({"from": "column", "name": "c", "digest": "00".repeat(32)});
            m["source"]["weight"] = Value::Null;
        }),
    );
    both.u8s("regions.kind")[1..].fill(RegionKind::Group.code());
    raw(
        "groups-without-names",
        "groups has no names",
        Raw::of(&both, 4),
    );
    set_names(&mut both, &[String::new(), "a".repeat(1025), String::new()]);
    raw(
        "name-of-1025-bytes",
        "0 to 1024 bytes",
        Raw::of(&both, 2000),
    );
    set_names(&mut both, &["".into(), "é".into(), "b".into()]);
    both.u64s("regions.name.offsets")[2] = 1;
    raw("name-cut-in-a-character", "not UTF-8", Raw::of(&both, 4));
    both.u64s("regions.name.offsets")
        .copy_from_slice(&[0, 0, 2, 2]);
    raw("names-not-filled", "does not cover", Raw::of(&both, 4));
    raw(
        "group-names-backwards",
        "0 to 1024 bytes",
        poke(grouped, "regions.name.offsets", 1, &9999_u64.to_le_bytes()),
    );
    raw(
        "root-merged",
        "merged regions",
        poke(small, "regions.merged", 0, &1_u32.to_le_bytes()),
    );
    raw("aggregate-merged-0", "merged regions", {
        let at = (0..)
            .find(|&i| at::<4>(small, "regions.merged", i) != [0; 4])
            .unwrap();
        poke(small, "regions.merged", at, &[0; 4])
    });
    raw(
        "partner-of-itself",
        "partner that is not its sibling",
        poke(small, "regions.partner", 2, &2_u32.to_le_bytes()),
    );
    raw(
        "partner-of-the-root",
        "partner that is not its sibling",
        poke(small, "regions.partner", 0, &1_u32.to_le_bytes()),
    );
    // The map order.
    raw(
        "order-swap",
        "order.map and order.inverse",
        swap(small, "order.map", 0, 1),
    );
    raw(
        "inverse-swap",
        "order.map and order.inverse",
        swap(small, "order.inverse", 0, 1),
    );
    let of = |name: &str, i| u32::from_le_bytes(at(small, name, i));
    // The nodes of two regions that hold one node each.
    let mut alone = (1..small.info.regions as usize)
        .filter(|&i| at::<8>(small, "regions.nodes", i) == 1_u64.to_le_bytes())
        .map(|i| u64::from_le_bytes(at(small, "regions.first", i)) as usize);
    let (p, q) = (alone.next().unwrap(), alone.next().unwrap());
    let (a, b) = (of("order.map", p), of("order.map", q));
    raw(
        "order-swap-of-two-regions",
        "disagrees with its region",
        swap(
            &swap(small, "order.map", p, q),
            "order.inverse",
            a as usize,
            b as usize,
        ),
    );
    // Two nodes of one region: position 0 starts it, and is followed by the next.
    let (a, b) = (of("order.map", 0), of("order.map", 1));
    raw(
        "order-swap-in-a-region",
        "do not increase",
        swap(
            &swap(small, "order.map", 0, 1),
            "order.inverse",
            a as usize,
            b as usize,
        ),
    );
    raw(
        "first-moved",
        "regions.first",
        poke(small, "regions.first", 2, &0_u64.to_le_bytes()),
    );
    // The arrays of nodes and links.
    raw(
        "graph-ids-equal",
        "nodes.graph",
        poke(directed, "nodes.graph", 1, &2_u32.to_le_bytes()),
    );
    raw("graph-ids-past-the-graph", "nodes.graph", {
        let last = directed.info.nodes as usize - 1;
        poke(
            directed,
            "nodes.graph",
            last,
            &(3 * last as u32 + 3).to_le_bytes(),
        )
    });
    raw(
        "link-of-no-direction",
        "no direction",
        poke(directed, "adjacency.dir", 0, &[4]),
    );
    let turned = 3 - at::<1>(directed, "adjacency.dir", one_way(directed))[0];
    raw(
        "link-turned",
        "from its two ends",
        poke(directed, "adjacency.dir", one_way(directed), &[turned]),
    );
    raw(
        "decimal-of-39-digits",
        "more digits",
        poke(
            small,
            "measures.m4.internal",
            0,
            &10_i128.pow(38).to_le_bytes(),
        ),
    );
    raw(
        "float-minus-zero",
        "−0.0",
        poke(small, "measures.m5.internal", 0, &(-0.0_f64).to_le_bytes()),
    );
    raw("fewer-events-than-pairs", "fewer events", {
        poke(small, "measures.m3.internal", 0, &0_u64.to_le_bytes())
    });
    raw("position-outside", "outside the unit square", {
        poke(small, "positions", 0, &1.5_f32.to_le_bytes())
    });
    raw("float-out-of-the-root", "leaves or enters the root", {
        poke(small, "measures.m5.external", 0, &1.0_f64.to_le_bytes())
    });
    raw("siblings-without-a-pair", "has no pair", {
        Raw::of(&two_siblings(vec![2, 1]), 64)
    });
    let mut fewer = small.clone();
    fewer.info.edges -= 1;
    raw(
        "links-above-the-edges",
        "are not the pairs of the map",
        fewer,
    );
    raw("pairs-above-the-edges", "every pair of the map", {
        let more = u64::from_le_bytes(at(small, "measures.m2.internal", 0)) + 1;
        poke(small, "measures.m2.internal", 0, &more.to_le_bytes())
    });
    edges(&mut raw, small, directed);
    // Each rule of the region table broken in a tree that keeps the others.
    type Rows = &'static [(u32, RegionKind, u64)];
    use RegionKind::{Community, Other, Root, Subcommunity, Super};
    let trees: [(&str, &str, Rows); 12] = [
        (
            "root-under-1",
            "not the root",
            &[(1, Root, 9), (0, Community, 9)],
        ),
        (
            "root-of-another-kind",
            "not the root",
            &[(0, Super, 9), (0, Community, 9)],
        ),
        (
            "parent-after-its-child",
            "breadth first",
            &[(0, Root, 9), (2, Community, 5), (0, Community, 4)],
        ),
        (
            "parent-of-itself",
            "breadth first",
            &[(0, Root, 9), (1, Community, 9)],
        ),
        (
            "root-under-the-root",
            "breadth first",
            &[(0, Root, 9), (0, Root, 9)],
        ),
        (
            "parents-backwards",
            "breadth first",
            &[
                (0, Root, 9),
                (0, Community, 5),
                (1, Subcommunity, 3),
                (0, Community, 4),
            ],
        ),
        (
            "larger-sibling-after",
            "breadth first",
            &[(0, Root, 9), (0, Community, 4), (0, Community, 5)],
        ),
        (
            "children-of-too-many",
            "more nodes than it",
            &[(0, Root, 9), (0, Community, 5), (0, Community, 5)],
        ),
        (
            "super-in-a-community",
            "a super region in",
            &[(0, Root, 9), (0, Community, 9), (1, Super, 5)],
        ),
        (
            "other-in-a-full-map",
            "of kind other in a full map",
            &[(0, Root, 9), (0, Other, 9)],
        ),
        (
            "region-of-no-node",
            "has no node",
            &[(0, Root, 9), (0, Community, 9), (0, Community, 0)],
        ),
        (
            "node-of-the-root",
            "do not hold every node",
            &[(0, Root, 9), (0, Community, 8)],
        ),
    ];
    for (name, what, rows) in trees {
        raw(name, what, Raw::of(&bare(rows), 64));
    }
    raw("root-of-fewer-nodes", "not the root", {
        poke(
            small,
            "regions.nodes",
            0,
            &(small.info.nodes - 1).to_le_bytes(),
        )
    });
    raw("community-merged", "merged regions", {
        let at = (1..)
            .find(|&i| at::<4>(small, "regions.merged", i) == [0; 4])
            .unwrap();
        poke(small, "regions.merged", at, &1_u32.to_le_bytes())
    });
    // Two linked nodes, and lists that are not theirs.
    for (name, what, offsets) in [
        ("lists-not-from-0", "does not start at 0", vec![1_u64, 1, 2]),
        ("lists-backwards", "decreases or overruns", vec![0, 1, 0]),
        (
            "lists-past-the-values",
            "decreases or overruns",
            vec![0, 1, 9],
        ),
        ("lists-too-short", "end at the last value", vec![0, 1, 1]),
    ] {
        raw(name, what, two_nodes(offsets, vec![1, 0]));
    }
    raw(
        "link-past-the-nodes",
        "adjacency: row 1",
        two_nodes(vec![0, 1, 2], vec![1, 2]),
    );
    raw(
        "link-to-itself",
        "adjacency: row 1",
        two_nodes(vec![0, 1, 2], vec![1, 1]),
    );
    raw(
        "link-twice",
        "adjacency: row 0",
        two_nodes(vec![0, 2, 4], vec![1, 1, 0, 0]),
    );
    raw("sibling-of-rank-0", "matrix: row", {
        poke(small, "matrix.pairs", 0, &1_u32.to_le_bytes())
    });
    raw("partner-of-the-higher-id", "another partner", {
        let mut map = equals();
        map.u32s("regions.partner")[3] = 4;
        Raw::of(&map, 64)
    });
    raw("sum-past-binary64", "the root's sum", {
        let mut map = bare(&[(0, RegionKind::Root, 2), (0, RegionKind::Community, 2)]);
        add_numbers(
            &mut map,
            "l1",
            LayerType::Float64,
            outside(),
            |_| Some(1),
            &[],
        );
        for array in ["node", "region.min", "region.max", "region.sum"] {
            map.set(&format!("layers.l1.{array}"), vec![1.7e308_f64; 2]);
        }
        Raw::of(&map, 64)
    });
    raw("sibling-with-itself", "matrix: row", {
        poke(small, "matrix.pairs", 0, &(1_u32 << 16 | 1).to_le_bytes())
    });
    let mut map = self::small();
    let offsets = map.u64s("matrix.offsets").clone();
    let row = offsets.windows(2).find(|w| w[1] - w[0] > 1).unwrap()[0] as usize;
    let pairs = map.u32s("matrix.pairs");
    pairs[row + 1] = pairs[row];
    raw("siblings-twice", "matrix: row", Raw::of(&map, 64));
    drawn(&mut raw, small);
    // The layers.
    raw("layer-value-under-a-clear-bit", "where it has none", {
        poke(small, "layers.l1.node", 1, &7_i32.to_le_bytes())
    });
    raw("layer-category-past-the-legend", "not in the legend", {
        poke(small, "layers.l2.node", 3, &[2])
    });
    raw("layer-count", "disagree", {
        poke(small, "layers.l1.region.count", 1, &3_u64.to_le_bytes())
    });
    raw("layer-min-above-max", "disagree", {
        poke(
            small,
            "layers.l1.region.max",
            last(small),
            &(-10_i32).to_le_bytes(),
        )
    });
    let mut none = self::small();
    add_numbers(&mut none, "l3", LayerType::Int32, outside(), |_| None, &[]);
    raw(
        "layer-sum-of-nothing",
        "disagree",
        poke(
            &Raw::of(&none, 64),
            "layers.l3.region.sum",
            1,
            &1_i128.to_le_bytes(),
        ),
    );
    raw("layer-hist", "disagree", {
        let i = 2 * last(small);
        let more = u64::from_le_bytes(at(small, "layers.l2.hist", i)) + 1;
        poke(small, "layers.l2.hist", i, &more.to_le_bytes())
    });
    raw("layer-bins-equal", "do not increase", {
        poke(small, "layers.l1.bins", 1, &(-9_i32).to_le_bytes())
    });
    raw("layer-bins-above-the-least", "below its first bin", {
        poke(small, "layers.l1.bins", 0, &(-8_i32).to_le_bytes())
    });
    raw("layer-bit-past-the-end", "past the last", {
        let last = small.info.nodes.div_ceil(8) as usize - 1;
        assert!(!small.info.nodes.is_multiple_of(8));
        poke(small, "layers.l1.valid", last, &[0xFF])
    });
    let every: Vec<u8> = (0..small.info.nodes.div_ceil(8))
        .map(|i| {
            (0..8)
                .filter(|b| 8 * i + b < small.info.nodes)
                .map(|b| 1 << b)
                .sum()
        })
        .collect();
    raw(
        "layer-every-bit",
        "every node",
        with_data(small, "layers.l2.valid", 1, 1, &every),
    );
}

/// A map in the making, with the words of its refusal.
type Take<'a> = &'a mut dyn FnMut(&str, &'static str, Raw);

/// The arrays of the edges, each with one thing wrong.
fn edges(raw: Take<'_>, small: &Raw, directed: &Raw) {
    let id = |name: &str, i| u32::from_le_bytes(at(small, name, i));
    let count = |name: &str, i| u64::from_le_bytes(at(small, name, i));
    let regions = small.info.regions as usize;
    let row = |name: &str, i| count(name, i) as usize..count(name, i + 1) as usize;
    // A row of two entries or more, and one of a region with children.
    let long = |i: &usize| row("outer.offsets", *i).len() > 1;
    let entry = row("outer.offsets", (1..regions).find(long).unwrap()).start;
    // One more pair, with its event, than the graph has.
    let more = |of: &Raw, array: &str, i, by: i64| {
        ["m2", "m3"].iter().fold(of.clone(), |of, m| {
            let name = format!("measures.{m}.{array}");
            let amount = u64::from_le_bytes(at(&of, &name, i));
            let amount = amount.checked_add_signed(by).unwrap();
            poke(&of, &name, i, &amount.to_le_bytes())
        })
    };
    // The children of a region against it, by what is inside each and by what leaves it. The
    // regions around the child hold no node but in their children.
    let parent = |i| id("regions.parent", i) as usize;
    let leaf = |i: &usize| (1..regions).all(|c| parent(c) != *i) && parent(*i) > 0;
    let leaf = (1..regions).find(leaf).unwrap();
    let decimals = |inside: i128, across: i128| {
        let more = |of: &Raw, array: &str, by: i128| {
            let amount = i128::from_le_bytes(at(of, array, leaf)) + by;
            poke(of, array, leaf, &amount.to_le_bytes())
        };
        let of = more(small, "measures.m4.internal", inside);
        more(&of, "measures.m4.external", across)
    };
    let sums = "do not add up to it";
    raw("children-of-another-sum", sums, decimals(1, 0));
    // A pair inside has two ends there: the ends of the links add up, the pairs do not.
    raw("children-of-other-pairs", sums, decimals(1, -2));
    raw("children-of-other-ends", sums, decimals(0, 1));
    raw("children-of-more-pairs", sums, {
        // A child of a region with a node that no child holds.
        let of = Raw::of(&folded(), 64);
        let more = u64::from_le_bytes(at(&of, "measures.m1.internal", 1)) + 1;
        poke(&of, "measures.m1.internal", 3, &more.to_le_bytes())
    });
    raw(
        "outer-amount",
        "crosses its edge",
        more(small, "outer", entry, 1),
    );
    raw(
        "outer-amounts-of-two-regions",
        "do not add up to its amounts",
        {
            // From one entry of a row to the next.
            let from = (0..small.data("outer.regions").len() / 4 - 1)
                .find(|&e| {
                    let whole = (1..regions).any(|i| {
                        let row = row("outer.offsets", i);
                        row.contains(&e) && row.contains(&(e + 1))
                    });
                    whole && count("measures.m2.outer", e) > 1
                })
                .unwrap();
            let moved = |m: &Raw, name: &str, i, by: i64| {
                let amount = u64::from_le_bytes(at(m, name, i));
                poke(
                    m,
                    name,
                    i,
                    &amount.checked_add_signed(by).unwrap().to_le_bytes(),
                )
            };
            let fewer = moved(small, "measures.m2.outer", from, -1);
            moved(&fewer, "measures.m2.outer", from + 1, 1)
        },
    );
    raw("outer-row-of-its-own-parent", "outer: row", {
        let i = (1..regions).find(|&i| !row("outer.offsets", i).is_empty());
        let i = i.unwrap();
        let start = row("outer.offsets", i).start;
        let parent = id("regions.parent", i);
        poke(small, "outer.regions", start, &parent.to_le_bytes())
    });
    raw("outer-row-of-a-sibling", "outer: row", {
        // The last entry of a row becomes the region itself, which is no sibling of a region
        // around it.
        let i = (1..regions).find(long).unwrap();
        let last = row("outer.offsets", i).end - 1;
        poke(small, "outer.regions", last, &(i as u32).to_le_bytes())
    });
    raw("outer-row-of-its-own-sibling", "outer: row", {
        // The next region of one parent, whose id is above all those of the row.
        let parent = |i| id("regions.parent", i);
        let paired = |i: &usize| long(i) && *i + 1 < regions && parent(*i) == parent(*i + 1);
        let i = (1..regions).find(paired).unwrap();
        let last = row("outer.offsets", i).end - 1;
        let next = i as u32 + 1;
        poke(small, "outer.regions", last, &next.to_le_bytes())
    });
    raw("outer-row-of-the-root", "outer: row", {
        poke(small, "outer.regions", entry, &0_u32.to_le_bytes())
    });
    raw("outer-row-past-the-regions", "outer: row", {
        poke(small, "outer.regions", entry, &u32::MAX.to_le_bytes())
    });
    raw("outer-row-twice", "outer: row", {
        let first = id("outer.regions", entry);
        poke(small, "outer.regions", entry + 1, &first.to_le_bytes())
    });
    raw("outer-without-a-pair", "has no pair", {
        poke(small, "measures.m2.outer", entry, &0_u64.to_le_bytes())
    });
    // The lists, and the places, by the ids of the nodes.
    raw(
        "links-by-node-id",
        "another place or degree",
        by_node_id(small),
    );
    raw("positions-by-node-id", "another place or degree", {
        let place = |v: usize| {
            let p = id("order.inverse", v) as usize;
            let at = |i| -> [u8; 4] { at(small, "positions", i) };
            [at(2 * p), at(2 * p + 1)].concat()
        };
        let bytes: Vec<u8> = (0..small.info.nodes as usize).flat_map(place).collect();
        small.clone().array("positions", |a| a.bytes = bytes)
    });
    raw("target-of-another-node", "not symmetric", {
        // The last neighbour of a node that has not the last node as one.
        let last = small.info.nodes as u32 - 1;
        let list = |p| row("adjacency.offsets", p);
        let p = (0..last as usize)
            .find(|&p| !list(p).is_empty() && id("adjacency.targets", list(p).end - 1) != last)
            .unwrap();
        poke(
            small,
            "adjacency.targets",
            list(p).end - 1,
            &last.to_le_bytes(),
        )
    });
    raw("loops-backwards", "adjacency.loops", {
        swap(small, "adjacency.loops", 0, 1)
    });
    raw("loop-twice", "adjacency.loops", {
        let first = id("adjacency.loops", 0);
        poke(small, "adjacency.loops", 1, &first.to_le_bytes())
    });
    raw("loop-past-the-nodes", "adjacency.loops", {
        let last = small.data("adjacency.loops").len() / 4 - 1;
        let past = small.info.nodes as u32;
        poke(small, "adjacency.loops", last, &past.to_le_bytes())
    });
    raw("loop-of-another-node", "another place or degree", {
        let last = small.data("adjacency.loops").len() / 4 - 1;
        let next = id("adjacency.loops", last) + 1;
        assert!(u64::from(next) < small.info.nodes);
        poke(small, "adjacency.loops", last, &next.to_le_bytes())
    });
    raw("no-loops", "are not the pairs of the map", {
        let mut none = small.clone();
        none.arrays.retain(|a| a.name != "adjacency.loops");
        none
    });
    // The main members: one missing, two in each other's place, and one too many.
    let main = (0..regions)
        .find(|&i| id("regions.main", 3 * i + 1) != u32::MAX)
        .unwrap();
    raw("main-member-forgotten", "regions.main of region", {
        let last = (1..3)
            .rev()
            .find(|k| id("regions.main", 3 * main + k) != u32::MAX);
        poke(small, "regions.main", 3 * main + last.unwrap(), &[0xFF; 4])
    });
    raw("main-members-swapped", "regions.main of region", {
        swap(small, "regions.main", 3 * main, 3 * main + 1)
    });
    raw("main-member-of-an-aggregate", "regions.main of region", {
        let merged = (0..regions).find(|&i| id("regions.merged", i) > 0).unwrap();
        let first = count("regions.first", merged) as u32;
        // Not in the first place, which the tiles say too.
        poke(small, "regions.main", 3 * merged + 1, &first.to_le_bytes())
    });
    // The least and the largest amounts.
    let ends = "between_regions or between_nodes is not";
    for (name, path, value) in [
        (
            "least-between-regions",
            "1/between_regions/least",
            json!("0"),
        ),
        ("most-between-nodes", "0/between_nodes/most", json!("9999")),
        (
            "most-between-nodes-pairs",
            "1/between_nodes/most",
            json!("2"),
        ),
        ("no-between-nodes", "3/between_nodes", Value::Null),
        ("least-float", "4/between_regions/least", json!(-1e300)),
    ] {
        let edited = small.clone();
        raw(
            name,
            ends,
            edited.json(|m| put(&mut m["measures"], path, Some(value))),
        );
    }
    raw("most-between-nodes-directed", ends, {
        let one = |m: &mut Value| m["measures"][1]["between_nodes"]["most"] = "1".into();
        directed.clone().json(one)
    });
}

/// `raw` with the links by the ids of the nodes, not by their map positions.
fn by_node_id(raw: &Raw) -> Raw {
    let ids = |name: &str| -> Vec<u32> {
        let all = raw.data(name).chunks(4);
        all.map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect()
    };
    let (map, inverse, targets) = (
        ids("order.map"),
        ids("order.inverse"),
        ids("adjacency.targets"),
    );
    let start = |p: usize| u64::from_le_bytes(at(raw, "adjacency.offsets", p)) as usize;
    let mut lists: (Vec<u8>, Vec<u8>) = (0_u64.to_le_bytes().to_vec(), Vec::new());
    let mut amounts = Vec::new();
    for &p in &inverse {
        let row = start(p as usize)..start(p as usize + 1);
        let mut row: Vec<(u32, usize)> = row.map(|e| (map[targets[e] as usize], e)).collect();
        row.sort_unstable();
        for (v, e) in row {
            lists.1.extend(v.to_le_bytes());
            amounts.extend(at::<32>(raw, "measures.m1.links", e));
        }
        lists.0.extend((lists.1.len() as u64 / 4).to_le_bytes());
    }
    let mut loops: Vec<u32> = ids("adjacency.loops")
        .iter()
        .map(|&p| map[p as usize])
        .collect();
    loops.sort_unstable();
    let loops = loops.iter().flat_map(|v| v.to_le_bytes()).collect();
    raw.clone()
        .array("adjacency.offsets", |a| a.bytes = lists.0)
        .array("adjacency.targets", |a| a.bytes = lists.1)
        .array("adjacency.loops", |a| a.bytes = loops)
        .array("measures.m1.links", |a| a.bytes = amounts)
}

/// What a tile shows against the arrays and against § 3.1.
fn drawn(raw: Take<'_>, small: &Raw) {
    let map = self::small();
    let mut f32s = |name: &str, what, i: usize, edit: &dyn Fn(f32) -> f32| {
        let v = f32::from_le_bytes(at(small, "regions.disc", i));
        raw(
            name,
            what,
            poke(small, "regions.disc", i, &edit(v).to_le_bytes()),
        );
    };
    f32s("disc-of-the-root", "not the root", 2, &|_| 0.25);
    f32s(
        "disc-of-no-radius",
        "no disc in that of its parent",
        5,
        &|_| 0.0,
    );
    f32s(
        "disc-past-the-map",
        "no disc in that of its parent",
        3,
        &|_| 1.5,
    );
    f32s(
        "disc-outside-its-parent",
        "no disc in that of its parent",
        3,
        &|_| 0.0,
    );
    f32s("disc-unlike-the-tiles", "in a tile", 5, &f32::next_down);
    // One region or one node, in every tile that has it or in the first of them.
    let twice = |ids: Vec<u32>| {
        let mut again = ids
            .iter()
            .filter(|&&i| ids.iter().filter(|&&j| i == j).count() > 1);
        *again.next_back().unwrap()
    };
    let regions = map.tiles.iter().flat_map(|t| &t.regions);
    let inner = twice(regions.filter(|g| g.zmin > 0).map(|g| g.id).collect());
    let of = |id: u32| {
        move |tiles: usize, edit: &dyn Fn(&mut Region)| {
            let mut map = self::small();
            let regions = map.tiles.iter_mut().flat_map(|t| &mut t.regions);
            let same = regions.filter(|g| g.id == id);
            same.take(tiles).for_each(edit);
            Raw::of(&map, 64)
        }
    };
    let mut region = |name: &str, what, tiles: usize, edit: &dyn Fn(&mut Region)| {
        raw(name, what, of(inner)(tiles, edit));
    };
    region("region-of-two-counts", "in a tile", 99, &|g| g.nodes += 1);
    region("region-of-another-depth", "in a tile", 99, &|g| {
        g.depth += 1;
    });
    region("region-of-another-kind", "in a tile", 99, &|g| {
        g.kind = RegionKind::Super;
    });
    region("region-of-another-colour", "colour", 99, &|g| {
        g.colour = (g.colour + 1) % 9;
    });
    region("region-neutral", "colour", 99, &|g| g.colour = 9);
    region("label-too-late", "the closest view", 99, &|g| {
        (g.z_on, g.z_full, g.z_off) = (Some(80), None, None);
        (g.z_top, g.z_edge) = (None, None);
    });
    region("region-too-early", "the zoom of § 3.1", 99, &|g| {
        g.zmin -= 1;
    });
    region("label-without-end", "does not end at its z_off", 99, &|g| {
        g.z_off = g.z_off.map_or(Some(80), |_| None);
    });
    // The labels of one that says a name, and of one of small regions.
    let regions = || map.tiles.iter().flat_map(|t| &t.regions);
    let on = || regions().filter(|g| g.z_on.is_some());
    let named = twice(
        on().filter(|g| g.merged == 0 && g.name > 0)
            .map(|g| g.id)
            .collect(),
    );
    let merged = on().find(|g| g.merged > 0).unwrap().id;
    // With another name in one tile.
    let mut other = map.clone();
    let is_named = |t: &&mut Tile| t.regions.iter().any(|g| g.id == named);
    if let Some(t) = other.tiles.iter_mut().find(is_named) {
        let name = t.strings.len() as u32;
        t.strings.push("another".into());
        for g in t.regions.iter_mut().filter(|g| g.id == named) {
            g.name = name;
        }
        sort_strings(t);
    }
    let other = Raw::of(&other, 64);
    raw("region-of-another-name", "says another name", other);
    // A name that nothing in the file gives: of a region without a main member, and in a summary
    // map, which has none.
    let given = |mut map: Map, what: &dyn Fn(&str) -> bool| {
        let mut count = 0;
        for t in &mut map.tiles {
            let name = t.strings.len() as u32;
            for g in &mut t.regions {
                if g.z_on.is_some() && g.merged == 0 && what(&t.strings[g.name as usize]) {
                    g.name = name;
                    count += 1;
                }
            }
            if t.regions.iter().any(|g| g.name == name) {
                t.strings.push("ann@example.org".into());
                sort_strings(t);
            }
        }
        assert!(count > 0);
        Raw::of(&map, 64)
    };
    raw(
        "name-without-a-main-node",
        "says another name",
        given(uneven(), &str::is_empty),
    );
    raw(
        "name-in-a-summary",
        "says another name",
        given(summary(directed(), 3), &|_| true),
    );
    let mut named = |name: &str, what, tiles: usize, edit: &dyn Fn(&mut Region)| {
        raw(name, what, of(named)(tiles, edit));
    };
    named("region-with-its-nodes-later", "its z_nodes", 99, &|g| {
        g.z_nodes = g.z_nodes.map(|z| z + 1);
    });
    named("region-of-no-node", "its z_nodes", 99, &|g| {
        g.z_nodes = None;
    });
    named("region-of-two-labels", "different records", 1, &|g| {
        g.z_full = g.z_full.map_or(g.z_on, |_| None);
    });
    let edited = of(merged)(99, &|g| g.merged += 1);
    raw("region-of-merged-regions", "small regions", edited);
    // A region with all that it holds, against the others in the same child of the root.
    raw("region-and-its-nodes-of-another-colour", "colour", {
        let mut map = map.clone();
        let parents = map.u32s("regions.parent").clone();
        let nodes = map.tiles.iter().flat_map(|t| &t.nodes);
        let home = nodes
            .map(|v| v.region)
            .find(|&g| parents[g as usize] > 0 && !parents.contains(&g))
            .unwrap();
        for t in &mut map.tiles {
            let regions = t.regions.iter_mut().filter(|g| g.id == home);
            let regions = regions.map(|g| &mut g.colour);
            let nodes = t.nodes.iter_mut().filter(|v| v.region == home);
            for colour in regions.chain(nodes.map(|v| &mut v.colour)) {
                *colour = (*colour + 1) % 9;
            }
        }
        Raw::of(&map, 64)
    });
    let nodes = map.tiles.iter().flat_map(|t| &t.nodes);
    let id = twice(nodes.filter(|v| v.zmin > 0).map(|v| v.id).collect());
    let mut node = |name: &str, what, tiles: usize, edit: &dyn Fn(&mut Node)| {
        let mut map = map.clone();
        let nodes = map.tiles.iter_mut().flat_map(|t| &mut t.nodes);
        let same = nodes.filter(|v| v.id == id);
        same.take(tiles).for_each(edit);
        raw(name, what, Raw::of(&map, 64));
    };
    node("node-of-another-colour", "colour", 99, &|v| {
        v.colour = (v.colour + 1) % 9;
    });
    node(
        "node-of-another-degree",
        "another place or degree",
        99,
        &|v| {
            v.degree += 1;
        },
    );
    node(
        "node-of-another-place",
        "another place or degree",
        99,
        &|v| {
            v.x = v.x.next_up();
        },
    );
    node(
        "node-outside-its-region",
        "disagrees with its region",
        99,
        &|v| {
            v.r *= 30.0;
        },
    );
    node("node-too-early", "the zoom of § 3.1", 99, &|v| v.zmin -= 1);
    node("node-of-two-names", "different records", 1, &|v| {
        v.z_on = v.z_on.map_or(Some(4 * v.zmin), |_| None);
        v.z_below = v.z_on;
    });
    node("name-too-late", "the closest view", 99, &|v| {
        (v.z_on, v.z_below) = (Some(80), Some(80));
    });
    // A name on a box, of a node that is no main one, and of the only one of its region.
    let mut on_a_box = |name: &str, mut map: Map, region: u32| {
        let first = map.u32s("regions.main")[3 * region as usize];
        let main = map.u32s("order.map")[first as usize];
        let alone = map.u64s("regions.nodes")[region as usize] == 1;
        let nodes = map.tiles.iter_mut().flat_map(|t| &mut t.nodes);
        let of = nodes.filter(|v| v.region == region && (v.id == main) == alone);
        let mut of: Vec<&mut Node> = of.filter(|v| v.z_on.is_some()).collect();
        let id = of[0].id;
        of.retain(|v| v.id == id);
        of.into_iter().for_each(|v| v.z_below = None);
        raw(name, "it is not the main node", Raw::of(&map, 64));
    };
    on_a_box("name-on-a-box-of-another-node", middle(), 1);
    on_a_box("name-on-a-box-of-a-lone-node", lone(), 2);
    let mut late = middle();
    let nodes = late.tiles.iter_mut().flat_map(|t| &mut t.nodes);
    nodes
        .filter(|v| v.z_below != v.z_on)
        .for_each(|v| v.z_below = Some(80));
    raw(
        "name-below-too-late",
        "the closest view",
        Raw::of(&late, 64),
    );
    // Nothing of a region is in a tile: it, or one node of its own.
    let mut gone = map.clone();
    gone.tiles.iter_mut().for_each(|t| take_region(t, inner));
    gone.tiles.retain(is_new);
    raw("region-in-no-tile", "is in no tile", Raw::of(&gone, 64));
    let mut gone = map.clone();
    gone.tiles.iter_mut().for_each(|t| take_node(t, id));
    gone.tiles.retain(is_new);
    raw(
        "node-in-no-tile",
        "undrawn_nodes is not",
        Raw::of(&gone, 64),
    );
    tiles_of_a_map(raw, &map, inner, id);
    // The strength of the split of the root, and that of a region without children.
    let split = Raw::of(&full(), 64);
    let last = split.info.regions as usize - 1;
    for (name, array, i, value) in [
        ("split-of-a-flag-2", "weak", 0, vec![2]),
        ("split-of-no-children", "weak", last, vec![1]),
        (
            "split-of-less-than-no-bits",
            "with",
            0,
            (-1.0_f64).to_le_bytes().into(),
        ),
        (
            "bits-of-no-children",
            "without",
            last,
            7.5_f64.to_le_bytes().into(),
        ),
    ] {
        let poked = poke(&split, &format!("regions.split.{array}"), i, &value);
        raw(name, "regions.split says what cannot be", poked);
    }
    // Another name than the one that a user gave the region.
    let mut other = full();
    let regions = other.tiles.iter_mut();
    regions.for_each(|t| {
        for s in &mut t.strings {
            *s = s.replace("région", "regione");
        }
        sort_strings(t);
    });
    raw(
        "region-of-a-name-of-nobody",
        "says another name",
        Raw::of(&other, 64),
    );
    raw("undrawn-node-that-is-drawn", "undrawn_nodes is not", {
        small.clone().json(|m| m["undrawn_nodes"] = 1.into())
    });
    for key in ["region_px", "node_px"] {
        let raw_of = small.clone().json(|m| m["zoom"][key] = json!(0.99));
        raw(&format!("{key}-below-1"), "less than a pixel", raw_of);
    }
    // A region that fills the one around it, drawn all the same.
    let mut filled = folded();
    let t = &mut filled.tiles[0];
    let row = t.regions.iter().position(|g| g.id == 2).unwrap() + 1;
    let within = Region {
        id: 3,
        r: 0.275,
        depth: 2,
        kind: RegionKind::Subcommunity,
        ..t.regions[0]
    };
    assert_eq!(t.regions[0].id, 1);
    t.regions.insert(row, within);
    raw(
        "region-that-fills-its-parent",
        "the zoom of § 3.1",
        Raw::of(&filled, 64),
    );
    // The covering region: not said, and one around the deepest.
    let deeper = "a deeper one that covers it";
    let mut map = self::small();
    let covered = map.tiles.iter_mut();
    let covered = covered.filter(|t| t.cover != 0 && !t.nodes.is_empty());
    covered.take(1).for_each(uncover);
    raw("cover-forgotten", deeper, Raw::of(&map, 64));
    let mut map = touching();
    let first = |t: &Tile| t.regions.iter().find(|g| g.id == 1).copied();
    let outer = map.tiles.iter().find_map(first).unwrap();
    let mut tiles = map.tiles.iter_mut();
    let t = tiles.find(|t| t.cover == 3 && !t.nodes.is_empty()).unwrap();
    uncover(t);
    t.cover = outer.id;
    let row = t.regions.partition_point(|g| g.id < outer.id);
    let name = t.strings.len() as u32;
    t.strings.push(String::new());
    t.regions.insert(row, Region { name, ..outer });
    sort_strings(t);
    raw("cover-around-the-deepest", deeper, Raw::of(&map, 64));
    // By one step of a radius, in the first tile that has both; and all of one in the other, which
    // covers each tile that has it.
    let names = ["two-communities", "a-node-and-a-part", "two-nodes"];
    for (i, name) in names.into_iter().enumerate() {
        let map = Raw::of(&touch(Some(i)), 64);
        raw(
            &format!("{name}-that-overlap"),
            "two discs that overlap",
            map,
        );
    }
    let (large, tiny) = ((0.4, 0.4, 0.3), (0.45, 0.4, 0.002));
    let root = (0, KIND[0], ROOT);
    let apart = [root, (0, KIND[1], large), (0, KIND[1], tiny)];
    let part = [root, (0, KIND[1], ROOT), (1, KIND[2], large)];
    let node = (0.25, 0.4, 0.002);
    let nodes = [(1, node, "first"), (2, tiny, "second")];
    let beside = [(1, tiny, "first"), (2, node, "second")];
    for (name, regions, nodes) in [
        ("community-in-another", apart, nodes),
        ("node-in-a-part-beside-it", part, beside),
    ] {
        let map = map_of(&Tree::of(&regions, &nodes), &[], Shape::default());
        let what = "what is not in its covering region";
        raw(name, what, Raw::of(&map, 64));
    }
    labels_of_a_map(raw);
}

/// Which tiles are in a file, and what each has of the nearest one above it (§ 3.5). In
/// `map`, region `region` and node `node` begin after zoom 0, and are in two tiles or more.
fn tiles_of_a_map(raw: Take<'_>, map: &Map, region: u32, node: u32) {
    let edited = |edit: &dyn Fn(&mut Vec<Tile>)| {
        let mut map = map.clone();
        edit(&mut map.tiles);
        map.tiles.retain(is_new);
        Raw::of(&map, 64)
    };
    let has = |t: &Tile| t.regions.iter().any(|g| g.id == region);
    let from = map.tiles.iter().find(|t| has(t)).unwrap().z;
    raw(
        "region-too-late",
        "and the one above it has not",
        edited(&|tiles| {
            let first = tiles.iter_mut().filter(|t| t.z == from);
            first.for_each(|t| take_region(t, region));
        }),
    );
    let has = |t: &Tile| t.nodes.iter().any(|v| v.id == node);
    let from = map.tiles.iter().find(|t| has(t)).unwrap().z;
    raw(
        "node-too-late",
        "and the one above it has not",
        edited(&|tiles| {
            let first = tiles.iter_mut().filter(|t| t.z == from);
            first.for_each(|t| take_node(t, node));
        }),
    );
    // One of the two tiles of the deepest zoom in which a node begins is not in the file, or has
    // not the node, but another that begins there.
    let begins = "in which something begins";
    let two = |map: Map| {
        let nodes = |t: &Tile| -> Vec<u32> {
            let new = t.nodes.iter().filter(|v| v.zmin == t.z);
            new.map(|v| v.id).collect()
        };
        let deepest = map.tiles.last()?.z;
        let first = map.tiles.iter().position(|t| t.z == deepest)?;
        let of: Vec<Vec<u32>> = map.tiles[first..].iter().map(nodes).collect();
        let place = (0..of.len()).filter(|&i| of[i].len() > 1).find_map(|i| {
            let elsewhere = |v: &&u32| of.iter().filter(|ids| ids.contains(v)).count() > 1;
            Some((first + i, *of[i].iter().find(elsewhere)?))
        });
        Some((map, place?))
    };
    let (mut missing, (i, node)) = (1..99).map(pyramid).find_map(two).unwrap();
    let mut without = missing.clone();
    take_node(&mut without.tiles[i], node);
    raw("node-in-one-tile-of-two", begins, Raw::of(&without, 64));
    missing.tiles.remove(i);
    raw("tile-that-is-missing", begins, Raw::of(&missing, 64));
    // One that the file does not have, with all that it would hold.
    let mut more = map.clone();
    let has = |t: &&Tile| t.z > 0 && t.x % 2 == 0;
    let beside = |t: &Tile| map.drawn.tile((t.z, t.x + 1, t.y));
    let mut absent = map.tiles.iter().filter(has).map(beside);
    more.tiles.push(absent.find(|t| !is_new(t)).unwrap());
    more.tiles.sort_by_key(|t| tile_id(t.z, t.x, t.y));
    raw(
        "tile-with-nothing-new",
        "nothing begins in tile",
        Raw::of(&more, 64),
    );
    // One that has not an entity of the tile above it.
    let there = "which the one above it has there";
    let old = |t: &&mut Tile| t.regions.iter().any(|g| g.zmin < t.z && g.id != t.cover);
    raw("tile-without-an-old-region", there, {
        edited(&|tiles| {
            let t = tiles.iter_mut().rfind(old).unwrap();
            let g = t.regions.iter().find(|g| g.zmin < t.z && g.id != t.cover);
            let id = g.unwrap().id;
            take_region(t, id);
        })
    });
    let old = |t: &&mut Tile| t.nodes.iter().any(|v| v.zmin < t.z);
    raw("tile-without-an-old-node", there, {
        edited(&|tiles| {
            let t = tiles.iter_mut().rfind(old).unwrap();
            let v = t.nodes.iter().find(|v| v.zmin < t.z).unwrap().id;
            take_node(t, v);
        })
    });
}

/// The labels of regions.
fn labels_of_a_map(raw: Take<'_>) {
    // A label that lasts one quarter past the first of the reasons for which it ends (§ 3.4): the
    // region is large, or its nodes show and they are all that it says.
    let mut longer = |name: &str, mut map: Map, reason: &dyn Fn(&Region) -> bool| {
        let regions = map.tiles.iter().flat_map(|t| &t.regions);
        let id = regions.filter(|g| reason(g)).map(|g| g.id).next();
        let id = id.unwrap_or_else(|| panic!("{name}: no such region"));
        let tiles = map.tiles.iter_mut().flat_map(|t| &mut t.regions);
        let same = tiles.filter(|g| g.id == id);
        same.for_each(|g| g.z_off = g.z_off.map(|q| q + 1));
        raw(name, "does not end at its z_off", Raw::of(&map, 64));
    };
    let large = |g: &Region| (0..=80).find(|&q| pixels(g.r.into(), q) >= RULE.label_off_px);
    let nodes = |g: &Region| g.z_nodes.map(|z| 4 * z);
    longer("label-past-its-region", self::small(), &|g| {
        g.z_off.is_some() && g.z_off == large(g) && g.z_off != nodes(g)
    });
    let part = |g: &Region| g.kind == RegionKind::Subcommunity && g.nodes > 1;
    longer("label-over-its-nodes", uneven(), &|g| {
        part(g) && g.z_off < large(g) && g.z_off == nodes(g)
    });
    longer("label-over-its-node", lone(), &|g| {
        g.nodes == 1 && g.z_off < large(g)
    });
    longer("label-over-all-nodes", opening(), &|g| g.z_off < large(g));
    // What no encoder writes: a byte of a tile in the place of another.
    let map = self::small();
    // A tile with a name that comes.
    let row = |t: &Tile| t.nodes.iter().position(|v| v.z_on > Some(0));
    let i = map.tiles.iter().position(|t| row(t).is_some()).unwrap();
    let t = &map.tiles[i];
    let columns = |widths: &[usize], rows: usize| -> usize {
        widths.iter().map(|w| (w * rows).next_multiple_of(8)).sum()
    };
    let regions = [4, 4, 4, 4, 4, 4, 8, 1, 1, 1, 1, 1, 1, 1, 1, 1];
    let z_off = 40 + columns(&regions, t.regions.len());
    let nodes = z_off + t.regions.len().next_multiple_of(8) + 16;
    let z_below = nodes + columns(&[4, 4, 4, 4, 4, 4, 8, 1, 1, 1], t.nodes.len());
    let row = row(t).unwrap();
    for (name, what, at, byte) in [
        ("label-off-past-the-last-quarter", "region 2", z_off, 81),
        (
            "name-below-past-the-last-quarter",
            "node 30",
            z_below + row,
            81,
        ),
        (
            "name-below-before-it-is-on",
            "node 30",
            z_below + row,
            t.nodes[row].z_on.unwrap() - 1,
        ),
    ] {
        let mut map = Raw::of(&map, 64);
        assert_ne!(map.tiles[i].1[at], byte);
        map.tiles[i].1[at] = byte;
        raw(name, what, map);
    }
}

/// Takes a node out of a tile, if it is there.
fn take_node(t: &mut Tile, id: u32) {
    t.nodes.retain(|v| v.id != id);
    sort_strings(t);
}

/// Two communities, a pair of the matrix that no pair of the graph joins, and these
/// partners.
fn two_siblings(partners: Vec<u32>) -> Map {
    let mut map = bare(&[
        (0, RegionKind::Root, 9),
        (0, RegionKind::Community, 5),
        (0, RegionKind::Community, 4),
    ]);
    map.set("regions.partner", [vec![0], partners].concat());
    map.set("matrix.offsets", vec![0_u64, 1, 1, 1]);
    map.set("matrix.pairs", vec![1_u32 << 16 | 2]);
    map.set("measures.m1.matrix", vec![0_u64]);
    map
}

/// The last region, which has no children.
fn last(raw: &Raw) -> usize {
    raw.info.regions as usize - 1
}

/// Arrays that each hold what they may, and do not agree.
fn disagreeing(out: &mut Refused, small: &Raw, directed: &Raw, grouped: &Raw, summary: &Raw) {
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((format!("whole-{name}"), what, raw.build()));
    };
    // The two directions of a kind of array in each other's place, in every measure.
    for (name, what, ways) in [
        ("regions-turned", "crosses its edge", ["out", "in"]),
        (
            "matrix-turned",
            "crosses its edge",
            ["matrix.out", "matrix.in"],
        ),
        ("links-turned", "of no pair", ["links.out", "links.in"]),
    ] {
        let mut turned = directed.clone();
        for a in &mut turned.arrays {
            let m = a.name.splitn(3, '.').collect::<Vec<_>>();
            if let ["measures", m, array] = m[..]
                && let Some(way) = ways.iter().position(|w| *w == array)
            {
                a.name = format!("measures.{m}.{}", ways[1 - way]);
            }
        }
        raw(name, what, turned);
    }
    // Two more pairs leave the first region, and two fewer the second, each down one
    // chain of children, so that every parent still adds up.
    let mut moved = small.clone();
    let parents: Vec<u32> = (0..=last(small))
        .map(|i| u32::from_le_bytes(at(small, "regions.parent", i)))
        .collect();
    let external = |i: usize| u64::from_le_bytes(at(small, "measures.m2.external", i));
    for (top, by) in [(1, 2_i64), (2, -2)] {
        let mut next = Some(top);
        while let Some(i) = next {
            for m in ["m2", "m3"] {
                let name = format!("measures.{m}.external");
                let amount = u64::from_le_bytes(at(&moved, &name, i));
                let amount = amount.checked_add_signed(by).unwrap();
                moved = poke(&moved, &name, i, &amount.to_le_bytes());
            }
            next = (i + 1..parents.len())
                .filter(|&c| parents[c] as usize == i)
                .max_by_key(|&c| external(c));
        }
    }
    raw("pairs-moved-to-a-sibling", "crosses its edge", moved);
    // The same with an amount, which may be negative.
    let mut moved = small.clone();
    for (top, by) in [(1, 1_i128), (2, -1)] {
        let mut next = Some(top);
        while let Some(i) = next {
            let name = "measures.m4.external";
            let amount = i128::from_le_bytes(at(&moved, name, i)) + by;
            moved = poke(&moved, name, i, &amount.to_le_bytes());
            next = (i + 1..parents.len()).find(|&c| parents[c] as usize == i);
        }
    }
    raw("amount-moved-to-a-sibling", "crosses its edge", moved);
    // The same below the first level, between two regions without children: only what
    // joins them bounds it.
    let leaf = |i: usize| !parents.contains(&(i as u32));
    let (from, to) = (1..parents.len())
        .filter(|&i| parents[i] != 0 && leaf(i) && external(i) > 0)
        .find_map(|i| {
            let mate = |&c: &usize| parents[c] == parents[i] && c != i && leaf(c);
            Some((i, (1..parents.len()).find(mate)?))
        })
        .unwrap();
    let mut moved = small.clone();
    for m in ["m2", "m3"] {
        let name = format!("measures.{m}.external");
        let of = |i| u64::from_le_bytes(at(small, &name, i));
        moved = poke(&moved, &name, to, &(of(from) + of(to)).to_le_bytes());
        moved = poke(&moved, &name, from, &[0; 8]);
    }
    raw("pairs-moved-below", "crosses its edge", moved);
    raw(
        "link-of-no-event",
        "of no event",
        grouped
            .clone()
            .array("measures.m1.links", |a| a.bytes.fill(0)),
    );
    // An amount on the way back of a link that goes one way.
    let there = one_way(directed);
    let (back, way) = (
        mirror(directed, there),
        at::<1>(directed, "adjacency.dir", there)[0],
    );
    let [none, turned] = if way == 1 {
        ["in", "out"]
    } else {
        ["out", "in"]
    };
    let mut one = [0; 32];
    one[0] = 1;
    let more = poke(directed, &format!("measures.m1.links.{none}"), there, &one);
    raw(
        "link-of-no-pair",
        "of no pair",
        poke(&more, &format!("measures.m1.links.{turned}"), back, &one),
    );
    raw("partner-of-another-region", "another partner", {
        let (i, other) = (1..parents.len())
            .filter_map(|i| {
                let mate = u32::from_le_bytes(at(small, "regions.partner", i)) as usize;
                let other = |&c: &usize| parents[c] == parents[i] && c != i && c != mate;
                Some((i, (1..parents.len()).find(other)?))
            })
            .next()
            .unwrap();
        poke(small, "regions.partner", i, &(other as u32).to_le_bytes())
    });
    let mut rows = vec![(0, RegionKind::Root, 65_536)];
    rows.extend(repeat_n((0, RegionKind::Community, 1), 65_536));
    let mut wide = bare(&rows);
    wide.set("matrix.offsets", [vec![0_u64], vec![1; 65_537]].concat());
    wide.set("matrix.pairs", vec![1_u32 << 16 | 2]);
    wide.set("measures.m1.matrix", vec![0_u64]);
    raw(
        "matrix-of-65536-children",
        "matrix: row 0",
        Raw::of(&wide, 64),
    );
    // The root of a layer against its nodes.
    let i32_at = |name: &str, i| i32::from_le_bytes(at(small, name, i));
    raw("layer-root-min", "the root's min", {
        let v = i32_at("layers.l1.region.min", 0) + 1;
        poke(small, "layers.l1.region.min", 0, &v.to_le_bytes())
    });
    raw("layer-root-max", "the root's max", {
        let v = i32_at("layers.l1.region.max", 0) + 1;
        poke(small, "layers.l1.region.max", 0, &v.to_le_bytes())
    });
    raw("layer-root-sum", "the root's sum", {
        let sum = i128::from_le_bytes(at(small, "layers.l1.region.sum", 0)) + 1;
        poke(small, "layers.l1.region.sum", 0, &sum.to_le_bytes())
    });
    raw("layer-root-m2", "the root's m2", {
        // By the last bit, as another order of the sums can give.
        let m2 = u64::from_le_bytes(at(small, "layers.l1.region.m2", 0)) + 1;
        poke(small, "layers.l1.region.m2", 0, &m2.to_le_bytes())
    });
    raw("layer-kinds-swapped", "the root's hist", {
        small.clone().array("layers.l2.hist", |a| {
            a.bytes.chunks_mut(16).for_each(|b| b.rotate_left(8));
        })
    });
    raw("layer-bins-backwards", "the root's hist", {
        small.clone().array("layers.l1.hist", |a| {
            let bars: Vec<[u8; 24]> = a.bytes.chunks(24).map(|b| b.try_into().unwrap()).collect();
            let turned = bars.iter().flat_map(|b| b.chunks(8).rev().flatten());
            a.bytes = turned.copied().collect();
        })
    });
    // A region without children against its parent.
    let leaf = (1..parents.len())
        .rev()
        .find(|&i| u64::from_le_bytes(at(small, "layers.l1.region.count", i)) > 1)
        .unwrap();
    raw("layer-child-below-its-parent", "the children of region", {
        poke(
            small,
            "layers.l1.region.min",
            leaf,
            &(-10_i32).to_le_bytes(),
        )
    });
    raw("layer-child-above-its-parent", "the children of region", {
        poke(small, "layers.l1.region.max", leaf, &9999_i32.to_le_bytes())
    });
    raw("layer-child-sum", "the children of region", {
        let sum = i128::from_le_bytes(at(small, "layers.l1.region.sum", leaf)) + 1;
        poke(small, "layers.l1.region.sum", leaf, &sum.to_le_bytes())
    });
    raw("layer-child-hist", "the children of region", {
        let bars = 3 * leaf..3 * leaf + 3;
        let full = bars
            .clone()
            .find(|&b| at::<8>(small, "layers.l1.hist", b) != [0; 8])
            .unwrap();
        swap(
            small,
            "layers.l1.hist",
            full,
            if full == bars.start {
                full + 1
            } else {
                bars.start
            },
        )
    });
    raw("summary-layer-count", "the children of region 0", {
        let few = u64::from_le_bytes(at(summary, "layers.l2.region.count", 0)) - 1;
        poke(summary, "layers.l2.region.count", 0, &few.to_le_bytes())
    });
    // One region has a value more than it has nodes, and so has every region above it.
    let mut past = summary.clone();
    let mut i = last(summary);
    loop {
        let name = "layers.l2.region.count";
        let more = u64::from_le_bytes(at(summary, "regions.nodes", last(summary))) + 1;
        let count = u64::from_le_bytes(at(summary, name, i)) + more;
        past = poke(&past, name, i, &count.to_le_bytes());
        if i == 0 {
            break;
        }
        i = u32::from_le_bytes(at(summary, "regions.parent", i)) as usize;
    }
    raw("summary-layer-count-past-the-nodes", "disagree", past);
    raw("summary-layer-count-above", "the children of region 0", {
        let many = u64::from_le_bytes(at(summary, "layers.l2.region.count", 0)) + 1;
        poke(summary, "layers.l2.region.count", 0, &many.to_le_bytes())
    });
}

/// A group that holds more nodes than its children, and whose least and largest values
/// are inside theirs.
fn outside_the_children(out: &mut Refused, grouped: &Raw) {
    let of = |name: &str, i| i64::from_le_bytes(at(grouped, name, i));
    let regions = grouped.info.regions as usize;
    let parent = |i| u32::from_le_bytes(at(grouped, "regions.parent", i)) as usize;
    // A region beside nodes that no child of its parent holds: its rows have less than what
    // crosses its edge, and here more.
    let sum = |p: usize| {
        (p + 1..regions)
            .filter(|&c| parent(c) == p)
            .map(|c| of("regions.nodes", c))
            .sum::<i64>()
    };
    let row = |c: usize| of("outer.offsets", c) as usize..of("outer.offsets", c + 1) as usize;
    let beside = (1..regions)
        .find(|&c| sum(parent(c)) < of("regions.nodes", parent(c)) && !row(c).is_empty())
        .unwrap();
    let mut more = grouped.clone();
    for m in ["m1", "m2"] {
        let (name, e) = (format!("measures.{m}.outer"), row(beside).start);
        more = poke(&more, &name, e, &(of(&name, e) + 1_000_000).to_le_bytes());
    }
    out.push((
        "whole-outer-amount-beside-nodes".into(),
        "crosses its edge",
        more.build(),
    ));
    for (name, end, other) in [
        ("whole-layer-min-above-a-child", "min", "max"),
        ("whole-layer-max-below-a-child", "max", "min"),
    ] {
        let end = format!("layers.l2.region.{end}");
        let other = format!("layers.l2.region.{other}");
        let group = (1..regions)
            .find(|&p| {
                let mut children = (p + 1..regions).filter(|&c| parent(c) == p);
                let own = children
                    .clone()
                    .map(|c| of("regions.nodes", c))
                    .sum::<i64>()
                    < of("regions.nodes", p);
                own && of(&end, p) != of(&end, parent(p))
                    && children.any(|c| of(&end, c) == of(&end, p))
            })
            .unwrap();
        let raw = poke(grouped, &end, group, &of(&other, group).to_le_bytes());
        out.push((name.into(), "the children of region", raw.build()));
    }
}

/// A map of two nodes with these links.
fn two_nodes(offsets: Vec<u64>, targets: Vec<u32>) -> Raw {
    let mut map = bare(&[(0, RegionKind::Root, 2), (0, RegionKind::Community, 2)]);
    map.set("adjacency.offsets", offsets);
    map.set("adjacency.targets", targets);
    Raw::of(&map, 64)
}

/// A link that the directed graph has one way only.
fn one_way(raw: &Raw) -> usize {
    (0..)
        .find(|&i| at::<1>(raw, "adjacency.dir", i) != [3])
        .unwrap()
}

/// The entry of the link of entry `i` from its other end.
pub fn mirror(raw: &Raw, i: usize) -> usize {
    let start = |v: usize| u64::from_le_bytes(at(raw, "adjacency.offsets", v)) as usize;
    let target = |i| u32::from_le_bytes(at(raw, "adjacency.targets", i)) as usize;
    let from = (0..).find(|&v| start(v + 1) > i).unwrap();
    let mut back = start(target(i))..start(target(i) + 1);
    back.find(|&j| target(j) == from).unwrap()
}

/// The bytes of value `i` of the array `name`.
pub fn at<const N: usize>(raw: &Raw, name: &str, i: usize) -> [u8; N] {
    raw.data(name)[i * N..(i + 1) * N].try_into().unwrap()
}

/// `raw` with value `i` of the array `name` replaced.
pub fn poke(raw: &Raw, name: &str, i: usize, value: &[u8]) -> Raw {
    raw.clone().array(name, |a| {
        assert_eq!(a.width, value.len(), "{name}");
        a.bytes[i * value.len()..(i + 1) * value.len()].copy_from_slice(value);
    })
}

/// `raw` with two values of the array `name` in each other's place.
fn swap(raw: &Raw, name: &str, i: usize, j: usize) -> Raw {
    raw.clone().array(name, |a| {
        for b in 0..a.width {
            a.bytes.swap(i * a.width + b, j * a.width + b);
        }
    })
}
