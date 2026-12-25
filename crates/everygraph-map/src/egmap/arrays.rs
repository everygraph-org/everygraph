// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays of version 1.0 (§ 5.3, § 5.5, § 5.6): for a map of these counts and this
//! metadata, which arrays must be there, which may, and the type and the length of each.
//! One list, which the writer checks before it finishes a file and the reader when it
//! opens one.

use std::collections::BTreeMap;

use super::metadata::{Layer, LayerType, MAX_BINS, MeasureKind, Metadata};
use super::pmtiles::Span;
use super::sections::Section;
use super::write::MapInfo;
use super::{EgmapError, Element, malformed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    /// Every such map has the array.
    Required,
    /// A map may have it.
    Optional,
    /// No such map has it.
    Never,
}
use Need::{Never, Optional, Required};

fn need(required: bool) -> Need {
    if required { Required } else { Never }
}

/// An array this version knows.
struct Rule {
    need: Need,
    element: Element,
    /// Its values, `None` for any number.
    count: Option<u64>,
}

/// Whether the array `name` holds values of single nodes or links, which a summary map
/// never has (§ 7), of a measure or a layer that the metadata does not describe too.
fn of_nodes(name: &str) -> bool {
    matches!(
        name.split('.').collect::<Vec<_>>()[..],
        ["adjacency" | "search" | "order", ..]
            | ["positions"]
            | ["nodes", "graph"]
            | ["regions", "first"]
            | ["measures", _, "links", ..]
            | ["layers", _, "node" | "valid"]
    )
}

/// The arrays 1.0 knows in a map of `info` and `metadata`; `count` gives the length of an
/// array that is there.
fn rules(
    info: &MapInfo,
    metadata: &Metadata,
    count: impl Fn(&str) -> Option<u64>,
) -> BTreeMap<String, Rule> {
    let (nodes, regions) = (info.nodes, info.regions);
    let full = info.summary == 0;
    let ordered = need(full && nodes > 0);
    let links = count("adjacency.targets");
    let linked = if links.is_some() { Optional } else { Never };
    let pairs = count("matrix.pairs");
    let mut rules = BTreeMap::new();
    let mut rule = |name: String, need, element, count| {
        rules.insert(
            name,
            Rule {
                need,
                element,
                count,
            },
        );
    };
    let each = Some(regions);
    let ends = regions.checked_add(1);
    for (name, need, element, count) in [
        ("regions.parent", Required, Element::U32, each),
        ("regions.kind", Required, Element::U8, each),
        ("regions.nodes", Required, Element::U64, each),
        ("regions.merged", Required, Element::U32, each),
        ("regions.partner", Required, Element::U32, each),
        ("regions.name.offsets", Optional, Element::U64, ends),
        ("regions.name.bytes", Optional, Element::U8, None),
        ("regions.first", ordered, Element::U64, each),
        ("order.map", ordered, Element::U32, Some(nodes)),
        ("order.inverse", ordered, Element::U32, Some(nodes)),
        (
            "nodes.graph",
            need(metadata.source.view.is_some() && full),
            Element::U32,
            Some(nodes),
        ),
        ("positions", Optional, Element::F32, nodes.checked_mul(2)),
        (
            "adjacency.offsets",
            Optional,
            Element::U64,
            nodes.checked_add(1),
        ),
        ("adjacency.targets", Optional, Element::U32, None),
        ("adjacency.dir", linked, Element::U8, links),
        ("matrix.offsets", Optional, Element::U64, ends),
        ("matrix.pairs", Optional, Element::U32, None),
    ] {
        rule(name.to_owned(), need, element, count);
    }
    let directed = metadata.source.directed;
    for m in &metadata.measures {
        let Some(element) = m.kind.element() else {
            continue;
        };
        let links_need = if m.kind == MeasureKind::Pairs {
            Never
        } else {
            linked
        };
        for (array, this_way) in [
            ("external", !directed),
            ("matrix", !directed),
            ("links", !directed),
            ("out", directed),
            ("in", directed),
            ("matrix.out", directed),
            ("matrix.in", directed),
            ("links.out", directed),
            ("links.in", directed),
            ("internal", true),
        ] {
            let (wanted, count) = match array.split('.').next() {
                Some("matrix") => (need(pairs.is_some()), pairs),
                Some("links") => (links_need, links),
                _ => (Required, each),
            };
            let wanted = if this_way { wanted } else { Never };
            rule(
                format!("measures.{}.{array}", m.name),
                wanted,
                element,
                count,
            );
        }
    }
    for (name, layer) in &metadata.layers {
        let Layer::Known { values, .. } = layer else {
            continue;
        };
        let element = values.element();
        let named = |array: &str| format!("layers.{name}.{array}");
        let number = need(!matches!(values, LayerType::Category(_)));
        rule(named("node"), need(full), element, Some(nodes));
        rule(
            named("valid"),
            Optional,
            Element::U8,
            Some(nodes.div_ceil(8)),
        );
        rule(named("region.count"), Required, Element::U64, each);
        rule(named("region.sum"), number, values.sum(), each);
        rule(named("region.min"), number, element, each);
        rule(named("region.max"), number, element, each);
        rule(named("region.m2"), number, Element::F64, each);
        let (bins, hist, bars) = match values {
            LayerType::Category(kinds) => {
                (Never, Required, Some(everygraph_core::widen(kinds.len())))
            }
            _ => {
                let bars = count(&named("bins"));
                (Optional, need(bars.is_some()), bars)
            }
        };
        rule(named("bins"), bins, element, None);
        rule(
            named("hist"),
            hist,
            Element::U64,
            bars.and_then(|b| b.checked_mul(regions)),
        );
    }
    rules
}

/// Checks that a map of `info` and `metadata` has the arrays it must have and no other
/// that this version knows, each of its type and length. `skipped` are the arrays of an
/// element type that this version does not know.
pub(super) fn check(
    info: &MapInfo,
    metadata: &Metadata,
    sections: &[Section],
    skipped: &[(String, Span)],
) -> Result<(), EgmapError> {
    let find = |name: &str| {
        let i = sections
            .binary_search_by(|s| s.name.as_str().cmp(name))
            .ok()?;
        Some(&sections[i])
    };
    let count = |name: &str| find(name).map(|s| s.count);
    let rules = rules(info, metadata, count);
    if let Some((name, _)) = skipped.iter().find(|(name, _)| rules.contains_key(name)) {
        return Err(malformed(format!(
            "section {name}: an unknown element type"
        )));
    }
    let names = sections
        .iter()
        .map(|s| &s.name)
        .chain(skipped.iter().map(|s| &s.0));
    if info.summary > 0
        && let Some(name) = names.into_iter().find(|n| of_nodes(n))
    {
        return Err(malformed(format!("a summary map holds the array {name}")));
    }
    for (name, rule) in &rules {
        match (find(name), rule.need) {
            (None, Required) => return Err(malformed(format!("the array {name} is missing"))),
            (Some(_), Never) => {
                return Err(malformed(format!("the array {name} is not of this map")));
            }
            (Some(s), _)
                if s.element != rule.element || rule.count.is_some_and(|c| c != s.count) =>
            {
                return Err(malformed(format!(
                    "section {name} has the wrong type or length"
                )));
            }
            _ => {}
        }
    }
    let mut together = vec![
        ["adjacency.offsets", "adjacency.targets"].map(str::to_owned),
        ["matrix.offsets", "matrix.pairs"].map(str::to_owned),
        ["regions.name.offsets", "regions.name.bytes"].map(str::to_owned),
    ];
    for m in metadata
        .measures
        .iter()
        .filter(|m| m.kind.element().is_some())
    {
        together.push(["out", "in"].map(|way| format!("measures.{}.links.{way}", m.name)));
    }
    for [a, b] in together {
        if find(&a).is_some() != find(&b).is_some() {
            return Err(malformed(format!("only one of {a} and {b} is there")));
        }
    }
    let most = everygraph_core::widen(MAX_BINS);
    for name in metadata.layers.keys() {
        // An unknown layer's bins are its own business.
        let bins = format!("layers.{name}.bins");
        if rules.contains_key(&bins) && count(&bins).is_some_and(|b| b == 0 || b > most) {
            return Err(malformed(format!("section {bins} has not 1 to 256 bins")));
        }
    }
    Ok(())
}
