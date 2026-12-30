// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`build`]: the discs of the regions from the sibling graph, the turn of each from the links
//! between its children and its siblings, then the places of the nodes from the pairs inside
//! their leaves and the links that leave these.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use everygraph_community::hierarchy::{HierarchyError, StoredWeights};
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSource, Memory, NodeArray, ScratchPool, index, par};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Settings, Source, all};

use super::leaf::{Leaf, Links, SOLVED, add_pair, units};
use super::plan::{BATCH_NODE, Plan, SIBLING_BATCH, leaf_words};
use super::turn::Turn;
use super::{Disc, invalid, place};
use crate::array::{array, whole, whole_mut};

/// The regions of one task, about, and their children or the nodes of its leaves.
const TASK_REGIONS: usize = 1 << 10;
const TASK_ROWS: usize = 1 << 14;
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
/// `settings` are the source's. With `directed` the lists may hold a pair in one of its two
/// nodes alone: the direction is ignored, as the map tree ignores it, so the lists of one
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
    directed: bool,
    memory: &Memory,
    settings: Settings,
    plan: &Plan,
) -> Result<Layout, HierarchyError> {
    if tree.nodes() != source.nodes() {
        return Err(invalid("a map tree of another graph"));
    }
    let graph = Graph {
        source,
        directed,
        settings,
    };
    let first = first_children(tree, memory)?;
    let len = index(place::scratch(plan.widest));
    let room = ScratchPool::try_new(memory, "layout room", plan.workers, len, 0.0)?;
    let mut discs = regions(tree, memory, whole(&first), &room, plan.window)?;
    let leaves = Leaves::of(tree, memory, whole(&first))?;
    if plan.turned {
        turn(tree, &graph, memory, whole(&first), &leaves, &mut discs)?;
    }
    drop(first);
    let centres = centres(tree, memory, whole(&discs))?;
    let r = tree.regions() as usize;
    let mut out = Layout {
        discs,
        radius: array(memory, "layout radii", r, |_| 0.0)?,
        places: array(memory, "layout places", leaves.leaf.len(), |_| [0.0; 2])?,
        position: leaves.positions(memory)?,
    };
    let mut from = 0;
    while from < r {
        let regions = from..leaves.batch(from, plan.pairs);
        let batch = Batch::read(&leaves, &graph, memory, &out, whole(&centres), &regions)?;
        batch.place(&leaves, &mut out, &room)?;
        from = regions.end;
    }
    Ok(out)
}

/// The lists of the graph.
struct Graph<'g, G> {
    source: &'g G,
    directed: bool,
    settings: Settings,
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
    tree.each_region(|x, region| {
        empty |= x > 0 && region.nodes == 0;
        of[x as usize + 1] = of[x as usize] + region.children;
    })?;
    if empty {
        return Err(invalid("a map tree with a region without nodes"));
    }
    Ok(first)
}

/// Cuts `regions` into tasks of about [`TASK_REGIONS`] or [`TASK_ROWS`] of what `rows` counts of
/// each, and runs `f` on each in parallel with its part of `out`, which `split` cuts after some
/// regions.
fn tasks<O: Send>(
    regions: Range<usize>,
    mut out: O,
    rows: impl Fn(usize) -> usize,
    split: impl Fn(O, Range<usize>) -> (O, O),
    f: impl Fn(Range<usize>, O) -> Result<(), HierarchyError> + Sync,
) -> Result<(), HierarchyError> {
    let mut tasks = Vec::new();
    let (mut from, mut held) = (regions.start, 0);
    for x in regions.clone() {
        held += rows(x);
        if x + 1 - from == TASK_REGIONS || held >= TASK_ROWS || x + 1 == regions.end {
            let (mine, rest) = split(out, from..x + 1);
            out = rest;
            tasks.push((from..x + 1, Some(mine), Ok(())));
            (from, held) = (x + 1, 0);
        }
    }
    par::for_each_chunk_mut(&mut tasks, NonZeroUsize::MIN, |_, chunk| {
        for (regions, out, result) in chunk {
            if let Some(out) = out.take() {
                *result = f(regions.clone(), out);
            }
        }
    });
    tasks.into_iter().try_for_each(|(_, _, result)| result)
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
        let children = |p: Range<usize>| (first[p.end] - first[p.start]) as usize;
        tasks(
            0..sizes.len(),
            &mut whole_mut(&mut discs)[1..],
            |p| children(p..p + 1),
            |out, regions| out.split_at_mut(children(regions)),
            |range, out| {
                let mut reader = lists.reader(memory, SIBLING_BATCH, LISTS as usize)?;
                room.with(|room| {
                    let mut out = out;
                    for p in range {
                        let (mine, rest) = out.split_at_mut(children(p..p + 1));
                        out = rest;
                        let k = mine.len();
                        if k == 0 {
                            continue;
                        }
                        let used = &mut room[..index(place::scratch(k))];
                        let children = first[p]..first[p + 1];
                        let size = |i| f64::from(sizes[children.start as usize + i]);
                        let read =
                            links(lists, weights, &mut reader, children.clone(), volumes, used);
                        if read.is_ok() {
                            let placed = place::place(k, size, None, used);
                            for (i, disc) in mine.iter_mut().enumerate() {
                                *disc = placed.wide(i).map(place::narrow);
                            }
                        }
                        used.fill(0.0);
                        read?;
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
    weights: StoredWeights<'_>,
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
                let weights = match weights.starting_at(entry) {
                    Ok(weights) => weights,
                    Err(e) => {
                        broken = Some(e);
                        return;
                    }
                };
                for (&b, weight) in list.iter().zip(weights) {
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

/// Turns the children of each region but the root toward the links between them and its
/// siblings, and all that is in the region with them. The direction between two siblings is
/// known before their parent turns, and turns with it: so one pass over the lists serves the
/// regions of every depth.
fn turn<S: ByteSource, G: Source>(
    tree: &StoredMap<'_, S>,
    graph: &Graph<'_, G>,
    memory: &Memory,
    first: &[u32],
    leaves: &Leaves,
    discs: &mut NodeArray<Disc>,
) -> Result<(), HierarchyError> {
    let r = tree.regions() as usize;
    let parents = tree.parents(memory)?;
    let toward = array(memory, "layout turns", r, |_| Links::default())?;
    let (parent, leaf, at) = (whole(&parents), whole(&leaves.leaf), whole(discs));
    EdgeMap::with(graph.source, memory, graph.settings, |plan| {
        plan.scan((), all, |(): &mut (), (), _, row, _| {
            let from = leaf[row.node.index()];
            for to in row
                .list
                .iter()
                .map(|w| leaf[w.index()])
                .filter(|&to| to != from)
            {
                // The two siblings that hold the two nodes, and the child of each that does: a
                // parent has a lower number than its children, so the larger of the two goes up.
                let mut sides = [(from, None), (to, None)];
                while parent[sides[0].0 as usize] != parent[sides[1].0 as usize] {
                    let (region, member) = &mut sides[usize::from(sides[1].0 > sides[0].0)];
                    *member = Some(*region);
                    *region = parent[*region as usize];
                }
                let [(a, of_a), (b, of_b)] = sides;
                if of_a.is_none() && (of_b.is_none() || !graph.directed) {
                    continue;
                }
                let [a, b] = [a, b].map(|x| {
                    let [x, y, _] = at[x as usize].map(f64::from);
                    [x, y]
                });
                let there = direction(a, b);
                if let Some(member) = of_a {
                    toward[member as usize].add(there, 1);
                }
                if let (Some(member), true) = (of_b, graph.directed) {
                    toward[member as usize].add(there.map(|x| -x), 1);
                }
            }
        })
    })?;
    drop(parents);
    let mut turns = array(memory, "layout turns", r, |_| Turn::NONE)?;
    let discs = whole_mut(discs);
    for p in 1..r {
        let children = first[p] as usize..first[p + 1] as usize;
        let place = |c: usize| [discs[c][0], discs[c][1]].map(f64::from);
        let own = Turn::toward(children.clone().map(|c| (place(c), toward[c].toward())));
        // The parent of a region comes before it, and has given it its own turn.
        turns[p] = turns[p].after(own);
        for c in children {
            let [x, y] = turns[p].of([discs[c][0], discs[c][1]].map(f64::from));
            (discs[c][0], discs[c][1]) = (place::narrow(x), place::narrow(y));
            turns[c] = turns[p];
        }
    }
    Ok(())
}

/// The direction from `a` to `b` as [`Links`] adds it, 0 when they are one point.
fn direction([a, b]: [f64; 2], [c, d]: [f64; 2]) -> [i64; 2] {
    let (x, y) = (c - a, d - b);
    let len = (x * x + y * y).sqrt();
    if len > 0.0 {
        units([x / len, y / len])
    } else {
        [0; 2]
    }
}

/// The centre of each region on the map, and its radius: the disc of the root is the unit disc.
fn centres<S: ByteSource>(
    tree: &StoredMap<'_, S>,
    memory: &Memory,
    discs: &[Disc],
) -> Result<NodeArray<[f64; 3]>, HierarchyError> {
    let parent = tree.parents(memory)?;
    let mut out = array(memory, "layout centres", discs.len(), |_| [0.0, 0.0, 1.0])?;
    for x in 1..discs.len() {
        let [a, b, c] = out[parent[x] as usize];
        let [x_in, y_in, r_in] = discs[x].map(f64::from);
        out[x] = [a + c * x_in, b + c * y_in, c * r_in];
    }
    Ok(out)
}

/// The leaves of the tree, and their nodes in the order of the leaves.
struct Leaves {
    /// The leaf of each node.
    leaf: NodeArray<u32>,
    /// The position of the first node of each region, a region that is no leaf having
    /// none, and past the last region the nodes.
    start: NodeArray<u32>,
    /// The words of the pairs of the leaves before each region.
    words: NodeArray<u64>,
}

impl Leaves {
    fn of<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
        first: &[u32],
    ) -> Result<Self, HierarchyError> {
        let r = tree.regions() as usize;
        let mut start = array(memory, "layout leaves", r + 1, |_| 0_u32)?;
        let mut words = array(memory, "layout leaves", r + 1, |_| 0_u64)?;
        let (starts, ends) = (whole_mut(&mut start), whole_mut(&mut words));
        let mut over = false;
        tree.each_region(|x, region| {
            let x = x as usize;
            let nodes = if region.children == 0 {
                region.nodes
            } else {
                0
            };
            let end = starts[x].checked_add(nodes);
            over |= end.is_none();
            starts[x + 1] = end.unwrap_or(0);
            ends[x + 1] = ends[x].saturating_add(leaf_words(region));
        })?;
        let leaf = tree.membership(memory)?;
        let empty = |l: &u32| first[*l as usize] != first[*l as usize + 1];
        if over || starts[r] as usize != leaf.len() || leaf.iter().any(empty) {
            return Err(invalid("a map tree whose leaves do not hold its nodes"));
        }
        Ok(Self { leaf, start, words })
    }

    /// The nodes of region `x`: none when it is no leaf.
    fn nodes(&self, x: usize) -> usize {
        (self.start[x + 1] - self.start[x]) as usize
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

    /// The bytes of a batch of the regions before `x`.
    fn bytes(&self, x: usize) -> u64 {
        8 * self.words[x] + BATCH_NODE * u64::from(self.start[x])
    }

    /// The end of the batch of regions that starts at `from` and holds `bytes` at most; at least
    /// one region.
    fn batch(&self, from: usize, bytes: u64) -> usize {
        let most = self.bytes(from) + bytes;
        let (mut low, mut high) = (from + 1, self.start.len() - 1);
        while low < high {
            let middle = high - (high - low) / 2;
            if self.bytes(middle) <= most {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }
}

/// What the lists say of the nodes of the leaves of some regions, and the room to place them.
struct Batch {
    regions: Range<usize>,
    /// The pairs inside each leaf ([`words`](super::leaf::words)).
    pairs: NodeArray<AtomicU64>,
    links: NodeArray<Links>,
    hash: NodeArray<u64>,
    item: NodeArray<u32>,
    order: NodeArray<u32>,
}

impl Batch {
    /// One pass over the lists.
    fn read<G: Source>(
        leaves: &Leaves,
        graph: &Graph<'_, G>,
        memory: &Memory,
        made: &Layout,
        centres: &[[f64; 3]],
        regions: &Range<usize>,
    ) -> Result<Self, HierarchyError> {
        let (leaf, start) = (whole(&leaves.leaf), whole(&leaves.start));
        let (first, base) = (start[regions.start], leaves.words[regions.start]);
        let nodes = (start[regions.end] - first) as usize;
        let len = index(leaves.words[regions.end] - base);
        let out = Self {
            regions: regions.clone(),
            pairs: array(memory, "layout pairs", len, |_| AtomicU64::new(0))?,
            links: array(memory, "layout links", nodes, |_| Links::default())?,
            hash: array(memory, "layout items", nodes, |_| 0)?,
            item: array(memory, "layout items", nodes, |_| 0)?,
            order: array(memory, "layout items", nodes, |_| 0)?,
        };
        if nodes == 0 {
            return Ok(out);
        }
        let (pairs, links) = (whole(&out.pairs), whole(&out.links));
        let position = whole(&made.position);
        let broken = AtomicBool::new(false);
        // A leaf of one node has nothing to place.
        let here = |l: usize| regions.contains(&l) && start[l + 1] - start[l] > 1;
        let of = |v: usize| &links[(position[v] - first) as usize];
        let centre = |l: usize| [centres[l][0], centres[l][1]];
        EdgeMap::with(graph.source, memory, graph.settings, |plan| {
            plan.scan(
                (),
                |v| graph.directed || here(leaf[v.index()] as usize),
                |(): &mut (), (), _, row, _| {
                    let v = row.node.index();
                    let l = leaf[v] as usize;
                    let mine = here(l);
                    let (mut toward, mut count) = ([0; 2], 0);
                    for w in row.list.iter().map(|w| w.index()).filter(|&w| w != v) {
                        let m = leaf[w] as usize;
                        let theirs = graph.directed && here(m);
                        if !mine && !theirs {
                            continue;
                        }
                        count += 1;
                        let mut there = [0; 2];
                        if l == m {
                            let words =
                                index(leaves.words[l] - base)..index(leaves.words[l + 1] - base);
                            let [a, b] = [v, w].map(|v| position[v] - start[l]);
                            if !add_pair(&pairs[words], leaves.nodes(l), a, b) {
                                broken.store(true, Ordering::Relaxed);
                            }
                        } else {
                            there = direction(centre(l), centre(m));
                            toward = [toward[0] + there[0], toward[1] + there[1]];
                        }
                        if theirs {
                            of(w).add(there.map(|x| -x), 1);
                        }
                    }
                    if mine {
                        of(v).add(toward, count);
                    }
                },
            )
        })?;
        if broken.into_inner() {
            return Err(invalid(
                "a leaf of the map tree has more pairs than it says",
            ));
        }
        Ok(out)
    }

    /// Places the nodes of its leaves.
    fn place(
        mut self,
        leaves: &Leaves,
        out: &mut Layout,
        room: &ScratchPool<f64>,
    ) -> Result<(), HierarchyError> {
        let regions = self.regions.clone();
        let held = leaves.start[regions.start] as usize..leaves.start[regions.end] as usize;
        let part = Part {
            places: &mut whole_mut(&mut out.places)[held],
            radius: &mut whole_mut(&mut out.radius)[regions.clone()],
            pairs: AtomicU64::get_mut_slice(whole_mut(&mut self.pairs)),
            links: whole(&self.links),
            hash: whole_mut(&mut self.hash),
            item: whole_mut(&mut self.item),
            order: whole_mut(&mut self.order),
        };
        tasks(
            regions,
            part,
            |x| leaves.nodes(x),
            |part, regions| part.split(leaves, &regions),
            |range, mut part| {
                room.with(|room| {
                    for x in range {
                        let mine;
                        (mine, part) = part.split(leaves, &(x..x + 1));
                        let k = mine.places.len();
                        if k == 0 {
                            continue;
                        }
                        let used = &mut room[..index(place::scratch(k.min(SOLVED)))];
                        let leaf = Leaf {
                            pairs: mine.pairs,
                            links: mine.links,
                            hash: mine.hash,
                            item: mine.item,
                            order: mine.order,
                            room: used,
                        };
                        mine.radius[0] = leaf.place(|i, at| mine.places[i as usize] = at);
                        used.fill(0.0);
                    }
                })
                .map_err(HierarchyError::from)
            },
        )
    }
}

/// The part of a [`Batch`] and of the layout that some regions have.
struct Part<'a> {
    places: &'a mut [[f32; 2]],
    radius: &'a mut [f32],
    pairs: &'a mut [u64],
    links: &'a [Links],
    hash: &'a mut [u64],
    item: &'a mut [u32],
    order: &'a mut [u32],
}

impl Part<'_> {
    /// That of its first `regions`, and the rest.
    fn split(self, leaves: &Leaves, regions: &Range<usize>) -> (Self, Self) {
        let nodes = (leaves.start[regions.end] - leaves.start[regions.start]) as usize;
        let words = index(leaves.words[regions.end] - leaves.words[regions.start]);
        let places = self.places.split_at_mut(nodes);
        let radius = self.radius.split_at_mut(regions.len());
        let pairs = self.pairs.split_at_mut(words);
        let links = self.links.split_at(nodes);
        let hash = self.hash.split_at_mut(nodes);
        let item = self.item.split_at_mut(nodes);
        let order = self.order.split_at_mut(nodes);
        let part = |places, radius, pairs, links, hash, item, order| Self {
            places,
            radius,
            pairs,
            links,
            hash,
            item,
            order,
        };
        (
            part(
                places.0, radius.0, pairs.0, links.0, hash.0, item.0, order.0,
            ),
            part(
                places.1, radius.1, pairs.1, links.1, hash.1, item.1, order.1,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A batch ends before the first region with which it has more bytes than it may, and holds one
    /// region at least.
    #[test]
    fn a_batch_ends_where_its_bytes_do() {
        let memory = Memory::unlimited();
        // Regions of no node, of some, and one larger than a batch.
        let nodes = [0, 3, 0, 2, 400, 1, 0, 0, 7, 5, 0_u32];
        let before = |x: usize| nodes[..x].iter().sum::<u32>();
        let len = nodes.len();
        let leaves = Leaves {
            leaf: array(&memory, "leaves", 0, |_| 0).unwrap(),
            start: array(&memory, "leaves", len + 1, before).unwrap(),
            words: array(&memory, "leaves", len + 1, |x| u64::from(before(x))).unwrap(),
        };
        let size = |from, to| (8 + BATCH_NODE) * u64::from(before(to) - before(from));
        for (from, regions) in (0..len).flat_map(|from| (0..=len).map(move |x| (from, x))) {
            for bytes in [size(0, regions), size(0, regions) + 1] {
                let most = (from + 1..=len).filter(|&to| size(from, to) <= bytes).max();
                let end = most.unwrap_or(from + 1);
                assert_eq!(leaves.batch(from, bytes), end, "{from}, {bytes}");
            }
        }
    }

    /// A task ends at 1,024 regions, or as soon as it has 16,384 rows, and at the end; all are
    /// done once, and an error of any is given back.
    #[test]
    fn a_task_ends_at_its_regions_or_at_its_rows() {
        let cut = |regions: Range<usize>, rows: &dyn Fn(usize) -> usize| {
            let made = Mutex::new(Vec::new());
            let split = |(), _| ((), ());
            tasks(regions, (), rows, split, |range, ()| {
                made.lock().unwrap().push((range.start, range.end));
                Ok(())
            })
            .unwrap();
            let mut made = made.into_inner().unwrap();
            made.sort_unstable();
            made
        };
        assert_eq!(cut(5..5, &|_| 1), []);
        assert_eq!(cut(5..6, &|_| 0), [(5, 6)]);
        let few = [(7, 1031), (1031, 2055), (2055, 2060)];
        assert_eq!(cut(7..2060, &|_| 1), few);
        // The last region ends a task by itself, and what a task held is not in the next.
        assert_eq!(cut(0..8, &|_| 1 << 13), [(0, 2), (2, 4), (4, 6), (6, 8)]);
        assert_eq!(
            cut(0..3, &|x| if x == 1 { 1 << 14 } else { 1 }),
            [(0, 2), (2, 3)]
        );
        let one = |range: Range<usize>, ()| match range.contains(&1500) {
            true => Err(invalid("one")),
            false => Ok(()),
        };
        assert!(tasks(0..5000, (), |_| 1, |(), _| ((), ()), one).is_err());
    }
}
