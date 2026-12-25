// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The maps that every reader opens, and those that every reader refuses: for the tests,
//! and for `tools/check_egmap_readers.py` through the example `egmap_sample`.

use everygraph_map::egmap::{LayerType, Node, Origin, Region, RegionKind, Tile};
use serde_json::{Value, json};

use super::framing;
use super::map::{
    Map, Shape, add_category, add_layers, add_numbers, bare, chain, choose, empty_tiles, pyramid,
    pyramid_of, set_names, summary,
};
use super::raw::Raw;

const SHAPE: Shape = Shape {
    seed: 1,
    zmax: 5,
    directed: false,
    groups: false,
    nested: true,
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
    let mut map = pyramid_of(SHAPE);
    let names: Vec<String> = (0..map.info.regions)
        .map(|i| format!("région {i}"))
        .collect();
    set_names(&mut map, &names);
    add_layers(&mut map);
    map
}

/// A view of a directed graph, a chosen set of nodes among its steps.
pub fn directed() -> Map {
    let mut map = pyramid_of(Shape {
        seed: 7,
        directed: true,
        ..SHAPE
    });
    choose(&mut map);
    map
}

/// A grouping by a column with nulls, and a layer from outside the graph.
pub fn grouped() -> Map {
    let mut map = pyramid_of(Shape {
        seed: 4,
        zmax: 4,
        groups: true,
        ..SHAPE
    });
    add_category(&mut map, "l1", outside(), |p| {
        [None, Some("low"), Some("high")][p as usize % 3]
    });
    map
}

/// A map of nodes at coordinates of their own.
pub fn placed() -> Map {
    pyramid_of(Shape {
        seed: 6,
        zmax: 4,
        nested: false,
        ..SHAPE
    })
}

/// A small map with one layer of numbers and one of categories: what the edits of the
/// tests start from.
pub fn small() -> Map {
    let mut map = pyramid(3, 3);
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

/// The maps that a reader of 1.0 opens.
pub fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    let mut full = Raw::of(&full(), 7)
        .json(|m| m["time"] = json!({"unit": "days", "buckets": [1, 2]}))
        .with("attributes.age", 1, Some("attributes"))
        .with("time.events", 1, Some("time"))
        .with("search.tokens", 1, None);
    // Block 5: the values of a layer, one byte for each node of the tile.
    for (_, payload) in &mut full.tiles {
        payload.extend(5_u32.to_le_bytes());
        payload.extend(1_u32.to_le_bytes());
        payload.extend(8_u64.to_le_bytes());
        payload.extend([3, 0, 0, 0, 0, 0, 0, 0]);
    }
    let mut two_levels = Raw::of(&pyramid(1, 5), 64);
    two_levels.leaves = (16, 5);
    vec![
        ("full", full.build()),
        ("directed", directed().write(7)),
        ("grouped", grouped().write(5)),
        ("placed", placed().write(9)),
        ("summary", summary(self::full(), 5).write(7)),
        ("summary-of-a-view", summary(directed(), 3).write(7)),
        ("later", later().build()),
        ("many", many().write(4)),
        ("leaves", empty_tiles(70_000).write(1024)),
        ("two-levels", two_levels.build()),
        ("deep", chain(255).write(100)),
        ("empty", bare(&[(0, RegionKind::Root, 0)]).write(1)),
    ]
}

/// A map with a name of each open list that 1.0 does not know (§ 2.2), the main measure
/// and the layout among them, and an array of an element code that it does not know.
pub fn later() -> Raw {
    let mut map = pyramid_of(Shape {
        seed: 5,
        zmax: 4,
        ..SHAPE
    });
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
    let raw = Raw::of(&map, 7).json(|m| {
        let s = &mut m["source"];
        s["layout"] = json!({"kind": "hyperbolic", "curvature": -1});
        s["hierarchy"] = json!({"from": "federation", "digest": 7});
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
        .with("glyphs", 1, None)
        .with("icons.shape", 1, Some("icons"))
}

/// Takes the covering region and its label out of a tile.
pub fn uncover(t: &mut Tile) {
    let entities = (t.regions.len() + t.nodes.len()) as u32;
    t.labels.retain(|a| a.entity < entities);
    t.cover = 0;
}

/// The maps that every reader refuses, each with a part of the Rust reader's message:
/// a rule that the open checks unless the name starts with `whole-`, which only the
/// whole-file check sees.
pub fn refused() -> Vec<(String, &'static str, Vec<u8>)> {
    let mut out: Vec<(String, &'static str, Vec<u8>)> = Vec::new();
    let small = Raw::of(&small(), 5);
    let directed = Raw::of(&directed(), 64);
    let grouped = Raw::of(&grouped(), 64);
    let full_summary = Raw::of(&summary(full(), 5), 64);
    let mut json =
        |from: &Raw, name: &str, what: &'static str, path: &str, value: Option<Value>| {
            let raw = from.clone().json(|m| put(m, path, value));
            out.push((name.into(), what, raw.build()));
        };
    for key in [
        "format",
        "version",
        "name",
        "description",
        "attribution",
        "zoom",
        "source",
        "measures",
        "levels",
        "source/graph",
        "source/nodes",
        "source/edges",
        "source/directed",
        "source/view",
        "source/hierarchy",
        "source/layout",
        "source/engine",
        "source/seed",
        "measures/0/scale",
        "levels/0/weak",
        "layers/l1/title",
    ] {
        let name = format!("no-{}", key.replace('/', "-"));
        json(&small, &name, "has no", key, None);
    }
    let window = |unit: Value, from: Value, to: Value| json!([{"window": {"column": "at", "unit": unit, "from": from, "to": to}}]);
    let nodes = small.info.nodes;
    for (name, what, path, value) in [
        ("format-other", "everygraph-egmap", "format", json!("egmap")),
        ("version-2", "version", "version", json!("2.0")),
        ("version-1x", "version", "version", json!("1.x")),
        ("zoom-text", "a number", "zoom/node_px", json!("1")),
        ("graph-short", "hexadecimal", "source/graph", json!("ab")),
        (
            "graph-capital",
            "hexadecimal",
            "source/graph",
            json!("A7".repeat(32)),
        ),
        (
            "nodes-float",
            "a count",
            "source/nodes",
            json!(nodes as f64),
        ),
        ("nodes-fewer", "fewer", "source/nodes", json!(1)),
        ("nodes-more", "fewer", "source/nodes", json!(nodes + 1)),
        ("edges-fewer", "fewer", "source/edges", json!(0)),
        (
            "directed-text",
            "true or false",
            "source/directed",
            json!("no"),
        ),
        ("seed-number", "a string", "source/seed", json!(1)),
        ("seed-zeros", "a decimal", "source/seed", json!("007")),
        ("seed-plus", "a decimal", "source/seed", json!("+7")),
        ("seed-minus-zero", "a decimal", "source/seed", json!("-0")),
        (
            "seed-large",
            "a decimal",
            "source/seed",
            json!("18446744073709551616"),
        ),
        ("view-empty", "one step", "source/view", json!([])),
        (
            "view-two-keys",
            "one key",
            "source/view",
            json!([{"edges": "a", "nodes": "b"}]),
        ),
        (
            "window-open",
            "an end",
            "source/view",
            window(json!("s"), Value::Null, Value::Null),
        ),
        (
            "window-backwards",
            "an end",
            "source/view",
            window(Value::Null, json!("3"), json!("2")),
        ),
        (
            "window-number",
            "a string",
            "source/view",
            window(Value::Null, json!(3), Value::Null),
        ),
        (
            "window-unit-number",
            "a string",
            "source/view",
            window(json!(1), json!("3"), Value::Null),
        ),
        (
            "node-set-no-digest",
            "has no",
            "source/view",
            json!([{"node_set": {"nodes": 3}}]),
        ),
        (
            "origin-no-digest",
            "has no",
            "source/hierarchy",
            json!({"from": "column", "name": "city"}),
        ),
        (
            "origin-short-key",
            "hexadecimal",
            "source/hierarchy/key",
            json!("00"),
        ),
        (
            "layout-text",
            "an object",
            "source/layout",
            json!("nested-discs"),
        ),
        (
            "measure-name",
            "does not name",
            "measures/0/name",
            json!("M1"),
        ),
        (
            "measure-long-name",
            "does not name",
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
            json!({"name": "m9", "kind": "events", "type": "uint64"}),
        ),
        (
            "measure-type",
            "a type of its kind",
            "measures/1/type",
            json!("float64"),
        ),
        (
            "measure-kind-number",
            "a string",
            "measures/0/kind",
            json!(3),
        ),
        (
            "measure-scale-77",
            "from -76",
            "measures/0/scale",
            json!(77),
        ),
        (
            "measure-scale-float",
            "from -76",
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
        // A wide decimal's arrays do not hold a narrow one's amounts.
        (
            "measure-narrower",
            "wrong type",
            "measures/0/type",
            json!("decimal128"),
        ),
        ("layers-array", "an object", "layers", json!([])),
        (
            "layer-name",
            "does not name",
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
            "256",
            "layers/l2/legend",
            json!(["a", "a"]),
        ),
        (
            "category-long",
            "256",
            "layers/l2/legend",
            json!(["a", "b".repeat(1025)]),
        ),
        (
            "category-257",
            "256",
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
        json(&small, name, what, path, Some(value));
    }
    json(&small, "no-pairs", "pairs", "measures/1", None);
    let digest = || json!("5c".repeat(32));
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
            json!([{"node_set": {"nodes": 3, "digest": digest()}}]),
        ),
        ("summary-measure", "measures/0/digest", digest()),
        ("summary-layer", "layers/l3/origin/digest", digest()),
        ("summary-deep", "source/layout/of", json!([{"digest": 1}])),
    ] {
        let what = "a summary map holds an identity";
        json(&full_summary, name, what, path, Some(value));
    }
    json(
        &directed,
        "view-null-with-graph-ids",
        "fewer",
        "source/view",
        Some(Value::Null),
    );
    json(
        &directed,
        "direction",
        "is missing",
        "source/directed",
        Some(json!(false)),
    );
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
    text("nodes-minus-zero", "a count", &|m| {
        let at = m.find("\"edges\":").unwrap() + 8;
        let end = at + m[at..].find([',', '}']).unwrap();
        format!("{}-0{}", &m[..at], &m[end..])
    });
    text("not-json", "not the JSON", &|_| "not json at all".into());
    text("json-array", "an object", &|_| "[]".into());
    text("after-the-end", "not the JSON", &|m| format!("{m} 1"));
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
        with_data(&small, "measures.more", 9, 64, &[0; 64]),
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
        chunk: 1,
        bytes: vec![b'a'; 128],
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
        "regions.first",
        "order.map",
        "measures.m1.internal",
        "measures.m2.external",
        "measures.m3.matrix",
        "adjacency.offsets",
        "matrix.pairs",
        "layers.l1.node",
        "layers.l1.region.count",
        "layers.l1.region.m2",
        "layers.l1.hist",
        "layers.l2.hist",
    ] {
        let what = match name {
            "adjacency.offsets" => "only one of",
            "matrix.pairs" => "is not of this map",
            _ => "is missing",
        };
        raw(&format!("no-array-{name}"), what, without(&small, name));
    }
    raw(
        "no-graph-ids",
        "is missing",
        without(&directed, "nodes.graph"),
    );
    raw(
        "half-the-names",
        "only one of",
        without(&grouped, "regions.name.bytes"),
    );
    raw(
        "graph-ids-of-a-whole-graph",
        "is not of this map",
        with_data(&small, "nodes.graph", 3, 4, &[0; 4]),
    );
    raw(
        "links-of-pairs",
        "is not of this map",
        with_data(&small, "measures.m2.links", 4, 8, &[0; 8]),
    );
    raw(
        "summary-with-nodes",
        "a summary map holds the array",
        with_data(&full_summary, "layers.l99.node", 1, 1, &[0; 1]),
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
    whole(&mut out, &small, &directed, &grouped);
    out.extend(framing::refused());
    out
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
fn whole(
    out: &mut Vec<(String, &'static str, Vec<u8>)>,
    small: &Raw,
    directed: &Raw,
    grouped: &Raw,
) {
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((format!("whole-{name}"), what, raw.build()));
    };
    // The same tiles and arrays under the rules of nested discs.
    raw(
        "coordinates-as-nested-discs",
        "zmin or disc",
        Raw::of(&placed(), 64).json(|m| m["source"]["layout"]["kind"] = "nested-discs".into()),
    );
    raw(
        "coordinates-with-a-cover",
        "names a covering region",
        Raw::of(&pyramid(1, 5), 64).json(|m| m["source"]["layout"]["kind"] = "coordinates".into()),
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
        }),
    );
    both.u8s("regions.kind")[1..].fill(RegionKind::Group.code());
    raw(
        "groups-without-names",
        "no names of regions",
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
        "not the root",
        poke(small, "regions.merged", 0, &1_u32.to_le_bytes()),
    );
    raw("aggregate-merged-0", "§ 5.3", {
        let at = (0..)
            .find(|&i| at::<4>(small, "regions.merged", i) != [0; 4])
            .unwrap();
        poke(small, "regions.merged", at, &[0; 4])
    });
    raw(
        "partner-of-itself",
        "not its sibling",
        poke(small, "regions.partner", 2, &2_u32.to_le_bytes()),
    );
    raw(
        "partner-of-the-root",
        "not its sibling",
        poke(small, "regions.partner", 0, &1_u32.to_le_bytes()),
    );
    // The map order.
    raw(
        "order-swap",
        "disagree at position",
        swap(small, "order.map", 0, 1),
    );
    raw(
        "inverse-swap",
        "disagree at position",
        swap(small, "order.inverse", 0, 1),
    );
    let of = |name: &str, i| u32::from_le_bytes(at(small, name, i));
    let (a, b) = (of("order.map", 0), of("order.map", 9));
    raw(
        "order-swap-of-two-regions",
        "map position",
        swap(
            &swap(small, "order.map", 0, 9),
            "order.inverse",
            a as usize,
            b as usize,
        ),
    );
    // Two nodes of one region: position 0 starts it, and is followed by the next.
    let (a, b) = (of("order.map", 0), of("order.map", 1));
    raw(
        "order-swap-in-a-region",
        "nodes of one region do not increase",
        swap(
            &swap(small, "order.map", 0, 1),
            "order.inverse",
            a as usize,
            b as usize,
        ),
    );
    raw(
        "first-moved",
        "not where its nodes start",
        poke(small, "regions.first", 2, &0_u64.to_le_bytes()),
    );
    // The arrays of nodes and links.
    raw(
        "graph-ids-equal",
        "does not increase",
        poke(directed, "nodes.graph", 1, &2_u32.to_le_bytes()),
    );
    raw("graph-ids-past-the-graph", "does not increase", {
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
            "measures.m4.links",
            0,
            &10_i128.pow(38).to_le_bytes(),
        ),
    );
    raw(
        "float-minus-zero",
        "−0.0",
        poke(small, "measures.m5.links", 0, &(-0.0_f64).to_le_bytes()),
    );
    raw("fewer-events-than-pairs", "fewer events", {
        let i = small.info.regions as usize - 1;
        let pairs = at::<8>(small, "measures.m2.internal", i);
        let few = u64::from_le_bytes(pairs).saturating_sub(1);
        poke(small, "measures.m3.internal", i, &few.to_le_bytes())
    });
    raw("position-outside", "outside the unit square", {
        poke(small, "positions", 0, &1.5_f32.to_le_bytes())
    });
    raw("float-out-of-the-root", "leaves or enters the root", {
        poke(small, "measures.m5.external", 0, &1.0_f64.to_le_bytes())
    });
    raw("siblings-without-a-pair", "has no pair", {
        poke(small, "measures.m2.matrix", 0, &[0; 8])
    });
    let mut fewer = small.clone();
    fewer.info.edges -= 1;
    raw("pairs-above-the-edges", "every pair of the map", fewer);
    // Each rule of the region table broken in a tree that keeps the others.
    type Rows = &'static [(u32, RegionKind, u64)];
    use RegionKind::{Community, Other, Root, Subcommunity, Super};
    let trees: [(&str, &str, Rows); 11] = [
        ("root-under-1", "not the root", &[(1, Root, 9)]),
        ("root-of-another-kind", "not the root", &[(0, Super, 9)]),
        (
            "parent-after-its-child",
            "breadth first",
            &[(0, Root, 9), (2, Community, 5), (0, Community, 4)],
        ),
        (
            "parent-of-itself",
            "breadth first",
            &[(0, Root, 9), (1, Community, 5)],
        ),
        (
            "root-under-the-root",
            "breadth first",
            &[(0, Root, 9), (0, Root, 5)],
        ),
        (
            "parents-backwards",
            "breadth first",
            &[
                (0, Root, 9),
                (0, Community, 5),
                (1, Subcommunity, 3),
                (0, Community, 2),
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
            "breaks a rule",
            &[(0, Root, 9), (0, Community, 5), (1, Super, 5)],
        ),
        (
            "other-in-a-full-map",
            "breaks a rule",
            &[(0, Root, 9), (0, Other, 5)],
        ),
        (
            "region-of-no-node",
            "breaks a rule",
            &[(0, Root, 9), (0, Community, 0)],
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
    raw("community-merged", "§ 5.3", {
        let at = (1..)
            .find(|&i| at::<4>(small, "regions.merged", i) == [0; 4])
            .unwrap();
        poke(small, "regions.merged", at, &1_u32.to_le_bytes())
    });
    // Two linked nodes, and lists that are not theirs.
    for (name, what, offsets) in [
        ("lists-not-from-0", "does not start at 0", vec![1_u64, 1, 2]),
        ("lists-backwards", "decreases", vec![0, 1, 0]),
        ("lists-past-the-values", "overruns", vec![0, 1, 9]),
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
    raw("sibling-with-itself", "matrix: row", {
        poke(small, "matrix.pairs", 0, &(1_u32 << 16 | 1).to_le_bytes())
    });
    let mut map = self::small();
    let offsets = map.u64s("matrix.offsets").clone();
    let row = offsets.windows(2).find(|w| w[1] - w[0] > 1).unwrap()[0] as usize;
    let pairs = map.u32s("matrix.pairs");
    pairs[row + 1] = pairs[row];
    raw("siblings-twice", "matrix: row", Raw::of(&map, 64));
    // A tile of one region, under a parent that does not cover it.
    let mut map = self::small();
    let parents = map.u32s("regions.parent").clone();
    let under = |g: &Region| parents[g.id as usize];
    let t = map
        .tiles
        .iter_mut()
        .find(|t| t.regions.iter().any(|g| ![0, t.cover].contains(&under(g))))
        .unwrap();
    let g = *t
        .regions
        .iter()
        .find(|g| ![0, t.cover].contains(&under(g)))
        .unwrap();
    let mut alone = Tile::new(t.z, t.x, t.y);
    alone.regions.push(g);
    alone.cover = under(&g);
    *t = alone;
    raw(
        "cover-of-another-tile",
        "covering region",
        Raw::of(&map, 64),
    );
    let mut map = self::small();
    map.tiles[0].regions[0].nodes += 1;
    raw("region-of-two-counts", "another count", Raw::of(&map, 64));
    // One node in the first of the tiles that draw it.
    let mut node = |name: &str, what, edit: fn(&mut Node)| {
        let mut map = self::small();
        let t = map.tiles.iter_mut().find(|t| !t.nodes.is_empty()).unwrap();
        edit(&mut t.nodes[0]);
        raw(name, what, Raw::of(&map, 64));
    };
    node("node-of-another-colour", "with its region", |v| {
        v.colour = if v.colour == 1 { 2 } else { 1 };
    });
    node("node-of-two-degrees", "different records", |v| {
        v.degree += 1;
    });
    // A node that shows before its region does.
    let mut map = self::small();
    let late = |id: u32, tiles: &[Tile]| {
        let mut regions = tiles.iter().flat_map(|t| &t.regions);
        regions.any(|g| g.id == id && g.zmin > 0)
    };
    let tiles = map.tiles.clone();
    let mut nodes = map.tiles.iter_mut().flat_map(|t| &mut t.nodes);
    nodes.find(|v| late(v.region, &tiles)).unwrap().zmin = 0;
    raw(
        "node-before-its-region",
        "with its region",
        Raw::of(&map, 64),
    );
    let mut map = bare(&[
        (0, RegionKind::Root, 9),
        (0, RegionKind::Community, 9),
        (1, RegionKind::Subcommunity, 9),
    ]);
    let mut both = Tile::new(2, 2, 0);
    both.regions = vec![disc(1, 0.1, 2), disc(2, 0.05, 1)];
    both.regions[1].kind = RegionKind::Subcommunity;
    map.tiles = vec![both];
    raw(
        "region-before-its-parent",
        "with its parent",
        Raw::of(&map, 64),
    );
    raw(
        "cover-before-it-shows",
        "its covering region",
        covered_from(2),
    );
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
        let first = u64::from_le_bytes(at(small, "layers.l2.hist", 0)) + 1;
        poke(small, "layers.l2.hist", 0, &first.to_le_bytes())
    });
    raw("layer-bins-equal", "do not increase", {
        poke(small, "layers.l1.bins", 1, &(-9_i32).to_le_bytes())
    });
    raw("layer-bins-above-the-least", "do not increase", {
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

/// A map of two nodes with these links.
fn two_nodes(offsets: Vec<u64>, targets: Vec<u32>) -> Raw {
    let mut map = bare(&[(0, RegionKind::Root, 2), (0, RegionKind::Community, 2)]);
    map.set("adjacency.offsets", offsets);
    map.set("adjacency.targets", targets);
    Raw::of(&map, 64)
}

/// A community of 9 nodes in tile 2/2/0.
fn disc(id: u32, r: f32, zmin: u8) -> Region {
    Region {
        id,
        x: 0.6,
        y: 0.1,
        r,
        nodes: 9,
        kind: RegionKind::Community,
        colour: 1,
        zmin,
    }
}

/// A map of one region, which covers a tile of zoom 1 and is drawn from `zmin` on, 1 or 2,
/// in a tile beside it.
pub fn covered_from(zmin: u8) -> Raw {
    let mut map = bare(&[(0, RegionKind::Root, 9), (0, RegionKind::Community, 9)]);
    let mut covered = Tile::new(1, 0, 0);
    covered.cover = 1;
    let mut beside = Tile::new(zmin, u32::from(zmin), 0);
    beside.regions.push(Region {
        x: 0.25,
        y: 0.25,
        ..disc(1, 0.45, zmin)
    });
    map.tiles = vec![covered, beside];
    Raw::of(&map, 64)
}

/// A link that the directed graph has one way only.
fn one_way(raw: &Raw) -> usize {
    (0..)
        .find(|&i| at::<1>(raw, "adjacency.dir", i) != [3])
        .unwrap()
}

/// The bytes of value `i` of the array `name`.
pub fn at<const N: usize>(raw: &Raw, name: &str, i: usize) -> [u8; N] {
    let a = raw.arrays.iter().find(|a| a.name == name).unwrap();
    a.bytes[i * N..(i + 1) * N].try_into().unwrap()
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
