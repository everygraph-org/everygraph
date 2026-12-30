// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a query decodes of a long list. That each query stays below what its entry counts is
//! shown on its plans (`everygraph-engine`, `tests/all/queries.rs`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use support::{Fixture, Model, Stored};

use crate::support;

/// What two nodes share is looked for in the hub's list only when the nodes to look up have more
/// neighbours than it: else its list, 4 bytes a neighbour, is not decoded, wherever they are.
#[test]
fn a_hub_is_not_decoded_for_nodes_of_few_neighbours() {
    const N: u32 = 400_000;
    // Half of the hub's edges start at it, and so does one of the two of the other node.
    let turned = |s, d, to: bool| if to { (d, s, 1.0, 0) } else { (s, d, 1.0, 0) };
    let hub = (2..N).map(|v| turned(0, v, v > N / 2));
    let few = [(1, 5), (N - 1, 1), (N - 1, 1)].map(|(s, d)| turned(s, d, false));
    let rows: Vec<_> = hub.chain(few).collect();
    for directed in [false, true] {
        let f = Fixture::new(Model::new(N, directed, &rows));
        let (out, inn) = (f.out.heap(), f.inn.as_ref().map(Stored::heap));
        let g = f.graph(&out, inn.as_ref());
        let budget = Arc::new(Budget::new(u64::MAX));
        let mut r = g.reader(&Memory::from(Arc::clone(&budget))).unwrap();
        let common = r.common_neighbors(0, 1, 9).unwrap();
        let edges: Vec<_> = common.edges_a.iter().zip(common.edges_b.iter()).collect();
        assert_eq!(edges, [(&1, &1), (&1, &2)]);
        let peak = budget.peak();
        assert!(peak < u64::from(N) / 4, "{peak} bytes");
    }
}

/// A search of a hub's list ends at the last node that it looks for: the rest of the list, which
/// would take 4 bytes a neighbour, is not decoded.
#[test]
fn a_search_decodes_a_hub_only_as_far_as_its_last_node() {
    const N: u32 = 400_000;
    let hub = (2..N).map(|v| (0, v, 1.0, 0));
    let few = [(1, 5, 1.0, 0), (1, 90, 1.0, 0)];
    let f = Fixture::new(Model::new(N, false, &hub.chain(few).collect::<Vec<_>>()));
    let lists = f.out.heap();
    let g = f.graph(&lists, None);
    let held = |b: [u32; 2]| {
        let budget = Arc::new(Budget::new(u64::MAX));
        let mut r = g.reader(&Memory::from(Arc::clone(&budget))).unwrap();
        assert_eq!(r.edges_between(&[0], &b, 9, &|| false).unwrap().len(), 2);
        budget.peak()
    };
    let (start, end) = (held([7, 70]), held([7, N - 1]));
    // Each part goes twice as far as the one before: the last has a third of the list or more.
    let third = 4 * u64::from(N) / 3;
    assert!(100 * start < end && end > third, "{start} and {end} bytes");
}
