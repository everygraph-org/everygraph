// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checks what the views of a map file show (`docs/spec/egmap.md` § 6), on a real map, with the
//! widths and the boxes of the tests. It stops at the first rule that a view breaks.
//!
//! ```text
//! map_views names --map FILE.egmap
//! map_views dive --map FILE.egmap [--nodes N]
//! ```
//!
//! `names` holds the name of every node at every quarter of a zoom against the discs of all nodes
//! that are drawn there, one by one. For each quarter it prints a JSON line: the nodes drawn, their
//! names, the nodes without a name that a name covers, and of the groups of 8 nodes or more with
//! a main node, those whose nodes are drawn, those that show its name and those that show any.
//!
//! `dive` goes from the first view to the closest one at N nodes, 100 by default, spread over the
//! map, in a view of 1,600 by 1,000 pixels at each quarter of a zoom, at its middle and at its
//! end. It reads the tiles as a viewer does. No two labels overlap, no name covers a node that it
//! should not, and nothing that is still in the view goes off, but for a label at its end.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

#[path = "../tests/support/mod.rs"]
mod support;
#[path = "../tests/support/view.rs"]
mod view;

use std::collections::{BTreeMap, HashMap};

use everygraph_io::FileSource;
use everygraph_map::egmap::{EgmapError, LayoutKind, MapReader, Tile};
use support::Disc;
use support::labels::{end, pixels};
use support::tree::drawn_from;

use view::{CLOSER, View, is_named};

type Map = MapReader<FileSource>;

fn names(map: &Map) {
    let mut all = View::default();
    let each = |mut t: Tile| {
        t.lines.clear();
        t.regions.clear();
        all.add(&t);
        Ok::<(), EgmapError>(())
    };
    map.for_each_tile(each).expect("the tiles");
    // By region: its nodes, its main node and the first quarter of a name.
    let mut groups: HashMap<u32, (u32, Option<u32>, u8)> = HashMap::new();
    for (v, _) in all.nodes.values() {
        let group = groups.entry(v.region).or_insert((0, None, u8::MAX));
        group.0 += 1;
        group.1 = group.1.or(v.main.then_some(v.id));
        group.2 = group.2.min(v.z_on.unwrap_or(u8::MAX));
    }
    for q in 0..=4 * (map.max_zoom() + CLOSER) {
        let covered = all.check_names(q, &|d| pixels(d, q), "a name");
        let nodes = || all.nodes.values().map(|(v, _)| v);
        let drawn = nodes().filter(|v| 4 * v.zmin <= q).count();
        let named = nodes().filter(|v| is_named(v, q)).count();
        let (mut open, mut own, mut any) = (0, 0, 0);
        for &(count, main, first) in groups.values() {
            let Some(main) = main.filter(|_| count >= 8).map(|v| &all.nodes[&v].0) else {
                continue;
            };
            open += usize::from(4 * main.zmin <= q);
            own += usize::from(is_named(main, q));
            any += usize::from(first <= q);
        }
        println!(
            "{{\"zoom\": {}, \"drawn\": {drawn}, \"names\": {named}, \"under_names\": {covered}, \"groups\": {open}, \"with_their_first_name\": {own}, \"with_a_name\": {any}}}",
            f64::from(q) / 4.0,
        );
    }
}

/// A rectangle of the map: left, right, top and bottom.
type Window = [f64; 4];

/// Whether the edge of a disc passes through a window.
fn crosses((x, y, r): Disc, w: Window) -> bool {
    let (x, y, r) = (f64::from(x), f64::from(y), f64::from(r));
    let near = [x - x.clamp(w[0], w[1]), y - y.clamp(w[2], w[3])];
    let far = [
        (x - w[0]).abs().max((x - w[1]).abs()),
        (y - w[2]).abs().max((y - w[3]).abs()),
    ];
    near[0].hypot(near[1]) < r * 0.999_999 && far[0].hypot(far[1]) > r * 1.000_001
}

/// Tile `(z, x, y)` as a reader draws it: that of the file, or from the nearest above it.
fn drawn(map: &Map, nested: bool, (z, x, y): (u8, u32, u32)) -> Tile {
    let above = |up: u8| map.tile(z - up, x >> up, y >> up).expect("a tile");
    let (up, found) = (0..=z)
        .find_map(|up| above(up).map(|t| (up, t)))
        .expect("the tile of zoom 0");
    if up == 0 {
        return found;
    }
    drawn_from(&found, (z, x, y), nested, map.metadata().source.nodes)
}

fn dive(map: &Map, count: u64) {
    let source = &map.metadata().source;
    let (nested, nodes) = (source.layout == LayoutKind::NestedDiscs, source.nodes);
    let deepest = map.max_zoom();
    let positions = map.section("positions").expect("the places of the nodes");
    let (mut views, mut most) = (0, [0; 3]);
    for i in 0..count.min(nodes) {
        let at = 2 * (i * nodes / count.min(nodes));
        let chunk = u64::from(positions.chunk);
        let part = map.chunk(positions, at / chunk).expect("a chunk");
        let part = &part[(at % chunk) as usize * 4..][..8];
        let place = |k: usize| f32::from_le_bytes(part[k..k + 4].try_into().expect("four bytes"));
        let (x, y) = (f64::from(place(0)), f64::from(place(4)));
        let mut tiles: BTreeMap<(u8, u32, u32), Tile> = BTreeMap::new();
        let mut before = View::default();
        for q in 0..=4 * (deepest + CLOSER) {
            let z = ((q + 2) / 4).min(deepest);
            let half = |px: f64| px / 2.0 / pixels(1.0, q);
            let window = [
                (x - half(1600.0)).max(0.0),
                (x + half(1600.0)).min(1.0),
                (y - half(1000.0)).max(0.0),
                (y + half(1000.0)).min(1.0),
            ];
            let side = f64::from(1_u32 << z);
            let of = |v: f64| ((v * side) as u32).min((1 << z) - 1);
            let mut view = View::default();
            for tx in of(window[0])..=of(window[1]) {
                for ty in of(window[2])..=of(window[3]) {
                    let place = (z, tx, ty);
                    let t = tiles
                        .entry(place)
                        .or_insert_with(|| drawn(map, nested, place));
                    view.add(t);
                }
            }
            tiles.retain(|place, _| place.0 + 1 >= z);
            for after in [0.0, 0.5, 1.0 - f64::EPSILON] {
                let found = view.check(q, after, nodes, "a view");
                most = [0, 1, 2].map(|i| most[i].max(found[i]));
                views += 1;
            }
            for (g, lines) in before.regions.values() {
                let Some((_, now)) = view.regions.get(&g.id) else {
                    assert!(
                        !crosses((g.x, g.y, g.r), window),
                        "region {} goes off at quarter {q}",
                        g.id
                    );
                    continue;
                };
                let on = lines.iter().take_while(|l| l.1 < q).count();
                assert!(
                    end(g, nodes) <= q || now.starts_with(&lines[..on]),
                    "a line of region {} goes off at quarter {q}",
                    g.id
                );
            }
            for (v, _) in before.nodes.values() {
                assert!(
                    view.nodes.contains_key(&v.id) || !crosses((v.x, v.y, v.r), window),
                    "node {} goes off at quarter {q}",
                    v.id
                );
            }
            before = view;
        }
    }
    println!(
        "{{\"dives\": {}, \"views\": {views}, \"most_labels_of_regions\": {}, \"most_names\": {}, \"most_under_names\": {}}}",
        count.min(nodes),
        most[0],
        most[1],
        most[2]
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1)
    };
    let path = option("--map").expect("--map FILE.egmap");
    let map = MapReader::open(FileSource::open(path).expect("the file")).expect("a map");
    match args.first().map(String::as_str) {
        Some("names") => names(&map),
        Some("dive") => dive(
            &map,
            option("--nodes").map_or(100, |n| n.parse().expect("a number")),
        ),
        _ => panic!("names or dive"),
    }
}
