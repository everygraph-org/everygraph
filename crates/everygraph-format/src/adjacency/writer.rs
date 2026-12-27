// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The one writer of an adjacency (`docs/spec/eg-adjacency.md` § 4): it takes the lists one by
//! one, gives the bytes of the data as they are known, and keeps the lines of the index.

use std::alloc::Allocator;

use everygraph_core::{
    Memory, MemoryError, MemoryKind, Reservation, SegVec, index as to_usize, usize_of, widen,
};

use super::index::{AdjacencyIndex, BYTES, Item, Start, line, line_count, moved, units_bound};
use super::short::{LINE, LINE_NODES, LONG, SHORT, append, width_of};
use super::{EncodeError, svb};

/// What the lines and the table are reserved as while they grow.
const PURPOSE: &str = "adjacency index being written";

/// Where the bytes of the data part go.
pub trait Output {
    /// Bytes put so far.
    fn len(&self) -> u64;
    /// Appends `bytes`.
    fn put(&mut self, bytes: &[u8]);
    /// Appends `count` zeros.
    fn zeros(&mut self, count: usize);
    /// Changes the byte `at`, which was put.
    fn set(&mut self, at: u64, byte: u8);

    /// Whether nothing was put yet.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// `put` and `zeros` grow the vector as a `Vec` grows: a caller that keeps within a budget gives
/// it the capacity of [`list_bytes_bound`] first.
impl<A: Allocator> Output for Vec<u8, A> {
    fn len(&self) -> u64 {
        widen(self.len())
    }

    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }

    fn zeros(&mut self, count: usize) {
        self.resize(self.len() + count, 0);
    }

    fn set(&mut self, at: u64, byte: u8) {
        self[to_usize(at)] = byte;
    }
}

/// Counts the bytes, and keeps none.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Count(u64);

impl Output for Count {
    fn len(&self) -> u64 {
        self.0
    }

    fn put(&mut self, bytes: &[u8]) {
        self.0 += widen(bytes.len());
    }

    fn zeros(&mut self, count: usize) {
        self.0 += widen(count);
    }

    fn set(&mut self, _: u64, _: u8) {}
}

/// A place of the size that [`Count`] counted.
#[derive(Debug)]
pub(super) struct Place<'a> {
    pub(super) bytes: &'a mut [u8],
    pub(super) len: usize,
}

impl Output for Place<'_> {
    fn len(&self) -> u64 {
        widen(self.len)
    }

    fn put(&mut self, bytes: &[u8]) {
        self.bytes[self.len..][..bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    fn zeros(&mut self, count: usize) {
        self.bytes[self.len..][..count].fill(0);
        self.len += count;
    }

    fn set(&mut self, at: u64, byte: u8) {
        self.bytes[to_usize(at)] = byte;
    }
}

/// The line that a writer is in: what it cannot write before the line ends.
#[derive(Debug)]
struct Open {
    codes: [u8; LINE],
    /// The bytes of its short lists.
    shorts: Vec<u8>,
    /// Of each long list, the entries up to and including it, and where its record starts.
    longs: Vec<(u64, u64)>,
    /// The entries of its lists.
    entries: u64,
}

/// The most bytes of the short lists of a line.
const SHORTS: usize = LINE * SHORT * size_of::<u32>();

/// What a writer holds beside its lines and its table: the two lines that it may keep, the one that
/// it is in and its `head`, and itself, as a build in parallel keeps one for each part.
const OPEN_BYTES: u64 =
    widen(2 * (SHORTS + LINE * size_of::<(u64, u64)>()) + size_of::<ListWriter>());

impl Open {
    /// An empty line, with room for any lists.
    fn new() -> Self {
        Self {
            codes: [0; LINE],
            shorts: Vec::with_capacity(SHORTS),
            longs: Vec::with_capacity(LINE),
            entries: 0,
        }
    }

    /// Empties it, for the next line.
    fn clear(&mut self) {
        self.codes = [0; LINE];
        self.shorts.clear();
        self.longs.clear();
        self.entries = 0;
    }

    fn long_entries(&self) -> u64 {
        self.longs.last().map_or(0, |&(entries, _)| entries)
    }

    /// Adds the lists of `later`, which come after these in the line and whose records are
    /// `shift` bytes further on than it says.
    fn join(&mut self, later: &Self, shift: u64) {
        for (code, &more) in self.codes.iter_mut().zip(&later.codes) {
            *code |= more;
        }
        self.shorts.extend_from_slice(&later.shorts);
        let entries = self.long_entries();
        let longs = later
            .longs
            .iter()
            .map(|&(e, start)| (entries + e, start + shift));
        self.longs.extend(longs);
        self.entries += later.entries;
    }
}

/// Writes an adjacency list by list, in node order. The bytes of the data go to an [`Output`] of
/// the caller; the writer keeps the lines and the table (1.4 bytes a node, and 4 bytes for each
/// long list or 16 in a wide line) and the line that it is in: the record of a long list goes out
/// at once. All that it keeps is reserved, as it grows or before ([`reserve`](Self::reserve)).
///
/// A build in parallel gives each part of the nodes a writer of its own, which may start and end
/// anywhere, and [`append`](Self::append)s each part to the one before it. The bytes are the same
/// however the lists are cut, and in whatever order the parts are joined.
///
/// ```
/// use everygraph_core::Memory;
/// use everygraph_format::adjacency::{Adjacency, ListWriter};
///
/// let mut data = Vec::new();
/// let mut writer = ListWriter::new(&Memory::unlimited(), 0)?;
/// for list in [vec![1, 2], vec![0], vec![0]] {
///     writer.push(list, &mut data)?;
/// }
/// let index = writer.finish(false, &mut data)?;
/// assert_eq!((index.nodes(), index.entries()), (3, 4));
/// assert!(Adjacency::new(&index, &data).is_ok());
/// # Ok::<(), everygraph_format::adjacency::EncodeError>(())
/// ```
#[derive(Debug)]
pub struct ListWriter {
    memory: Memory,
    /// The first node of the writer, and the node of the next list.
    first: u32,
    next: u32,
    /// Bytes given and entries, of its lists.
    data_bytes: u64,
    entries: u64,
    /// The end of the line where it starts, when it starts inside one and has passed it, and the
    /// bytes given until then: only [`append`](Self::append) can finish that line.
    head: Option<(Open, u64)>,
    lines: SegVec<[u8; 64]>,
    table: SegVec<[u8; 4]>,
    open: Open,
    /// Holds [`OPEN_BYTES`].
    held: Reservation,
}

impl ListWriter {
    /// A writer whose first list is the one of node `first`: 0, or the first node of a part.
    ///
    /// # Errors
    ///
    /// The budget has no room for the line that it is in.
    pub fn new(memory: &Memory, first: u32) -> Result<Self, MemoryError> {
        let held = memory.reserve(PURPOSE, MemoryKind::Anonymous, OPEN_BYTES)?;
        Ok(Self {
            memory: memory.clone(),
            first,
            next: first,
            data_bytes: 0,
            entries: 0,
            head: None,
            lines: SegVec::new(memory, PURPOSE),
            table: SegVec::new(memory, PURPOSE),
            open: Open::new(),
            held,
        })
    }

    /// Makes room for the lines and the table of `nodes` more lists of at most `entries` entries
    /// in all, without spare capacity, so that writing or appending them does not reserve.
    ///
    /// # Errors
    ///
    /// The budget or the allocator has no room for them.
    pub fn reserve(&mut self, nodes: u32, entries: u64) -> Result<(), MemoryError> {
        self.lines.try_reserve(line_count(nodes))?;
        // More units than the target addresses are refused as more than its memory.
        let units = usize::try_from(units_bound(nodes.into(), entries)).unwrap_or(usize::MAX);
        self.table.try_reserve(units)
    }

    /// Makes room for the lines and the table of all `parts`, which come after its lists in order.
    pub(super) fn reserve_for(&mut self, parts: &[Self]) -> Result<(), MemoryError> {
        let nodes = parts.last().map_or(0, |last| last.next - self.next);
        self.lines.try_reserve(line_count(nodes))?;
        self.table
            .try_reserve(parts.iter().map(|part| part.table.len()).sum())
    }

    /// What a new writer holds after [`reserve`](Self::reserve) with these arguments.
    #[must_use]
    pub fn bytes_for(nodes: u32, entries: u64) -> u64 {
        let lines = widen(line_count(nodes)) * widen(BYTES);
        lines + 4 * units_bound(nodes.into(), entries) + OPEN_BYTES
    }

    /// Writes the list of the next node, strictly increasing, and returns its length.
    ///
    /// # Errors
    ///
    /// [`EncodeError::NotIncreasing`]; [`EncodeError::Offsets`] past what the format holds (a
    /// list of 2^32 entries, 2^32 − 1 nodes, 2^48 bytes of data); [`EncodeError::Budget`] or
    /// [`EncodeError::OutOfMemory`] when the lines do not fit. After an error the writer and
    /// `out` are of no use.
    pub fn push<I>(&mut self, list: I, out: &mut impl Output) -> Result<u32, EncodeError>
    where
        I: IntoIterator<Item = u32>,
        I::IntoIter: ExactSizeIterator,
    {
        let list = list.into_iter();
        let degree = u32::try_from(list.len())
            .map_err(|_| EncodeError::Offsets("a list has 2^32 entries or more"))?;
        let v = self.next;
        let node = |_| EncodeError::NotIncreasing { node: v };
        self.next = v
            .checked_add(1)
            .ok_or(EncodeError::Offsets("more than 2^32 - 1 nodes"))?;
        let code = if usize_of(degree) > SHORT {
            let entries = self.open.long_entries() + u64::from(degree);
            self.open.longs.push((entries, self.data_bytes));
            let before = out.len();
            svb::append(v, list, out).map_err(node)?;
            self.data_bytes += out.len() - before;
            LONG
        } else {
            let mut short = [0; SHORT];
            let short = &mut short[..usize_of(degree)];
            short.iter_mut().zip(list).for_each(|(x, entry)| *x = entry);
            append(v, short, &mut self.open.shorts).map_err(node)?
        };
        self.open.codes[usize_of(v % LINE_NODES)] = code;
        self.open.entries += u64::from(degree);
        self.entries += u64::from(degree);
        if self.next.is_multiple_of(LINE_NODES) {
            self.close(v, out)?;
        }
        Ok(degree)
    }

    /// Ends the line of node `v`, whose records were given: gives its short lists, which come
    /// next in the data. A line that starts before the writer does is kept as its `head`, and
    /// gives none.
    fn close(&mut self, v: u32, out: &mut impl Output) -> Result<(), EncodeError> {
        if !self.first.is_multiple_of(LINE_NODES) && self.first / LINE_NODES == v / LINE_NODES {
            let head = std::mem::replace(&mut self.open, Open::new());
            self.head = Some((head, self.data_bytes));
            return Ok(());
        }
        let open = &mut self.open;
        let start = Start {
            place: self.data_bytes,
            entries: self.entries - open.entries,
            unit: widen(self.table.len()),
        };
        let item = |&(entries, record): &(u64, u64)| Item {
            entries,
            back: start.place - record,
        };
        let ends = open.longs.first().zip(open.longs.last());
        let wide = ends.is_some_and(|(first, last)| Item::are_wide(item(first), item(last)));
        self.lines
            .try_push(line(start, wide, &open.codes).ok_or(TOO_LARGE)?)?;
        for long in &open.longs {
            let (units, count) = item(long).units(wide);
            self.table.try_extend_from_slice(&units[..count])?;
        }
        out.put(&open.shorts);
        self.data_bytes += widen(open.shorts.len());
        open.clear();
        Ok(())
    }

    /// Adds the lists of `part`, the writer of the nodes after these, and gives its bytes of the
    /// data, `data`, to `put`, with the short lists of the line that both hold where they go.
    ///
    /// # Errors
    ///
    /// As [`push`](Self::push), and those of `put`.
    ///
    /// # Panics
    ///
    /// If `part` does not start at the next node, or `data` does not have the length of what it
    /// gave.
    pub fn append<E: From<EncodeError>>(
        &mut self,
        part: Self,
        data: &[u8],
        mut put: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        assert_eq!(widen(data.len()), part.data_bytes, "the data of the part");
        let (mut from, seam) = (0, self.join(part)?);
        if let Some((at, shorts)) = seam {
            from = to_usize(at);
            put(&data[..from])?;
            put(&shorts)?;
        }
        put(&data[from..])
    }

    /// Adds the lists of `part`. The short lists of a line that it ends for this writer go into
    /// its data: which, and before what byte.
    pub(super) fn join(&mut self, part: Self) -> Result<Option<(u64, Vec<u8>)>, EncodeError> {
        assert_eq!(part.first, self.next, "a part starts at the next node");
        let entries = self.entries;
        let (mut seam, mut head_bytes) = (None, 0);
        if let Some((head, bytes)) = part.head {
            self.open.join(&head, self.data_bytes);
            self.data_bytes += bytes;
            self.entries += head.entries;
            let mut shorts = Vec::new();
            self.close(part.first, &mut shorts)?;
            (seam, head_bytes) = (Some((bytes, shorts)), bytes);
        }
        // What the starts of the part, which count from its first byte, list and item, grow by.
        let (bytes, unit) = (self.data_bytes - head_bytes, widen(self.table.len()));
        let move_on = |start: Start| Start {
            place: start.place + bytes,
            entries: start.entries + entries,
            unit: start.unit + unit,
        };
        for line in part.lines.iter() {
            let line = moved(line, move_on).ok_or(TOO_LARGE)?;
            self.lines.try_push(line)?;
        }
        for units in part.table.segments() {
            self.table.try_extend_from_slice(units)?;
        }
        self.open.join(&part.open, bytes);
        self.data_bytes = bytes + part.data_bytes;
        self.entries = entries + part.entries;
        self.next = part.next;
        Ok(seam)
    }

    /// Ends the line that the writer, which starts a line, is in, if it is in one: nothing comes
    /// after it.
    pub(super) fn end(&mut self, out: &mut impl Output) -> Result<(), EncodeError> {
        if !self.next.is_multiple_of(LINE_NODES) {
            self.close(self.next - 1, out)?;
        }
        Ok(())
    }

    /// Bytes of the data part so far, without the short lists of the line that the writer is in.
    #[must_use]
    pub fn data_bytes(&self) -> u64 {
        self.data_bytes
    }

    /// Entries so far.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// Lists so far.
    #[must_use]
    pub fn lists(&self) -> u32 {
        self.next - self.first
    }

    /// Bytes that it holds ([`bytes_for`](Self::bytes_for)).
    #[must_use]
    pub const fn reserved_bytes(&self) -> u64 {
        self.lines.reserved_bytes() + self.table.reserved_bytes() + self.held.bytes()
    }

    /// Gives the last bytes of the data, and makes the index, with flag bit 1 set when `events`
    /// (the adjacency has a `.events` section, [`encode_events`](crate::adjacency::encode_events)).
    /// The index is reserved beside what the writer holds, which is given back at the end.
    ///
    /// # Errors
    ///
    /// As [`push`](Self::push).
    ///
    /// # Panics
    ///
    /// If the writer did not start at node 0.
    pub fn finish(
        mut self,
        events: bool,
        out: &mut impl Output,
    ) -> Result<AdjacencyIndex, EncodeError> {
        assert_eq!(self.first, 0, "the writer of a part is appended to another");
        self.end(out)?;
        let end = Start {
            place: self.data_bytes,
            entries: self.entries,
            unit: widen(self.table.len()),
        };
        self.lines
            .try_push(line(end, false, &[0; LINE]).ok_or(TOO_LARGE)?)?;
        let (lines, table) = (self.lines.segments(), self.table.segments());
        let index = AdjacencyIndex::assemble(
            (events, self.next),
            end,
            lines.map(<[_]>::as_flattened),
            table.map(<[_]>::as_flattened),
            &self.memory,
        )?;
        Ok(index)
    }
}

const TOO_LARGE: EncodeError = EncodeError::Offsets(
    "the lists pass 2^48 bytes, 2^47 entries or 2^32 units of the table of the long ones",
);

/// The bytes that `list`, the list of node `v`, takes in the data part, or `None` if it does not
/// strictly increase.
#[must_use]
pub fn list_bytes(v: u32, list: &[u32]) -> Option<u64> {
    if list.len() <= SHORT {
        return Some(widen(list.len() * width_of(v, list).ok()?));
    }
    let mut count = Count::default();
    svb::append(v, list.iter().copied(), &mut count).ok()?;
    Some(count.len())
}

/// The most bytes that lists of `entries` entries in all take in the data part: a short list 4
/// for each entry, and a long one also its control bytes, at most 5 for 17 entries.
#[must_use]
pub fn list_bytes_bound(entries: u64) -> u64 {
    let control = entries / 17 * 5 + (entries % 17).div_ceil(4);
    entries.saturating_mul(4).saturating_add(control)
}
