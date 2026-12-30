// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Passes 2 to 4 for any source of items ([`Items`]) of any kind ([`Item`]): the counts,
//! the buckets and the lists of one adjacency, written as its sections, with the
//! columns stored beside it. The out-adjacency reads the rows; the in-adjacency reads
//! the out-adjacency and its columns (module `transpose`).

use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSink, ByteSource, MAX_ALLOCATION_BYTES, Memory, MemoryKind, Reservation, par,
};
use everygraph_format::adjacency::{
    AdjacencyStats, DegreeProfile, InLists, ListCounts, ListWriter, STATS_HEAP_BYTES,
    encode_events, events_section_bytes, index_bytes_bound, list_bytes_bound,
};
use everygraph_format::container::{Kind, Writer, writing_bytes};

use super::columns::{self, FromRow, Item, Layouts, Out, Stored};
use super::fill::{self, Resident};
use super::finish::{Finish, Multiplicities, Output, PairCounts, finish_round, multiplicities};
use super::layout::{
    Costs, CutMemory, FILLING_ARRAYS, Layout, Sizing, Uncut, index_bytes, index_room, values,
};
use super::needs::cut::{Held as Term, Pass, Stage};
use super::needs::{Cut, Held, MappedRows, Shape, Sizes};
use super::rows::{BlockCounts, Ends, ItemCounts, Items, Rows, each_block};
use super::{BuildError, BuildPhase, Duplicates, GraphOptions, Progress, Resources, Tuning, widen};
use crate::ids::{Scratch, Working};
use crate::table::EdgeTable;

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
    pub(super) held: &'a Stage,
    pub(super) scratch: &'a Sc,
    pub(super) tuning: &'a Tuning,
    pub(super) resources: Resources,
    pub(super) progress: &'a dyn Progress,
    /// What the copy of the dictionary holds, once the lists are written (`copy_bytes`).
    pub(super) copy: u64,
}

/// The items of an adjacency in their buckets: in memory, or spilled.
pub(super) struct Filled<T: Copy, R> {
    layout: Layout,
    resident: Resident<T>,
    spills: Vec<R>,
    index: ListWriter,
    /// What the counting pass counted.
    pub(super) pass: BlockCounts,
    /// Nodes that no item starts at or, with `ends`, ends at.
    pub(super) isolates: u64,
    /// Bytes written to spill files.
    pub(super) spilled_bytes: u64,
    /// What the build goes on with from the checkpoint at the cut.
    pub(super) resources: Resources,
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
    degrees: DegreeProfile,
    lists: ListCounts,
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
        let stats = AdjacencyStats::new(self.degrees, self.lists, in_lists);
        let bytes = stats.to_bytes(&self.binding);
        writer.add_section(self.name, Kind::ADJACENCY_STATS, &bytes, None)?;
        Ok(())
    }
}

/// The most [`PendingStats`] holds of the statistics of `nodes` lists: its profile, then its
/// bytes beside it.
pub(super) fn stats_bytes(nodes: u32) -> u64 {
    widen(DegreeProfile::heap_bytes_for(nodes) + AdjacencyStats::section_bytes(nodes))
}

/// Each of `threads` threads' batch of spilled items `T`, held while the items are read
/// when a round spills.
pub(super) fn batch_bytes<T: Item>(threads: usize, tuning: &Tuning) -> u64 {
    widen(threads) * widen(tuning.spill_batch) * widen(size_of::<(u32, T)>())
}

/// The buffers held while the lists of `nodes` nodes and at most `items` items are finished,
/// with `columns` columns beside them and every event where `events`: the multiplicities, the
/// column files, the statistics, the reader of a spill file, and what the writer of the graph
/// file holds for the largest of their sections.
pub(super) fn list_buffers(nodes: u32, items: u64, events: bool, columns: usize) -> u64 {
    widen(super::finish::MULTIPLICITY_BUFFER)
        + widen(columns * columns::COLUMN_BUFFER)
        + widen(STATS_HEAP_BYTES)
        + widen(fill::READ_BUFFER)
        + writing_bytes(largest_section(nodes, items, events, columns))
}

/// The largest section of those lists.
pub(super) fn largest_section(nodes: u32, items: u64, events: bool, columns: usize) -> u64 {
    // A column has 8 bytes a row, and what frames each batch is much less than a 1024th of it.
    let values = items.saturating_mul(8);
    let sections = [
        list_bytes_bound(items),
        index_bytes_bound(nodes.into(), items),
        match events {
            true => events_section_bytes(items, items).unwrap_or(u64::MAX),
            false => 0,
        },
        match columns {
            0 => 0,
            _ => values.saturating_add((values >> 10) + (1 << 20)),
        },
    ];
    sections.into_iter().max().unwrap_or(0)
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
    /// The digests with what the reader holds, of that the scratch held in memory, and the
    /// dictionary's resident part.
    pub(super) digests: u64,
    pub(super) reader: u64,
    pub(super) scratch: Option<u64>,
    pub(super) dictionary: u64,
    /// What the first pass held for the tallies of the blocks.
    pub(super) tallies: u64,
    pub(super) in_adjacency: bool,
    /// What building the dictionary needed at the least.
    pub(super) working: Working,
}

/// Pass 2: the items of each of `nodes` nodes counted, and what `ends` keeps of the
/// nodes items end at. A node may have at most a segment of `tuning`.
pub(super) fn count<T: Item, I: Items<T>>(
    items: &I,
    nodes: u32,
    ends: Ends,
    tuning: &Tuning,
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
    Ok((counts.checked(1 << tuning.segment_bits)?, pass))
}

/// Passes 2 and 3 of the out-adjacency: the items of each of `nodes` nodes counted
/// ([`count`]), cut into buckets within the budget, and sent to them. `columns` are the
/// ones stored beside the lists. The cut is the build's checkpoint: what it counted goes
/// to [`Progress::checkpoint`], which may refuse it before it holds anything more, or have
/// it go on with fewer threads, or give back the rows the counting pass kept. The
/// transposition that follows is checked here too, before the lists are written.
pub(super) fn fill_lists<E, D, T, Sc>(
    items: &mut Rows<'_, '_, E, D, T>,
    nodes: u32,
    ends: Ends,
    columns: Layouts,
    before: &BeforeCut,
    cx: &Context<'_, Sc>,
) -> Result<Filled<T, Sc::Source>, BuildError>
where
    E: EdgeTable,
    D: ByteSource + Sync,
    T: FromRow,
    Sc: Scratch,
{
    let (graph, memory, read_on) = (cx.graph, cx.memory, cx.resources);
    let tuning = &tuned::<T>(cx.tuning);
    let (counts, pass) = par::with_threads(read_on.threads, || {
        count::<T, _>(&*items, nodes, ends, tuning, cx.held.at(Term::Counts))
    })??;
    let isolates = counts.isolates();
    let more = (everygraph_core::stage::fault(26) && read_on.threads.get() > 1)
        || (everygraph_core::stage::fault(27) && counts.lengths().items() > 10_000);
    let more = more.then(|| {
        let memory = cx.held.at(Term::Counts);
        memory.reserve("more", MemoryKind::Anonymous, 4 << 10)
    });
    let _more = more.transpose()?;

    let events = graph.duplicates == Duplicates::Events;
    let costs = Costs::of::<T>(events, columns.columns());
    let uncut = Uncut {
        nodes,
        most: before.shape.most_items(graph.directed),
        blocks: items.blocks(),
        events,
        costs,
    };
    // The cut on `threads` threads in `room`, the ledger's room beside the digests, the
    // dictionary and what the reads hold.
    let cut_in = |items: &Rows<'_, '_, E, D, T>, room: u64, threads: usize| {
        let index = index_bytes(nodes.into(), uncut.most);
        let work = CutMemory {
            reading: room.saturating_sub(index_room(nodes, uncut.most)),
            // What the reads hold is given back before the lists are finished.
            after: room.saturating_sub(index).saturating_add(items.held()),
            batches: batch_bytes::<T>(threads, tuning),
            lists: list_buffers(nodes, uncut.most, events, columns.columns()),
            identity: Some(columns.digest()),
            copy: cx.copy,
            rounding: memory.pages().rounding(),
        };
        Sizing::of(counts.lengths(), uncut, work, tuning, threads)
    };
    let room = memory.available() + counts.bytes();
    let mut sizing = cut_in(items, room, read_on.threads.get())?;
    let cut = Cut {
        lengths: counts.lengths(),
        in_lengths: counts.in_lengths(),
        nodes,
        shape: before.shape,
        sizes: Sizes {
            costs,
            row: before.row,
            batch: batch_bytes::<T>(1, tuning),
            columns: columns.columns(),
        },
        columns,
        events,
        directed: graph.directed,
        in_adjacency: before.in_adjacency,
        tuning: *tuning,
        held: Held {
            digests: before.digests,
            reader: before.reader,
            scratch: before.scratch,
            tallies: before.tallies,
            dictionary: before.dictionary,
            copy: cx.copy,
            counts: counts.bytes(),
            available: memory.available(),
        },
        resources: read_on,
        working: before.working,
    };
    let (resources, rows) = cx.progress.checkpoint(&cut)?;
    let (threads, ledger) = (resources.threads.get(), resources.ledger);
    if rows == MappedRows::GiveBack || resources != read_on {
        // The checkpoint may have lowered the claim to the plan: the cut is made in the
        // room that plan counted, with what the reads and the threads gave back.
        let given_back = items.keep(threads, rows) + (ledger - read_on.ledger);
        sizing = cut_in(items, room + given_back, threads)?;
    }
    debug_assert_eq!(
        sizing.holders(),
        cut.holders(threads, ledger, cut.mapped(threads, ledger, rows)),
        "the cut is the one its checkpoint planned"
    );
    cut.check_transposition(threads, ledger)?;
    let cx = &Context { resources, ..*cx };
    par::with_threads(resources.threads, || {
        let layout = laid_out(counts, sizing, cx.held)?;
        cx.held.enter(Pass::Filling);
        fill_cut(items, layout, (pass, isolates), cx)
    })?
}

/// The buckets of the cut `sizing` that was made of `counts`, which are given back. The
/// directory is made while the counts of the items are held, in the room kept for the index
/// ([`index_room`]).
///
/// # Errors
///
/// [`BuildError::Budget`] for a step the cut found too large for its memory.
pub(super) fn laid_out(
    counts: ItemCounts,
    sizing: Sizing,
    held: &Stage,
) -> Result<Layout, BuildError> {
    let sizing = sizing.checked()?;
    let counts = counts.into_items();
    held.enter(Pass::Cutting);
    let memory = held.at(Term::Directory);
    let (nodes, most) = sizing.lists();
    debug_assert!(
        counts.reserved_bytes()
            <= index_room(nodes, most) + memory.pages().rounding().most(FILLING_ARRAYS),
        "the counts are in the room of the index"
    );
    Layout::new(values(&counts), sizing, memory)
}

/// Pass 3: the items sent to the buckets of `layout`, in memory or to spill files, once
/// their counts are given back, beside the index being made. `pass` and `isolates` are what
/// the counting pass found.
pub(super) fn fill_cut<T: Item, I: Items<T>, Sc: Scratch>(
    items: &I,
    layout: Layout,
    (pass, isolates): (BlockCounts, u64),
    cx: &Context<'_, Sc>,
) -> Result<Filled<T, Sc::Source>, BuildError> {
    let tuning = &tuned::<T>(cx.tuning);
    let (nodes, most) = layout.sizing.lists();
    let mut index = ListWriter::new(cx.held.at(Term::Index), 0)?;
    index.reserve(nodes, most)?;
    debug_assert_eq!(
        index.reserved_bytes(),
        index_bytes(nodes.into(), most),
        "the index holds what its plan counts"
    );
    let (resident, spills, spilled_bytes) =
        fill::fill(items, &layout, cx.held, cx.scratch, tuning)?;
    Ok(Filled {
        layout,
        resident,
        spills,
        index,
        pass,
        isolates,
        spilled_bytes,
        resources: cx.resources,
    })
}

/// Pass 4: the buckets finished in node order, their lists written to the data
/// section, then the index, when some pair repeats the `.events` section, and the
/// columns of `columns` under the scopes of `names`. The statistics (bound to the index
/// and the data) are counted on the way and from the index; the caller writes them.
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
    let (memory, scratch) = (cx.held.at(Term::Items), cx.scratch);
    let of_lists = cx.held.at(Term::Lists);
    let tuning = &tuned::<T>(cx.tuning);
    // The memory of the statistics is held from the start, so that a budget without room
    // fails before any work.
    let more = everygraph_core::stage::fault(20)
        .then(|| of_lists.reserve("more", MemoryKind::Anonymous, 64 << 10));
    let _more = more.transpose()?;
    let mut stats_held = of_lists.reserve(
        "adjacency statistics",
        MemoryKind::Anonymous,
        widen(STATS_HEAP_BYTES),
    )?;
    let mut output = Output {
        data: writer.begin_section(names.data, Kind::ADJACENCY_DATA, None)?,
        index,
        multiplicities: Multiplicities::new(of_lists),
        columns: Stored::new(columns, scratch, of_lists)?,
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
    // Scratch held in memory has taken its part, which the checkpoint of the cut counted.
    debug_assert!(
        scratch.in_memory().is_some() || cx.memory.available() >= layout.sizing.largest_step,
        "{} available, {} expected",
        cx.memory.available(),
        layout.sizing.largest_step
    );
    cx.held.enter(Pass::Loading);
    for (round, spill) in (layout.sizing.resident_rounds..layout.round_count()).zip(&spills) {
        super::go_on(cx.progress)?;
        let held = (memory, of_lists);
        let mut items = fill::load_round::<T, _>(spill, &layout, round, held, tuning)?;
        let held_from = layout.offsets[layout.rounds[round]];
        let (buckets, _lists) = finish_round(&mut items, held_from, &layout, round, how, memory)?;
        for bucket in buckets {
            output.take(bucket, scratch)?;
        }
        cx.progress.advance(BuildPhase::Building, 1);
    }
    drop(spills);
    cx.held.enter(Pass::Indexing);

    let Output {
        mut data,
        index,
        multiplicities: stored,
        columns: values,
        counts: pairs,
        lists,
    } = output;
    let stored = stored.finish(scratch)?;
    // The short lists of the last line come last.
    let mut last = Vec::new();
    let index = index.finish(stored.is_some(), &mut last)?;
    data.write(&last)?;
    data.finish()?;
    writer.add_section(names.index, Kind::ADJACENCY_INDEX, index.as_bytes(), None)?;
    let degrees = DegreeProfile::of(&index);
    let size = InLists {
        data_bytes: index.data_bytes(),
        max_degree: degrees.max_degree(),
    };
    drop(index);
    let hash = |name| writer.get(name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(&hash(names.index), &hash(names.data));
    // What the record keeps until it is written: its profile, then its bytes.
    let section = AdjacencyStats::section_bytes(degrees.nodes());
    stats_held.try_resize(widen(degrees.heap_bytes() + section))?;
    let stats = PendingStats {
        name: names.stats,
        degrees,
        lists,
        binding,
        size,
        _held: stats_held,
    };
    let mut events_bytes = 0;
    cx.held.enter(Pass::Encoding);
    if let Some((ones, file)) = &stored {
        let section_bytes = events_section_bytes(pairs.entries, pairs.events)
            .ok_or(BuildError::TooLarge("the .events section"))?;
        // The sequence, then its bytes beside it.
        let mut held = cx.held.at(Term::Encoded).reserve(
            "events section",
            MemoryKind::Anonymous,
            section_bytes.saturating_mul(2),
        )?;
        let error = Mutex::new(None);
        let sequence = multiplicities(*ones, file, of_lists, &error)?;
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
    values.write(columns, names.adjacency, shape, scratch, writer, of_lists)?;
    Ok(Written {
        pairs,
        events_bytes,
        stats,
    })
}
