// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays of a map (§ 5.3, § 5.5, § 5.6): for one of these counts and this
//! metadata, which arrays must be there, which may, and the type and the length of each.
//! One list, which the writer checks before it finishes a file and the reader when it
//! opens one.

use std::collections::BTreeSet;

use everygraph_core::widen;

use super::metadata::{Layer, LayerType, MAX_BINS, MeasureKind, Metadata};
use super::pmtiles::Span;
use super::sections::Section;
use super::write::MapInfo;
use super::{EgmapError, Element, malformed, search};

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
            | ["regions", "first" | "main"]
            | ["measures", _, "links", ..]
            | ["layers", _, "node" | "valid"]
    )
}

/// Calls `rule` with each array that this version knows in a map of `info` and `metadata`; `count`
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
    // What only a full map with nodes has.
    let own = full && nodes > 0;
    let ordered = need(own);
    // The amounts between regions: all of them, or in a summary map those that it shows.
    let between = if full { ordered } else { Optional };
    let directed = metadata.source.directed;
    let links = count("adjacency.targets");
    let loops = count("adjacency.loops");
    let optional = |may| if may { Optional } else { Never };
    let (pairs, outer) = (count("matrix.pairs"), count("outer.regions"));
    let named = count("regions.name.bytes");
    let split = need(count("regions.split.weak").is_some());
    let each = Some(regions);
    let ends = regions.checked_add(1);
    let three = regions.checked_mul(3);
    for (name, need, element, count) in [
        ("regions.parent", Required, Element::U32, each),
        ("regions.kind", Required, Element::U8, each),
        ("regions.nodes", Required, Element::U64, each),
        ("regions.merged", Required, Element::U32, each),
        ("regions.partner", Required, Element::U32, each),
        ("regions.disc", Required, Element::F32, three),
        ("regions.name.bytes", Optional, Element::U8, None),
        (
            "regions.name.offsets",
            need(named.is_some()),
            Element::U64,
            ends,
        ),
        ("regions.split.weak", Optional, Element::U8, each),
        ("regions.split.with", split, Element::F64, each),
        ("regions.split.without", split, Element::F64, each),
        ("regions.first", ordered, Element::U64, each),
        ("regions.main", ordered, Element::U32, three),
        ("order.map", ordered, Element::U32, Some(nodes)),
        ("order.inverse", ordered, Element::U32, Some(nodes)),
        (
            "nodes.graph",
            need(metadata.source.view.is_some() && full),
            Element::U32,
            Some(nodes),
        ),
        ("positions", ordered, Element::F32, nodes.checked_mul(2)),
        (
            "adjacency.offsets",
            ordered,
            Element::U64,
            nodes.checked_add(1),
        ),
        ("adjacency.targets", ordered, Element::U32, None),
        ("adjacency.dir", need(own && directed), Element::U8, links),
        // A map without a loop has no such array, not an empty one.
        (
            "adjacency.loops",
            optional(own),
            Element::U32,
            loops.map(|n| n.max(1)),
        ),
        ("matrix.pairs", between, Element::U32, None),
        ("matrix.offsets", need(pairs.is_some()), Element::U64, ends),
        ("outer.regions", between, Element::U32, None),
        ("outer.offsets", need(outer.is_some()), Element::U64, ends),
    ] {
        rule(name, need, element, count)?;
    }
    for (rank, m) in metadata.measures.iter().enumerate() {
        let Some(element) = m.kind.element() else {
            continue;
        };
        let (matrix, outside) = (need(pairs.is_some()), need(outer.is_some()));
        // `adjacency.dir` says of `pairs` what these arrays would.
        let linked = need(own && rank == 0 && m.kind != MeasureKind::Pairs);
        for (array, this_way, wanted, count) in [
            ("internal", true, Required, each),
            ("external", !directed, Required, each),
            ("matrix", !directed, matrix, pairs),
            ("outer", !directed, outside, outer),
            ("links", !directed, linked, links),
            ("out", directed, Required, each),
            ("in", directed, Required, each),
            ("matrix.out", directed, matrix, pairs),
            ("matrix.in", directed, matrix, pairs),
            ("outer.out", directed, outside, outer),
            ("outer.in", directed, outside, outer),
            ("links.out", directed, linked, links),
            ("links.in", directed, linked, links),
        ] {
            let wanted = if this_way { wanted } else { Never };
            let name = format!("measures.{}.{array}", m.name);
            rule(&name, wanted, element, count)?;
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
    let known = sections.iter().map(|s| s.name.as_str());
    let levels = known.chain(skipped.iter().copied());
    let levels = levels.filter_map(|name| name.strip_prefix("search."));
    let last = levels.filter_map(|k| k.parse::<usize>().ok().filter(|n| n.to_string() == k));
    search::check(info, find, last.max())?;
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
