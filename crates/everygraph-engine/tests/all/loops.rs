// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the record of a graph file says of its loops chooses how k-core starts, and never
//! what it gives.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{ByteSource, Memory, MemorySource, ReadError};
use everygraph_engine::call;
use everygraph_engine::run::RunError;
use everygraph_format::adjacency::{AdjacencyStats, ListCounts};
use everygraph_format::container::{ContainerError, Kind, Writer};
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
        let stats = AdjacencyStats::new(stats.profile, counts, stats.in_lists.unwrap());
        let stats = stats.to_bytes(&binding);
        writer
            .add_section(STATS, Kind::ADJACENCY_STATS, &stats, None)
            .unwrap();
    }
    writer.commit().unwrap();
    open(writer.into_sink())
}

/// The core numbers of `file` and the entries that the run read.
fn kcore(file: &File) -> (Vec<u64>, u64) {
    let (table, read) = file.counted(&call("kcore", []).unwrap()).unwrap();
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

/// A file whose section at this offset cannot be read; 0, the header's, for none.
struct Broken(MemorySource<Vec<u8>>, AtomicU64);

impl ByteSource for Broken {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        if offset > 0 && offset == self.1.load(Relaxed) {
            return Err(ReadError::Backend("a bad sector".into()));
        }
        self.0.read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.0.as_slice()
    }
}

/// Only k-core reads the record of the loops: where the record cannot be read, the other
/// operations run.
#[test]
fn only_a_kernel_that_asks_reads_the_record() {
    let good = file(&graph("loops", false, &rows(false)), false);
    let bytes = good.graph.container().source().as_slice().unwrap();
    let copy = MemorySource::new(bytes.into());
    let file = open(Broken(copy, AtomicU64::new(0)));
    let container = file.graph.container();
    let record = container.get(STATS).unwrap().offset;
    container.source().1.store(record, Relaxed);
    let run = |name| file.counted(&call(name, []).unwrap()).map(drop);
    for name in ["components", "pagerank", "triangles"] {
        run(name).unwrap();
    }
    let refused = run("kcore").unwrap_err();
    assert!(
        matches!(refused, RunError::Stored(ContainerError::Read(_))),
        "{refused}"
    );
}
