// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the views of a map show (§ 6), read back from the tiles of its file: at each quarter of
//! a zoom and between two, no label overlaps another, none stands in two places, and no name
//! covers a node that it should not.

use std::collections::{BTreeMap, BTreeSet};

use everygraph_core::Memory;
use everygraph_map::egmap::{LayoutKind, Node, Tile};
use everygraph_oracle::tier::tier;

use crate::builder::graphs;
use crate::mapped::{Graph, Mapped, random, tiles};
use crate::open;
use crate::support::fixtures::{fixtures, meeting, middle};
use crate::support::labels::{self, covers, overlap, pixels};
use crate::support::map::Map;
use crate::support::tree::drawn_from;
use crate::support::view::{CLOSER, View};

type At = (u8, u32, u32);

/// The views of a map at each zoom of its tiles. A tile that the file does not have is drawn
/// from the nearest above it, and below the last tiles that one stands for all.
fn views(tiles: Vec<Tile>, nested: bool, nodes: u64) -> Vec<View> {
    let deepest = tiles.iter().map(|t| t.z).max().unwrap();
    let file: BTreeMap<At, Tile> = tiles.into_iter().map(|t| ((t.z, t.x, t.y), t)).collect();
    // The tiles with one of the file below them.
    let mut above = BTreeSet::new();
    for &(z, x, y) in file.keys() {
        above.extend((1..=z).map(|up| (z - up, x >> up, y >> up)));
    }
    let mut out: Vec<View> = (0..=deepest).map(|_| View::default()).collect();
    let mut left = vec![(file[&(0, 0, 0)].clone(), 0)];
    while let Some((t, z)) = left.pop() {
        out[usize::from(z)].add(&t);
        let at = (t.z, t.x, t.y);
        if z == deepest {
        } else if above.contains(&at) {
            for (x, y) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let child = (t.z + 1, 2 * t.x + x, 2 * t.y + y);
                let drawn = || drawn_from(&t, child, nested, nodes);
                left.push((file.get(&child).cloned().unwrap_or_else(drawn), z + 1));
            }
        } else {
            left.push((t, z + 1));
        }
    }
    out
}

/// Asserts the rules of § 6 in every view of the map, and gives how many labels of regions and
/// of nodes were in one view, and how many nodes lay under names, at the most.
fn check(name: &str, file: Vec<u8>) -> [usize; 3] {
    let reader = open(file).unwrap();
    let source = &reader.metadata().source;
    let (nested, nodes) = (source.layout == LayoutKind::NestedDiscs, source.nodes);
    let views = views(tiles(&reader), nested, nodes);
    let deepest = views.len() - 1;
    for (z, pair) in views.windows(2).enumerate() {
        let stay = pair[0]
            .regions
            .keys()
            .all(|g| pair[1].regions.contains_key(g))
            && pair[0].nodes.keys().all(|v| pair[1].nodes.contains_key(v));
        assert!(stay, "{name}: an entity of zoom {z} is not at the next");
    }
    let last = views[deepest].nodes.values().map(|(v, _)| v);
    let from = |v: &Node| v.z_on.unwrap_or(u8::MAX);
    let main: BTreeMap<u32, u8> = (last.clone().filter(|v| v.main))
        .map(|v| (v.region, from(v)))
        .collect();
    for v in last {
        let before = main.get(&v.region).is_some_and(|&main| from(v) < main);
        assert!(
            !before,
            "{name}: node {} has its name before the main one",
            v.id
        );
    }
    let mut most = [0; 3];
    for q in 0..=4 * (deepest as u8 + CLOSER) {
        // A view draws the tiles of the nearest zoom: those of the next from half a zoom on.
        let view = &views[usize::from((q + 2) / 4).min(deepest)];
        // The last is as near to the next quarter as a view can be.
        for after in [0.0, 0.5, 1.0 - f64::EPSILON] {
            let found = view.check(q, after, nodes, name);
            most = [0, 1, 2].map(|i| most[i].max(found[i]));
        }
    }
    most
}

/// The labels of a builder that rounds a quarter to its zoom, that places the name of a node
/// without a look at the regions or at the nodes drawn later, or that lets a node have its name
/// before the main one of its region, break a rule in one of these.
#[test]
fn no_label_of_a_view_covers_what_it_should_not() {
    let mut most = [0; 3];
    let mut add = |found: [usize; 3]| most = [0, 1, 2].map(|i| most[i].max(found[i]));
    for (name, file) in fixtures() {
        add(check(name, file));
    }
    for directed in [false, true] {
        for (name, m) in graphs(directed) {
            add(check(&name, m.map(&[1], &Memory::unlimited()).0));
        }
    }
    let n = tier().pick(3_000, 20_000, 200_000);
    let rows = random(n, 3 * n, 69);
    let m = Mapped::new(Graph::new(n, false, &rows), None, &Default::default());
    add(check("generated", m.map(&[1], &Memory::unlimited()).0));
    assert!(most[0] > 50 && most[1] > 1_000 && most[2] > 50, "{most:?}");
}

/// What the two maps of names are there for. In one the name of the main node, in the middle of its
/// group, comes with the discs and covers most of them. In the other two such names overlap: that
/// of the lower degree comes as soon as the two are apart, and before every other of its group.
#[test]
fn the_first_name_of_a_group_is_that_of_its_main_node() {
    let nodes = |map: Map| {
        let mut nodes: BTreeMap<u32, Node> = BTreeMap::new();
        nodes.extend(map.tiles.iter().flat_map(|t| &t.nodes).map(|v| (v.id, *v)));
        nodes.into_values().collect::<Vec<Node>>()
    };
    let from = |v: &Node| v.z_on.unwrap();
    let name = |v: &Node, q, text| labels::name((v.x, v.y, v.r), &|d| pixels(d, q), text, v.main);
    let all = nodes(middle());
    let (main, others) = all.split_first().unwrap();
    let first = from(main);
    assert!(main.main && first == 4 * main.zmin);
    let rect = name(main, first, "in the middle");
    let under = |v: &&Node| covers(rect, (v.x, v.y, v.r), &|d| pixels(d, first));
    let under: Vec<u8> = others.iter().filter(under).map(from).collect();
    assert!(
        under.len() == 12 && under.iter().all(|&q| q > first),
        "{under:?}"
    );

    let all = nodes(meeting());
    let (left, right) = (from(&all[0]), from(&all[1]));
    let meet = |q| {
        let [one, two] = [(0, "first of the left"), (1, "first of the right")]
            .map(|(v, text)| name(&all[v], q, text));
        overlap(one, two)
    };
    assert!(all[0].main && all[1].main && left < right);
    assert!((left..right).all(meet) && !meet(right));
    let least = |g| {
        let others = all.iter().filter(|v| v.region == g && !v.main);
        others.map(from).min().unwrap()
    };
    assert!(least(1) < right && right <= least(2));
}
