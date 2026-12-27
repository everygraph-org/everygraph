// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading: single lists, batches of lists, the whole graph.

use std::iter::Peekable;
use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{NodeId, Reservation, index as to_usize, par, usize_of, widen};

use super::batch::{Batch, Head, SLACK};
use super::index::{AdjacencyIndex, BATCH_ENTRIES, Line, Lines, split};
use super::short::{Before, LINE, LONG, entries};
use crate::adjacency::simd::{Kernel, Scalar, with_kernel};
use crate::adjacency::svb::Corrupt;
use crate::adjacency::{DecodeError, Decoder, FormatError, ListError};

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
/// Every list decoded whole is checked: a short list strictly increases, and the record of a
/// longer one ends where the index says. A damaged or hostile file can still hold lists that
/// name targets `>= nodes()`, and records that do not increase. Code that indexes arrays with
/// decoded targets checks them first.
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
    decoder: Decoder,
}

/// Where a list is, and what the index says of it.
#[derive(Clone, Copy, Debug)]
struct Found<'a> {
    node: u32,
    entry: u64,
    form: Form,
    /// From its first byte on.
    bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
enum Form {
    /// The node byte.
    Short(u8),
    /// The degree, and the bytes of the record.
    Long(usize, u64),
}

impl Found<'_> {
    #[inline(always)]
    fn degree(self) -> usize {
        self.kept(usize::MAX)
    }

    /// Entries that a read of its first `prefix` entries gives: all of a short list.
    #[inline(always)]
    fn kept(self, prefix: usize) -> usize {
        match self.form {
            Form::Short(code) => entries(code),
            Form::Long(degree, _) => degree.min(prefix),
        }
    }

    /// Decodes its first `kept` entries, checked if they are all.
    #[inline(always)]
    fn read<K: Kernel>(self, kernel: K, kept: usize, out: &mut [u32]) -> Result<(), DecodeError> {
        let read = match self.form {
            Form::Short(code) => {
                kernel
                    .shorts(&[code], self.node, self.bytes, 0, out, &mut [0])
                    .rises
            }
            Form::Long(..) if kept == 0 => true,
            Form::Long(degree, bytes) => kernel
                .record(self.bytes, self.node, degree, kept, out)
                .is_ok_and(|used| kept < degree || widen(used) == bytes),
        };
        if read {
            Ok(())
        } else {
            Err(corrupt(self.node))
        }
    }
}

fn corrupt(v: u32) -> DecodeError {
    DecodeError {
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

    /// The list of `v`.
    #[inline(always)]
    fn find<K: Kernel>(&self, kernel: K, v: u32) -> Found<'a> {
        assert!(
            (self.first..self.end).contains(&v),
            "node {v} outside {:?}",
            self.first..self.end
        );
        let (l, i) = split(v);
        let line = self.lines.line(l);
        let codes = line.codes();
        let (code, before) = (codes[i], kernel.before(codes, i));
        let (form, bytes) = if code == LONG {
            let long = self.lines.items(l).long(usize_of(before.longs));
            let form = Form::Long(to_usize(long.degree), long.bytes);
            (form, self.data.from(line.place() - long.back))
        } else {
            (Form::Short(code), self.shorts(l, line, before.bytes))
        };
        let entry = self.lines.entry(l, before);
        Found {
            node: v,
            entry,
            form,
            bytes,
        }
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
            let found = self.find(kernel, v.get());
            let kept = found.kept(k);
            if buf.len() < kept + SLACK {
                grow_held(buf, kept + SLACK, held)?;
            }
            found.read(kernel, kept, buf)?;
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
        let end = self.index.batch_end(nodes.clone(), widen(max_entries));
        let nodes = nodes.start..end;
        let at = |v: u32| self.index.entry_offset(NodeId::new(v)).get();
        batch.first = nodes.start;
        batch.entry = at(nodes.start);
        batch.grow(to_usize(at(end) - batch.entry));
        // It never writes a place twice: `resize` writes only what is new.
        batch.ends.resize(nodes.len(), 0);
        self.copy(nodes, 0, &mut batch.targets, &mut batch.ends)
            .inspect_err(|_| batch.clear())?;
        Ok(end)
    }

    /// Decodes the list of `v` into `batch`, replacing what it held: as
    /// [`decode_nodes`](Self::decode_nodes) with `v` alone, for a reader of lists here and there.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] when the list is corrupt; the batch is then empty.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes), or the list does not fit in memory on this
    /// target.
    pub fn decode_list(&self, v: NodeId, batch: &mut Batch) -> Result<(), DecodeError> {
        with_kernel!(self.decoder, |kernel| {
            batch.clear();
            let found = self.find(kernel, v.get());
            let degree = found.degree();
            batch.grow(degree);
            found.read(kernel, degree, &mut batch.targets)?;
            (batch.first, batch.entry) = (v.get(), found.entry);
            batch.ends.push(widen(degree));
            Ok(())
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
                let found = self.find(Scalar, v);
                found.read(Scalar, found.degree(), out).err()
            });
            bad.unwrap_or(DecodeError {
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

    /// Decodes the lists of the nodes that `nodes` gives, in any order, into `batch`, replacing
    /// what it held: of a long list only its first `prefix` entries. It stops before the node
    /// whose list would take the batch past `max_entries` entries, which `nodes` still gives; the
    /// first list is always in it. The lists of nodes that `nodes` leaves out are not read.
    ///
    /// A reader that needs only some lists decodes many of them before the work on them, so that
    /// the cache misses of one do not wait for the work on another; a reader that needs only the
    /// start of each does not decode the rest (bottom-up BFS skips the nodes it reached and stops
    /// at the first parent). A prefix is not checked against the end of the record, so a damaged
    /// byte after it goes unseen. On damaged input, a prefix may also read past its own record,
    /// but never past the bytes that this adjacency holds.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] at the first list that is corrupt; the batch is then empty.
    ///
    /// # Panics
    ///
    /// If `nodes` gives a node outside [`nodes`](Self::nodes), if `prefix` is 0, or if the batch
    /// does not fit in memory on this target.
    pub fn decode_picked<I: Iterator<Item = u32>>(
        &self,
        nodes: &mut Peekable<I>,
        prefix: usize,
        max_entries: usize,
        batch: &mut Batch,
    ) -> Result<(), DecodeError> {
        assert!(prefix > 0, "a prefix of no entry");
        batch.clear();
        let picked = with_kernel!(self.decoder, |kernel| {
            while let Some(&v) = nodes.peek() {
                if !self.add(kernel, v, prefix, max_entries, batch)? {
                    break;
                }
                nodes.next();
            }
            Ok(())
        });
        picked.inspect_err(|_| batch.clear())
    }

    /// Adds the list of `v` to the lists picked, unless it is not the first and does not fit:
    /// whether it did.
    #[inline(always)]
    fn add<K: Kernel>(
        &self,
        kernel: K,
        v: u32,
        prefix: usize,
        max_entries: usize,
        batch: &mut Batch,
    ) -> Result<bool, DecodeError> {
        let found = self.find(kernel, v);
        let (start, kept) = (
            batch.ends.last().map_or(0, |&e| to_usize(e)),
            found.kept(prefix),
        );
        if start + kept > max_entries && !batch.is_empty() {
            return Ok(false);
        }
        batch.grow(start + kept);
        found.read(kernel, kept, &mut batch.targets[start..])?;
        batch.ends.push(widen(start + kept));
        batch.heads.push(Head {
            node: v,
            degree: u32::try_from(found.degree()).expect("a degree"),
            entry: found.entry,
        });
        Ok(true)
    }

    /// The length that [`decode_nodes`](Self::decode_nodes) with these arguments makes the
    /// buffer of a batch, at most: the first list or `max_entries` entries, and the decoders'
    /// slack. For [`Batch::reserve`].
    ///
    /// # Panics
    ///
    /// If `nodes` is not a range within `0..nodes()`.
    #[must_use]
    pub fn batch_entries(&self, nodes: Range<u32>, max_entries: usize) -> usize {
        if nodes.is_empty() {
            return 0;
        }
        let at = |v: u32| self.index.entry_offset(NodeId::new(v)).get();
        let all = to_usize(at(nodes.end) - at(nodes.start));
        let first = usize_of(self.index.degree(NodeId::new(nodes.start)));
        Batch::entries_for(max_entries.max(first).min(all))
    }

    /// Entries `from..to` of the list of `v`, decoded into `batch` as its one list,
    /// without the entries before or after them: the later pieces of a list that a
    /// reader decodes until it has what it needs. `prev` is entry `from − 1` as an
    /// earlier decode returned it; `from` is a multiple of four with `4 ≤ from < to`, and
    /// `to` is at most the degree. A part that ends the list is checked to end where the
    /// index says.
    ///
    /// A wrong `prev` gives wrong targets. A part that does not end the list is not checked
    /// against the record's end: on damaged input it may read past the record, but never past the
    /// bytes this adjacency holds.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] when the list of `v` is corrupt where it was read; the batch is
    /// then empty.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of [`nodes`](Self::nodes), or `from` and `to` are not as
    /// above.
    pub fn decode_part(
        &self,
        v: NodeId,
        (from, prev): (usize, u32),
        to: usize,
        batch: &mut Batch,
    ) -> Result<(), DecodeError> {
        batch.clear();
        let found = with_kernel!(self.decoder, |kernel| {
            let found = self.find(kernel, v.get());
            let d = found.degree();
            assert!(
                from.is_multiple_of(4) && 4 <= from && from < to && to <= d,
                "entries {from}..{to} of a list of {d}"
            );
            match found.form {
                Form::Short(_) => {
                    batch.grow(d);
                    found.read(kernel, d, &mut batch.targets)?;
                    batch.targets.copy_within(from..to, 0);
                }
                Form::Long(_, bytes) => {
                    batch.grow(to - from);
                    let used = kernel
                        .resume(found.bytes, d, (from, prev), to, &mut batch.targets)
                        .map_err(|Corrupt| corrupt(v.get()))?;
                    if to == d && widen(used) != bytes {
                        return Err(corrupt(v.get()));
                    }
                }
            }
            Ok(found)
        })?;
        batch.ends.push(widen(to - from));
        batch.heads.push(Head {
            node: v.get(),
            degree: u32::try_from(found.degree()).expect("a degree"),
            entry: found.entry + widen(from),
        });
        Ok(())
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
            let part = v..self.index.batch_end(v..nodes.end, BATCH_ENTRIES);
            let base = at(part.start);
            let taken = to_usize(at(part.end) - base);
            v = part.end;
            let ends = ends.split_off_mut(..part.len()).expect("one for each");
            let targets = targets.split_off_mut(..taken).expect("the entries");
            parts.push((part, base, targets, ends, Ok(())));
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
