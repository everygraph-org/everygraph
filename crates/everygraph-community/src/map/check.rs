// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of a stored map tree that `everygraph verify --deep` checks
//! (`docs/spec/eg-communities.md` § 6).

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{ByteSource, Memory, NodeArray};
use everygraph_format::container::{Container, Provenance, StoredResult};
use everygraph_kernels::edge_map::Source;

use super::Kind;
use super::read::{Regions, StoredMap};
use super::store::{conserved, invalid};
use crate::array::{Whole, array};
use crate::hierarchy::HierarchyError;
use crate::hierarchy::check::{PRIME, add, add_to, times};
use crate::hierarchy::graph::Graph;

/// Whether a community is on the path once a region of kind `kind` follows a path with
/// one (`under`) or without; `None` when the kind may not follow it.
fn ordered(under: bool, kind: Kind) -> Option<bool> {
    match (kind, under) {
        (Kind::Super, false) | (Kind::Aggregate, _) => Some(under),
        (Kind::Community, false) | (Kind::Subcommunity, true) => Some(true),
        _ => None,
    }
}

/// The rules of a stored map tree (`docs/spec/eg-communities.md` § 6) that
/// `everygraph verify --deep` checks. Returns whether the graph of the file was there to
/// check the leaves and the sibling graph against.
pub(crate) fn check<S: ByteSource + Sync>(
    file: &Container<S>,
    root: StoredResult<'_, S>,
    record: &Provenance,
    memory: &Memory,
) -> Result<bool, HierarchyError> {
    let m = StoredMap::of(file, root)?;
    let fan_out: u32 = record
        .parameters
        .get("fan_out")
        .and_then(|f| f.parse().ok())
        .ok_or_else(|| invalid("no fan-out in its record"))?;
    let r = m.regions() as usize;
    let tree = Regions::read(&m, memory)?;
    let (parent, children, membership) = (&tree.parent, &tree.children, &tree.membership);
    let kind = m.kinds(memory)?;
    if children.iter().any(|&c| c > fan_out) {
        return Err(invalid("a region with more children than the fan-out"));
    }
    let mut under = array(memory, "map check", r, |_| false)?;
    if kind[0] != Kind::Root {
        return Err(invalid("kinds out of order"));
    }
    for x in 1..r {
        let p = under[parent[x] as usize];
        under[x] = ordered(p, kind[x]).ok_or_else(|| invalid("kinds out of order"))?;
    }
    let table = m.table(memory)?;
    let mut count = array(memory, "map check", r, |_| 0_u32)?;
    let mut first = array(memory, "map check", r, |_| u32::MAX)?;
    for (v, &l) in membership.iter().enumerate() {
        let l = l as usize;
        if !under[l] {
            return Err(invalid("a node under no community"));
        }
        count[l] += 1;
        first[l] = first[l].min(u32::try_from(v).unwrap_or(u32::MAX));
    }
    for x in (1..r).rev() {
        let p = parent[x] as usize;
        count[p] = count[p].saturating_add(count[x]);
        first[p] = first[p].min(first[x]);
    }
    if count
        .iter()
        .zip(table.nodes.whole())
        .any(|(&c, &t)| c != t || t == 0 && r > 1)
    {
        return Err(invalid("node counts that do not add up"));
    }
    let numbered = (2..r).all(|x| {
        let (a, b) = (table.nodes[x - 1], table.nodes[x]);
        parent[x] != parent[x - 1] || a > b || (a == b && first[x - 1] < first[x])
    });
    if !numbered {
        return Err(invalid(
            "children not numbered by decreasing node count, then smallest node",
        ));
    }
    // The sibling graph: entries between siblings only, and its random-weight sums.
    let h = weights(memory, m.regions())?;
    let mut stored_h = array(memory, "map check", r, |_| 0_u64)?;
    let mut sibling = array(memory, "map check", r, |_| 0_u64)?;
    // The file is in memory: its lists are read without a window.
    m.read_siblings(memory, 0, |lists, weights| {
        if weights.too_heavy() {
            return Err(invalid("a sibling graph of total weight 2^62 or more"));
        }
        let mut reader = lists.reader(memory, 1, 1)?;
        for a in 0..m.regions() {
            let (first, row) = lists.list(&mut reader, a)?;
            let a = a as usize;
            for (&b, w) in row.iter().zip(weights.starting_at(first)?) {
                let b = b as usize;
                if a == 0 || b == a || b >= r || parent[b] != parent[a] {
                    return Err(invalid(
                        "a sibling entry between regions that are not siblings",
                    ));
                }
                stored_h[a] = add(stored_h[a], times(w, h[b]));
                sibling[parent[a] as usize] += w;
            }
        }
        Ok(())
    })?;
    let mut made = m.table(memory)?;
    let conserved = conserved(
        memory,
        parent.whole(),
        made.internal.whole_mut(),
        made.volume.whole_mut(),
        children.whole(),
        sibling.whole(),
    )?;
    if conserved.is_some()
        || made.internal[0] != table.internal[0]
        || made.volume[0] != table.volume[0]
    {
        return Err(invalid(
            "counts that are not those of the children and the sibling graph",
        ));
    }
    drop(made);
    let Some(graph) = Graph::of(file, record, memory)? else {
        return Ok(false);
    };
    if graph.nodes() != m.nodes() {
        return Err(invalid("a membership of another length than the graph"));
    }
    if graph.weight_scale != table.weight_scale {
        return Err(invalid("a scale that is not that of its weights"));
    }
    let zeros = || array(memory, "map check", r, |_| AtomicU64::new(0));
    let (internal, volume, made_h) = (zeros()?, zeros()?, zeros()?);
    graph.each(
        memory,
        |(inside, all): &mut (u64, u64), (u, v), a, _| {
            *all += a;
            let (lu, lv) = (membership[u as usize], membership[v as usize]);
            if lu == lv {
                *inside += a;
            } else {
                let (x, y) = tree.siblings(lu, lv);
                add_to(&made_h[x as usize], times(a, h[y as usize]));
            }
        },
        |u, (inside, all)| {
            let l = membership[u as usize] as usize;
            internal[l].fetch_add(inside, Relaxed);
            volume[l].fetch_add(all, Relaxed);
        },
    )?;
    // Every pair inside was counted from both ends. Nothing bounds what the file holds.
    let same_leaves = (0..r).filter(|&x| children[x] == 0).all(|x| {
        table.internal[x].checked_mul(2) == Some(internal[x].load(Relaxed))
            && volume[x].load(Relaxed) == table.volume[x]
    });
    if !same_leaves {
        return Err(invalid("leaves whose counts are not those of the graph"));
    }
    let same = (0..r).all(|x| made_h[x].load(Relaxed) == stored_h[x]);
    if !same {
        return Err(invalid(
            "a sibling graph that is not what the tree makes of the graph",
        ));
    }
    Ok(true)
}

/// The random weight of each region for the check of the sibling graph.
fn weights(memory: &Memory, regions: u32) -> Result<NodeArray<u64>, HierarchyError> {
    Ok(array(memory, "check weights", regions as usize, |x| {
        let x = u32::try_from(x).unwrap_or(u32::MAX);
        draw(0, Purpose::HIERARCHY_CHECK, [x, 0, 0, 1]) % PRIME
    })?)
}
