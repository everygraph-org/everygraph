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
use super::short::{SHORT, fewest};
use super::stats::DegreeProfile;
use super::writer::list_bytes_bound;
use super::{EncodeError, ListError};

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

/// The most bytes that the lists of [`merge`] can take beyond those of the two adjacencies, `one`
/// being the degrees of either and every entry a node of the graph.
///
/// Say that the difference of two nodes takes at most `w` bytes, that a list has `x` entries in
/// `one` and `y` in the other, none of them 0, and that it is narrow where its entries take fewer
/// bytes than those of the other.
///
/// - **The union is long.** The gap before an entry is not longer than the one before it in its own
///   list, which takes no more bytes than the entry does in a short list. But the first entry of the
///   list that starts later becomes a gap from an entry of the other list, and can take `w` bytes
///   and not one. A long list has a control byte for each four entries that it starts, which a
///   short one of the two did not have: at most 4, or 8 if both are short.
/// - **The union is short,** with the bytes an entry of the wider list. Only the entries of the
///   narrow list grow, each by at most `w - 1`: `x` of them, or at most `15 - x`.
///
/// So a union grows by at most `w + 3` where `x` is above 15; else, as `max(x, 15 - x)` is 8 or more
/// and `w + 7` within `max(w, 2) - 1` times 8 and one, by `max(w, 2) - 1` times `max(x, 15 - x)` and
/// one. Lists of 8 to 15 entries and shorter ones are apart in the counts of the degrees.
#[must_use]
pub fn union_growth(one: &DegreeProfile) -> u64 {
    let width = width_among(one.nodes());
    let (lists, entries) = (one.bucket_lists(), one.bucket_entries());
    let (short, long) = lists[1..].split_at(4);
    let other: u64 = (1..4).map(|k| widen(SHORT) * lists[k] - entries[k]).sum();
    (width.max(2) - 1) * (other + entries[4])
        + short.iter().sum::<u64>()
        + (width + 3) * long.iter().sum::<u64>()
}

/// The most bytes of data that [`merge`] makes of two adjacencies of `nodes` nodes, with `entries`
/// entries and `data_bytes` bytes of data in both together; `growth` is their [`union_growth`].
/// Every entry is a node of the graph.
#[must_use]
pub fn merge_bytes_bound(nodes: u32, entries: u64, data_bytes: u64, growth: u64) -> u64 {
    let narrow = (4 - width_among(nodes)).saturating_mul(entries);
    let by_entries = list_bytes_bound(entries).saturating_sub(narrow);
    data_bytes.saturating_add(growth).min(by_entries)
}

/// The most bytes that the difference of two of `nodes` nodes takes, with its sign.
fn width_among(nodes: u32) -> u64 {
    widen(fewest(0, 0, nodes.saturating_sub(1)))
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
