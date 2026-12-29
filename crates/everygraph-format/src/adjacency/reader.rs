// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading: single lists, batches of lists, the whole graph.

use std::hint::black_box;
use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{NodeId, Reservation, index as to_usize, par, usize_of, widen};

use super::batch::{Batch, Head, List, SLACK};
use super::index::{AdjacencyIndex, BATCH_ENTRIES, Line, Lines, Long, outside, split};
use super::short::{Before, LINE, LONG, SHORT, entries, width};
use super::simd::{Kernel, Scalar, with_kernel};
use super::svb::Corrupt;
use super::{DataPart, DecodeError, Decoder, FormatError, ListError};
use crate::container::blocks::Checks;

/// Lists that [`Adjacency::decode_picked`] reads ahead together. The processor waits for about
/// this many cache lines at once: 12 to 32 take the same time, 8 more (exploratory).
const AHEAD: usize = 16;
/// Bytes of a cache line.
const CACHE_LINE: u64 = 64;
/// An adjacency of fewer bytes is not read ahead: it is in the caches of its processor already.
const CACHED: u64 = 1 << 19;

/// A run of bytes of the data part.
#[derive(Clone, Copy, Debug)]
struct Bytes<'a> {
    bytes: &'a [u8],
    /// The offset of the first in the data part.
    base: u64,
}

impl<'a> Bytes<'a> {
    /// The bytes from offset `at` of the data part on; none when `at` is before the first (an
    /// empty list can be there) or past the last.
    #[inline(always)]
    fn from(self, at: u64) -> &'a [u8] {
        let at = usize::try_from(at.wrapping_sub(self.base)).unwrap_or(usize::MAX);
        self.bytes.get(at..).unwrap_or(&[])
    }
}

/// A compressed adjacency: its index and its data part, in memory (a heap buffer or a
/// memory map). Cheap to create and to copy; every method takes `&self`, so one value
/// can be shared by many threads.
///
/// A [`window`](Self::window) holds the lists of a range of nodes only, for a data
/// part that is read piece by piece.
///
/// # Untrusted input
///
/// The bytes of a [`DataPart`] of a graph file are checked before they are decoded, each block
/// once: a list is one that was written, or an error. Then every read is checked: a short list
/// strictly increases; a longer one ends where the index says, and a read of a part of it stops
/// before that. So the bytes that follow a list never change what a read of it gives. A damaged
/// or hostile file can still hold lists that name targets `>= nodes()`, and records that do not
/// increase. Code that indexes arrays with decoded targets checks them first.
#[derive(Clone, Copy, Debug)]
pub struct Adjacency<'a> {
    index: &'a AdjacencyIndex,
    lines: Lines<'a>,
    /// The nodes whose lists `data` and `apart` hold: `first..end`.
    first: u32,
    end: u32,
    data: Bytes<'a>,
    /// The short lists of line `apart.0`, when `data` does not hold them.
    apart: (usize, Bytes<'a>),
    /// What `data` is checked against, when it is a whole data part.
    checks: Option<Checks<'a>>,
    decoder: Decoder,
}

/// Where the bytes of a list are, and how to read them.
#[derive(Clone, Copy, Debug)]
struct Place<'a> {
    /// From the first byte of the list on.
    bytes: &'a [u8],
    /// Where the first byte is in the data part.
    at: u64,
    /// The bytes of the record, of a long list.
    record: u64,
    /// Entries that a read of it gives.
    kept: u32,
    /// The node byte.
    code: u8,
}

impl Place<'_> {
    /// Of an empty list, for an array that is filled later.
    const NONE: Self = Self {
        bytes: &[],
        at: 0,
        record: 0,
        kept: 0,
        code: 0,
    };

    /// The bytes of the list in the data part.
    #[inline(always)]
    fn range(&self) -> Range<u64> {
        let len = match self.code {
            LONG => self.record,
            code => widen(entries(code) * width(code)),
        };
        self.at..self.at + len
    }

    /// Decodes the entries that are kept, of the list of `head`, checked as [`Adjacency`] says.
    #[inline(always)]
    fn read<K: Kernel>(self, kernel: K, head: &Head, out: &mut [u32]) -> Result<(), DecodeError> {
        let (degree, kept) = (usize_of(head.degree), usize_of(self.kept));
        let read = if self.code != LONG {
            kernel.short(self.code, head.node, self.bytes, out)
        } else if kept == 0 {
            true
        } else {
            kernel
                .record(self.bytes, head.node, degree, kept, out)
                .is_ok_and(|used| ends_well(used, self.record, kept == degree))
        };
        if read {
            Ok(())
        } else {
            Err(corrupt(head.node))
        }
    }
}

/// Whether a read that took `used` of the `bytes` of a record stayed in it, and took them all when
/// it went on `to_end`.
#[inline(always)]
fn ends_well(used: usize, bytes: u64, to_end: bool) -> bool {
    let used = widen(used);
    used == bytes || (used < bytes && !to_end)
}

fn corrupt(v: u32) -> DecodeError {
    DecodeError::Corrupt {
        first: v,
        end: v + 1,
    }
}

impl<'a> Adjacency<'a> {
    /// Pairs an index with its data part, using [`Decoder::best`].
    ///
    /// # Errors
    ///
    /// [`FormatError::Length`] when `data` is not as long as the index says.
    pub fn new(index: &'a AdjacencyIndex, data: &'a [u8]) -> Result<Self, FormatError> {
        let actual = widen(data.len());
        if actual != index.data_bytes() {
            return Err(FormatError::Length {
                expected: index.data_bytes(),
                actual,
            });
        }
        Self::window(index, 0..index.nodes(), [data, &[]])
    }

    /// Pairs an index with its data part, whose bytes are in memory, as [`new`](Self::new). The
    /// blocks of the lists are checked as they are read.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new); [`FormatError::Invalid`] when the bytes are not in memory.
    pub fn of(index: &'a AdjacencyIndex, data: DataPart<'a>) -> Result<Self, FormatError> {
        let bytes = data
            .bytes()
            .ok_or(FormatError::Invalid("the data part is not in memory"))?;
        Ok(Self {
            checks: data.checks(),
            ..Self::new(index, bytes)?
        })
    }

    /// The lists of `nodes` alone, from the bytes of the two
    /// [`data_ranges`](AdjacencyIndex::data_ranges) of `nodes`: each slice starts at the start of
    /// its range, and may go on after its end. Only nodes of the window may be decoded.
    ///
    /// # Errors
    ///
    /// [`FormatError::Length`] when a slice is shorter than its range.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within `0..nodes()`.
    pub fn window(
        index: &'a AdjacencyIndex,
        nodes: Range<u32>,
        data: [&'a [u8]; 2],
    ) -> Result<Self, FormatError> {
        let ranges = index.data_ranges(nodes.clone());
        for (range, bytes) in ranges.iter().zip(data) {
            let (expected, actual) = (range.end - range.start, widen(bytes.len()));
            if actual < expected {
                return Err(FormatError::Length { expected, actual });
            }
        }
        let [data, apart] = std::array::from_fn(|r| Bytes {
            bytes: data[r],
            base: ranges[r].start,
        });
        let last = match ranges[1].is_empty() {
            true => usize::MAX,
            false => split(nodes.end - 1).0,
        };
        Ok(Self {
            index,
            lines: index.lines(),
            first: nodes.start,
            end: nodes.end,
            data,
            apart: (last, apart),
            checks: None,
            decoder: Decoder::best(),
        })
    }

    /// The same adjacency read with another decoder.
    #[must_use]
    pub fn with_decoder(self, decoder: Decoder) -> Self {
        Self { decoder, ..self }
    }

    /// The nodes whose lists can be decoded: all of them, or those of a
    /// [`window`](Self::window).
    #[must_use]
    pub fn nodes(&self) -> Range<u32> {
        self.first..self.end
    }

    /// The decoder in use.
    #[must_use]
    pub fn decoder(&self) -> Decoder {
        self.decoder
    }

    /// The index.
    #[must_use]
    pub fn index(&self) -> &'a AdjacencyIndex {
        self.index
    }

    /// The bytes of the short lists of line `l` from its byte `at` on.
    #[inline(always)]
    fn shorts(&self, l: usize, line: Line<'_>, at: u32) -> &'a [u8] {
        let run = if l == self.apart.0 {
            self.apart.1
        } else {
            self.data
        };
        run.from(line.place() + u64::from(at))
    }

    /// What checks the blocks, while one of them was not checked.
    #[inline(always)]
    fn unchecked(&self) -> Option<&Checks<'a>> {
        (self.checks.as_ref()).filter(|checks| !checks.blocks.is_done())
    }

    /// Checks the blocks of `place`.
    #[inline(always)]
    fn check(&self, place: &Place<'_>) -> Result<(), DecodeError> {
        match self.unchecked() {
            Some(checks) => checks.check_lists(self.data.base, self.data.bytes, place.range()),
            None => Ok(()),
        }
    }

    /// What the index says of the list of `v`, for a read of its first `prefix` entries.
    #[inline(always)]
    fn find<K: Kernel>(&self, kernel: K, v: u32, prefix: usize) -> (Head, Place<'a>) {
        if v < self.first || v >= self.end {
            outside(v, self.first..self.end);
        }
        let (l, i) = split(v);
        let line = self.lines.line(l);
        let codes = line.codes();
        let (code, before) = (codes[i], kernel.before(codes, i));
        let (degree, kept, record, at, bytes);
        if code == LONG {
            let long = self.long(l, before);
            degree = u32::try_from(long.degree).expect("checked at open");
            kept = u32::try_from(prefix).map_or(degree, |prefix| prefix.min(degree));
            (record, at) = (long.bytes, line.place() - long.back);
            bytes = self.data.from(at);
        } else {
            degree = u32::from(code >> 2);
            // All of it.
            kept = degree;
            (record, at) = (0, line.place() + u64::from(before.bytes));
            bytes = self.shorts(l, line, before.bytes);
        }
        let entry = self.lines.entry(line, before);
        let head = Head {
            node: v,
            degree,
            entry,
        };
        let place = Place {
            bytes,
            at,
            record,
            kept,
            code,
        };
        (head, place)
    }

    /// The long list of line `l` that has these lists `before` it. Not inline, so that the short
    /// lists, which are most of the lists, have the registers.
    #[inline(never)]
    fn long(&self, l: usize, before: Before) -> Long {
        self.lines.items(l).long(usize_of(before.longs))
    }

    /// The neighbours of `v`, decoded into `buf`, whose memory `held` holds: `buf`
    /// grows as needed, with `held`, and is never shrunk, so reusing it costs nothing.
    ///
    /// # Errors
    ///
    /// [`ListError::Decode`] when the list of `v` is corrupt; [`ListError::Budget`] or
    /// [`ListError::OutOfMemory`] when `buf` has to grow beyond what the budget of `held`
    /// or the allocator gives.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes).
    pub fn neighbors<'b>(
        &self,
        v: NodeId,
        buf: &'b mut Vec<u32>,
        held: &mut Reservation,
    ) -> Result<&'b [u32], ListError> {
        self.neighbors_prefix(v, usize::MAX, buf, held)
    }

    /// The first `k` neighbours of `v` (all of them if it has fewer), decoded into
    /// `buf` as by [`neighbors`](Self::neighbors), without decoding the rest of a long
    /// list. The degree is [`AdjacencyIndex::degree`].
    ///
    /// # Errors
    ///
    /// As [`neighbors`](Self::neighbors), where the list of `v` was read.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes).
    pub fn neighbors_prefix<'b>(
        &self,
        v: NodeId,
        k: usize,
        buf: &'b mut Vec<u32>,
        held: &mut Reservation,
    ) -> Result<&'b [u32], ListError> {
        let k = with_kernel!(self.decoder, |kernel| {
            let (head, place) = self.find(kernel, v.get(), k);
            let kept = usize_of(place.kept);
            if buf.len() < kept + SLACK {
                grow_held(buf, kept + SLACK, held)?;
            }
            self.check(&place)?;
            place.read(kernel, &head, buf)?;
            Ok::<_, ListError>(kept.min(k))
        })?;
        Ok(&buf[..k])
    }

    /// Decodes consecutive lists into `batch`, replacing what it held: from
    /// `nodes.start` up to [`batch_end`](AdjacencyIndex::batch_end) with `max_entries`. Returns
    /// the first node not decoded, where the next batch starts.
    ///
    /// This is how sequential access decodes: a batch at a time, before the work on it
    /// (ADR 0004, condition 2); batches of a few thousand entries stay in the L1 cache.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] at the first list that is corrupt; the batch is then empty.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within [`nodes`](Self::nodes), or the batch does not fit in
    /// memory on this target.
    pub fn decode_nodes(
        &self,
        nodes: Range<u32>,
        max_entries: usize,
        batch: &mut Batch,
    ) -> Result<u32, DecodeError> {
        self.assert_within(&nodes);
        batch.heads.clear();
        let (end, entries) = self.index.batch(nodes.clone(), widen(max_entries));
        let nodes = nodes.start..end;
        (batch.first, batch.entry) = (nodes.start, entries.start);
        batch.grow(to_usize(entries.end - entries.start));
        // It never writes a place twice: `resize` writes only what is new.
        batch.ends.resize(nodes.len(), 0);
        self.copy(nodes, 0, &mut batch.targets, &mut batch.ends)
            .inspect_err(|_| batch.clear())?;
        Ok(end)
    }

    /// Decodes the list of `v` into the buffer of `batch`, which is empty after it: for a reader of
    /// lists here and there.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] when the list is corrupt.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes), or the list does not fit in memory on this
    /// target.
    pub fn decode_list<'b>(
        &self,
        v: NodeId,
        batch: &'b mut Batch,
    ) -> Result<List<'b>, DecodeError> {
        with_kernel!(self.decoder, |kernel| {
            batch.clear();
            let (head, place) = self.find(kernel, v.get(), usize::MAX);
            self.check(&place)?;
            batch.grow(usize_of(head.degree));
            place.read(kernel, &head, &mut batch.targets)?;
            Ok(head.list(&batch.targets[..usize_of(head.degree)]))
        })
    }

    /// Decodes the lists of `nodes`, whole, one after the other into `out`, and where each ends,
    /// counted from `base`, into `ends`.
    fn copy(
        &self,
        nodes: Range<u32>,
        base: u64,
        out: &mut [u32],
        ends: &mut [u64],
    ) -> Result<(), DecodeError> {
        if let Some(checks) = self.unchecked() {
            for range in self.index.data_ranges(nodes.clone()) {
                checks.check_lists(self.data.base, self.data.bytes, range)?;
            }
        }
        let run = with_kernel!(self.decoder, |kernel| self.run(
            kernel,
            nodes.clone(),
            base,
            out,
            ends
        ));
        run.map_err(|Corrupt| {
            // The plain kernel reads the lists again, one by one, and names the first that is
            // corrupt. Without one, the bytes changed since.
            let bad = nodes.clone().find_map(|v| {
                let (head, place) = self.find(Scalar, v, usize::MAX);
                place.read(Scalar, &head, out).err()
            });
            bad.unwrap_or(DecodeError::Corrupt {
                first: nodes.start,
                end: nodes.end,
            })
        })
    }

    /// The loop of [`copy`](Self::copy). It tells that a list is corrupt, not which.
    #[inline(always)]
    fn run<K: Kernel>(
        &self,
        kernel: K,
        nodes: Range<u32>,
        base: u64,
        out: &mut [u32],
        ends: &mut [u64],
    ) -> Result<(), Corrupt> {
        assert_eq!(ends.len(), nodes.len(), "an end for each list");
        let (mut v, mut e, mut rise) = (nodes.start, 0, true);
        let mut ends = ends;
        while v < nodes.end {
            let (l, mut i) = split(v);
            let (line, items) = (self.lines.line(l), self.lines.items(l));
            let all = line.codes();
            let codes = &all[..LINE.min(i + usize_of(nodes.end - v))];
            let before = if i == 0 {
                Before::default()
            } else {
                kernel.before(all, i)
            };
            let mut long = usize_of(before.longs);
            let mut shorts = self.shorts(l, line, before.bytes);
            while let Some(&code) = codes.get(i) {
                let read = if code == LONG {
                    let list = items.long(long);
                    let d = to_usize(list.degree);
                    let record = self.data.from(line.place() - list.back);
                    let used = kernel.record(record, v, d, d, &mut out[e..])?;
                    if widen(used) != list.bytes {
                        return Err(Corrupt);
                    }
                    e += d;
                    ends[0] = base + widen(e);
                    long += 1;
                    1
                } else {
                    let base = base + widen(e);
                    let read = kernel.shorts(&codes[i..], v, shorts, base, &mut out[e..], ends);
                    e += read.entries;
                    shorts = &shorts[read.bytes..];
                    rise &= read.rises;
                    read.lists
                };
                i += read;
                v += u32::try_from(read).expect("the lists of a line");
                ends = &mut ends[read..];
            }
        }
        if rise { Ok(()) } else { Err(Corrupt) }
    }

    /// Decodes the lists of `nodes`, in any order, into `batch`, replacing what it held: of a
    /// long list only its first `prefix` entries. It stops before the node whose list would take
    /// the batch past `max_entries` entries, and returns how many it took: the first list is
    /// always in the batch. The lists of other nodes are not read.
    ///
    /// Lists here and there are a cache miss each, or two, that a loop over them meets one after
    /// the other: this one reads the lines of some nodes, then the first bytes of their lists,
    /// before it decodes any of them, so that the misses of all wait together. And a reader that
    /// needs only the start of each list does not decode the rest (bottom-up BFS stops at the
    /// first parent). A damaged byte after a prefix goes unseen, unless the prefix then passes the
    /// end of the record.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] at the first list that is corrupt; the batch is then empty.
    ///
    /// # Panics
    ///
    /// If `nodes` has a node outside [`nodes`](Self::nodes), if `prefix` is 0, or if the batch
    /// does not fit in memory on this target.
    pub fn decode_picked(
        &self,
        nodes: &[u32],
        prefix: usize,
        max_entries: usize,
        batch: &mut Batch,
    ) -> Result<usize, DecodeError> {
        assert!(prefix > 0, "a prefix of no entry");
        batch.clear();
        let bytes = widen(self.index.as_bytes().len()) + widen(self.data.bytes.len());
        let picked = with_kernel!(self.decoder, |kernel| {
            for group in nodes.chunks(AHEAD) {
                let far = bytes >= CACHED && self.are_far(group);
                if !self.pick(kernel, group, far, prefix, max_entries, batch)? {
                    break;
                }
            }
            Ok(batch.len())
        });
        picked.inspect_err(|_| batch.clear())
    }

    /// Whether the lines of `group`, or its lists, are more than a cache line from each other,
    /// about: closer ones the processor fetches on its own.
    #[inline(always)]
    fn are_far(&self, group: &[u32]) -> bool {
        let place = |v: u32| self.lines.line(split(v).0).place();
        let (first, last) = (group[0], group[group.len() - 1]);
        usize_of(last.wrapping_sub(first)) >= AHEAD * LINE
            || place(last).wrapping_sub(place(first)) >= widen(AHEAD) * CACHE_LINE
    }

    /// Adds the lists of `group` to the lists picked, up to the first that does not fit: whether
    /// all did. Reads their bytes ahead when they are `far`.
    #[inline(always)]
    fn pick<K: Kernel>(
        &self,
        kernel: K,
        group: &[u32],
        far: bool,
        prefix: usize,
        max_entries: usize,
        batch: &mut Batch,
    ) -> Result<bool, DecodeError> {
        if far {
            read_ahead(
                group
                    .iter()
                    .map(|&v| &self.lines.line(split(v).0).codes()[..]),
            );
        }
        let (first, start) = (batch.len(), batch.entries());
        batch.ends.resize(first + group.len(), 0);
        batch.heads.resize(first + group.len(), Head::NONE);
        let heads = batch.ends[first..]
            .iter_mut()
            .zip(&mut batch.heads[first..]);
        let mut places = [Place::NONE; AHEAD];
        let (mut end, mut taken) = (start, 0);
        for ((place, (last, head)), &v) in places.iter_mut().zip(heads).zip(group) {
            (*head, *place) = self.find(kernel, v, prefix);
            let next = end + usize_of(place.kept);
            if next > max_entries && first + taken > 0 {
                break;
            }
            (end, taken) = (next, taken + 1);
            *last = widen(end);
        }
        batch.ends.truncate(first + taken);
        batch.heads.truncate(first + taken);
        let places = &places[..taken];
        if far {
            read_ahead(places.iter().map(|place| place.bytes));
        }
        if let Some(checks) = self.unchecked() {
            let check = |range| checks.check_lists(self.data.base, self.data.bytes, range);
            let mut lists = places.iter().map(Place::range).filter(|r| !r.is_empty());
            if far {
                lists.try_for_each(check)?;
            } else if let Some(all) = lists.reduce(|a, b| a.start.min(b.start)..a.end.max(b.end)) {
                // They are near each other, in few blocks, and so is what lies between them.
                check(all)?;
            }
        }
        batch.grow(end);
        let mut out = &mut batch.targets[start..];
        for (place, head) in places.iter().zip(&batch.heads[first..]) {
            place.read(kernel, head, out)?;
            out = &mut out[usize_of(place.kept)..];
        }
        Ok(taken == group.len())
    }

    /// The length that [`decode_nodes`](Self::decode_nodes) from node `first` on, with a `prefix` of
    /// `usize::MAX`, or [`decode_picked`](Self::decode_picked) of nodes that start with it makes
    /// the buffer of a batch, at most: the first list or `max_entries` entries, and the decoders'
    /// slack. For [`Batch::reserve`].
    ///
    /// It looks at the byte of one node, and further only for a long list: readers ask before each
    /// batch.
    ///
    /// # Panics
    ///
    /// If `first` is not below the nodes of the index.
    #[must_use]
    #[inline]
    pub fn room_for(&self, first: u32, prefix: usize, max_entries: usize) -> usize {
        let (l, i) = split(first);
        let list = match self.lines.line(l).codes()[i] {
            LONG => usize_of(self.index.degree(NodeId::new(first))).min(prefix),
            _ => SHORT,
        };
        // A window can be of a graph with more entries than the target addresses.
        let all = usize::try_from(self.index.entries()).unwrap_or(usize::MAX);
        Batch::entries_for(list.max(max_entries).min(all))
    }

    /// As [`room_for`](Self::room_for), for [`decode_part`](Self::decode_part), and for
    /// the first `to` entries of one list: a short list is decoded whole.
    #[must_use]
    pub const fn part_entries(from: usize, to: usize) -> usize {
        let entries = to - from;
        Batch::entries_for(if entries < SHORT { SHORT } else { entries })
    }

    /// Entries `from..to` of the list of `v`, decoded into the buffer of `batch`, which is empty
    /// after it, without the entries before or after them: the later pieces of a list that a
    /// reader decodes until it has what it needs. `prev` is entry `from − 1` as an
    /// earlier decode returned it, which checked the blocks of the whole list; `from` is a
    /// multiple of four with `4 ≤ from < to`, and `to` is at most the degree. A wrong `prev` gives
    /// wrong targets.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] when the list of `v` is corrupt where it was read.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes), or `from` and `to` are not as
    /// above.
    pub fn decode_part<'b>(
        &self,
        v: NodeId,
        (from, prev): (usize, u32),
        to: usize,
        batch: &'b mut Batch,
    ) -> Result<&'b [u32], DecodeError> {
        with_kernel!(self.decoder, |kernel| {
            batch.clear();
            let (head, place) = self.find(kernel, v.get(), usize::MAX);
            let d = usize_of(head.degree);
            assert!(
                from.is_multiple_of(4) && 4 <= from && from < to && to <= d,
                "entries {from}..{to} of a list of {d}"
            );
            if place.code != LONG {
                batch.grow(d);
                place.read(kernel, &head, &mut batch.targets)?;
                return Ok(&batch.targets[from..to]);
            }
            batch.grow(to - from);
            let used = kernel
                .resume(place.bytes, d, (from, prev), to, &mut batch.targets)
                .map_err(|Corrupt| corrupt(v.get()))?;
            if !ends_well(used, place.record, to == d) {
                return Err(corrupt(v.get()));
            }
            Ok(&batch.targets[..to - from])
        })
    }

    /// Decodes the whole adjacency into a raw CSR: `offsets` (`nodes + 1` entries) and
    /// `targets` (`entries`), which the caller allocates (against its memory budget).
    ///
    /// # Errors
    ///
    /// As [`decode_lists`](Self::decode_lists).
    ///
    /// # Panics
    ///
    /// If the two slices do not have those lengths, or the adjacency is a
    /// [`window`](Self::window) of some of the nodes.
    pub fn decode_all(&self, offsets: &mut [u64], targets: &mut [u32]) -> Result<(), DecodeError> {
        let (first, ends) = offsets.split_first_mut().expect("nodes + 1 offsets");
        *first = 0;
        self.decode_lists(0..self.index.nodes(), ends, targets)
    }

    /// Decodes the lists of `nodes` into `targets`, which holds exactly their entries, and the
    /// entry offset where each ends into `ends`: one part of a raw copy decoded part by part.
    /// Runs in parallel over batches of at most [`BATCH_ENTRIES`] entries.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] at the first list that is corrupt, in node order.
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within [`nodes`](Self::nodes), or `ends` or `targets` does not
    /// have the length of its lists.
    pub fn decode_lists(
        &self,
        nodes: Range<u32>,
        mut ends: &mut [u64],
        mut targets: &mut [u32],
    ) -> Result<(), DecodeError> {
        self.assert_within(&nodes);
        let at = |v: u32| self.index.entry_offset(NodeId::new(v)).get();
        assert_eq!(ends.len(), nodes.len(), "an end for each list");
        assert_eq!(
            widen(targets.len()),
            at(nodes.end) - at(nodes.start),
            "the targets of the lists"
        );
        let (mut parts, mut v) = (Vec::new(), nodes.start);
        while v < nodes.end {
            let (end, entries) = self.index.batch(v..nodes.end, BATCH_ENTRIES);
            let part = v..end;
            let taken = to_usize(entries.end - entries.start);
            v = end;
            let ends = ends.split_off_mut(..part.len()).expect("one for each");
            let targets = targets.split_off_mut(..taken).expect("the entries");
            parts.push((part, entries.start, targets, ends, Ok(())));
        }
        par::for_each_chunk_mut(&mut parts, NonZeroUsize::MIN, |_, chunk| {
            for (nodes, base, targets, ends, result) in chunk {
                *result = self.copy(nodes.clone(), *base, targets, ends);
            }
        });
        parts.into_iter().try_for_each(|part| part.4)
    }

    fn assert_within(&self, nodes: &Range<u32>) {
        assert!(
            self.first <= nodes.start && nodes.start <= nodes.end && nodes.end <= self.end,
            "nodes {nodes:?} outside {:?}",
            self.first..self.end
        );
    }
}

/// Reads the first byte of each run and its 64th, if there is one: they are in the one or two cache
/// lines that the first 64 bytes of a run take. A loop that does nothing else, so that the
/// processor waits for many of them at once.
#[inline(always)]
fn read_ahead<'b>(runs: impl Iterator<Item = &'b [u8]>) {
    let byte = |run: &[u8], at| run.get(at).copied().unwrap_or(0);
    // What the bytes are does not matter: `black_box` keeps the compiler from leaving them out.
    black_box(runs.fold(0, |all, run| all ^ byte(run, 0) ^ byte(run, 63)));
}

/// Makes `buf` `len` long, which it is not, within `held`, which holds its capacity. The old buffer is
/// freed before the new one is allocated, so the two are never live together: its contents
/// are decoded again. On an error `buf` is empty and `held` holds nothing.
#[cold]
fn grow_held(buf: &mut Vec<u32>, len: usize, held: &mut Reservation) -> Result<(), ListError> {
    *buf = Vec::new();
    let bytes = widen(len).saturating_mul(widen(size_of::<u32>()));
    let grown = held
        .try_resize(bytes)
        .map_err(ListError::Budget)
        .and_then(|()| {
            buf.try_reserve_exact(len)
                .map_err(|_| ListError::OutOfMemory { bytes })
        });
    if let Err(e) = grown {
        held.shrink(held.bytes());
        return Err(e);
    }
    buf.resize(len, 0);
    Ok(())
}
