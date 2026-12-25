// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays of version 1.0 (§ 5.3, § 5.5, § 5.6): for a map of these counts and this
//! metadata, which arrays must be there, which may, and the type and the length of each.
//! One list, which the writer checks before it finishes a file and the reader when it
//! opens one.

use std::collections::BTreeSet;

use everygraph_core::widen;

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

/// Calls `rule` with each array that 1.0 knows in a map of `info` and `metadata`; `count`
/// gives the length of an array that is there. One at a time, so that a file that names
/// thousands of measures and layers is refused at the first array it does not have.
fn each_rule(
    info: &MapInfo,
    metadata: &Metadata,
    count: impl Fn(&str) -> Option<u64>,
    mut rule: impl FnMut(&str, Rule) -> Result<(), EgmapError>,
) -> Result<(), EgmapError> {
    let mut rule = |name: &str, need, element, count| {
        rule(
            name,
            Rule {
                need,
                element,
                count,
            },
        )
    };
    let (nodes, regions) = (info.nodes, info.regions);
    let full = info.summary == 0;
    let ordered = need(full && nodes > 0);
    let directed = metadata.source.directed;
    let links = count("adjacency.targets");
    let optional = |may| if may { Optional } else { Never };
    let pairs = count("matrix.pairs");
    let named = count("regions.name.bytes");
    let each = Some(regions);
    let ends = regions.checked_add(1);
    for (name, need, element, count) in [
        ("regions.parent", Required, Element::U32, each),
        ("regions.kind", Required, Element::U8, each),
        ("regions.nodes", Required, Element::U64, each),
        ("regions.merged", Required, Element::U32, each),
        ("regions.partner", Required, Element::U32, each),
        ("regions.name.bytes", Optional, Element::U8, None),
        (
            "regions.name.offsets",
            need(named.is_some()),
            Element::U64,
            ends,
        ),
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
        ("adjacency.targets", Optional, Element::U32, None),
        (
            "adjacency.offsets",
            need(links.is_some()),
            Element::U64,
            nodes.checked_add(1),
        ),
        (
            "adjacency.dir",
            optional(directed && links.is_some()),
            Element::U8,
            links,
        ),
        ("matrix.pairs", Optional, Element::U32, None),
        ("matrix.offsets", need(pairs.is_some()), Element::U64, ends),
    ] {
        rule(name, need, element, count)?;
    }
    for m in &metadata.measures {
        let Some(element) = m.kind.element() else {
            continue;
        };
        let named = |array: &str| format!("measures.{}.{array}", m.name);
        let matrix = need(pairs.is_some());
        let linked = optional(links.is_some() && m.kind != MeasureKind::Pairs);
        // The amounts of links that leave a node come with those that enter it.
        let one = ["links.out", "links.in"].map(|a| count(&named(a)).is_some());
        let both = match linked {
            Optional if one.contains(&true) => Required,
            linked => linked,
        };
        for (array, this_way, wanted, count) in [
            ("internal", true, Required, each),
            ("external", !directed, Required, each),
            ("matrix", !directed, matrix, pairs),
            ("links", !directed, linked, links),
            ("out", directed, Required, each),
            ("in", directed, Required, each),
            ("matrix.out", directed, matrix, pairs),
            ("matrix.in", directed, matrix, pairs),
            ("links.out", directed, both, links),
            ("links.in", directed, both, links),
        ] {
            let wanted = if this_way { wanted } else { Never };
            rule(&named(array), wanted, element, count)?;
        }
    }
    for (name, layer) in &metadata.layers {
        let Layer::Known(known) = layer else {
            continue;
        };
        let values = &known.values;
        let element = values.element();
        let named = |array: &str| format!("layers.{name}.{array}");
        let numbers = !matches!(values, LayerType::Category(_));
        let bins = count(&named("bins"));
        if numbers && bins.is_some_and(|b| b == 0 || b > widen(MAX_BINS)) {
            return Err(malformed(format!("layer {name} has not 1 to 256 bins")));
        }
        // The places in a region's part of the histogram.
        let bars = match values {
            LayerType::Category(kinds) => Some(widen(kinds.len())),
            _ => bins,
        };
        let number = need(numbers);
        for (array, need, element, count) in [
            ("node", need(full), element, Some(nodes)),
            ("valid", Optional, Element::U8, Some(nodes.div_ceil(8))),
            ("region.count", Required, Element::U64, each),
            ("region.sum", number, values.sum(), each),
            ("region.min", number, element, each),
            ("region.max", number, element, each),
            ("region.m2", number, Element::F64, each),
            ("bins", optional(numbers), element, None),
            (
                "hist",
                need(bars.is_some()),
                Element::U64,
                bars.and_then(|b| b.checked_mul(regions)),
            ),
        ] {
            rule(&named(array), need, element, count)?;
        }
    }
    Ok(())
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
    let skipped: BTreeSet<&str> = skipped.iter().map(|s| s.0.as_str()).collect();
    let mut names = sections.iter().map(|s| s.name.as_str());
    if info.summary > 0
        && let Some(name) = names.find(|n| of_nodes(n)).or_else(|| {
            let mut names = skipped.iter().copied();
            names.find(|n| of_nodes(n))
        })
    {
        return Err(malformed(format!("a summary map holds the array {name}")));
    }
    let count = |name: &str| find(name).map(|s| s.count);
    each_rule(info, metadata, count, |name, rule| {
        if skipped.contains(name) {
            return Err(malformed(format!(
                "section {name}: an unknown element type"
            )));
        }
        match (find(name), rule.need) {
            (None, Required) => Err(malformed(format!("the array {name} is missing"))),
            (Some(_), Never) => Err(malformed(format!("the array {name} is not of this map"))),
            (Some(s), _)
                if s.element != rule.element || rule.count.is_some_and(|c| c != s.count) =>
            {
                Err(malformed(format!(
                    "section {name} has the wrong type or length"
                )))
            }
            _ => Ok(()),
        }
    })
}
