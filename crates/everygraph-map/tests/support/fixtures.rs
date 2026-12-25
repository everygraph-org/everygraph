// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The maps that every reader opens, and those that every reader refuses: for the tests,
//! and for `tools/check_egmap_readers.py` through the example `egmap_sample`.

use std::iter::repeat_n;

use everygraph_map::egmap::{
    LayerType, Measure, MeasureKind, Node, Origin, Region, RegionKind, Tile,
};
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

/// A grouping by a column with nulls, and layers from outside the graph; some groups hold
/// nodes outside their children.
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
    let far = |p| (p % 4 != 2).then_some((p as i64 * 7919) % 1000 - 500);
    add_numbers(&mut map, "l2", LayerType::Int64, outside(), far, &[-500, 0]);
    add_numbers(&mut map, "l3", LayerType::Float32, outside(), far, &[]);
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

/// A root over three communities, a pair between each two of them, and three nodes of its
/// own, one of which a pair joins to the first community: the matrix has less than what
/// crosses the edge of that one. Each has two siblings of as many pairs.
pub fn equals() -> Map {
    let mut map = bare(&[
        (0, RegionKind::Root, 12),
        (0, RegionKind::Community, 3),
        (0, RegionKind::Community, 3),
        (0, RegionKind::Community, 3),
    ]);
    map.info.edges = 4;
    map.metadata.source.edges = 4;
    map.set("measures.m1.internal", vec![4_u64, 0, 0, 0]);
    map.set("measures.m1.external", vec![0_u64, 3, 2, 2]);
    map.set("matrix.offsets", vec![0_u64, 3, 3, 3, 3]);
    let pairs = [(1_u32, 2), (1, 3), (2, 3)].map(|(i, j)| i << 16 | j);
    map.set("matrix.pairs", pairs.to_vec());
    map.set("measures.m1.matrix", vec![1_u64; 3]);
    map.set("regions.partner", vec![0_u32, 2, 1, 1]);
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
        .json(|m| {
            m["time"] = json!({"unit": "days", "buckets": [1, 2]});
            m["layers"]["l7"]["approximate"] = true.into();
            m["layers"]["l12"]["approximate"] = false.into();
        })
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
    // The amounts of the links are optional, for each measure.
    let mut no_amounts = directed();
    for way in ["out", "in"] {
        let name = format!("measures.m1.links.{way}");
        no_amounts.arrays.remove(&name).unwrap();
    }
    let mut two_levels = Raw::of(&pyramid(1, 5), 64);
    two_levels.leaves = (16, 5);
    vec![
        ("full", full.build()),
        ("directed", directed().write(7)),
        ("directed-no-amounts", no_amounts.write(7)),
        ("grouped", grouped().write(5)),
        ("placed", placed().write(9)),
        ("summary", summary(self::full(), 5).write(7)),
        ("summary-of-a-view", summary(directed(), 3).write(7)),
        ("later", later().build()),
        ("many", many().write(4)),
        ("siblings", siblings().write(1)),
        ("equals", equals().write(8)),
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
        // Arrays that the metadata does not describe.
        .with("measures.m9.internal", 1, Some("measures"))
        .with("layers.l99.hist", 203, Some("layers"))
        .with("layers.l99.node", 1, Some("layers"))
        .with("glyphs", 1, None)
        .with("icons.shape", 1, Some("icons"))
}

/// Takes the covering region and its label out of a tile.
pub fn uncover(t: &mut Tile) {
    let entities = (t.regions.len() + t.nodes.len()) as u32;
    t.labels.retain(|a| a.entity < entities);
    t.cover = 0;
}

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
    disagreeing(&mut out, &small, &directed, &summary);
    outside_the_children(&mut out, &grouped);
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
        out.push(edited(small, &name, "has no", key, None));
    }
    let window = |unit: Value, from: Value, to: Value| json!([{"window": {"column": "at", "unit": unit, "from": from, "to": to}}]);
    let nodes = small.info.nodes;
    for (name, what, path, value) in [
        ("format-other", "format is not", "format", json!("egmap")),
        ("version-2", "version is not", "version", json!("2.0")),
        ("version-1x", "version is not", "version", json!("1.x")),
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
            "layout-text",
            "layout is not",
            "source/layout",
            json!("nested-discs"),
        ),
    ] {
        out.push(edited(small, name, what, path, Some(value)));
    }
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
            json!({"name": "m9", "kind": "events", "type": "uint64"}),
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
    let more = json!({"name": "more", "kind": "pairs", "type": "uint64"});
    let mut two = small
        .clone()
        .json(|m| m["measures"].as_array_mut().unwrap().push(more));
    for array in ["internal", "external", "matrix"] {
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
            "matrix.pairs" => "is not of this map",
            _ => "is missing",
        };
        raw(&format!("no-array-{name}"), what, without(small, name));
    }
    raw(
        "no-graph-ids",
        "is missing",
        without(directed, "nodes.graph"),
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
        "with its parent",
        Raw::of(&placed(), 64).json(|m| m["source"]["layout"]["kind"] = "nested-discs".into()),
    );
    raw(
        "coordinates-with-a-cover",
        "the layout is not of nested discs",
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
        "not at a map position of its region",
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
    // One pair, without an event.
    let mut one = bare(&[(0, RegionKind::Root, 9), (0, RegionKind::Community, 9)]);
    one.info.edges = 1;
    one.metadata.source.edges = 1;
    one.metadata.measures.push(Measure {
        name: "m2".into(),
        kind: MeasureKind::Events,
    });
    one.set("measures.m1.internal", vec![1_u64; 2]);
    one.set("measures.m2.internal", vec![0_u64; 2]);
    one.set("measures.m2.external", vec![0_u64; 2]);
    raw("fewer-events-than-pairs", "fewer events", Raw::of(&one, 64));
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
            "a super region under",
            &[(0, Root, 9), (0, Community, 5), (1, Super, 5)],
        ),
        (
            "other-in-a-full-map",
            "of kind other in a full map",
            &[(0, Root, 9), (0, Other, 5)],
        ),
        (
            "region-of-no-node",
            "has no node",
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
        map.u32s("regions.partner")[2] = 3;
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
    for g in map.tiles.iter_mut().flat_map(|t| &mut t.regions) {
        g.nodes += u64::from(g.id == 1);
    }
    raw(
        "region-of-two-counts",
        "another count or kind",
        Raw::of(&map, 64),
    );
    // One node, in every tile that draws it or in the first of them.
    let mut node = |name: &str, what, tiles: usize, edit: fn(&mut Node)| {
        let mut map = self::small();
        let mut nodes = map.tiles.iter_mut().flat_map(|t| &mut t.nodes).peekable();
        let id = nodes.peek().unwrap().id;
        let same: Vec<&mut Node> = nodes.filter(|v| v.id == id).collect();
        assert!(same.len() > 1);
        same.into_iter().take(tiles).for_each(edit);
        raw(name, what, Raw::of(&map, 64));
    };
    node("node-of-another-colour", "with its region", 99, |v| {
        v.colour = if v.colour == 1 { 2 } else { 1 };
    });
    node("node-of-two-degrees", "different records", 1, |v| {
        v.degree += 1;
    });
    // A node that shows before its region does.
    let mut map = self::small();
    let late = |id: u32, tiles: &[Tile]| {
        let mut regions = tiles.iter().flat_map(|t| &t.regions);
        regions.any(|g| g.id == id && g.zmin > 0)
    };
    let tiles = map.tiles.clone();
    let mut nodes = map.tiles.iter_mut().flat_map(|t| &mut t.nodes).peekable();
    while nodes.next_if(|v| !late(v.region, &tiles)).is_some() {}
    let id = nodes.peek().unwrap().id;
    nodes.filter(|v| v.id == id).for_each(|v| v.zmin = 0);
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
    raw("cover-before-it-shows", "covering region", covered_from(2));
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
fn disagreeing(out: &mut Refused, small: &Raw, directed: &Raw, summary: &Raw) {
    let mut raw = |name: &str, what: &'static str, raw: Raw| {
        out.push((format!("whole-{name}"), what, raw.build()));
    };
    // The two directions of a kind of array in each other's place, in every measure.
    for (name, what, ways) in [
        ("regions-turned", "what crosses the edge", ["out", "in"]),
        (
            "matrix-turned",
            "what crosses the edge",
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
    raw("pairs-moved-to-a-sibling", "what crosses the edge", moved);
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
    raw("amount-moved-to-a-sibling", "what crosses the edge", moved);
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
    raw("pairs-moved-below", "what crosses the edge", moved);
    raw(
        "link-of-no-event",
        "of no event",
        small
            .clone()
            .array("measures.m3.links", |a| a.bytes.fill(0)),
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
    let one = 1_i128.to_le_bytes();
    let more = poke(directed, &format!("measures.m4.links.{none}"), there, &one);
    raw(
        "link-of-no-pair",
        "of no pair",
        poke(&more, &format!("measures.m4.links.{turned}"), back, &one),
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
