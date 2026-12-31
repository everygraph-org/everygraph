// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a graph's file keeps of its maps, as its list of results says: for who shows them.

use std::collections::BTreeMap;

use everygraph_community::hierarchy;
use everygraph_community::map::{self, measure};
use everygraph_format::container::{FACTS, ListedResult};
use everygraph_map::layout;

/// The facts of a layout: the levels of the groups and their number.
pub(super) const SHAPE: [&str; 2] = ["levels", "groups"];

/// The parts of a map that the file keeps, by the weight that grouped the nodes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeptMap {
    /// What a pair counts in its groups, as the keys say it: `edges`, `column NAME`; `None` where
    /// each counts 1.
    pub weight: Option<String>,
    /// The bytes of its parts.
    pub bytes: u64,
    /// The seconds that they took, where each says it.
    pub seconds: Option<f64>,
    /// When the last was made.
    pub finished: Option<i64>,
    /// The levels of its groups and their number, once it has a layout: a map without one was
    /// stopped.
    pub shape: Option<[u64; 2]>,
}

/// The version of the part `operation` of a map that this engine keeps and reads; `None` for what is
/// no part of one.
#[must_use]
pub fn version(operation: &str) -> Option<u32> {
    Some(match operation {
        hierarchy::OPERATION => hierarchy::VERSION,
        map::OPERATION => map::VERSION,
        measure::OPERATION => measure::VERSION,
        layout::OPERATION => layout::VERSION,
        _ => return None,
    })
}

/// The maps that these `parts` are of, each a result whose operation has a [`version`].
#[must_use]
pub fn kept_maps<'r>(parts: impl Iterator<Item = &'r ListedResult>) -> Vec<KeptMap> {
    let parts: Vec<_> = parts.collect();
    let of = |part: &ListedResult, name: &str| part.provenance.parameters.get(name).cloned();
    let trees: BTreeMap<_, _> = (parts.iter())
        .map(|part| (part.name.clone(), of(part, "weight")))
        .collect();
    let mut maps = BTreeMap::<Option<String>, KeptMap>::new();
    for part in parts {
        // The counts of a tree and its layout name it.
        let weight = match of(part, "tree") {
            Some(tree) => trees.get(&tree).cloned().flatten(),
            None => of(part, "weight"),
        };
        let record = &part.provenance;
        let took = (record.finished.zip(record.started))
            .and_then(|(end, start)| u64::try_from(end.checked_sub(start)?).ok())
            .map(everygraph_core::seconds);
        let first = KeptMap {
            weight: weight.clone(),
            seconds: Some(0.0),
            ..KeptMap::default()
        };
        let map = maps.entry(weight).or_insert(first);
        map.bytes += part.bytes;
        map.seconds = map.seconds.zip(took).map(|(all, of)| all + of);
        map.finished = map.finished.max(record.finished);
        let shape = SHAPE.map(|name| of(part, &format!("{FACTS}{name}"))?.parse().ok());
        if let [Some(levels), Some(groups)] = shape {
            map.shape = Some([levels, groups]);
        }
    }
    maps.into_values().collect()
}
