// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The steps of one level of Leiden: strengths, local moving, refinement, and the split
//! of disconnected communities.
//!
//! # Weights
//!
//! Every weight is an integer in the units of the adjacency matrix `A` of
//! `docs/spec/graph-semantics.md` § 3: an entry to another node holds `A[u][v]`, an
//! entry of a node to itself holds `A[v][v]` = twice the loop's weight. At level 0 the
//! graph is unweighted (1 per entry, 2 per kept loop) or its real weights are scaled to
//! integers (`crate::weights`). At coarser levels each entry holds the sum of `A`
//! between two communities, and the diagonal entry the sum inside one. So every sum
//! here (strengths, community volumes, quotient weights) is exact in any order
//! (`docs/spec/graph-semantics.md` § 5.5), and the deterministic result does not depend on
//! threads, chunking or the source. Gains are `f64` expressions of these exact
//! integers.
//!
//! # Objectives
//!
//! The gain of moving `u` into community `D` is `A[u][D] − γ·c·m_u·M_D`, in the units
//! of `A`: `m` is a node's mass and `M` its community's, `c` the coefficient of
//! [`Ctx`]. For modularity the mass is the strength and `c = 1/2W`; for the Constant
//! Potts Model the mass is the node count and `c = 2^s`, the scale of the weights.
//! Directed modularity (Leicht and Newman 2008) adds `γ·c·d_u·D_D`, where `d = s⁺ − s⁻`
//! is a node's skew and `D` its community's: with `k = s⁺ + s⁻`,
//! `s⁺_u·S⁻_D + s⁻_u·S⁺_D = (k_u·K_D − d_u·D_D) / 2`.
//!
//! # Deterministic mode
//!
//! A sweep visits the nodes in sub-rounds; their count per level is
//! `clamp(next_pow2(m / 65,536), 4, 1,024)` (ADR 0015). In local moving a sub-round is
//! drawn from the seed for each block of nodes: a run of consecutive nodes that holds
//! about `E` entries of positive weight, cut at the multiples of `E` of the prefix sums
//! of those entries ([`block_shift`] gives `E`). So a sub-round reads whole runs of
//! lists, and a sweep reads each list once, whatever the source. In a sub-round every
//! node decides against the state frozen at its start; the moves are then committed with
//! commutative integer updates. A sub-round of fewer than 1,024 nodes runs on the calling
//! thread.
//!
//! Refinement draws a sub-round for each of the same blocks, once more, and so reads a list
//! at most once, or twice where it is tried in a table and finds more refined communities
//! than the table holds. It reads every list once before that, for the cuts: the weight
//! between each refined community and the rest of its community. One worker visits a block, in id
//! order: each of its nodes that is still alone decides on the state frozen at the start of the
//! sub-round and on the joins of the block before it, which no other block sees. At the end every
//! join is made, but one into the community of a node that itself joined another in the sub-round:
//! that is a node of another block, as in its own block it was no longer alone. The nodes whose
//! row is too wide for a table decide after that, one after another in id order, each on the state
//! that the one before left.
//!
//! In local moving, neighbours in one block decide together, and pairs of their moves can
//! undo each other: one node goes from `C` to `D` while another goes from `D` to `C`. Swap
//! prevention (after Krause et al. 2025, § 6) keeps, in such a sub-round, only the
//! direction whose moves gain more in total (on a tie, the moves to the smaller label)
//! and cancels the others: such a node stays, stays active, and its gain does not
//! count. Two singletons never swap either: one only joins the other if the other's
//! label is smaller. Then, of the nodes that join one community at once, only as many as gain
//! together do, the largest gain first: each counted the community without the others. Two that
//! join lose `2·γ·c·m·m` of what they counted; an edge between them would give some of it back,
//! and is not looked at.
//!
//! What this rests on and what it does not promise. The gains are fixed-point integers
//! of at least 0 ([`Gain`]), added with saturation, so a pair's total does not depend on
//! the order of its moves. A CPM gain has no bound: when both totals of a pair saturate,
//! the tie falls to the label rule. Only cycles of two communities are prevented; longer
//! cycles (`C` to `D` to `E` to `C`) are not, nor a join into a community that the node which
//! drew it leaves. So a sweep can still lose, as it can in the fast mode; a level that ends below
//! its start is given up, and keeps the communities that it began with (`leiden::level`). A node
//! woken by a move that is then
//! cancelled stays woken: the cancelled node stays active, so its neighbourhood is looked
//! at again either way. Local moving ends when a sweep gains a small share of what the first one
//! gained, or after [`MAX_SWEEPS`], and a sweep may end with cancelled nodes still active.
//!
//! Here `m` is the number of nodes with an entry of positive weight, and every draw is
//! counted by a node's place among them ([`Ranks`]) or by its block, cut from the
//! entries of positive weight alone: a node without one never moves and no node joins
//! it. A zero weight is no edge: the blocks do not count it, local moving and refinement
//! skip a candidate with no weight to it, the stopping rule counts a node with no
//! positive weight to another as alone, and the split into connected components follows
//! only entries of positive weight. Ties go by the draws of the labels, then by the
//! labels' order, and a community starts named by its smallest node. So the result does
//! not depend on the nodes without an entry, nor on the ids beyond their order: a view
//! as a mask over its graph and the same view materialized give the same communities
//! (ADR 0014).
//!
//! # Fast mode
//!
//! A sweep visits blocks of 64 consecutive ids in a seeded random order and applies
//! each move at once; the heavy nodes are visited after it by one thread ([`heavy`]).
//! Its result depends on the schedule. A node may also decide on a neighbour's old
//! community and miss the wake-up of that neighbour's move (its flag is cleared while
//! the neighbour writes): like the other races of the mode, a cost in quality, and the
//! sweep can stop while such a node still has a move.
//!
//! [`block_shift`]: schedule::block_shift
//! [`Gain`]: moving::Gain
//! [`heavy`]: moving::heavy

mod moving;
mod refine;
mod schedule;
mod strengths;

use std::num::NonZeroUsize;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, NodeArray, par};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, NodeCells, Row, Source, all};

use crate::array::{Whole, array};
use crate::hierarchy::StoredWeights;
use crate::leiden::{Mode, Options};
use crate::weights::quantize;

pub(crate) use moving::{Moving, local_move};
pub(crate) use refine::{Refining, refine};
pub(crate) use schedule::Schedule;
pub(crate) use strengths::{Strengths, strengths};

/// Sweeps of local moving per level, at most.
pub(crate) const MAX_SWEEPS: u32 = 20;
/// Sub-rounds with fewer nodes run on the calling thread.
pub(crate) const SERIAL: usize = 1024;
/// A node is heavy when its strength is above `2W / HEAVY` ([`heavy`]).
///
/// [`heavy`]: moving::heavy
const HEAVY: u64 = 1000;
/// Gains are added as fixed-point integers with this unit, 2^-50: exact in any order.
const GAIN_SCALE: f64 = 1_125_899_906_842_624.0;
/// Ids per block of the fast mode's visiting order (ADR 0015).
const ORDER_BLOCK: u32 = 64;
/// A block of local moving's schedule holds at most `2^MAX_BLOCK_SHIFT` entries
/// ([`block_shift`]).
///
/// [`block_shift`]: schedule::block_shift
const MAX_BLOCK_SHIFT: u32 = 14;
/// A block holds at most `1 / BLOCKS_PER_ROUND` of the entries of an average sub-round
/// ([`block_shift`]). A choice, not a measurement: #1057 has the trial of
/// 8, 32 and 128.
///
/// [`block_shift`]: schedule::block_shift
const BLOCKS_PER_ROUND: u64 = 32;
/// Nodes per task when a sub-round's nodes are taken or its moves committed: a
/// sub-round of 1,024 nodes or more is spread over every thread.
const ROUND_GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 10).expect("non-zero");

/// The weights of a level's entries, in the units of `A`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Weights<'a> {
    /// 1 per entry and 2 per loop: level 0, an unweighted graph.
    Unit,
    /// One value per entry: a quotient graph in memory, whose weights add up to less than
    /// 2^32 ([`narrow`](Self::narrow)), or
    Narrow(&'a [u32]),
    /// to any total.
    Entries(&'a [u64]),
    /// Real weights, one per entry (`crate::weights`): `A` = `round(w·unit)`, twice that
    /// for a loop.
    Scaled { w: &'a [f64], unit: f64 },
    /// The undirected projection of a directed graph (`crate::weights`): `A[u][v]` =
    /// `round(out·unit) + round(inn·unit)`.
    Directed {
        out: &'a [f64],
        inn: &'a [f64],
        unit: f64,
    },
    /// A stored quotient graph, whose entries hold `w(p)`: `A` is that, and twice that for a
    /// loop. Checked whole before use.
    Stored(StoredWeights<'a>),
}

impl Weights<'_> {
    /// Whether the weights of a graph of `nodes` nodes and `entries` entries add up to less
    /// than 2^32, whatever they are, so that every sum of them fits in 4 bytes, and in its
    /// quotient graphs as well: without weights each entry gives 1, and each node has one
    /// loop at most, which gives 2.
    pub(crate) fn narrow(self, nodes: u32, entries: u64) -> bool {
        match self {
            Self::Unit => entries.saturating_add(nodes.into()) <= u32::MAX.into(),
            Self::Narrow(_) => true,
            _ => false,
        }
    }

    /// Calls `f(v, A[u][v])` for each entry of `row`, where `u = row.node`.
    #[inline(always)]
    pub(crate) fn each<'g>(self, row: &Row<'_, 'g>, mut f: impl FnMut(Node<'g>, u64)) {
        match self {
            Self::Unit => {
                for &v in row.list {
                    f(v, if v == row.node { 2 } else { 1 });
                }
            }
            Self::Narrow(w) => {
                for (&v, &x) in row.list.iter().zip(&w[row.entries()]) {
                    f(v, x.into());
                }
            }
            Self::Entries(w) => {
                for (&v, &x) in row.list.iter().zip(&w[row.entries()]) {
                    f(v, x);
                }
            }
            Self::Scaled { w, unit } => {
                for (&v, &x) in row.list.iter().zip(&w[row.entries()]) {
                    let a = quantize(x, unit);
                    f(v, if v == row.node { 2 * a } else { a });
                }
            }
            Self::Directed { out, inn, unit } => {
                let r = row.entries();
                for ((&v, &o), &i) in row.list.iter().zip(&out[r.clone()]).zip(&inn[r]) {
                    f(v, quantize(o, unit) + quantize(i, unit));
                }
            }
            Self::Stored(weights) => {
                let weights = weights
                    .starting_at(row.first_entry)
                    .expect("they were checked");
                for (&v, x) in row.list.iter().zip(weights) {
                    // A reader refuses a stored quotient of 2^62 events or more
                    // (`hierarchy::check`): its sums never reach 2^64.
                    let twice = x.saturating_mul(2);
                    f(v, if v == row.node { twice } else { x });
                }
            }
        }
    }
}

/// A level's graph: its plan, its weights, its strengths, and its nodes' masses and
/// skews (see "Objectives").
pub(crate) struct LevelGraph<'a, 's, 'g, S: Source> {
    pub(crate) plan: &'a EdgeMap<'s, 'g, S>,
    pub(crate) w: Weights<'a>,
    pub(crate) k: &'a [u64],
    mass: &'a [u64],
    skew: Option<&'a [i64]>,
    entries: Option<&'a [u32]>,
}

impl<S: Source> Clone for LevelGraph<'_, '_, '_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Source> Copy for LevelGraph<'_, '_, '_, S> {}

impl<'a, 's, 'g, S: Source> LevelGraph<'a, 's, 'g, S> {
    pub(crate) fn new(plan: &'a EdgeMap<'s, 'g, S>, w: Weights<'a>, k: &'a Strengths) -> Self {
        Self {
            plan,
            w,
            k: k.of.whole(),
            mass: k.mass(),
            skew: k.skew.as_ref().map(Whole::whole),
            entries: k.entries.as_ref().map(Whole::whole),
        }
    }

    /// The entries of positive weight of node `v`.
    fn entries(&self, v: u32) -> u64 {
        match self.entries {
            Some(e) => u64::from(e[v as usize]),
            None => u64::from(self.plan.degree(node(self.plan, v))),
        }
    }

    /// The node of id `v`: a community label is always one.
    fn node(&self, v: u32) -> Node<'g> {
        node(self.plan, v)
    }
}

/// Where a step runs: the options, the graph's total weight, the objective's
/// coefficient and the position of the level in the run, which names every random draw
/// (`everygraph_core::rng`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ctx<'o> {
    pub(crate) options: &'o Options,
    /// The sum of all strengths, `2W`.
    pub(crate) total: u64,
    /// `c` of "Objectives": `1 / 2W` for modularity, `2^s` for the Constant Potts Model.
    pub(crate) coefficient: f64,
    /// The scale `s` of the weights (`crate::weights`).
    pub(crate) weight_scale: Option<i32>,
    pub(crate) level: u32,
    pub(crate) iteration: u32,
}

impl Ctx<'_> {
    fn det(&self) -> bool {
        self.options.mode == Mode::Deterministic
    }

    fn inv_total(&self) -> f64 {
        1.0 / self.total as f64
    }

    fn counter(&self, entity: u32) -> [u32; 4] {
        [entity, self.level, self.iteration, 0]
    }
}

/// Whether label `a` goes before label `b` as a candidate of equal value, for a node
/// whose draw is `mine`: by the labels' draws in `salt`, then by their order. A total
/// order that changes with the seed and not with the ids (module documentation).
fn before(salt: &[u32], mine: u32, a: u32, b: u32) -> bool {
    let key = |x: u32| (salt[x as usize] ^ mine).wrapping_mul(0x9E37_79B1);
    (key(a), a) < (key(b), b)
}

/// The candidate of the largest value seen, and on a tie the one that goes [`before`]: its
/// value, its label and the weight to it.
#[derive(Clone, Copy, Debug, Default)]
struct Best(Option<(f64, u32, u64)>);

impl Best {
    /// Weighs `one`, a value, a label and its weight, for a node whose draw is `mine`.
    #[inline]
    fn offer(&mut self, salt: &[u32], mine: u32, one: (f64, u32, u64)) {
        let (value, d, _) = one;
        let better = |(b, bd, _)| value > b || (value == b && before(salt, mine, d, bd));
        if self.0.is_none_or(better) {
            self.0 = Some(one);
        }
    }

    /// The better of two.
    fn merge(mut self, salt: &[u32], mine: u32, other: Self) -> Self {
        if let Some(other) = other.0 {
            self.offer(salt, mine, other);
        }
        self
    }
}

/// Nodes per block of [`Ranks`].
const RANK_BLOCK: NonZeroUsize = NonZeroUsize::new(1 << 16).expect("non-zero");

/// The nodes of a level with an entry of positive weight (a positive strength), numbered
/// from 0 in id order: the counter of every draw.
pub(crate) struct Ranks<'k> {
    k: &'k [u64],
    /// The number of the first such node of each block of [`RANK_BLOCK`] nodes, and
    /// the count after the last block.
    starts: Vec<u32>,
}

impl<'k> Ranks<'k> {
    pub(crate) fn new(k: &'k [u64]) -> Self {
        let counts = par::map_ranges(k.len(), RANK_BLOCK, |r| {
            let c = k[r].iter().filter(|&&s| s > 0).count();
            u32::try_from(c).expect("a node count")
        });
        let starts = std::iter::once(0)
            .chain(counts.iter().scan(0, |at, &c| {
                *at += c;
                Some(*at)
            }))
            .collect();
        Self { k, starts }
    }

    /// How many nodes have an entry.
    pub(crate) fn count(&self) -> u32 {
        *self.starts.last().expect("never empty")
    }

    fn blocks(&self) -> usize {
        self.starts.len() - 1
    }

    /// Calls `f(v, r)` for each node `v` with an entry in block `b`, in order, where
    /// `r` is its number.
    fn each(&self, b: usize, mut f: impl FnMut(u32, u32)) {
        let first = b * RANK_BLOCK.get();
        let nodes = first..(first + RANK_BLOCK.get()).min(self.k.len());
        let mut r = self.starts[b];
        for (v, &s) in nodes.clone().zip(&self.k[nodes]) {
            if s > 0 {
                f(u32::try_from(v).expect("a node id"), r);
                r += 1;
            }
        }
    }

    /// One value per node: `f(r)` for the node of number `r`, `T::default()` for a node
    /// without an entry.
    fn column<T: Copy + Default + Send + Sync>(
        &self,
        memory: &Memory,
        purpose: &'static str,
        f: impl Fn(u32) -> T + Sync,
    ) -> Result<NodeArray<T>, Error> {
        let mut out = array(memory, purpose, self.k.len(), |_| T::default())?;
        par::for_each_chunk_mut(out.whole_mut(), RANK_BLOCK, |first, chunk| {
            self.each(first / RANK_BLOCK, |v, r| {
                chunk[v as usize - first] = f(r);
            });
        });
        Ok(out)
    }
}

/// `x` as a float. Every weight sum is below 2^62 (`strengths`), so the signed
/// conversion is exact in range, and it is one instruction where the unsigned one is
/// several.
#[inline]
fn real(x: u64) -> f64 {
    #[expect(clippy::cast_possible_wrap, reason = "below 2^62")]
    let x = x as i64;
    signed(x)
}

/// `x` as a float, rounded to nearest: a skew or a cut, below 2^62 in magnitude.
#[inline]
fn signed(x: i64) -> f64 {
    x as f64
}

/// The node of id `v` of a plan: a community label is always one.
fn node<'g, S: Source>(plan: &EdgeMap<'_, 'g, S>, v: u32) -> Node<'g> {
    plan.node(v).expect("a community label is a node")
}

/// The connected components inside the communities of `label`, through the entries of
/// positive weight: each node's label becomes the smallest node of its component,
/// whatever order the joins land in.
pub(crate) fn split<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    w: Weights<'_>,
    label: &NodeCells<'g>,
) -> Result<NodeCells<'g>, Error> {
    let parent = plan.node_cells(memory)?;
    plan.scan((), all, |(): &mut (), (), _, row, _| {
        let (u, c) = (row.node, label.load(row.node, Relaxed));
        w.each(&row, |v, x| {
            if x > 0 && v < u && label.load(v, Relaxed) == c {
                parent.unite(u, v);
            }
        });
    })?;
    parent.flatten();
    Ok(parent)
}

#[cfg(test)]
mod tests;
