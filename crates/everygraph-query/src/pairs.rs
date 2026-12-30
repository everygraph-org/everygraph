// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `common_neighbors` and `edges_between` (`docs/api-sketch.md` § 3.2).

use std::ops::ControlFlow;

use everygraph_core::{Memory, SegVec, usize_of, widen};
use everygraph_kernels::edge_map::{Source, one_segment, one_segment_mut};

use crate::graph::{Shape, column};
use crate::neighbors::EdgeRows;
use crate::{Cut, Direction, QueryError, Reader, Truncated, rows_of};

/// `common_neighbors(a, b)`: `neighbor`, `edges_a`, `edges_b`.
#[derive(Debug)]
pub struct Common {
    /// The common neighbours, in graph order.
    pub neighbor: SegVec<u32>,
    /// The events joining each to `a`, both directions.
    pub edges_a: SegVec<u64>,
    /// The events joining each to `b`, both directions.
    pub edges_b: SegVec<u64>,
    /// Whether, and how, the result was cut short.
    pub truncated: Option<Truncated>,
}

fn cut_at(limit: u64, rows: usize) -> Option<Truncated> {
    Some(Truncated {
        by: Cut::Limit,
        limit,
        rows: widen(rows),
        hop: None,
        total: None,
    })
}

impl<S: Source> Reader<'_, '_, S> {
    /// The neighbours that `a` and `b` share in the undirected projection, in graph
    /// order, at most `limit`; never `a` or `b` themselves. The shorter list is looked up in
    /// the longer one, so a hub costs no more than a search in its list for each neighbour of
    /// the other node, and where its list is decoded, that up to the last of them.
    ///
    /// # Errors
    ///
    /// [`QueryError::UnknownNode`], [`QueryError::Invalid`] for a `limit` of 0,
    /// [`QueryError::Unsupported`] on a directed graph without in-lists,
    /// [`QueryError::Budget`] before any read, [`QueryError::Lists`].
    pub fn common_neighbors(&mut self, a: u32, b: u32, limit: u64) -> Result<Common, QueryError> {
        let k = rows_of(limit)?;
        let g = self.graph;
        let (a, b) = (g.node(a)?, g.node(b)?);
        let direction = g.lists(Direction::Both)?;
        // The shorter list is looked up in the longer one.
        let (short, long, swapped) = if g.degree(b, direction) < g.degree(a, direction) {
            (b, a, true)
        } else {
            (a, b, false)
        };
        let few = g.degree(short, direction);
        let rows = u64::from(few).min(limit);
        // A neighbour of `short` (4 bytes), its events there and with `long` (8 + 8); a row has
        // the same.
        let state = 20 * (u64::from(few) + rows);
        let longest = u64::from(g.degree(long, direction));
        self.admit(state, direction, longest, u64::MAX)?;
        let memory = self.memory.clone();
        let mut near = column(&memory, usize_of(few))?;
        let mut events: SegVec<u64> = column(&memory, usize_of(few))?;
        self.gather(
            short,
            direction,
            usize::MAX,
            Shape::default(),
            |u, value| {
                // Neither of the two is a neighbour that they share.
                if u != a && u != b {
                    near.try_push(u)?;
                    events.try_push(value.edges)?;
                }
                Ok(())
            },
        )?;
        let near = one_segment(&near)?;
        let mut shared: SegVec<u64> = SegVec::new(&memory, "point query rows");
        shared.try_resize(near.len(), 0)?;
        self.search(long, direction, near, Shape::default(), |i, value| {
            shared[i] += value.edges;
            Ok(ControlFlow::Continue(()))
        })?;
        let rows = usize::try_from(rows).unwrap_or(usize::MAX);
        let mut out = Common {
            neighbor: column(&memory, rows)?,
            edges_a: column(&memory, rows)?,
            edges_b: column(&memory, rows)?,
            truncated: None,
        };
        for (i, &u) in near.iter().enumerate().filter(|&(i, _)| shared[i] > 0) {
            if out.neighbor.len() == k {
                out.truncated = cut_at(limit, k);
                break;
            }
            let (of_a, of_b) = if swapped {
                (shared[i], events[i])
            } else {
                (events[i], shared[i])
            };
            out.neighbor.try_push(u)?;
            out.edges_a.try_push(of_a)?;
            out.edges_b.try_push(of_b)?;
        }
        Ok(out)
    }

    /// The pairs with one end in `a` and the other in `b`: one row per pair, as stored
    /// on a directed graph (`source → target`), once with `source ≤ target` on an
    /// undirected one; a kept loop at `v` when `v` is in both sets. By `source`, then
    /// `target`, at most `limit`.
    ///
    /// # Errors
    ///
    /// [`QueryError::UnknownNode`], [`QueryError::Invalid`] for a `limit` of 0,
    /// [`QueryError::Budget`] before any read, [`QueryError::Lists`].
    pub fn edges_between(
        &mut self,
        a: &[u32],
        b: &[u32],
        limit: u64,
    ) -> Result<EdgeRows, QueryError> {
        let k = rows_of(limit)?;
        let g = self.graph;
        for &v in a.iter().chain(b) {
            g.node(v)?;
        }
        // The two sets, and the nodes of either.
        let given = widen(a.len() + b.len());
        let sets = 8 * given;
        let (mut rows, mut longest) = (0_u64, 0);
        for &v in a.iter().chain(b) {
            let d = g.degree(v, Direction::Out);
            rows = rows.saturating_add(u64::from(d).min(given));
            longest = longest.max(d);
        }
        let rows = rows.min(limit);
        let shape = g.shape();
        self.admit(
            sets + rows * shape.row_bytes(),
            Direction::Out,
            u64::from(longest),
            u64::MAX,
        )?;
        let memory = self.memory.clone();
        let either = sorted(&memory, a, b)?;
        let (a, b) = (sorted(&memory, a, &[])?, sorted(&memory, b, &[])?);
        let (a, b, either) = (one_segment(&a)?, one_segment(&b)?, one_segment(&either)?);
        let has = |set: &[u32], v: u32| set.binary_search(&v).is_ok();
        let mut out = EdgeRows::new(&memory, shape, usize::try_from(rows).unwrap_or(0))?;
        for &u in either {
            let others = match (has(a, u), has(b, u)) {
                (true, true) => either,
                (true, false) => b,
                _ => a,
            };
            // A pair of an undirected graph is in two lists: it is taken from its first node's.
            let from = match g.is_directed() {
                true => 0,
                false => others.partition_point(|&t| t < u),
            };
            let others = &others[from..];
            self.search(u, Direction::Out, others, shape, |i, value| {
                if out.len() == k {
                    out.truncated = cut_at(limit, k);
                    return Ok(ControlFlow::Break(()));
                }
                out.push(u, others[i], value)?;
                Ok(ControlFlow::Continue(()))
            })?;
            if out.truncated.is_some() {
                break;
            }
        }
        Ok(out)
    }
}

/// The nodes of `one` and of `other`, sorted, each once.
fn sorted(memory: &Memory, one: &[u32], other: &[u32]) -> Result<SegVec<u32>, QueryError> {
    let mut set = SegVec::new(memory, "point query sets");
    set.try_reserve(one.len() + other.len())?;
    set.try_extend_from_slice(one)?;
    set.try_extend_from_slice(other)?;
    let s = one_segment_mut(&mut set)?;
    s.sort_unstable();
    let mut len = 0;
    for i in 0..s.len() {
        if i == 0 || s[i] != s[len - 1] {
            s[len] = s[i];
            len += 1;
        }
    }
    set.truncate(len);
    Ok(set)
}
