// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checks what the views of a map file show (`docs/spec/egmap.md` § 6), on a real map, with the
//! widths and the boxes of the tests. It stops at the first rule that a view breaks.
//!
//! ```text
//! map_views labels --map FILE.egmap
//! map_views groups --map FILE.egmap
//! map_views dive --map FILE.egmap [--nodes N]
//! ```
//!
//! `labels` holds every label of the map, at every quarter of a zoom and just before the next one,
//! against every other label and against the discs of all nodes that are drawn there, one by one.
//! For each quarter it prints a JSON line: the labels of regions, the nodes drawn, their names,
//! those of them on a box, and the nodes that lie under these, whole or with their edge.
//!
//! `groups` prints what the groups of two nodes or more show, those regions that hold nodes and
//! have a main member: at each zoom how many are drawn with their nodes, how many of them have the
//! name of their main node, and on a box; and the same of those that are at least as wide as
//! that name with what it takes around it. For the groups that are narrower where their nodes come,
//! and for all, it prints how many quarters of a zoom later the name comes: for half of them at
//! most, for three quarters and for nine tenths.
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

use std::collections::BTreeMap;

use everygraph_io::FileSource;
use everygraph_map::egmap::{EgmapError, LayoutKind, MapReader, Node, Tile};
use support::Disc;
use support::labels::{pixels, short, width};
use support::tree::drawn_from;

use view::{CLOSER, View, is_named, is_on_box};

type Map = MapReader<FileSource>;

fn labels(map: &Map) {
    let mut all = View::default();
    let each = |t: Tile| {
        all.add(&t);
        Ok::<(), EgmapError>(())
    };
    map.for_each_tile(each).expect("the tiles");
    for q in 0..=4 * (map.max_zoom() + CLOSER) {
        let found = [0.0, 1.0 - f64::EPSILON].map(|after| all.check(q, after, "the map"));
        let [of_regions, names, under] = found[0];
        let nodes = || all.nodes.values().map(|(v, _)| v);
        let drawn = nodes().filter(|v| 4 * v.zmin <= q).count();
        let on_box = nodes().filter(|v| is_on_box(v, q)).count();
        println!(
            "{{\"zoom\": {}, \"labels_of_regions\": {of_regions}, \"drawn\": {drawn}, \"names\": {names}, \"on_a_box\": {on_box}, \"under_them\": {under}}}",
            f64::from(q) / 4.0,
        );
    }
}

/// All values of an array of `u32`.
fn array(map: &Map, name: &str) -> Vec<u32> {
    let array = map.section(name).expect("an array of the map");
    let chunks = (0..array.chunks()).map(|i| map.chunk(array, i).expect("a chunk"));
    let of = |bytes: Vec<u8>| -> Vec<u32> {
        let values = bytes.as_chunks().0.iter();
        values.map(|b| u32::from_le_bytes(*b)).collect()
    };
    chunks.flat_map(of).collect()
}

/// A group that has a main node: that, the radius of the group, and what the name takes across.
struct Group {
    main: Node,
    r: f64,
    wide: f64,
}

impl Group {
    fn is_as_wide_as_the_name(&self, q: u8) -> bool {
        2.0 * pixels(self.r, q) >= self.wide
    }
}

fn groups(map: &Map) {
    let mut all = View::default();
    let each = |t: Tile| {
        all.add(&t);
        Ok::<(), EgmapError>(())
    };
    map.for_each_tile(each).expect("the tiles");
    let (main, position) = (array(map, "regions.main"), array(map, "order.inverse"));
    let nodes = all.nodes.values();
    let mains = nodes.filter(|(v, _)| main[3 * v.region as usize] == position[v.id as usize]);
    let groups = mains.filter_map(|(v, name)| {
        let (g, _) = all.regions.get(&v.region)?;
        (g.nodes > 1).then(|| Group {
            main: *v,
            r: g.r.into(),
            wide: width(&short(name)) + 6.0,
        })
    });
    let groups: Vec<Group> = groups.collect();
    for zoom in 0..=map.max_zoom() + CLOSER {
        let q = 4 * zoom;
        let of = |as_wide: bool| {
            let drawn = groups.iter().filter(|g| g.main.zmin <= zoom);
            let drawn = drawn.filter(|g| !as_wide || g.is_as_wide_as_the_name(q));
            drawn.fold([0; 3], |[drawn, named, on_box], g| {
                let of = |b: bool| u64::from(b);
                let (is_named, is_on_box) = (is_named(&g.main, q), is_on_box(&g.main, q));
                [drawn + 1, named + of(is_named), on_box + of(is_on_box)]
            })
        };
        let ([drawn, named, on_box], [wide, wide_named, _]) = (of(false), of(true));
        if drawn > 0 {
            println!(
                "{{\"zoom\": {zoom}, \"groups\": {drawn}, \"named\": {named}, \"on_a_box\": {on_box}, \"as_wide_as_the_name\": {wide}, \"of_them_named\": {wide_named}}}"
            );
        }
    }
    for (which, all) in [("narrower", false), ("all", true)] {
        let first = |g: &Group| 4 * g.main.zmin;
        let of = groups.iter();
        let of = of.filter(|g| all || !g.is_as_wide_as_the_name(first(g)));
        let mut wait: Vec<u8> = of
            .map(|g| g.main.z_on.unwrap_or(u8::MAX) - first(g))
            .collect();
        wait.sort_unstable();
        let part = |p: usize| wait.get(wait.len() * p / 100);
        println!(
            "{{\"groups\": \"{which}\", \"count\": {}, \"quarters_until_the_name\": {:?}}}",
            wait.len(),
            [50, 75, 90].map(part).map(|q| q.copied().unwrap_or(0)),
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
    drawn_from(&found, (z, x, y), nested)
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
                let found = view.check(q, after, "a view");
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
                    g.z_off.is_some_and(|off| off <= q) || now.starts_with(&lines[..on]),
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
        Some("labels") => labels(&map),
        Some("groups") => groups(&map),
        Some("dive") => dive(
            &map,
            option("--nodes").map_or(100, |n| n.parse().expect("a number")),
        ),
        _ => panic!("labels, groups or dive"),
    }
}
