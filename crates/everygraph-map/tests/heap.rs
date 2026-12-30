// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an open holds beside the file, the whole-file check beside its ledger, and a build
//! beside its own, as the counting allocator sees it: the first two on files made to fill each
//! part of the bounds of § 9 (`src/egmap/bound.rs`) at once.
//!
//! Not run under Miri: the counting allocator's `unsafe` is checked in
//! `everygraph-memtest`.

#![cfg(not(miri))]
#![deny(unsafe_code)]
#![allow(
    dead_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    reason = "the maps of the tests, of which this binary uses a part"
)]

// The no-OOM suite's counting allocator and ledger, shared, as in `everygraph-core`'s
// `tests/heap.rs`: a global allocator needs `unsafe`.
#[path = "../../everygraph-memtest/src/counting.rs"]
mod counting;
// The generators of graphs of the community tests.
#[path = "../../everygraph-community/tests/support/mod.rs"]
mod graphs;
#[path = "../../everygraph-memtest/src/ledger.rs"]
mod ledger;
#[path = "support/mapped.rs"]
mod mapped;
#[path = "support/mod.rs"]
mod support;

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_community::map::MapOptions;
use everygraph_core::{Budget, Memory, MemorySource, Pages};
use everygraph_format::columns::ColumnType;
use everygraph_map::builder::{Layer, LayerFrom, Plan, Request, build};
use everygraph_map::egmap::{
    LayoutKind, MAX_DECODED_BYTES, MapReader, Node, RegionKind, Tile, tile_of_id,
};
use serde_json::{Value, json};

use mapped::{Graph, Mapped, Rows, TEXT, by, least, random};
use support::framing::{holding_its_length, laid_out};
use support::map::{bare, set_discs};
use support::raw::{Array, Entry, Raw, directory, gzip, seal};
use support::tree::ROOT;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// The bound of § 9.
const BOUND: u64 = 32 << 20;

/// A name of `len` characters, another for each `i`.
fn name(i: usize, len: usize) -> String {
    let digit = |k: u32| b"abcdefghijklmnopqrstuvwxyz0123456789_-"[i / 38_usize.pow(k) % 38];
    (0..len as u32)
        .map(|k| if k < 5 { digit(k) as char } else { 'z' })
        .collect()
}

/// A map without nodes whose four second-level tables are full: arrays of the element
/// `code`, each with the longest name there may be, and one of its own.
fn full_tables(code: u8) -> Raw {
    let mut map = bare(&[(0, RegionKind::Root, 0)]);
    map.set("nodes.graph", Vec::<u32>::new());
    let mut raw = Raw::of(&map, 64);
    for family in ["attributes", "layers", "measures", "time"] {
        let table = Some(family.to_owned());
        let there = raw.arrays.iter().filter(|a| a.table == table).count();
        raw.arrays.extend((there..16_384).map(|i| Array {
            name: format!("{family}.{}", name(i, 31 - family.len())),
            code,
            width: 1,
            chunk: 1024,
            bytes: Vec::new(),
            table: table.clone(),
        }));
    }
    raw
}

/// The file of `raw` with a full root directory and metadata of 1 MiB: `edit` puts a `"…"`
/// in it, and as many of `items` as the text has room for take its place.
fn filled(raw: &Raw, edit: impl FnOnce(&mut Value), items: impl Fn(usize) -> String) -> Vec<u8> {
    let mut raw = raw.clone().json(|m| {
        m["source"]["view"] = json!([{"edges": ""}]);
        edit(m);
    });
    let (before, after) = raw.metadata.split_once(r#""…""#).unwrap();
    // As the key of an object it has a value.
    let after = after.strip_prefix(":0").unwrap_or(after);
    let mut text = before.to_owned();
    for i in 0.. {
        let item = items(i);
        if text.len() + 1 + item.len() + after.len() > MAX_DECODED_BYTES {
            break;
        }
        text.extend([if i > 0 { "," } else { "" }, &item]);
    }
    text.push_str(after);
    raw.metadata = text;
    // Each entry takes a byte in each of four columns, after the three of the count.
    let entries: Vec<Entry> = (0..MAX_DECODED_BYTES as u64 / 4 - 1)
        .map(|id| (id, 1, 1, 0))
        .collect();
    // An open reads no tile.
    raw.tiles = vec![(0, Vec::new())];
    laid_out(&raw.build(), &directory(&entries), &[])
}

/// A legend of `kinds` short texts.
fn legend(kinds: usize) -> String {
    let kinds: Vec<String> = (0..kinds).map(|k| name(k, 1 + k / 38)).collect();
    json!(kinds).to_string()
}

type Edit = fn(&mut Value);
type Item = fn(usize) -> String;

/// The metadata full of each kind of element that the reader keeps, and of what it only
/// checks; and why the file is refused in the end, if it is.
const SHAPES: [(&str, Edit, Item, Option<&str>); 13] = [
    // The most for a byte of the text.
    (
        "steps to come",
        |m| m["source"]["view"] = json!(["…"]),
        |_| r#"{"":0}"#.into(),
        None,
    ),
    (
        "filters",
        |m| m["source"]["view"] = json!(["…"]),
        |_| r#"{"edges":""}"#.into(),
        None,
    ),
    (
        "windows",
        |m| m["source"]["view"] = json!(["…"]),
        |_| r#"{"window":{"column":"","unit":null,"from":null,"to":"0"}}"#.into(),
        None,
    ),
    (
        "levels",
        |m| m["levels"] = json!(["…"]),
        |_| r#"{"modularity":null,"baseline":null,"weak":true}"#.into(),
        None,
    ),
    (
        "measures to come",
        |m| m["measures"].as_array_mut().unwrap().push("…".into()),
        |i| format!(r#"{{"name":"{}","kind":"","type":""}}"#, name(i, 4)),
        None,
    ),
    (
        "layers to come",
        |m| m["layers"] = json!({"…": 0}),
        |i| format!(r#""{}":{{"type":""}}"#, name(i, 4)),
        None,
    ),
    // One more kind than a power of two, where a list that doubles has the most room. The
    // tables have no place for the arrays of these layers.
    (
        "legends",
        |m| m["layers"] = json!({"…": 0}),
        |i| {
            format!(
                r#""{}":{{"type":"category","title":"","origin":{{"from":""}},"legend":{}}}"#,
                name(i, 4),
                legend(65)
            )
        },
        Some("is missing"),
    ),
    (
        "keys that are not read",
        |m| m["time"] = json!({"…": 0}),
        |i| format!(r#""{}":0"#, name(i, 4)),
        None,
    ),
    // The message of the refusal holds the key, each character as an escape.
    (
        "a long key twice",
        |m| m["time"] = json!({"…": 0}),
        |_| format!(r#""{}":0"#, "\u{200b}".repeat(174_000)),
        Some("twice"),
    ),
    // Values that are no elements, each of which could have the place of one.
    (
        "measures of 0",
        |m| m["measures"] = json!(["…"]),
        |_| "0".into(),
        Some("too many values"),
    ),
    (
        "steps of 0",
        |m| m["source"]["view"] = json!(["…"]),
        |_| "0".into(),
        Some("too many values"),
    ),
    // On 32 bits the places of these fit, and the first value is refused.
    (
        "a legend of 0",
        |m| m["layers"] = json!({"l1": {"type": "category", "legend": ["…"]}}),
        |_| "0".into(),
        Some("legend is not"),
    ),
    // As many as have places, beside all the layers that the text has room for.
    (
        "layers, and steps of 0",
        |m| {
            m["layers"] = json!({"…": 0});
            m["source"]["view"] = vec![0; 179_000].into();
        },
        |i| format!(r#""{}":{{"type":""}}"#, name(i, 4)),
        Some("source.view is not an object"),
    ),
];

fn an_open_holds_no_more_than_its_bound() {
    for (code, tables) in [(1, full_tables(1)), (200, full_tables(200))] {
        for (what, edit, item, refused) in SHAPES {
            let file = filled(&tables, edit, item);
            let (opened, peak) = counting::peak_of(|| MapReader::open(MemorySource::new(file)));
            let error = opened.err().map(|e| e.to_string());
            match (&error, refused) {
                (None, None) => {}
                (Some(e), Some(words)) if e.contains(words) => {}
                _ => panic!("{what}, element {code}: {error:.200?}"),
            }
            assert!(peak <= BOUND, "{what}, element {code}: {peak} bytes");
        }
    }
}

/// A file whose first tile is `payload`, below a full leaf directory of each level.
fn below_leaves(payload: Vec<u8>) -> Vec<u8> {
    let mut raw = Raw::of(&bare(&[(0, RegionKind::Root, 0)]), 64);
    let first = gzip(&payload).len() as u64;
    // Bytes that do not shrink, as many for each tile after the first as the least tile has.
    let mut state = 1_u64;
    let noise = std::iter::repeat_with(|| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (state >> 56) as u8
    });
    // Four bytes an entry, and a few more for the first.
    let entries = MAX_DECODED_BYTES as u64 / 4 - 16;
    let count = 2 * entries - 1;
    let noise = |len: u64| noise.take(len as usize).collect::<Vec<u8>>();
    raw.tiles = vec![(0, payload), (1, noise(20 * (count - 1)))];
    let tiles = |from: u64| (1..entries).map(move |i| (from + i, 1, 20, u64::MAX));
    let last = directory(
        &[(0, 1, first, 0)]
            .into_iter()
            .chain(tiles(0))
            .collect::<Vec<_>>(),
    );
    let above = holding_its_length(|len| {
        let below = (0, 0, last.len() as u64, len);
        let mut all = vec![below, (entries, 1, 20, first + 20 * (entries - 1))];
        all.extend(tiles(entries).take(entries as usize - 2));
        all
    });
    let root = directory(&[(0, 0, above.len() as u64, 0)]);
    let mut file = laid_out(&raw.build(), &root, &[above, last].concat());
    // The bytes of the tiles, their three counts, and the zoom of the last.
    let bytes = first + 20 * (count - 1);
    for (at, value) in [(64, bytes), (72, count), (80, count), (88, count)] {
        file[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    file[101] = tile_of_id(count - 1).unwrap().0;
    seal(&mut file);
    file
}

/// A tile payload that is all one block of `rows` strings.
fn strings(rows: usize, body: &[u8]) -> Vec<u8> {
    let mut payload = Tile::new(0, 0, 0).encode().unwrap();
    payload.extend(0x8000_0003_u32.to_le_bytes());
    payload.extend((rows as u32).to_le_bytes());
    payload.extend((body.len() as u64).to_le_bytes());
    payload.extend(body);
    payload
}

fn the_whole_file_check_holds_no_more_than_its_bound() {
    // As many strings as a payload has room for: empty ones, which only the check after
    // the decode refuses, and the shortest that are in order.
    let empty = 262_120;
    let short = 149_000;
    let texts: Vec<String> = (0..short).map(|i| format!("{:03x}", i % 4096)).collect();
    let mut ends: Vec<u8> = (1..=short as u32)
        .flat_map(|i| (3 * i).to_le_bytes())
        .collect();
    ends.extend(texts.concat().into_bytes());
    ends.resize(ends.len().next_multiple_of(8), 0);
    for (rows, body) in [(empty, vec![0; 4 * empty]), (short, ends)] {
        let payload = strings(rows, &body);
        assert!(payload.len() <= MAX_DECODED_BYTES);
        let reader = MapReader::open(MemorySource::new(below_leaves(payload))).unwrap();
        let budget = Arc::new(Budget::new(256 << 20));
        let memory = Memory::from(Arc::clone(&budget));
        let (result, peak) = counting::peak_of(|| reader.verify(&memory));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("strings are not in"), "{rows}: {error}");
        let beside = peak - budget.peak();
        assert!(beside <= BOUND, "{rows} strings: {beside} bytes");
    }
    // A full tile of each zoom, below that of the zoom above: the check keeps the entities of
    // all of them. Where the discs are nested it compares them in each tile, and no two of a
    // tile overlap: so many are refused in the first.
    let (zooms, own) = (17, 29_000);
    let nodes = u64::from(zooms * own);
    let rows = [
        (0, RegionKind::Root, nodes),
        (0, RegionKind::Community, nodes),
    ];
    let mut map = bare(&rows);
    set_discs(&mut map, &[ROOT, (0.5, 0.5, 0.49)]);
    map.tiles = (0..zooms).map(|z| middle(z, own)).collect();
    for (layout, held, refused) in [
        (LayoutKind::Coordinates, 8 << 20, "undrawn_nodes is not"),
        (
            LayoutKind::NestedDiscs,
            1 << 20,
            "has two discs that overlap",
        ),
    ] {
        map.metadata.source.layout = layout;
        let raw = Raw::of(&map, 1 << 10);
        let reader = MapReader::open(MemorySource::new(raw.build())).unwrap();
        let budget = Arc::new(Budget::new(256 << 20));
        let memory = Memory::from(Arc::clone(&budget));
        let (result, peak) = counting::peak_of(|| reader.verify(&memory));
        let error = result.unwrap_err().to_string();
        assert!(error.contains(refused), "{error}");
        let beside = peak - budget.peak();
        assert!(
            (held..=BOUND).contains(&beside),
            "{refused}: {beside} bytes"
        );
    }
}

/// The tile of zoom `z` below and right of the middle of the map, with the `z`th `own` nodes,
/// which are drawn from there on, and are not in that of the next zoom.
fn middle(z: u32, own: u32) -> Tile {
    let side = 1.0 / (1_u32 << z) as f32;
    let at = if z == 0 { 0.3 } else { 0.5 + 0.6 * side };
    let mut t = Tile::new(z as u8, (1 << z) / 2, (1 << z) / 2);
    t.strings = vec!["node".into()];
    t.nodes = (z * own..(z + 1) * own)
        .map(|id| Node {
            id,
            region: 1,
            x: at,
            y: at,
            r: side / 128.0,
            name: 0,
            degree: 0,
            colour: 0,
            zmin: t.z,
            z_on: None,
            z_below: None,
        })
        .collect();
    t
}

/// What a build may hold beside its ledger: small vectors of its control flow. An array of one
/// byte a node, or a buffer of a thread, is more.
const UNRESERVED: u64 = 16 << 10;
/// What a plan may hold, most of it for the text of the metadata. The lengths of the names of one
/// range of nodes on the heap, of each of the three ranges here, are more.
const PLAN: u64 = 28 << 10;

/// Without layers, with one of each kind and names of the regions, with as many as the metadata has
/// room for, of the kinds that take the most for a byte of their text, and with long names of nodes,
/// whose merge holds the most of the build. The map and the scratch space are vectors with their
/// room made before. A plan, which has no ledger, holds as little for any number of names.
fn a_build_holds_no_more_than_its_ledger() {
    let most = 2_000;
    let long = |v: u32, out: &mut String| {
        // The last name of a page and the first one of the next begin alike up to the last letter.
        let place = v * 7_919 % 30_000;
        let begins = place - u32::from(place > 0 && place.is_multiple_of(15));
        let _ = write!(out, "{begins:05}{:z<1018}{}", "", place - begins);
        Ok(())
    };
    // The nodes of a leaf, when the graph is given its leaves.
    for (n, directed, which, layers, leaf) in [
        (20_000, false, &[1][..], &[][..], None),
        (20_000, true, &[4, 1, 2], &["count", "word"], None),
        // In each leaf a sum of floats that are far apart.
        (40_000, false, &[1], &["far"], Some(2)),
        // More values than wait at once, in few leaves.
        (300_000, false, &[1], &["wide"], Some(200)),
        // More leaves than wait at once, and more statistics of regions.
        (150_000, false, &[1], &["wide"], Some(1)),
        (300, false, &[1], &vec!["letter"; most], None),
        (30_000, false, &[1], &[], None),
    ] {
        let rows = random(n, if layers == ["wide"] { n } else { 10 * n }, 11);
        let of_leaves = leaf.map(|leaf| (0..n).map(|v| v / leaf).collect());
        let options = MapOptions::default();
        let options = MapOptions {
            leaf: options.leaf.max(leaf.unwrap_or(0)),
            ..options
        };
        let m = Mapped::new(Graph::new(n, directed, &rows), of_leaves, &options);
        let text = |of: &dyn Fn(u32) -> String| Rows::Text((0..n).map(|v| Some(of(v))).collect());
        let m = m.with(|w| {
            let count = (0..n).map(|v| (v % 9 > 0).then(|| i64::from(v)));
            Rows::I64(count.collect()).of_nodes(w, "count", ColumnType::Int64);
            let far = (0..n).map(|v| Some([f64::MIN_POSITIVE, 1e150][v as usize % 2]));
            Rows::F64(far.collect()).of_nodes(w, "far", ColumnType::Float64);
            let wide = (0..n).map(|v| {
                let mut value = [0; 32];
                value[..4].copy_from_slice(&v.to_le_bytes());
                Some(value)
            });
            let ty = ColumnType::Decimal256 {
                precision: 10,
                scale: 0,
            };
            Rows::I256(wide.collect()).of_nodes(w, "wide", ty);
            text(&|v| format!("a word {}", v % 40)).of_nodes(w, "word", TEXT);
            text(&|v| char::from_u32(0x23 + v % 256).unwrap().to_string())
                .of_nodes(w, "letter", TEXT);
        });
        let label = by("word", 1);
        let m = m.summed_up("word", 1);
        let label = layers.contains(&"word").then_some(&label);
        let layers: Vec<_> = (layers.iter())
            .map(|name| Layer {
                title: "",
                unit: None,
                from: LayerFrom::Column(name),
            })
            .collect();
        m.asked(which, |request| {
            let request = &Request {
                layers: &layers,
                label,
                names: if n == 30_000 { &long } else { request.names },
                ..*request
            };
            let mut sink = MemorySource::new(Vec::new());
            let memory = Memory::unlimited();
            let plan = Plan::new(request, &memory, 1).unwrap();
            let none = None::<&mut MemorySource<_>>;
            let left = build(request, &memory, &plan, &mut sink, none).unwrap();
            // What is left out is for the caller, who asked for it.
            let request = &Request {
                layers: &layers[..layers.len() - left.len()],
                ..*request
            };
            // What a plan knows of the layers, and a reference to each for the build, is in a stage.
            let held = |layers| {
                let request = &Request { layers, ..*request };
                let before = counting::live();
                let plan = Plan::new(request, &memory, 1).unwrap();
                [
                    (counting::live() - before) as u64,
                    plan.stages[3].state - (size_of::<&()>() * layers.len()) as u64,
                ]
            };
            let ([heap, said], [none, bare]) = (held(request.layers), held(&[]));
            assert_eq!(heap - none, said - bare);
            let bytes = sink.into_inner().len();
            for (threads, tight) in [(1, true), (4, true), (4, false)] {
                let budget = tight.then(|| least(request, threads));
                let ledger = Arc::new(ledger::Ledger::new(budget, Pages::HEAP, None));
                let memory = Memory::from(Arc::clone(&ledger));
                let plan = Plan::new(request, &memory, threads).unwrap();
                let room = |bytes: u64| MemorySource::new(Vec::with_capacity(bytes as usize));
                let (mut sink, mut scratch) = (room(bytes as u64), room(plan.scratch));
                counting::scope_of_pool(NonZeroUsize::new(threads).unwrap(), || {
                    let request = &Request {
                        layers: &[],
                        label: None,
                        ..*request
                    };
                    let (plan, peak) = counting::peak_of(|| Plan::new(request, &memory, threads));
                    assert!(plan.is_ok());
                    assert!(
                        peak <= PLAN,
                        "{threads} threads: {peak} bytes for a plan of {n}"
                    );
                });
                counting::scope_of_pool(NonZeroUsize::new(threads).unwrap(), || {
                    counting::start();
                    build(request, &memory, &plan, &mut sink, Some(&mut scratch)).unwrap();
                    for (phase, bytes) in counting::untracked_by_phase() {
                        assert!(
                            bytes <= UNRESERVED,
                            "{} layers, directed {directed}, {threads} threads, tight {tight}: \
                             {bytes} bytes beyond the ledger in {phase:?}",
                            request.layers.len()
                        );
                    }
                });
                assert!(ledger.budget().peak() <= plan.peak());
            }
        });
    }
}

/// One test: the counter sees every thread.
#[test]
fn a_map_and_a_build_hold_no_more_than_their_bounds() {
    an_open_holds_no_more_than_its_bound();
    the_whole_file_check_holds_no_more_than_its_bound();
    a_build_holds_no_more_than_its_ledger();
}
