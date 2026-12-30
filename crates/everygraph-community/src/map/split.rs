// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Below the partition: every region of more than `leaf` nodes split again by Leiden on
//! its own induced subgraph, round after round, until none is left to split. A region
//! where Leiden finds one community, typically a star, a clique or a region without
//! edges, stays one leaf at any size: a cut there would show parts the graph lacks.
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
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicU64};

use everygraph_core::{ExactSum, Memory, MemoryKind, NodeArray, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, NodeList, Raw, Settings, Source};

use super::{Kind, Tree};
use crate::aggregate::{DenseRef, Members, ix};
use crate::array::{GRAIN, Whole, array, offsets, settled};
use crate::level::Weights;
use crate::{EdgeWeights, Objective, Options, leiden_weighted};

/// Entries (the sum of the members' degrees) from which a region is solved alone: its
/// subgraph and Leiden state are then tens of megabytes or more.
const ALONE: u64 = 1 << 22;

/// What one region gives; `None` while it is not solved.
type Outcome = Result<Option<Split>, Error>;

/// What [`split`] did: its rounds, and the leaves of more than `leaf_max` nodes it left
/// and their nodes.
pub(super) struct Done {
    pub rounds: u32,
    pub whole: (u32, u64),
}

/// Splits the regions from `from` on other than aggregates, and the subcommunities they
/// give, until every leaf has at most `leaf_max` nodes or is one community to Leiden.
/// `leaf` holds the leaf of each node and follows the splits.
#[allow(clippy::too_many_arguments)]
pub(super) fn split<S: Source>(
    (source, w): (&S, Weights<'_>),
    memory: &Memory,
    settings: Settings,
    options: &Options,
    leaf_max: u32,
    tree: &mut Tree,
    leaf: &mut [u32],
    from: u32,
) -> Result<Done, Error> {
    let mut done = Done {
        rounds: 0,
        whole: (0, 0),
    };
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
                let places = (&*leaf, local.whole());
                let found = region(i).solve((&plan, w), memory, settings, options, places);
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
            let region = region(i);
            match found {
                Some(Split::Parts(found)) => region.commit(memory, tree, leaf, found)?,
                Some(Split::Whole) => {
                    done.whole.0 += 1;
                    done.whole.1 += region.members.len() as u64;
                }
                None => {}
            }
        }
        round = start..tree.len();
    }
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
    /// Into the communities Leiden found.
    Parts(Found),
    /// Not at all: to Leiden it is one community.
    Whole,
}

/// The communities Leiden found in a region: the community of each member, numbered
/// by smallest node, and their count, 2 or more.
struct Found {
    membership: NodeArray<u32>,
    count: u32,
}

impl Region<'_> {
    /// Leiden on the region's subgraph.
    fn solve<S: Source>(
        &self,
        graph: (&EdgeMap<'_, '_, S>, Weights<'_>),
        memory: &Memory,
        settings: Settings,
        options: &Options,
        places: (&[u32], &[u32]),
    ) -> Result<Split, Error> {
        let Induced {
            offsets,
            targets,
            weights,
        } = self.induced(graph, memory, places)?;
        let k = self.members.len();
        // What the entries weigh together, and the kept loops among them.
        let (mut all, mut loops) = (ExactSum::new(), ExactSum::new());
        let mut joined = false;
        for i in 0..k {
            for e in ix(offsets[i])..ix(offsets[i + 1]) {
                let x = weights.as_ref().map_or(1.0, |w| w[e]);
                all.add(x);
                if targets[e] as usize == i {
                    loops.add(x);
                } else {
                    joined |= x > 0.0;
                }
            }
        }
        // Leiden makes each node of a region with no weight between two of its nodes a
        // community of its own: that is no split for the map.
        if !joined {
            return Ok(Split::Whole);
        }
        let mut options = *options;
        if options.objective == Objective::Cpm {
            // 2L / (k(k − 1)): a list holds a pair in both directions and a kept loop
            // once, so 2L is what the entries and the loops weigh.
            all.merge(&loops);
            #[allow(clippy::cast_precision_loss)]
            let density = all.value() / (k as f64 * (k as f64 - 1.0));
            options.resolution = density;
        }
        let found = leiden_weighted(
            &Raw::new(offsets.whole(), targets.whole())?,
            (weights.as_ref()).map_or(EdgeWeights::Unit, |w| EdgeWeights::Pairs(w.whole())),
            memory,
            settings,
            &options,
        )?;
        Ok(if found.count > 1 {
            Split::Parts(Found {
                membership: found.membership,
                count: found.count,
            })
        } else {
            Split::Whole
        })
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

    /// The subgraph induced by the region, read by random access to the members' lists;
    /// `leaf` is the region of each node and `local` its place in `members`.
    fn induced<S: Source>(
        &self,
        (plan, w): (&EdgeMap<'_, '_, S>, Weights<'_>),
        memory: &Memory,
        (leaf, local): (&[u32], &[u32]),
    ) -> Result<Induced, Error> {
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
        let entries = ix(offsets[k]);
        let mut targets = array(memory, "region lists", entries, |_| 0_u32)?;
        let weighted = !matches!(w, Weights::Unit);
        let weights = array(
            memory,
            "region weights",
            if weighted { entries } else { 0 },
            |_| AtomicU64::new(0),
        )?;
        let cells = AtomicU32::from_mut_slice(targets.whole_mut());
        plan.frontier(nodes, |(): &mut (), row, _| {
            let mut at = ix(offsets[local[row.node.index()] as usize]);
            w.each(&row, |v, x| {
                if leaf[v.index()] == self.id {
                    cells[at].store(local[v.index()], Relaxed);
                    if weighted {
                        let x = if v == row.node { x / 2 } else { x };
                        weights[at].store(x, Relaxed);
                    }
                    at += 1;
                }
            });
        })?;
        #[expect(clippy::cast_precision_loss, reason = "rounded once, to 53 bits")]
        let weights = weighted
            .then(|| {
                settled(memory, "region weights", &weights, |x| {
                    x.load(Relaxed) as f64
                })
            })
            .transpose()?;
        Ok(Induced {
            offsets,
            targets,
            weights,
        })
    }
}

/// The subgraph of a region: a CSR, its nodes numbered by their place in the members, and
/// what each entry weighs where the pairs do not weigh 1, in units of the graph's scale.
struct Induced {
    offsets: NodeArray<u64>,
    targets: NodeArray<u32>,
    weights: Option<NodeArray<f64>>,
}
