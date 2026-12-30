// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Local moving.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64};

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Memory, NodeArray, index, par, widen};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, NodeCells, RUN_ENTRIES, Reduce, Source};

use super::schedule::{Together, drive, most_nodes, parts, take};
use super::{
    Best, Ctx, GAIN_SCALE, HEAVY, LevelGraph, MAX_SWEEPS, ROUND_GRAIN, Ranks, SERIAL, Schedule,
    Strengths, node, real, signed,
};
use crate::aggregate::Failed;
use crate::array::{GRAIN, Whole, array};
use crate::leiden::step;
use crate::shared::{Sums, visit};
use crate::table::Tables;

/// The gains of a sweep as a fixed-point integer, added with saturation: exact in any
/// order. For modularity a move's claimed gain is positive and at most
/// `2(1 + γ)·k_u / 2W`, so a sweep's gains add to at most `2(1 + γ)`, below 2^64 in
/// these units for the resolutions `leiden` accepts; a CPM gain has no such bound.
#[derive(Clone, Copy, Debug)]
pub(super) struct Gain(pub(super) u64);

impl Gain {
    pub(super) fn of(gain: f64) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "positive; saturates at 2^64 - 1"
        )]
        let units = (gain * GAIN_SCALE) as u64;
        Self(units)
    }
}

impl Reduce for Gain {
    const ZERO: Self = Self(0);
    fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

/// The local-moving state of a level: each node's community, and per community its
/// mass, its skew (directed modularity) and (deterministic mode) its size.
pub(crate) struct Moving<'g> {
    pub(crate) comm: NodeCells<'g>,
    /// Each node's draw for its ties, made once per level.
    pub(super) salt: NodeArray<u32>,
    pub(crate) sigma: NodeArray<AtomicU64>,
    pub(super) delta: NodeArray<AtomicI64>,
    size: NodeArray<AtomicU32>,
    pub(super) active: NodeArray<AtomicBool>,
}

impl<'g> Moving<'g> {
    /// Every node in the community of `bound` (its own when `None`), named by its
    /// smallest node, and every node active.
    pub(crate) fn new<S: Source>(
        plan: &EdgeMap<'_, 'g, S>,
        memory: &Memory,
        k: &Strengths,
        ranks: &Ranks<'_>,
        bound: Option<&[u32]>,
        ctx: &Ctx<'_>,
    ) -> Result<Self, Error> {
        let (n, det) = (plan.nodes() as usize, ctx.det());
        let skews = if k.skew.is_some() { n } else { 0 };
        let delta = array(memory, "community skews", skews, |_| AtomicI64::new(0))?;
        let comm = plan.node_cells(memory)?;
        let salt = ranks.column(memory, "tie draws", |r| {
            let bits = draw(ctx.options.seed, Purpose::LEIDEN_TIE, ctx.counter(r));
            u32::try_from(bits >> 32).expect("32 bits")
        })?;
        let sigma = array(memory, "community volumes", n, |_| AtomicU64::new(0))?;
        let per = if det { n } else { 0 };
        let size = array(memory, "community sizes", per, |_| AtomicU32::new(0))?;
        let active = array(memory, "active nodes", n, |_| AtomicBool::new(true))?;
        if let Some(b) = bound {
            let least = array(memory, "least members", n, |_| AtomicU32::new(u32::MAX))?;
            plan.vertices((), |(): &mut (), (), _, v, _| {
                least[b[v.index()] as usize].fetch_min(v.get(), Relaxed);
            })?;
            plan.vertices((), |(): &mut (), (), _, v, _| {
                let first = least[b[v.index()] as usize].load(Relaxed);
                comm.store(v, node(plan, first), Relaxed);
            })?;
        }
        let st = Self {
            comm,
            salt,
            sigma,
            delta,
            size,
            active,
        };
        st.count(plan, k)?;
        Ok(st)
    }

    /// Its communities; the rest is given back.
    pub(crate) fn into_communities(self) -> NodeCells<'g> {
        self.comm
    }

    /// Gives back what refinement does not read.
    pub(crate) fn end(&mut self, memory: &Memory) -> Result<(), Error> {
        self.size = array(memory, "community sizes", 0, |_| AtomicU32::new(0))?;
        self.active = array(memory, "active nodes", 0, |_| AtomicBool::new(false))?;
        Ok(())
    }

    /// Adds each node's mass, skew and size to its community's.
    fn count<S: Source>(&self, plan: &EdgeMap<'_, 'g, S>, k: &Strengths) -> Result<(), Error> {
        let det = !self.size.is_empty();
        let (sigma, delta, size) = (self.sigma.whole(), self.delta.whole(), self.size.whole());
        let mass = k.mass();
        plan.vertices((), |(): &mut (), (), _, v, _| {
            let c = self.comm.load(v, Relaxed).index();
            sigma[c].fetch_add(mass[v.index()], Relaxed);
            if let Some(d) = &k.skew {
                delta[c].fetch_add(d[v.index()], Relaxed);
            }
            if det {
                size[c].fetch_add(1, Relaxed);
            }
        })
    }
}

/// What local moving did.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Moved {
    pub(crate) sweeps: u32,
    pub(crate) moves: u64,
    pub(crate) parallel_rounds: u64,
    pub(crate) serial_rounds: u64,
    pub(crate) heavy: u32,
}

/// A decision of local moving in the deterministic mode: `node` leaves its community for
/// another, for `gain`.
#[derive(Clone, Copy, Debug)]
#[repr(C, packed(4))]
pub(super) struct Move {
    /// What [`commit`] sorts by: the two communities, the smaller in the high half; then, once no
    /// two moves swap, the one that it joins.
    key: u64,
    gain: Gain,
    node: u32,
}

impl Move {
    /// No move: it ends those of a part.
    const NONE: Self = Self {
        key: u64::MAX,
        gain: Gain::ZERO,
        node: u32::MAX,
    };

    /// The move of `node` from its community `from` to `to`.
    pub(super) fn new(node: u32, from: u32, to: u32, gain: Gain) -> Self {
        Self {
            key: u64::from(from.min(to)) << 32 | u64::from(from.max(to)),
            gain,
            node,
        }
    }

    /// Where it goes from the community `from`, one of its two.
    fn to(&self, from: u32) -> u32 {
        #[expect(clippy::cast_possible_truncation, reason = "the halves of a pair")]
        let (small, large) = ((self.key >> 32) as u32, self.key as u32);
        if from == small { large } else { small }
    }

    /// Puts the moves of each part of `moves` after those of the part before, and returns
    /// their number. A part ends at the next of `ends`, and its moves at [`NONE`](Self::NONE)
    /// before that.
    fn gather(moves: &mut [Self], ends: &[usize]) -> usize {
        let (mut made, mut first) = (0, 0);
        for &end in ends {
            for at in first..end {
                if moves[at].node == Self::NONE.node {
                    break;
                }
                moves[made] = moves[at];
                made += 1;
            }
            first = end;
        }
        if let Some(end) = moves.get_mut(made) {
            *end = Self::NONE;
        }
        made
    }
}

/// The most bytes that a sub-round of local moving takes on a level of at most `nodes` nodes, in
/// the deterministic mode: its nodes still active, but for the ends of their lists, and their
/// moves.
pub(crate) fn moves_bytes(nodes: u64) -> u64 {
    most_nodes(nodes) * widen(size_of::<Node<'_>>() + size_of::<Move>())
}

/// Cancels the moves into a community that lose together (module documentation), where the key of
/// each is the one that it joins. They are put in the order of those, the largest gain first.
fn hold_back<S: Source>(g: LevelGraph<'_, '_, '_, S>, moves: &mut [Move], ctx: &Ctx<'_>) {
    // In the units of a gain, for each two that join: `2γ·c·(m·m − d·d) / 2W`.
    let unit = ctx.options.resolution * ctx.coefficient * ctx.inv_total() * GAIN_SCALE;
    moves.sort_unstable_by_key(|m| (m.key, Reverse(m.gain.0), m.node));
    for joining in moves.chunk_by_mut(|a, b| a.key == b.key) {
        if joining.len() == 1 || joining[0].key == Move::NONE.key {
            continue;
        }
        // The gain, and the sum and the sum of squares of the masses and of the skews.
        let (mut gain, mut sums, mut kept) = (0.0, [0.0; 4], 0);
        for (i, m) in joining.iter().enumerate() {
            let mass = real(g.mass[m.node as usize]);
            let skew = g.skew.map_or(0.0, |s| signed(s[m.node as usize]));
            gain += m.gain.0 as f64;
            for (sum, x) in sums.iter_mut().zip([mass, mass * mass, skew, skew * skew]) {
                *sum += x;
            }
            let [mass, masses, skew, skews] = sums;
            if gain >= unit * ((mass * mass - masses) - (skew * skew - skews)) {
                kept = i + 1;
            }
        }
        joining[kept..]
            .iter_mut()
            .for_each(|m| m.key = Move::NONE.key);
    }
}

/// Commits `moves` but those that undo each other or lose together (module documentation), and
/// returns the gain and the number of the moves made. A cancelled node stays active. The moves
/// are put in the order of their pairs of communities, so that those which undo each other are
/// together.
pub(super) fn commit<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    st: &Moving<'g>,
    moves: &mut [Move],
    ctx: &Ctx<'_>,
) -> (Gain, u64) {
    let from = |m: &Move| st.comm.load(node(g.plan, m.node), Relaxed).get();
    moves.sort_unstable_by_key(|m| m.key);
    for between in moves.chunk_by_mut(|a, b| a.key == b.key) {
        // The gains to the larger of the two, and to the smaller.
        let up = |m: &Move| from(m) < m.to(from(m));
        let mut gains: [Option<Gain>; 2] = [None; 2];
        for m in &*between {
            let gain = &mut gains[usize::from(up(m))];
            *gain = Some(gain.unwrap_or(Gain::ZERO).add(m.gain));
        }
        // Whether those to the larger are the weaker, when some go each way.
        let weaker = match gains {
            [Some(down), Some(rise)] => Some(rise.0 <= down.0),
            _ => None,
        };
        for m in between {
            m.key = if weaker == Some(up(m)) {
                Move::NONE.key
            } else {
                m.to(from(m)).into()
            };
        }
    }
    hold_back(g, moves, ctx);
    let apply = |moves: &[Move]| {
        let mut done = (Gain::ZERO, 0);
        for m in moves {
            if m.key == Move::NONE.key {
                st.active[m.node as usize].store(true, Relaxed);
            } else {
                relocate(
                    g,
                    st,
                    node(g.plan, m.node),
                    node(g.plan, u32::try_from(m.key).expect("a label")),
                    true,
                );
                done = done.add((m.gain, 1));
            }
        }
        done
    };
    if moves.len() < SERIAL {
        apply(moves)
    } else {
        par::map_ranges(moves.len(), ROUND_GRAIN, |r| apply(&moves[r]))
            .into_iter()
            .fold(<(Gain, u64)>::ZERO, Reduce::add)
    }
}

/// Marks the neighbours of a node that moved as active.
#[inline]
fn wake(active: &[AtomicBool], list: &[Node<'_>]) {
    for &v in list {
        let a = &active[v.index()];
        if !a.load(Relaxed) {
            a.store(true, Relaxed);
        }
    }
}

/// The key of the entries of `u` in local moving: the community of the other node.
fn key<'g>(st: &Moving<'g>, u: Node<'g>) -> impl Fn(Node<'g>) -> Option<u32> + Copy + Sync {
    move |v| (v != u).then(|| st.comm.load(v, Relaxed).get())
}

/// The best move of `u`, whose weights to the communities are `sums`, against the current
/// state, and its gain in modularity on that state; `None` to stay.
#[inline]
fn decide<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    u: Node<'g>,
    st: &Moving<'g>,
    sums: &impl Sums,
    ctx: &Ctx<'_>,
) -> Result<Option<(Node<'g>, f64)>, Error> {
    let m = g.mass[u.index()];
    let c = st.comm.load(u, Relaxed).get();
    let (sigma, delta, sizes, salts) = (
        st.sigma.whole(),
        st.delta.whole(),
        st.size.whole(),
        st.salt.whole(),
    );
    let gamma = ctx.options.resolution;
    let f = gamma * real(m) * ctx.coefficient;
    let skew = g.skew.map(|s| {
        let su = s[u.index()];
        (su, gamma * signed(su) * ctx.coefficient)
    });
    // The value of `u` in `d` without itself: "Objectives".
    let value_in = |kud: u64, d: u32| {
        let own = d == c;
        let sigma = sigma[d as usize].load(Relaxed);
        let v = real(kud) - f * real(if own { sigma.saturating_sub(m) } else { sigma });
        match skew {
            None => v,
            Some((su, h)) => {
                let delta = delta[d as usize].load(Relaxed);
                v + h * signed(if own { delta - su } else { delta })
            }
        }
    };
    let salt = salts[u.index()];
    // The weight to its own community, and the best of the others.
    let (stay, mut best) = sums.fold(
        |(stay, best): &mut (u64, Best), d, kud| {
            if d == c {
                *stay = kud;
            } else {
                best.offer(salts, salt, (value_in(kud, d), d, kud));
            }
        },
        |a, b| (a.0 + b.0, a.1.merge(salts, salt, b.1)),
    )?;
    // Its own label, when nobody has it, is a community of its own, worth nothing.
    if u.get() != c && sigma[u.index()].load(Relaxed) == 0 {
        best.offer(salts, salt, (0.0, u.get(), 0));
    }
    let Some((value, d, _)) = best.0 else {
        return Ok(None);
    };
    let stay = value_in(stay, c);
    if value <= stay {
        return Ok(None);
    }
    if ctx.det() && d > c {
        let size = |x: u32| sizes[x as usize].load(Relaxed);
        if size(c) == 1 && size(d) == 1 {
            return Ok(None);
        }
    }
    Ok(Some((g.node(d), 2.0 * (value - stay) * ctx.inv_total())))
}

/// Moves `u` from its community to `d`.
fn relocate<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    st: &Moving<'g>,
    u: Node<'g>,
    d: Node<'g>,
    det: bool,
) {
    let c = st.comm.load(u, Relaxed);
    let m = g.mass[u.index()];
    let (sigma, delta, size) = (st.sigma.whole(), st.delta.whole(), st.size.whole());
    sigma[c.index()].fetch_sub(m, Relaxed);
    sigma[d.index()].fetch_add(m, Relaxed);
    if let Some(s) = g.skew {
        delta[c.index()].fetch_sub(s[u.index()], Relaxed);
        delta[d.index()].fetch_add(s[u.index()], Relaxed);
    }
    if det {
        size[c.index()].fetch_sub(1, Relaxed);
        size[d.index()].fetch_add(1, Relaxed);
    }
    st.comm.store(u, d, Relaxed);
}

/// The heavy nodes of a level, in id order: a strength above [`HEAVY`] of `2W`, so at
/// most 1,000. Two of them deciding at once can each join a community that does not yet
/// hold the other, and lose `2·k_u·k_v / (2W)²` together, again and again until the sweep
/// cap (`docs/FINDINGS.md`, "Communities: order, sub-rounds, refinement").
pub(super) fn heavy<'g, S: Source>(g: LevelGraph<'_, '_, 'g, S>, total: u64) -> Vec<Node<'g>> {
    let n = g.plan.nodes() as usize;
    let parts = par::map_ranges(n, GRAIN, |r| {
        r.filter_map(|v| u32::try_from(v).ok().and_then(|v| g.plan.node(v)))
            .filter(|&v| g.k[v.index()] > total / HEAVY)
            .collect::<Vec<_>>()
    });
    parts.concat()
}

/// What a round of local moving reads and writes.
struct Rounds<'a, 's, 'g, S: Source> {
    g: LevelGraph<'a, 's, 'g, S>,
    st: &'a Moving<'g>,
    ctx: &'a Ctx<'a>,
    together: Together<'a>,
}

impl<'g, S: Source> Rounds<'_, '_, 'g, S> {
    /// The moves that the nodes of `parts`, increasing, decide on the state as it is: the
    /// first of `moves`, which holds as many as they are. Returns their number.
    fn decisions(&mut self, parts: &[Vec<Node<'g>>], moves: &mut [Move]) -> Result<usize, Error> {
        let (g, st, ctx, tables) = (self.g, self.st, self.ctx, self.together.tables);
        let active = st.active.whole();
        let to = |u: Node<'g>, (d, gain): (Node<'g>, f64)| {
            let from = st.comm.load(u, Relaxed).get();
            Move::new(u.get(), from, d.get(), Gain::of(gain))
        };
        // Writes the moves of `nodes` at the start of their part of `moves`.
        let run = |nodes: &[Node<'g>], out: &mut [Move]| -> Result<(), Error> {
            if nodes.is_empty() {
                return Ok(());
            }
            let (mut lent, mut made) = (tables.lend(), 0);
            let table = lent.table()?;
            visit(g.plan, nodes, |row, _| {
                let u = row.node;
                if !table.fill(g.w, &row, key(st, u)) {
                    tables.set_aside(u.get());
                } else if let Some(decision) = decide(g, u, st, table, ctx)? {
                    wake(active, row.list);
                    out[made] = to(u, decision);
                    made += 1;
                }
                Ok(())
            })?;
            if let Some(end) = out.get_mut(made) {
                *end = Move::NONE;
            }
            Ok(())
        };
        let mut end = 0;
        let ends = parts.iter().map(|nodes| {
            end += nodes.len();
            end
        });
        let starts: Vec<usize> = std::iter::once(0).chain(ends).collect();
        if moves.len() < SERIAL {
            for (nodes, at) in parts.iter().zip(starts.windows(2)) {
                run(nodes, &mut moves[at[0]..at[1]])?;
            }
        } else {
            let failed = Failed::default();
            par::for_each_range_mut(&mut *moves, &starts, NonZeroUsize::MIN, |k, out| {
                // Hubs give a part more entries than a run has: it is cut into runs.
                let nodes = &parts[k][..];
                let (mut ends, mut runs, mut work) = ([0; ROUND_GRAIN.get() + 1], 0, 0);
                for (i, &u) in nodes.iter().enumerate() {
                    let entries = index(g.plan.degree(u).into()) + 1;
                    if work > 0 && work + entries > RUN_ENTRIES {
                        runs += 1;
                        (ends[runs], work) = (i, 0);
                    }
                    work += entries;
                }
                runs += 1;
                ends[runs] = nodes.len();
                par::for_each_range_mut(&mut *out, &ends[..=runs], NonZeroUsize::MIN, |r, out| {
                    failed.keep(run(&nodes[ends[r]..ends[r + 1]], out));
                });
                Move::gather(out, &ends[1..=runs]);
            });
            failed.end()?;
        }
        let mut made = Move::gather(moves, &starts[1..]);
        // A node set aside made no move above, so there is room for its own.
        self.together.each(
            g,
            |u| key(st, u),
            |row, sums| {
                if let Some(decision) = decide(g, row.node, st, sums, ctx)? {
                    wake(active, row.list);
                    moves[made] = to(row.node, decision);
                    made += 1;
                }
                Ok(())
            },
        )?;
        Ok(made)
    }

    /// Visits the nodes of `frontier`: each move is applied before the next node of the
    /// same worker decides. The rows set aside come last, one after another. Returns the
    /// gain and the number of the moves.
    fn visit(&mut self, frontier: &[Node<'g>]) -> Result<(Gain, u64), Error> {
        let (g, st, ctx, tables) = (self.g, self.st, self.ctx, self.together.tables);
        let active = st.active.whole();
        let apply = |u: Node<'g>, (d, gain): (Node<'g>, f64), list: &[Node<'g>]| {
            relocate(g, st, u, d, false);
            wake(active, list);
            (Gain::of(gain), 1)
        };
        let mut done = drive(
            g.plan,
            frontier,
            tables,
            |acc: &mut (Gain, u64), row, worker| {
                let u = row.node;
                active[u.index()].store(false, Relaxed);
                let table = match worker.scratch.table() {
                    Ok(table) => table,
                    Err(e) => return ControlFlow::Break(e),
                };
                if !table.fill(g.w, &row, key(st, u)) {
                    tables.set_aside(u.get());
                    return ControlFlow::Continue(());
                }
                match decide(g, u, st, table, ctx) {
                    Ok(Some(decision)) => *acc = acc.add(apply(u, decision, row.list)),
                    Ok(None) => {}
                    Err(e) => return ControlFlow::Break(e),
                }
                ControlFlow::Continue(())
            },
        )?;
        self.together.each(
            g,
            |u| key(st, u),
            |row, sums| {
                if let Some(decision) = decide(g, row.node, st, sums, ctx)? {
                    done = done.add(apply(row.node, decision, row.list));
                }
                Ok(())
            },
        )?;
        Ok(done)
    }
}

/// Local moving until a sweep gains at most the share `stop` of what the first one gained, or
/// [`MAX_SWEEPS`].
///
/// In the fast mode the heavy nodes ([`heavy`]) are left out of the parallel part of a
/// sweep and visited after it, one at a time in the sweep's order (on a small graph most
/// nodes are heavy, and the order carries the quality, ADR 0015), each move applied
/// before the next decision.
pub(crate) fn local_move<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    st: &Moving<'g>,
    schedule: &Schedule,
    tables: &Tables,
    ctx: &Ctx<'_>,
    stop: f64,
) -> Result<Moved, Error> {
    let (plan, active) = (g.plan, st.active.whole());
    let mut rounds = Rounds {
        g,
        st,
        ctx,
        together: Together::new(tables, memory),
    };
    let (mut done, mut gain, mut processed);
    done = Moved::default();
    // What a sweep did, and whether it is the last.
    let mut first = None;
    let mut ends = |gain: Gain, processed: usize| {
        let first = *first.get_or_insert(gain);
        processed == 0 || gain.0 as f64 <= stop * first.0 as f64
    };
    match schedule {
        Schedule::Rounds { ids, starts } => {
            let most = starts.windows(2).map(|r| r[1] - r[0]).max().unwrap_or(0);
            let mut moves = array(memory, "moves", most, |_| Move::NONE)?;
            for _ in 0..MAX_SWEEPS {
                step();
                done.sweeps += 1;
                (gain, processed) = (Gain::ZERO, 0);
                for r in starts.windows(2) {
                    let parts = parts(plan, memory, &ids.whole()[r[0]..r[1]], |v| {
                        active[v.index()].swap(false, Relaxed)
                    })?;
                    let nodes: usize = parts.iter().map(Vec::len).sum();
                    if nodes == 0 {
                        continue;
                    }
                    processed += nodes;
                    if nodes < SERIAL {
                        done.serial_rounds += 1;
                    } else {
                        done.parallel_rounds += 1;
                    }
                    let moves = &mut moves.whole_mut()[..nodes];
                    let made = rounds.decisions(&parts, moves)?;
                    let (sum, m) = commit(g, st, &mut moves[..made], ctx);
                    gain = gain.add(sum);
                    done.moves += m;
                }
                if ends(gain, processed) {
                    break;
                }
            }
        }
        Schedule::Blocks { .. } => unreachable!("a schedule of refinement"),
        Schedule::Order { ids } => {
            let heavy = heavy(g, ctx.total);
            let light = |v: Node<'g>| heavy.binary_search(&v).is_err();
            let heavy_in_order = take(plan, memory, ids.whole(), |v| !light(v))?;
            done.heavy = u32::try_from(heavy.len()).expect("at most 1,000");
            for _ in 0..MAX_SWEEPS {
                step();
                done.sweeps += 1;
                let frontier = take(plan, memory, ids.whole(), |v| {
                    light(v) && active[v.index()].load(Relaxed)
                })?;
                processed = frontier.len();
                let mut sweep = rounds.visit(&frontier)?;
                drop(frontier);
                let alone: Vec<Node<'g>> = heavy_in_order
                    .iter()
                    .copied()
                    .filter(|v| active[v.index()].load(Relaxed))
                    .collect();
                for &u in &alone {
                    sweep = sweep.add(rounds.visit(&[u])?);
                }
                processed += alone.len();
                done.moves += sweep.1;
                if ends(sweep.0, processed) {
                    break;
                }
            }
        }
    }
    Ok(done)
}
