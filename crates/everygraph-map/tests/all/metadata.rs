// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a map says of its data (§ 2.2, § 5.3, § 5.6), and the fixtures: every reader
//! opens the ones and refuses the others with the reason, on open for what the open can
//! see.

use everygraph_core::MemorySource;
use everygraph_format::container::{Container, Kind, compact};
use everygraph_map::egmap::{LayoutKind, MeasureKind, Origin, Step};
use serde_json::json;

use crate::support::fixtures::{directed, fixtures, full, grouped, refused as refused_maps, small};
use crate::support::map::{Map, add_layers, choose, pyramid, summary};
use crate::support::raw::Raw;
use crate::{Mem, bounded, open, read_array, refused, verify};

fn fixture(name: &str) -> Vec<u8> {
    let found = fixtures().into_iter().find(|f| f.0 == name);
    found.unwrap_or_else(|| panic!("no fixture {name}")).1
}

#[test]
fn every_fixture_opens_and_passes_the_whole_file_check() {
    for (name, file) in fixtures() {
        let report = verify(file).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            (report.census.popping, report.census.inconsistent),
            (0, 0),
            "{name}"
        );
    }
}

#[test]
fn every_map_that_breaks_a_rule_is_refused_by_its_name() {
    let mut wrong = Vec::new();
    for (name, what, file) in refused_maps() {
        let (on_open, error) = match open(file) {
            Ok(reader) => (false, reader.verify(&bounded()).err()),
            Err(e) => (true, Some(e)),
        };
        let said = error.map_or("it passed".into(), |e| e.to_string());
        if on_open == name.starts_with("whole-") || !said.contains(what) {
            wrong.push(format!(
                "{name}: wanted {what:?}, on open {on_open}: {said}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_metadata_reads_back_as_it_was_written() {
    let mut viewed = pyramid(2);
    choose(&mut viewed);
    add_layers(&mut viewed);
    viewed.metadata.source.seed = i128::from(i64::MIN);
    for map in [viewed, full(), grouped()] {
        let check = |map: &Map| {
            let reader = open(map.write(50)).unwrap();
            assert_eq!(reader.metadata(), &map.metadata);
            assert_eq!(reader.unknown().next(), None);
            reader.metadata().clone()
        };
        let kept = check(&map);
        assert!(kept.source.graph.is_some());
        // Its summary keeps the kinds and the names, and no fingerprint.
        let short = check(&summary(map, 4));
        assert_eq!(short.source.graph, None);
        let text = short.to_json().to_string();
        assert!(!text.contains("digest") && !text.contains("\"key\""));
        // In the order of the bytes, whatever the crates built with this one ask for.
        let keys = ["attribution", "description", "format", "layers", "levels"];
        let places = keys.map(|k| text.find(&format!("\"{k}\":")).unwrap());
        assert!(places[0] == 1 && places.is_sorted(), "{places:?}");
        assert_eq!(short.measures.len(), kept.measures.len());
        assert_eq!(short.layers.len(), kept.layers.len());
    }
}

/// The last value on each side of a limit of the metadata.
#[test]
fn the_metadata_takes_what_its_limits_allow() {
    let small = Raw::of(&small(), 64);
    let step = json!([{"window": {"column": "at", "unit": null, "from": "-5", "to": "-5"}}]);
    let raw = Raw::of(&directed(), 64).json(|m| m["source"]["view"] = step);
    open(raw.build()).unwrap();
    let mut kinds: Vec<String> = (0..255).map(|i| i.to_string()).collect();
    kinds.push("é".repeat(512));
    let bytes = 8 * 256 * small.info.regions as usize;
    let raw = small
        .clone()
        .json(|m| m["layers"]["l2"]["legend"] = kinds.into())
        .array("layers.l2.hist", |a| a.bytes.resize(bytes, 0));
    open(raw.build()).unwrap();
    for (kind, known) in [
        ("bool", true),
        ("timestamp[ns]", true),
        ("timestamp[d]", false),
        ("fixed_size_binary[1]", true),
        ("fixed_size_binary[1048576]", true),
        ("fixed_size_binary[1048577]", false),
        ("fixed_size_binary[0]", false),
        ("decimal128(38, -76)", true),
        ("decimal128(39, 0)", false),
        ("decimal256(76, 76)", true),
        ("decimal256(76, 77)", false),
    ] {
        let raw = small
            .clone()
            .json(|m| m["layers"]["l1"]["origin"]["type"] = kind.into());
        let unknown: Vec<String> = open(raw.build()).unwrap().metadata().unknown().collect();
        assert_eq!(unknown.is_empty(), known, "{kind}: {unknown:?}");
    }
}

/// A summary map may have any value beside the names that it leaves out, and is refused
/// for them however many it has, wherever they are.
#[test]
fn a_summary_map_is_refused_for_each_fingerprint_and_for_two() {
    let summary = Raw::of(&summary(full(), 5), 64);
    let with = |places: &[(&str, serde_json::Value)]| {
        let raw = summary.clone().json(|m| {
            for (place, value) in places {
                *m.pointer_mut(place).unwrap() = value.clone();
            }
        });
        open(raw.build())
    };
    let layout = |more: serde_json::Value| json!({"kind": "nested-discs", "of": more});
    let any = json!([null, true, 1, -1, 1.5, "digest", {"a": []}, 1e300]);
    with(&[("/source/layout", layout(any))]).unwrap();
    let origin = json!({"from": "column", "name": "a", "digest": 1});
    for places in [
        vec![("/source/layout", layout(json!([{"key": 1}, {"key": 1}])))],
        vec![("/source/layout", layout(json!({"key": 1, "digest": 1})))],
        vec![("/source/layout", layout(json!({"key": {"key": 1}})))],
        vec![
            ("/layers/l1/origin", origin.clone()),
            ("/layers/l2/origin", origin),
        ],
    ] {
        refused(with(&places), "an identity, a key or a digest");
    }
}

#[test]
fn a_map_matches_the_graph_it_was_built_from_and_no_other() {
    // 0–1, 1–2, a loop at 2; and the same without the loop.
    let built = everygraph_fixtures::file::undirected(&[0, 1, 3, 5], &[1, 0, 2, 1, 2]);
    let other = everygraph_fixtures::file::undirected(&[0, 1, 3, 4], &[1, 0, 2, 1]);
    let identity = |w: everygraph_format::container::Writer<MemorySource<Vec<u8>>>| {
        *Container::open(w.into_sink())
            .unwrap()
            .graph_identity()
            .unwrap()
            .as_bytes()
    };
    // The same graph in a file written again: a section more, and every offset another.
    let mut again = everygraph_fixtures::file::undirected(&[0, 1, 3, 5], &[1, 0, 2, 1, 2]);
    again
        .add_section("x.private", Kind::PRIVATE, b"more", None)
        .unwrap();
    again.commit().unwrap();
    again.remove("x.private").unwrap();
    again.commit().unwrap();
    let again = Container::open(again.into_sink()).unwrap();
    let encoded = compact(&again, MemorySource::new(Vec::new())).unwrap();
    let encoded = Container::open(encoded).unwrap();
    let offset = |c: &Container<Mem>| c.entries()[0].offset;
    assert_ne!(offset(&encoded), offset(&again));

    let graph = identity(built);
    let mut map = small();
    map.metadata.source.graph = Some(graph);
    let reader = open(map.write(64)).unwrap();
    let source = &reader.metadata().source;
    assert_eq!(source.graph, Some(graph));
    assert_eq!(source.is_of(&graph), Some(true));
    let after = *encoded.graph_identity().unwrap().as_bytes();
    assert_eq!(source.is_of(&after), Some(true));
    assert_eq!(source.is_of(&identity(other)), Some(false));
    let reader = open(summary(map, 5).write(64)).unwrap();
    assert_eq!(reader.metadata().source.is_of(&graph), None);
}

#[test]
fn a_view_gives_the_ids_of_its_graph() {
    let reader = open(fixture("directed")).unwrap();
    let m = reader.metadata();
    let steps = m.source.view.as_deref().unwrap();
    assert_eq!(steps.len(), 5);
    assert!(matches!(steps[4], Step::NodeSet { nodes, .. } if nodes == reader.info().nodes + 7));
    let ids = read_array(&reader, "nodes.graph");
    let ids: Vec<u32> = ids
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(ids.len() as u64, reader.info().nodes);
    assert!((0..).zip(&ids).all(|(v, &id)| id == 3 * v + 2));
    // The first of them may be node 0 of the graph.
    let mut map = directed();
    map.u32s("nodes.graph").iter_mut().for_each(|id| *id -= 2);
    verify(map.write(64)).unwrap();
}

#[test]
fn names_to_come_are_left_out_and_said() {
    let reader = open(fixture("later")).unwrap();
    let m = reader.metadata();
    assert_eq!(
        reader.unknown().collect::<Vec<_>>(),
        [
            "view: unit days",
            "view: step sample",
            "hierarchy: origin federation",
            "layout: kind hyperbolic",
            "measure m1: kind median, type decimal256",
            "measure m4: kind sum, type decimal512",
            "layer l3: type timestamp[us]",
            "layer l4: origin oracle",
            "layer l5: outside values of type list(int8)",
            "layer l99: arrays without a description",
            "measure m9: arrays without a description",
        ]
    );
    // The partners follow the main measure, which is not known: they are not used, and
    // the first measure that is known is shown.
    assert!(reader.section("regions.partner").is_some());
    assert!(reader.partners().is_none());
    assert_eq!(m.main_measure().unwrap().kind, MeasureKind::Pairs);
    // What it shows of them.
    let LayoutKind::Later(layout) = &m.source.layout else {
        panic!("{:?}", m.source.layout);
    };
    let layout: serde_json::Value = serde_json::from_str(&layout.json).unwrap();
    assert_eq!(layout, json!({"curvature": -1, "kind": "hyperbolic"}));
    let Origin::Later(from) = &m.source.hierarchy else {
        panic!("{:?}", m.source.hierarchy);
    };
    let from: serde_json::Value = serde_json::from_str(&from.json).unwrap();
    assert_eq!(from, json!({"digest": 7, "from": "federation"}));
    // A map whose main measure is known uses them.
    assert!(open(fixture("full")).unwrap().partners().is_some());
}

#[test]
fn the_names_of_groups_are_their_values() {
    let map = grouped();
    let reader = open(map.write(5)).unwrap();
    let mut long = 0;
    let (mut named, mut empty) = (0, 0);
    for (i, &k) in (0..).zip(map.clone().u8s("regions.kind").iter()) {
        // A group of the empty text has a name, which is empty; a region of another kind
        // has none.
        let name = reader.region_name(i).unwrap();
        assert_eq!(name.is_some(), k == 6, "region {i}: {name:?}");
        let name = name.unwrap_or_default();
        long += u32::from(name.len() == 1024);
        named += u32::from(name == "Zürich");
        empty += u32::from(k == 6 && name.is_empty());
    }
    assert!(long > 0 && named > 0 && empty > 0, "{long} {named} {empty}");
    let none = open(fixture("directed")).unwrap();
    assert_eq!(none.region_name(1).unwrap(), None);
    refused(reader.region_name(u32::MAX), "no value");
}

#[test]
fn a_summary_holds_no_node() {
    let reader = open(fixture("summary")).unwrap();
    assert_eq!(reader.info().summary, 5);
    let names = reader.sections().iter().map(|s| s.name.as_str());
    let of_nodes = |n: &&str| n.contains("links") || n.contains("order") || n.ends_with("node");
    assert_eq!(names.filter(of_nodes).count(), 0);
    reader
        .for_each_tile(|t| {
            assert!(t.nodes.is_empty());
            Ok(())
        })
        .unwrap();
}
