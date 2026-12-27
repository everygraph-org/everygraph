// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Weakly connected components: `ConnectIt`'s sampling and union-find finish
//! (Dhulipala, Hong and Shun, VLDB 2021), and the numbering of components that results
//! show (`docs/api-sketch.md` § 2.12).
//!
//! **Sampling** (k-out, hybrid). Each node is joined to its first neighbour and to one
//! neighbour drawn by a counter-based hash of the node from the first
//! [`PREFIX`](crate::edge_map::PREFIX) entries of its list, so that a compressed list is
//! decoded no further, and the forest is flattened. The most frequent label among 1,024
//! drawn nodes is then the giant component. First neighbours alone ("kout-afforest",
//! the lab's Afforest) fail on graphs whose lists are in a locally clustered order, as a
//! community order makes them: the first neighbour is then in the node's own cluster
//! (`ConnectIt` § 5.2; `docs/research/sota-kernels.md`, challenge 6). Sampling is
//! skipped when there are fewer than three entries per node.
//!
//! **Finish** (UF-Rem-CAS with splicing). Every list is joined, except, on a symmetric
//! graph, the lists of the giant component's nodes: an edge from the giant component to
//! another node is in the other node's list too.
//!
//! **Labels.** A parent is never larger than its child, so a root is the smallest node of
//! its tree, and after the final flattening every node holds the smallest node of its
//! component, whatever order the joins land in (DESIGN D14). The sampling changes only
//! the work.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use everygraph_core::rng::{Purpose, below, draw};
use everygraph_core::{Memory, MemoryKind, NodeArray, par};

use crate::edge_map::{EdgeMap, Error, Node, NodeCells, Source, ix, one_segment, one_segment_mut};

pub(crate) mod entry;
pub(crate) use entry::ENTRY;

/// Nodes per task of the passes outside the drivers.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// The seed of the sampling's draws. Labels do not depend on it.
const SEED: u64 = 0;

/// How [`wcc`] reads the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WccOptions {
    /// Every list holds the node's neighbours in both directions (an undirected graph, or
    /// the undirected projection of a directed one). If false, the lists are out-lists of
    /// a directed graph and every list is read in the finish.
    pub symmetric: bool,
    /// Sample before the finish: a second read of the lists, which spares the finish
    /// those of the giant component only on symmetric lists that have one. False reads
    /// each list once.
    pub sample: bool,
}

impl Default for WccOptions {
    /// Symmetric lists, each read once.
    fn default() -> Self {
        Self {
            symmetric: true,
            sample: false,
        }
    }
}

/// The most frequent label among 1,024 drawn nodes; of equally frequent ones the
/// smallest.
fn giant<'g, S: Source>(plan: &EdgeMap<'_, 'g, S>, parent: &NodeCells<'g>) -> Option<Node<'g>> {
    let n = u64::from(plan.nodes());
    let mut labels: Vec<Node<'g>> = (0..1024)
        .filter_map(|i| {
            let v = u32::try_from(below(
                draw(SEED, Purpose::COMPONENTS_GIANT, [i, 0, 0, 0]),
                n,
            ))
            .ok()?;
            Some(parent.load(plan.node(v)?, Relaxed))
        })
        .collect();
    labels.sort_unstable();
    labels
        .chunk_by(|a, b| a == b)
        .max_by_key(|run| (run.len(), std::cmp::Reverse(run[0])))
        .map(|run| run[0])
}

/// Weakly connected components: `labels[v]` is the smallest node of the component of
/// `v`. Returned as the atomics they were computed in, one parent per node.
///
/// Lists may hold the node itself (a kept loop), which joins nothing.
///
/// # Errors
///
/// From the plan's source, or the labels do not fit in the budget.
pub fn wcc<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    options: WccOptions,
) -> Result<NodeArray<AtomicU32>, Error> {
    let parent = plan.node_cells(memory)?;
    let mut skip = None;
    if options.sample && plan.source().entries() >= 3 * u64::from(plan.nodes()) {
        plan.scan_until(
            (),
            |_| true,
            |(): &mut (), (), _, row| {
                let (u, list) = (row.node, row.list);
                if let Some(&first) = list.first() {
                    parent.unite(u, first);
                }
                if let Some(rest) = list.len().checked_sub(1).filter(|&r| r > 0) {
                    let at = below(
                        draw(SEED, Purpose::COMPONENTS_NEIGHBOUR, [u.get(), 0, 0, 0]),
                        rest as u64,
                    );
                    parent.unite(u, list[1 + ix(at)]);
                }
                ControlFlow::Break(())
            },
        )?;
        parent.flatten();
        if options.symmetric {
            skip = giant(plan, &parent);
        }
    }
    plan.scan(
        (),
        |u| skip.is_none_or(|g| parent.load(u, Relaxed) != g),
        |(): &mut (), (), _, row, _| {
            for &v in row.list {
                parent.unite(row.node, v);
            }
        },
    )?;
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
/// It holds the sizes by node and the numbers, 4 bytes a node each: the roots in order,
/// then the count of components of each size, are written in the numbers' array before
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
/// Never: sizes and numbers are counted before they are used as positions.
pub fn number(labels: &NodeArray<AtomicU32>, memory: &Memory) -> Result<Numbered, Error> {
    let labels = one_segment(labels)?;
    let n = labels.len();
    let invalid = Error::Invalid("component labels: not the smallest node of each component");
    let label = |v: usize| ix(labels[v].load(Relaxed).into());
    let bad = par::map_ranges(n, GRAIN, |r| {
        r.into_iter()
            .any(|v| label(v) > v || label(label(v)) != label(v))
    });
    if bad.into_iter().any(|b| b) {
        return Err(invalid);
    }
    // Sizes, by root. Runs of equal labels are added at once, so the giant component's
    // counter is not taken once per node.
    let size = NodeArray::try_from_fn(memory, "component sizes by node", n, |_| AtomicU32::new(0))?;
    let size = one_segment(&size)?;
    par::for_each_range(n, GRAIN, |r| {
        let mut run = (usize::MAX, 0);
        for v in r {
            let l = label(v);
            if l != run.0 {
                if run.1 > 0 {
                    size[run.0].fetch_add(run.1, Relaxed);
                }
                run = (l, 0);
            }
            run.1 += 1;
        }
        if run.1 > 0 {
            size[run.0].fetch_add(run.1, Relaxed);
        }
    });
    let mut component = NodeArray::try_from_fn(memory, "component numbers", n, |_| 0_u32)?;
    let numbers = one_segment_mut(&mut component)?;
    // The roots in order, found in parallel: the roots of each range of `GRAIN` nodes are
    // counted, then written in place.
    let is_root = |v: usize| label(v) == v;
    let ranges = n.div_ceil(GRAIN.get());
    let _by_range = memory.reserve(
        "component roots by range",
        MemoryKind::Anonymous,
        (2 * ranges + 1) as u64 * size_of::<usize>() as u64,
    )?;
    let counts = par::map_ranges(n, GRAIN, |r| r.filter(|&v| is_root(v)).count());
    let mut end = 0;
    let offsets: Vec<usize> = (0..=ranges)
        .map(|i| {
            let at = end;
            end += counts.get(i).copied().unwrap_or(0);
            at
        })
        .collect();
    let count = offsets[ranges];
    let (roots, by_size) = numbers.split_at_mut(count);
    par::for_each_range_mut(&mut *roots, &offsets, NonZeroUsize::MIN, |i, out| {
        let first = i * GRAIN.get();
        let nodes = (first..n.min(first + GRAIN.get())).filter(|&v| is_root(v));
        for (slot, v) in out.iter_mut().zip(nodes) {
            *slot = u32::try_from(v).expect("a node id");
        }
    });
    // Rank by decreasing size, then by root: the components of size `s` start after all
    // larger ones, and take their numbers in root order. The count of size `s ≥ 2` is at
    // `by_size[s − 2]`, which has room: a graph of `c` components has none above
    // `n + 1 − c` nodes. The components of one node come last.
    let size_of = |v: u32| size[ix(v.into())].load(Relaxed);
    let largest = par::watched(&*roots)
        .map(|&v| size_of(v))
        .max()
        .unwrap_or(0);
    let by_size = &mut by_size[..ix(largest.saturating_sub(1).into())];
    for &v in par::watched(&*roots) {
        if let Some(s) = size_of(v).checked_sub(2) {
            by_size[ix(s.into())] += 1;
        }
    }
    let mut above = larger(by_size);
    for &v in par::watched(&*roots) {
        let next = match size_of(v).checked_sub(2) {
            Some(s) => &mut by_size[ix(s.into())],
            None => &mut above,
        };
        size[ix(v.into())].store(*next, Relaxed);
        *next += 1;
    }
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

/// Makes of the number of components of each size, from the smallest, the number of all
/// those that are larger; returns the sum.
fn larger(by_size: &mut [u32]) -> u32 {
    let mut above = 0;
    // In blocks: to count each size in `par::watched` would cost more than to add it.
    for block in by_size.rchunks_mut(GRAIN.get()) {
        par::worked(block.len() as u64);
        for here in block.iter_mut().rev() {
            (*here, above) = (above, above + *here);
        }
    }
    above
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::par::{Stopped, Watch};

    use super::*;

    /// The sizes are one loop on one thread, as long as the largest component: asked to
    /// stop, it ends within 2^17 of them. Kills a loop that does not look at the stop.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn a_stop_ends_the_sum_of_the_sizes() {
        let mut by_size: Vec<u32> = (0..1 << 18).map(|_| 1).collect();
        let watch = Arc::new(Watch::default());
        let out = par::with_threads_until(NonZeroUsize::MIN, &watch, || {
            watch.stop();
            larger(&mut by_size)
        });
        assert_eq!(out, Ok(Err(Stopped)));
        assert!(by_size[..1 << 17].iter().all(|&count| count == 1));
        assert_eq!(larger(&mut [1, 0, 2, 5]), 8);
    }
}
