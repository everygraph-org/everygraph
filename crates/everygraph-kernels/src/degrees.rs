// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What is at each node, as `docs/spec/graph-semantics.md` § 3 defines it: its distinct
//! neighbours, its edges, and the sum of the weights of its edges. Each is a pass over one
//! adjacency:
//!
//! | Columns | Adjacency | Own entry |
//! |---|---|---|
//! | those of an undirected graph | the graph | [`Loop::Twice`] |
//! | `out_…`, `in_…` of a directed graph | out- or in-adjacency | [`Loop::Once`] |
//! | `degree` of a directed graph | its undirected projection | [`Loop::Twice`] |
//!
//! A list holds one entry per pair, so a degree counts distinct neighbours; the number of
//! edges and the weight of each entry are read as the scan goes on. A node's own entry is a
//! kept loop, which counts twice on an undirected graph and once in each direction of a
//! directed one. Weights are summed in list order from `+0.0` (§ 4.4), so a sum is the same
//! at any thread count.

use std::ops::{ControlFlow, Range};

use everygraph_core::{Memory, NodeArray, SegVec, index, to_f64 as exact, usize_of};

use crate::edge_map::{EdgeMap, Error, Node, Row, Source, all, one_segment, one_segment_mut};
use crate::operation::EntryValues;

mod entry;
pub(crate) use entry::ENTRY;

/// How a node's own entry (a kept loop) counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    /// As any other entry: directed degrees and strengths.
    Once,
    /// Twice: the diagonal `2w` of an undirected adjacency.
    Twice,
}

/// The number of entries of each list, a node's own entry counted as `own` says.
///
/// # Errors
///
/// From the plan's source, or the column does not fit in the budget.
///
/// # Panics
///
/// If a degree is 2^32 or more, which a graph of `u32` nodes without repeated pairs
/// cannot have.
pub fn degrees<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    own: Loop,
) -> Result<NodeArray<u32>, Error> {
    let n = usize_of(plan.nodes());
    let mut out = NodeArray::try_from_fn(memory, "degrees", n, |_| 0_u32)?;
    count(plan, one_segment_mut(&mut out)?, own, |d| {
        u32::try_from(d).expect("a degree below 2^32")
    })?;
    Ok(out)
}

/// Writes `to(degree)` for every node, the degree counted as `own` says. With
/// [`Loop::Once`] it reads no list.
fn count<S: Source, T: Send>(
    plan: &EdgeMap<'_, '_, S>,
    column: &mut [T],
    own: Loop,
    to: impl Fn(u64) -> T + Sync,
) -> Result<(), Error> {
    match own {
        Loop::Once => plan.vertices(column, |(): &mut (), out, i, _, d| {
            out[i] = to(u64::from(d));
        }),
        Loop::Twice => plan.scan(column, all, |(): &mut (), out, i, row, _| {
            let loops = row.list.iter().filter(|&&u| u == row.node).count();
            out[i] = to((row.list.len() + loops) as u64);
        }),
    }
}

/// What is at each node.
struct Totals {
    degree: NodeArray<u32>,
    edges: Option<NodeArray<u64>>,
    weight: Option<NodeArray<f64>>,
}

/// Where the number of edges and the weight of each entry are read, those that are counted.
#[derive(Clone, Copy)]
struct Reads<'a> {
    edges: Option<&'a dyn EntryValues<u64>>,
    weight: Option<&'a dyn EntryValues<f64>>,
}

/// [`degrees`], and in the same pass the sums over each list of what `reads` gives, a node's
/// own entry counted as `own` says.
fn totals<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    reads: Reads<'_>,
    own: Loop,
) -> Result<Totals, Error> {
    if reads.edges.is_none() && reads.weight.is_none() {
        return Ok(Totals {
            degree: degrees(plan, memory, own)?,
            edges: None,
            weight: None,
        });
    }
    let entries = plan.source().entries();
    let n = usize_of(plan.nodes());
    let mut degree = NodeArray::try_from_fn(memory, "degrees", n, |_| 0_u32)?;
    let edges = reads
        .edges
        .map(|_| NodeArray::try_from_fn(memory, "edge counts", n, |_| 0_u64));
    let mut edges = edges.transpose()?;
    let weight = reads
        .weight
        .map(|_| NodeArray::try_from_fn(memory, "weight sums", n, |_| 0.0));
    let mut weight = weight.transpose()?;
    let columns = (
        one_segment_mut(&mut degree)?,
        (
            edges.as_mut().map(one_segment_mut).transpose()?,
            weight.as_mut().map(one_segment_mut).transpose()?,
        ),
    );
    let ahead = || {
        (
            ReadAhead::new(memory, entries),
            ReadAhead::new(memory, entries),
        )
    };
    plan.scan_with(columns, all, ahead, |(): &mut (), out, i, row, worker| {
        let (degree, (edges, weight)) = out;
        let twice = (own == Loop::Twice).then_some(row.node);
        let loops = row.list.iter().filter(|&&u| Some(u) == twice).count();
        degree[i] = u32::try_from(row.list.len() + loops).expect("a degree below 2^32");
        let (counts, weights) = &mut *worker.scratch;
        if let (Some(out), Some(values)) = (edges, reads.edges) {
            // Only a damaged file has more edges than a `u64` counts.
            match counts.sum(values, row, twice, u64::saturating_add) {
                Ok(sum) => out[i] = sum,
                Err(e) => return ControlFlow::Break(e),
            }
        }
        if let (Some(out), Some(values)) = (weight, reads.weight) {
            match weights.sum(values, row, twice, |a, b| a + b) {
                Ok(sum) => out[i] = sum,
                Err(e) => return ControlFlow::Break(e),
            }
        }
        ControlFlow::Continue(())
    })?;
    Ok(Totals {
        degree,
        edges,
        weight,
    })
}

/// The values of a column that a worker reads at a time, and what they are reserved for.
const READ_AHEAD: usize = 1 << 10;
const AHEAD: &str = "values read ahead";

/// Values of entries that a worker read ahead of the lists of its task.
struct ReadAhead<T: Copy> {
    /// [`READ_AHEAD`] of them; none before the first read, so a column that is not read
    /// holds nothing.
    read: SegVec<T>,
    /// Whose they are, from the first of `read` on.
    held: Range<u64>,
    /// The entries of the lists.
    entries: u64,
}

impl<T: Copy + Default> ReadAhead<T> {
    fn new(memory: &Memory, entries: u64) -> Self {
        Self {
            read: SegVec::new(memory, AHEAD),
            held: 0..0,
            entries,
        }
    }

    /// The next of `values`, one or more, from that of entry `at` on.
    fn from(&mut self, at: u64, values: &dyn EntryValues<T>) -> Result<&[T], Error> {
        if !self.held.contains(&at) {
            let end = self.entries.min(at + READ_AHEAD as u64);
            self.read.try_resize(READ_AHEAD, T::default())?;
            values.read(at, &mut one_segment_mut(&mut self.read)?[..index(end - at)])?;
            self.held = at..end;
        }
        let read = one_segment(&self.read)?;
        Ok(&read[index(at - self.held.start)..index(self.held.end - self.held.start)])
    }

    /// The `values` of the entries of `row` added by `add` in their order, that of the entry
    /// `twice` counted twice.
    fn sum<'g>(
        &mut self,
        values: &dyn EntryValues<T>,
        row: Row<'_, 'g>,
        twice: Option<Node<'g>>,
        add: impl Fn(T, T) -> T,
    ) -> Result<T, Error> {
        let (mut sum, mut at, mut left) = (T::default(), row.first_entry, row.list);
        while !left.is_empty() {
            let values = self.from(at, values)?;
            let (now, later) = left.split_at(left.len().min(values.len()));
            for (&u, &x) in now.iter().zip(values) {
                sum = add(sum, if Some(u) == twice { add(x, x) } else { x });
            }
            at += now.len() as u64;
            left = later;
        }
        Ok(sum)
    }
}

/// The sum of `weights` over each list, times `scale`, a node's own entry counted as `own`
/// says; without weights, every entry weighs 1. `weights` holds one value per entry, in
/// node order. `scale` is a power of two that `PageRank` takes to keep its state in range:
/// the products are exact, so the sums are those of the scaled column.
///
/// # Errors
///
/// [`Error::Invalid`] if `weights` is shorter than the entries; from the plan's source, or
/// the column does not fit in the budget.
pub(crate) fn scaled_strengths<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    weights: Option<&[f64]>,
    scale: f64,
    own: Loop,
) -> Result<NodeArray<f64>, Error> {
    if weights.is_some_and(|w| (w.len() as u64) < plan.source().entries()) {
        return Err(Error::Invalid("weights: fewer than the entries"));
    }
    let n =
        usize::try_from(plan.nodes()).map_err(|_| Error::Invalid("a node count above memory"))?;
    let mut out = NodeArray::try_from_fn(memory, "strengths", n, |_| 0.0_f64)?;
    let column = one_segment_mut(&mut out)?;
    let Some(weights) = weights else {
        count(plan, column, own, exact)?;
        return Ok(out);
    };
    plan.scan(column, all, |(): &mut (), out, i, row, _| {
        let mut sum = 0.0;
        for (&u, e) in row.list.iter().zip(row.entries()) {
            let x = weights[e] * scale;
            sum += if u == row.node && own == Loop::Twice {
                2.0 * x
            } else {
                x
            };
        }
        out[i] = sum;
    })?;
    Ok(out)
}
