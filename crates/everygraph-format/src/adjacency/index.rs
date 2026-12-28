// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The index of an adjacency (`docs/spec/eg-adjacency.md` § 3): a header, one line for each 48
//! nodes, and the table of the long lists.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{
    AlignedBuf, ByteSource, EdgeOffset, Held, Memory, MemoryError, MemoryKind, NodeId, ReadError,
    Reservation, SEGMENT_ALIGN, index as to_usize, par, usize_of, widen,
};

use super::FormatError;
use super::short::{Before, LINE, LINE_NODES, LONG, SHORT, before, entries, is_node_byte};
use super::writer::list_bytes_bound;
use crate::container::Entry;

const MAGIC: [u8; 8] = *b"EGADJIDX";
const VERSION: u32 = 2;
/// Bytes of the header, and of a line.
pub(super) const BYTES: usize = 64;
/// Flag bit 1: the adjacency has a `.events` section (`docs/spec/eg-adjacency.md` § 3.1).
/// Bit 0 is reserved for segments and refused, as every other bit.
const FLAG_EVENTS: u32 = 1 << 1;
/// Lines per task when the index is checked in parallel.
const CHECK_GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 11).expect("non-zero");

/// Bytes copied between two looks at the stop of the call (`par::worked`).
const COPY: usize = 1 << 20;

/// What the index of an adjacency is reserved as.
const PURPOSE: &str = "adjacency index";

/// A batch closes before the list that would take it past this many entries...
pub const BATCH_ENTRIES: u64 = 1 << 16;
/// ...or when it holds this many nodes.
pub const BATCH_NODES: u32 = 1 << 16;

/// The bits of the first word of a line that hold its place, of the second that hold its
/// entries, and the one that says that its items are wide.
const PLACE: u64 = (1 << 48) - 1;
const ENTRIES: u64 = (1 << 47) - 1;
const WIDE: u64 = 1 << 47;
/// An item is wide when its line has one of this or more.
const WIDE_FROM: u64 = 1 << 16;

/// One line of the index.
#[derive(Clone, Copy, Debug)]
pub(super) struct Line<'a>(&'a [u8; BYTES]);

impl<'a> Line<'a> {
    #[inline(always)]
    fn word(self, i: usize) -> u64 {
        u64::from_le_bytes(self.0.as_chunks::<8>().0[i])
    }

    /// Where the records of the line end in the data, and its short lists start.
    #[inline(always)]
    pub(super) fn place(self) -> u64 {
        self.word(0) & PLACE
    }

    /// Entries of the lists before the line.
    #[inline(always)]
    pub(super) fn entries(self) -> u64 {
        self.word(1) & ENTRIES
    }

    #[inline(always)]
    fn is_wide(self) -> bool {
        self.word(1) & WIDE != 0
    }

    /// The first unit of the line in the table.
    #[inline(always)]
    fn first_unit(self) -> u32 {
        let [low, high] = [self.word(0) >> 48, self.word(1) >> 48];
        u32::try_from(low | high << 16).expect("32 bits")
    }

    /// The node bytes.
    #[inline(always)]
    pub(super) fn codes(self) -> &'a [u8; LINE] {
        self.0.last_chunk().expect("a line has them")
    }
}

/// Where a line starts: its place in the data, the entries and the units of the table before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Start {
    pub(super) place: u64,
    pub(super) entries: u64,
    pub(super) unit: u64,
}

/// The bytes of a line that starts at `start`; `None` past what a line can say.
pub(super) fn line(start: Start, wide: bool, codes: &[u8; LINE]) -> Option<[u8; BYTES]> {
    let unit = u32::try_from(start.unit).ok()?;
    if start.place > PLACE || start.entries > ENTRIES {
        return None;
    }
    let [low, high] = [unit & 0xffff, unit >> 16].map(|half| u64::from(half) << 48);
    let mut line = [0; BYTES];
    line[..8].copy_from_slice(&(start.place | low).to_le_bytes());
    let wide = if wide { WIDE } else { 0 };
    line[8..16].copy_from_slice(&(start.entries | wide | high).to_le_bytes());
    line[16..].copy_from_slice(codes);
    Some(line)
}

/// The bytes of a line that starts where `moved` puts its start; `None` past what a line can say.
pub(super) fn moved(bytes: &[u8; BYTES], moved: impl Fn(Start) -> Start) -> Option<[u8; BYTES]> {
    let old = Line(bytes);
    let start = Start {
        place: old.place(),
        entries: old.entries(),
        unit: old.first_unit().into(),
    };
    line(moved(start), old.is_wide(), old.codes())
}

/// One item of the table: a long list of a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Item {
    /// Entries of the long lists of the line, up to and including this one.
    pub(super) entries: u64,
    /// Bytes from the start of its record to the place of the line.
    pub(super) back: u64,
}

impl Item {
    /// Whether the items of a line are wide, from the first and the last of them.
    pub(super) fn are_wide(first: Self, last: Self) -> bool {
        last.entries >= WIDE_FROM || first.back >= WIDE_FROM
    }

    /// The units of the item: how many of the four.
    pub(super) fn units(self, wide: bool) -> ([[u8; 4]; 4], usize) {
        let [e, b] = [self.entries, self.back].map(u64::to_le_bytes);
        if wide {
            let [low, high] = [[0, 1, 2, 3], [4, 5, 6, 7]];
            (
                [
                    low.map(|i| e[i]),
                    high.map(|i| e[i]),
                    low.map(|i| b[i]),
                    high.map(|i| b[i]),
                ],
                4,
            )
        } else {
            ([[e[0], e[1], b[0], b[1]], [0; 4], [0; 4], [0; 4]], 1)
        }
    }
}

/// The items of one line.
#[derive(Clone, Copy, Debug)]
pub(super) struct Items<'a> {
    units: &'a [[u8; 4]],
    wide: bool,
}

/// A long list of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Long {
    pub(super) degree: u64,
    /// Bytes from the start of its record to the place of the line.
    pub(super) back: u64,
    /// Bytes of its record.
    pub(super) bytes: u64,
}

impl Items<'_> {
    /// Item `j`, if the line has it.
    #[inline(always)]
    fn get(self, j: usize) -> Option<Item> {
        let unit = |i: usize| self.units.get(i).map(|&u| u64::from(u32::from_le_bytes(u)));
        if self.wide {
            let word = |i: usize| Some(unit(i)? | unit(i + 1)? << 32);
            Some(Item {
                entries: word(4 * j)?,
                back: word(4 * j + 2)?,
            })
        } else {
            unit(j).map(|x| Item {
                entries: x & 0xffff,
                back: x >> 16,
            })
        }
    }

    /// The entries of the first `j` long lists.
    #[inline(always)]
    pub(super) fn entries_before(self, j: usize) -> u64 {
        match j.checked_sub(1) {
            None => 0,
            Some(last) => self.get(last).expect("a long list of the line").entries,
        }
    }

    /// The bytes from the start of the record of long list `j` to the place of the line; 0 past
    /// the last one.
    #[inline(always)]
    pub(super) fn back(self, j: usize) -> u64 {
        self.get(j).map_or(0, |item| item.back)
    }

    /// Long list `j`.
    #[inline(always)]
    pub(super) fn long(self, j: usize) -> Long {
        let item = self.get(j).expect("a long list of the line");
        Long {
            degree: item.entries - self.entries_before(j),
            back: item.back,
            bytes: item.back - self.back(j + 1),
        }
    }
}

/// The lines and the table of an index: what the readers take the lists from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lines<'a> {
    lines: &'a [[u8; BYTES]],
    table: &'a [[u8; 4]],
}

/// The line and the place in it of node `v`.
#[inline(always)]
pub(super) fn split(v: u32) -> (usize, usize) {
    let v = usize_of(v);
    (v / LINE, v % LINE)
}

/// The panic of a reader that is asked for the list of a node that it does not have.
#[cold]
pub(super) fn outside(v: u32, nodes: Range<u32>) -> ! {
    panic!("node {v} outside {nodes:?}");
}

impl<'a> Lines<'a> {
    #[inline(always)]
    pub(super) fn line(self, l: usize) -> Line<'a> {
        Line(&self.lines[l])
    }

    /// The items of `line`, and what is after them.
    #[inline(always)]
    fn items_from(self, line: Line<'_>) -> Items<'a> {
        Items {
            units: &self.table[usize_of(line.first_unit())..],
            wide: line.is_wide(),
        }
    }

    /// The items of line `l`, which is not the last line.
    #[inline(always)]
    pub(super) fn items(self, l: usize) -> Items<'a> {
        let (line, next) = (self.line(l), self.line(l + 1));
        let mut items = self.items_from(line);
        items.units = &items.units[..usize_of(next.first_unit() - line.first_unit())];
        items
    }

    /// The entries of the lists before a node of `line`, when those in the line come to `before`.
    #[inline(always)]
    pub(super) fn entry(self, line: Line<'_>, before: Before) -> u64 {
        let short = line.entries() + u64::from(before.entries);
        if before.longs == 0 {
            return short;
        }
        short + self.items_from(line).entries_before(usize_of(before.longs))
    }

    /// The rules of `docs/spec/eg-adjacency.md` § 5 for line `l`, given where the data of the
    /// line before end. `Ok`: where its own end. A refusal is the rule and the lines that it reads.
    fn check(self, l: usize, at: u64) -> Result<u64, (Range<usize>, &'static str)> {
        let (own, with_next) = (l..l + 1, l..l + 2);
        let (line, next) = (self.line(l), self.line(l + 1));
        let codes = line.codes();
        if !codes.iter().fold(true, |ok, &c| ok & is_node_byte(c)) {
            return Err((own, "a node byte"));
        }
        let all = before(codes, LINE);
        // The units first: an item is read only when it is one of the line.
        let units = all.longs * if line.is_wide() { 4 } else { 1 };
        let end = line.first_unit().checked_add(units);
        if end != Some(next.first_unit()) || usize_of(next.first_unit()) > self.table.len() {
            return Err((with_next, "the items in the table"));
        }
        let items = self.items(l);
        let (mut sum, longs) = (0, usize_of(all.longs));
        for j in 0..longs {
            let (item, end) = (items.get(j).unwrap_or_default(), items.back(j + 1));
            let degree = item.entries.checked_sub(sum);
            let Some(d) = degree.filter(|&d| d > widen(SHORT) && u32::try_from(d).is_ok()) else {
                return Err((own, "the degree of a long list"));
            };
            let bytes = item.back.checked_sub(end);
            if !bytes.is_some_and(|b| (d.div_ceil(4) + d..=d.div_ceil(4) + 4 * d).contains(&b)) {
                return Err((own, "the length of a long list"));
            }
            sum = item.entries;
        }
        let ends = items
            .get(0)
            .zip(longs.checked_sub(1).and_then(|last| items.get(last)));
        if line.is_wide() != ends.is_some_and(|(first, last)| Item::are_wide(first, last)) {
            return Err((own, "the size of the items"));
        }
        if line.place().checked_sub(items.back(0)) != Some(at) {
            return Err((l.saturating_sub(1)..l + 1, "the place in the data"));
        }
        if next.entries() != line.entries() + u64::from(all.entries) + sum {
            return Err((with_next, "the entries"));
        }
        Ok(line.place() + u64::from(all.bytes))
    }
}

/// What the header says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    events: bool,
    nodes: u32,
    entries: u64,
    data_bytes: u64,
    /// Units of the table.
    units: u64,
}

impl Header {
    /// Lines of the index, the last one too.
    fn lines(self) -> usize {
        line_count(self.nodes)
    }

    /// Where the table starts.
    fn table(self) -> u64 {
        widen(BYTES) * (widen(self.lines()) + 1)
    }

    /// Reads the header of an index of `len` bytes.
    fn read(bytes: &[u8; BYTES], len: u64) -> Result<Self, FormatError> {
        if bytes[..8] != MAGIC {
            return Err(FormatError::BadMagic);
        }
        let version = u32_at(bytes, 8);
        if version != VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        let flags = u32_at(bytes, 12);
        if flags & !FLAG_EVENTS != 0 {
            return Err(FormatError::UnsupportedFlags(flags));
        }
        let nodes = u32::try_from(u64_at(bytes, 16))
            .map_err(|_| FormatError::Invalid("more than 2^32 - 1 nodes"))?;
        if bytes[48..] != [0; 16] {
            return Err(FormatError::Invalid("the end of the header is not zero"));
        }
        let header = Self {
            events: flags == FLAG_EVENTS,
            nodes,
            entries: u64_at(bytes, 24),
            data_bytes: u64_at(bytes, 32),
            units: u64_at(bytes, 40),
        };
        let table = header.units.checked_mul(4);
        let expected = table.and_then(|t| t.checked_add(header.table()));
        if expected != Some(len) {
            return Err(FormatError::Length {
                expected: expected.unwrap_or(u64::MAX),
                actual: len,
            });
        }
        Ok(header)
    }

    fn write(self) -> [u8; BYTES] {
        let mut out = [0; BYTES];
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        let flags = if self.events { FLAG_EVENTS } else { 0 };
        out[12..16].copy_from_slice(&flags.to_le_bytes());
        let words = [self.nodes.into(), self.entries, self.data_bytes, self.units];
        for (at, x) in (16..).step_by(8).zip(words) {
            out[at..at + 8].copy_from_slice(&x.to_le_bytes());
        }
        out
    }
}

/// Why [`AdjacencyIndex::open`] gave no index.
#[derive(Debug)]
pub enum IndexError {
    /// The source failed.
    Read(ReadError),
    /// The bytes break the format.
    Format(FormatError),
    /// The bytes keep the format, but do not have the hash of their section.
    Damaged,
    /// The budget or the allocator has no room for them.
    Memory(MemoryError),
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => e.fmt(f),
            Self::Format(e) => e.fmt(f),
            Self::Damaged => f.write_str("the adjacency index does not match its hash"),
            Self::Memory(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<ReadError> for IndexError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<FormatError> for IndexError {
    fn from(e: FormatError) -> Self {
        Self::Format(e)
    }
}

impl From<MemoryError> for IndexError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

/// The index of a compressed adjacency, in memory: everything but the lists.
///
/// It holds the bytes of the section, checked, and what holds them in the budget. It answers
/// degrees and entry offsets without the data, and tells where each list is.
#[derive(Debug)]
pub struct AdjacencyIndex {
    header: Header,
    bytes: Held<AlignedBuf>,
}

impl PartialEq for AdjacencyIndex {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for AdjacencyIndex {}

impl AdjacencyIndex {
    /// The index in the section `entry` of `source`. The bytes are read once into `memory`, and
    /// both the format and the hash of the section are checked on that copy: what another
    /// process writes to the file afterwards changes nothing.
    ///
    /// Everything that later calls rely on is checked here (`docs/spec/eg-adjacency.md` § 5), so
    /// that they cannot fail: each degree is one that its line can hold, and each list is inside
    /// the data. The lists are checked as they are read.
    ///
    /// # Errors
    ///
    /// An [`IndexError`]: the first problem found.
    pub fn open<S: ByteSource + ?Sized>(
        source: &S,
        entry: &Entry,
        memory: &Memory,
    ) -> Result<Self, IndexError> {
        let index = Self::load(entry.len, memory, |bytes| {
            source.read_at(entry.offset, bytes)
        })?;
        if blake3::hash(index.as_bytes()).as_bytes() != &entry.hash {
            return Err(IndexError::Damaged);
        }
        Ok(index)
    }

    /// Reads and checks the bytes of an index, without a budget.
    ///
    /// # Errors
    ///
    /// A [`FormatError`] naming the first problem found.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let copy = |out: &mut [u8]| {
            out.copy_from_slice(&bytes[..out.len()]);
            Ok::<_, IndexError>(())
        };
        Self::load(widen(bytes.len()), &Memory::unlimited(), copy).map_err(|e| match e {
            IndexError::Format(e) => e,
            _ => FormatError::Invalid("too large for this target"),
        })
    }

    /// The index of `len` bytes that `read` gives, from the first on: the header alone, then all
    /// of it into the memory that the header says it takes.
    fn load<E>(
        len: u64,
        memory: &Memory,
        read: impl Fn(&mut [u8]) -> Result<(), E>,
    ) -> Result<Self, IndexError>
    where
        IndexError: From<E>,
    {
        if len < widen(BYTES) {
            return Err(FormatError::Truncated.into());
        }
        let mut head = [0; BYTES];
        read(&mut head)?;
        let header = Header::read(&head, len)?;
        let (mut bytes, held) = buffer(len, memory)?;
        read(bytes.as_mut_slice())?;
        if bytes.as_slice()[..BYTES] != head {
            return Err(IndexError::Damaged);
        }
        let index = Self {
            header,
            bytes: Held::new(bytes, held),
        };
        index.check()?;
        Ok(index)
    }

    /// The index of these lines, the last one too, and items, which a writer made.
    pub(super) fn assemble<'b>(
        (events, nodes): (bool, u32),
        end: Start,
        lines: impl Iterator<Item = &'b [u8]>,
        table: impl Iterator<Item = &'b [u8]>,
        memory: &Memory,
    ) -> Result<Self, MemoryError> {
        let header = Header {
            events,
            nodes,
            entries: end.entries,
            data_bytes: end.place,
            units: end.unit,
        };
        let (mut bytes, held) = buffer(header.table() + 4 * end.unit, memory)?;
        let (head, mut rest) = bytes.as_mut_slice().split_at_mut(BYTES);
        head.copy_from_slice(&header.write());
        for part in lines.chain(table) {
            for part in part.chunks(COPY) {
                let out = rest
                    .split_off_mut(..part.len())
                    .expect("room for each part");
                out.copy_from_slice(part);
                par::worked(widen(part.len()));
            }
        }
        debug_assert!(rest.is_empty(), "the header says the length");
        let index = Self {
            header,
            bytes: Held::new(bytes, held),
        };
        debug_assert_eq!(index.check(), Ok(()), "a writer keeps the format");
        Ok(index)
    }

    /// The checks of the lines and of the table, in parallel; the first problem in the order of
    /// the nodes.
    fn check(&self) -> Result<(), FormatError> {
        let (lines, header) = (self.lines(), self.header);
        let last = header.lines() - 1;
        let end = lines.line(last);
        let start = |l: usize| {
            let line = lines.line(l);
            (line.entries(), line.first_unit())
        };
        let totals = (header.data_bytes, header.entries, header.units);
        if (end.place(), end.entries(), u64::from(end.first_unit())) != totals
            || end.is_wide()
            || end.codes() != &[0; LINE]
        {
            return Err(FormatError::Invalid("the last line"));
        }
        if start(0) != (0, 0) {
            return Err(self.refused(0..1, "the first line does not start at 0"));
        }
        let (end_line, end_node) = split(header.nodes);
        if end_node > 0
            && lines.line(end_line).codes()[end_node..]
                .iter()
                .any(|&c| c != 0)
        {
            return Err(self.refused(end_line..last, "a node byte past the last node"));
        }
        let parts = par::map_ranges(last, CHECK_GRAIN, |range| {
            // The data of the line before end after its short lists.
            let mut at = range.start.checked_sub(1).map_or(0, |l| {
                let line = lines.line(l);
                line.place() + u64::from(before(line.codes(), LINE).bytes)
            });
            for l in range {
                let checked = lines.check(l, at);
                at = checked.map_err(|(lines, what)| self.refused(lines, what))?;
            }
            Ok(at)
        });
        let mut data = 0;
        for part in parts {
            data = part?;
        }
        if data != header.data_bytes {
            let what = "the lists do not end where the data does";
            return Err(self.refused(last.saturating_sub(1)..last, what));
        }
        Ok(())
    }

    /// The refusal of `lines`.
    fn refused(&self, lines: Range<usize>, what: &'static str) -> FormatError {
        let nodes = self.header.nodes;
        let node = |l: usize| u32::try_from(l * LINE).map_or(nodes, |v| v.min(nodes));
        FormatError::Nodes {
            first: node(lines.start),
            end: node(lines.end),
            what,
        }
    }

    pub(super) fn lines(&self) -> Lines<'_> {
        let (head, table) = self
            .bytes
            .as_slice()
            .split_at(to_usize(self.header.table()));
        Lines {
            lines: &head.as_chunks().0[1..],
            table: table.as_chunks().0,
        }
    }

    /// The bytes of the section.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// Whether the adjacency has a `.events` section (flag bit 1): some pair has more
    /// than one stored event.
    #[must_use]
    pub fn has_events(&self) -> bool {
        self.header.events
    }

    /// Number of nodes (lists).
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.header.nodes
    }

    /// Number of adjacency entries (the sum of the degrees).
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.header.entries
    }

    /// Length in bytes of the data part.
    #[must_use]
    pub fn data_bytes(&self) -> u64 {
        self.header.data_bytes
    }

    /// Degree of `v`.
    ///
    /// # Panics
    ///
    /// If `v` is not below [`nodes`](Self::nodes).
    #[must_use]
    #[inline]
    pub fn degree(&self, v: NodeId) -> u32 {
        if v.get() >= self.nodes() {
            outside(v.get(), 0..self.nodes());
        }
        let (l, i) = split(v.get());
        // The header is as long as a line, and the node bytes are the end of one.
        let code = self.bytes.as_slice()[(l + 2) * BYTES - LINE + i];
        if code == LONG {
            return self.long_degree(l, i);
        }
        u32::from(code >> 2)
    }

    /// The degree of the long list of node `i` of line `l`.
    fn long_degree(&self, l: usize, i: usize) -> u32 {
        let lines = self.lines();
        let longs = before(lines.line(l).codes(), i).longs;
        u32::try_from(lines.items(l).long(usize_of(longs)).degree).expect("checked at open")
    }

    /// The degrees of `nodes`, in order.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within `0..nodes()`.
    pub fn degrees(&self, nodes: Range<u32>) -> impl Iterator<Item = u32> + '_ {
        self.assert_within(&nodes);
        let lines = self.lines();
        let (first, last) = (split(nodes.start), split(nodes.end));
        (first.0..=last.0).flat_map(move |l| {
            let from = if l == first.0 { first.1 } else { 0 };
            let to = if l == last.0 { last.1 } else { LINE };
            let codes = &lines.line(l).codes()[..to];
            let mut longs = codes[..from].iter().filter(|&&c| c == LONG).count();
            codes[from..].iter().map(move |&c| {
                if c != LONG {
                    return u32::try_from(entries(c)).expect("a short list");
                }
                longs += 1;
                let degree = lines.items(l).long(longs - 1).degree;
                u32::try_from(degree).expect("checked at open")
            })
        })
    }

    /// Number of entries before the list of `v`, for `v` in `0..=nodes` (`nodes` gives
    /// [`entries`](Self::entries)). Per-pair columns are indexed by it; per-event
    /// columns by the event offset of [`AdjacencyEvents`](crate::adjacency::AdjacencyEvents),
    /// which is the same when the adjacency has no `.events` section.
    ///
    /// # Panics
    ///
    /// If `v` is above [`nodes`](Self::nodes).
    #[must_use]
    pub fn entry_offset(&self, v: NodeId) -> EdgeOffset {
        self.assert_within(&(v.get()..self.nodes()));
        let (l, i) = split(v.get());
        let line = self.lines().line(l);
        EdgeOffset::new(self.lines().entry(line, before(line.codes(), i)))
    }

    /// The bytes of the data part that hold the lists of `nodes`, with nothing else than the
    /// other short lists of the line of `nodes.start`: the records and the short lists up to the
    /// last record, then the short lists of the last line. The second is empty when it would
    /// follow the first at once.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within `0..nodes()`.
    #[must_use]
    pub fn data_ranges(&self, nodes: Range<u32>) -> [Range<u64>; 2] {
        self.assert_within(&nodes);
        if nodes.is_empty() {
            return [0..0, 0..0];
        }
        let lines = self.lines();
        // Of the lists of a line from node `i` on, where the records and the short lists start.
        let starts = |l: usize, i: usize| {
            let (line, items) = (lines.line(l), lines.items(l));
            let before = before(line.codes(), i);
            let records = line.place() - items.back(usize_of(before.longs));
            (records, line.place() + u64::from(before.bytes))
        };
        let ((first, i), (last, j)) = (split(nodes.start), split(nodes.end - 1));
        let place = lines.line(last).place();
        let ((record, short), (records_end, shorts_end)) = (starts(first, i), starts(last, j + 1));
        let (records, shorts) = if first == last {
            (record..records_end, short..shorts_end)
        } else {
            // The short lists of the first line before `i` lie between its records and what
            // comes after.
            let start = if record < lines.line(first).place() {
                record
            } else {
                short
            };
            (start..records_end, place..shorts_end)
        };
        if records.is_empty() {
            [shorts, 0..0]
        } else if shorts.is_empty() {
            [records, 0..0]
        } else if records.end == shorts.start {
            [records.start..shorts.end, 0..0]
        } else {
            [records, shorts]
        }
    }

    /// The end of a batch from `nodes.start` on: it closes before the list that would take it
    /// past `max_entries` entries, at [`BATCH_NODES`] nodes or at `nodes.end`; the first list is
    /// always in it, whatever its length.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within `0..nodes()`.
    #[must_use]
    pub fn batch_end(&self, nodes: Range<u32>, max_entries: u64) -> u32 {
        self.batch(nodes, max_entries).0
    }

    /// [`batch_end`](Self::batch_end), with the entry offsets where the batch starts and ends.
    #[inline]
    pub(super) fn batch(&self, nodes: Range<u32>, max_entries: u64) -> (u32, Range<u64>) {
        let from = self.entry_offset(NodeId::new(nodes.start)).get();
        let end = nodes.end.min(nodes.start.saturating_add(BATCH_NODES));
        let limit = from.saturating_add(max_entries);
        // Whole lines, then the lists of the line where it closes.
        let lines = self.lines();
        let (first, last) = (split(nodes.start).0, split(end).0);
        let mut l = first;
        while l < last && lines.line(l + 1).entries() <= limit {
            l += 1;
        }
        let (mut v, mut entry) = (nodes.start, from);
        if l > first {
            (v, entry) = (
                u32::try_from(l * LINE).expect("a node"),
                lines.line(l).entries(),
            );
        }
        for d in self.degrees(v..end.min(v.saturating_add(LINE_NODES))) {
            if entry + u64::from(d) > limit && v > nodes.start {
                break;
            }
            entry += u64::from(d);
            v += 1;
        }
        (v, from..entry)
    }

    /// Bytes this index holds in memory.
    #[must_use]
    pub fn heap_bytes(&self) -> u64 {
        heap_bytes(widen(self.bytes.len()))
    }

    fn assert_within(&self, nodes: &Range<u32>) {
        assert!(
            nodes.start <= nodes.end && nodes.end <= self.nodes(),
            "nodes {nodes:?} outside 0..{}",
            self.nodes()
        );
    }
}

/// What an index of `len` bytes holds in memory: it starts at a multiple of the pages.
const fn heap_bytes(len: u64) -> u64 {
    len + widen(SEGMENT_ALIGN) - 1
}

/// `len` zeros for an index, and what holds them in `memory`.
fn buffer(len: u64, memory: &Memory) -> Result<(AlignedBuf, Reservation), MemoryError> {
    let bytes = heap_bytes(len);
    let held = memory.reserve(PURPOSE, MemoryKind::Anonymous, bytes)?;
    let failed = MemoryError::AllocationFailed {
        purpose: PURPOSE,
        bytes,
    };
    let Ok(len) = usize::try_from(len) else {
        return Err(failed);
    };
    let bytes = AlignedBuf::try_zeroed_in(len, memory.pages().allocator()).map_err(|_| failed)?;
    Ok((bytes, held))
}

/// The most bytes that the index of `nodes` lists of `entries` entries in all holds in memory.
///
/// A long list has 16 entries or more and takes 4 bytes of table, or 16 in a wide line; a wide
/// line has long lists of 2^16 entries or bytes, so of 15,262 entries at least (a record takes
/// at most 4 + 5/17 bytes an entry, § 5 of the specification).
#[must_use]
pub fn index_bytes_bound(nodes: u64, entries: u64) -> u64 {
    let lines = nodes.div_ceil(widen(LINE)) + 2;
    heap_bytes(lines * widen(BYTES) + 4 * units_bound(nodes, entries))
}

/// The most bytes of the two [`data_ranges`](AdjacencyIndex::data_ranges) of consecutive nodes
/// whose lists have `entries` entries in all: of their lists, and of the short lists before them
/// in the line where they start, which can lie between their records and the next.
#[must_use]
pub fn window_bytes_bound(entries: u64) -> u64 {
    list_bytes_bound(entries).saturating_add(widen((LINE - 1) * SHORT * size_of::<u32>()))
}

/// The lines of an index of `nodes` nodes, the last one too.
pub(super) fn line_count(nodes: u32) -> usize {
    usize_of(nodes).div_ceil(LINE) + 1
}

/// The most units of 4 bytes that the table of `nodes` lists of `entries` entries in all has
/// ([`index_bytes_bound`]).
pub(super) fn units_bound(nodes: u64, entries: u64) -> u64 {
    let longs = nodes.min(entries / (widen(SHORT) + 1));
    let in_wide = longs.min((entries / 15_262).saturating_mul(widen(LINE)));
    longs + 3 * in_wide
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line says each start up to the limits of the format, and none past one of them.
    #[test]
    fn a_line_holds_its_start_up_to_the_limits() {
        let most = Start {
            place: (1 << 48) - 1,
            entries: (1 << 47) - 1,
            unit: u32::MAX.into(),
        };
        for wide in [false, true] {
            let bytes = line(most, wide, &[LONG; LINE]).expect("the limits");
            let read = Line(&bytes);
            let start = (read.place(), read.entries(), read.first_unit());
            assert_eq!(start, (most.place, most.entries, u32::MAX));
            assert_eq!((read.is_wide(), read.codes()), (wide, &[LONG; LINE]));
        }
        let past = |change: fn(&mut Start)| {
            let mut start = most;
            change(&mut start);
            line(start, false, &[0; LINE])
        };
        assert_eq!(past(|s| s.place += 1), None);
        assert_eq!(past(|s| s.entries += 1), None);
        assert_eq!(past(|s| s.unit += 1), None);
    }
}
