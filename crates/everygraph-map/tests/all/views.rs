// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the views of a map show (§ 6), read back from the tiles of its file: at each quarter of
//! a zoom and between two, no label overlaps another, none stands in two places, and no name
//! covers a node that it should not.

use std::collections::{BTreeMap, BTreeSet};

use everygraph_core::Memory;
use everygraph_map::egmap::{LayoutKind, Node, Region, Tile};
use everygraph_oracle::tier::tier;

use crate::builder::{graphs, rising};
use crate::mapped::{Graph, Mapped, random, tiles};
use crate::support::fixtures::{fixtures, meeting, middle, outlines};
use crate::support::labels::{self, covers, overlap, pixels};
use crate::support::map::Map;
use crate::support::tree::drawn_from;
use crate::view::{CLOSER, View};
use crate::{open, read_array};

type At = (u8, u32, u32);

/// The views of a map at each zoom of its tiles. A tile that the file does not have is drawn
/// from the nearest above it, and below the last tiles that one stands for all.
fn views(tiles: Vec<Tile>, nested: bool) -> Vec<View> {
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
                let drawn = || drawn_from(&t, child, nested);
                left.push((file.get(&child).cloned().unwrap_or_else(drawn), z + 1));
            }
        } else {
            left.push((t, z + 1));
        }
    }
    out
}

/// Asserts the rules of § 6 in every view of the map. Gives how many labels of regions and of nodes
/// were in one view, how many nodes lay under names, and how many labels were on an outline, at the
/// most; and how many names were near below the label of a region.
fn check(name: &str, file: Vec<u8>) -> [usize; 5] {
    let reader = open(file).unwrap();
    let nested = reader.metadata().source.layout == LayoutKind::NestedDiscs;
    let views = views(tiles(&reader), nested);
    let deepest = views.len() - 1;
    for (z, pair) in views.windows(2).enumerate() {
        let stay = pair[0]
            .regions
            .keys()
            .all(|g| pair[1].regions.contains_key(g))
            && pair[0].nodes.keys().all(|v| pair[1].nodes.contains_key(v));
        assert!(stay, "{name}: an entity of zoom {z} is not at the next");
    }
    // No node has its name before the main one of its region, and that one has none while the label
    // of the region, which says it, is in the middle.
    let last = &views[deepest].nodes;
    let from = |v: &Node| v.z_on.unwrap_or(u8::MAX);
    let words = |name: &str| -> Vec<u32> {
        let bytes = read_array(&reader, name);
        let words = bytes.as_chunks().0.iter();
        words.map(|b| u32::from_le_bytes(*b)).collect()
    };
    if reader.section("regions.main").is_some() {
        let (main, order) = (words("regions.main"), words("order.map"));
        for (v, _) in last.values() {
            let first = order.get(main[3 * v.region as usize] as usize);
            let first = first.and_then(|main| last.get(main));
            let before =
                first.is_some_and(|(main, _)| main.region == v.region && from(v) < from(main));
            assert!(
                !before,
                "{name}: node {} has its name before the main one",
                v.id
            );
            // One that fills the region around it is not drawn.
            let Some((g, _)) = views[deepest].regions.get(&v.region) else {
                continue;
            };
            let is_main = first.is_some_and(|(main, _)| main.id == v.id) && g.nodes > 1;
            let away = [g.z_top, g.z_edge, g.z_off].into_iter().flatten().min();
            let away = away.unwrap_or(u8::MAX);
            assert!(
                !is_main || g.z_on.is_none_or(|on| on >= away) || from(v) >= away,
                "{name}: region {} says the name of node {} beside it",
                g.id,
                v.id
            );
        }
    }
    let parents = words("regions.parent");
    let closest = 4 * (deepest as u8 + CLOSER);
    let near = views[deepest].check_rises(closest, name);
    let mut most = [0, 0, 0, 0, near];
    for q in 0..=closest {
        // A view draws the tiles of the nearest zoom: those of the next from half a zoom on.
        let view = &views[usize::from((q + 2) / 4).min(deepest)];
        // The last is as near to the next quarter as a view can be.
        for after in [0.0, 0.5, 1.0 - f64::EPSILON] {
            let [regions, nodes, covered] = view.check(q, after, name);
            let outlines = view.check_outlines(q, after, name, &parents);
            let found = [regions, nodes, covered, outlines, near];
            most = [0, 1, 2, 3, 4].map(|i| most[i].max(found[i]));
        }
    }
    most
}

/// The labels of a builder that rounds a quarter to its zoom, that places the name of a node
/// without a look at the regions or at the nodes drawn later, that lets it go up into the label of a
/// region, that lets a node have its name before the main one of its region, or that says the name of
/// that one twice, break a rule in one of these.
#[test]
fn no_label_of_a_view_covers_what_it_should_not() {
    let mut most = [0; 5];
    let mut add = |found: [usize; 5]| most = [0, 1, 2, 3, 4].map(|i| most[i].max(found[i]));
    for (name, file) in fixtures() {
        add(check(name, file));
    }
    for directed in [false, true] {
        for (name, m) in graphs(directed) {
            add(check(&name, m.map(&[1], &Memory::unlimited()).0));
        }
    }
    for m in rising() {
        add(check(
            "a name that rises",
            m.map(&[1], &Memory::unlimited()).0,
        ));
    }
    let n = tier().pick(3_000, 20_000, 200_000);
    let rows = random(n, 3 * n, 69);
    let m = Mapped::new(Graph::new(n, false, &rows), None, &Default::default());
    add(check("generated", m.map(&[1], &Memory::unlimited()).0));
    let least = [20, 1_000, 50, 10, 0];
    assert!((0..5).all(|i| most[i] > least[i]), "{most:?}");
}

/// What the two maps of names are there for. In one the name of the main node, in the middle of its
/// group, comes with the discs, on a box over most of them. In the other the names of two main nodes
/// overlap: that of the lower degree comes as soon as it may, on a box, and goes below its node when
/// it is apart from the other there; and it comes before every other of its group.
#[test]
fn the_first_name_of_a_group_is_that_of_its_main_node() {
    let nodes = |map: Map| {
        let mut nodes: BTreeMap<u32, Node> = BTreeMap::new();
        nodes.extend(map.tiles.iter().flat_map(|t| &t.nodes).map(|v| (v.id, *v)));
        nodes.into_values().collect::<Vec<Node>>()
    };
    let from = |v: &Node| v.z_on.unwrap();
    let name = |v: &Node, q, text, on_box| labels::name_from((v.x, v.y, v.r), q, text, on_box);
    let hides = |rect, v: &Node, q| covers(rect, (v.x, v.y, v.r), &|d| pixels(d, q));
    let all = nodes(middle());
    let (main, others) = all.split_first().unwrap();
    let first = from(main);
    assert_eq!(first, 4 * main.zmin);
    let under = |q, on_box| {
        let rect = name(main, q, "in the middle", on_box);
        let under = others.iter().filter(|v| hides(rect, v, q));
        under.map(from).collect::<Vec<u8>>()
    };
    let on_box = under(first, true);
    assert!(
        on_box.len() >= 12 && on_box.iter().all(|&q| q > first),
        "{on_box:?}"
    );
    // It goes below its node where it covers none there.
    let below = main.z_below.unwrap();
    assert!((first..below).all(|q| !under(q, false).is_empty()) && under(below, false).is_empty());

    let all = nodes(meeting());
    let (one, other) = (&all[0], &all[1]);
    let free = |q, on_box| {
        let there = name(one, q, "first of the left", false);
        let here = name(other, q, "first of the right", on_box);
        !overlap(there, here) && !hides(here, one, q)
    };
    // The first is alone at the edge of its community: no box.
    let (left, right, below) = (from(one), from(other), other.z_below.unwrap());
    assert!(one.z_below == one.z_on && left < right && right < below);
    assert!((left..right).all(|q| !free(q, true) && !free(q, false)) && free(right, true));
    assert!((right..below).all(|q| !free(q, false)) && free(below, false));
    let least = |g| {
        let others = all.iter().filter(|v| v.region == g && v.id > 1);
        others.map(from).min().unwrap()
    };
    assert!(least(1) < right && right <= least(2));
}

/// Where the names of three groups stand: in the middle while what they hold is not seen; then that of
/// one on its outline, and that of another at the top, since a node beside it is where the outline is
/// highest. The third is a small one, and its name comes later.
#[test]
fn the_name_of_a_group_stands_in_the_middle_then_on_its_outline_or_at_the_top() {
    let map = outlines();
    let regions = |id: u32| {
        let regions = map
            .tiles
            .iter()
            .flat_map(|t| t.regions.iter().map(move |g| (t, g)));
        let (t, g) = { regions }.find(|(_, g)| g.id == id).unwrap();
        (&t.strings[g.name as usize][..], *g)
    };
    let (one, two, three) = (regions(1), regions(2), regions(3));
    assert_eq!([one.0, two.0, three.0], ["hub 1", "hub 2", "hub 3"]);
    let from = |g: &Region| [g.z_on, g.z_top, g.z_edge].map(|q| q.unwrap_or(u8::MAX));
    let ([on, top, edge], [on_two, top_two, edge_two]) = (from(&one.1), from(&two.1));
    assert!(on < edge && top == u8::MAX, "{:?}", one.1);
    assert!(
        on_two < top_two && edge_two == u8::MAX && top_two < 80,
        "{:?}",
        two.1
    );
    assert!(from(&three.1)[0] > on, "{:?}", three.1);
}
