// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Refinement.

use std::ops::ControlFlow;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU64};

use everygraph_core::rng::{Purpose, draw, unit_f64};
use everygraph_core::{Memory, NodeArray, math};
use everygraph_kernels::edge_map::{Error, Node, NodeCells, Source, all};

use super::schedule::{Together, drive, each, take};
use super::{Best, Ctx, LevelGraph, Moving, Schedule, node, real, signed};
use crate::array::{Whole, array};
use crate::leiden::Refinement;
use crate::shared::Sums;
use crate::table::Tables;

/// The refinement state: the refined partition inside the communities of local moving.
struct Refining<'g> {
    rcomm: NodeCells<'g>,
    /// The mass and the skew of each refined community.
    rsigma: NodeArray<AtomicU64>,
    rdelta: NodeArray<AtomicI64>,
    /// Deterministic mode: `sub-round << 32 | target` of the nodes deciding to merge.
    proposal: NodeArray<AtomicU64>,
    /// Randomized refinement: the weight between each refined community and the rest
    /// of its community, and what a merging node adds to it.
    cut: NodeArray<AtomicI64>,
    cut_change: NodeArray<AtomicI64>,
}

impl<'g> Refining<'g> {
    /// Whether `u` is still the refined community that it started as.
    fn alone<S: Source>(&self, g: LevelGraph<'_, '_, 'g, S>, u: Node<'g>) -> bool {
        self.rcomm.load(u, Relaxed) == u
            && self.rsigma[u.index()].load(Relaxed) == g.mass[u.index()]
    }

    /// The key of the entries of `u`: the refined community of the other node, inside the
    /// community of `u`.
    fn key(&self, st: &Moving<'g>, u: Node<'g>) -> impl Fn(Node<'g>) -> Option<u32> + Copy + Sync {
        let b = st.comm.load(u, Relaxed);
        move |v| {
            let inside = v != u && st.comm.load(v, Relaxed) == b;
            inside.then(|| self.rcomm.load(v, Relaxed).get())
        }
    }
}

/// The refinement of `st`'s partition: every node starts alone and may join, once, a
/// refined community inside its own community. Greedy: the best positive gain.
/// Randomized: a draw among the non-negative gains weighted by `exp(gain / θ)`, over the
/// well-connected candidates (Traag, Waltman and van Eck 2019, Algorithm A.2). Joins
/// follow edges, so every refined community is connected.
///
/// Randomized refinement updates a refined community's cut per joining node, so it
/// counts twice the weight between two nodes that join it in the same sub-round
/// (deterministic mode) or at the same time (fast mode).
pub(crate) fn refine<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    st: &Moving<'g>,
    schedule: &Schedule,
    tables: &Tables,
    ctx: &Ctx<'_>,
) -> Result<NodeCells<'g>, Error> {
    let (plan, w, k, mass) = (g.plan, g.w, g.k, g.mass);
    let n = plan.nodes() as usize;
    let det = ctx.det();
    let theta = match ctx.options.arms().refinement {
        Refinement::Greedy => None,
        Refinement::Randomized { theta } => Some(theta),
    };
    let per = |on: bool| if on { n } else { 0 };
    let skew = |v: usize| g.skew.map_or(0, |s| s[v]);
    let r = Refining {
        rcomm: plan.node_cells(memory)?,
        rsigma: array(memory, "refined masses", n, |v| AtomicU64::new(mass[v]))?,
        rdelta: array(memory, "refined skews", per(g.skew.is_some()), |v| {
            AtomicI64::new(skew(v))
        })?,
        proposal: array(memory, "proposals", per(det), |_| AtomicU64::new(u64::MAX))?,
        cut: array(memory, "refined cuts", per(theta.is_some()), |_| {
            AtomicI64::new(0)
        })?,
        cut_change: array(memory, "cut changes", per(theta.is_some() && det), |_| {
            AtomicI64::new(0)
        })?,
    };
    let (rsigma, rdelta, proposal) = (r.rsigma.whole(), r.rdelta.whole(), r.proposal.whole());
    let (cut, cut_change) = (r.cut.whole(), r.cut_change.whole());
    if theta.is_some() {
        plan.scan((), all, |(): &mut (), (), _, row, _| {
            let (u, b) = (row.node, st.comm.load(row.node, Relaxed));
            let mut e = 0;
            w.each(&row, |v, x| {
                if v != u && st.comm.load(v, Relaxed) == b {
                    e += x;
                }
            });
            cut[u.index()].store(i64::try_from(e).expect("below 2^62"), Relaxed);
        })?;
    }
    let move_skew = |u: Node<'g>, d: Node<'g>| {
        if g.skew.is_some() {
            let su = skew(u.index());
            rdelta[d.index()].fetch_add(su, Relaxed);
            rdelta[u.index()].fetch_sub(su, Relaxed);
        }
    };
    let join = |u: Node<'g>, d: Node<'g>, change: i64| {
        let mu = mass[u.index()];
        r.rcomm.store(u, d, Relaxed);
        rsigma[d.index()].fetch_add(mu, Relaxed);
        rsigma[u.index()].fetch_sub(mu, Relaxed);
        move_skew(u, d);
        if theta.is_some() {
            cut[d.index()].fetch_add(change, Relaxed);
        }
    };
    let alive = |v: Node<'g>| k[v.index()] > 0;
    let mut together = Together::new(tables, memory);
    // `join(u, picked)` for each node of `frontier` that is alone and picks a refined
    // community; for those set aside last, one after another.
    type Pick<'g> = (Node<'g>, i64);
    let mut each_pick = |frontier: &[Node<'g>], join: &(dyn Fn(Node<'g>, Pick<'g>) + Sync)| {
        let (): () = drive(plan, frontier, tables, |(), row, worker| {
            let u = row.node;
            if !r.alone(g, u) {
                return ControlFlow::Continue(());
            }
            let picked = worker.scratch.table().and_then(|table| {
                if table.fill(w, &row, r.key(st, u)) {
                    return pick(g, u, st, &r, table, ctx, theta);
                }
                tables.set_aside(u.get());
                Ok(None)
            });
            match picked {
                Ok(Some(picked)) => join(u, picked),
                Ok(None) => {}
                Err(e) => return ControlFlow::Break(e),
            }
            ControlFlow::Continue(())
        })?;
        together.each(
            g,
            |u| r.key(st, u),
            |row, sums| {
                let u = row.node;
                let picked = pick(g, u, st, &r, sums, ctx, theta)?;
                // In the fast mode another node may have joined it since it was set aside.
                if let Some(picked) = picked.filter(|_| r.alone(g, u)) {
                    join(u, picked);
                }
                Ok(())
            },
        )
    };
    match schedule {
        Schedule::Rounds { ids, starts } => {
            for (stamp, b) in (0_u64..).zip(starts.windows(2)) {
                let frontier = take(plan, memory, &ids.whole()[b[0]..b[1]], alive)?;
                if frontier.is_empty() {
                    continue;
                }
                each_pick(&frontier, &|u, (d, change)| {
                    proposal[u.index()].store(stamp << 32 | u64::from(d.get()), Relaxed);
                    if theta.is_some() {
                        cut_change[u.index()].store(change, Relaxed);
                    }
                })?;
                each(&frontier, |u| {
                    let p = proposal[u.index()].load(Relaxed);
                    if p >> 32 != stamp {
                        return;
                    }
                    let d = node(plan, u32::try_from(p & u64::from(u32::MAX)).expect("an id"));
                    if proposal[d.index()].load(Relaxed) >> 32 != stamp {
                        let change = if theta.is_some() {
                            cut_change[u.index()].load(Relaxed)
                        } else {
                            0
                        };
                        join(u, d, change);
                    }
                });
            }
        }
        Schedule::Order { ids } => {
            let frontier = take(plan, memory, ids.whole(), alive)?;
            // `rsigma[x] == 0` exactly while `x` is claimed (nodes of strength 0 never
            // refine, and the others have a mass above 0): a claimed node takes no member,
            // and a node with a member cannot be claimed, so every join follows an edge
            // into a community that holds its seed.
            each_pick(&frontier, &|u, (d, change)| {
                let mu = mass[u.index()];
                let claimed = rsigma[u.index()].compare_exchange(mu, 0, Relaxed, Relaxed);
                if claimed.is_err() {
                    return;
                }
                let joined =
                    rsigma[d.index()].try_update(Relaxed, Relaxed, |s| (s != 0).then(|| s + mu));
                if joined.is_ok() {
                    r.rcomm.store(u, d, Relaxed);
                    move_skew(u, d);
                    if theta.is_some() {
                        cut[d.index()].fetch_add(change, Relaxed);
                    }
                } else {
                    rsigma[u.index()].store(mu, Relaxed);
                }
            })?;
        }
    }
    Ok(r.rcomm)
}

/// The refined community that `u` joins, and the change of that community's cut; `None` to
/// stay alone. `sums` are its weights to the refined communities inside its own community,
/// and `u` is [`alone`](Refining::alone).
#[inline]
fn pick<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    u: Node<'g>,
    st: &Moving<'g>,
    r: &Refining<'g>,
    sums: &impl Sums,
    ctx: &Ctx<'_>,
    theta: Option<f64>,
) -> Result<Option<(Node<'g>, i64)>, Error> {
    let (rsigmas, rdeltas, cuts) = (r.rsigma.whole(), r.rdelta.whole(), r.cut.whole());
    let mu = g.mass[u.index()];
    let b = st.comm.load(u, Relaxed);
    let gamma = ctx.options.resolution * ctx.coefficient;
    let f = gamma * real(mu);
    let su = g.skew.map_or(0, |s| s[u.index()]);
    let h = gamma * signed(su);
    let rsigma = |d: u32| real(rsigmas[d as usize].load(Relaxed));
    let rdelta = |d: u32| signed(rdeltas[d as usize].load(Relaxed));
    // The value of `u` in the refined community `d`: "Objectives".
    let value = |kud: u64, d: u32| {
        let v = real(kud) - f * rsigma(d);
        if g.skew.is_some() {
            v + h * rdelta(d)
        } else {
            v
        }
    };
    let salts = st.salt.whole();
    let salt = salts[u.index()];
    let Some(theta) = theta else {
        let best = sums.fold(
            |best: &mut Best, d, kud| {
                let value = value(kud, d);
                if value > 0.0 && d != u.get() {
                    best.offer(salts, salt, (value, d, kud));
                }
            },
            |a, b| a.merge(salts, salt, b),
        )?;
        return Ok(best.0.map(|(_, d, _)| (g.node(d), 0)));
    };
    // Traag et al.: only a node well connected to its community moves, and only into a
    // refined community that is. The weight between a set and the rest of its community
    // must reach the penalty between them.
    let total = real(st.sigma[b.index()].load(Relaxed));
    let delta = g
        .skew
        .map_or(0.0, |_| signed(st.delta[b.index()].load(Relaxed)));
    let penalty = |m: f64, d: f64| {
        let p = gamma * m * (total - m);
        if g.skew.is_some() {
            p - gamma * d * (delta - d)
        } else {
            p
        }
    };
    // The candidate with the largest sum of `gain / θ` and a draw of the standard Gumbel
    // distribution is a draw weighted by `exp(gain / θ)`: the largest is found in any
    // order and in no memory.
    let unit = ctx.weight_unit();
    let drawn = |value: f64, d: u32| {
        let of = [salt, salts[d as usize], 0, 0];
        let x = unit_f64(draw(ctx.options.seed, Purpose::LEIDEN_REFINE, of));
        value * unit / theta - math::ln(-math::ln(x))
    };
    let (inside, mut best) = sums.fold(
        |(inside, best): &mut (u64, Best), d, kud| {
            *inside += kud;
            let cut = signed(cuts[d as usize].load(Relaxed));
            let rd = if g.skew.is_some() { rdelta(d) } else { 0.0 };
            let value = value(kud, d);
            if d != u.get() && value >= 0.0 && cut >= penalty(rsigma(d), rd) {
                best.offer(salts, salt, (drawn(value, d), d, kud));
            }
        },
        |a, b| (a.0 + b.0, a.1.merge(salts, salt, b.1)),
    )?;
    if real(inside) < penalty(real(mu), signed(su)) {
        return Ok(None);
    }
    best.offer(salts, salt, (drawn(0.0, u.get()), u.get(), 0));
    Ok(best.0.filter(|b| b.1 != u.get()).map(|(_, d, kud)| {
        let change = i64::try_from(inside).expect("below 2^62")
            - 2 * i64::try_from(kud).expect("below 2^62");
        (g.node(d), change)
    }))
}
