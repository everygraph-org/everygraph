// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Passes 2 to 4 for any source of items ([`Items`]) of any kind ([`Item`]): the counts,
//! the buckets and the lists of one adjacency, written as its sections, with the
//! columns stored beside it. The out-adjacency reads the rows; the in-adjacency reads
//! the out-adjacency and its columns (module `transpose`).

use std::sync::{Mutex, PoisonError};

use everygraph_core::{ByteSink, MAX_ALLOCATION_BYTES, Memory, MemoryKind, Reservation};
use everygraph_format::adjacency::{
    AdjacencyStats, InLists, IndexBuilder, ListCounts, STATS_HEAP_BYTES, encode_events,
    events_section_bytes,
};
use everygraph_format::container::{Kind, Writer};

use super::columns::{self, Item, Out, Stored};
use super::fill::{self, Resident};
use super::finish::{Finish, Multiplicities, Output, PairCounts, finish_round, multiplicities};
use super::layout::{Costs, CutMemory, Layout, Sizing, Uncut, finish_bytes};
use super::needs::{Cut, Held, MappedRows, Shape, Sizes};
use super::rows::{BlockCounts, Ends, ItemCounts, Items, each_block};
use super::transpose::in_costs;
use super::{BuildError, BuildPhase, Duplicates, GraphOptions, Progress, Tuning, widen};
use crate::ids::{Scratch, Working};

/// The section names of one adjacency, and the prefix of its column scopes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Names {
    pub(super) adjacency: &'static str,
    pub(super) data: &'static str,
    pub(super) index: &'static str,
    pub(super) events: &'static str,
    pub(super) stats: &'static str,
}

/// What the build of one adjacency needs besides its items.
pub(super) struct Context<'a, Sc> {
    pub(super) graph: GraphOptions,
    pub(super) memory: &'a Memory,
    pub(super) scratch: &'a Sc,
    pub(super) tuning: &'a Tuning,
    pub(super) threads: usize,
    pub(super) progress: &'a dyn Progress,
}

/// The items of an adjacency in their buckets: in memory, or spilled.
pub(super) struct Filled<T: Copy, R> {
    layout: Layout,
    resident: Resident<T>,
    spills: Vec<R>,
    index: IndexBuilder,
    /// What the counting pass counted.
    pub(super) pass: BlockCounts,
    /// Nodes that no item starts at or, with `ends`, ends at.
    pub(super) isolates: u64,
    /// Bytes written to spill files.
    pub(super) spilled_bytes: u64,
}

impl<T: Copy, R> Filled<T, R> {
    /// The cut of the items.
    pub(super) fn layout(&self) -> &Layout {
        &self.layout
    }
}

/// What [`write_lists`] wrote.
pub(super) struct Written {
    pub(super) pairs: PairCounts,
    /// Bytes of the `.events` section; 0 when there is none.
    pub(super) events_bytes: u64,
    /// The statistics, written once the size of the in-lists is known.
    pub(super) stats: PendingStats,
}

/// The `.stats` record of an adjacency whose lists are written, but for the size of its
/// in-lists, which the transposition or a count gives (`docs/spec/eg-adjacency.md`
/// § 3.3).
pub(super) struct PendingStats {
    name: &'static str,
    stats: AdjacencyStats,
    binding: [u8; 32],
    /// The size of these lists: the in-lists of their transpose.
    pub(super) size: InLists,
    _held: Reservation,
}

impl PendingStats {
    /// Writes the record, with the size of the in-lists `in_lists`.
    pub(super) fn write<K: ByteSink>(
        self,
        writer: &mut Writer<K>,
        in_lists: InLists,
    ) -> Result<(), BuildError> {
        let bytes = self.stats.with_in_lists(in_lists).to_bytes(&self.binding);
        writer.add_section(self.name, Kind::ADJACENCY_STATS, &bytes, None)?;
        Ok(())
    }
}

/// Bytes per node of an index being built (`IndexBuilder`): a degree and a record end.
pub(super) const INDEX_BYTES: u64 = 4 + 8;

/// Each of `threads` threads' batch of spilled items `T`, held while the items are read
/// when a round spills.
pub(super) fn batch_bytes<T: Item>(threads: usize, tuning: &Tuning) -> u64 {
    widen(threads) * widen(tuning.spill_batch) * widen(size_of::<(u32, T)>())
}

/// The buffers held while the lists are finished: the multiplicities, the column files,
/// the statistics, and the reader of a spill file.
pub(super) fn list_buffers(columns: usize) -> u64 {
    widen(super::finish::MULTIPLICITY_BUFFER)
        + widen(columns * columns::COLUMN_BUFFER)
        + widen(STATS_HEAP_BYTES)
        + widen(fill::READ_BUFFER)
}

/// `tuning` for items `T`: a segment of the bucket columns is one allocation.
pub(super) fn tuned<T: Item>(tuning: &Tuning) -> Tuning {
    let most_bits = (MAX_ALLOCATION_BYTES / widen(size_of::<T>())).ilog2();
    Tuning {
        segment_bits: tuning.segment_bits.min(most_bits),
        ..*tuning
    }
}

/// What the build of the out-adjacency held before its cut, beside the item counts and
/// the index, for its checkpoint ([`Progress::checkpoint`]).
pub(super) struct BeforeCut {
    pub(super) shape: Shape,
    /// A mapped row.
    pub(super) row: u64,
    /// The text of a block in flight (`TextReader::text_bytes`).
    pub(super) text_bytes: u64,
    /// The digests and the dictionary's resident part.
    pub(super) digests: u64,
    pub(super) dictionary: u64,
    /// What the first pass held for the tallies of the blocks.
    pub(super) tallies: u64,
    /// The build's ledger in all.
    pub(super) ledger: u64,
    pub(super) in_adjacency: bool,
    /// What building the dictionary needed at the least.
    pub(super) working: Working,
}

/// Pass 2: the items of each of `nodes` nodes counted, and what `ends` keeps of the
/// nodes items end at.
pub(super) fn count<T: Item, I: Items<T>>(
    items: &I,
    nodes: u32,
    ends: Ends,
    memory: &Memory,
) -> Result<(ItemCounts, BlockCounts), BuildError> {
    let counts = ItemCounts::new(memory, nodes, ends)?;
    let pass = each_block(items.blocks(), |block| {
        items.items(block, |u, v: T| {
            counts.add(u);
            if ends != Ends::None {
                counts.target(v.target());
            }
        })
    })?;
    Ok((counts.checked()?, pass))
}

/// Passes 2 and 3 of the out-adjacency: the items of each of `nodes` nodes counted
/// ([`count`]), cut into buckets within the budget, and sent to them. `columns` is the
/// number of columns stored beside the lists, and `digest` the most the digest of one of
/// them holds once the lists are written. The cut is the build's checkpoint: what it
/// counted goes to [`Progress::checkpoint`], which may refuse it before it holds
/// anything more, or have it give back the rows the counting pass kept.
pub(super) fn fill_lists<T: Item, I: Items<T>, Sc: Scratch>(
    items: &mut I,
    nodes: u32,
    ends: Ends,
    (columns, transposition, digest): (usize, Option<u64>, u64),
    before: &BeforeCut,
    cx: &Context<'_, Sc>,
) -> Result<Filled<T, Sc::Source>, BuildError> {
    let (graph, memory) = (cx.graph, cx.memory);
    let tuning = &tuned::<T>(cx.tuning);
    let (counts, pass) = count::<T, I>(items, nodes, ends, memory)?;
    let isolates = counts.isolates();

    // The index is made once the counts are given back, after the cut.
    let index_bytes = INDEX_BYTES * u64::from(nodes);
    let events = graph.duplicates == Duplicates::Events;
    let in_bucket = in_bucket(&counts, events, columns);
    let costs = Costs::of::<T>(events, columns);
    let uncut = Uncut {
        nodes,
        most: before.shape.most_items(graph.directed),
        blocks: items.blocks(),
        events,
        costs,
    };
    // The cut in `room`, the ledger's room beside the digests, the dictionary and what
    // the reads hold.
    let cut_in = |items: &I, room: u64| {
        let reading = room.saturating_sub(index_bytes);
        let work = CutMemory {
            reading,
            // What the reads hold is given back before the lists are finished.
            after: reading.saturating_add(items.held()),
            batches: batch_bytes::<T>(cx.threads, tuning),
            lists: list_buffers(columns),
            transposition: transposition.map(|columns| (columns, in_bucket)),
            identity: Some(digest),
            rounding: memory.pages().rounding(),
        };
        Sizing::of(|| counts.values(), uncut, work, tuning, cx.threads)
    };
    let room = memory.available() + counts.bytes();
    let mut sizing = cut_in(items, room)?;
    let cut = Cut {
        counts: &counts,
        nodes,
        shape: before.shape,
        sizes: Sizes {
            costs,
            row: before.row,
            batch: batch_bytes::<T>(1, tuning),
            columns,
        },
        text_bytes: before.text_bytes,
        events,
        directed: graph.directed,
        in_adjacency: before.in_adjacency,
        transposition: transposition.map(|columns| (columns, in_bucket)),
        digest,
        tuning: *tuning,
        held: Held {
            ledger: before.ledger,
            digests: before.digests,
            tallies: before.tallies,
            dictionary: before.dictionary,
            counts: counts.bytes(),
            available: memory.available(),
        },
        working: before.working,
    };
    let rows = cx.progress.checkpoint(&cut)?;
    if rows == MappedRows::GiveBack {
        let kept = items.held();
        items.give_back_kept();
        // The checkpoint may have lowered the claim to the plan: the cut is made in
        // the room that plan counted, the rows given back added.
        sizing = cut_in(items, room + kept - items.held())?;
    }
    debug_assert_eq!(
        sizing.holders(),
        cut.holders(
            cx.threads,
            before.ledger,
            cut.mapped(cx.threads, before.ledger, rows)
        ),
        "the cut is the one its checkpoint planned"
    );
    let layout = laid_out(&counts, sizing, memory)?;
    drop(counts);
    fill_cut(items, layout, nodes, (pass, isolates), cx)
}

/// The buckets of the cut `sizing` that was made of `counts`. The directory is made while
/// the counts are held, in the room of the index, which is larger than they are.
///
/// # Errors
///
/// [`BuildError::Budget`] for a step the cut found too large for its memory.
pub(super) fn laid_out(
    counts: &ItemCounts,
    sizing: Sizing,
    memory: &Memory,
) -> Result<Layout, BuildError> {
    let sizing = sizing.checked()?;
    Layout::new(counts.values(), sizing, memory)
}

/// What the in pass's bucket of its longest list takes at the least when it is loaded and
/// finished, from the items `counts` counted that end at each node, with `columns` stored
/// columns: 0 when they are not counted. Every event kept, the in pass has an item for
/// each item of the out pass (`Reversed`).
fn in_bucket(counts: &ItemCounts, events: bool, columns: usize) -> u64 {
    counts.longest_in().map_or(0, |longest| {
        let costs = in_costs(events, columns);
        costs.item * longest + finish_bytes(longest, 1, costs)
    })
}

/// Pass 3: the items sent to the buckets of `layout`, in memory or to spill files, once
/// their counts are given back, beside the index of `nodes` nodes being made. `pass` and
/// `isolates` are what the counting pass found.
pub(super) fn fill_cut<T: Item, I: Items<T>, Sc: Scratch>(
    items: &I,
    layout: Layout,
    nodes: u32,
    (pass, isolates): (BlockCounts, u64),
    cx: &Context<'_, Sc>,
) -> Result<Filled<T, Sc::Source>, BuildError> {
    let tuning = &tuned::<T>(cx.tuning);
    let index = IndexBuilder::new(cx.memory, nodes)?;
    let (resident, spills, spilled_bytes) =
        fill::fill(items, &layout, cx.memory, cx.scratch, tuning)?;
    Ok(Filled {
        layout,
        resident,
        spills,
        index,
        pass,
        isolates,
        spilled_bytes,
    })
}

/// Pass 4: the buckets finished in node order, their records written to the data
/// section, then the index, when some pair repeats the `.events` section, and the
/// columns of `columns` under the scopes of `names`. The statistics (bound to the index
/// and the data) are counted on the way; the caller writes them.
pub(super) fn write_lists<T: Item, K: ByteSink, Sc: Scratch>(
    filled: Filled<T, Sc::Source>,
    writer: &mut Writer<K>,
    names: Names,
    columns: &[Out],
    cx: &Context<'_, Sc>,
) -> Result<Written, BuildError> {
    let Filled {
        layout,
        mut resident,
        spills,
        index,
        ..
    } = filled;
    let (memory, scratch) = (cx.memory, cx.scratch);
    let tuning = &tuned::<T>(cx.tuning);
    // The statistics are counted on the way: their memory is held from the start, so
    // that a budget without room fails before any work.
    let mut stats_held = memory.reserve(
        "adjacency statistics",
        MemoryKind::Anonymous,
        widen(STATS_HEAP_BYTES),
    )?;
    let mut output = Output {
        data: writer.begin_section(names.data, Kind::ADJACENCY_DATA, None)?,
        index,
        multiplicities: Multiplicities::new(memory),
        columns: Stored::new(columns, scratch, memory)?,
        counts: PairCounts::default(),
        lists: ListCounts::default(),
    };
    let how = Finish {
        graph: cx.graph,
        columns,
    };
    for round in 0..layout.sizing.resident_rounds {
        super::go_on(cx.progress)?;
        let (buckets, _lists) = finish_round(&mut resident, 0, &layout, round, how, memory)?;
        for bucket in buckets {
            output.take(bucket, scratch)?;
        }
        cx.progress.advance(BuildPhase::Building, 1);
    }
    drop(resident);
    // The largest step after the reads, a spilled round among them, has its room: the
    // reads, the resident buckets and the spill writers are given back.
    debug_assert!(
        memory.available() >= layout.sizing.largest_step,
        "{} available, {} expected",
        memory.available(),
        layout.sizing.largest_step
    );
    for (round, spill) in (layout.sizing.resident_rounds..layout.round_count()).zip(&spills) {
        super::go_on(cx.progress)?;
        let mut items = fill::load_round::<T, _>(spill, &layout, round, memory, tuning)?;
        let held_from = layout.offsets[layout.rounds[round]];
        let (buckets, _lists) = finish_round(&mut items, held_from, &layout, round, how, memory)?;
        for bucket in buckets {
            output.take(bucket, scratch)?;
        }
        cx.progress.advance(BuildPhase::Building, 1);
    }
    drop(spills);

    let Output {
        data,
        index,
        multiplicities: stored,
        columns: values,
        counts: pairs,
        lists,
    } = output;
    data.finish()?;
    let stored = stored.finish(scratch)?;
    let stats = AdjacencyStats::new(index.profile(), lists);
    let size = InLists {
        data_bytes: index.data_bytes(),
        max_degree: stats.degrees().max_degree(),
    };
    let index = index.finish(stored.is_some())?;
    writer.add_section(names.index, Kind::ADJACENCY_INDEX, &index, None)?;
    drop(index);
    let hash = |name| writer.get(name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(&hash(names.index), &hash(names.data));
    // What the record keeps until it is written: its profile, then its bytes.
    let nodes = stats.degrees().nodes();
    stats_held.try_resize(widen(
        stats.degrees().heap_bytes() + AdjacencyStats::section_bytes(nodes),
    ))?;
    let stats = PendingStats {
        name: names.stats,
        stats,
        binding,
        size,
        _held: stats_held,
    };
    let mut events_bytes = 0;
    if let Some((ones, file)) = &stored {
        let section_bytes = events_section_bytes(pairs.entries, pairs.events)
            .ok_or(BuildError::TooLarge("the .events section"))?;
        // The sequence, then its bytes beside it.
        let mut held = memory.reserve(
            "events section",
            MemoryKind::Anonymous,
            section_bytes.saturating_mul(2),
        )?;
        let error = Mutex::new(None);
        let sequence = multiplicities(*ones, file, memory, &error)?;
        let section = encode_events(pairs.entries, pairs.events, sequence);
        if let Some(e) = error.into_inner().unwrap_or_else(PoisonError::into_inner) {
            return Err(e);
        }
        let section = section?;
        held.shrink(section_bytes);
        events_bytes = widen(section.len());
        writer.add_section(names.events, Kind::ADJACENCY_EVENTS, &section, None)?;
    }
    let shape = (pairs.entries, pairs.events);
    values.write(columns, names.adjacency, shape, scratch, writer, memory)?;
    Ok(Written {
        pairs,
        events_bytes,
        stats,
    })
}
