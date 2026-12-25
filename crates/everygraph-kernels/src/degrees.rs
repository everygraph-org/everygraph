// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Degree and strength columns, as `docs/spec/graph-semantics.md` § 3 defines
//! them. Each is a pass over one adjacency:
//!
//! | Column | Adjacency | Own entry |
//! |---|---|---|
//! | `degree` of an undirected graph | the graph | [`Loop::Twice`] |
//! | `degree` of a directed graph | its undirected projection | [`Loop::Twice`] |
//! | `out_degree`, `in_degree` | out- or in-adjacency | [`Loop::Once`] |
//! | `weighted` of an undirected graph | the graph, with its weights | [`Loop::Twice`] |
//! | `weighted` of a directed graph | out- plus in-adjacency, with their weights | [`Loop::Once`] each |
//!
//! A list holds one entry per pair, so a degree counts distinct neighbours. A node's own
//! entry is a kept loop, which adds 2 to the undirected degree and 1 to each directed
//! one; its weight `w` adds `2w` to the undirected strength. Weights are summed in list
//! order from `+0.0`, whatever their sign or value (§ 4.4), so a strength is the same at
//! any thread count. A directed strength, out plus in, is rounded twice, so it may
//! differ in the last bits from a sum over the projection's pairs.

use std::ops::{ControlFlow, Range};

use everygraph_core::{Memory, NodeArray, index, to_f64 as exact, usize_of};

use crate::edge_map::{EdgeMap, Error, Source, all, one_segment_mut};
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

/// [`degrees`], and in the same pass adds to `strengths` the sum of the `values` of each
/// list, a node's own entry counted as `own` says.
fn weighted_degrees<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    values: &dyn EntryValues,
    own: Loop,
    strengths: &mut NodeArray<f64>,
) -> Result<NodeArray<u32>, Error> {
    let entries = plan.source().entries();
    let n = usize_of(plan.nodes());
    let mut degrees = NodeArray::try_from_fn(memory, "degrees", n, |_| 0_u32)?;
    let columns = (one_segment_mut(&mut degrees)?, one_segment_mut(strengths)?);
    let ahead = || ReadAhead {
        read: [0.0; READ_AHEAD],
        held: 0..0,
    };
    plan.scan_with(columns, all, ahead, |(): &mut (), out, i, row, worker| {
        let (mut twice, mut sum) = (0, 0.0);
        let (mut at, mut left) = (row.first_entry, row.list);
        while !left.is_empty() {
            let values = match worker.scratch.from(at, entries, values) {
                Ok(values) => values,
                Err(e) => return ControlFlow::Break(e),
            };
            let (now, later) = left.split_at(left.len().min(values.len()));
            for (&u, &x) in now.iter().zip(values) {
                let doubled = u == row.node && own == Loop::Twice;
                twice += usize::from(doubled);
                sum += if doubled { 2.0 * x } else { x };
            }
            at += now.len() as u64;
            left = later;
        }
        out.0[i] = u32::try_from(row.list.len() + twice).expect("a degree below 2^32");
        out.1[i] += sum;
        ControlFlow::Continue(())
    })?;
    Ok(degrees)
}

/// The values read at a time: as many as the scratch of a scan has room for.
const READ_AHEAD: usize = 2000;

/// Values of entries that a worker read ahead of the lists of its task.
struct ReadAhead {
    read: [f64; READ_AHEAD],
    /// Whose they are, from the first of `read` on.
    held: Range<u64>,
}

impl ReadAhead {
    /// The next of `values`, one or more, from that of entry `at` on, one of `entries`.
    fn from(&mut self, at: u64, entries: u64, values: &dyn EntryValues) -> Result<&[f64], Error> {
        if !self.held.contains(&at) {
            let end = entries.min(at + READ_AHEAD as u64);
            values.read(at, &mut self.read[..index(end - at)])?;
            self.held = at..end;
        }
        Ok(&self.read[index(at - self.held.start)..index(self.held.end - self.held.start)])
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
