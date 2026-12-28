// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `PageRank` and eigenvector centrality by pull power iteration.
//!
//! # The equation
//!
//! [`pagerank`] iterates S1 of `docs/spec/graph-semantics.md` § 5.1:
//!
//! ```text
//! x(v) = (1 − α)·t(v) + α·( Σ_u x(u)·A[u][v] / s(u)  +  t(v)·Σ_{u : s(u) = 0} x(u) )
//! ```
//!
//! `α` is the damping, `s(u) = Σ_v A[u][v]` the out-strength ([`strength`]), and `t` the
//! teleport vector: `1/n` everywhere, or uniform over the seeds of
//! [`PageRank::personalize`]. Rank held by dangling nodes follows `t`. `A` is the matrix
//! of § 3: a pair's weight, or 1 without weights; a kept loop is the entry `v` in the list
//! of `v`, and counts `2w` on an undirected graph and `w` on a directed one. A pair of
//! weight 0 counts nothing, and a node whose out-weights are all 0 is dangling.
//!
//! The result does not change when every weight is multiplied by the same factor. So
//! when a column's smallest positive weight or its strengths would leave the state's
//! range (an f32 weight of 1e39 or 1e-40, an f64 one of 1e-310 or 1e308), the iteration
//! multiplies every weight by one power of two, which is exact; a column that fits keeps
//! its bits. A column that no power of two brings into range is refused.
//!
//! Each iteration pulls along the [`PullLists::lists`]: the in-lists of a directed graph,
//! the lists of an undirected one. It starts from `1/n` everywhere.
//!
//! # Stopping
//!
//! An iteration's change is the L1 norm `Σ_v |x'(v) − x(v)|`. The iteration stops after
//! the first iteration whose change is below [`PageRank::tol`], or after
//! [`PageRank::max_iter`] iterations. With `tol = 0` it runs exactly `max_iter`
//! iterations: the LDBC Graphalytics `PageRank`, whose formula is S1 with uniform teleport
//! (`docs/spec/graph-semantics.md` § 5.1); LDBC asks for f64.
//!
//! Other tools stop differently. `NetworkX` stops when the L1 change is below `n·tol`, so
//! with its default `tol = 1e-6` a graph of more than 2 million nodes stops after one
//! iteration; its backend reproduces that, this API does not. igraph's default (PRPACK)
//! solves the linear system and has no iteration count. Iterated to convergence, all
//! three reach the fixed point: the oracle compares them within 1e-9.
//!
//! # Determinism
//!
//! The ranks are the same bits for any thread count, chunk size, batch size and source
//! (ADR 0014). Each node's sum over its list runs in one call, with four lanes fixed in
//! the code. The dangling mass, the change and the eigenvector's norm are exact sums
//! ([`ExactSum`]), so they do not depend on how nodes are grouped at all. f32 state
//! (`F = f32`, `precision="low"`) keeps the contributions in f32 and the global sums
//! exact.
//!
//! # Eigenvector centrality
//!
//! [`eigenvector`] runs the same pull, reductions and stopping rule on `y = x + A^T x`,
//! normalized to unit L2 norm after each iteration. The shift by `x` (as `NetworkX`'s
//! `eigenvector_centrality`) keeps a bipartite graph from oscillating and does not change
//! the eigenvector of the largest eigenvalue. `A` is the matrix of `PageRank`, a kept loop
//! included (`docs/spec/graph-semantics.md` § 5.1). On a graph where that eigenvalue is not
//! simple (two components with the same largest eigenvalue), the result is the limit
//! from the uniform start.

use everygraph_core::{ExactSum, Memory, NodeArray, to_f64 as float, usize_of};

use crate::degrees::{Loop, scaled_strengths};
use crate::edge_map::{
    EdgeMap, Error, NodeSet, PerNode, Row, Source, all, one_segment, one_segment_mut,
};
use crate::weights::Weights;

mod entry;
pub(crate) use entry::ENTRY;

/// The state precision of [`pagerank`]: `f64`, or `f32` for `precision="low"`.
pub trait Real: Copy + Send + Sync + PartialEq + 'static {
    /// Zero.
    const ZERO: Self;
    /// The binary exponents a strength or a contribution may reach, either way: well
    /// inside the normal range of the type.
    const EXPONENTS: i32;
    /// The nearest value to `x`.
    fn from_f64(x: f64) -> Self;
    /// The value as an `f64`, exactly.
    fn to_f64(self) -> f64;
    /// `self + other`.
    #[must_use]
    fn plus(self, other: Self) -> Self;
    /// `self * other`.
    #[must_use]
    fn times(self, other: Self) -> Self;
    /// `self / other`.
    #[must_use]
    fn over(self, other: Self) -> Self;
}

macro_rules! real {
    ($t:ty, $exponents:expr, $from:expr) => {
        impl Real for $t {
            const ZERO: Self = 0.0;
            const EXPONENTS: i32 = $exponents;
            #[inline(always)]
            fn from_f64(x: f64) -> Self {
                $from(x)
            }
            #[inline(always)]
            fn to_f64(self) -> f64 {
                self.into()
            }
            #[inline(always)]
            fn plus(self, other: Self) -> Self {
                self + other
            }
            #[inline(always)]
            fn times(self, other: Self) -> Self {
                self * other
            }
            #[inline(always)]
            fn over(self, other: Self) -> Self {
                self / other
            }
        }
    };
}

real!(f64, 1000, |x| x);
#[expect(
    clippy::cast_possible_truncation,
    reason = "rounding to f32 is the point"
)]
fn round_f32(x: f64) -> f32 {
    x as f32
}
real!(f32, 120, round_f32);

/// The lists that a power iteration pulls along, with their weights.
#[derive(Clone, Copy, Debug)]
pub struct PullLists<'p, 's, 'g, S: Source> {
    /// The in-lists of a directed graph; the lists of an undirected one.
    pub lists: &'p EdgeMap<'s, 'g, S>,
    /// One weight per entry of `lists`' source, in its entry order; `None`: every pair
    /// counts 1.
    pub weights: Option<Weights<'p>>,
    /// Whether the graph is directed. On an undirected graph a kept loop (the entry `v`
    /// in the list of `v`) counts twice.
    pub directed: bool,
}

/// The parameters of [`pagerank`], with the defaults of `docs/api-sketch.md` § 4.
#[derive(Clone, Copy, Debug)]
pub struct PageRank<'a> {
    /// The probability of following an edge, `α`.
    pub damping: f64,
    /// Stop after the first iteration whose L1 change is below this; 0: never early.
    pub tol: f64,
    /// Iterations at most.
    pub max_iter: u32,
    /// The seed nodes of a personalized `PageRank` (repeats count once); `None`: uniform
    /// teleport.
    pub personalize: Option<&'a [u32]>,
}

impl Default for PageRank<'_> {
    fn default() -> Self {
        Self {
            damping: 0.85,
            tol: 1e-6,
            max_iter: 100,
            personalize: None,
        }
    }
}

/// The parameters of [`eigenvector`].
#[derive(Clone, Copy, Debug)]
pub struct Eigenvector {
    /// Stop after the first iteration whose L1 change is below this; 0: never early.
    pub tol: f64,
    /// Iterations at most.
    pub max_iter: u32,
}

impl Default for Eigenvector {
    fn default() -> Self {
        Self {
            tol: 1e-6,
            max_iter: 100,
        }
    }
}

/// The result of a power iteration: one value per node, in node order.
#[derive(Debug)]
pub struct Ranks<F: Copy> {
    /// The values.
    pub values: NodeArray<F>,
    /// The iterations run.
    pub iterations: u32,
    /// The L1 change of the last iteration; infinite if none ran, or if `PageRank` ran
    /// with `tol = 0`, which does not compute it.
    pub change: f64,
}

/// The out-strength `s(u) = Σ_v A[u][v]` of every node, from its out-lists (the lists
/// of an undirected graph) and their weights: § 5.1's `s`, and the dangling test of
/// [`pagerank`]. The weights are scaled for f64 state (module documentation);
/// [`pagerank`] rescales the strengths for its own state.
///
/// # Errors
///
/// From the plan's source; [`Error::Invalid`] for weights that are not one per entry;
/// [`Error::Spread`] for weights that no power of two brings into range;
/// [`Error::Memory`] if the strengths do not fit in the budget.
pub fn strength<S: Source>(
    out: &EdgeMap<'_, '_, S>,
    weights: Option<Weights<'_>>,
    directed: bool,
    memory: &Memory,
) -> Result<NodeArray<f64>, Error> {
    let (column, scale) = match weights {
        Some(w) => (
            Some(w.of_entries(out.source().entries())?),
            w.scale(f64::EXPONENTS)?,
        ),
        None => (None, 1.0),
    };
    let own = if directed { Loop::Once } else { Loop::Twice };
    scaled_strengths(out, memory, column, scale, own)
}

/// `PageRank` by pull power iteration (module documentation): `strength` is
/// [`strength`] of the graph's out-lists.
///
/// # Errors
///
/// From the plan's source; [`Error::Argument`] for a damping outside `[0, 1]`, a `tol`
/// that is negative or NaN, an empty seed set or a seed that is not a node;
/// [`Error::Invalid`] if `strength` has fewer values than the nodes, or for weights that
/// are not one per entry; [`Error::Spread`] for weights that no power of two brings into
/// range; [`Error::Memory`] if the state does not fit in the budget.
pub fn pagerank<S: Source, F: Real>(
    g: &PullLists<'_, '_, '_, S>,
    strength: &[f64],
    p: &PageRank<'_>,
    memory: &Memory,
) -> Result<Ranks<F>, Error> {
    let plan = g.lists;
    let n = usize_of(plan.nodes());
    if !(0.0..=1.0).contains(&p.damping) {
        return Err(Error::Argument("damping: not between 0 and 1"));
    }
    check_tol(p.tol)?;
    // `strength` holds the weights scaled for f64; this state may need another power.
    let (column, adjust) = match g.weights {
        Some(w) => {
            let values = w.of_entries(plan.source().entries())?;
            let scale = w.scale(F::EXPONENTS)?;
            (Some((values, scale)), scale / w.scale(f64::EXPONENTS)?)
        }
        None => (None, 1.0),
    };
    let s = plan.per_node(strength)?;
    let seeds = match p.personalize {
        Some(ids) => Some(seed_set(plan, ids, memory)?),
        None => None,
    };
    let looped = match g.weights {
        None if !g.directed => loops_from_degrees(plan, s, memory)?,
        _ => loops(g, memory)?,
    };
    let inv_n = 1.0 / float(n as u64);
    let mut contrib = NodeArray::try_from_fn(memory, "pagerank contributions", n, |_| F::ZERO)?;
    let mut next = NodeArray::try_from_fn(memory, "pagerank next", n, |_| F::ZERO)?;
    let uniform = F::from_f64(inv_n);
    let mut rank = NodeArray::try_from_fn(memory, "pagerank", n, |_| uniform)?;
    let sinks: u64 = plan.vertices(one_segment_mut(&mut contrib)?, |sinks, c, i, v, _| {
        if s[v] == 0.0 {
            *sinks += 1;
        } else {
            c[i] = F::from_f64(inv_n / (s[v] * adjust));
        }
    })?;
    let mut dangling = float(sinks) * inv_n;
    let damping = F::from_f64(p.damping);
    // With `tol = 0` no change is needed, and the ranks only after the last iteration.
    let track = p.tol > 0.0;
    let (mut iterations, mut change) = (0, f64::INFINITY);
    while iterations < p.max_iter && change >= p.tol {
        let keep = track || iterations + 1 == p.max_iter;
        // `t(v)·((1 − α) + α·D)`, for the nodes where `t(v)` is not 0.
        let coef = (1.0 - p.damping) + p.damping * dangling;
        let base = F::from_f64(match &seeds {
            Some((_, count)) => coef / float(*count),
            None => coef * inv_n,
        });
        let c = plan.per_node(one_segment(&contrib)?)?;
        let out = (one_segment_mut(&mut next)?, one_segment_mut(&mut rank)?);
        // Exact sums, so one per worker: one per reduction block costs more
        // (`docs/FINDINGS.md`, "Constants of the code").
        let (_, kept) = plan.scan_keep(
            out,
            all,
            || (ExactSum::new(), ExactSum::new()),
            |(): &mut (), (next, rank), i, row, w| {
                let v = row.node;
                let teleport = match &seeds {
                    Some((set, _)) if !set.contains(v) => F::ZERO,
                    _ => base,
                };
                let r = teleport.plus(damping.times(pull(c, &row, column, looped.as_ref())));
                let sums = &mut *w.scratch;
                if track {
                    sums.1.add((r.to_f64() - rank[i].to_f64()).abs());
                }
                if keep {
                    rank[i] = r;
                }
                if s[v] == 0.0 {
                    sums.0.add(r.to_f64());
                    next[i] = F::ZERO;
                } else {
                    next[i] = r.over(F::from_f64(s[v] * adjust));
                }
            },
        )?;
        let (mut mass, mut moved) = (ExactSum::new(), ExactSum::new());
        for (d, m) in &kept {
            mass.merge(d);
            moved.merge(m);
        }
        dangling = mass.value();
        if track {
            change = moved.value();
        }
        std::mem::swap(&mut contrib, &mut next);
        iterations += 1;
    }
    Ok(Ranks {
        values: rank,
        iterations,
        change,
    })
}

/// Eigenvector centrality by the power iteration of the module documentation: the
/// eigenvector of the largest eigenvalue of `A^T` (in-lists), with unit L2 norm and no
/// negative value.
///
/// # Errors
///
/// From the plan's source; [`Error::Argument`] for a `tol` that is negative or NaN;
/// [`Error::Invalid`] for weights that are not one per entry; [`Error::Spread`] for weights
/// that no power of two brings into range; [`Error::Memory`] if the state does not fit in
/// the budget.
pub fn eigenvector<S: Source>(
    g: &PullLists<'_, '_, '_, S>,
    p: &Eigenvector,
    memory: &Memory,
) -> Result<Ranks<f64>, Error> {
    let plan = g.lists;
    let n = usize_of(plan.nodes());
    check_tol(p.tol)?;
    let column = match g.weights {
        Some(w) => Some((
            w.of_entries(plan.source().entries())?,
            w.scale(f64::EXPONENTS)?,
        )),
        None => None,
    };
    let looped = loops(g, memory)?;
    let start = 1.0 / float(n as u64);
    let mut x = NodeArray::try_from_fn(memory, "eigenvector", n, |_| start)?;
    let mut y = NodeArray::try_from_fn(memory, "eigenvector next", n, |_| 0.0)?;
    let (mut iterations, mut change) = (0, f64::INFINITY);
    while iterations < p.max_iter && change >= p.tol {
        let xs = plan.per_node(one_segment(&x)?)?;
        let squares: ExactSum = plan.scan(
            one_segment_mut(&mut y)?,
            all,
            |sq: &mut ExactSum, y, i, row, _| {
                let v = row.node;
                y[i] = xs[v] + pull(xs, &row, column, looped.as_ref());
                sq.add(y[i] * y[i]);
            },
        )?;
        let norm = squares.value().sqrt();
        let ys = plan.per_node(one_segment(&y)?)?;
        let moved: ExactSum =
            plan.vertices(one_segment_mut(&mut x)?, |d: &mut ExactSum, x, i, v, _| {
                let new = ys[v] / norm;
                ExactSum::add(d, (new - x[i]).abs());
                x[i] = new;
            })?;
        change = moved.value();
        iterations += 1;
    }
    Ok(Ranks {
        values: x,
        iterations,
        change,
    })
}

fn check_tol(tol: f64) -> Result<(), Error> {
    if tol >= 0.0 {
        Ok(())
    } else {
        Err(Error::Argument("tol: negative or NaN"))
    }
}

/// The seed set of a personalized `PageRank`, and the number of distinct seeds.
fn seed_set<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    ids: &[u32],
    memory: &Memory,
) -> Result<(NodeSet<'g>, u64), Error> {
    let set = plan.node_set(memory)?;
    let mut count = 0;
    for &id in ids {
        let v = plan
            .node(id)
            .ok_or(Error::Argument("personalize: a seed that is not a node"))?;
        count += u64::from(set.insert(v));
    }
    if count == 0 {
        return Err(Error::Argument("personalize: no seed"));
    }
    Ok((set, count))
}

/// The nodes with a kept loop on an undirected graph, which count it twice; `None` if
/// there are none, or the graph is directed.
fn loops<'g, S: Source>(
    g: &PullLists<'_, '_, 'g, S>,
    memory: &Memory,
) -> Result<Option<NodeSet<'g>>, Error> {
    if g.directed {
        return Ok(None);
    }
    let set = g.lists.node_set(memory)?;
    let found: u64 = g.lists.scan((), all, |found: &mut u64, (), _, row, _| {
        if row.list.contains(&row.node) {
            set.insert(row.node);
            *found += 1;
        }
    })?;
    Ok((found > 0).then_some(set))
}

/// [`loops`] of an undirected graph without weights, from its strengths: the strength
/// of `v` is its degree plus the number of its loops ([`strength`]), so no list is read.
fn loops_from_degrees<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    strength: PerNode<'_, 'g, f64>,
    memory: &Memory,
) -> Result<Option<NodeSet<'g>>, Error> {
    let set = plan.node_set(memory)?;
    let found: u64 = plan.vertices((), |found: &mut u64, (), _, v, degree| {
        if strength[v] != f64::from(degree) {
            set.insert(v);
            *found += 1;
        }
    })?;
    Ok((found > 0).then_some(set))
}

/// `Σ_u x(u)·A[u][v]` over the list of `v` in `row`, the weights multiplied by their
/// scale: four lanes, then the second count of a kept loop on an undirected graph.
#[inline(always)]
fn pull<'g, F: Real>(
    x: PerNode<'_, 'g, F>,
    row: &Row<'_, 'g>,
    weights: Option<(&[f64], f64)>,
    looped: Option<&NodeSet<'g>>,
) -> F {
    let list = row.list;
    let (mut s0, mut s1, mut s2, mut s3) = (F::ZERO, F::ZERO, F::ZERO, F::ZERO);
    match weights {
        None => {
            let mut quads = list.chunks_exact(4);
            for q in &mut quads {
                s0 = s0.plus(x[q[0]]);
                s1 = s1.plus(x[q[1]]);
                s2 = s2.plus(x[q[2]]);
                s3 = s3.plus(x[q[3]]);
            }
            for &u in quads.remainder() {
                s0 = s0.plus(x[u]);
            }
        }
        Some((w, scale)) => {
            let w = &w[row.entries()];
            let term = |e: usize| x[list[e]].times(F::from_f64(w[e] * scale));
            let quads = list.len() / 4 * 4;
            for e in (0..quads).step_by(4) {
                s0 = s0.plus(term(e));
                s1 = s1.plus(term(e + 1));
                s2 = s2.plus(term(e + 2));
                s3 = s3.plus(term(e + 3));
            }
            for e in quads..list.len() {
                s0 = s0.plus(term(e));
            }
        }
    }
    let sum = s0.plus(s1).plus(s2.plus(s3));
    match looped {
        Some(set) if set.contains(row.node) => sum.plus(loop_pull(x, row, weights)),
        _ => sum,
    }
}

/// `x(v)·w` for the loop entries of `v`, the second half of its `2w`.
#[cold]
fn loop_pull<'g, F: Real>(
    x: PerNode<'_, 'g, F>,
    row: &Row<'_, 'g>,
    weights: Option<(&[f64], f64)>,
) -> F {
    let v = row.node;
    let w = match weights {
        Some((w, scale)) => row
            .list
            .iter()
            .zip(&w[row.entries()])
            .filter(|&(&u, _)| u == v)
            .fold(0.0, |s, (_, &w)| s + w * scale),
        None => float(row.list.iter().filter(|&&u| u == v).count() as u64),
    };
    x[v].times(F::from_f64(w))
}
