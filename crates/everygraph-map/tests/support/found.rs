// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the examples `egmap_sample` and `egmap_items` say of the search of the nodes (§ 5.7), in
//! a file of its own, so that both take it and neither can say less than `tools/egmap.py` does.

use everygraph_core::ByteSource;
use everygraph_map::egmap::{EgmapError, MapReader};

/// A node of the search: its text, its number, and the name of its type.
pub type Found = (String, u32, Option<String>);

/// Every node of the search of `map` in its order, when the map has one.
pub fn found<S: ByteSource>(map: &MapReader<S>) -> Option<Result<Vec<Found>, EgmapError>> {
    let names = map.search()?.names(0..map.info().nodes);
    let type_of = |node| map.metadata().type_of(node).map(|t| t.name.clone());
    Some(names.map(|all| {
        let all = all.into_iter();
        all.map(|n| (n.text, n.node, type_of(n.node))).collect()
    }))
}
