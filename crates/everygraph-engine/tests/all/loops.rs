// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the record of a graph file says of its loops chooses how k-core starts, and never
//! what it gives.

use everygraph_core::{ByteSource, Memory, MemorySource};
use everygraph_engine::call;
use everygraph_format::adjacency::{AdjacencyStats, ListCounts};
use everygraph_format::container::{Kind, Writer};
use everygraph_oracle::graph::{Graph, SelfLoops};

use crate::weights::{File, column, file, graph, open};

const STATS: &str = "adjacency.out.stats";

/// `file` with the record of its out-lists rewritten to count `loops`, or without one.
fn saying(file: &File, loops: Option<u64>) -> File {
    let container = file.graph.container();
    let bytes = container.source().as_slice().unwrap().iter().copied();
    let mut writer = Writer::update(MemorySource::new(bytes.collect())).unwrap();
    writer.remove(STATS).unwrap();
    if let Some(loops) = loops {
        let stats = file.graph.stats(&Memory::unlimited()).unwrap();
        let counts = ListCounts {
            loops,
            ..stats.lists.unwrap()
        };
        let hash = |name| container.get(name).unwrap().hash;
        let sections = ["adjacency.out.index", "adjacency.out.data"].map(hash);
        let binding = AdjacencyStats::binding(&sections[0], &sections[1]);
        let stats = AdjacencyStats::new(stats.profile, counts).to_bytes(&binding);
        writer
            .add_section(STATS, Kind::ADJACENCY_STATS, &stats, None)
            .unwrap();
    }
    writer.commit().unwrap();
    open(writer.into_sink())
}

/// The core numbers of `file` and the entries that the run read.
fn kcore(file: &File) -> (Vec<u64>, u64) {
    let (table, read) = file.counted(&call("kcore", []).unwrap());
    (column(&table, "core"), read)
}

/// A clique of 5 nodes, a path to it, and a node beside: a loop at a node of the first
/// round, of a round between and of the last changes a degree that decides a round.
fn rows(loops: bool) -> Vec<(u32, u32)> {
    let clique = (0..5).flat_map(|u| (0..u).map(move |v| (u, v)));
    let path = (5..9).map(|u| (u, u - 1));
    let own = [0, 6, 8].map(|v| (v, v));
    clique
        .chain(path)
        .chain(own.into_iter().filter(|_| loops))
        .collect()
}

fn kept(g: Graph) -> Graph {
    let mut g = g;
    g.semantics.self_loops = SelfLoops::Keep;
    g
}

/// A graph with loops has the core numbers of the graph without them, whatever its record
/// says: their number, none, or nothing. A graph without loops has no pass for them when its
/// record counts none, though its ingest kept them; without a record it is the ingest's rule
/// that says so.
#[test]
fn the_record_of_the_loops_changes_no_core_number() {
    for (directed, in_adjacency) in [(false, false), (true, false), (true, true)] {
        let of = |loops| graph("loops", directed, &rows(loops));
        let without = file(&of(false), in_adjacency);
        let (want, once) = kcore(&without);
        assert_eq!(want, [4, 4, 4, 4, 4, 1, 1, 1, 1]);
        assert_eq!(kcore(&saying(&without, None)), (want.clone(), once));

        let none = file(&kept(of(false)), in_adjacency);
        assert_eq!(kcore(&none), (want.clone(), once));
        let (core, twice) = kcore(&saying(&none, None));
        assert_eq!(core, want);
        assert!(twice > once, "{twice} entries, {once} without the pass");

        let some = file(&kept(of(true)), in_adjacency);
        for record in [Some(3), Some(0), None] {
            let got = kcore(&saying(&some, record));
            assert_eq!(got.0, want, "directed {directed}, {record:?} loops said");
        }
    }
}
