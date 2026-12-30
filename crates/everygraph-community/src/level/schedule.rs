// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which nodes a sweep visits, and how it runs over them.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{Held, Memory, MemoryKind, NodeArray, index, par, widen};
use everygraph_kernels::edge_map::{EdgeMap, Error, Node, Reduce, Row, Source, Worker};

use super::{
    BLOCKS_PER_ROUND, Ctx, LevelGraph, MAX_BLOCK_SHIFT, MAX_ROUNDS, ORDER_BLOCK, ROUND_GRAIN,
    ROUND_NODES, Ranks, SERIAL,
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
        blocks: NodeArray<Block>,
        starts: Vec<usize>,
    },
}

/// A block of refinement's schedule: the nodes with an entry from `first` to before `end`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Block {
    /// The sub-round drawn for it.
    round: u32,
    pub(super) first: u32,
    end: u32,
    /// How many they are.
    pub(super) count: u32,
}

impl Block {
    /// Its nodes, and those without an entry that lie between.
    pub(super) fn nodes(&self) -> Range<u32> {
        self.first..self.end
    }
}

/// The most bytes that the blocks of a schedule of refinement take on a level of at most
/// `nodes` nodes and `entries` entries: their first nodes beside them while they are made,
/// and then the places of a sub-round's.
pub(super) fn blocks_bytes(nodes: u64, entries: u64) -> u64 {
    most_blocks(nodes, entries) * widen(size_of::<u64>() + size_of::<Block>())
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
        let round = rounds(ranks, ctx, Purpose::LEIDEN_ROUND);
        let mut ids = array(memory, "schedule", index(ranks.count().into()), |_| 0_u32)?;
        let buckets = NonZeroUsize::new(index(sub_rounds(ranks).into())).expect("non-zero");
        let drawn = par::scatter(
            memory,
            "sub-rounds",
            ranks.blocks(),
            buckets,
            |b, sink| {
                cuts.each(g, ranks, b, |(v, _), block| {
                    sink.push(index(round(block).into()), v);
                });
                Ok::<(), Error>(())
            },
            [ids.whole_mut()],
        )?;
        let most = index(most_nodes(ranks.count().into()));
        let starts = drawn.windows(2).flat_map(|r| (r[0]..r[1]).step_by(most));
        let starts = starts.chain([ids.len()]).collect();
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
        let firsts = Cuts::new(g, ranks)?.firsts(g, ranks, memory)?;
        // Those of the blocks that a list starts in.
        let started = || {
            let firsts = firsts.whole().iter().map(|x| x.load(Relaxed));
            firsts.filter(|&x| x != NO_FIRST).map(halves)
        };
        let end = u32::try_from(ranks.k.len()).expect("a node count");
        let ends = started().skip(1).chain([(end, ranks.count())]);
        let round = rounds(ranks, ctx, Purpose::LEIDEN_REFINE_ROUND);
        let mut blocks = array(memory, "schedule", started().count(), |_| Block::default())?;
        let places = blocks.whole_mut().iter_mut().zip(0..);
        for ((block, place), ((first, rank), (end, next))) in places.zip(started().zip(ends)) {
            *block = Block {
                round: round(place),
                first,
                end,
                count: next - rank,
            };
        }
        // A serial sort: a block has 2^14 entries on a level where the time shows.
        blocks
            .whole_mut()
            .sort_unstable_by_key(|b| (b.round, b.first));
        let starts = cut(blocks.whole(), most_nodes(ranks.count().into()));
        Ok(Self::Blocks { blocks, starts })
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

    /// How many blocks there are, with those that no list starts in.
    fn blocks(&self) -> usize {
        index(self.before[self.before.len() - 1] >> self.shift) + 1
    }

    /// The first node of each block in the high half of a value and its number among those with
    /// an entry in the low half ([`halves`]); [`NO_FIRST`] where no list starts in the block.
    fn firsts<S: Source>(
        &self,
        g: LevelGraph<'_, '_, '_, S>,
        ranks: &Ranks<'_>,
        memory: &Memory,
    ) -> Result<NodeArray<AtomicU64>, Error> {
        let firsts = array(memory, "schedule", self.blocks(), |_| {
            AtomicU64::new(NO_FIRST)
        })?;
        let of = firsts.whole();
        par::for_each_range(ranks.blocks(), NonZeroUsize::MIN, |r| {
            for b in r {
                let mut last = None;
                self.each(g, ranks, b, |(v, rank), block| {
                    if last.replace(block) != Some(block) {
                        let first = u64::from(v) << 32 | u64::from(rank);
                        of[index(block.into())].fetch_min(first, Relaxed);
                    }
                });
            }
        });
        Ok(firsts)
    }

    /// Calls `f((v, r), block)` for each node `v` with an entry in block `b` of [`Ranks`], in
    /// order, with its number `r` and the number of its block of entries.
    fn each<S: Source>(
        &self,
        g: LevelGraph<'_, '_, '_, S>,
        ranks: &Ranks<'_>,
        b: usize,
        mut f: impl FnMut((u32, u32), u32),
    ) {
        let mut at = self.before[b];
        ranks.each(b, |v, r| {
            // Below 2^32: below 64R when `shift` < 14 (`block_shift`), below 2^46 / 2^14
            // otherwise.
            f((v, r), u32::try_from(at >> self.shift).expect("below 2^32"));
            at += g.entries(v);
        });
    }
}

/// Above every first node of a block ([`Cuts::firsts`]).
const NO_FIRST: u64 = u64::MAX;

/// The high and the low half of `x`.
fn halves(x: u64) -> (u32, u32) {
    let half = |x| u32::try_from(x).expect("32 bits");
    (half(x >> 32), half(x & u64::from(u32::MAX)))
}

/// The sub-round that `purpose` draws for each number.
fn rounds(ranks: &Ranks<'_>, ctx: &Ctx<'_>, purpose: Purpose) -> impl Fn(u32) -> u32 + Sync {
    let bits = 64 - sub_rounds(ranks).trailing_zeros();
    move |x| {
        let round = draw(ctx.options.seed, purpose, ctx.counter(x)) >> bits;
        u32::try_from(round).expect("at most `MAX_ROUNDS`")
    }
}

/// Where each sub-round starts, and the last ends, of `blocks` in the order of their
/// sub-rounds: those drawn, a drawn one of more than `most` nodes in two or more.
fn cut(blocks: &[Block], most: u64) -> Vec<usize> {
    let (mut starts, mut nodes) = (Vec::new(), 0);
    for (i, b) in blocks.iter().enumerate() {
        nodes += u64::from(b.count);
        if i == 0 || blocks[i - 1].round != b.round || nodes > most {
            starts.push(i);
            nodes = b.count.into();
        }
    }
    starts.push(blocks.len());
    starts
}

/// The number of sub-rounds of a level of the deterministic mode, from its nodes with an
/// entry (module documentation).
fn sub_rounds(ranks: &Ranks<'_>) -> u32 {
    rounds_of(ranks.count().into())
}

/// The sub-rounds that a level of `nodes` nodes draws.
fn rounds_of(nodes: u64) -> u32 {
    let rounds = (nodes / ROUND_NODES).next_power_of_two();
    u32::try_from(rounds.clamp(4, MAX_ROUNDS.into())).expect("at most `MAX_ROUNDS`")
}

/// The most nodes of a sub-round of a level of `nodes` nodes, and no fewer of a level of more
/// nodes: over three times those of an average one. A draw gives more only where the nodes are
/// in few blocks, of short lists, and most of these come together; then the sub-round is cut
/// ([`Block`]s stay whole). So what a sub-round needs is bounded on every graph.
pub(super) fn most_nodes(nodes: u64) -> u64 {
    nodes.min(4 * ROUND_NODES.max(nodes / u64::from(MAX_ROUNDS)))
}

/// The most blocks of a level of at most `nodes` nodes and `entries` entries: under twice the
/// [`BLOCKS_PER_ROUND`] of every sub-round, or blocks of `2^MAX_BLOCK_SHIFT` entries; and none
/// without an entry but the last.
fn most_blocks(nodes: u64, entries: u64) -> u64 {
    let drawn = 2 * BLOCKS_PER_ROUND * u64::from(rounds_of(nodes));
    drawn.max(entries >> MAX_BLOCK_SHIFT).min(entries) + 1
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
