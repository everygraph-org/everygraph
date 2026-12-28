// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Compressed`]: a graph in the compressed adjacency format (ADR 0004). Its index is
//! in memory. Its data part has one of two backings:
//!
//! - **In memory**: a heap buffer or a memory map. Each batch of lists is decoded in
//!   place.
//! - **Read through a [`ByteSource`]** in large positional reads: the semi-external
//!   regime (ADR 0011). The kernel's O(n) state and the index are in memory; the records
//!   are not, and no memory map holds them. Each reader holds a window of the data part,
//!   one aligned buffer that a read fills. A stream whose `ByteSource` holds all its
//!   bytes in memory decodes them in place, as the first backing does: a window copied
//!   from memory costs more, for each node.
//!
//! Both backings hand out the same lists through the same decode batch
//! ([`DecodeReader`]), so a kernel gives the same bits on either.
//!
//! # The stream
//!
//! Each pass of a kernel costs about one sequential read of the data part. So a kernel
//! that is cheap in memory slows down by the ratio of the read time to its compute time.
//! Iterative kernels such as `PageRank` lose less.
//!
//! - **Scans read ahead.** When a task needs a record outside the window, one read fills
//!   the window from that record, up to the window's size or the task's end. The bytes
//!   the window already holds from there on are moved, not read again, unless the
//!   window grows (it starts small and doubles). So a scan reads about the data part
//!   once: at most 1.05 times it at the smallest window, counted at the source in
//!   `tests/all/stream.rs`.
//! - **Only active lists.** In a block where fewer than half the nodes pass the filter,
//!   only the records of the nodes that pass are read, merged where they are less than
//!   16 KiB apart. So a kernel whose active set shrinks (bottom-up BFS, the finish of
//!   components) reads less as it goes (on-demand reads through the offsets: Seraph,
//!   FAST 2024). Reads are whole 4 KiB pages, so this saves bytes only where the active
//!   nodes are sparser than about one per page of records.
//! - **Frontiers and random access** read the records asked for, merged in the same way.
//!
//! Whether reads go through the page cache or around it is the [`ByteSource`]'s: a file
//! opened for buffered or for direct reads (the read modes of
//! [`ReadMode`](everygraph_core::ReadMode), which the engine opens as its plan says). The
//! bits never depend on it. Reads start and end at multiples of 4 KiB of the data part,
//! which starts at a multiple of 4 KiB in a `.eg` file, and the window is aligned, so a
//! direct read needs no copy. The stream counts the bytes it reads
//! ([`Compressed::bytes_read`]). It advises
//! [`AccessHint::Sequential`] before scans and [`AccessHint::Normal`] before frontiers:
//! advice per phase (ADR 0011).

use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use everygraph_core::{
    AccessHint, AlignedBuf, ByteSource, DEFAULT_SEGMENT_SIZE, Memory, MemoryError, MemoryKind,
    NodeId, Reservation, SEGMENT_ALIGN, SegVec, widen,
};
use everygraph_format::adjacency::{
    Adjacency, AdjacencyIndex, Batch, FormatError, list_bytes_bound, window_bytes_bound,
};

use super::source::{bad_target, in_range};
use super::{Error, FRONTIER_GRAIN, Settings, Source, block_nodes, ix};

const ALIGN: u64 = SEGMENT_ALIGN as u64;

/// Largest window: 8 MiB, the request at which the drive reaches its full rate
/// (`docs/FINDINGS.md`, "Constants of the code").
const MAX_WINDOW: u64 = DEFAULT_SEGMENT_SIZE;

/// Fewest bytes of records in a task of [`Compressed::settings`] for a stream. A task's
/// first read starts at a 4 KiB boundary, so it may read again up to 4 KiB that the task
/// before it read; at 256 KiB a task, that is less than 2%.
const MIN_TASK: u64 = 256 << 10;

/// Byte gap below which two ranges are advised, or read, as one.
const COALESCE_GAP: u64 = 16 << 10;

/// Byte gap below which the short lists of a line are read with the rest of its nodes: one page,
/// so that the two are at most one page more than either.
const APART_GAP: u64 = ALIGN;

/// Consecutive nodes from which their lists are decoded together, not picked one by one.
const RUN: usize = 4;

/// The last advice given to the data part of a stream.
const NONE: u8 = 0;
const SCAN: u8 = 1;
const BY_NODE: u8 = 2;

/// A reader of one backing used with a source of the other.
const OTHER_BACKING: Error = Error::Invalid("a reader of a compressed source of another backing");

/// A graph in the compressed adjacency format (module documentation).
pub struct Compressed<'a> {
    index: &'a AdjacencyIndex,
    n: u32,
    backing: Backing<'a>,
}

enum Backing<'a> {
    /// The data part in memory, decoded in place.
    Memory {
        adjacency: Adjacency<'a>,
        /// The [`ByteSource`] of the data part, for prefetch advice.
        hints: Option<&'a (dyn ByteSource + Sync)>,
    },
    /// The data part read in windows.
    Stream(Stream<'a>),
}

/// The data part of a [`Compressed`] source read through a [`ByteSource`] in windows.
struct Stream<'a> {
    index: &'a AdjacencyIndex,
    data: &'a (dyn ByteSource + Sync),
    /// Bytes per read ahead, a multiple of 4 KiB.
    window: u64,
    advice: AtomicU8,
    /// Bytes read from `data` so far.
    read: AtomicU64,
    blocks: Option<&'a everygraph_format::trial_blocks::Blocks>,
}

impl fmt::Debug for Compressed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Compressed");
        d.field("nodes", &self.n);
        match &self.backing {
            Backing::Memory { hints, .. } => d.field("mapped", &hints.is_some()),
            Backing::Stream(s) => d.field("window", &s.window),
        };
        d.finish_non_exhaustive()
    }
}

impl<'a> Compressed<'a> {
    /// Wraps an adjacency whose data part is in memory. Lists are checked as they are
    /// decoded.
    #[must_use]
    pub fn new(adjacency: Adjacency<'a>) -> Self {
        Self::in_memory(adjacency, None)
    }

    /// The adjacency of `index` over the data part held by `source` (a memory map,
    /// typically), which also receives prefetch advice.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if `source` does not hold its bytes in memory, and
    /// [`Error::Format`] if they are not the data part of `index`.
    pub fn mapped(
        index: &'a AdjacencyIndex,
        source: &'a (dyn ByteSource + Sync),
    ) -> Result<Self, Error> {
        let data = source
            .as_slice()
            .ok_or(Error::Invalid("the data part is not in memory"))?;
        let adjacency = Adjacency::new(index, data).map_err(Error::Format)?;
        Ok(Self::in_memory(adjacency, Some(source)))
    }

    /// The adjacency of `index` whose data part `data` holds, read in windows of
    /// `window` bytes (rounded to a multiple of 4 KiB, between 4 KiB and 8 MiB). A `data`
    /// that holds its bytes in memory is decoded in place, as by
    /// [`mapped`](Self::mapped). Lists are checked as they are decoded.
    ///
    /// # Errors
    ///
    /// [`Error::Format`] if `data` does not have the length of the data part.
    pub fn streamed(
        index: &'a AdjacencyIndex,
        data: &'a (dyn ByteSource + Sync),
        window: usize,
    ) -> Result<Self, Error> {
        if data.len() != index.data_bytes() {
            return Err(Error::Format(FormatError::Length {
                expected: index.data_bytes(),
                actual: data.len(),
            }));
        }
        if data.as_slice().is_some() {
            return Self::mapped(index, data);
        }
        Ok(Self {
            index,
            n: index.nodes(),
            backing: Backing::Stream(Stream {
                index,
                data,
                window: rounded(window),
                advice: AtomicU8::new(NONE),
                read: AtomicU64::new(0),
                blocks: None,
            }),
        })
    }

    /// Trial.
    #[must_use]
    pub fn with_blocks(mut self, blocks: Option<&'a everygraph_format::trial_blocks::Blocks>) -> Self {
        match &mut self.backing {
            Backing::Memory { adjacency, .. } => *adjacency = adjacency.with_blocks(blocks),
            Backing::Stream(s) => s.blocks = blocks,
        }
        self
    }

    /// As [`Source::scan_prefixes`], with whole lists for a `prefix` of `None`: the nodes of each
    /// piece of `nodes` that pass `filter` are gathered, then read; a stream reads ahead to the
    /// task's end where at least half of them pass.
    fn scan_some(
        &self,
        r: &mut CompressedReader,
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        prefix: Option<usize>,
        mut f: impl FnMut(u32, u64, &[u32], usize),
    ) -> Result<(), Error> {
        let active = r.active.as_mut_slice();
        let active = active.ok_or(Error::Invalid("nodes of a call past one segment"))?;
        let piece = u32::try_from(active.len()).unwrap_or(u32::MAX);
        let mut at = nodes.start;
        while at < nodes.end {
            let stop = at.saturating_add(piece).min(nodes.end);
            let mut passed = 0;
            for v in at..stop {
                // Written before it is known whether it passes: no branch on what is often random.
                active[passed] = v;
                passed += usize::from(filter(v));
            }
            let (passed, all) = (&active[..passed], ix((stop - at).into()));
            at = stop;
            match (&self.backing, &mut r.stream) {
                (Backing::Memory { adjacency, .. }, _) => {
                    let mut i = 0;
                    while i < passed.len() {
                        i += r.decode.read(adjacency, &passed[i..], prefix, &mut f)?;
                    }
                }
                (Backing::Stream(s), Some(w)) => {
                    let dense = 2 * passed.len() >= all;
                    s.read(&mut r.decode, w, passed, dense, prefix, &mut f)?;
                }
                (Backing::Stream(_), None) => return Err(OTHER_BACKING),
            }
        }
        Ok(())
    }

    fn in_memory(adjacency: Adjacency<'a>, hints: Option<&'a (dyn ByteSource + Sync)>) -> Self {
        let index = adjacency.index();
        Self {
            index,
            n: index.nodes(),
            backing: Backing::Memory { adjacency, hints },
        }
    }

    /// The bytes a stream has read from its [`ByteSource`] since it was made, counted in
    /// its own read path, so on every platform; 0 for data in memory, which is not read.
    /// The difference across a pass is the bytes of that pass.
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        match &self.backing {
            Backing::Memory { .. } => 0,
            Backing::Stream(s) => s.read.load(Relaxed),
        }
    }

    /// Settings for this source. A stream runs tasks of about one window of records
    /// (and at least 256 KiB), and every second scan in reverse order
    /// ([`Settings::alternate`]); data in memory runs the default settings.
    #[must_use]
    pub fn settings(&self) -> Settings {
        match &self.backing {
            Backing::Memory { .. } => Settings::default(),
            Backing::Stream(s) => {
                Self::settings_for(self.index.entries(), self.index.data_bytes(), ix(s.window))
            }
        }
    }

    /// The window that gives `readers` readers of a stream at most half of `available`
    /// bytes, between 4 KiB and 8 MiB; the other half is left for their decode batches.
    /// At the 4 KiB floor the readers may need more than half: a planner checks
    /// [`reader_bytes`](Self::reader_bytes) against the budget.
    #[must_use]
    pub fn window_for(available: u64, readers: usize) -> usize {
        let share = available / 2 / (readers.max(1) as u64);
        ix(share.clamp(ALIGN, MAX_WINDOW) / ALIGN * ALIGN)
    }

    /// [`settings`](Self::settings) of a stream, made with `window`, over an adjacency of
    /// `entries` entries and `data_bytes` bytes of records: for a planner, before the
    /// source exists.
    #[must_use]
    pub fn settings_for(entries: u64, data_bytes: u64, window: usize) -> Settings {
        let task = u128::from(rounded(window).max(MIN_TASK));
        let entries = task * u128::from(entries) / u128::from(data_bytes.max(1));
        Settings {
            chunk_entries: u64::try_from(entries).unwrap_or(u64::MAX).max(1),
            alternate: true,
            ..Settings::default()
        }
    }

    /// The most memory one reader of a stream made with `window` reserves, over an
    /// adjacency of `nodes` nodes, `entries` entries, `data_bytes` bytes of records and
    /// a longest list of `longest` entries, with batches of about `batch` entries: its
    /// buffer, the usual window or the longest record, the short lists of a line apart, and
    /// its decode batch of the usual size or the longest list's. A reader of data in memory
    /// reserves less: no buffer.
    #[must_use]
    pub fn reader_bytes(
        nodes: u32,
        entries: u64,
        data_bytes: u64,
        longest: u32,
        window: usize,
        batch: usize,
    ) -> u64 {
        let usual = usual(rounded(window), data_bytes, batch) as u64 + ALIGN;
        let record = list_bytes_bound(longest.into()).min(data_bytes) + 3 * ALIGN;
        // One buffer at a time (`Buffer::shift`).
        usual.max(record) + APART + Self::batch_bytes(nodes, entries, longest, batch)
    }

    /// The part of [`reader_bytes`](Self::reader_bytes) that is not a buffer of the stream: all
    /// that a reader of data in memory reserves.
    #[must_use]
    pub fn batch_bytes(nodes: u32, entries: u64, longest: u32, batch: usize) -> u64 {
        let lists = ix(block_nodes(nodes).into()).max(FRONTIER_GRAIN);
        // A batch holds no more entries than the graph, one at a time (`DecodeReader::make_room`).
        let most = widen(batch).max(longest.into()).min(entries);
        targets_bytes(most) + Batch::bytes_for(0, lists) + widen(lists * size_of::<u32>())
    }
}

/// The reader of a [`Compressed`] source: its decode batch, the nodes of a piece of a scan that
/// pass its filter, and for a stream its read window.
#[derive(Debug)]
pub struct CompressedReader {
    decode: DecodeReader,
    /// As long as a batch has lists at most.
    active: SegVec<u32>,
    stream: Option<Window>,
}

/// The read window of a stream's reader.
#[derive(Debug)]
struct Window {
    lists: Buffer,
    /// The short lists of a line, when the bytes of a few nodes end with them far after the rest:
    /// records of nodes that were not asked for lie between.
    apart: Buffer,
    /// Where a scan reads ahead to: the end of the records of its task.
    task_end: u64,
}

/// What the buffer of short lists apart reserves: the lists of one line, across two pages.
const APART: u64 = 3 * ALIGN;

/// A buffer of the bytes of the data part that a read filled.
#[derive(Debug)]
struct Buffer {
    buf: AlignedBuf,
    /// The bytes of the data part that the start of `buf` holds.
    bytes: Range<u64>,
    /// Invariant: `held.bytes()` is the heap of `buf`.
    held: Reservation,
    /// The size `buf` keeps: for the window, a window and the records of one batch, so that a
    /// batch needs a larger buffer only when its first list alone does.
    usual: usize,
}

impl Buffer {
    fn new(memory: &Memory, usual: usize) -> Self {
        Self {
            buf: AlignedBuf::default(),
            bytes: 0..0,
            held: Reservation::empty(memory, "edge-map stream window", MemoryKind::Anonymous),
            usual,
        }
    }

    /// Makes `buf` at least `len` bytes, and returns how many bytes at its start are
    /// `buf[keep]`, moved there. A larger buffer is twice the old one, up to `usual`, or
    /// `len` if that is more. So a reader that reads a few short lists holds about what
    /// it read, not a window: the number of readers alive at once depends on the
    /// schedule, and their buffers must not make a run's peak depend on it. The old
    /// buffer is freed before the new one is reserved, and keeps nothing: a reader never
    /// holds two buffers, so it holds at most `usual` or the longest record. The kept
    /// bytes are read again, at most one window at each growth.
    fn shift(&mut self, len: u64, keep: Range<usize>) -> Result<usize, Error> {
        self.bytes = 0..0;
        let had = widen(self.buf.len());
        if len <= had {
            let kept = keep.len();
            self.buf.as_mut_slice().copy_within(keep, 0);
            return Ok(kept);
        }
        let want = len.max(widen(self.usual).min(2 * had));
        self.buf = AlignedBuf::default();
        self.held.shrink(self.held.bytes());
        // `AlignedBuf` holds its length and less than `ALIGN` bytes of padding.
        let heap = want + ALIGN;
        self.held.try_grow(heap)?;
        let pages = self.held.memory().pages().allocator();
        // A record can be longer than the target addresses.
        let buf = usize::try_from(want).map(|want| AlignedBuf::try_zeroed_in(want, pages));
        let Ok(Ok(buf)) = buf else {
            self.held.shrink(heap);
            return Err(Error::Memory(MemoryError::AllocationFailed {
                purpose: "edge-map stream window",
                bytes: heap,
            }));
        };
        self.buf = buf;
        Ok(0)
    }

    /// The bytes of the data part from the start of `range` on, if the buffer holds them all.
    fn get(&self, range: &Range<u64>) -> Option<&[u8]> {
        if !(self.bytes.start <= range.start && range.end <= self.bytes.end) {
            return None;
        }
        let held = self
            .buf
            .as_slice()
            .get(..ix(self.bytes.end - self.bytes.start));
        held?.get(ix(range.start - self.bytes.start)..)
    }

    /// Frees a buffer that grew beyond its usual size.
    fn release(&mut self) {
        if self.buf.len() > self.usual {
            self.buf = AlignedBuf::default();
            self.bytes = 0..0;
            self.held.shrink(self.held.bytes());
        }
    }
}

impl Stream<'_> {
    fn advise(&self, phase: u8, hint: AccessHint) {
        if self.advice.swap(phase, Relaxed) != phase {
            self.data.advise(0..self.data.len(), hint);
        }
    }

    /// The window, or a buffer for the whole record when it is longer (one at a time,
    /// `Buffer::shift`), and the decode batch of a part.
    fn list_bytes(&self, entries: u64, part: u64, batch: usize) -> u64 {
        let usual = usual(self.window, self.index.data_bytes(), batch) as u64 + ALIGN;
        let record = list_bytes_bound(entries).min(self.index.data_bytes()) + 3 * ALIGN;
        usual.max(record).saturating_add(targets_bytes(part))
    }

    /// The bytes to read for the lists of `nodes[..i]`, which are at `need`, and for those that
    /// follow: over the runs of consecutive nodes while each starts less than [`COALESCE_GAP`]
    /// bytes after the last, up to about a window.
    fn reach(&self, nodes: &[u32], mut i: usize, need: Range<u64>) -> Range<u64> {
        let mut reach = need.clone();
        while i < nodes.len() && nodes[i] > nodes[i - 1] && reach.end - reach.start < self.window {
            let e = i + run(&nodes[i..]);
            let [lists, apart] = self.index.data_ranges(nodes[i]..nodes[e - 1] + 1);
            if lists.start > reach.end + COALESCE_GAP {
                break;
            }
            // A record may start before the short lists of the nodes before it in its line.
            if need.end.saturating_sub(lists.start) <= self.window {
                reach.start = reach.start.min(lists.start);
            }
            reach.end = reach.end.max(lists.end).max(apart.end);
            i = e;
        }
        reach
    }

    /// Makes `b` hold `need`. On a miss, it reads what `reach(need)` gives, up to one window from
    /// where `need` starts, and `need` whole, from 4 KiB boundary to 4 KiB boundary. The bytes it
    /// already holds from there on are moved, not read again, unless the buffer grows.
    fn fill(
        &self,
        b: &mut Buffer,
        need: Range<u64>,
        reach: impl FnOnce(Range<u64>) -> Range<u64>,
    ) -> Result<(), Error> {
        if need.is_empty() || (b.bytes.start <= need.start && need.end <= b.bytes.end) {
            return Ok(());
        }
        let reach = reach(need.clone());
        let start = reach.start.min(need.start) / ALIGN * ALIGN;
        let cap = start.saturating_add(self.window);
        let end = reach
            .end
            .min(cap)
            .max(need.end)
            .checked_next_multiple_of(ALIGN)
            .unwrap_or(u64::MAX)
            .min(self.data.len());
        let Range { start, end } = match self.blocks { Some(b) => b.whole(start..end), None => start..end };
        let len = end - start;
        let held = b.bytes.clone();
        // What the buffer holds ends at a multiple of 4 KiB, or where the data part does.
        let keep = if held.contains(&start) {
            ix(start - held.start)..ix(end.min(held.end) - held.start)
        } else {
            0..0
        };
        let kept = b.shift(len, keep)?;
        let read = &mut b.buf.as_mut_slice()[kept..ix(len)];
        self.data.read_at(start + kept as u64, read)?;
        self.read.fetch_add(read.len() as u64, Relaxed);
        b.bytes = start..end;
        if let Some(blocks) = self.blocks {
            if !blocks.check(start, b.buf.as_slice(), start..end) { return Err(Error::Invalid("damaged")); }
        }
        Ok(())
    }

    /// The adjacency of the lists of `nodes`, whose bytes it reads: as `reach` gives when the
    /// window does not hold them.
    fn records<'w>(
        &'w self,
        w: &'w mut Window,
        nodes: Range<u32>,
        reach: impl FnOnce(Range<u64>) -> Range<u64>,
    ) -> Result<Adjacency<'w>, Error> {
        let [lists, apart] = self.index.data_ranges(nodes.clone());
        if !apart.is_empty() && apart.start <= lists.end + APART_GAP {
            self.fill(&mut w.lists, lists.start..apart.end, reach)?;
        } else {
            self.fill(&mut w.lists, lists.clone(), reach)?;
            if w.lists.get(&apart).is_none() {
                self.fill(&mut w.apart, apart.clone(), |need| need)?;
            }
        }
        let bytes = [lists, apart].map(|range| {
            if range.is_empty() {
                return Some(&[][..]);
            }
            w.lists.get(&range).or_else(|| w.apart.get(&range))
        });
        let [Some(lists), Some(apart)] = bytes else {
            return Err(Error::Invalid("records outside the read window"));
        };
        Adjacency::window(self.index, nodes, [lists, apart]).map_err(Error::Format)
    }

    /// Calls `f` for each node of `nodes` with its list, in order. Runs of consecutive
    /// nodes are decoded together, a batch at a time. A scan reads ahead (`ahead`) to the
    /// end of its task; other reads end with the nodes they serve. With `prefix`, only
    /// the first `prefix` entries of each list are decoded, at least.
    fn read(
        &self,
        d: &mut DecodeReader,
        w: &mut Window,
        nodes: &[u32],
        ahead: bool,
        prefix: Option<usize>,
        mut f: impl FnMut(u32, u64, &[u32], usize),
    ) -> Result<(), Error> {
        let mut i = 0;
        while i < nodes.len() {
            let e = i + run(&nodes[i..]);
            let end = nodes[e - 1] + 1;
            while i < e {
                let at = nodes[i];
                let stop = self
                    .index
                    .batch_end(d.fitting(at..end), widen(d.max_entries));
                let task_end = w.task_end;
                let records = self.records(w, at..stop, |need| {
                    if ahead {
                        return need.start..task_end;
                    }
                    let [lists, apart] = self.index.data_ranges(at..end);
                    let run = need.start..need.end.max(lists.end).max(apart.end);
                    self.reach(nodes, e, run)
                })?;
                let batch = &nodes[i..i + ix((stop - at).into())];
                i += d.read(&records, batch, prefix, &mut f)?;
            }
        }
        Ok(())
    }
}

/// The nodes at the start of `nodes` that are consecutive.
#[inline]
fn run(nodes: &[u32]) -> usize {
    let next = nodes.windows(2).position(|w| w[1] != w[0].wrapping_add(1));
    next.map_or(nodes.len(), |i| i + 1)
}

/// The nodes before the first [`RUN`] of `nodes` that are consecutive.
#[inline]
fn alone(nodes: &[u32]) -> usize {
    let far = widen(RUN - 1);
    let next = nodes.array_windows::<RUN>().position(|w| {
        // The first and the last of them say it, but where the nodes do not increase.
        u64::from(w[RUN - 1].wrapping_sub(w[0])) == far && run(w) == RUN
    });
    next.unwrap_or(nodes.len())
}

/// Whether each entry of `list`, of node `v`, is a node of `adjacency`.
#[inline]
fn in_graph(adjacency: &Adjacency<'_>, v: u32, list: &[u32]) -> Result<(), Error> {
    let n = adjacency.index().nodes();
    if in_range(list, n) {
        return Ok(());
    }
    Err(bad_target(v, std::iter::once(list), n))
}

/// The decode batch of a [`CompressedReader`], and the reservation that covers its heap.
#[derive(Debug)]
struct DecodeReader {
    batch: Batch,
    /// Entries per batch, about.
    max_entries: usize,
    /// Invariant: `held.bytes() >= batch.heap_bytes()`.
    held: Reservation,
}

impl DecodeReader {
    /// A reader of batches of about `max_entries` entries and at most `lists` lists.
    fn new(memory: &Memory, max_entries: usize, lists: usize) -> Result<Self, Error> {
        let bytes = Batch::bytes_for(0, lists);
        let held = memory.reserve("edge-map decode batch", MemoryKind::Anonymous, bytes)?;
        let mut batch = Batch::default();
        batch.reserve(0, lists);
        Ok(Self {
            batch,
            max_entries,
            held,
        })
    }

    /// The lists that a batch holds at most, whose place was reserved with the reader. A call may
    /// have more nodes: many without a list are few entries.
    #[inline]
    fn lists(&self) -> usize {
        self.batch.capacity().1
    }

    /// The first nodes of `nodes`, as many as a batch holds lists.
    #[inline]
    fn fitting(&self, nodes: Range<u32>) -> Range<u32> {
        let lists = u32::try_from(self.lists()).unwrap_or(u32::MAX);
        nodes.start..nodes.end.min(nodes.start.saturating_add(lists))
    }

    /// Calls `f(v, first_entry, list, degree)` for the lists of `nodes` from the first on, as many
    /// as a batch holds, and returns how many: whole lists, of runs of consecutive nodes together,
    /// or with `prefix` at least that many entries of each.
    #[inline]
    fn read(
        &mut self,
        adjacency: &Adjacency<'_>,
        mut nodes: &[u32],
        prefix: Option<usize>,
        f: &mut impl FnMut(u32, u64, &[u32], usize),
    ) -> Result<usize, Error> {
        nodes = &nodes[..nodes.len().min(self.lists())];
        if prefix.is_none() {
            let (start, run) = (nodes[0], run(nodes));
            if run >= RUN {
                let end = start + u32::try_from(run).expect("nodes");
                return Ok(ix((self.decode(adjacency, start..end, f)? - start).into()));
            }
            nodes = &nodes[..alone(nodes)];
        }
        let prefix = prefix.unwrap_or(usize::MAX);
        self.make_room(adjacency.room_for(nodes[0], prefix, self.max_entries))?;
        let taken = adjacency.decode_picked(nodes, prefix, self.max_entries, &mut self.batch)?;
        self.hand_out(adjacency, f)?;
        Ok(taken)
    }

    /// As [`read`](Self::read), for the lists of a range of nodes, whole, from its start on: the
    /// first node not decoded.
    #[inline]
    fn decode(
        &mut self,
        adjacency: &Adjacency<'_>,
        nodes: Range<u32>,
        f: &mut impl FnMut(u32, u64, &[u32], usize),
    ) -> Result<u32, Error> {
        let nodes = self.fitting(nodes);
        self.make_room(adjacency.room_for(nodes.start, usize::MAX, self.max_entries))?;
        let end = adjacency.decode_nodes(nodes, self.max_entries, &mut self.batch)?;
        self.hand_out(adjacency, f)?;
        Ok(end)
    }

    /// Calls `f` for the lists of the batch, each entry a node of `adjacency`.
    #[inline]
    fn hand_out(
        &self,
        adjacency: &Adjacency<'_>,
        f: &mut impl FnMut(u32, u64, &[u32], usize),
    ) -> Result<(), Error> {
        self.checked(adjacency)?;
        for list in self.batch.iter() {
            f(list.node.get(), list.entry, list.targets, list.degree);
        }
        Ok(())
    }

    /// The first entry and the list of `v`.
    #[inline]
    fn list(&mut self, adjacency: &Adjacency<'_>, v: u32) -> Result<(u64, &[u32]), Error> {
        self.make_room(adjacency.room_for(v, usize::MAX, 0))?;
        let list = adjacency.decode_list(NodeId::new(v), &mut self.batch)?;
        in_graph(adjacency, v, list.targets)?;
        Ok((list.entry, list.targets))
    }

    /// Entries `from.0..to` of the list of `v` of `adjacency`, given entry `from.0 − 1`
    /// (`from.1`): the first of the list for `from.0 == 0`, else [`Adjacency::decode_part`].
    fn part(
        &mut self,
        adjacency: &Adjacency<'_>,
        v: u32,
        from: (usize, u32),
        to: usize,
    ) -> Result<&[u32], Error> {
        self.make_room(Adjacency::part_entries(from.0, to))?;
        let part = if from.0 == 0 {
            adjacency.decode_picked(&[v], to, 0, &mut self.batch)?;
            // Of a short list the batch holds more than its first entries.
            let targets = self.batch.targets();
            &targets[..targets.len().min(to)]
        } else {
            adjacency.decode_part(NodeId::new(v), from, to, &mut self.batch)?
        };
        in_graph(adjacency, v, part)?;
        Ok(part)
    }

    /// Whether each entry of the batch is a node of `adjacency`.
    #[inline]
    fn checked(&self, adjacency: &Adjacency<'_>) -> Result<(), Error> {
        if in_range(self.batch.targets(), adjacency.index().nodes()) {
            return Ok(());
        }
        let mut lists = self.batch.iter();
        lists.try_for_each(|list| in_graph(adjacency, list.node.get(), list.targets))
    }

    /// Makes room in the batch for `entries` entries, reserved first. A decode overwrites the
    /// batch, so the old buffer goes first: a reader never holds two at once.
    #[inline]
    fn make_room(&mut self, entries: usize) -> Result<(), Error> {
        if entries <= self.batch.capacity().0 {
            return Ok(());
        }
        self.grow(entries)
    }

    #[cold]
    fn grow(&mut self, entries: usize) -> Result<(), Error> {
        self.free_entries();
        self.held.try_grow(Batch::bytes_for(widen(entries), 0))?;
        self.batch.reserve(entries, self.batch.capacity().1);
        Ok(())
    }

    /// Frees a batch that grew beyond its usual size for a long list.
    fn release(&mut self) {
        if self.batch.capacity().0 > Batch::entries_for(self.max_entries) {
            self.free_entries();
        }
    }

    fn free_entries(&mut self) {
        let before = self.batch.heap_bytes();
        self.batch.shrink_to(0, self.batch.capacity().1);
        self.held.shrink(widen(before - self.batch.heap_bytes()));
    }
}

/// What a batch holds for `entries` entries, or for the short list that has them.
fn targets_bytes(entries: u64) -> u64 {
    let entries = usize::try_from(entries).unwrap_or(usize::MAX);
    Batch::bytes_for(widen(Adjacency::part_entries(0, entries)), 0)
}

/// Passes [`AccessHint::WillNeed`] to `source` for the byte ranges of `nodes`, merged
/// where one starts less than [`COALESCE_GAP`] after the last; a range before the last
/// starts a run of its own, so that no range of a frontier in any order is lost.
fn advise_runs(source: &dyn ByteSource, nodes: &[u32], range: impl Fn(u32) -> Range<u64>) {
    let mut run: Option<Range<u64>> = None;
    for &v in nodes {
        let r = range(v);
        if r.is_empty() {
            continue;
        }
        run = match run {
            Some(cur) if (cur.start..=cur.end + COALESCE_GAP).contains(&r.start) => {
                Some(cur.start..r.end.max(cur.end))
            }
            Some(cur) => {
                source.advise(cur, AccessHint::WillNeed);
                Some(r)
            }
            None => Some(r),
        };
    }
    if let Some(cur) = run {
        source.advise(cur, AccessHint::WillNeed);
    }
}

/// `window` as a stream uses it: between 4 KiB and 8 MiB, a multiple of 4 KiB.
fn rounded(window: usize) -> u64 {
    (window as u64)
        .clamp(ALIGN, MAX_WINDOW)
        .next_multiple_of(ALIGN)
}

/// The buffer a reader keeps for batches of about `batch` entries: one window, and the bytes of
/// one batch, in one range or in two that are near (no more than the `data_bytes` of the data
/// part), across 4 KiB boundaries on both sides.
fn usual(window: u64, data_bytes: u64, batch: usize) -> usize {
    let lists = window_bytes_bound(widen(batch))
        .saturating_add(APART_GAP)
        .min(data_bytes);
    let bytes = window.saturating_add(lists).saturating_add(2 * ALIGN);
    let bytes = bytes.checked_next_multiple_of(ALIGN).unwrap_or(u64::MAX);
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

impl super::source::sealed::Sealed for Compressed<'_> {}

// SAFETY: every list handed out is a part of the entries of the reader's decode batch, which
// `DecodeReader::checked` accepted in the same call, after the last write to them: each is below
// `n`. The index is borrowed, so `n` does not change. `scan` and `scan_prefixes` call `filter`
// and `f` only with nodes of `nodes` (`DecodeReader::decode` with those of a range that it is
// given, `pick` with elements of a slice); `lists` only with elements of `nodes`; `list` and
// `list_part` decode only `v`, and the index refuses a `v` that is not a node.
unsafe impl Source for Compressed<'_> {
    type Reader = CompressedReader;

    fn nodes(&self) -> u32 {
        self.n
    }

    fn entries(&self) -> u64 {
        self.index.entries()
    }

    fn entry_offset(&self, v: u32) -> u64 {
        self.index.entry_offset(NodeId::new(v)).get()
    }

    #[inline]
    fn degree(&self, v: u32) -> u32 {
        self.index.degree(NodeId::new(v))
    }

    #[inline]
    fn degrees(&self, nodes: Range<u32>, mut f: impl FnMut(u32, u32)) {
        for (v, d) in nodes.clone().zip(self.index.degrees(nodes)) {
            f(v, d);
        }
    }

    fn list_bytes(&self, entries: u64, part: u64, batch: usize) -> u64 {
        match &self.backing {
            Backing::Memory { .. } => targets_bytes(part),
            Backing::Stream(s) => s.list_bytes(entries, part, batch),
        }
    }

    fn reader(
        &self,
        memory: &Memory,
        batch: usize,
        lists: usize,
    ) -> Result<CompressedReader, Error> {
        let lists = lists.max(1);
        let mut active = SegVec::new(memory, "edge-map nodes");
        active.try_resize(lists, 0)?;
        Ok(CompressedReader {
            decode: DecodeReader::new(memory, batch, lists)?,
            active,
            stream: match &self.backing {
                Backing::Memory { .. } => None,
                Backing::Stream(s) => Some(Window {
                    lists: Buffer::new(memory, usual(s.window, self.index.data_bytes(), batch)),
                    apart: Buffer::new(memory, ix(2 * ALIGN)),
                    task_end: 0,
                }),
            },
        })
    }

    fn begin_task(&self, r: &mut CompressedReader, nodes: Range<u32>) {
        if let (Backing::Stream(s), Some(w)) = (&self.backing, &mut r.stream) {
            s.advise(SCAN, AccessHint::Sequential);
            w.task_end = self.index.data_ranges(nodes)[0].end;
        }
    }

    #[inline]
    fn scan(
        &self,
        r: &mut CompressedReader,
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        mut f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        let mut f = |v, entry, list: &[u32], _| f(v, entry, list);
        match &self.backing {
            // A block where every node passes (a full scan) decodes its lists whole,
            // without a selection per node.
            Backing::Memory { adjacency, .. } if nodes.clone().all(&filter) => {
                let mut at = nodes.start;
                while at < nodes.end {
                    at = r.decode.decode(adjacency, at..nodes.end, &mut f)?;
                }
                Ok(())
            }
            _ => self.scan_some(r, nodes, filter, None, f),
        }
    }

    fn scan_prefixes(
        &self,
        r: &mut CompressedReader,
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        len: usize,
        mut f: impl FnMut(u32, u64, &[u32], u32),
    ) -> Result<(), Error> {
        self.scan_some(r, nodes, filter, Some(len.max(1)), |v, entry, list, d| {
            f(v, entry, list, u32::try_from(d).expect("a degree"));
        })
    }

    fn lists(
        &self,
        r: &mut CompressedReader,
        nodes: &[u32],
        mut f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        let mut f = |v, entry, list: &[u32], _| f(v, entry, list);
        let d = &mut r.decode;
        match (&self.backing, &mut r.stream) {
            (Backing::Memory { adjacency, .. }, _) => {
                let mut i = 0;
                while i < nodes.len() {
                    i += d.read(adjacency, &nodes[i..], None, &mut f)?;
                }
                Ok(())
            }
            (Backing::Stream(s), Some(w)) => {
                s.advise(BY_NODE, AccessHint::Normal);
                s.read(d, w, nodes, false, None, f)
            }
            (Backing::Stream(_), None) => Err(OTHER_BACKING),
        }
    }

    fn list<'r>(&'r self, r: &'r mut CompressedReader, v: u32) -> Result<(u64, &'r [u32]), Error> {
        match (&self.backing, &mut r.stream) {
            (Backing::Memory { adjacency, .. }, _) => r.decode.list(adjacency, v),
            (Backing::Stream(s), Some(w)) => {
                assert!(v < self.n, "node {v} outside the graph");
                r.decode.list(&s.records(w, v..v + 1, |need| need)?, v)
            }
            (Backing::Stream(_), None) => Err(OTHER_BACKING),
        }
    }

    fn list_part<'r>(
        &'r self,
        r: &'r mut CompressedReader,
        v: u32,
        from: (usize, u32),
        to: usize,
    ) -> Result<&'r [u32], Error> {
        match (&self.backing, &mut r.stream) {
            (Backing::Memory { adjacency, .. }, _) => r.decode.part(adjacency, v, from, to),
            (Backing::Stream(s), Some(w)) => {
                assert!(v < self.n, "node {v} outside the graph");
                let records = s.records(w, v..v + 1, |need| need)?;
                r.decode.part(&records, v, from, to)
            }
            (Backing::Stream(_), None) => Err(OTHER_BACKING),
        }
    }

    fn prefetch(&self, nodes: &[u32]) {
        let index = self.index;
        let source = match &self.backing {
            Backing::Memory { hints, .. } => *hints,
            Backing::Stream(s) => Some(s.data),
        };
        if let Some(source) = source {
            // The bytes of one list are one range.
            advise_runs(source, nodes, |v| index.data_ranges(v..v + 1)[0].clone());
        }
    }

    fn idle(&self, r: &mut CompressedReader) {
        r.decode.release();
        if let Some(w) = &mut r.stream {
            w.lists.release();
        }
    }
}
