// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Refinement.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU64};

use everygraph_core::{Memory, NodeArray, index, par, widen};
use everygraph_kernels::edge_map::{Error, Node, NodeCells, Source, all};

use super::schedule::{Block, Together, blocks_bytes, drive, most_nodes, take};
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
/// other block sees before the end of it: a map in as many slots as the block has nodes, for
/// each joins one community at most.
struct Gained<'a> {
    slots: &'a mut [Slot],
    len: usize,
}

/// What a refined community gained, and the head of one of the chains of the map: those of
/// the communities whose hash is this slot.
#[derive(Clone, Copy, Debug)]
#[repr(C, packed(4))]
struct Slot {
    head: u32,
    /// The next of the chain that this one is in.
    next: u32,
    /// The refined community; [`NONE`](Self::NONE) where none is left.
    to: u32,
    mass: u64,
    skew: i64,
    cut: i64,
}

impl Slot {
    const NONE: u32 = u32::MAX;
    const EMPTY: Self = Self {
        head: Self::NONE,
        next: Self::NONE,
        to: Self::NONE,
        mass: 0,
        skew: 0,
        cut: 0,
    };

    fn sums(&self) -> (u64, i64, i64) {
        (self.mass, self.skew, self.cut)
    }
}

impl<'a> Gained<'a> {
    /// Nothing yet, in `slots`.
    fn new(slots: &'a mut [Slot]) -> Self {
        slots.fill(Slot::EMPTY);
        Self { slots, len: 0 }
    }

    /// The chain of `d`.
    fn chain(&self, d: u32) -> usize {
        let hash = u64::from(d.wrapping_mul(0x9E37_79B1));
        index((hash * widen(self.slots.len())) >> 32)
    }

    /// The slot of `d`, or its chain where it has none.
    fn find(&self, d: u32) -> Result<usize, usize> {
        let chain = self.chain(d);
        let mut at = self.slots[chain].head;
        while let Some(slot) = self.slots.get(at as usize) {
            if slot.to == d {
                return Ok(at as usize);
            }
            at = slot.next;
        }
        Err(chain)
    }

    /// The mass, the skew and the cut that `d` gained.
    #[inline]
    fn of(&self, d: u32) -> (u64, i64, i64) {
        self.find(d).map_or((0, 0, 0), |at| self.slots[at].sums())
    }

    /// A join into `d`.
    fn add(&mut self, d: u32, (mass, skew, cut): (u64, i64, i64)) {
        let at = self.find(d).unwrap_or_else(|chain| {
            let at = self.len;
            self.slots[at].next = self.slots[chain].head;
            self.slots[chain].head = u32::try_from(at).expect("below the nodes of a block");
            self.slots[at].to = d;
            self.len += 1;
            at
        });
        let slot = &mut self.slots[at];
        slot.mass += mass;
        slot.skew += skew;
        slot.cut += cut;
    }
}

/// The most bytes that the blocks and the sub-rounds of refinement take on a level of at most
/// `nodes` nodes and `entries` entries, in the deterministic mode: the schedule
/// ([`blocks_bytes`]), and for each node of the largest sub-round its place in the list of its
/// block and the community that it joins.
pub(crate) fn rounds_bytes(nodes: u64, entries: u64) -> u64 {
    let of_a_node = size_of::<Slot>() + size_of::<Node<'_>>();
    blocks_bytes(nodes, entries) + most_nodes(nodes) * widen(of_a_node)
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
    schedule: Schedule,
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
        Schedule::Blocks { blocks, starts } => by.blocks(blocks.whole(), &starts)?,
        Schedule::Order { ids } => by.order(ids)?,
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

    /// `u`, which is alone, joins `d`, changes its cut by `change` and brings it `mass`.
    fn join(&self, u: Node<'g>, d: Node<'g>, mass: u64, change: i64) {
        self.leave(u, d, mass);
        self.gain(d, (mass, self.skew(u), change));
    }

    fn skew(&self, u: Node<'g>) -> i64 {
        self.g.skew.map_or(0, |s| s[u.index()])
    }

    /// `u`, which is alone, is of `d` from here on, and takes `mass` from its own community.
    fn leave(&self, u: Node<'g>, d: Node<'g>, mass: u64) {
        self.r.rcomm.store(u, d, Relaxed);
        self.r.rsigma[u.index()].fetch_sub(mass, Relaxed);
        if self.g.skew.is_some() {
            self.r.rdelta[u.index()].fetch_sub(self.skew(u), Relaxed);
        }
    }

    /// The mass, the skew and the cut that joins bring to `d`.
    fn gain(&self, d: Node<'g>, (mass, skew, cut): (u64, i64, i64)) {
        self.r.rsigma[d.index()].fetch_add(mass, Relaxed);
        if self.g.skew.is_some() {
            self.r.rdelta[d.index()].fetch_add(skew, Relaxed);
        }
        self.r.cut[d.index()].fetch_add(cut, Relaxed);
    }

    /// The deterministic mode (`level`, "Deterministic mode"): the sub-rounds of `blocks`.
    fn blocks(&self, blocks: &[Block], starts: &[usize]) -> Result<(), Error> {
        let (g, st, r, memory) = (self.g, self.st, self.r, self.memory);
        // Where each node decided to go in its sub-round: one that joins another has left
        // itself. After it, a node whose join was not made is itself again.
        let next = g.plan.node_cells(memory)?;
        let mut together = Together::new(self.tables, memory);
        let nodes = |of: &[usize]| {
            let blocks = blocks[of[0]..of[1]].iter();
            blocks.map(|b| index(b.count.into())).sum::<usize>()
        };
        // For the nodes of each block of a sub-round, from its place in it: its joins are there
        // until the sub-round ends.
        let rounds = || starts.windows(2);
        let most = rounds().map(nodes).max().unwrap_or(0);
        let mut slots = array(memory, "refined joins", most, |_| Slot::EMPTY)?;
        let mut lists = array(memory, "refined nodes", most, |_| g.node(0))?;
        let most = rounds().map(|r| r[1] - r[0]).max().unwrap_or(0);
        let mut places = array(memory, "refined blocks", most + 1, |_| 0_usize)?;
        for round in rounds() {
            let blocks = &blocks[round[0]..round[1]];
            let places = &mut places.whole_mut()[..=blocks.len()];
            for (i, b) in blocks.iter().enumerate() {
                places[i + 1] = places[i] + index(b.count.into());
            }
            let places = &*places;
            let serial = places[blocks.len()] < SERIAL;
            let grain = if serial { blocks.len() } else { 1 };
            let grain = NonZeroUsize::new(grain).expect("no sub-round is empty");
            let failed = Failed::default();
            let room = (slots.whole_mut(), lists.whole_mut());
            par::for_each_range_mut(room, places, grain, |i, room| {
                failed.keep(self.block(blocks[i], &next, room));
            });
            failed.end()?;
            self.commit(blocks, (places, slots.whole()), &next, grain);
            together.each(
                g,
                |u| r.key(st, u),
                |row, sums| {
                    let u = row.node;
                    let picked = self.pick(u, sums, |_| (0, 0, 0))?;
                    // Another node may have joined it since it was set aside.
                    if let Some((d, change)) = picked.filter(|_| r.alone(g, u)) {
                        self.join(u, d, g.mass[u.index()], change);
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// Makes the joins of a sub-round, those of block `i` in `slots[places[i]..places[i + 1]]`:
    /// of the joins into a community all or none, so they are added at once. After it `next` is
    /// the refined community of each node.
    fn commit(
        &self,
        blocks: &[Block],
        (places, slots): (&[usize], &[Slot]),
        next: &NodeCells<'g>,
        grain: NonZeroUsize,
    ) {
        let (g, rcomm) = (self.g, &self.r.rcomm);
        let stays = |d: Node<'g>| next.load(d, Relaxed) == d;
        let each = |f: &(dyn Fn(usize) + Sync)| {
            par::for_each_range(blocks.len(), grain, |of| of.for_each(f));
        };
        each(&|i| {
            let gained = slots[places[i]..places[i + 1]].iter();
            for slot in gained.take_while(|s| s.to != Slot::NONE) {
                let d = g.node(slot.to);
                if stays(d) {
                    self.gain(d, slot.sums());
                }
            }
            for u in blocks[i].nodes().map(|v| g.node(v)) {
                let d = next.load(u, Relaxed);
                if d != rcomm.load(u, Relaxed) && stays(d) {
                    self.leave(u, d, g.mass[u.index()]);
                }
            }
        });
        each(&|i| {
            let nodes = blocks[i].nodes().map(|v| g.node(v));
            nodes.for_each(|u| next.store(u, rcomm.load(u, Relaxed), Relaxed));
        });
    }

    /// The decisions of the nodes of a block, in order, into `next`, and their joins into
    /// `slots`: each on the state at the start of the sub-round and on the joins of the block
    /// before it. `slots` and `list` have a place for each node of the block with an entry.
    fn block(
        &self,
        block: Block,
        next: &NodeCells<'g>,
        (slots, list): (&mut [Slot], &mut [Node<'g>]),
    ) -> Result<(), Error> {
        let (g, st, r) = (self.g, self.st, self.r);
        let mut gained = Gained::new(slots);
        let mut alone = 0;
        let nodes = block.nodes().map(|v| g.node(v));
        for u in nodes.filter(|&u| self.can_join(u)) {
            list[alone] = u;
            alone += 1;
        }
        if alone == 0 {
            return Ok(());
        }
        let mut lent = self.tables.lend();
        let table = lent.table()?;
        visit(g.plan, &list[..alone], |row, _| {
            let u = row.node;
            if gained.find(u.get()).is_ok() {
                return Ok(());
            }
            let b = st.comm.load(u, Relaxed);
            let key = |v: Node<'g>| {
                let inside = v != u && st.comm.load(v, Relaxed) == b;
                inside.then(|| {
                    // The nodes of the block that decided before `u` lie between.
                    let decided = (block.first..u.get()).contains(&v.get());
                    let of = if decided { next } else { &r.rcomm };
                    of.load(v, Relaxed).get()
                })
            };
            if !table.fill(g.w, &row, key) {
                self.tables.set_aside(u.get());
            } else if let Some((d, change)) = self.pick(u, table, |d| gained.of(d))? {
                next.store(u, d, Relaxed);
                gained.add(d.get(), (g.mass[u.index()], self.skew(u), change));
            }
            Ok(())
        })
    }

    /// The fast mode: every node in the order of `ids`, each join applied at once.
    fn order(&self, ids: NodeArray<u32>) -> Result<(), Error> {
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
                // Its mass is there already.
                self.join(u, d, 0, change);
            } else {
                rsigma[u.index()].store(mu, Relaxed);
            }
        };
        let frontier = take(g.plan, self.memory, ids.whole(), |v| g.k[v.index()] > 0)?;
        drop(ids);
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
