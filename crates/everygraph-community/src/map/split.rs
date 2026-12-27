// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Below the partition: every region of more than `leaf` nodes split again by Leiden on
//! its own induced subgraph, round after round, until none is left to split. A region
//! where Leiden finds one community, typically a star or a region without edges, is cut
//! into bins instead ([`bin`]): a fallback of ASK-GraphView (Abello, van Ham and
//! Krishnan 2006, § 4.3 and § 5.3) for regions its clusterer cannot split.
//!
//! Each region is solved alone, with the run's seed and a resolution taken from the
//! region, so its split is a function of its subgraph: neither its id nor the order of
//! the work can change it. Regions of fewer than [`ALONE`] entries are solved several
//! at a time, one per thread; a larger region is solved by all threads, alone. When the
//! budget refuses a small region while others run, the regions from it on are solved
//! again one at a time, so a budget that a run on one thread fits is never refused on
//! more threads.
//!
//! Memory holds, besides the tree and the per-node columns, the communities found in
//! the round, and the subgraphs and Leiden state of the regions being solved: one large
//! region, or one small region per thread.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, NodeList, Raw, Settings, Source};

use super::{Kind, Tree};
use crate::aggregate::{DenseRef, Members, ix};
use crate::array::{GRAIN, Whole, array, offsets};
use crate::{Objective, Options, leiden};

/// Entries (the sum of the members' degrees) from which a region is solved alone: its
/// subgraph and Leiden state are then tens of megabytes or more.
const ALONE: u64 = 1 << 22;

/// What one region gives; `None` while it is not solved.
type Outcome = Result<Option<Split>, Error>;

/// What [`split`] did: its rounds, and the regions it cut into bins and their nodes.
pub(super) struct Done {
    pub rounds: u32,
    pub binned: (u32, u64),
}

/// Splits the regions from `from` on other than aggregates, and the subcommunities they
/// give, until every leaf has at most `leaf_max` nodes. `leaf` holds the leaf of each
/// node and follows the splits. Bins have at most `fan_out` children.
#[allow(clippy::too_many_arguments)]
pub(super) fn split<S: Source>(
    source: &S,
    memory: &Memory,
    settings: Settings,
    options: &Options,
    (leaf_max, fan_out): (u32, u32),
    tree: &mut Tree,
    leaf: &mut [u32],
    from: u32,
) -> Result<Done, Error> {
    let mut done = Done {
        rounds: 0,
        binned: (0, 0),
    };
    // The regions of the round: the subcommunities of the last one, not its bins.
    let mut round = from..tree.len();
    loop {
        let large = round.clone().filter(|&r| {
            let r = r as usize;
            tree.nodes[r] > leaf_max && tree.kind[r] != Kind::Aggregate
        });
        let mut active = array(memory, "regions to split", large.clone().count(), |_| 0)?;
        for (a, r) in active.whole_mut().iter_mut().zip(large) {
            *a = r;
        }
        if active.is_empty() {
            return Ok(done);
        }
        done.rounds += 1;
        let members = Members::new(
            memory,
            DenseRef {
                map: leaf,
                count: tree.len(),
            },
            |v| v,
        )?;
        let local = places(memory, &members, leaf)?;
        let region = |i: usize| Region {
            id: active[i],
            members: members.of(active[i]),
        };
        let alone = array(memory, "regions to split", active.len(), |i| {
            let degrees = region(i)
                .members
                .iter()
                .map(|&v| u64::from(source.degree(v)));
            degrees.sum::<u64>() >= ALONE
        })?;
        // The outcomes of the round, twice: as the threads return them, and in order.
        let bytes = (2 * active.len() * size_of::<Outcome>()) as u64;
        let _held = memory
            .reserve("split outcomes", MemoryKind::Anonymous, bytes)
            .map_err(Error::from)?;
        let found = EdgeMap::with(source, memory, settings, |plan| {
            let solve = |i: usize| {
                let found = region(i).solve(&plan, memory, settings, options, leaf, local.whole());
                found.map(Some)
            };
            let mut small: Vec<Outcome> = par::map_ranges(active.len(), NonZeroUsize::MIN, |r| {
                if alone[r.start] {
                    Ok(None)
                } else {
                    solve(r.start)
                }
            });
            // From the first region the budget refused, the outcomes are dropped and the
            // small regions solved again one at a time, in order: memory then holds what
            // a run on one thread holds.
            let refused = small
                .iter()
                .position(|s| matches!(s, Err(Error::Memory(_))));
            if let Some(first) = refused {
                small[first..].fill_with(|| Ok(None));
                for i in (first..active.len()).filter(|&i| !alone[i]) {
                    small[i] = solve(i);
                    if small[i].is_err() {
                        break;
                    }
                }
            }
            let mut found = Vec::new();
            for (i, s) in small.into_iter().enumerate() {
                found.push(if alone[i] { solve(i)? } else { s? });
            }
            Ok::<_, Error>(found)
        })?;
        drop((local, alone));
        let start = tree.len();
        for (i, found) in found.iter().enumerate() {
            if let Some(Split::Leiden(found)) = found {
                region(i).commit(memory, tree, leaf, found)?;
            }
        }
        round = start..tree.len();
        for (i, found) in found.iter().enumerate() {
            if let Some(Split::Bins(order)) = found {
                let r = region(i);
                let place = |p: u32| r.members[p as usize];
                bin(tree, leaf, r.id, order.whole(), place, (leaf_max, fan_out))?;
                done.binned.0 += 1;
                done.binned.1 += order.len() as u64;
            }
        }
    }
}

/// Cuts `run`, a region's places in visiting order (`place` gives the node of each),
/// into bins under `parent`: consecutive runs of near-equal length (they differ by at
/// most one node), as few as fit `leaf_max · fan_out^j` nodes each for the least `j`
/// that needs at most `fan_out` of them, each cut again while above `leaf_max`. So no
/// leaf has more than `leaf_max` nodes, no region more than `fan_out` children, and a
/// region of `k` nodes has bins about `log_fan_out(k / leaf_max)` levels deep.
fn bin(
    tree: &mut Tree,
    leaf: &mut [u32],
    parent: u32,
    run: &[u32],
    place: impl Fn(u32) -> u32 + Copy,
    (leaf_max, fan_out): (u32, u32),
) -> Result<(), MemoryError> {
    let k = run.len() as u64;
    let mut most = u64::from(leaf_max);
    while most * u64::from(fan_out) < k {
        most *= u64::from(fan_out);
    }
    let parts = ix(k.div_ceil(most));
    let (base, longer) = (run.len() / parts, run.len() % parts);
    let mut at = 0;
    for i in 0..parts {
        let part = &run[at..at + base + usize::from(i < longer)];
        at += part.len();
        let nodes = u32::try_from(part.len()).expect("a region of nodes");
        let id = tree.add(parent, Kind::Subcommunity, nodes)?;
        if nodes > leaf_max {
            bin(tree, leaf, id, part, place, (leaf_max, fan_out))?;
        } else {
            for &i in part {
                leaf[place(i) as usize] = id;
            }
        }
    }
    Ok(())
}

/// The place of every node in its region's members.
fn places(memory: &Memory, members: &Members, leaf: &[u32]) -> Result<NodeArray<u32>, Error> {
    let mut local = array(memory, "region places", leaf.len(), |_| 0_u32)?;
    let places = AtomicU32::from_mut_slice(local.whole_mut());
    par::for_each_range(members.ids.len(), GRAIN, |range| {
        for i in range {
            let v = members.ids[i] as usize;
            let first = members.starts[leaf[v] as usize];
            places[v].store(u32::try_from(i as u64 - first).expect("a place"), Relaxed);
        }
    });
    Ok(local)
}

/// A region and its nodes, increasing.
struct Region<'a> {
    id: u32,
    members: &'a [u32],
}

/// How a region is split.
enum Split {
    /// By the communities Leiden found.
    Leiden(Found),
    /// Into bins, by the places of its members in this visiting order: Leiden finds one
    /// community.
    Bins(NodeArray<u32>),
}

/// The communities Leiden found in a region: the community of each member, numbered
/// by smallest node, and their count, 2 or more.
struct Found {
    membership: NodeArray<u32>,
    count: u32,
}

impl Region<'_> {
    /// Leiden on the region's subgraph, or bins when it finds one community.
    fn solve<S: Source>(
        &self,
        plan: &EdgeMap<'_, '_, S>,
        memory: &Memory,
        settings: Settings,
        options: &Options,
        leaf: &[u32],
        local: &[u32],
    ) -> Result<Split, Error> {
        let (offsets, targets) = self.induced(plan, memory, leaf, local)?;
        let k = self.members.len();
        let loops = (0..k)
            .map(|i| {
                let row = &targets.whole()[ix(offsets[i])..ix(offsets[i + 1])];
                row.iter().filter(|&&t| t as usize == i).count() as u64
            })
            .sum::<u64>();
        // Leiden makes each node of a region with no edge between two of its nodes a
        // community of its own: that is no split for the map.
        if offsets[k] == loops {
            return Ok(Split::Bins(visit(
                memory,
                offsets.whole(),
                targets.whole(),
            )?));
        }
        let mut options = *options;
        if options.objective == Objective::Cpm {
            // 2L / (k(k − 1)): a list holds a pair in both directions and a kept loop
            // once, so 2L is the entries plus the loops.
            #[allow(clippy::cast_precision_loss)]
            let density = (offsets[k] + loops) as f64 / (k as f64 * (k as f64 - 1.0));
            options.resolution = density;
        }
        let found = leiden(
            &Raw::new(offsets.whole(), targets.whole())?,
            memory,
            settings,
            &options,
        )?;
        if found.count > 1 {
            return Ok(Split::Leiden(Found {
                membership: found.membership,
                count: found.count,
            }));
        }
        drop(found);
        Ok(Split::Bins(visit(
            memory,
            offsets.whole(),
            targets.whole(),
        )?))
    }

    /// Adds the communities found as the region's children, largest first, then by
    /// smallest node, and moves the members into them.
    fn commit(
        &self,
        memory: &Memory,
        tree: &mut Tree,
        leaf: &mut [u32],
        found: &Found,
    ) -> Result<(), Error> {
        let count = found.count as usize;
        let mut size = array(memory, "subcommunity nodes", count, |_| 0_u32)?;
        for &c in found.membership.iter() {
            size[c as usize] += 1;
        }
        let mut order = array(memory, "subcommunity order", count, |c| {
            u32::try_from(c).expect("a community")
        })?;
        order
            .whole_mut()
            .sort_unstable_by_key(|&c| (Reverse(size[c as usize]), c));
        let mut region = array(memory, "subcommunity regions", count, |_| 0_u32)?;
        for &c in order.iter() {
            region[c as usize] = tree.add(self.id, Kind::Subcommunity, size[c as usize])?;
        }
        for (&v, &c) in self.members.iter().zip(found.membership.iter()) {
            leaf[v as usize] = region[c as usize];
        }
        Ok(())
    }

    /// The subgraph induced by the region, its nodes numbered by their place in
    /// `members`, read by random access to the members' lists: a CSR.
    fn induced<S: Source>(
        &self,
        plan: &EdgeMap<'_, '_, S>,
        memory: &Memory,
        leaf: &[u32],
        local: &[u32],
    ) -> Result<(NodeArray<u64>, NodeArray<u32>), Error> {
        let mut list = NodeList::new(memory);
        for &v in self.members {
            list.push(
                plan.node(v)
                    .ok_or(Error::Invalid("a member is not a node"))?,
            )?;
        }
        let nodes = list.as_slice()?;
        let k = self.members.len();
        let degree = array(memory, "region degrees", k, |_| AtomicU32::new(0))?;
        plan.frontier(nodes, |(): &mut (), row, _| {
            let d = row
                .list
                .iter()
                .filter(|w| leaf[w.index()] == self.id)
                .count();
            let d = u32::try_from(d).expect("a degree");
            degree[local[row.node.index()] as usize].store(d, Relaxed);
        })?;
        let offsets = offsets(memory, "region lists", k, |i| {
            u64::from(degree[i].load(Relaxed))
        })?;
        drop(degree);
        let mut targets = array(memory, "region lists", ix(offsets[k]), |_| 0_u32)?;
        let cells = AtomicU32::from_mut_slice(targets.whole_mut());
        plan.frontier(nodes, |(): &mut (), row, _| {
            let first = ix(offsets[local[row.node.index()] as usize]);
            let inside = row.list.iter().filter(|w| leaf[w.index()] == self.id);
            for (at, w) in (first..).zip(inside) {
                cells[at].store(local[w.index()], Relaxed);
            }
        })?;
        Ok((offsets, targets))
    }
}

/// The nodes of a subgraph (`offsets`, `targets`) in breadth-first order, each component
/// from its unvisited node of least degree, the smallest on a tie, as in Cuthill–McKee:
/// consecutive nodes are close, so a run of them is a bin with few edges out of it.
fn visit(memory: &Memory, offsets: &[u64], targets: &[u32]) -> Result<NodeArray<u32>, Error> {
    let k = offsets.len() - 1;
    let mut starts = array(memory, "bin starts", k, |i| {
        u32::try_from(i).expect("a place")
    })?;
    starts
        .whole_mut()
        .sort_unstable_by_key(|&i| (offsets[i as usize + 1] - offsets[i as usize], i));
    let mut seen = array(memory, "bin visits", k, |_| false)?;
    let mut order = array(memory, "bin order", k, |_| 0_u32)?;
    let (mut read, mut write) = (0, 0);
    for &s in starts.iter() {
        if seen[s as usize] {
            continue;
        }
        seen[s as usize] = true;
        order[write] = s;
        write += 1;
        while read < write {
            let u = order[read] as usize;
            read += 1;
            for &w in &targets[ix(offsets[u])..ix(offsets[u + 1])] {
                if !seen[w as usize] {
                    seen[w as usize] = true;
                    order[write] = w;
                    write += 1;
                }
            }
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_keep_their_bounds_at_every_size() {
        // Up to leaf · F² + 1, so k = leaf · F^j and the size above it are both cut.
        let (leaf_max, fan_out) = (16_u32, 8_u32);
        let memory = Memory::unlimited();
        for k in leaf_max + 1..=leaf_max * fan_out * fan_out + 1 {
            let mut tree = Tree::new(&memory, k).unwrap();
            let mut leaf = array(&memory, "test", k as usize, |_| 0_u32).unwrap();
            let run: Vec<u32> = (0..k).collect();
            bin(
                &mut tree,
                leaf.whole_mut(),
                0,
                &run,
                |i| i,
                (leaf_max, fan_out),
            )
            .unwrap();
            let r = tree.len() as usize;
            let zeros = || array(&memory, "test", r, |_| 0_u32).unwrap();
            let (mut children, mut below, mut depth) = (zeros(), zeros(), zeros());
            for x in 1..r {
                let p = tree.parent[x] as usize;
                children[p] += 1;
                below[p] += tree.nodes[x];
                depth[x] = depth[p] + 1;
            }
            // Every leaf at the least depth d with leaf · F^d ≥ k.
            let d = (0..).find(|&d| leaf_max * fan_out.pow(d) >= k).unwrap();
            for x in 0..r {
                assert!(children[x] <= fan_out, "k {k}: region {x}");
                if children[x] == 0 {
                    assert!(tree.nodes[x] <= leaf_max, "k {k}: leaf {x}");
                    assert_eq!(depth[x], d, "k {k}: leaf {x}");
                } else {
                    assert_eq!(below[x], tree.nodes[x], "k {k}: region {x}");
                }
            }
            for &l in leaf.iter() {
                assert_eq!(children[l as usize], 0, "k {k}: a node in region {l}");
            }
        }
    }
}
