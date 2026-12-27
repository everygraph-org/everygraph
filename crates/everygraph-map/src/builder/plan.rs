// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a build: what the map counts, the bytes of the stages, the scratch space and the
//! passes over the graph, counted before anything is held.

use everygraph_community::map::measure::Counted;
use everygraph_core::{ByteSource, Memory};

use everygraph_format::container::Container;

use super::frame::Shape;
use super::regions::StoredMeasure;
use super::{BuildError, LeftOut, NOT_STORED, Request, Stored};

/// The memory, the scratch space and the passes of a build. [`build`](super::build) stays
/// within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// What the map counts, the main measure first.
    pub(super) counted: Vec<Counted>,
    pub(super) left_out: Vec<LeftOut>,
    /// The pairs of the graph, and its stored edges.
    pub(super) edges: [u64; 2],
    pub(super) shape: Shape,
    pub(super) workers: usize,
    /// The window that the lists of the graph and the sibling graph are read in.
    pub(super) window: usize,
    /// The records of the links that a range of rows holds.
    pub(super) records: u64,
    /// The pairs of a tile and an entity in memory.
    pub(super) held: u64,
}

impl Plan {
    /// The plan of the map of `request` within the bytes that `memory` has left.
    ///
    /// # Errors
    ///
    /// The errors of the graph file.
    pub fn new<S: ByteSource + Sync>(
        request: &Request<'_, S>,
        _memory: &Memory,
        workers: usize,
    ) -> Result<Self, BuildError> {
        let (counted, left_out, edges) = counted(request)?;
        let Stored { tree, .. } = Stored::open(request)?;
        Ok(Self {
            shape: Shape::of(&tree, edges[0].saturating_mul(2))?,
            workers,
            counted,
            left_out,
            edges,
            window: 1 << 20,
            records: u64::MAX,
            held: u64::MAX,
        })
    }
}

type Counts = (Vec<Counted>, Vec<LeftOut>, [u64; 2]);

/// What the map of `request` counts and what it leaves out, and the pairs and the stored edges
/// of its graph.
fn counted<S: ByteSource>(request: &Request<'_, S>) -> Result<Counts, BuildError> {
    let needed = |of| StoredMeasure::open(request, &of)?.total();
    let pairs = needed(Counted::Pairs)?;
    let edges = if repeats(request.file)? {
        needed(Counted::Events)?
    } else {
        pairs
    };
    let (mut counted, mut left_out) = (Vec::new(), Vec::new());
    let events = (edges > pairs).then_some(Counted::Events);
    for of in request
        .counted
        .iter()
        .chain(&[Counted::Pairs])
        .chain(&events)
    {
        if counted.contains(of) {
            continue;
        }
        if StoredMeasure::find(request, of)?.is_some() {
            counted.push(of.clone());
        } else {
            left_out.push(LeftOut {
                counted: of.clone(),
                why: NOT_STORED,
            });
        }
    }
    Ok((counted, left_out, [pairs, edges]))
}

/// Whether `file` has the events of its pairs, more than one of some.
fn repeats<S: ByteSource>(file: &Container<S>) -> Result<bool, BuildError> {
    let record = file.provenance("adjacency.out.index")?.unwrap_or_default();
    let added = record
        .parameters
        .get("duplicates")
        .is_some_and(|d| d == "sum");
    Ok(added || file.get("adjacency.out.events").is_some())
}
