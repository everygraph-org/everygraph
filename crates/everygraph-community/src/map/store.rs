// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`store`]: the map tree into the graph file (`docs/spec/eg-communities.md` § 6): the
//! tree by its parents, the children of each region numbered together, the exact counts
//! of every region, and the sibling graph.

use std::cmp::Reverse;

use everygraph_core::{ByteSink, Memory, MemoryKind, NodeArray, SegVec, par};
use everygraph_format::adjacency::{ListWriter, encode_events, events_section_bytes};
use everygraph_format::container::{
    ContainerError, GraphIdentity, Input, Kind as Section, Provenance, ResultKey, Value, Writer,
};
use everygraph_kernels::edge_map::{EdgeMap, Error, Settings, Source};

use super::{Children, Kind, MapOptions, MapTree, SuperLevel};
use crate::EdgeWeights;
use crate::aggregate::{DenseRef, Quotient, quotient};
use crate::array::{GRAIN, Whole, array};
use crate::hierarchy::write::weighed;
use crate::hierarchy::{HierarchyError, PairWeight, WEIGHT, beyond, leiden_key};
use crate::level::{Strengths, Weights};
use crate::weights::scaled;

/// The operation of the result (`results/map/<key>`).
pub const OPERATION: &str = "map";
/// The version of the layout and of the algorithm that fills it, in the key.
pub const VERSION: u32 = 5;

pub(super) const PARENT: &str = "parent";
pub(super) const KIND: &str = "kind";
pub(super) const NODES: &str = "nodes";
pub(super) const INTERNAL: &str = "internal";
pub(super) const VOLUME: &str = "volume";
pub(super) const MEMBERSHIP: &str = "membership";
pub(super) const SIBLINGS: &str = "siblings";

/// The key of the map tree built with `options` on the graph `graph`: the options of
/// the partition's Leiden run, and those of the shaping. The decision of a previous map
/// on the super level is not in it: a rebuild replaces the map.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn key(graph: GraphIdentity, options: &MapOptions) -> Result<ResultKey, ContainerError> {
    let upper = match options.super_level {
        SuperLevel::Auto { .. } => "auto",
        SuperLevel::Always => "always",
        SuperLevel::Never => "never",
    };
    leiden_key(graph, OPERATION, VERSION, &options.leiden)?
        .with("fan_out", &options.fan_out.end().to_string())?
        .with("leaf", &options.leaf.to_string())?
        .with("region_objective", options.region_objective.name())?
        .with("super", upper)
}

/// [`key`] for a tree where a pair weighs `weight`.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn weighted_key(
    graph: GraphIdentity,
    options: &MapOptions,
    weight: PairWeight<'_>,
) -> Result<ResultKey, ContainerError> {
    key(graph, options)?.with(WEIGHT, &weight.to_string())
}

/// The code of a kind in the file.
fn code(kind: Kind) -> u32 {
    match kind {
        Kind::Root => 0,
        Kind::Super => 1,
        Kind::Community => 2,
        Kind::Subcommunity => 3,
        Kind::Aggregate => 4,
    }
}

pub(super) fn decode(code: u32) -> Option<Kind> {
    match code {
        0 => Some(Kind::Root),
        1 => Some(Kind::Super),
        2 => Some(Kind::Community),
        3 => Some(Kind::Subcommunity),
        4 => Some(Kind::Aggregate),
        _ => None,
    }
}

pub(super) fn invalid(what: &str) -> HierarchyError {
    HierarchyError::Invalid(format!("map: {what}"))
}

/// Stores the result of `key` with the root `head`, `parts` and the record `about`, which
/// gets `inputs`.
pub(super) fn store_parts<K: ByteSink, T: Value>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    inputs: &[Input],
    head: &[u64],
    parts: &[(&'static str, NodeArray<T>)],
) -> Result<(), HierarchyError> {
    let mut about = about.clone();
    about.inputs.extend(inputs.iter().cloned());
    writer.add_result(key, &about, head)?;
    for (name, values) in parts {
        if let Err(e) = writer.add_result_part(key, name, values.iter().copied()) {
            writer.poison();
            return Err(e.into());
        }
    }
    Ok(())
}

/// The tree renumbered as the file holds it: breadth first from the root, the children
/// of each region by decreasing node count, then by smallest node.
struct Numbered {
    /// The region of `tree` of each new id.
    old_of: NodeArray<u32>,
    parent: NodeArray<u32>,
    depth: NodeArray<u32>,
    /// The leaf of each node.
    membership: NodeArray<u32>,
}

fn numbered(memory: &Memory, tree: &MapTree) -> Result<Numbered, HierarchyError> {
    let r = tree.parent.len();
    let mut first = array(memory, "map first nodes", r, |_| u32::MAX)?;
    for (v, &l) in tree.leaf.iter().enumerate() {
        let f = &mut first[l as usize];
        *f = (*f).min(u32::try_from(v).expect("a node"));
    }
    let mut kids = Children::new(memory, &tree.parent)?;
    for &x in kids
        .order(memory)?
        .whole()
        .iter()
        .rev()
        .filter(|&&x| x != 0)
    {
        let p = tree.parent[x as usize] as usize;
        first[p] = first[p].min(first[x as usize]);
    }
    let Children { starts, ids } = &mut kids;
    par::for_each_range_mut(ids.whole_mut(), starts.whole(), GRAIN, |_, c| {
        c.sort_unstable_by_key(|&x| (Reverse(tree.nodes[x as usize]), first[x as usize]));
    });
    let order = kids.order(memory)?;
    let mut new_of = array(memory, "map numbers", r, |_| 0_u32)?;
    for (i, &x) in order.iter().enumerate() {
        new_of[x as usize] = u32::try_from(i).expect("a region");
    }
    let parent = array(memory, "map parents", r, |i| {
        new_of[tree.parent[order[i] as usize] as usize]
    })?;
    let mut depth = array(memory, "map depths", r, |_| 0_u32)?;
    for i in 1..r {
        depth[i] = depth[parent[i] as usize] + 1;
    }
    let membership = array(memory, "map membership", tree.leaf.len(), |v| {
        new_of[tree.leaf[v] as usize]
    })?;
    Ok(Numbered {
        old_of: order,
        parent,
        depth,
        membership,
    })
}

/// The exact counts of every region and the sibling graph.
struct Counts {
    internal: NodeArray<u64>,
    volume: NodeArray<u64>,
    /// `(a, b, w)`: pairs of nodes that weigh `w`, 0 or more, between the siblings `a` and
    /// `b`, both ways, sorted.
    siblings: SegVec<(u32, u32, u64)>,
}

/// The units of one stage, numbered by smallest node: the map from the `len` units of
/// the stage below (the nodes, for the first), given by their region, and the region
/// of each unit.
fn units(
    memory: &Memory,
    regions: usize,
    len: usize,
    below: impl Iterator<Item = u32>,
) -> Result<(NodeArray<u32>, SegVec<u32>), HierarchyError> {
    let mut unit = array(memory, "map units", regions, |_| u32::MAX)?;
    let mut of = SegVec::new(memory, "map units");
    let mut map = array(memory, "map units", len, |_| 0_u32)?;
    for (m, x) in map.whole_mut().iter_mut().zip(below) {
        let x = x as usize;
        if unit[x] == u32::MAX {
            unit[x] = u32::try_from(of.len()).expect("a unit");
            of.try_push(u32::try_from(x).expect("a region"))?;
        }
        *m = unit[x];
    }
    Ok((map, of))
}

/// The quotient of `parts` over `source`, weighted by `w`.
fn stage<S: Source>(
    source: &S,
    memory: &Memory,
    settings: Settings,
    w: Weights<'_>,
    parts: DenseRef<'_>,
) -> Result<(Quotient, Strengths), Error> {
    EdgeMap::with(source, memory, settings, |plan| {
        quotient(&plan, memory, w, parts)
    })
}

/// Stage by stage from the deepest: the quotient of the regions at depth `d` and of the
/// leaves above it. The row of a region at its own depth holds its internal weight (on
/// the loop), its volume, and its entries to its siblings; then each region at depth
/// `d` is merged into its parent. One stage's quotient and the next are held at a time.
fn counts<S: Source>(
    (source, w): (&S, Weights<'_>),
    memory: &Memory,
    settings: Settings,
    t: &Numbered,
) -> Result<Counts, HierarchyError> {
    let r = t.parent.len();
    let mut internal = array(memory, "map internal", r, |_| 0_u64)?;
    let mut volume = array(memory, "map volumes", r, |_| 0_u64)?;
    let mut siblings = SegVec::new(memory, "map siblings");
    let top = t
        .membership
        .iter()
        .map(|&x| t.depth[x as usize])
        .max()
        .unwrap_or(0);
    if top > 0 {
        let n = t.membership.len();
        let (mut map, mut of) = units(memory, r, n, t.membership.iter().copied())?;
        let count = |of: &SegVec<u32>| u32::try_from(of.len()).expect("units");
        let parts = DenseRef {
            map: map.whole(),
            count: count(&of),
        };
        let (mut q, mut k) = stage(source, memory, settings, w, parts)?;
        for d in (1..=top).rev() {
            for u in 0..of.len() {
                let x = of[u] as usize;
                if t.depth[x] != d {
                    continue;
                }
                volume[x] = k.of[u];
                for (b, w) in q.row(u) {
                    let y = of[b as usize];
                    if b as usize == u {
                        internal[x] = w / 2;
                    } else if t.parent[y as usize] == t.parent[x] {
                        siblings.try_push((u32::try_from(x).expect("a region"), y, w))?;
                    }
                }
            }
            if d == 1 {
                break;
            }
            let lift = (0..of.len()).map(|b| {
                let x = of[b];
                if t.depth[x as usize] == d {
                    t.parent[x as usize]
                } else {
                    x
                }
            });
            let (next_map, next_of) = units(memory, r, of.len(), lift)?;
            let csr = q.csr()?;
            let parts = DenseRef {
                map: next_map.whole(),
                count: count(&next_of),
            };
            let next = stage(&csr, memory, settings, q.weights(), parts)?;
            (q, k) = next;
            (map, of) = (next_map, next_of);
        }
        drop((q, k, map));
    }
    let sorted = siblings
        .as_mut_slice()
        .ok_or_else(|| invalid("a sibling graph longer than one segment"))?;
    sorted.sort_unstable();
    Ok(Counts {
        internal,
        volume,
        siblings,
    })
}

/// The counts of every region with children from those of its children and the
/// weights `between` its children in the sibling graph (each pair counted both ways):
/// `internal(p) = Σ internal(c) + between(p) / 2` and `volume(p) = Σ volume(c)`. For
/// the root they are its counts; any other region must have them already, or the first
/// that does not is returned.
pub(super) fn conserved(
    memory: &Memory,
    parent: &[u32],
    internal: &mut [u64],
    volume: &mut [u64],
    children: &[u32],
    between: &[u64],
) -> Result<Option<u32>, HierarchyError> {
    let r = parent.len();
    let mut sums = array(memory, "map check", r, |_| (0_u64, 0_u64))?;
    for x in (1..r).rev() {
        let p = parent[x] as usize;
        sums[p] = (
            sums[p].0.saturating_add(internal[x]),
            sums[p].1.saturating_add(volume[x]),
        );
    }
    for p in (0..r).filter(|&p| children[p] > 0) {
        let made = (sums[p].0.saturating_add(between[p] / 2), sums[p].1);
        if p == 0 {
            (internal[0], volume[0]) = made;
        } else if !between[p].is_multiple_of(2) || (internal[p], volume[p]) != made {
            return Ok(Some(u32::try_from(p).expect("a region")));
        }
    }
    Ok(None)
}

/// The sibling weight under each region: the weights of the entries between its
/// children, `(child, weight)`.
fn between(
    memory: &Memory,
    parent: &[u32],
    entries: impl Iterator<Item = (u32, u64)>,
) -> Result<NodeArray<u64>, HierarchyError> {
    let mut out = array(memory, "map check", parent.len(), |_| 0_u64)?;
    for (a, w) in entries {
        let p = &mut out[parent[a as usize] as usize];
        *p = p.saturating_add(w);
    }
    Ok(out)
}

/// The number of children of every region.
pub(super) fn children_of(
    memory: &Memory,
    parent: &[u32],
) -> Result<NodeArray<u32>, HierarchyError> {
    let mut c = array(memory, "map children", parent.len(), |_| 0_u32)?;
    for &p in &parent[1.min(parent.len())..] {
        c[p as usize] += 1;
    }
    Ok(c)
}

/// Stores `tree`, made by [`build`](super::build) on `source` (the graph of the file the
/// writer holds), as the result of `key` with the record `about`; a map stored under
/// `key` is replaced. Nothing is stored until the writer commits.
///
/// # Errors
///
/// [`HierarchyError::Invalid`] for a tree of another graph, or counts that do not add
/// up; the errors of the source, the budget and the writer. An error found before
/// anything is written leaves the writer as it was; any later one poisons it.
pub fn store<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    source: &G,
    memory: &Memory,
    settings: Settings,
    tree: &MapTree,
) -> Result<(), HierarchyError> {
    let graph = (source, EdgeWeights::Unit);
    store_weighted(writer, key, about, graph, memory, settings, tree)
}

/// [`store`] of a tree that [`build_weighted`](super::build_weighted) made with `weights`,
/// as the result of `key` ([`weighted_key`]); `weights` and `about` as in
/// [`hierarchy::store_weighted`](crate::hierarchy::store_weighted).
///
/// # Errors
///
/// As [`store`]; [`HierarchyError::Argument`] for a `key` or an `about` that does not name
/// `weights`; [`HierarchyError::Invalid`] for a tree of other weights.
pub fn store_weighted<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    (source, weights): (&G, EdgeWeights<'_>),
    memory: &Memory,
    settings: Settings,
    tree: &MapTree,
) -> Result<(), HierarchyError> {
    if tree.leaf.len() != source.nodes() as usize {
        return Err(invalid("a tree of another graph"));
    }
    let w = scaled(source, weights)?;
    if w.scale != tree.weight_scale {
        return Err(invalid("a tree of other weights"));
    }
    let about = &weighed(writer, key, about, &w)?;
    let t = numbered(memory, tree)?;
    let mut c = counts((source, w.w), memory, settings, &t)?;
    let children = children_of(memory, t.parent.whole())?;
    let between = between(
        memory,
        t.parent.whole(),
        c.siblings.iter().map(|&(a, _, w)| (a, w)),
    )?;
    if let Some(p) = conserved(
        memory,
        t.parent.whole(),
        c.internal.whole_mut(),
        c.volume.whole_mut(),
        children.whole(),
        between.whole(),
    )? {
        return Err(invalid(&format!(
            "region {p}: its counts are not those of its children"
        )));
    }
    let written = write(writer, key, about, tree, &t, &c, memory);
    if written.is_err() {
        writer.poison();
    }
    written
}

fn write<K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    tree: &MapTree,
    t: &Numbered,
    c: &Counts,
    memory: &Memory,
) -> Result<(), HierarchyError> {
    let r = t.parent.len();
    let built = u64::from(tree.shape.super_resolution.is_some());
    writer.add_result(key, about, &[r as u64, tree.leaf.len() as u64, built])?;
    let old = |i: usize| t.old_of[i] as usize;
    writer.add_result_part(key, PARENT, t.parent.iter().copied())?;
    writer.add_result_part(key, KIND, (0..r).map(|i| code(tree.kind[old(i)])))?;
    writer.add_result_part(key, NODES, (0..r).map(|i| tree.nodes[old(i)]))?;
    writer.add_result_part(key, INTERNAL, c.internal.iter().copied())?;
    writer.add_result_part(key, VOLUME, c.volume.iter().copied())?;
    writer.add_result_part(key, MEMBERSHIP, t.membership.iter().copied())?;
    let siblings = c.siblings.as_slice().unwrap_or(&[]);
    let regions = u32::try_from(r).expect("regions");
    let mut lists = ListWriter::new(memory, 0)?;
    lists.reserve(regions, 0)?;
    let mut data = writer.begin_result_part(
        key,
        &format!("{SIBLINGS}.data"),
        Section::RESULT_ADJACENCY_DATA,
    )?;
    let mut written = Vec::new();
    let mut at = 0;
    for a in 0..regions {
        let len = siblings[at..].iter().take_while(|e| e.0 == a).count();
        lists.push(siblings[at..at + len].iter().map(|e| e.1), &mut written)?;
        data.write(&written)?;
        written.clear();
        at += len;
    }
    let entries = siblings.len() as u64;
    let beyond = beyond(key.parameters());
    let events = siblings.iter().map(|e| e.2).sum::<u64>() + beyond * entries;
    let index = lists.finish(events > entries, &mut written)?;
    data.write(&written)?;
    data.finish()?;
    // Declared before the bytes it covers, so that it is released after they are freed.
    let _events_held;
    let events_bytes = if events > entries {
        let bytes = events_section_bytes(entries, events)
            .ok_or_else(|| invalid("a sibling graph too large"))?;
        _events_held = Some(
            memory
                .reserve(
                    "map sibling events",
                    MemoryKind::Anonymous,
                    bytes.saturating_mul(2),
                )
                .map_err(Error::from)?,
        );
        Some(encode_events(
            entries,
            events,
            siblings.iter().map(|e| e.2 + beyond),
        )?)
    } else {
        _events_held = None;
        None
    };
    let parts = [
        (
            "index",
            Section::RESULT_ADJACENCY_INDEX,
            Some(index.as_bytes()),
        ),
        (
            "events",
            Section::RESULT_ADJACENCY_EVENTS,
            events_bytes.as_deref(),
        ),
    ];
    for (suffix, kind, bytes) in parts {
        if let Some(bytes) = bytes {
            let mut s = writer.begin_result_part(key, &format!("{SIBLINGS}.{suffix}"), kind)?;
            s.write(bytes)?;
            s.finish()?;
        }
    }
    Ok(())
}
