// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The in-adjacency of a directed graph (ADR 0006): the transpose of the out-adjacency,
//! stored as `adjacency.in.*` beside it and derived from it alone.
//!
//! It is built by the passes of the out-adjacency (module `lists`) with other items:
//! for each entry `(u, v)` of the out-adjacency, the item `(v, u)`, once per stored
//! event. Blocks of out-lists are decoded in parallel; the counting sort into buckets of
//! target nodes is stable and each list is sorted when its bucket is finished, so the
//! bytes do not depend on the thread count or the budget, and the buckets that do not
//! fit the budget spill as the out-adjacency's do. A pair's events become as many items,
//! so the in-adjacency has a `.events` section exactly when the out-adjacency has one,
//! with the same `events` and, entry by entry, the multiplicity of the reversed pair
//! (`docs/spec/eg-adjacency.md` § 3.1, § 5).
//!
//! The columns stored beside the out-adjacency are stored beside the in-adjacency too,
//! each in its order (`docs/spec/eg-columns.md` § 6): each item carries the values the
//! out-adjacency stores for the event it reverses ([`Copied`]), which are copied, not
//! computed again.
//!
//! [`add_in_adjacency`] adds it to a graph file built without it; [`lists`](super::lists)
//! makes it for every directed graph unless told not to.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::{Condvar, Mutex, PoisonError};

use everygraph_core::index as to_usize;
use everygraph_core::{
    ByteSink, ByteSource, Memory, MemoryKind, NodeId, Reservation, Rounding, par,
};
use everygraph_format::adjacency::{
    Adjacency, AdjacencyEvents, AdjacencyIndex, BATCH_ENTRIES, BATCH_NODES, Batch, FormatError,
    InLists, InListsCounter, List, SLACK, events_section_bytes, index_bytes_bound,
    list_bytes_bound, window_bytes_bound,
};
use everygraph_format::columns::ColumnLayout;
use everygraph_format::container::{Container, ContainerError, Entry, Writer};
use everygraph_format::identity;

use super::columns::{Copied, Item, Layouts, Out, digest_bytes, outputs_stored};
use super::layout::{
    Costs, CutMemory, FILLING_ARRAYS, Holders, Lengths, Sizing, Uncut, index_bytes, index_room,
    longest,
};
use super::lists::{
    Context, Names, batch_bytes, count, fill_cut, laid_out, list_buffers, tuned, write_lists,
};
use super::needs::{BuildNeed, BuildNeeds, BuildStage, DIRECTORY, spilled};
use super::rows::{BlockCounts, Ends, ItemCounts, Items};
use super::{
    BuildError, BuildPhase, Duplicates, GraphOptions, IN_DATA, IN_EVENTS, IN_INDEX, IN_STATS,
    ITEMS, ONE, OUT_DATA, OUT_EVENTS, OUT_INDEX, Progress, Resources, SelfLoops, TUNING, Tuning,
    buffer, open_index, read_section, widen,
};
use crate::ids::{Buf, Scratch};

/// The section names of the in-adjacency.
pub(super) const IN: Names = Names {
    adjacency: "adjacency.in",
    data: IN_DATA,
    index: IN_INDEX,
    events: IN_EVENTS,
    stats: IN_STATS,
};

/// What the transposition wrote.
#[derive(Clone, Copy, Debug)]
pub(super) struct Transposed {
    /// Whether every bucket was held in memory.
    pub(super) in_memory: bool,
    /// Buckets of target nodes.
    pub(super) buckets: usize,
    /// The threads the build goes on with.
    pub(super) threads: NonZeroUsize,
}

/// The longest lists of the out-adjacency kept to plan the pass that reads them once more,
/// one on each thread: as many as the threads of a plan, which may be more than those the
/// build has left.
const LONGEST: usize = 1 << 10;

/// Rows of a column read at a time.
const PIECE_ROWS: usize = 512;

/// Lists decoded at a time, at most: a batch holds where each one ends.
const DECODE_LISTS: u32 = 1 << 10;

/// The part of the out-lists from `nodes.start` on that is read at a time, up to
/// `nodes.end`: at most [`BATCH_ENTRIES`] entries or one longer list, of at most
/// [`BATCH_NODES`] nodes.
fn part(index: &AdjacencyIndex, nodes: Range<u32>) -> Range<u32> {
    nodes.start..index.batch_end(nodes, BATCH_ENTRIES)
}

/// Bytes the transposition holds for one block of out-lists in flight. It reads them one
/// [`part`] at a time: `entries` entries and `lists` lists at most, which take `read` bytes
/// when the data section is not in memory, and each of `columns` columns through a piece.
fn block_bytes(entries: u64, lists: u64, read: u64, columns: u64, rounding: Rounding) -> u64 {
    let decoded = Batch::held_for(
        entries + widen(SLACK),
        to_usize(lists.min(DECODE_LISTS.into())),
        rounding,
    );
    let pieces = columns * widen(PIECE_ROWS * 8);
    decoded + rounding.block(read) + pieces
}

/// The entries, the lists and the bytes of the largest [`part`] of the lists of `nodes` nodes, at
/// the most, when the longest of them has `longest` of their `items` entries.
fn largest_bound(nodes: u32, items: u64, longest: u64) -> (u64, u64, u64) {
    let entries = items.min(BATCH_ENTRIES.max(longest.min(nodes.into())));
    let lists = nodes.min(BATCH_NODES);
    (entries, lists.into(), window_bytes_bound(entries))
}

/// A column of the out-adjacency, as the transposition reads it: 8-byte values without
/// nulls (`docs/spec/eg-columns.md` § 3), batch after batch.
struct OutColumn {
    per_event: bool,
    /// Where the column section starts in the container.
    section: u64,
    rows: u64,
    batch_rows: u64,
    /// Where each batch's values start in the section.
    batches: Vec<u64>,
}

impl OutColumn {
    /// Column `column` of the out-adjacency in `writer`, which must have `rows` rows.
    fn open<K: ByteSink>(
        writer: &Writer<K>,
        column: &Out,
        (entries, events): (u64, u64),
        held: &mut Reservation,
    ) -> Result<Self, BuildError> {
        let per_event = column.per_event();
        let names = column.sections();
        let bytes = read_section(
            writer.sink(),
            writer.get(&names.layout),
            &names.layout,
            held,
        )?;
        let layout = ColumnLayout::parse(&bytes)?;
        let rows = if per_event { events } else { entries };
        let nulls = layout.batches().iter().any(|b| b.null_count > 0);
        if layout.rows() != rows || layout.ty().width() != 8 || nulls {
            return Err(FormatError::Invalid(
                "a column of the out-adjacency that does not fit its scope",
            )
            .into());
        }
        let section = writer
            .get(&names.column)
            .ok_or_else(|| ContainerError::NoSuchSection(names.column.clone()))?
            .offset;
        Ok(Self {
            per_event,
            section,
            rows,
            batch_rows: layout.batch_rows(),
            batches: layout.batches().iter().map(|b| b.values.start).collect(),
        })
    }

    /// The values of the column, read in row order.
    fn values(&self) -> Values<'_> {
        Values {
            column: self,
            piece: Vec::with_capacity(PIECE_ROWS),
            from: 0,
        }
    }
}

/// The values of a column, read a piece at a time: what a block in flight holds of the
/// column does not depend on the block's rows.
struct Values<'c> {
    column: &'c OutColumn,
    /// The values of the rows from [`from`](Self::from).
    piece: Vec<u64>,
    from: u64,
}

impl Values<'_> {
    /// The value of row `row`; rows are asked for in increasing order.
    #[inline]
    fn get<R: ByteSource>(&mut self, source: &R, row: u64) -> Result<u64, BuildError> {
        // A row before `from` wraps to a large offset, which no piece holds.
        match self.piece.get(to_usize(row.wrapping_sub(self.from))) {
            Some(&value) => Ok(value),
            None => self.read(source, row),
        }
    }

    /// Reads the piece that starts at row `row`, and returns that row's value.
    fn read<R: ByteSource>(&mut self, source: &R, row: u64) -> Result<u64, BuildError> {
        let column = self.column;
        // `open` checked that the column has a row for every event or entry.
        assert!(row < column.rows, "row {row} of {}", column.rows);
        let (batch, within) = (row / column.batch_rows, row % column.batch_rows);
        let rows = (column.rows - row)
            .min(column.batch_rows - within)
            .min(widen(PIECE_ROWS));
        let start = column.batches[to_usize(batch)] + within * 8;
        let mut bytes = [0; 8 * PIECE_ROWS];
        let bytes = &mut bytes[..to_usize(rows * 8)];
        source
            .read_at(column.section + start, bytes)
            .map_err(|e| BuildError::Container(ContainerError::Read(e)))?;
        self.piece.clear();
        let (values, _) = bytes.as_chunks::<8>();
        self.piece
            .extend(values.iter().map(|&value| u64::from_le_bytes(value)));
        self.from = row;
        Ok(self.piece[0])
    }
}

/// What the blocks of out-lists in flight reserve.
const IN_FLIGHT: &str = "out-lists in flight";

/// Room for one block of out-lists in flight ([`Reversed::room`]).
struct Room<'r>(&'r Mutex<usize>, &'r Condvar);

impl Drop for Room<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.1.notify_one();
    }
}

/// The items of the in-adjacency, read from the out-adjacency.
struct Reversed<'a, R> {
    index: &'a AdjacencyIndex,
    events: Option<&'a AdjacencyEvents<'a>>,
    /// The container's bytes, and where the data section starts in them.
    source: &'a R,
    data_at: u64,
    /// The data section, when the source holds it in memory.
    mapped: Option<&'a [u8]>,
    /// The out-adjacency's columns, carried by [`Copied`] items.
    columns: Vec<OutColumn>,
    /// The first node of each block read, then the node count.
    starts: Vec<u32>,
    /// The buffers of the blocks in flight.
    buffers: Reservation,
    /// What one block in flight holds ([`block_bytes`]).
    most: u64,
    /// Blocks that may still be read at once: as many as the reservation holds.
    idle: Mutex<usize>,
    returned: Condvar,
}

/// The entries, the lists and the bytes of the largest [`part`] of `nodes`, each taken on its
/// own.
fn largest(index: &AdjacencyIndex, mut nodes: Range<u32>) -> (u64, u64, u64) {
    let entry = |v: u32| index.entry_offset(NodeId::new(v)).get();
    let mut most = (0, 0, 0);
    while !nodes.is_empty() {
        let part = part(index, nodes.clone());
        nodes.start = part.end;
        let bytes = index.data_ranges(part.clone()).map(|r| r.end - r.start);
        most = (
            most.0.max(entry(part.end) - entry(part.start)),
            most.1.max(u64::from(part.end - part.start)),
            most.2.max(bytes[0] + bytes[1]),
        );
    }
    most
}

/// The blocks of out-lists read at once on `threads` threads, of `blocks` blocks, when
/// `room` bytes are free for those that take `most` bytes each: as many as the threads, if
/// the room holds them, else fewer, and one at least.
fn sets(threads: usize, blocks: usize, room: u64, most: u64) -> usize {
    let fit = usize::try_from(room / most.max(1)).unwrap_or(usize::MAX);
    threads.min(blocks).min(fit).max(1)
}

impl<'a, R: ByteSource + Sync> Reversed<'a, R> {
    /// The out-lists of `index` (its `.events` section `events`, its data section `data`
    /// in `source`), read in blocks of at least `block_entries` entries, as many at once
    /// as `threads` threads read when `left` bytes are kept free beside them
    /// ([`sets`]). Each block holds pieces of `columns` columns, which are opened later.
    fn new(
        index: &'a AdjacencyIndex,
        events: Option<&'a AdjacencyEvents<'a>>,
        source: &'a R,
        data: &Entry,
        memory: &Memory,
        (threads, columns, left): (usize, u64, u64),
        block_entries: u64,
    ) -> Result<Self, BuildError> {
        let starts = block_starts(index, block_entries);
        let mapped = source.slice(data.offset..data.offset + data.len);
        let (entries, lists, bytes) = largest(index, 0..index.nodes());
        let read = if mapped.is_some() { 0 } else { bytes };
        let most = block_bytes(entries, lists, read, columns, memory.pages().rounding());
        let room = memory.available().saturating_sub(left);
        let sets = sets(threads, starts.len() - 1, room, most);
        let buffers = memory.reserve(
            IN_FLIGHT,
            MemoryKind::Anonymous,
            most.saturating_mul(widen(sets)),
        )?;
        Ok(Self {
            index,
            events,
            source,
            data_at: data.offset,
            mapped,
            columns: Vec::new(),
            starts,
            buffers,
            most,
            idle: Mutex::new(sets),
            returned: Condvar::new(),
        })
    }

    /// Keeps room for at most `sets` blocks in flight, and gives back the rest. Called
    /// between passes, when no block is in flight.
    fn keep(&mut self, sets: usize) {
        let idle = self.idle.get_mut().unwrap_or_else(PoisonError::into_inner);
        let fewer = idle.saturating_sub(sets);
        *idle -= fewer;
        self.buffers.shrink(self.most * widen(fewer));
    }

    /// Waits for room for one more block in flight; the room is given back when the
    /// guard is dropped.
    fn room(&self) -> Room<'_> {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        while *idle == 0 {
            idle = self
                .returned
                .wait(idle)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *idle -= 1;
        Room(&self.idle, &self.returned)
    }

    /// The offset of the first event of out-entry `entry` (`entries` gives `events`).
    fn event_of(&self, entry: u64) -> Result<u64, FormatError> {
        match self.events {
            Some(events) if entry == events.entries() => Ok(events.events()),
            Some(events) => events.event_range(entry).map(|r| r.start),
            None => Ok(entry),
        }
    }

    /// The bytes of the lists of `nodes`, as [`Adjacency::window`] takes them: of the data
    /// section in memory, or read into `buf`, one range after the other.
    fn bytes<'b>(
        &'b self,
        nodes: &Range<u32>,
        buf: &'b mut Buf<u8>,
    ) -> Result<[&'b [u8]; 2], BuildError> {
        let ranges = self.index.data_ranges(nodes.clone());
        if let Some(all) = self.mapped {
            return Ok(ranges.map(|r| &all[to_usize(r.start)..to_usize(r.end)]));
        }
        let [first, second] = ranges.each_ref().map(|r| to_usize(r.end - r.start));
        debug_assert!(first + second <= buf.capacity(), "a read grows the buffer");
        buf.resize(first + second, 0);
        let (a, b) = buf.split_at_mut(first);
        for (range, out) in ranges.iter().zip([&mut *a, &mut *b]) {
            self.source
                .read_at(self.data_at + range.start, out)
                .map_err(|e| BuildError::Container(ContainerError::Read(e)))?;
        }
        Ok([a, b])
    }

    /// Calls `f(source, target, out event, out entry)` for each event of the out-lists
    /// of block `block`, reversed: in out-adjacency order. The lists are read one [`part`]
    /// at a time and decoded at most [`DECODE_LISTS`] at a time, into buffers made once, of
    /// the sizes [`block_bytes`] counts.
    fn each(
        &self,
        block: usize,
        mut f: impl FnMut(u32, u32, u64, u64) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let mut nodes = self.starts[block]..self.starts[block + 1];
        let memory = self.buffers.memory();
        let (entries, lists, bytes) = largest(self.index, nodes.clone());
        let mut batch = Batch::new_in(memory.pages());
        batch.reserve(
            Batch::entries_for(to_usize(entries)),
            to_usize(lists.min(DECODE_LISTS.into())),
        );
        let reserved = batch.capacity();
        let most_read = if self.mapped.is_some() { 0 } else { bytes };
        let mut read = buffer(memory, to_usize(most_read), IN_FLIGHT)?;
        let mut entry = self.index.entry_offset(NodeId::new(nodes.start)).get();
        let mut event = self.event_of(entry)?;
        let mut multiplicities = match self.events {
            Some(events) => Some(events.multiplicities_from(entry)?),
            None => None,
        };
        let n = self.index.nodes();
        while !nodes.is_empty() {
            let part = part(self.index, nodes.clone());
            nodes.start = part.end;
            let lists = self.bytes(&part, &mut read)?;
            let window = Adjacency::window(self.index, part.clone(), lists)?;
            let mut next = part.start;
            while next < part.end {
                let some = next..part.end.min(next.saturating_add(DECODE_LISTS));
                next = window
                    .decode_nodes(some, usize::MAX, &mut batch)
                    .map_err(|_| FormatError::Invalid("out-adjacency lists that do not decode"))?;
                debug_assert_eq!(batch.capacity(), reserved, "a decode grew the batch");
                for List {
                    node: v,
                    targets: list,
                    ..
                } in batch.iter()
                {
                    let increasing = list.windows(2).all(|w| w[0] < w[1]);
                    if !increasing || list.last().is_some_and(|&t| t >= n) {
                        return Err(FormatError::Invalid(
                            "an out-list that is not strictly increasing or names a node beyond the graph",
                        )
                        .into());
                    }
                    for &t in list {
                        let m = multiplicities.as_mut().map_or(Some(1), Iterator::next);
                        let m = m.ok_or(FormatError::Invalid(".events ends before the entries"))?;
                        for _ in 0..m {
                            f(t, v.get(), event, entry)?;
                            event += 1;
                        }
                        entry += 1;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The first node of each block of out-lists that the transposition reads, then the node
/// count: runs of [`part`]s of at least `block_entries` entries, the last one shorter.
pub(crate) fn block_starts(index: &AdjacencyIndex, block_entries: u64) -> Vec<u32> {
    let entry = |v: u32| index.entry_offset(NodeId::new(v)).get();
    let nodes = index.nodes();
    let (mut starts, mut end, mut from) = (vec![0], 0, 0);
    while end < nodes {
        end = part(index, end..nodes).end;
        if end == nodes || entry(end) - from >= block_entries {
            starts.push(end);
            from = entry(end);
        }
    }
    starts
}

impl<R: ByteSource + Sync> Items<u32> for Reversed<'_, R> {
    fn blocks(&self) -> usize {
        self.starts.len() - 1
    }

    fn items(&self, block: usize, mut f: impl FnMut(u32, u32)) -> Result<BlockCounts, BuildError> {
        let _room = self.room();
        self.each(block, |t, v, _, _| {
            f(t, v);
            Ok(())
        })?;
        Ok(BlockCounts::default())
    }

    fn held(&self) -> u64 {
        self.buffers.bytes()
    }
}

impl<R: ByteSource + Sync, const N: usize> Items<Copied<N>> for Reversed<'_, R> {
    fn blocks(&self) -> usize {
        self.starts.len() - 1
    }

    fn held(&self) -> u64 {
        self.buffers.bytes()
    }

    fn items(
        &self,
        block: usize,
        mut f: impl FnMut(u32, Copied<N>),
    ) -> Result<BlockCounts, BuildError> {
        let _room = self.room();
        let mut values: Vec<Values<'_>> = self.columns.iter().map(OutColumn::values).collect();
        self.each(block, |t, v, event, entry| {
            let mut item = [0; N];
            for (value, column) in item.iter_mut().zip(&mut values) {
                let row = if column.column.per_event {
                    event
                } else {
                    entry
                };
                *value = column.get(self.source, row)?;
            }
            f(
                t,
                Copied {
                    target: v,
                    at: event,
                    values: item,
                },
            );
            Ok(())
        })?;
        Ok(BlockCounts::default())
    }
}

/// The index of the out-adjacency that `writer` holds, and its data section.
fn out_adjacency<K: ByteSink>(
    writer: &Writer<K>,
    memory: &Memory,
) -> Result<(AdjacencyIndex, Entry), BuildError> {
    let index = open_index(writer.sink(), writer.get(OUT_INDEX), OUT_INDEX, memory)?;
    let data = writer
        .get(OUT_DATA)
        .ok_or_else(|| ContainerError::NoSuchSection(OUT_DATA.into()))?
        .clone();
    if data.len != index.data_bytes() {
        return Err(FormatError::Length {
            expected: index.data_bytes(),
            actual: data.len,
        }
        .into());
    }
    Ok((index, data))
}

/// What [`count_in_lists`] holds beside the `held` bytes of the build, for `nodes` nodes and
/// `items` entries at the most, whose longest list has `longest`: every holder is exact but the
/// block, which is the largest that such lists can have.
pub(super) fn counting_in_lists(
    held: u64,
    (nodes, items): (u32, u64),
    longest: u64,
    rounding: Rounding,
) -> BuildStage {
    let (entries, lists, read) = largest_bound(nodes, items, longest);
    let block = block_bytes(entries, lists, read, 0, rounding);
    BuildStage {
        name: "counting",
        needs: vec![
            BuildNeed::exact(HELD, held),
            BuildNeed::exact(OUT, index_bytes_bound(nodes.into(), items)),
            BuildNeed::exact(IN_FLIGHT, block),
            BuildNeed::exact(COUNTS, InListsCounter::bytes_for(nodes)),
        ],
        // Those of its counter.
        arrays: 2,
    }
}

/// The size of the in-lists of the out-adjacency that `writer` holds, for a directed
/// graph built without them: its lists read in node order, on one thread
/// ([`InListsCounter`]).
pub(super) fn count_in_lists<K: ByteSink + Sync, Sc: Scratch>(
    writer: &Writer<K>,
    cx: &Context<'_, Sc>,
) -> Result<InLists, BuildError> {
    let memory = cx.memory;
    let (index, data) = out_adjacency(writer, memory)?;
    let mut counter = InListsCounter::new(memory, index.nodes())?;
    let lists = Reversed::new(
        &index,
        None,
        writer.sink(),
        &data,
        memory,
        (1, 0, 0),
        cx.tuning.transpose_block,
    )?;
    for block in 0..Items::<u32>::blocks(&lists) {
        lists.items(block, |target, source| counter.add(source, target))?;
    }
    Ok(counter.finish())
}

/// Writes the in-adjacency of the directed graph whose out-adjacency `writer` holds
/// into `writer`, with the columns `columns` the out-adjacency stores, without
/// committing. Returns what the transposition wrote, and the size of the in-lists.
pub(super) fn transpose_into<K: ByteSink + Send + Sync, Sc: Scratch>(
    writer: &mut Writer<K>,
    columns: &[Out],
    cx: &Context<'_, Sc>,
) -> Result<(Transposed, InLists), BuildError> {
    let memory = cx.memory;
    let mut held = Reservation::empty(memory, "out-adjacency", MemoryKind::Anonymous);
    let (index, data) = par::with_threads(cx.resources.threads, || out_adjacency(writer, memory))??;
    let events = if index.has_events() {
        Some(read_section(
            writer.sink(),
            writer.get(OUT_EVENTS),
            OUT_EVENTS,
            &mut held,
        )?)
    } else {
        None
    };
    let cx = Context {
        graph: GraphOptions {
            directed: true,
            self_loops: SelfLoops::Keep,
            duplicates: if index.has_events() {
                Duplicates::Events
            } else {
                Duplicates::Collapse
            },
        },
        ..*cx
    };
    // The in-lists of the in-adjacency are the out-lists.
    let out_size = InLists {
        data_bytes: index.data_bytes(),
        max_degree: index.degrees(0..index.nodes()).max().unwrap_or(0),
    };
    let index_held = index.heap_bytes();
    let out = Source {
        index,
        events,
        data,
        reading: index_held + held.bytes(),
        held,
    };
    // An item carries as many values as there are columns (at most four, § 6).
    let (transposed, written) = match columns.len() {
        0 => write_in::<u32, _, _>(out, writer, columns, &cx)?,
        1 => write_in::<Copied<1>, _, _>(out, writer, columns, &cx)?,
        2 => write_in::<Copied<2>, _, _>(out, writer, columns, &cx)?,
        3 => write_in::<Copied<3>, _, _>(out, writer, columns, &cx)?,
        4 => write_in::<Copied<4>, _, _>(out, writer, columns, &cx)?,
        _ => return Err(FormatError::Invalid("more columns than an item carries").into()),
    };
    let in_size = written.stats.size;
    written.stats.write(writer, out_size)?;
    Ok((transposed, in_size))
}

/// What the transposition reads of the out-adjacency until its items are in their
/// buckets.
struct Source {
    index: AdjacencyIndex,
    /// The `.events` section.
    events: Option<Buf<u8>>,
    data: Entry,
    /// What the index and the `.events` section hold.
    reading: u64,
    /// Holds the `.events` section, and the columns once they are open.
    held: Reservation,
}

/// The bytes of the layout section of each of `columns`, stored beside the
/// out-adjacency in `writer`.
fn layouts<K: ByteSink>(writer: &Writer<K>, columns: &[Out]) -> impl Iterator<Item = u64> {
    (columns.iter()).map(|column| writer.get(&column.sections().layout).map_or(0, |e| e.len))
}

/// Passes 2 to 4 of the in-adjacency, with items `T`, from the out-adjacency `out` that
/// `writer` holds. The items are counted with the blocks of
/// out-lists the budget holds in flight; then, at the cut, the build's second checkpoint
/// ([`Progress::transposition`]) decides it and its threads, the blocks in flight become as
/// many as the cut leaves room for, the counts are given back, and the columns are opened.
/// What is held of the out-adjacency is given back once the items are in their buckets.
fn write_in<T, K, Sc>(
    mut out: Source,
    writer: &mut Writer<K>,
    columns: &[Out],
    cx: &Context<'_, Sc>,
) -> Result<(Transposed, super::lists::Written), BuildError>
where
    T: Item,
    K: ByteSink + Send + Sync,
    Sc: Scratch,
    for<'x> Reversed<'x, K>: Items<T> + Items<u32>,
{
    let (memory, read_on) = (cx.memory, cx.resources);
    let (nodes, entries) = (out.index.nodes(), out.index.entries());
    let events = cx.graph.duplicates == Duplicates::Events;
    let sizes = InSizes::of::<T>(events, columns.len(), cx.tuning);
    let (filled, stored) = {
        let index = &out.index;
        let multiplicities = match &out.events {
            Some(bytes) => {
                let events = AdjacencyEvents::parse(bytes, index)?;
                events.check()?;
                Some(events)
            }
            None => None,
        };
        let multiplicities = multiplicities.as_ref();
        let left = ItemCounts::bytes_for(u64::from(nodes), Ends::None);
        let width = widen(columns.len());
        let mut lists = Reversed::new(
            index,
            multiplicities,
            writer.sink(),
            &out.data,
            memory,
            (read_on.threads.get(), width, left),
            cx.tuning.transpose_block,
        )?;
        let (counts, pass) = par::with_threads(read_on.threads, || {
            count::<u32, _>(&lists, nodes, Ends::None, cx.tuning, memory)
        })??;
        let lists_kept = LONGEST.max(read_on.threads.get());
        let longest = longest(index.degrees(0..nodes).map(u64::from), lists_kept);
        let layouts: Vec<u64> = layouts(writer, columns).collect();
        let digest = layouts
            .iter()
            .map(|&layout| digest_bytes(layout))
            .max()
            .unwrap_or(0);
        let own = out.reading + Items::<u32>::held(&lists) + counts.bytes();
        let cut = Transposition {
            lengths: counts.lengths(),
            counts: counts.bytes(),
            nodes,
            blocks: Items::<u32>::blocks(&lists),
            block: lists.most,
            reading: out.reading,
            columns: (columns.len(), 3 * layouts.iter().sum::<u64>()),
            events,
            sizes,
            rounding: memory.pages().rounding(),
            identity: (
                entries,
                index.data_bytes(),
                multiplicities.map(AdjacencyEvents::events),
            ),
            longest,
            digest,
            copy: cx.copy,
            held: read_on.ledger.saturating_sub(memory.available() + own),
            available: memory.available(),
            resources: read_on,
            scratch_in_memory: cx.scratch.in_memory().is_some(),
        };
        // A cut fails on counts alone, before the checkpoint, never on a budget.
        let (mut sets, mut sizing) = cut.filling(read_on.threads.get(), read_on.ledger)?;
        let resources = cx.progress.transposition(&cut)?;
        if resources != read_on {
            (sets, sizing) = cut.filling(resources.threads.get(), resources.ledger)?;
        }
        let planned = out.held.bytes() + cut.columns.1;
        // The columns are opened beside what the items' pass holds (the filling stage),
        // not beside the counting pass's blocks and the counts.
        lists.keep(sets);
        let layout = laid_out(counts, sizing, memory)?;
        let stored = multiplicities.map_or(entries, AdjacencyEvents::events);
        lists.columns = columns
            .iter()
            .map(|c| OutColumn::open(writer, c, (entries, stored), &mut out.held))
            .collect::<Result<Vec<_>, _>>()?;
        debug_assert_eq!(
            out.held.bytes(),
            planned,
            "the columns hold what the transposition's checkpoint planned"
        );
        let cx = &Context { resources, ..*cx };
        let filled = par::with_threads(resources.threads, || {
            fill_cut::<T, _, _>(&lists, layout, (pass, 0), cx)
        })??;
        (filled, stored)
    };
    drop(out);
    let threads = filled.resources.threads;
    let transposed = Transposed {
        in_memory: filled.layout().resident() == filled.layout().buckets(),
        buckets: filled.layout().buckets(),
        threads,
    };
    let written = par::with_threads(threads, || write_lists(filled, writer, IN, columns, cx))??;
    if (written.pairs.entries, written.pairs.events) != (entries, stored) {
        return Err(FormatError::Invalid(
            "the in-adjacency does not hold the out-adjacency's pairs",
        )
        .into());
    }
    Ok((transposed, written))
}

/// The sizes of the in pass, for its kind of item.
#[derive(Clone, Copy, Debug)]
pub(super) struct InSizes {
    pub(super) costs: Costs,
    /// One thread's batch of spilled items.
    batch: u64,
    tuning: Tuning,
}

impl InSizes {
    fn of<T: Item>(events: bool, columns: usize, tuning: &Tuning) -> Self {
        let tuning = tuned::<T>(tuning);
        Self {
            costs: Costs::of::<T>(events, columns),
            batch: batch_bytes::<T>(1, &tuning),
            tuning,
        }
    }

    /// With `columns` stored columns, as many values as an item carries ([`Copied`]).
    pub(super) fn with(columns: usize, events: bool, tuning: &Tuning) -> Self {
        match columns {
            0 => Self::of::<u32>(events, columns, tuning),
            1 => Self::of::<Copied<1>>(events, columns, tuning),
            2 => Self::of::<Copied<2>>(events, columns, tuning),
            3 => Self::of::<Copied<3>>(events, columns, tuning),
            _ => Self::of::<Copied<4>>(events, columns, tuning),
        }
    }
}

/// An out pass before its lists are written, from which the transposition that follows is
/// planned ([`Transposition::ahead`]).
pub(super) struct OutPass<'a> {
    pub(super) nodes: u32,
    /// Whether every event is kept: then its items are those of the in pass.
    pub(super) events: bool,
    /// Whether its items are the most there are, and what is planned of them is the most they
    /// need. Else they are the least pairs that its items make, and what is planned is the least
    /// that any such pairs need.
    pub(super) most: bool,
    /// Its items, and its longest lists, longest first, at most one per thread of the
    /// build.
    pub(super) items: u64,
    pub(super) longest: Vec<u64>,
    /// The items that end at each node.
    pub(super) in_lengths: Lengths<'a>,
    pub(super) columns: Layouts,
    pub(super) tuning: Tuning,
    pub(super) rounding: Rounding,
    /// What the ledger holds of the build when the transposition starts.
    pub(super) held: u64,
    /// What the copy of the dictionary holds.
    pub(super) copy: u64,
    pub(super) scratch_in_memory: bool,
}

/// What the transposition that writes the in-adjacency counted at its cut, the build's
/// second checkpoint (`docs/ux-contract.md` P-22): the items of each node of the
/// in-adjacency, read from the out-adjacency, and what the build held then. From these
/// its holders are known exactly, as its own rules give them for any budget
/// ([`needs`](Self::needs)).
pub struct Transposition<'a> {
    /// Of the in-lists.
    lengths: Lengths<'a>,
    /// What their counts hold.
    counts: u64,
    nodes: u32,
    /// Blocks of out-lists, and what one in flight holds.
    blocks: usize,
    block: u64,
    /// What the index and the `.events` section of the out-adjacency hold.
    reading: u64,
    /// The columns stored beside the lists, and what they hold once opened.
    columns: (usize, u64),
    events: bool,
    sizes: InSizes,
    rounding: Rounding,
    /// The out-adjacency's entries, data bytes and stored events, for the pass of the
    /// graph identity over it (`identity::pass_bytes`), and its longest lists, longest
    /// first, one per thread of any plan ([`LONGEST`]).
    identity: (u64, u64, Option<u64>),
    longest: Vec<u64>,
    /// The most a column digest holds (`columns::digest_bytes`).
    digest: u64,
    /// What the copy of the dictionary holds (`copy_bytes`).
    copy: u64,
    /// What the build's ledger held beside the transposition (the digests, the
    /// dictionary's resident part, the out-adjacency's statistics), and what was free.
    held: u64,
    available: u64,
    resources: Resources,
    /// Whether the scratch is held in memory, its files a holder too.
    scratch_in_memory: bool,
}

impl std::fmt::Debug for Transposition<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transposition")
            .field("nodes", &self.nodes)
            .field("blocks", &self.blocks)
            .field("held", &self.held)
            .field("available", &self.available)
            .finish_non_exhaustive()
    }
}

/// The holders of a transposition's plan.
const OUT: &str = "out-adjacency";
const HELD: &str = "held from the out-adjacency";
const COUNTS: &str = "item counts";
const INDEX: &str = "index";
const SPILLS: &str = "spill buffers";
const LISTS: &str = "list buffers";
const SEALING: &str = "graph identity";

impl<'a> Transposition<'a> {
    /// The transposition that follows `out`, planned before the out-adjacency is written:
    /// where its items are the most there are, its entries, events and bytes at the most that
    /// they leave, so that it holds no more once it is counted; else at the least,
    /// so that nothing is refused that would fit.
    pub(super) fn ahead(out: OutPass<'a>) -> Self {
        let nodes = u64::from(out.nodes);
        let events = out.events;
        // At the least an entry takes a byte, and no list is long.
        let (data, index) = if out.most {
            let index = index_bytes_bound(nodes, out.items);
            (list_bytes_bound(out.items), index)
        } else {
            (out.items, index_bytes_bound(nodes, 0))
        };
        let events_section = if events {
            events_section_bytes(out.items, out.items).unwrap_or(u64::MAX / 4)
        } else {
            0
        };
        // The largest part of the lists read at a time (`part`), at the most, or at the least
        // the mean of the most parts there are.
        let list = out.longest.first().map_or(0, |&list| list.min(nodes));
        let (entries, lists, read) = if out.most {
            largest_bound(out.nodes, out.items, list)
        } else {
            let parts = 2 * out.items / BATCH_ENTRIES + nodes / u64::from(BATCH_NODES) + 1;
            let entries = (out.items / parts).max(list);
            (entries, nodes / parts, entries)
        };
        let columns = out.columns.columns();
        let blocks = out.items / out.tuning.transpose_block + 1;
        Self {
            lengths: out.in_lengths,
            counts: ItemCounts::bytes_for(nodes, Ends::None) + out.rounding.most(1),
            nodes: out.nodes,
            blocks: usize::try_from(blocks).unwrap_or(usize::MAX),
            block: block_bytes(entries, lists, read, widen(columns), out.rounding),
            // The section is read into three times its bytes (`read_section`).
            reading: index + 3 * events_section,
            columns: (columns, 3 * out.columns.all()),
            events,
            sizes: InSizes::with(columns, events, &out.tuning),
            rounding: out.rounding,
            identity: (out.items, data, events.then_some(out.items)),
            longest: out.longest,
            digest: out.columns.digest(),
            copy: out.copy,
            held: out.held,
            available: 0,
            resources: Resources {
                threads: ONE,
                ledger: 0,
            },
            scratch_in_memory: out.scratch_in_memory,
        }
    }

    /// What the build ran on until here.
    #[must_use]
    pub fn resources(&self) -> Resources {
        self.resources
    }

    /// Bytes free in the build's ledger at the cut.
    #[must_use]
    pub fn available(&self) -> u64 {
        self.available
    }

    /// The blocks of out-lists the counting pass reads at once on `threads` threads within
    /// a ledger of `ledger` bytes, beside the item counts ([`Reversed::new`]).
    fn counting(&self, threads: usize, ledger: u64) -> usize {
        let counts = ItemCounts::bytes_for(u64::from(self.nodes), Ends::None);
        let room = ledger.saturating_sub(self.held + self.reading + counts);
        sets(threads, self.blocks, room, self.block)
    }

    /// What the ledger of `ledger` bytes has free for the items once the counts are given
    /// back, with the columns open and `sets` blocks of out-lists in flight.
    fn room(&self, ledger: u64, sets: usize) -> u64 {
        let held = self.held + self.reading + self.columns.1;
        ledger.saturating_sub(held + self.block * widen(sets))
    }

    /// The cut of the items on `threads` threads within a ledger of `ledger` bytes, with
    /// `sets` blocks of out-lists in flight.
    fn sizing(&self, threads: usize, ledger: u64, sets: usize) -> Result<Sizing, BuildError> {
        let (entries, _, events) = self.identity;
        let most = events.unwrap_or(entries);
        let room = self.room(ledger, sets);
        let work = CutMemory {
            reading: room.saturating_sub(index_room(self.nodes, most)),
            // The out-adjacency and its blocks in flight are given back before the lists
            // are finished.
            after: room.saturating_sub(index_bytes(self.nodes.into(), most))
                + self.block * widen(sets)
                + self.reading
                + self.columns.1,
            batches: widen(threads) * self.sizes.batch,
            lists: list_buffers(self.nodes, most, self.events, self.columns.0),
            identity: None,
            copy: 0,
            rounding: self.rounding,
        };
        let uncut = Uncut {
            nodes: self.nodes,
            most,
            blocks: self.blocks,
            events: self.events,
            costs: self.sizes.costs,
        };
        Sizing::of(self.lengths, uncut, work, &self.sizes.tuning, threads)
    }

    /// The blocks of out-lists in flight while the items are sent to their buckets on
    /// `threads` threads within a ledger of `ledger` bytes, and the cut of the items: as
    /// many as the counting pass read, or fewer where the cut fits only with fewer, and
    /// one at least. A larger ledger has as many or more blocks for the counting, and room
    /// for every cut a smaller one fits.
    ///
    /// # Errors
    ///
    /// Those of a cut that fail on the counts alone, whatever the ledger.
    fn filling(&self, threads: usize, ledger: u64) -> Result<(usize, Sizing), BuildError> {
        let mut sets = self.counting(threads, ledger);
        loop {
            let sizing = self.sizing(threads, ledger, sets)?;
            if sizing.fits() || sets == 1 {
                return Ok((sets, sizing));
            }
            sets -= 1;
        }
    }

    /// The blocks in flight and the holders of [`filling`](Self::filling)'s cut, of which
    /// the build made one before its checkpoint: a cut fails only on counts, never on a
    /// budget.
    pub(super) fn holders(&self, threads: usize, ledger: u64) -> (usize, Holders) {
        let (sets, sizing) = self
            .filling(threads, ledger)
            .expect("the build made a cut of these counts");
        (sets, sizing.holders())
    }

    /// What the transposition holds on `threads` threads within a ledger of `ledger`
    /// bytes, stage by stage, beside what the build held: the out-adjacency read, its
    /// items counted, sent to their buckets and their lists finished, then the steps
    /// that seal the graph. Every holder is exact, but what the build held in the
    /// sealing stage: it still counts the out-adjacency's statistics, which are written
    /// by then, so it is a bound there.
    #[must_use]
    pub fn needs(&self, threads: usize, ledger: u64) -> BuildNeeds {
        let (sets, cut) = self.holders(threads, ledger);
        let held = BuildNeed::exact(HELD, self.held);
        let [in_files, in_all] = spilled(self.scratch_in_memory, cut);
        let read = self.reading + self.columns.1;
        let directory = BuildNeed::exact(DIRECTORY, cut.directory);
        let in_flight = |sets: usize| BuildNeed::exact(IN_FLIGHT, self.block * widen(sets));
        let (entries, data_bytes, events) = self.identity;
        let most = events.unwrap_or(entries);
        let index = |bytes| BuildNeed::exact(INDEX, bytes);
        let longest = &self.longest[..threads.min(self.longest.len())];
        let identity = identity::pass_bytes(
            u64::from(self.nodes),
            entries,
            data_bytes,
            events,
            longest,
            self.rounding,
        );
        // The steps after the lists, one at a time.
        let sealing = identity.max(self.digest).max(self.copy);
        let stage = |name, needs, arrays| BuildStage {
            name,
            needs,
            arrays,
        };
        let with = |mut needs: Vec<BuildNeed>, files| {
            needs.extend(files);
            needs
        };
        let items = self.lengths.items();
        BuildNeeds {
            stages: vec![
                stage(
                    "reading",
                    vec![held, BuildNeed::exact(OUT, self.reading)],
                    0,
                ),
                stage(
                    "counting",
                    vec![
                        held,
                        BuildNeed::exact(OUT, self.reading),
                        in_flight(self.counting(threads, ledger)),
                        BuildNeed::exact(COUNTS, self.counts),
                    ],
                    0,
                ),
                stage(
                    "filling",
                    with(
                        vec![
                            held,
                            BuildNeed::exact(OUT, read),
                            in_flight(sets),
                            index(index_room(self.nodes, most)),
                            directory,
                            BuildNeed::exact(SPILLS, cut.spill),
                            BuildNeed::exact(ITEMS, cut.items),
                        ],
                        in_files,
                    ),
                    FILLING_ARRAYS,
                ),
                stage(
                    "writing",
                    with(
                        vec![
                            held,
                            index(index_bytes(self.nodes.into(), most)),
                            directory,
                            BuildNeed::exact(LISTS, cut.lists),
                            cut.to_finish(),
                        ],
                        in_all,
                    ),
                    0,
                ),
                stage("sealing", vec![held, BuildNeed::exact(SEALING, sealing)], 0),
            ],
            working_bytes: items.saturating_mul(self.sizes.costs.item),
        }
    }
}

/// Adds the in-adjacency to the directed graph in `sink`, a graph file that
/// [`lists`](super::lists) wrote without one, and commits. The new sections point to the
/// build's provenance record: they are the bytes the build would have written. It runs on
/// `threads` threads, or the fewer that `progress` leaves it. Returns the sink and whether
/// the sections were added: a file that holds them already is left as it is.
///
/// # Errors
///
/// [`BuildError::Undirected`] for an undirected graph; [`BuildError::Container`] for a
/// file that is not a graph or whose out-adjacency sections fail their hash;
/// [`BuildError::Budget`] when a step cannot fit the budget; the build's errors.
pub fn add_in_adjacency<K, Sc>(
    sink: K,
    memory: &Memory,
    scratch: &Sc,
    threads: NonZeroUsize,
    progress: &dyn Progress,
) -> Result<(K, bool), BuildError>
where
    K: ByteSink + Send + Sync,
    Sc: Scratch,
{
    add_tuned(sink, memory, scratch, threads, progress, &TUNING)
}

pub(crate) fn add_tuned<K, Sc>(
    sink: K,
    memory: &Memory,
    scratch: &Sc,
    threads: NonZeroUsize,
    progress: &dyn Progress,
    tuning: &Tuning,
) -> Result<(K, bool), BuildError>
where
    K: ByteSink + Send + Sync,
    Sc: Scratch,
{
    let (columns, record) = {
        let file = Container::open(&sink)?;
        let parameters = file.graph_record()?.parameters;
        let get = |key: &str| parameters.get(key).map(String::as_str);
        if get("directed") != Some("true") {
            return Err(BuildError::Undirected);
        }
        if file.get(IN_INDEX).is_some() {
            return Ok((sink, false));
        }
        let duplicates = match get("duplicates") {
            Some("sum") => Duplicates::Sum,
            Some("collapse") => Duplicates::Collapse,
            _ => Duplicates::Events,
        };
        for e in file.entries() {
            if e.name.starts_with("adjacency.out.") {
                file.verify(&e.name)?;
            }
        }
        let columns = outputs_stored(get("weight"), get("time"), duplicates, |names| {
            let mut held = Reservation::empty(memory, "out-adjacency", MemoryKind::Anonymous);
            let layout = file.get(&names.layout);
            let layout = read_section(&sink, layout, &names.layout, &mut held)?;
            Ok(ColumnLayout::parse(&layout)?.ty())
        })?;
        let record = file.get(OUT_INDEX).and_then(|e| e.provenance.clone());
        (columns, record)
    };
    let mut writer = Writer::update(sink)?.within(memory);
    let cx = Context {
        graph: GraphOptions::default(),
        memory,
        scratch,
        tuning,
        resources: Resources {
            threads,
            ledger: memory.available(),
        },
        progress,
        copy: 0,
    };
    progress.begin(BuildPhase::Building, None);
    let (transposed, _) = transpose_into(&mut writer, &columns, &cx)?;
    progress.end(BuildPhase::Building, widen(transposed.buckets));
    let added: Vec<String> = writer
        .entries()
        .filter(|e| e.name.starts_with("adjacency.in."))
        .map(|e| e.name.to_string())
        .collect();
    for name in added {
        writer.set_provenance(&name, record.as_deref())?;
    }
    writer.commit()?;
    Ok((writer.into_sink(), true))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use everygraph_core::{Budget, InsufficientBudget, MemorySource, ReadError, WriteError};
    use everygraph_format::adjacency::ListWriter;
    use parquet::data_type::Int64Type;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::parser::parse_message_type;

    use super::*;
    use crate::build::layout::Bounds;
    use crate::build::{BuildOptions, Cut, MappedRows, build};
    use crate::ids::MemoryScratch;
    use crate::parquet::{ParquetOptions, ParquetTable};
    use crate::table::EdgeTable;
    use crate::text::{TextOptions, TextReader};

    /// A graph file that lends no slice, as a file on disk.
    struct OnDisk(MemorySource<Vec<u8>>);

    impl ByteSource for OnDisk {
        fn len(&self) -> u64 {
            self.0.len()
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            self.0.read_at(offset, buf)
        }
    }

    impl ByteSink for OnDisk {
        fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
            self.0.write_at(offset, data)
        }

        fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
            self.0.set_len(len)
        }

        fn sync(&mut self) -> Result<(), WriteError> {
            self.0.sync()
        }
    }

    /// The transposition as the build's first cut plans it, ledger by ledger, held against
    /// what it is once counted.
    struct Certain {
        threads: usize,
        /// The least pairs, and the least of the longest list of them.
        least: Mutex<(u64, u64)>,
        ahead: Mutex<Vec<(u64, bool)>>,
        /// The stages that hold no item, by name, with what is enough whatever the pairs.
        most: Mutex<Vec<(&'static str, u64)>>,
        fits: Mutex<(u64, u64)>,
    }

    impl Progress for Certain {
        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            *self.least.lock().unwrap() = cut.least_pairs();
            // From 64 KiB to 64 MiB, each a 32nd above the one before.
            let ledgers = std::iter::successors(Some(1_u64 << 16), |l| Some(l + l / 32));
            *self.ahead.lock().unwrap() = ledgers
                .take_while(|&ledger| ledger < 1 << 26)
                .map(|ledger| {
                    let stages = cut.after_the_lists(self.threads, ledger, false);
                    let fits = |stage: &BuildStage| stage.held(Rounding::NONE) <= ledger;
                    (ledger, stages.iter().all(fits))
                })
                .collect();
            let most = cut.after_the_lists(1, 1 << 26, true);
            *self.most.lock().unwrap() = without_items(&most);
            Ok((cut.resources(), MappedRows::GiveBack))
        }

        fn transposition(&self, cut: &Transposition<'_>) -> Result<Resources, InsufficientBudget> {
            let counted = without_items(&cut.needs(1, 1 << 26).stages);
            for (&(stage, most), (_, counted)) in self.most.lock().unwrap().iter().zip(counted) {
                assert!(
                    most >= counted,
                    "{stage}: {most} is not enough for {counted}"
                );
            }
            let least = *self.least.lock().unwrap();
            let counted = (cut.lengths.items(), cut.longest.first().map_or(0, |&l| l));
            assert!(
                least.0 <= counted.0 && least.1 <= counted.1,
                "{least:?} of {counted:?}"
            );
            let ahead = self.ahead.lock().unwrap();
            let least = |fits: &dyn Fn(u64, bool) -> bool| {
                (ahead.iter().find(|&&(ledger, ahead)| fits(ledger, ahead))).map_or(0, |l| l.0)
            };
            let counted =
                |ledger| cut.needs(self.threads, ledger).most_held(Rounding::NONE) <= ledger;
            *self.fits.lock().unwrap() = (
                least(&|_, ahead| ahead),
                least(&|ledger, _| counted(ledger)),
            );
            for &(ledger, ahead) in ahead.iter() {
                assert!(
                    ahead || !counted(ledger),
                    "refused at {ledger}, where it fits"
                );
            }
            Ok(cut.resources())
        }
    }

    /// What each of `stages` that holds no item of the lists holds.
    fn without_items(stages: &[BuildStage]) -> Vec<(&'static str, u64)> {
        let named =
            (stages.iter()).filter(|s| ["reading", "counting", "sealing"].contains(&s.name));
        named
            .map(|stage| (stage.name, stage.held(Rounding::NONE)))
            .collect()
    }

    impl Certain {
        /// The least ledger that the transposition of a directed build of `table` fits as its
        /// first cut plans it, and once it is counted.
        fn of(table: &impl EdgeTable, duplicates: Duplicates, threads: NonZeroUsize) -> (u64, u64) {
            let graph = GraphOptions {
                directed: true,
                duplicates,
                ..GraphOptions::default()
            };
            let certain = Self {
                threads: threads.get(),
                least: Mutex::default(),
                ahead: Mutex::default(),
                most: Mutex::default(),
                fits: Mutex::default(),
            };
            let (options, memory) = (BuildOptions::new(graph, threads), Memory::unlimited());
            let sink = OnDisk(MemorySource::new(Vec::new()));
            build(table, &options, &memory, &MemoryScratch, sink, &certain).unwrap();
            certain.fits.into_inner().unwrap()
        }
    }

    /// The rows `rows` as a file in Parquet.
    fn parquet(rows: impl Iterator<Item = (i64, i64)>) -> MemorySource<Vec<u8>> {
        let schema = "message rows { required int64 source; required int64 target; }";
        let schema = Arc::new(parse_message_type(schema).unwrap());
        let mut file = SerializedFileWriter::new(Vec::new(), schema, Arc::default()).unwrap();
        let mut group = file.next_row_group().unwrap();
        let (sources, targets): (Vec<_>, Vec<_>) = rows.unzip();
        for ids in [sources, targets] {
            let mut column = group.next_column().unwrap().unwrap();
            let values = column.typed::<Int64Type>();
            values.write_batch(&ids, None, None).unwrap();
            column.close().unwrap();
        }
        group.close().unwrap();
        MemorySource::new(file.into_inner().unwrap())
    }

    /// Where every event is kept, a block of out-lists is planned to hold any part of them that is
    /// read at a time, and no more than that: the second part of these lists starts at the last
    /// node of a line whose short lists, of 15 words of 4 bytes, are all read with it, and its own
    /// lists are 3,855 of 17 such words.
    #[test]
    fn a_block_of_lists_not_written_is_planned_at_the_most() {
        let (far, first, nodes) = (1_u32 << 23, 91 * 48 + 47_u32, 10_000);
        let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
        let mut data = Vec::new();
        for v in 0..nodes {
            let degree = match v {
                _ if v >= first => 17,
                _ if (90 * 48..90 * 48 + 31).contains(&v) => 1,
                _ if (90 * 48..91 * 48).contains(&v) => 0,
                _ => 15,
            };
            let gap = if degree == 17 { (1 << 24) + 1 } else { 1 };
            let list = (0..degree).map(|i| v + far + i * gap);
            writer.push(list, &mut data).unwrap();
        }
        let index = writer.finish(true, &mut data).unwrap();
        assert_eq!(part(&index, 0..nodes).end, first);
        let (entries, lists, read) = largest(&index, 0..nodes);
        let largest = block_bytes(entries, lists, read, 0, Rounding::NONE);
        let block = Transposition::ahead(OutPass {
            nodes,
            events: true,
            most: true,
            items: index.entries(),
            longest: vec![17],
            in_lengths: Lengths::Known(Bounds::default()),
            columns: Layouts::of_outputs(&[], 0),
            tuning: TUNING,
            rounding: Rounding::NONE,
            copy: 0,
            held: 0,
            scratch_in_memory: false,
        })
        .block;
        assert!(
            (largest..largest + 16).contains(&block),
            "{block} B for a block of {largest} B"
        );
    }

    /// The sizes of the in-lists are counted in what their stage says: a list of more entries than
    /// a part has is read whole. The source of truth is the index of the lists. It kills a stage
    /// that does not know the longest list.
    #[test]
    fn the_in_lists_are_counted_in_a_block_that_holds_the_longest_list() {
        let nodes = 200_000_u32;
        let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
        let mut data = Vec::new();
        writer.push((0..nodes).map(|v| 300 * v), &mut data).unwrap();
        for v in 1..nodes {
            writer.push(v - 1..v, &mut data).unwrap();
        }
        let index = writer.finish(true, &mut data).unwrap();
        let (entries, lists, read) = largest(&index, 0..nodes);
        let largest = block_bytes(entries, lists, read, 0, Rounding::NONE);
        let of = (nodes, index.entries());
        let stage = counting_in_lists(0, of, nodes.into(), Rounding::NONE);
        let block = stage.needs.iter().find(|need| need.name == IN_FLIGHT);
        let block = block.map(|need| need.least);
        assert!(block >= Some(largest), "{block:?} for {largest} B");
    }

    /// What counting the in-lists needs is refused at the cut, before a list is written, in one
    /// byte less than its stage has, and all of it completes: of rows with two nodes each, the
    /// counts take the most. It kills a cut that does not check what follows it.
    #[test]
    fn a_cut_refuses_what_counting_the_in_lists_needs() {
        /// Keeps what the stages after the lists need.
        #[derive(Default)]
        struct Followed {
            needs: Mutex<Vec<u64>>,
        }
        impl Progress for Followed {
            fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
                let stages = cut.after_the_lists(1, cut.resources().ledger, false);
                let held = stages.iter().map(|stage| stage.held(Rounding::NONE));
                *self.needs.lock().unwrap() = held.collect();
                Ok((cut.resources(), MappedRows::GiveBack))
            }
        }
        let rows = (0..400_000).map(|i| format!("{i} {}\n", i + 400_000));
        let text = MemorySource::new(rows.collect::<String>().into_bytes());
        let table = TextReader::open_with_chunk(text, &TextOptions::default(), 10_000).unwrap();
        let graph = GraphOptions {
            directed: true,
            ..GraphOptions::default()
        };
        let mut options = BuildOptions::new(graph, NonZeroUsize::MIN);
        options.in_adjacency = false;
        let built = |budget: Budget| {
            let (memory, followed) = (Memory::from(Arc::new(budget)), Followed::default());
            let sink = OnDisk(MemorySource::new(Vec::new()));
            let built = build(&table, &options, &memory, &MemoryScratch, sink, &followed);
            let needs = followed.needs.into_inner().unwrap();
            (built.map(|_| ()), needs)
        };
        let (_, needs) = built(Budget::unlimited());
        let [needed] = needs[..] else {
            panic!("{needs:?}");
        };
        match built(Budget::new(needed - 1)).0 {
            Err(BuildError::Budget(e)) => {
                assert_eq!((e.purpose, e.needed), ("the sizes of the in-lists", needed));
            }
            other => panic!("{other:?}"),
        }
        built(Budget::new(needed)).0.unwrap();
    }

    /// Where pairs are collapsed or summed, the first cut refuses no budget that holds the
    /// transposition once its pairs are counted: random rows with few repeats or many, a
    /// path, one node's rows as its source or as its target, nodes with a dropped loop only, and
    /// nodes of a table of nodes that have no edge. It counts what they all hold: of one row,
    /// repeated or not, all there is, and of the others no less; and never more pairs, nor a
    /// longer list, than there are. And what it calls enough whatever the pairs holds them all.
    #[test]
    fn a_transposition_of_pairs_not_counted_is_planned_at_the_least() {
        let random = |n: u64, nodes: u64| -> Vec<(u64, u64)> {
            let mut x = n;
            let mut next = || {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (x >> 33) % nodes
            };
            (0..n).map(|_| (next(), next())).collect()
        };
        let mut of_one_row = BTreeMap::new();
        for (name, rows) in [
            ("one row", vec![(1, 2)]),
            ("one row, repeated", vec![(1, 2); 100_000]),
            (
                "loops, and one row repeated",
                (0..200_000)
                    .map(|i| if i % 2 == 0 { (i, i) } else { (1, 2) })
                    .collect(),
            ),
            ("random", random(200_000, 20_000)),
            ("repeated", random(200_000, 100)),
            ("sparse", random(60_000, 1_000_000)),
            ("path", (0..200_000).map(|i| (i, i + 1)).collect()),
            ("one source", (0..200_000).map(|i| (0, i)).collect()),
            ("one target", (0..200_000).map(|i| (i, 0)).collect()),
        ] {
            let text: Vec<u8> = (rows.iter())
                .flat_map(|(s, t)| format!("{s} {t}\n").into_bytes())
                .collect();
            let options = TextOptions::default();
            let reader =
                TextReader::open_within(MemorySource::new(text), &options, &Memory::unlimited())
                    .unwrap();
            for duplicates in [Duplicates::Collapse, Duplicates::Sum] {
                for threads in [1, 4, 16] {
                    let threads = NonZeroUsize::new(threads).unwrap();
                    let (ahead, counted) = Certain::of(&reader, duplicates, threads);
                    let what = format!("{name}, {duplicates:?}, {threads} threads");
                    let of_one = of_one_row.entry((duplicates == Duplicates::Sum, threads));
                    let of_one = *of_one.or_insert(counted);
                    assert!(ahead >= of_one, "{what}: {ahead} of {of_one}");
                    assert!(
                        ahead == counted || !name.starts_with("one row"),
                        "{what}: {counted}"
                    );
                }
            }
        }
        let files = vec![
            parquet((0..200_000).map(|i| (i, i))),
            parquet((0..200_000).map(|_| (1, 2))),
        ];
        let options = ParquetOptions {
            node_files: 1,
            ..ParquetOptions::default()
        };
        let table = ParquetTable::open(files, &options, &Memory::unlimited()).unwrap();
        for duplicates in [Duplicates::Collapse, Duplicates::Sum] {
            let (ahead, counted) = Certain::of(&table, duplicates, NonZeroUsize::MIN);
            assert!(0 < ahead && ahead <= counted, "{ahead} of {counted}");
        }
    }
}
