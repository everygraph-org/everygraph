// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`check`]: the geometry of every stored layout, for `everygraph verify --deep`
//! (`docs/spec/eg-layout.md`).

use std::num::NonZeroUsize;

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSource, Memory, NodeArray, ReadError, par};
use everygraph_format::container::{Container, ContainerError, ListedResult};
use everygraph_format::verify::Report;
use everygraph_kernels::edge_map::Error;

use super::store::{OPERATION, StoredLayout, TREE};
use super::{Disc, array, invalid, whole, whole_mut};

/// Regions of one task.
const GRAIN: NonZeroUsize = NonZeroUsize::new(256).expect("non-zero");

/// Checks every layout stored for the graph of `file`, and adds what is wrong to `report`:
/// every disc is in the unit disc of its parent, no two siblings and no two nodes of a
/// leaf overlap, and the areas of siblings are as their nodes. What the budget does not
/// hold, a stale layout and one whose map tree is not in the file are listed as unchecked.
///
/// # Errors
///
/// [`ReadError::Backend`] when the file cannot be read.
pub fn check<S: ByteSource + Sync>(
    file: &Container<S>,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let listed = match file.results() {
        Ok(listed) => listed,
        Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
        Err(e) => {
            let what = format!("{OPERATION}: the stored results ({e})");
            report.unchecked.push(what);
            return Ok(());
        }
    };
    let ours = |r: &&ListedResult| r.of_this_graph && r.provenance.operation == OPERATION;
    for result in listed.iter().filter(ours) {
        let mut unchecked = |what: &str| {
            report.unchecked.push(format!("{}: {what}", result.name));
        };
        if !result.changed.is_empty() {
            unchecked(&format!("stale, {} changed", result.changed.join(", ")));
            continue;
        }
        match one(file, result, memory) {
            Ok(true) => {}
            Ok(false) => unchecked("against its map tree (not in the file)"),
            Err(HierarchyError::File(ContainerError::Read(e @ ReadError::Backend(_)))) => {
                return Err(e);
            }
            Err(HierarchyError::Graph(Error::Memory(_))) => unchecked("not enough memory"),
            Err(e) => report.problem(Some(&result.name), e.to_string()),
        }
    }
    Ok(())
}

/// Checks one layout; false when its map tree is not in the file.
fn one<S: ByteSource + Sync>(
    file: &Container<S>,
    result: &ListedResult,
    memory: &Memory,
) -> Result<bool, HierarchyError> {
    let layout = StoredLayout::of(file, file.listed_result(result)?)?;
    let name = result.provenance.parameters.get(TREE);
    let Some(tree) = name.map_or(Ok(None), |name| StoredMap::named(file, name))? else {
        return Ok(false);
    };
    if (tree.regions(), tree.nodes()) != (layout.regions(), layout.nodes()) {
        return Err(invalid("not of the regions and nodes of its map tree"));
    }
    let r = tree.regions() as usize;
    let discs = layout.discs(memory)?;
    if discs[0] != [0.0, 0.0, 1.0] {
        return Err(invalid("the root is not the unit disc"));
    }
    // The first child and the first node of each region, and past the last the ends.
    let mut first = array(memory, "layout check", r + 1, |_| 1_u32)?;
    let mut sizes = array(memory, "layout check", r, |_| 0_u32)?;
    let of = whole_mut(&mut first);
    tree.each_region(|x, nodes, children| {
        of[x as usize + 1] = of[x as usize] + children;
        sizes[x as usize] = nodes;
    })?;
    let children = |p: usize| whole(&first)[p] as usize..whole(&first)[p + 1] as usize;
    broken(r, |p| {
        let children = children(p);
        let of = |i: usize| (whole(&discs)[children.start + i], sizes[children.start + i]);
        faulty(children.len(), of)
    })
    .map_or(Ok(()), |(p, what)| {
        Err(invalid(&format!("the children of region {p}: {what}")))
    })?;
    drop(discs);
    let leaves = grouped(&tree, whole(&sizes), whole(&first), memory)?;
    let (radius, places) = (layout.radius(memory)?, layout.places(memory)?);
    broken(r, |x| {
        let nodes = &whole(&leaves.nodes)[leaves.of(x)];
        let of = |i: usize| {
            let [a, b] = places[nodes[i] as usize];
            ([a, b, radius[x]], 1)
        };
        if nodes.is_empty() && radius[x] != 0.0 {
            return Some("a radius without nodes");
        }
        faulty(nodes.len(), of)
    })
    .map_or(Ok(true), |(x, what)| {
        Err(invalid(&format!("the nodes of leaf {x}: {what}")))
    })
}

/// The first region that `find` finds something wrong with, and what.
fn broken(
    regions: usize,
    find: impl Fn(usize) -> Option<&'static str> + Send + Sync,
) -> Option<(usize, &'static str)> {
    par::map_ranges(regions, GRAIN, |range| {
        range.into_iter().find_map(|x| Some((x, find(x)?)))
    })
    .into_iter()
    .flatten()
    .next()
}

/// What breaks the rules among the `k` discs, with their nodes, of one region.
pub(super) fn faulty(k: usize, of: impl Fn(usize) -> (Disc, u32)) -> Option<&'static str> {
    // The largest difference that the rounding of two radii to `f32` can make.
    const ROUNDED: f64 = 1e-6;
    let wide = |i: usize| {
        let (disc, nodes) = of(i);
        (disc.map(f64::from), f64::from(nodes))
    };
    for i in 0..k {
        let ([x, y, r], n) = wide(i);
        if !(r > 0.0 && r <= 1.0) {
            return Some("a radius that is not in (0, 1]");
        }
        let room = 1.0 - r;
        // Written so that a NaN breaks the rule.
        let inside = x * x + y * y <= room * room;
        if !inside {
            return Some("a disc that is not in its parent's");
        }
        for j in i + 1..k {
            let ([a, b, s], m) = wide(j);
            let (dx, dy, apart) = (x - a, y - b, r + s);
            let clear = dx * dx + dy * dy >= apart * apart;
            if !clear {
                return Some("two discs that overlap");
            }
            let (one, other) = (r * r * m, s * s * n);
            if (one - other).abs() > ROUNDED * (one + other) {
                return Some("areas that are not as the nodes");
            }
        }
    }
    None
}

/// The nodes of each leaf.
struct Grouped {
    /// The first node of each region, and past the last region the end.
    start: NodeArray<u32>,
    nodes: NodeArray<u32>,
}

impl Grouped {
    fn of(&self, x: usize) -> std::ops::Range<usize> {
        self.start[x] as usize..self.start[x + 1] as usize
    }
}

fn grouped<S: ByteSource>(
    tree: &StoredMap<'_, S>,
    sizes: &[u32],
    first: &[u32],
    memory: &Memory,
) -> Result<Grouped, HierarchyError> {
    let r = sizes.len();
    let wrong = || invalid("a map tree whose leaves do not hold its nodes");
    let mut start = array(memory, "layout check", r + 1, |_| 0_u32)?;
    for x in 0..r {
        let nodes = if first[x] == first[x + 1] {
            sizes[x]
        } else {
            0
        };
        start[x + 1] = start[x].checked_add(nodes).ok_or_else(wrong)?;
    }
    let leaf = tree.membership(memory)?;
    if start[r] as usize != leaf.len() {
        return Err(wrong());
    }
    let mut next = array(memory, "layout check", r, |x| start[x])?;
    let mut nodes = array(memory, "layout check", leaf.len(), |_| 0_u32)?;
    for (v, &l) in (0_u32..).zip(leaf.iter()) {
        let l = l as usize;
        if next[l] == start[l + 1] {
            return Err(wrong());
        }
        nodes[next[l] as usize] = v;
        next[l] += 1;
    }
    Ok(Grouped { start, nodes })
}
