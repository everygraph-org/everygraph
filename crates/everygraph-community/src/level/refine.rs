// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Refinement.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU64};

use everygraph_core::rng::{Purpose, draw, unit_f64};
use everygraph_core::{Memory, MemoryKind, NodeArray, math, par, widen};
use everygraph_kernels::edge_map::{Error, Node, NodeCells, Source, all};

use super::schedule::{Together, drive, take};
use super::{Best, Ctx, LevelGraph, Moving, SERIAL, Schedule, real, signed};
use crate::aggregate::Failed;
use crate::array::{Whole, array};
use crate::leiden::Refinement;
use crate::shared::{Sums, visit};
use crate::table::Tables;

/// The refinement state: the refined partition inside the communities of local moving.
struct Refining<'g> {
    rcomm: NodeCells<'g>,
    /// The mass and the skew of each refined community.
    rsigma: NodeArray<AtomicU64>,
    rdelta: NodeArray<AtomicI64>,
    /// Randomized refinement: the weight between each refined community and the rest
    /// of its community.
    cut: NodeArray<AtomicI64>,
}

impl<'g> Refining<'g> {
    /// Every node alone, with the cuts when a pick is a `drawn` one.
    fn new<S: Source>(
        g: LevelGraph<'_, '_, 'g, S>,
        memory: &Memory,
        st: &Moving<'g>,
        drawn: bool,
    ) -> Result<Self, Error> {
        let n = g.plan.nodes() as usize;
        let per = |on: bool| if on { n } else { 0 };
        let skews = per(g.skew.is_some());
        let r = Self {
            rcomm: g.plan.node_cells(memory)?,
            rsigma: array(memory, "refined masses", n, |v| AtomicU64::new(g.mass[v]))?,
            rdelta: array(memory, "refined skews", skews, |v| {
                AtomicI64::new(g.skew.map_or(0, |s| s[v]))
            })?,
            cut: array(memory, "refined cuts", per(drawn), |_| AtomicI64::new(0))?,
        };
        if drawn {
            let cut = r.cut.whole();
            g.plan.scan((), all, |(): &mut (), (), _, row, _| {
                let (u, b) = (row.node, st.comm.load(row.node, Relaxed));
                let mut e = 0;
                g.w.each(&row, |v, x| {
                    if v != u && st.comm.load(v, Relaxed) == b {
                        e += x;
                    }
                });
                cut[u.index()].store(i64::try_from(e).expect("below 2^62"), Relaxed);
            })?;
        }
        Ok(r)
    }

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

/// What the joins of one block added to the refined communities in its sub-round, which no
/// other block sees before the end of it.
struct Gained {
    /// How many communities gained, and which: increasing.
    len: usize,
    to: Vec<u32>,
    mass: Vec<u64>,
    /// Empty where refinement counts none.
    skew: Vec<i64>,
    cut: Vec<i64>,
}

impl Gained {
    /// What it takes for each node.
    fn bytes(skews: bool, cuts: bool) -> u64 {
        widen(size_of::<u32>()) + widen(size_of::<u64>()) * (1 + u64::from(skews) + u64::from(cuts))
    }

    /// For the joins of `nodes` nodes, in memory that the caller has reserved.
    fn new(nodes: usize, skews: bool, cuts: bool) -> Self {
        let per = |on: bool| (0..if on { nodes } else { 0 }).map(|_| 0).collect();
        Self {
            len: 0,
            to: (0..nodes).map(|_| 0).collect(),
            mass: (0..nodes).map(|_| 0).collect(),
            skew: per(skews),
            cut: per(cuts),
        }
    }

    fn find(&self, d: u32) -> Result<usize, usize> {
        self.to[..self.len].binary_search(&d)
    }

    /// The mass, the skew and the cut that `d` gained.
    #[inline]
    fn of(&self, d: u32) -> (u64, i64, i64) {
        self.find(d).map_or((0, 0, 0), |at| {
            let or_none = |of: &[i64]| of.get(at).copied().unwrap_or(0);
            (self.mass[at], or_none(&self.skew), or_none(&self.cut))
        })
    }

    /// A join into `d`.
    fn add(&mut self, d: u32, (mass, skew, cut): (u64, i64, i64)) {
        /// Puts `x` at `at`, before what is there.
        fn insert<T: Copy>(of: &mut [T], len: usize, at: usize, x: T) {
            if let Some(of) = of.get_mut(at..=len) {
                of.copy_within(..len - at, 1);
                of[0] = x;
            }
        }
        let at = self.find(d).unwrap_or_else(|at| {
            insert(&mut self.to, self.len, at, d);
            insert(&mut self.mass, self.len, at, 0);
            insert(&mut self.skew, self.len, at, 0);
            insert(&mut self.cut, self.len, at, 0);
            self.len += 1;
            at
        });
        self.mass[at] += mass;
        for (of, x) in [(&mut self.skew, skew), (&mut self.cut, cut)] {
            if let Some(sum) = of.get_mut(at) {
                *sum += x;
            }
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
/// counts twice the weight between two nodes that join it in the same sub-round from two
/// blocks (deterministic mode) or at the same time (fast mode).
pub(crate) fn refine<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    st: &Moving<'g>,
    schedule: &Schedule,
    tables: &Tables,
    ctx: &Ctx<'_>,
) -> Result<NodeCells<'g>, Error> {
    let theta = match ctx.options.arms().refinement {
        Refinement::Greedy => None,
        Refinement::Connected => Some(0.0),
        Refinement::Randomized { theta } => Some(theta),
    };
    let r = Refining::new(g, memory, st, theta.is_some())?;
    let by = By {
        g,
        memory,
        st,
        r: &r,
        tables,
        ctx,
        theta,
    };
    match schedule {
        Schedule::Blocks {
            firsts,
            blocks,
            starts,
        } => by.blocks(firsts, blocks.whole(), starts)?,
        Schedule::Order { ids } => by.order(ids.whole())?,
        Schedule::Rounds { .. } => unreachable!("a schedule of local moving"),
    }
    Ok(r.rcomm)
}

/// What a refinement reads and writes.
struct By<'a, 's, 'g, S: Source> {
    g: LevelGraph<'a, 's, 'g, S>,
    memory: &'a Memory,
    st: &'a Moving<'g>,
    r: &'a Refining<'g>,
    tables: &'a Tables,
    ctx: &'a Ctx<'a>,
    theta: Option<f64>,
}

impl<'g, S: Source> By<'_, '_, 'g, S> {
    /// Whether `u` has an entry and is alone.
    fn can_join(&self, u: Node<'g>) -> bool {
        self.g.k[u.index()] > 0 && self.r.alone(self.g, u)
    }

    /// `u`, which is alone, joins `d` and changes its cut by `change`.
    fn join(&self, u: Node<'g>, d: Node<'g>, change: i64) {
        let (rsigma, mu) = (self.r.rsigma.whole(), self.g.mass[u.index()]);
        self.r.rcomm.store(u, d, Relaxed);
        rsigma[d.index()].fetch_add(mu, Relaxed);
        rsigma[u.index()].fetch_sub(mu, Relaxed);
        self.follow(u, d, change);
    }

    /// The skew of `u`, which joined `d`, and the change of the cut.
    fn follow(&self, u: Node<'g>, d: Node<'g>, change: i64) {
        if let Some(skew) = self.g.skew {
            let (rdelta, su) = (self.r.rdelta.whole(), skew[u.index()]);
            rdelta[d.index()].fetch_add(su, Relaxed);
            rdelta[u.index()].fetch_sub(su, Relaxed);
        }
        if let Some(cut) = self.r.cut.whole().get(d.index()) {
            cut.fetch_add(change, Relaxed);
        }
    }

    /// The deterministic mode (`level`, "Deterministic mode"): the sub-rounds of `blocks`,
    /// block `b` the nodes with an entry from `firsts[b]` to `firsts[b + 1]`.
    fn blocks(&self, firsts: &[u32], blocks: &[u32], starts: &[usize]) -> Result<(), Error> {
        let (g, st, r) = (self.g, self.st, self.r);
        // What each block decides in its sub-round: a node that joins another has left itself.
        // After it, a node whose join was not made is itself again.
        let next = g.plan.node_cells(self.memory)?;
        let changes = if self.theta.is_some() { g.k.len() } else { 0 };
        let changes = array(self.memory, "cut changes", changes, |_| AtomicI64::new(0))?;
        let changes = changes.whole();
        let nodes = |b: u32| firsts[b as usize]..firsts[b as usize + 1];
        let mut together = Together::new(self.tables, self.memory);
        let sizes = starts.windows(2).map(|round| {
            let blocks = blocks[round[0]..round[1]].iter();
            blocks.map(|&b| nodes(b).len()).sum::<usize>()
        });
        // For the blocks that run at once: as if they were all of a sub-round, so that a run
        // needs the same memory on any number of threads.
        let per =
            widen(size_of::<Node<'g>>()) + Gained::bytes(g.skew.is_some(), self.theta.is_some());
        let room = widen(sizes.clone().max().unwrap_or(0)) * per;
        let _room = self
            .memory
            .reserve("refined blocks", MemoryKind::Anonymous, room)?;
        for (round, size) in starts.windows(2).zip(sizes) {
            let blocks = &blocks[round[0]..round[1]];
            let grain = if size < SERIAL { blocks.len() } else { 1 };
            let grain = NonZeroUsize::new(grain).unwrap_or(NonZeroUsize::MIN);
            let failed = Failed::default();
            par::for_each_range(blocks.len(), grain, |of| {
                for &b in &blocks[of] {
                    failed.keep(self.block(nodes(b), &next, changes));
                }
            });
            failed.end()?;
            let each = |f: &(dyn Fn(Node<'g>) + Sync)| {
                par::for_each_range(blocks.len(), grain, |of| {
                    let nodes = blocks[of].iter().flat_map(|&b| nodes(b));
                    nodes.for_each(|v| f(g.node(v)));
                });
            };
            each(&|u| {
                let d = next.load(u, Relaxed);
                if d != r.rcomm.load(u, Relaxed) && next.load(d, Relaxed) == d {
                    let change = changes.get(u.index());
                    self.join(u, d, change.map_or(0, |c| c.load(Relaxed)));
                }
            });
            each(&|u| next.store(u, r.rcomm.load(u, Relaxed), Relaxed));
            together.each(
                g,
                |u| r.key(st, u),
                |row, sums| {
                    let u = row.node;
                    let picked = self.pick(u, sums, |_| (0, 0, 0))?;
                    // Another node may have joined it since it was set aside.
                    if let Some((d, change)) = picked.filter(|_| r.alone(g, u)) {
                        self.join(u, d, change);
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// The decisions of the nodes of a block, in order, into `next`: each on the state at the
    /// start of the sub-round and on the joins of the block before it.
    fn block(
        &self,
        nodes: Range<u32>,
        next: &NodeCells<'g>,
        changes: &[AtomicI64],
    ) -> Result<(), Error> {
        let (g, st, r) = (self.g, self.st, self.r);
        let first = nodes.start;
        let mut alone = nodes.map(|v| g.node(v)).filter(|&u| self.can_join(u));
        let count = alone.clone().count();
        if count == 0 {
            return Ok(());
        }
        // Both in the room of `blocks`.
        let list = (0..count).map(|_| alone.next().expect("as many as counted"));
        let list: Vec<Node<'g>> = list.collect();
        let mut gained = Gained::new(count, g.skew.is_some(), self.theta.is_some());
        let mut lent = self.tables.lend();
        let table = lent.table()?;
        visit(g.plan, &list, |row, _| {
            let u = row.node;
            if gained.find(u.get()).is_ok() {
                return Ok(());
            }
            let b = st.comm.load(u, Relaxed);
            let key = |v: Node<'g>| {
                let inside = v != u && st.comm.load(v, Relaxed) == b;
                inside.then(|| {
                    // The nodes of the block that decided before `u` lie between.
                    let decided = (first..u.get()).contains(&v.get());
                    let of = if decided { next } else { &r.rcomm };
                    of.load(v, Relaxed).get()
                })
            };
            if !table.fill(g.w, &row, key) {
                self.tables.set_aside(u.get());
            } else if let Some((d, change)) = self.pick(u, table, |d| gained.of(d))? {
                next.store(u, d, Relaxed);
                if let Some(of) = changes.get(u.index()) {
                    of.store(change, Relaxed);
                }
                let skew = g.skew.map_or(0, |s| s[u.index()]);
                gained.add(d.get(), (g.mass[u.index()], skew, change));
            }
            Ok(())
        })
    }

    /// The fast mode: every node in the order of `ids`, each join applied at once.
    fn order(&self, ids: &[u32]) -> Result<(), Error> {
        let (g, st, r, tables) = (self.g, self.st, self.r, self.tables);
        let rsigma = r.rsigma.whole();
        // `rsigma[x] == 0` exactly while `x` is claimed (nodes of strength 0 never
        // refine, and the others have a mass above 0): a claimed node takes no member,
        // and a node with a member cannot be claimed, so every join follows an edge
        // into a community that holds its seed.
        let join = |u: Node<'g>, (d, change): (Node<'g>, i64)| {
            let mu = g.mass[u.index()];
            let claimed = rsigma[u.index()].compare_exchange(mu, 0, Relaxed, Relaxed);
            if claimed.is_err() {
                return;
            }
            let joined =
                rsigma[d.index()].try_update(Relaxed, Relaxed, |s| (s != 0).then(|| s + mu));
            if joined.is_ok() {
                r.rcomm.store(u, d, Relaxed);
                self.follow(u, d, change);
            } else {
                rsigma[u.index()].store(mu, Relaxed);
            }
        };
        let frontier = take(g.plan, self.memory, ids, |v| g.k[v.index()] > 0)?;
        let (): () = drive(g.plan, &frontier, tables, |(), row, worker| {
            let u = row.node;
            if !r.alone(g, u) {
                return ControlFlow::Continue(());
            }
            let picked = worker.scratch.table().and_then(|table| {
                if table.fill(g.w, &row, r.key(st, u)) {
                    return self.pick(u, table, |_| (0, 0, 0));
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
        Together::new(tables, self.memory).each(
            g,
            |u| r.key(st, u),
            |row, sums| {
                // Another node may have joined it since it was set aside: then `join` takes
                // nothing.
                if let Some(picked) = self.pick(row.node, sums, |_| (0, 0, 0))? {
                    join(row.node, picked);
                }
                Ok(())
            },
        )
    }

    /// The refined community that `u` joins, and the change of that community's cut; `None` to
    /// stay alone. `sums` are its weights to the refined communities inside its own community,
    /// `gained` is what each gained beside `r` (mass, skew and cut), and `u` is
    /// [`alone`](Refining::alone).
    #[inline]
    fn pick(
        &self,
        u: Node<'g>,
        sums: &impl Sums,
        gained: impl Fn(u32) -> (u64, i64, i64) + Sync,
    ) -> Result<Option<(Node<'g>, i64)>, Error> {
        let Self {
            g,
            st,
            r,
            ctx,
            theta,
            ..
        } = *self;
        let (rsigmas, rdeltas, cuts) = (r.rsigma.whole(), r.rdelta.whole(), r.cut.whole());
        let mu = g.mass[u.index()];
        let b = st.comm.load(u, Relaxed);
        let gamma = ctx.options.resolution * ctx.coefficient;
        let f = gamma * real(mu);
        let su = g.skew.map_or(0, |s| s[u.index()]);
        let h = gamma * signed(su);
        // The mass, the skew and the cut of the refined community `d`.
        let of = |d: u32| {
            let (mass, skew, cut) = gained(d);
            let load = |of: &[AtomicI64]| of.get(d as usize).map_or(0, |x| x.load(Relaxed));
            let mass = rsigmas[d as usize].load(Relaxed) + mass;
            (
                real(mass),
                signed(load(rdeltas) + skew),
                signed(load(cuts) + cut),
            )
        };
        // The value of `u` in a refined community of this mass and skew: "Objectives".
        let value = |kud: u64, mass: f64, skew: f64| {
            let v = real(kud) - f * mass;
            if g.skew.is_some() { v + h * skew } else { v }
        };
        let salts = st.salt.whole();
        let salt = salts[u.index()];
        let Some(theta) = theta else {
            let best = sums.fold(
                |best: &mut Best, d, kud| {
                    let (mass, skew, _) = of(d);
                    let value = value(kud, mass, skew);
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
            if theta == 0.0 {
                return value;
            }
            let of = [salt, salts[d as usize], 0, 0];
            let x = unit_f64(draw(ctx.options.seed, Purpose::LEIDEN_REFINE, of));
            value * unit / theta - math::ln(-math::ln(x))
        };
        let (inside, mut best) = sums.fold(
            |(inside, best): &mut (u64, Best), d, kud| {
                *inside += kud;
                let (mass, skew, cut) = of(d);
                let value = value(kud, mass, skew);
                if d != u.get() && value >= 0.0 && cut >= penalty(mass, skew) {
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
}

#[cfg(test)]
mod tests {
    // Few candidates and few draws: a count is an exact float.
    #![allow(clippy::cast_precision_loss)]

    use std::sync::Arc;

    use everygraph_core::{Budget, widen};
    use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};

    use super::*;
    use crate::leiden::{Coarsening, Options};
    use crate::level::{Ranks, Weights, node, strengths};
    use crate::recorded::cliques;
    use crate::shared::lists;

    /// The room of the blocks holds the buffers of every block of a sub-round at once, each
    /// for all its nodes: the most that they take, when every worker holds one. A run on one
    /// thread holds one block's, so the heap of a run does not show a room that is too small.
    #[test]
    fn the_room_of_the_blocks_holds_the_buffers_of_a_whole_sub_round() {
        let (offsets, targets) = cliques(&[25; 200], 2, 9);
        let csr = Raw::new(&offsets, &targets).unwrap();
        let arcs: Vec<f64> = targets.iter().map(|_| 1.0).collect();
        let directed = Weights::Directed {
            out: &arcs,
            inn: &arcs,
            unit: 1.0,
        };
        for (w, theta) in [
            (Weights::Unit, None),
            (Weights::Unit, Some(1.0)),
            (directed, None),
            (directed, Some(1.0)),
        ] {
            let budget = Arc::new(Budget::unlimited());
            let memory = Memory::from(Arc::clone(&budget));
            let options = Options {
                use_direction: matches!(w, Weights::Directed { .. }),
                ..Options::default()
            };
            let need = EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                let k = strengths(&plan, &memory, w, &options)?;
                let g = LevelGraph::new(&plan, w, &k);
                let ctx = Ctx {
                    options: &options,
                    total: k.total,
                    coefficient: 1.0 / real(k.total),
                    weight_scale: None,
                    level: 0,
                    iteration: 0,
                    stage: 0,
                    coarsening: Coarsening::USUAL,
                    q: 0.0,
                    still: 0,
                };
                let ranks = Ranks::new(k.of.whole());
                let one: Vec<u32> = k.of.iter().map(|_| 0).collect();
                let st = Moving::new(&plan, &memory, &k, &ranks, Some(&one), &ctx)?;
                let r = Refining::new(g, &memory, &st, theta.is_some())?;
                let tables = Tables::new(&memory, plan.nodes(), csr.entries())?;
                let by = By {
                    g,
                    memory: &memory,
                    st: &st,
                    r: &r,
                    tables: &tables,
                    ctx: &ctx,
                    theta,
                };
                let schedule = Schedule::refining(g, &ranks, &memory, &ctx)?;
                let Schedule::Blocks {
                    firsts,
                    blocks,
                    starts,
                } = &schedule
                else {
                    unreachable!("the schedule of refinement")
                };
                by.blocks(firsts, blocks.whole(), starts)?;
                let buffers = |&b: &u32| {
                    let nodes = (firsts[b as usize + 1] - firsts[b as usize]) as usize;
                    let of = Gained::new(nodes, g.skew.is_some(), theta.is_some());
                    let words = of.mass.capacity() + of.skew.capacity() + of.cut.capacity();
                    nodes * size_of::<Node<'_>>() + of.to.capacity() * 4 + words * 8
                };
                let rounds = starts.windows(2);
                let rounds = rounds.map(|of| blocks.whole()[of[0]..of[1]].iter().map(buffers));
                Ok::<_, Error>(rounds.map(Iterator::sum).max().unwrap_or(0))
            })
            .unwrap();
            let purposes = budget.report().purposes;
            let room = purposes.iter().find(|p| p.purpose == "refined blocks");
            assert_eq!(room.unwrap().peak, widen(need), "{w:?}, {theta:?}");
        }
    }

    /// How often each candidate is drawn against `exp(gain / θ)`, by Pearson's test: the
    /// seeds are fixed, so it gives one answer. Kills a draw of the wrong sign, one draw for
    /// every candidate, and a draw that does not look at the gain.
    #[test]
    fn a_random_pick_is_weighted_by_the_exponential_of_its_gain() {
        const RUNS: u64 = 100_000;
        // Node 0 is joined to each of 1 to 5, which are a cycle, so that all are well
        // connected.
        const PULL: [u64; 5] = [9, 7, 6, 6, 2];
        let list = |v: u32| match v {
            0 => (1..6).zip(PULL).collect(),
            _ => vec![
                (0, PULL[v as usize - 1]),
                ((v + 3) % 5 + 1, 4),
                (v % 5 + 1, 4),
            ],
        };
        let mut offsets: Vec<u64> = (0..1).collect();
        let (mut targets, mut weights) = (Vec::new(), Vec::new());
        for v in 0..6 {
            let mut list: Vec<(u32, u64)> = list(v);
            list.sort_unstable();
            targets.extend(list.iter().map(|e| e.0));
            weights.extend(list.iter().map(|e| e.1));
            offsets.push(widen(targets.len()));
        }
        let (csr, w) = (
            Raw::new(&offsets, &targets).unwrap(),
            Weights::Entries(&weights),
        );
        let memory = Memory::unlimited();
        let seen = |theta: f64| {
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                let k = strengths(&plan, &memory, w, &Options::default())?;
                let g = LevelGraph::new(&plan, w, &k);
                let tables = Tables::new(&memory, 6, csr.entries())?;
                let (mut lent, ranks) = (tables.lend(), Ranks::new(k.of.whole()));
                let mut seen = [0_u64; 6];
                for seed in 0..RUNS {
                    let options = Options {
                        seed,
                        resolution: 0.4,
                        ..Options::default()
                    };
                    let ctx = Ctx {
                        options: &options,
                        total: k.total,
                        coefficient: 1.0 / real(k.total),
                        // A unit of a half.
                        weight_scale: Some(1),
                        level: 0,
                        iteration: 0,
                        stage: 0,
                        coarsening: Coarsening::USUAL,
                        q: 0.0,
                        still: 0,
                    };
                    let st = Moving::new(&plan, &memory, &k, &ranks, Some(&[0; 6]), &ctx)?;
                    let r = Refining::new(g, &memory, &st, true)?;
                    let by = By {
                        g,
                        memory: &memory,
                        st: &st,
                        r: &r,
                        tables: &tables,
                        ctx: &ctx,
                        theta: Some(theta),
                    };
                    let (u, table) = (node(&plan, 0), lent.table()?);
                    lists(&plan, &[u], |row| {
                        assert!(table.fill(w, &row, r.key(&st, u)));
                    })?;
                    let picked = by.pick(u, table, |_| (0, 0, 0))?;
                    seen[picked.map_or(0, |(d, _)| d.index())] += 1;
                }
                Ok::<_, Error>(seen)
            })
            .unwrap()
        };
        // The strengths: 30 for node 0, and 8 for the cycle beside each pull.
        let total: u64 = 30 + PULL.iter().map(|w| w + 8).sum::<u64>();
        let gain = |w: u64| 0.5 * (real(w) - 0.4 / real(total) * 30.0 * real(w + 8));
        for theta in [0.25, 1.0, 5.0] {
            let stays = [1.0].into_iter();
            let weight: Vec<f64> = stays
                .chain(PULL.map(|w| {
                    if gain(w) < 0.0 {
                        0.0
                    } else {
                        math::exp(gain(w) / theta)
                    }
                }))
                .collect();
            let all: f64 = weight.iter().sum();
            let (seen, mut distance) = (seen(theta), 0.0);
            for (&x, count) in weight.iter().zip(seen) {
                let expected = x / all * RUNS as f64;
                assert!(expected > 0.0 || count == 0, "{theta}: {seen:?}");
                if expected > 5.0 {
                    let off = real(count) - expected;
                    distance += off * off / expected;
                }
            }
            // One in a thousand above it, for the 5 degrees of 6 counts.
            assert!(
                distance < 20.5,
                "{theta}: {distance}, {seen:?} for {weight:?}"
            );
        }
    }
}
