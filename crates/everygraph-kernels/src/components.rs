// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Weakly connected components, and the numbering of components that results show
//! (`docs/api-sketch.md` § 2.12).
//!
//! **One pass.** Every list is joined into a union-find (UF-Rem-CAS with splicing, the
//! finish of `ConnectIt`: Dhulipala, Hong and Shun, VLDB 2021).
//!
//! **A list ends in the giant component.** On a symmetric graph the pass leaves a list when
//! its node is in the tree of the hub, a node of high degree. Each edge that it does not
//! join is between two nodes of that tree: an edge from the giant component to another node
//! is in the other node's list too, and that list is read whole or ends in the tree. Most
//! nodes then read one or two entries. The label propagation of Thrifty and `FastCC` ends its
//! lists so (Koohi Esfahani, Kilpatrick and Vandierendonck, CLUSTER 2021 and ICPE 2022).
//! Afforest and `ConnectIt` find the giant component in a pass of its own, from a few
//! neighbours of each node: that reads the lists up to twice, and finds little where the
//! neighbours that it takes are in the node's own cluster (`docs/FINDINGS.md`,
//! "Components, strong components and triangles").
//!
//! **Labels.** A parent is never larger than its child, so a root is the smallest node of
//! its tree, and after the final flattening every node holds the smallest node of its
//! component, whatever order the joins land in (ADR 0014). The hub changes only the work.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use everygraph_core::rng::{Purpose, below, draw};
use everygraph_core::{Memory, NodeArray, par};

use crate::by_key;
use crate::edge_map::{EdgeMap, Error, Node, Source, all, ix, one_segment, one_segment_mut};

pub(crate) mod entry;
pub(crate) use entry::ENTRY;

/// Nodes per task of the passes outside the drivers.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// The nodes drawn for the hub. No value can harm: the draws are a few reads of the index,
/// and a hub outside the giant component costs one pass that reads each list whole, or, in the
/// strong components, one round more. All 1,024 draws miss a component of a hundredth of the
/// nodes once in 30,000 graphs.
const DRAWN: u32 = 1024;

/// The seed of the draws. Labels do not depend on it.
const SEED: u64 = 0;

/// The node of the highest `degree` among [`DRAWN`] drawn nodes, if one is above 0; of
/// equals, the first drawn. It is in the giant component of a graph that has one, unless
/// that is small.
pub(crate) fn hub<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    degree: impl Fn(Node<'g>) -> u64,
) -> Option<Node<'g>> {
    let n = u64::from(plan.nodes());
    (0..DRAWN)
        .filter_map(|i| {
            let v = below(draw(SEED, Purpose::COMPONENTS_HUB, [i, 0, 0, 0]), n);
            let v = plan.node(u32::try_from(v).ok()?)?;
            Some((degree(v), v)).filter(|&(degree, _)| degree > 0)
        })
        .min_by_key(|&(degree, _)| Reverse(degree))
        .map(|(_, v)| v)
}

/// Weakly connected components: `labels[v]` is the smallest node of the component of
/// `v`. Returned as the atomics they were computed in, one parent per node. `symmetric`
/// says that every list holds the node's neighbours in both directions (an undirected graph,
/// or the undirected projection of a directed one); else the lists are those of one direction
/// of a directed graph.
///
/// Lists may hold the node itself (a kept loop), which joins nothing.
///
/// # Errors
///
/// From the plan's source, or the labels do not fit in the budget.
pub fn wcc<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    symmetric: bool,
) -> Result<NodeArray<AtomicU32>, Error> {
    let parent = plan.node_cells(memory)?;
    let hub = if symmetric {
        hub(plan, |v| plan.degree(v).into())
    } else {
        None
    };
    plan.scan((), all, |(): &mut (), (), _, row, _| {
        let v = row.node;
        // The hub's own list is read whole. The labels do not need it: its many neighbours
        // join its tree at once, and their lists then end early.
        let giant = hub.filter(|&h| h != v).map(|h| parent.load(h, Relaxed));
        for &u in row.list {
            parent.unite(v, u);
            if giant == Some(parent.load(v, Relaxed)) {
                break;
            }
        }
    })?;
    parent.flatten();
    Ok(parent.into_ids())
}

/// Components numbered as results show them.
#[derive(Debug)]
pub struct Numbered {
    /// The number of each node's component: 0 for the largest; of two of equal size,
    /// the one with the earlier node comes first (`docs/api-sketch.md` § 2.12).
    pub component: NodeArray<u32>,
    /// The number of components.
    pub components: u64,
    /// The nodes of the largest.
    pub largest: u64,
}

/// Numbers the components of `labels`, where `labels[v]` is the smallest node of the
/// component of `v` (as [`wcc`] gives them).
///
/// It holds the sizes by node and the numbers, 4 bytes a node each, and the table of the
/// sort that puts the roots in order. The roots are written in the numbers' array before
/// the numbers replace them.
///
/// # Errors
///
/// [`Error::Invalid`] if a label is not the smallest node of a component that holds
/// itself; [`Error::Memory`] if the result does not fit in the budget;
/// [`Error::Invalid`] for labels in more than one segment (on wasm32, above 1 GiB).
///
/// # Panics
///
/// Never: the roots are counted before they are sorted.
pub fn number(labels: &NodeArray<AtomicU32>, memory: &Memory) -> Result<Numbered, Error> {
    let labels = one_segment(labels)?;
    let n = labels.len();
    let invalid = Error::Invalid("component labels: not the smallest node of each component");
    let label = |v: usize| ix(labels[v].load(Relaxed).into());
    // Sizes, by root, and the number of roots. Runs of equal labels are checked and added at
    // once, so the giant component's counter is not taken once per node.
    let size = NodeArray::try_from_fn(memory, "component sizes by node", n, |_| AtomicU32::new(0))?;
    let size = one_segment(&size)?;
    let roots = par::map_ranges(n, GRAIN, |r| {
        let (mut roots, mut root, mut run) = (0, usize::MAX, 0);
        for v in r {
            let l = label(v);
            if l != root {
                if l > v || label(l) != l {
                    return None;
                }
                if run > 0 {
                    size[root].fetch_add(run, Relaxed);
                }
                (root, run) = (l, 0);
            }
            run += 1;
            roots += usize::from(l == v);
        }
        size[root].fetch_add(run, Relaxed);
        Some(roots)
    });
    let Some(count) = roots.into_iter().sum::<Option<usize>>() else {
        return Err(invalid);
    };
    let mut component = NodeArray::try_from_fn(memory, "component numbers", n, |_| 0_u32)?;
    let numbers = one_segment_mut(&mut component)?;
    // The roots by decreasing size, then id. The sizes with a key of their own are the lower
    // ones, which many components have; the others, of the first key, are sorted after.
    let roots = &mut numbers[..count];
    let nodes = u32::try_from(n).map_err(|_| invalid)?;
    let size_of = |v: u32| size[ix(v.into())].load(Relaxed);
    let last = by_key::last_key(u32::try_from(count).unwrap_or(nodes));
    let key =
        |v: u32| (labels[ix(v.into())].load(Relaxed) == v).then(|| last - size_of(v).min(last));
    let starts = by_key::sort(memory, "component roots by size", nodes, key, roots)?;
    roots[..starts[1]].sort_unstable_by_key(|&v| (Reverse(size_of(v)), v));
    let largest = roots.first().map_or(0, |&v| size_of(v));
    par::for_each_range(count, GRAIN, |numbers| {
        for (number, &v) in (0..nodes).skip(numbers.start).zip(&roots[numbers]) {
            size[ix(v.into())].store(number, Relaxed);
        }
    });
    par::for_each_chunk_mut(numbers, GRAIN, |first, chunk| {
        for (i, x) in chunk.iter_mut().enumerate() {
            *x = size[label(first + i)].load(Relaxed);
        }
    });
    Ok(Numbered {
        component,
        components: count as u64,
        largest: largest.into(),
    })
}
