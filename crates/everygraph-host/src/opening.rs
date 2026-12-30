// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What opening a graph takes, before any of it is opened ([`Opens`]), and what a run then needs
//! ([`refused_ahead`]).

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource, Memory};
use everygraph_engine::planner::{self, Fixed, GraphFacts, IndexFacts, Machine, Refusal, Request};
use everygraph_engine::run::Call;
use everygraph_engine::weights::PairColumns;
use everygraph_format::container::Container;
use everygraph_ingest::build::{IN_DATA, OUT_DATA, OUT_EVENTS};
use everygraph_ingest::graph::{self, Opening};
use everygraph_io::FileRange;

use crate::{Recorded, facts_of, plan_of};

/// What a command opens of a graph file, beside the index of each adjacency.
#[derive(Clone, Copy, Debug, Default)]
pub struct Opens {
    /// What its calls are planned from ([`GraphFile::open`](crate::GraphFile::open)).
    pub calls: bool,
    /// The identifiers of its nodes ([`Graph::dictionary`](graph::Graph::dictionary)).
    pub identifiers: bool,
    /// The most bytes that the sets of nodes of its call take while they are read, and those
    /// that they then hold.
    pub sets: (u64, u64),
    /// The number of events of its entries ([`Graph::events`](graph::Graph::events)).
    pub events: bool,
}

impl Opens {
    /// What opening `file` takes, in the order that the commands open it.
    pub fn opening<S: ByteSource>(self, file: &Container<S>) -> Opening {
        let mut opening = Opening::default().graph(file);
        if self.calls {
            let (most, kept) = PairColumns::opening(file);
            opening = opening.stats(file).with("weight columns", most, kept);
            opening = opening.places(file);
        }
        if self.identifiers {
            opening = opening.identifiers(file);
        }
        opening = opening.with("set of nodes", self.sets.0, self.sets.1);
        if self.events {
            opening = opening.events(file);
        }
        opening
    }

    /// The opening of `file` as the planner refuses it: for `operation`, what asks for it, a
    /// file or a graph `in_memory`.
    pub fn planned<S: ByteSource>(
        self,
        file: &Container<S>,
        operation: &'static str,
        in_memory: bool,
    ) -> Fixed {
        let data = file.get(OUT_DATA).map_or(0, |entry| entry.len);
        Fixed {
            operation,
            holds: self.opening(file).most().to_vec(),
            files: planner::opened_files(file.source().len(), data, in_memory),
            before: None,
        }
    }
}

/// The most bytes held to plan a run before its graph is open: the process's part of the reserve
/// covers them.
pub(crate) const AHEAD: u64 = 1 << 20;

/// What the planner reads of the graph of `file`, at `path`, before it is open: `opening` is what
/// that takes, and `recorded` what its record says. `None` for a file that says too little of its
/// graph.
pub fn facts_ahead<S: ByteSource>(
    file: &Container<S>,
    path: &Path,
    (recorded, opening): (&Recorded, &Opening),
) -> Option<GraphFacts> {
    let [out, inn] = graph::stated(file).ok()?;
    let out = out?;
    let index = |data| IndexFacts {
        data_bytes: file.get(data).map_or(0, |entry| entry.len),
        events: file.get(OUT_EVENTS).is_some(),
        // Of all that the open graph holds, below.
        held: 0,
    };
    let memory = Memory::from(Arc::new(Budget::new(AHEAD)));
    let pairs = PairColumns::of(file, &memory).ok()?;
    let facts = facts_of(
        file,
        (recorded.directed, recorded.edges),
        Some(path),
        (index(OUT_DATA), out.degrees(), Some(out.in_lists())),
        (inn.as_ref()).map(|inn| (index(IN_DATA), inn.degrees())),
    )
    .with_pairs(&pairs);
    Some(GraphFacts {
        held: opening.kept(),
        ..facts
    })
}

/// The refusal of `op`, as `request` asks, on `machine`, on the graph of `file`, the file `on` at
/// its path, before it is open, from its `facts` ([`facts_ahead`]). So a budget that does not open
/// the graph is refused with what the run needs too. `None` for a run that it does not refuse, and
/// for what only the open graph tells.
pub fn refused_ahead<S: ByteSource>(
    file: &Container<S>,
    facts: GraphFacts,
    (path, on): (&Path, &File),
    (op, request): (&Call, &Request),
    machine: &Machine,
) -> Option<Refusal> {
    if op.needs(facts.directed).is_ok_and(|n| n.reads_given()) {
        // What a query reads is told by the index.
        return None;
    }
    let data = file.get(OUT_DATA)?;
    let stream = FileRange::new(on, data.offset..data.offset + data.len).ok()?;
    // What cannot be read is told when the graph is open.
    let plan = plan_of(
        file,
        facts,
        (Some(path), Some(&stream)),
        (op, request),
        machine,
    )
    .ok()?;
    plan.refusal().cloned()
}
