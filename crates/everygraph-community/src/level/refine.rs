// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Refinement.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU64};

use everygraph_core::{Memory, MemoryKind, NodeArray, par, widen};
use everygraph_kernels::edge_map::{Error, Node, NodeCells, Source, all};

use super::schedule::{Together, drive, take};
use super::{Best, Ctx, LevelGraph, Moving, SERIAL, Schedule, real, signed};
use crate::aggregate::Failed;
use crate::array::{Whole, array};
use crate::quality::Worth;
use crate::shared::{Sums, visit};
use crate::table::Tables;

/// The refinement state: the refined partition inside the communities of local moving.
pub(crate) struct Refining<'g> {
    rcomm: NodeCells<'g>,
    /// The mass and the skew of each refined community.
    rsigma: NodeArray<AtomicU64>,
    rdelta: NodeArray<AtomicI64>,
    /// The weight between each refined community and the rest of its community.
    cut: NodeArray<AtomicI64>,
    /// What the communities of local moving are worth, and what each node alone is.
    pub(crate) worth: Worth,
    pub(crate) alone: Worth,
}

impl<'g> Refining<'g> {
    /// Every node alone.
    pub(crate) fn new<S: Source>(
        g: LevelGraph<'_, '_, 'g, S>,
        memory: &Memory,
        st: &Moving<'g>,
    ) -> Result<Self, Error> {
        let n = g.plan.nodes() as usize;
        let skews = if g.skew.is_some() { n } else { 0 };
        let rcomm = g.plan.node_cells(memory)?;
        let cut = array(memory, "refined cuts", n, |_| AtomicI64::new(0))?;
        let cuts = cut.whole();
        // The weight inside the communities, and that of the nodes to themselves.
        let (between, own) = g
            .plan
            .scan((), all, |sums: &mut (u64, u64), (), _, row, _| {
                let (u, b) = (row.node, st.comm.load(row.node, Relaxed));
                let mut e = 0;
                g.w.each(&row, |v, x| {
                    if v == u {
                        sums.1 += x;
                    } else if st.comm.load(v, Relaxed) == b {
                        e += x;
                    }
                });
                sums.0 += e;
                cuts[u.index()].store(i64::try_from(e).expect("below 2^62"), Relaxed);
            })?;
        let load = |of: &[AtomicI64], c: usize| of.get(c).map_or(0, |x| x.load(Relaxed));
        let (sigma, delta) = (st.sigma.whole(), st.delta.whole());
        let skew = |v: usize| g.skew.map_or(0, |s| s[v]);
        let of_communities = |c: usize| (sigma[c].load(Relaxed), load(delta, c));
        Ok(Self {
            rcomm,
            rsigma: array(memory, "refined masses", n, |v| AtomicU64::new(g.mass[v]))?,
            rdelta: array(memory, "refined skews", skews, |v| {
                AtomicI64::new(g.skew.map_or(0, |s| s[v]))
            })?,
            cut,
            worth: Worth::new(own + between, n, of_communities),
            alone: Worth::new(own, n, |v| (g.mass[v], skew(v))),
        })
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
    /// Empty where the run has no skews.
    skew: Vec<i64>,
    cut: Vec<i64>,
}

impl Gained {
    /// What it takes for each node.
    fn bytes(skews: bool) -> u64 {
        widen(size_of::<u32>()) + widen(size_of::<u64>()) * (2 + u64::from(skews))
    }

    /// For the joins of `nodes` nodes, in memory that the caller has reserved.
    fn new(nodes: usize, skews: bool) -> Self {
        Self {
            len: 0,
            to: (0..nodes).map(|_| 0).collect(),
            mass: (0..nodes).map(|_| 0).collect(),
            skew: (0..if skews { nodes } else { 0 }).map(|_| 0).collect(),
            cut: (0..nodes).map(|_| 0).collect(),
        }
    }

    fn find(&self, d: u32) -> Result<usize, usize> {
        self.to[..self.len].binary_search(&d)
    }

    /// The mass, the skew and the cut that `d` gained.
    #[inline]
    fn of(&self, d: u32) -> (u64, i64, i64) {
        self.find(d).map_or((0, 0, 0), |at| {
            let skew = self.skew.get(at).copied().unwrap_or(0);
            (self.mass[at], skew, self.cut[at])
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
        self.cut[at] += cut;
        if let Some(sum) = self.skew.get_mut(at) {
            *sum += skew;
        }
    }
}

/// The refinement of `st`'s partition: every node starts alone and may join, once, a
/// refined community inside its own community: the one of the best gain among those well
/// connected to the rest of it, and only a node well connected itself (Traag, Waltman and van
/// Eck 2019, Algorithm A.2, which draws where this takes the best). Joins follow edges, so
/// every refined community is connected.
///
/// A refined community's cut is updated per joining node, so it counts twice the weight
/// between two nodes that join it in the same sub-round from two blocks (deterministic mode)
/// or at the same time (fast mode).
pub(crate) fn refine<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    st: &Moving<'g>,
    r: Refining<'g>,
    schedule: &Schedule,
    tables: &Tables,
    ctx: &Ctx<'_>,
) -> Result<NodeCells<'g>, Error> {
    let by = By {
        g,
        memory,
        st,
        r: &r,
        tables,
        ctx,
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
        self.r.cut[d.index()].fetch_add(change, Relaxed);
    }

    /// The deterministic mode (`level`, "Deterministic mode"): the sub-rounds of `blocks`,
    /// block `b` the nodes with an entry from `firsts[b]` to `firsts[b + 1]`.
    fn blocks(&self, firsts: &[u32], blocks: &[u32], starts: &[usize]) -> Result<(), Error> {
        let (g, st, r) = (self.g, self.st, self.r);
        // What each block decides in its sub-round: a node that joins another has left itself.
        // After it, a node whose join was not made is itself again.
        let next = g.plan.node_cells(self.memory)?;
        let changes = array(self.memory, "cut changes", g.k.len(), |_| AtomicI64::new(0))?;
        let changes = changes.whole();
        let nodes = |b: u32| firsts[b as usize]..firsts[b as usize + 1];
        let mut together = Together::new(self.tables, self.memory);
        let sizes = starts.windows(2).map(|round| {
            let blocks = blocks[round[0]..round[1]].iter();
            blocks.map(|&b| nodes(b).len()).sum::<usize>()
        });
        // For the blocks that run at once: as if they were all of a sub-round, so that a run
        // needs the same memory on any number of threads.
        let per = widen(size_of::<Node<'g>>()) + Gained::bytes(g.skew.is_some());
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
                    self.join(u, d, changes[u.index()].load(Relaxed));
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
        let mut gained = Gained::new(count, g.skew.is_some());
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
                changes[u.index()].store(change, Relaxed);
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
        let Self { g, st, r, ctx, .. } = *self;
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
        let (inside, best) = sums.fold(
            |(inside, best): &mut (u64, Best), d, kud| {
                *inside += kud;
                let (mass, skew, cut) = of(d);
                let value = value(kud, mass, skew);
                if d != u.get() && value > 0.0 && cut >= penalty(mass, skew) {
                    best.offer(salts, salt, (value, d, kud));
                }
            },
            |a, b| (a.0 + b.0, a.1.merge(salts, salt, b.1)),
        )?;
        if real(inside) < penalty(real(mu), signed(su)) {
            return Ok(None);
        }
        Ok(best.0.map(|(_, d, kud)| {
            let change = i64::try_from(inside).expect("below 2^62")
                - 2 * i64::try_from(kud).expect("below 2^62");
            (g.node(d), change)
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, widen};
    use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};

    use super::*;
    use crate::leiden::Options;
    use crate::level::{Ranks, Weights, strengths};
    use crate::recorded::cliques;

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
        for w in [Weights::Unit, directed] {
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
                };
                let ranks = Ranks::new(k.of.whole());
                let one: Vec<u32> = k.of.iter().map(|_| 0).collect();
                let st = Moving::new(&plan, &memory, &k, &ranks, Some(&one), &ctx)?;
                let r = Refining::new(g, &memory, &st)?;
                let tables = Tables::new(&memory, plan.nodes(), csr.entries())?;
                let by = By {
                    g,
                    memory: &memory,
                    st: &st,
                    r: &r,
                    tables: &tables,
                    ctx: &ctx,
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
                    let of = Gained::new(nodes, g.skew.is_some());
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
            assert_eq!(room.unwrap().peak, widen(need), "{w:?}");
        }
    }
}
