// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The union of two adjacencies over the same nodes, list by list: the undirected
//! projection of a directed graph, from its out- and in-adjacency
//! (`docs/spec/graph-semantics.md`, "undirected projection").

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{
    InsufficientBudget, Memory, MemoryKind, NodeId, Reservation, index as to_usize, par, widen,
};

use super::encode::{Encoded, encode_lists};
use super::reader::Adjacency;
use crate::adjacency::{EncodeError, ListError};

/// Nodes per task of [`union_degrees`].
const GRAIN: usize = 1 << 12;
/// Entries read before a task tells of them: the lists of its nodes can be of any length.
const TOLD: u64 = 1 << 16;

const PURPOSE: &str = "merged adjacency";

fn refused(e: InsufficientBudget) -> EncodeError {
    EncodeError::Budget(e)
}

fn failed(e: ListError) -> EncodeError {
    match e {
        ListError::Decode(e) => EncodeError::Decode(e),
        ListError::Budget(e) => EncodeError::Budget(e),
        ListError::OutOfMemory { bytes } => EncodeError::OutOfMemory { bytes },
    }
}

/// The adjacency whose list of `v` is the union of the lists of `v` in `a` and in `b`,
/// encoded in memory, with the reservation that holds its data. Two passes in parallel, each
/// decoding both lists of every node: the index, then the data in its place. Everything it holds
/// is reserved against `memory`: the index, the data, and each task's three lists.
///
/// # Errors
///
/// [`EncodeError::Offsets`] when the two do not have the same nodes;
/// [`EncodeError::Decode`] for lists that do not decode; [`EncodeError::NotIncreasing`]
/// for a list that does not increase; [`EncodeError::Budget`] when something does not fit
/// the budget of `memory`, [`EncodeError::OutOfMemory`] when it cannot be allocated.
///
/// # Panics
///
/// If `a` or `b` is a [`window`](Adjacency::window) of some of the nodes.
pub fn merge(
    a: &Adjacency<'_>,
    b: &Adjacency<'_>,
    memory: &Memory,
) -> Result<(Encoded, Reservation), EncodeError> {
    let nodes = same_nodes(a, b)?;
    encode_lists(nodes, memory, &|nodes, push| {
        unions(a, b, nodes, memory, |_, _, list| push(list))
    })
}

/// The degree of each node in the union of `a` and `b`, a node's own entry counted
/// twice: the `degree` of a directed graph, from its out- and in-adjacency
/// (`docs/spec/graph-semantics.md` § 3), without building the union. `degrees` has one
/// slot per node.
///
/// # Errors
///
/// As [`merge`], but for the result's memory, which the caller holds.
///
/// # Panics
///
/// If `degrees` does not have one slot per node, or `a` or `b` is a window.
pub fn union_degrees(
    a: &Adjacency<'_>,
    b: &Adjacency<'_>,
    memory: &Memory,
    degrees: &mut [u32],
) -> Result<(), EncodeError> {
    let n = same_nodes(a, b)?;
    assert_eq!(degrees.len(), n, "one degree per node");
    each_chunk(degrees, |first, chunk| {
        unions(a, b, first, memory, |i, v, list| {
            let own = u32::from(list.binary_search(&v).is_ok());
            chunk[i] = u32::try_from(list.len())
                .ok()
                .and_then(|d| d.checked_add(own))
                .ok_or(EncodeError::Offsets("a degree of 2^32 or more"))?;
            Ok(())
        })
    })
}

fn same_nodes(a: &Adjacency<'_>, b: &Adjacency<'_>) -> Result<usize, EncodeError> {
    let nodes = a.index().nodes();
    if b.index().nodes() != nodes {
        return Err(EncodeError::Offsets("the two adjacencies differ in nodes"));
    }
    assert!(
        a.nodes() == (0..nodes) && b.nodes() == (0..nodes),
        "merge of a window"
    );
    Ok(to_usize(u64::from(nodes)))
}

/// Calls `f(start, chunk)` for chunks of [`GRAIN`] slots of `slots` in parallel, slot
/// `i` of a chunk being node `start + i`; the first error in node order.
fn each_chunk<T: Send>(
    slots: &mut [T],
    f: impl Fn(Range<usize>, &mut [T]) -> Result<(), EncodeError> + Sync,
) -> Result<(), EncodeError> {
    let chunks = slots.len().div_ceil(GRAIN);
    let mut results: Vec<Result<(), EncodeError>> = (0..chunks).map(|_| Ok(())).collect();
    let mut jobs: Vec<_> = slots.chunks_mut(GRAIN).zip(results.iter_mut()).collect();
    par::for_each_chunk_mut(&mut jobs, NonZeroUsize::MIN, |k, job| {
        let (chunk, result) = &mut job[0];
        let start = k * GRAIN;
        **result = f(start..start + chunk.len(), chunk);
    });
    results.into_iter().collect()
}

/// Calls `f(i, v, union)` for the `i`-th node `v` of `nodes`, with the sorted union of
/// its lists in `a` and `b`. The three lists are held under `memory`, and their entries
/// are told as read (`par::advance`).
fn unions(
    a: &Adjacency<'_>,
    b: &Adjacency<'_>,
    nodes: Range<usize>,
    memory: &Memory,
    mut f: impl FnMut(usize, u32, &[u32]) -> Result<(), EncodeError>,
) -> Result<(), EncodeError> {
    let empty = || Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    let (mut held, mut held_x, mut held_y) = (empty(), empty(), empty());
    let (mut x, mut y, mut union) = (Vec::new(), Vec::new(), Vec::new());
    let mut read = 0;
    for (i, v) in nodes.enumerate() {
        let id = NodeId::new(u32::try_from(v).expect("a node of an index"));
        let xa = a.neighbors(id, &mut x, &mut held_x).map_err(failed)?;
        let yb = b.neighbors(id, &mut y, &mut held_y).map_err(failed)?;
        let most = xa.len() + yb.len();
        let need = (most * size_of::<u32>()) as u64;
        if need > held.bytes() {
            held.try_resize(need).map_err(refused)?;
        }
        if union.capacity() < most {
            // The old buffer goes before the larger one comes: the reservation holds one.
            union = Vec::new();
        }
        union.clear();
        union.reserve_exact(most);
        let (mut p, mut q) = (0, 0);
        while p < xa.len() || q < yb.len() {
            let next = match (xa.get(p), yb.get(q)) {
                (Some(&s), Some(&t)) if s == t => {
                    (p, q) = (p + 1, q + 1);
                    s
                }
                (Some(&s), Some(&t)) if s < t => {
                    p += 1;
                    s
                }
                (Some(&s), None) => {
                    p += 1;
                    s
                }
                (_, Some(&t)) => {
                    q += 1;
                    t
                }
                (None, None) => unreachable!("the loop runs while a list has entries"),
            };
            union.push(next);
        }
        f(i, id.get(), &union)?;
        read += widen(most);
        if read >= TOLD {
            par::advance(std::mem::take(&mut read));
        }
    }
    par::advance(read);
    Ok(())
}
