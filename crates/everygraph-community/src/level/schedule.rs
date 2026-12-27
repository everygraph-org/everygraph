// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which nodes a sweep visits, and how it runs over them.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Held, Memory, MemoryKind, NodeArray, index, par, widen};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, Reduce, Row, Source, Worker};

use super::{
    BLOCKS_PER_ROUND, Ctx, LevelGraph, MAX_BLOCK_SHIFT, ORDER_BLOCK, ROUND_GRAIN, Ranks, SERIAL,
};
use crate::array::{GRAIN, Whole, array};
use crate::shared::{On, Shared, Wide, visit};
use crate::table::{Lent, Tables};

/// Which nodes a sweep visits, in which order.
pub(crate) enum Schedule {
    /// Deterministic mode: the nodes of sub-round `r` are `ids[starts[r]..starts[r + 1]]`,
    /// increasing.
    Rounds {
        ids: NodeArray<u32>,
        starts: Vec<usize>,
    },
    /// Fast mode: every node, blocks of [`ORDER_BLOCK`] ids in a drawn order.
    Order { ids: NodeArray<u32> },
}

impl Schedule {
    /// The schedule of local moving. The deterministic mode draws a sub-round for each
    /// block of entries (module documentation) and leaves out the nodes without an
    /// entry.
    pub(crate) fn moving<S: Source>(
        g: LevelGraph<'_, '_, '_, S>,
        ranks: &Ranks<'_>,
        memory: &Memory,
        ctx: &Ctx<'_>,
    ) -> Result<Self, Error> {
        if !ctx.det() {
            return Self::order(ranks, memory, ctx);
        }
        let entries = |b: usize| {
            let mut sum = 0;
            ranks.each(b, |v, _| sum += g.entries(v));
            sum
        };
        let sums = par::map_ranges(ranks.blocks(), NonZeroUsize::MIN, |r| {
            r.map(entries).sum::<u64>()
        });
        let starts: Vec<u64> = sums
            .iter()
            .scan(0, |at, &s| {
                let start = *at;
                *at += s;
                Some(start)
            })
            .collect();
        let total: u64 = sums.iter().sum();
        if total >= 1 << 46 {
            return Err(Error::Invalid("Leiden: a level of 2^46 entries or more"));
        }
        let shift = block_shift(total, sub_rounds(ranks));
        Self::drawn(ranks, memory, ctx, Purpose::LEIDEN_ROUND, |b| {
            let mut at = starts[b];
            move |v, _| {
                // Below 2^32: below 64R when `shift` < 14 (`block_shift`), below
                // 2^46 / 2^14 otherwise.
                let block = u32::try_from(at >> shift).expect("below 2^32");
                at += g.entries(v);
                block
            }
        })
    }

    /// The schedule of refinement in the deterministic mode: a sub-round drawn for each
    /// node with an entry. (The fast mode refines in local moving's order.)
    pub(crate) fn refining(
        ranks: &Ranks<'_>,
        memory: &Memory,
        ctx: &Ctx<'_>,
    ) -> Result<Self, Error> {
        Self::drawn(ranks, memory, ctx, Purpose::LEIDEN_REFINE_ROUND, |_| {
            |_, r| r
        })
    }

    /// Sub-rounds drawn by `purpose` for the counter `entity(b)(v, r)` of each node `v`
    /// with an entry, of number `r`, called in order over each block `b` of `ranks`.
    fn drawn<F: FnMut(u32, u32) -> u32>(
        ranks: &Ranks<'_>,
        memory: &Memory,
        ctx: &Ctx<'_>,
        purpose: Purpose,
        entity: impl Fn(usize) -> F + Sync,
    ) -> Result<Self, Error> {
        let mut ids = array(memory, "schedule", ranks.count() as usize, |_| 0_u32)?;
        let rounds = sub_rounds(ranks);
        let bits = 64 - rounds.trailing_zeros();
        let buckets = NonZeroUsize::new(rounds as usize).expect("non-zero");
        let starts = par::scatter(
            memory,
            "sub-rounds",
            ranks.blocks(),
            buckets,
            |b, sink| {
                let mut entity = entity(b);
                ranks.each(b, |v, r| {
                    let x = draw(ctx.options.seed, purpose, ctx.counter(entity(v, r))) >> bits;
                    sink.push(index(x), v);
                });
                Ok::<(), Error>(())
            },
            [ids.whole_mut()],
        )?;
        Ok(Self::Rounds { ids, starts })
    }

    /// The fast mode's order: every node, blocks of [`ORDER_BLOCK`] ids in a drawn order.
    fn order(ranks: &Ranks<'_>, memory: &Memory, ctx: &Ctx<'_>) -> Result<Self, Error> {
        let n = u32::try_from(ranks.k.len()).expect("a node count");
        let mut ids = array(memory, "schedule", n as usize, |_| 0_u32)?;
        let whole = n / ORDER_BLOCK;
        let mut blocks = array(memory, "schedule order", whole as usize, |b| {
            let b = u32::try_from(b).expect("below the node count");
            let key = draw(ctx.options.seed, Purpose::LEIDEN_ORDER, ctx.counter(b));
            (key, b)
        })?;
        blocks.whole_mut().sort_unstable();
        let blocks = blocks.whole();
        par::for_each_chunk_mut(ids.whole_mut(), GRAIN, |first, chunk| {
            for (i, id) in (first..).zip(chunk) {
                let (b, at) = (i / ORDER_BLOCK as usize, i % ORDER_BLOCK as usize);
                *id = match blocks.get(b) {
                    Some(&(_, block)) => block * ORDER_BLOCK + u32::try_from(at).expect("below 64"),
                    None => u32::try_from(i).expect("an id"),
                };
            }
        });
        Ok(Self::Order { ids })
    }
}

/// The number of sub-rounds of a level of the deterministic mode, from its nodes with an
/// entry (module documentation).
fn sub_rounds(ranks: &Ranks<'_>) -> u32 {
    (ranks.count() / 65_536).next_power_of_two().clamp(4, 1024)
}

/// `log2 E`, for blocks of `E` entries in local moving: at most [`MAX_BLOCK_SHIFT`],
/// and small enough that an average sub-round of a level of `entries` entries draws at
/// least [`BLOCKS_PER_ROUND`] blocks. So a large graph reads runs of `2^14` entries, and
/// a small one, where reads do not matter, decides almost node by node.
pub(super) fn block_shift(entries: u64, rounds: u32) -> u32 {
    let per_block = entries / (u64::from(rounds) * BLOCKS_PER_ROUND);
    per_block
        .checked_ilog2()
        .map_or(0, |b| b.min(MAX_BLOCK_SHIFT))
}

/// The nodes of `ids` that pass `keep`, in order, filtered in parallel: a part for each
/// [`ROUND_GRAIN`] of `ids`.
pub(super) fn parts<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    ids: &[u32],
    keep: impl Fn(Node<'g>) -> bool + Send + Sync,
) -> Result<Held<Vec<Vec<Node<'g>>>>, Error> {
    // A part's room doubles from 4 nodes up to the power of two at or above the nodes it
    // keeps, so up to its ids: a part has `ROUND_GRAIN` of them, a power of two, and the
    // last part may have fewer than 4. A part's old room beside its new one while it grows
    // is its worker's, at most half a part.
    const { assert!(ROUND_GRAIN.is_power_of_two()) };
    let nodes = (widen(ids.len()) + 3) * widen(size_of::<Node<'g>>());
    let count = widen(ids.len().div_ceil(ROUND_GRAIN.get()));
    let bytes = nodes + count * widen(size_of::<Vec<Node<'g>>>());
    let held = memory.reserve("frontier", MemoryKind::Anonymous, bytes)?;
    let parts = par::map_ranges(ids.len(), ROUND_GRAIN, |r| {
        let nodes = ids[r].iter().filter_map(|&v| plan.node(v));
        nodes.filter(|&v| keep(v)).collect()
    });
    Ok(Held::new(parts, held))
}

/// [`parts`] as one.
pub(super) fn take<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
    ids: &[u32],
    keep: impl Fn(Node<'g>) -> bool + Send + Sync,
) -> Result<Held<Vec<Node<'g>>>, Error> {
    let parts = parts(plan, memory, ids, keep)?;
    let nodes: usize = parts.iter().map(Vec::len).sum();
    let bytes = widen(nodes) * widen(size_of::<Node<'g>>());
    let held = memory.reserve("frontier", MemoryKind::Anonymous, bytes)?;
    Ok(Held::new(parts.concat(), held))
}

/// Runs `body` on the rows of `frontier` and adds up its values. Fewer than [`SERIAL`]
/// nodes run on the calling thread.
pub(super) fn drive<'g, 't, S: Source, A: Reduce>(
    plan: &EdgeMap<'_, 'g, S>,
    frontier: &[Node<'g>],
    tables: &'t Tables,
    body: impl Fn(&mut A, Row<'_, 'g>, &mut Worker<'_, 'g, S, Lent<'t>>) -> ControlFlow<Error> + Sync,
) -> Result<A, Error> {
    if frontier.len() < SERIAL {
        plan.frontier_serial_with(frontier, || tables.lend(), &body)
    } else {
        plan.frontier_with(frontier, || tables.lend(), &body)
    }
}

/// Calls `f` on each node of `frontier`, in parallel unless it is small.
pub(super) fn each<'g>(frontier: &[Node<'g>], f: impl Fn(Node<'g>) + Send + Sync) {
    if frontier.len() < SERIAL {
        frontier.iter().copied().for_each(f);
    } else {
        par::for_each_range(frontier.len(), ROUND_GRAIN, |r| {
            frontier[r].iter().copied().for_each(&f);
        });
    }
}

/// The rows of a level that were too wide for the tables, each built by every thread
/// together.
pub(super) struct Together<'a> {
    pub(super) tables: &'a Tables,
    memory: &'a Memory,
    /// Made at the first such row.
    shared: Option<Shared>,
}

impl<'a> Together<'a> {
    pub(super) fn new(tables: &'a Tables, memory: &'a Memory) -> Self {
        Self {
            tables,
            memory,
            shared: None,
        }
    }

    /// `f(row, sums)` for each row set aside, one after another in id order: its list, and
    /// its sums by the keys that `key` gives for its node, on the state that `f` left.
    pub(super) fn each<'g, S: Source, K: Fn(Node<'g>) -> Option<u32> + Sync>(
        &mut self,
        g: LevelGraph<'_, '_, 'g, S>,
        key: impl Fn(Node<'g>) -> K + Sync,
        mut f: impl FnMut(Row<'_, 'g>, &Wide<'_, '_, 'g, S, K>) -> Result<(), Error> + Send,
    ) -> Result<(), Error> {
        let LevelGraph { plan, w, k, .. } = g;
        for &u in self.tables.aside().iter() {
            let tables = self.tables;
            let shared = Shared::once(&mut self.shared, self.memory, k.len())?;
            visit(plan, &[g.node(u)], |row, _| {
                let on = On {
                    plan,
                    w,
                    tables,
                    shared,
                };
                let sums = on.list(row, key(row.node));
                sums.sum()?;
                f(row, &sums)
            })?;
        }
        Ok(())
    }
}
