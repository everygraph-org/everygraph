// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`build`]: the discs of the regions from the sibling graph, then the places of the
//! nodes from the pairs inside their leaves.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSource, Memory, NodeArray, ScratchPool, index, par};
use everygraph_format::adjacency::AdjacencyEvents;
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Settings, Source};

use super::plan::{Plan, SIBLING_BATCH, cells};
use super::{Disc, invalid, place};
use crate::array::{array, whole, whole_mut};

/// The regions of one task, about, and the nodes of its leaves.
const TASK_REGIONS: usize = 1 << 10;
const TASK_NODES: usize = 1 << 14;
/// Lists of the sibling graph that a reader decodes in one call.
const LISTS: u32 = 64;

/// A layout: the disc of every region in its parent's unit disc, and the place of every
/// node in its leaf's. The nodes of a leaf have one radius.
#[derive(Debug)]
pub struct Layout {
    /// The disc of each region; the root's is the unit disc.
    pub(super) discs: NodeArray<Disc>,
    /// The radius of the nodes of each leaf, 0 for a region that is not one.
    pub(super) radius: NodeArray<f32>,
    /// The centre of each node, in the order of the leaves.
    pub(super) places: NodeArray<[f32; 2]>,
    /// Where `places` holds each node.
    pub(super) position: NodeArray<u32>,
}

impl Layout {
    /// The discs of the regions, in their order.
    #[must_use]
    pub fn discs(&self) -> &NodeArray<Disc> {
        &self.discs
    }

    /// The disc of `node`, a node of the leaf `leaf`, in the leaf's unit disc.
    #[must_use]
    pub fn node(&self, node: u32, leaf: u32) -> Disc {
        let [x, y] = self.places[self.position[node as usize] as usize];
        [x, y, self.radius[leaf as usize]]
    }
}

/// Lays out `tree`, the map tree of the graph `source`, within `plan`: made for the same
/// tree with what `memory` has left now, and run on the threads it counts at most.
/// `settings` are the source's. The direction of a pair is ignored, as the map tree ignores
/// it: a pair counts when one of its nodes has the other in its list, so the lists of one
/// direction give the layout of both.
///
/// # Errors
///
/// [`HierarchyError::Invalid`] for a stored tree that breaks its rules or is of another
/// graph, a region without nodes before any region is placed; the errors of the source, the
/// file and the budget.
pub fn build<S: ByteSource + Sync, G: Source>(
    tree: &StoredMap<'_, S>,
    source: &G,
    memory: &Memory,
    settings: Settings,
    plan: &Plan,
) -> Result<Layout, HierarchyError> {
    if tree.nodes() != source.nodes() {
        return Err(invalid("a map tree of another graph"));
    }
    let first = first_children(tree, memory)?;
    let len = index(place::scratch(plan.widest as usize));
    let room = ScratchPool::try_new(memory, "layout room", plan.workers, len, 0.0)?;
    let discs = regions(tree, memory, whole(&first), &room, plan.window)?;
    let leaves = Leaves::of(tree, memory, whole(&first))?;
    drop(first);
    let r = tree.regions() as usize;
    let mut out = Layout {
        discs,
        radius: array(memory, "layout radii", r, |_| 0.0)?,
        places: array(memory, "layout places", leaves.leaf.len(), |_| [0.0; 2])?,
        position: leaves.positions(memory)?,
    };
    let mut from = 0;
    while from < r {
        let batch = from..leaves.batch(from, plan.pairs);
        let inside = leaves.pairs(source, memory, settings, whole(&out.position), &batch)?;
        nodes(&leaves, &inside, &batch, &mut out, &room)?;
        from = batch.end;
    }
    Ok(out)
}

/// The first child of each region, and past the last region the end: the children of `p`
/// are `first[p]..first[p + 1]`. A child without nodes would have a disc without area.
fn first_children<S: ByteSource>(
    tree: &StoredMap<'_, S>,
    memory: &Memory,
) -> Result<NodeArray<u32>, HierarchyError> {
    let mut first = array(memory, "layout tree", tree.regions() as usize + 1, |_| 1)?;
    let of = whole_mut(&mut first);
    let mut empty = false;
    tree.each_region(|x, nodes, children| {
        empty |= x > 0 && nodes == 0;
        of[x as usize + 1] = of[x as usize] + children;
    })?;
    if empty {
        return Err(invalid("a map tree with a region without nodes"));
    }
    Ok(first)
}

/// The work of one task: a range of regions and its part of the outputs.
struct Task<'a, A, B> {
    regions: Range<usize>,
    a: &'a mut [A],
    b: &'a mut [B],
    result: Result<(), HierarchyError>,
}

/// Cuts `regions` into tasks where `weight` says that one has enough, each with the parts
/// of `a` and `b` that hold `rows(x)` for its regions, and runs `f` on each in parallel.
fn tasks<A: Send, B: Send>(
    regions: Range<usize>,
    (mut a, mut b): (&mut [A], &mut [B]),
    rows: impl Fn(usize) -> (usize, usize),
    f: impl Fn(Range<usize>, &mut [A], &mut [B]) -> Result<(), HierarchyError> + Sync,
) -> Result<(), HierarchyError> {
    let mut tasks = Vec::new();
    let (mut from, mut sizes) = (regions.start, (0, 0));
    for x in regions.clone() {
        let more = rows(x);
        sizes = (sizes.0 + more.0, sizes.1 + more.1);
        let full = x + 1 - from == TASK_REGIONS || sizes.0 >= TASK_NODES;
        if full || x + 1 == regions.end {
            let (mine, rest) = std::mem::take(&mut a).split_at_mut(sizes.0);
            let (yours, others) = std::mem::take(&mut b).split_at_mut(sizes.1);
            (a, b) = (rest, others);
            tasks.push(Task {
                regions: from..x + 1,
                a: mine,
                b: yours,
                result: Ok(()),
            });
            (from, sizes) = (x + 1, (0, 0));
        }
    }
    par::for_each_chunk_mut(&mut tasks, NonZeroUsize::MIN, |_, chunk| {
        for t in chunk {
            t.result = f(t.regions.clone(), t.a, t.b);
        }
    });
    tasks.into_iter().try_for_each(|t| t.result)
}

/// The disc of every region in its parent's, from the sibling graph.
fn regions<S: ByteSource + Sync>(
    tree: &StoredMap<'_, S>,
    memory: &Memory,
    first: &[u32],
    room: &ScratchPool<f64>,
    window: usize,
) -> Result<NodeArray<Disc>, HierarchyError> {
    let table = tree.table(memory)?;
    let (sizes, volumes) = (whole(&table.nodes), whole(&table.volume));
    let mut discs = array(memory, "layout discs", sizes.len(), |_| [0.0, 0.0, 1.0])?;
    tree.read_siblings(memory, window, |lists, weights| {
        let children = |p: usize| ((first[p + 1] - first[p]) as usize, 0);
        let out = &mut whole_mut(&mut discs)[1..];
        tasks(
            0..sizes.len(),
            (out, &mut [()]),
            children,
            |range, out, _| {
                let mut reader = lists.reader(memory, SIBLING_BATCH, LISTS as usize)?;
                room.with(|room| {
                    let mut out = out;
                    for p in range {
                        let children = first[p]..first[p + 1];
                        let k = children.len();
                        if k == 0 {
                            continue;
                        }
                        let (mine, rest) = std::mem::take(&mut out).split_at_mut(k);
                        out = rest;
                        let used = &mut room[..index(place::scratch(k))];
                        let size = |i| f64::from(sizes[children.start as usize + i]);
                        let linked =
                            links(lists, weights, &mut reader, children.clone(), volumes, used);
                        if linked.is_ok() {
                            let placed = place::place(k, size, used);
                            for (i, disc) in mine.iter_mut().enumerate() {
                                *disc = placed.disc(i);
                            }
                        }
                        used.fill(0.0);
                        linked?;
                    }
                    Ok(())
                })?
            },
        )
    })?;
    Ok(discs)
}

/// The strength of the link between each two of `children`, the pairs of nodes between
/// them over the root of the product of their volumes, into the first numbers of `links`.
fn links(
    lists: &Compressed<'_>,
    weights: Option<&AdjacencyEvents<'_>>,
    reader: &mut <Compressed<'_> as Source>::Reader,
    children: Range<u32>,
    volumes: &[u64],
    links: &mut [f64],
) -> Result<(), HierarchyError> {
    let k = children.len();
    let mut broken = None;
    #[allow(clippy::cast_precision_loss)]
    let volume = |x: u32| volumes[x as usize] as f64;
    for from in children.clone().step_by(LISTS as usize) {
        let some = from..children.end.min(from.saturating_add(LISTS));
        lists.scan(
            reader,
            some,
            |_| true,
            |a, entry, list| {
                let mut counted = match weights.map(|w| w.multiplicities_from(entry)) {
                    Some(Ok(counted)) => Some(counted),
                    Some(Err(e)) => {
                        broken = Some(HierarchyError::from(e));
                        return;
                    }
                    None => None,
                };
                for &b in list {
                    let weight = match &mut counted {
                        Some(counted) => counted.next().unwrap_or(0),
                        None => 1,
                    };
                    if !children.contains(&b) {
                        broken = Some(invalid("a pair of the sibling graph that are no siblings"));
                        return;
                    }
                    let volumes = volume(a) * volume(b);
                    if volumes <= 0.0 {
                        broken = Some(invalid("a pair of a region whose volume is 0"));
                        return;
                    }
                    #[allow(clippy::cast_precision_loss)]
                    let link = weight as f64 / volumes.sqrt();
                    links[(a - children.start) as usize * k + (b - children.start) as usize] = link;
                }
            },
        )?;
    }
    broken.map_or(Ok(()), Err)
}

/// The leaves of the tree, and their nodes in the order of the leaves.
struct Leaves {
    /// The leaf of each node.
    leaf: NodeArray<u32>,
    /// The position of the first node of each region, a region that is no leaf having
    /// none, and past the last region the nodes.
    start: NodeArray<u32>,
    /// The cells of the leaves before each region.
    cells: NodeArray<u64>,
}

impl Leaves {
    fn of<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
        first: &[u32],
    ) -> Result<Self, HierarchyError> {
        let r = tree.regions() as usize;
        let mut start = array(memory, "layout leaves", r + 1, |_| 0_u32)?;
        let mut cell = array(memory, "layout leaves", r + 1, |_| 0_u64)?;
        let (starts, ends) = (whole_mut(&mut start), whole_mut(&mut cell));
        let mut over = false;
        tree.each_region(|x, nodes, children| {
            let x = x as usize;
            let nodes = if children == 0 { nodes } else { 0 };
            let end = starts[x].checked_add(nodes);
            over |= end.is_none();
            starts[x + 1] = end.unwrap_or(0);
            ends[x + 1] = ends[x] + cells(nodes);
        })?;
        let leaf = tree.membership(memory)?;
        let empty = |l: &u32| first[*l as usize] != first[*l as usize + 1];
        if over || starts[r] as usize != leaf.len() || leaf.iter().any(empty) {
            return Err(invalid("a map tree whose leaves do not hold its nodes"));
        }
        Ok(Self {
            leaf,
            start,
            cells: cell,
        })
    }

    /// The nodes of region `x`: none when it is no leaf.
    fn nodes(&self, x: usize) -> Range<usize> {
        self.start[x] as usize..self.start[x + 1] as usize
    }

    /// The position of each node: those of a leaf are together, in the order of their ids.
    fn positions(&self, memory: &Memory) -> Result<NodeArray<u32>, HierarchyError> {
        let r = self.start.len() - 1;
        let mut next = array(memory, "layout leaves", r, |x| self.start[x])?;
        let next = whole_mut(&mut next);
        let mut position = array(memory, "layout positions", self.leaf.len(), |_| 0_u32)?;
        for (at, &l) in whole_mut(&mut position).iter_mut().zip(whole(&self.leaf)) {
            let to = &mut next[l as usize];
            if *to == self.start[l as usize + 1] {
                return Err(invalid(
                    "a leaf of the map tree holds more nodes than it says",
                ));
            }
            *at = *to;
            *to += 1;
        }
        Ok(position)
    }

    /// The end of the batch of regions that starts at `from`, whose cells take `bytes` at
    /// most; at least one region.
    fn batch(&self, from: usize, bytes: u64) -> usize {
        let most = self.cells[from] + bytes / 8;
        let after = whole(&self.cells)[from + 1..].partition_point(|&c| c <= most);
        from + after.max(1)
    }

    /// Which nodes of each leaf of `batch` are neighbours: for each node, in the order of
    /// the leaves, a bit for each node of its leaf. One pass over the lists.
    fn pairs<G: Source>(
        &self,
        source: &G,
        memory: &Memory,
        settings: Settings,
        position: &[u32],
        batch: &Range<usize>,
    ) -> Result<NodeArray<AtomicU64>, HierarchyError> {
        let base = self.cells[batch.start];
        let len = index(self.cells[batch.end] - base);
        let inside = array(memory, "layout pairs", len, |_| AtomicU64::new(0))?;
        if len == 0 {
            return Ok(inside);
        }
        let (bits, leaf, start) = (whole(&inside), whole(&self.leaf), whole(&self.start));
        EdgeMap::with(source, memory, settings, |plan| {
            plan.scan(
                (),
                |v| {
                    let l = leaf[v.index()] as usize;
                    batch.contains(&l) && start[l + 1] - start[l] > 1
                },
                |(): &mut (), (), _, row, _| {
                    let v = row.node.index();
                    let l = leaf[v] as usize;
                    let words = (start[l + 1] - start[l]).div_ceil(64) as usize;
                    let at = (position[v] - start[l]) as usize * words;
                    let mine = &bits[index(self.cells[l] - base) + at..][..words];
                    for w in row.list.iter().map(|w| w.index()) {
                        if leaf[w] as usize == l {
                            let b = position[w] - start[l];
                            // Only the task of `v` writes these cells.
                            mine[b as usize / 64].fetch_or(1 << (b % 64), Ordering::Relaxed);
                        }
                    }
                },
            )
        })?;
        Ok(inside)
    }
}

/// Places the nodes of the leaves of `batch` by the pairs `inside` them.
fn nodes(
    leaves: &Leaves,
    inside: &NodeArray<AtomicU64>,
    batch: &Range<usize>,
    out: &mut Layout,
    room: &ScratchPool<f64>,
) -> Result<(), HierarchyError> {
    let (inside, base) = (whole(inside), leaves.cells[batch.start]);
    let held = leaves.start[batch.start] as usize..leaves.start[batch.end] as usize;
    let places = &mut whole_mut(&mut out.places)[held];
    let radius = &mut whole_mut(&mut out.radius)[batch.clone()];
    let rows = |x: usize| (leaves.nodes(x).len(), 1);
    tasks(
        batch.clone(),
        (places, radius),
        rows,
        |range, places, radius| {
            room.with(|room| {
                let mut places = places;
                for (x, radius) in range.zip(radius) {
                    let k = leaves.nodes(x).len();
                    if k == 0 {
                        continue;
                    }
                    let used = &mut room[..index(place::scratch(k))];
                    let words = k.div_ceil(64);
                    let row =
                        |i: usize| &inside[index(leaves.cells[x] - base) + i * words..][..words];
                    neighbours(k, row, used);
                    let placed = place::place(k, |_| 1.0, used);
                    let (mine, rest) = std::mem::take(&mut places).split_at_mut(k);
                    for (i, place) in mine.iter_mut().enumerate() {
                        let [x, y, r] = placed.disc(i);
                        *place = [x, y];
                        *radius = r;
                    }
                    places = rest;
                    used.fill(0.0);
                }
            })
            .map_err(HierarchyError::from)
        },
    )
}

/// The links of the `k` nodes of a leaf: 1 over the root of the product of their degrees
/// inside the leaf. `row(i)` has a bit for each node in the list of node `i`; a pair in one
/// of the two lists is a pair, and a loop is none.
fn neighbours<'a>(k: usize, row: impl Fn(usize) -> &'a [AtomicU64], links: &mut [f64]) {
    if k < 2 {
        return;
    }
    let has = |i: usize, j: usize| row(i)[j / 64].load(Ordering::Relaxed) >> (j % 64) & 1 == 1;
    let (links, rest) = links.split_at_mut(k * k);
    let degree = &mut rest[..k];
    for i in 0..k {
        for j in 0..i {
            if has(i, j) || has(j, i) {
                (links[i * k + j], links[j * k + i]) = (1.0, 1.0);
                degree[i] += 1.0;
                degree[j] += 1.0;
            }
        }
    }
    for i in 0..k {
        for j in 0..k {
            links[i * k + j] /= (degree[i] * degree[j]).max(1.0).sqrt();
        }
    }
}
