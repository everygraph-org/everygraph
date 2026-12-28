// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`check`]: the geometry of every stored layout, for `everygraph verify --deep`
//! (`docs/spec/eg-layout.md`).

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::ops::Bound::{Excluded, Unbounded};

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSource, Memory, MemoryError, MemoryKind, NodeArray, ReadError, par};
use everygraph_format::container::{Container, ContainerError, ListedResult};
use everygraph_format::verify::Report;
use everygraph_kernels::edge_map::Error;

use super::store::{OPERATION, StoredLayout, TREE};
use super::{Disc, invalid};
use crate::array::{array, whole, whole_mut};

/// Regions of one task.
const GRAIN: NonZeroUsize = NonZeroUsize::new(256).expect("non-zero");
/// Bytes that the ordered set of [`overlap`] takes a disc at most: its blocks hold 11 keys
/// of 8 bytes, some 12 pointers too, and all but the first have 5 keys or more. The first
/// takes what [`LEAST`] discs do.
const CUT: u64 = 32;
const LEAST: u64 = 4;

/// Checks every layout stored for the graph of `file`, and adds what is wrong to `report`:
/// every disc is in the unit disc of its parent, no two siblings and no two nodes of a
/// leaf overlap, and the areas of siblings are as their nodes. What the budget does not
/// hold, a stale layout and one whose map tree is not in the file are listed as unchecked.
/// Regions reserve on several threads at once, so a budget that is nearly too small can
/// give either that or a problem of a later region; it never calls a broken layout intact.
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
    tree.each_region(|x, region| {
        of[x as usize + 1] = of[x as usize] + region.children;
        sizes[x as usize] = region.nodes;
    })?;
    let children = |p: usize| whole(&first)[p] as usize..whole(&first)[p + 1] as usize;
    broken(r, |p| {
        let children = children(p);
        let of = |i: usize| (whole(&discs)[children.start + i], sizes[children.start + i]);
        faulty(memory, children.len(), of)
    })?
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
            return Ok(Some("a radius without nodes"));
        }
        faulty(memory, nodes.len(), of)
    })?
    .map_or(Ok(true), |(x, what)| {
        Err(invalid(&format!("the nodes of leaf {x}: {what}")))
    })
}

/// The first region that `find` finds something wrong with, and what.
fn broken(
    regions: usize,
    find: impl Fn(usize) -> Result<Option<&'static str>, MemoryError> + Send + Sync,
) -> Result<Option<(usize, &'static str)>, MemoryError> {
    let first = |x: usize| find(x).map(|what| Some((x, what?))).transpose();
    par::map_ranges(regions, GRAIN, |range| range.into_iter().find_map(first))
        .into_iter()
        .flatten()
        .next()
        .transpose()
}

/// What breaks the rules among the `k` discs, with their nodes, of one region. The work
/// grows as `k log k`, whatever the discs: a file made to stop its reader has one region of
/// very many.
///
/// # Errors
///
/// The budget's, for what [`overlap`] holds.
pub(super) fn faulty(
    memory: &Memory,
    k: usize,
    of: impl Fn(usize) -> (Disc, u32) + Sync,
) -> Result<Option<&'static str>, MemoryError> {
    // The largest difference that the rounding of two radii to `f32` can make.
    const ROUNDED: f64 = 1e-6;
    // The discs of the most and of the least area a node, as `(r², nodes)`.
    let mut ends: Option<[(f64, f64); 2]> = None;
    for i in 0..k {
        let (disc, nodes) = of(i);
        let [x, y, r] = disc.map(f64::from);
        if !(r > 0.0 && r <= 1.0) {
            return Ok(Some("a radius that is not in (0, 1]"));
        }
        let room = 1.0 - r;
        // Written so that a NaN breaks the rule.
        let inside = x * x + y * y <= room * room;
        if !inside {
            return Ok(Some("a disc that is not in its parent's"));
        }
        let one = (r * r, f64::from(nodes));
        let larger = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 > b.0 * a.1;
        let [most, least] = ends.unwrap_or([one; 2]);
        ends = Some([
            if larger(one, most) { one } else { most },
            if larger(least, one) { one } else { least },
        ]);
    }
    if let Some([most, least]) = ends {
        let (a, b) = (most.0 * least.1, least.0 * most.1);
        if a - b > ROUNDED * (a + b) {
            return Ok(Some("areas that are not as the nodes"));
        }
    }
    Ok(overlap(memory, k, |i| of(i).0)?.then_some("two discs that overlap"))
}

/// Whether two of `k` discs of finite numbers overlap.
///
/// A vertical line sweeps over them (Shamos and Hoey 1976). It cuts a disc in an interval
/// around the disc's centre, so as long as no two overlap, the discs that it cuts are in the
/// order of their centres. Two that overlap are neighbours in that order when the line gets
/// to the first point of both, so a disc is compared with its neighbours alone: with two when
/// the line reaches it, and its two with each other when the line leaves it.
fn overlap(
    memory: &Memory,
    k: usize,
    disc: impl Fn(usize) -> Disc + Sync,
) -> Result<bool, MemoryError> {
    /// `y` as an integer of the same order.
    fn rank(y: f32) -> i32 {
        let bits = y.to_bits().cast_signed();
        if bits < 0 { i32::MIN - bits } else { bits }
    }
    let set = CUT * (k as u64 + LEAST);
    let _held = memory.reserve("layout check", MemoryKind::Anonymous, set)?;
    // Where the line reaches each disc and where it leaves it.
    let mut edges = array(memory, "layout check", 2 * k, |e| {
        let (i, leaves) = (e / 2, e % 2 == 1);
        let [x, _, r] = disc(i).map(f64::from);
        let i = u32::try_from(i).expect("a node or a region");
        (if leaves { x + r } else { x - r }, leaves, i)
    })?;
    let edges = whole_mut(&mut edges);
    edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let near = |i: u32, j: u32| {
        let [[x, y, r], [a, b, s]] = [i, j].map(|i| disc(i as usize).map(f64::from));
        let (dx, dy, apart) = (x - a, y - b, r + s);
        dx * dx + dy * dy < apart * apart
    };
    let mut cut = BTreeSet::new();
    Ok(edges.iter().any(|&(_, leaves, i)| {
        let at = (rank(disc(i as usize)[1]), i);
        let below = cut.range(..at).next_back().map(|&(_, j)| j);
        let above = cut.range((Excluded(at), Unbounded)).next().map(|&(_, j)| j);
        if leaves {
            cut.remove(&at);
            return below.zip(above).is_some_and(|(a, b)| near(a, b));
        }
        cut.insert(at);
        [below, above].into_iter().flatten().any(|j| near(i, j))
    }))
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use everygraph_core::Budget;
    use everygraph_oracle::rng::SplitMix64;

    use super::{Disc, Memory, faulty, overlap};

    /// The sweep finds an overlap where comparing every two discs does, among discs of any
    /// sizes and of many equal ordinates and edges.
    #[test]
    fn the_sweep_agrees_with_every_pair() {
        let memory = Memory::unlimited();
        let mut rng = SplitMix64::new(3);
        let mut found = [0; 2];
        for case in 0..20_000 {
            let k = (rng.next_u64() % 12) as usize;
            let steps = 1 << (1 + rng.next_u64() % 10);
            let mut of = |most: u64| (rng.next_u64() % (most + 1)) as f32 / steps as f32;
            let discs: Vec<Disc> = (0..k)
                .map(|_| {
                    [
                        of(steps) - 0.5,
                        of(steps) - 0.5,
                        of(steps.div_ceil(8)) + 1e-3,
                    ]
                })
                .collect();
            let wide = |i: usize| discs[i].map(f64::from);
            let any = (0..k).any(|i| {
                (0..i).any(|j| {
                    let ([x, y, r], [a, b, s]) = (wide(i), wide(j));
                    (x - a) * (x - a) + (y - b) * (y - b) < (r + s) * (r + s)
                })
            });
            assert_eq!(
                overlap(&memory, k, |i| discs[i]).unwrap(),
                any,
                "case {case}: {discs:?}"
            );
            found[usize::from(any)] += 1;
        }
        assert!(found.iter().all(|&n| n > 4000), "{found:?}");
    }

    /// Discs that touch do not overlap, and the check says what it holds before it does: 32
    /// bytes a disc and 128 more for the set, and two edges of 16 bytes a disc.
    #[test]
    fn touching_discs_are_apart_and_the_set_is_in_the_budget() {
        let touch = |i: usize| [i as f32 - 0.5, 0.0, 0.5];
        assert!(!overlap(&Memory::unlimited(), 2, touch).unwrap());
        for k in [1, 100] {
            let budget = Arc::new(Budget::new(1 << 20));
            let memory = Memory::from(budget.clone());
            assert!(!overlap(&memory, k, |i| [i as f32, 0.0, 0.5]).unwrap());
            assert_eq!(budget.peak(), 64 * k as u64 + 128);
        }
    }

    /// A disc too small or too large for its nodes is found wherever it is.
    #[test]
    fn one_area_that_is_not_as_its_nodes_is_found() {
        let found = |wrong: usize, by: f32| {
            let of = |i: usize| {
                let by = if i == wrong { by } else { 1.0 };
                let (x, nodes) = [(-0.45, 1_u8), (0.0, 2), (0.45, 3)][i];
                ([x, 0.0, 0.1 * f32::from(nodes).sqrt() * by], nodes.into())
            };
            faulty(&Memory::unlimited(), 3, of).unwrap()
        };
        assert_eq!(found(3, 1.0), None);
        for wrong in 0..3 {
            for by in [0.999, 1.001] {
                let areas = Some("areas that are not as the nodes");
                assert_eq!(found(wrong, by), areas, "{wrong} by {by}");
            }
        }
    }

    /// The work of the check grows about as the discs, not as their pairs, for one region of
    /// very many: a file that holds one may be made to stop its reader. The discs of a column
    /// are all cut by one line, and those of a row by none two.
    #[test]
    fn a_region_of_many_discs_is_read_a_few_times_a_disc() {
        const K: usize = 1 << 14;
        let side = 1 << 7;
        let step = |i: usize, of: usize| (2 * i + 1) as f32 / of as f32 - 1.0;
        let r = 0.7 / side as f32;
        let grid = |i: usize| {
            [
                0.7 * step(i % side, side),
                0.7 * step(i / side, side),
                0.99 * r,
            ]
        };
        let column = |i: usize| [0.0, step(i, K), 0.9 / K as f32];
        let row = |i: usize| [step(i, K), 0.0, 0.9 / K as f32];
        // The last disc on the one before it.
        let last = |i: usize| column(i.min(K - 2));
        let kinds: [(_, &(dyn Fn(usize) -> Disc + Sync), _); 4] = [
            ("grid", &grid, false),
            ("column", &column, false),
            ("row", &row, false),
            ("last", &last, true),
        ];
        for (name, disc, overlaps) in kinds {
            let read = AtomicUsize::new(0);
            let of = |i| {
                read.fetch_add(1, Ordering::Relaxed);
                (disc(i), 1)
            };
            let expected = overlaps.then_some("two discs that overlap");
            assert_eq!(
                faulty(&Memory::unlimited(), K, of).unwrap(),
                expected,
                "{name}"
            );
            // Two for each disc alone, two at its edges, and three pairs.
            let read = read.into_inner();
            assert!(read <= 11 * K, "{name}: {read} reads");
        }
    }
}
