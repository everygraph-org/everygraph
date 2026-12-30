// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which nodes a sweep visits, and how it runs over them.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Held, Memory, MemoryKind, NodeArray, index, par, widen};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, Reduce, Row, Source, Worker};

use super::{
    BLOCKS_PER_ROUND, Ctx, LevelGraph, MAX_BLOCK_SHIFT, ORDER_BLOCK, RANK_BLOCK, ROUND_GRAIN,
    Ranks, SERIAL,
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
    /// Refinement in the deterministic mode: the blocks of sub-round `r` are
    /// `blocks[starts[r]..starts[r + 1]]`, increasing.
    Blocks {
        /// The first node with an entry of each block, then the node count: a block holds
        /// the nodes with an entry from its first to the first of the next.
        firsts: Held<Vec<u32>>,
        blocks: NodeArray<u32>,
        starts: Vec<usize>,
    },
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
        let cuts = Cuts::new(g, ranks)?;
        let drawn_round = rounds(ranks, ctx, Purpose::LEIDEN_ROUND);
        let (by_id, most) = (by_id(), cuts.most_blocks());
        let each = u64::from(sub_rounds(ranks));
        let round = |b: u32| {
            if by_id {
                index(u64::from(b) * each / most)
            } else {
                drawn_round(b)
            }
        };
        let (ids, starts) = drawn(ranks, memory, ranks.count(), ranks.blocks(), |b, sink| {
            cuts.each(g, ranks, b, |v, block| sink.push(round(block), v));
        })?;
        Ok(Self::Rounds { ids, starts })
    }

    /// The schedule of refinement in the deterministic mode: the blocks of local moving,
    /// a sub-round drawn for each. (The fast mode refines in local moving's order.)
    pub(crate) fn refining<S: Source>(
        g: LevelGraph<'_, '_, '_, S>,
        ranks: &Ranks<'_>,
        memory: &Memory,
        ctx: &Ctx<'_>,
    ) -> Result<Self, Error> {
        let cuts = Cuts::new(g, ranks)?;
        // A block's number and first node (8 bytes) in the vectors of the parts and its first
        // node in the last one, each up to twice as long as it needs, beside the half that it
        // grew from.
        let most = cuts.most_blocks().min(ranks.count().into()) + 1;
        let mut held = memory.reserve("schedule", MemoryKind::Anonymous, 36 * most)?;
        let parts = par::map_ranges(ranks.blocks(), NonZeroUsize::MIN, |r| {
            let mut firsts: Vec<(u32, u32)> = Vec::new();
            for b in r {
                cuts.each(g, ranks, b, |v, block| {
                    if firsts.last().is_none_or(|last| last.0 != block) {
                        firsts.push((block, v));
                    }
                });
            }
            firsts
        });
        // A block that goes on in the next part is there again.
        let mut last = None;
        let blocks = parts.into_iter().flatten();
        let firsts = blocks.filter(|&(block, _)| last.replace(block) != Some(block));
        let n = u32::try_from(ranks.k.len()).expect("a node count");
        let mut firsts: Vec<u32> = firsts.map(|(_, v)| v).chain([n]).collect();
        firsts.shrink_to_fit();
        held.shrink(held.bytes() - widen(firsts.capacity() * size_of::<u32>()));
        let count = u32::try_from(firsts.len() - 1).expect("no more than the nodes");
        let round = rounds(ranks, ctx, Purpose::LEIDEN_REFINE_ROUND);
        let tasks = index(count.into()).div_ceil(RANK_BLOCK.get());
        let (blocks, starts) = drawn(ranks, memory, count, tasks, |t, sink| {
            let task = (0..count).skip(t * RANK_BLOCK.get()).take(RANK_BLOCK.get());
            task.for_each(|b| sink.push(round(b), b));
        })?;
        Ok(Self::Blocks {
            firsts: Held::new(firsts, held),
            blocks,
            starts,
        })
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
        if !by_id() {
            blocks.whole_mut().sort_unstable();
        }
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

/// Where the blocks of a level are cut (module documentation).
struct Cuts {
    /// The entries of positive weight before each block of [`Ranks`], then all of them.
    before: Vec<u64>,
    /// `log2 E`.
    shift: u32,
}

impl Cuts {
    fn new<S: Source>(g: LevelGraph<'_, '_, '_, S>, ranks: &Ranks<'_>) -> Result<Self, Error> {
        let sums = par::map_ranges(ranks.blocks(), NonZeroUsize::MIN, |r| {
            let mut sum = 0;
            r.for_each(|b| ranks.each(b, |v, _| sum += g.entries(v)));
            sum
        });
        let mut total = 0;
        let mut before: Vec<u64> = (0..1).collect();
        before.extend(sums.iter().map(|sum| {
            total += sum;
            total
        }));
        if total >= 1 << 46 {
            return Err(Error::Invalid("Leiden: a level of 2^46 entries or more"));
        }
        let shift = block_shift(total, sub_rounds(ranks));
        Ok(Self { before, shift })
    }

    /// No level has more blocks.
    fn most_blocks(&self) -> u64 {
        (self.before[self.before.len() - 1] >> self.shift) + 1
    }

    /// Calls `f(v, block)` for each node `v` with an entry in block `b` of [`Ranks`], in
    /// order, with the number of its block of entries.
    fn each<S: Source>(
        &self,
        g: LevelGraph<'_, '_, '_, S>,
        ranks: &Ranks<'_>,
        b: usize,
        mut f: impl FnMut(u32, u32),
    ) {
        let mut at = self.before[b];
        ranks.each(b, |v, _| {
            // Below 2^32: below 64R when `shift` < 14 (`block_shift`), below 2^46 / 2^14
            // otherwise.
            f(v, u32::try_from(at >> self.shift).expect("below 2^32"));
            at += g.entries(v);
        });
    }
}

/// Trial: whether a sweep of local moving visits the blocks in the order of their ids.
fn by_id() -> bool {
    crate::leiden::ORDER.load(std::sync::atomic::Ordering::Relaxed) == 1
}

/// The sub-round that `purpose` draws for each number.
fn rounds(ranks: &Ranks<'_>, ctx: &Ctx<'_>, purpose: Purpose) -> impl Fn(u32) -> usize + Sync {
    let bits = 64 - sub_rounds(ranks).trailing_zeros();
    move |x| index(draw(ctx.options.seed, purpose, ctx.counter(x)) >> bits)
}

/// The `len` ids that the tasks `emit` send to their sub-rounds, sub-round by sub-round, and
/// where each sub-round starts.
fn drawn(
    ranks: &Ranks<'_>,
    memory: &Memory,
    len: u32,
    tasks: usize,
    emit: impl Fn(usize, &mut par::Sink<'_, &mut [u32]>) + Send + Sync,
) -> Result<(NodeArray<u32>, Vec<usize>), Error> {
    let mut ids = array(memory, "schedule", index(len.into()), |_| 0_u32)?;
    let buckets = NonZeroUsize::new(index(sub_rounds(ranks).into())).expect("non-zero");
    let starts = par::scatter(
        memory,
        "sub-rounds",
        tasks,
        buckets,
        |t, sink| {
            emit(t, sink);
            Ok::<(), Error>(())
        },
        [ids.whole_mut()],
    )?;
    Ok((ids, starts))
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
