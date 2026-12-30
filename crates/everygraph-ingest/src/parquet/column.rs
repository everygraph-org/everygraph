// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A column of a block, a step of rows at a time: the values of its pages decoded into the
//! buffers of a [`Column`], a value a row.
//!
//! Text stays where its page has it, moved together where the page has a length before each
//! value; the values of a dictionary are decoded once, and a step has their positions
//! ([`Keys::Coded`]). So a column holds a page, its dictionary and the values of a step, each
//! of a size that the headers of its pages declare ([`Column::bytes`]). Only
//! `DELTA_BYTE_ARRAY`, whose values begin as the one before, makes text that no page holds: a
//! step of it ends where the bytes of its buffer do. A UUID, of 16 bytes in its page, is written
//! out as its text: so it is the same node as in a text file.

use std::ops::Range;

use everygraph_core::{ByteSource, MemoryError, widen};

use super::meta::{Leaf, Logical, Physical};
use super::pages::{
    BYTE_STREAM_SPLIT, Cursor, DELTA_BINARY_PACKED, DELTA_BYTE_ARRAY, DELTA_LENGTH_BYTE_ARRAY,
    PLAIN, PageOf, Room, Start, indexed,
};
use super::values::{Hybrid, Run, bad_run};
use super::{ParquetError, invalid};
use crate::ids::{Key, Keys, UUID_TEXT, write_uuid};

/// The bytes of a step of text in `DELTA_BYTE_ARRAY`, or one value of more.
pub(super) const EXPANDED: usize = 1 << 20;

/// The steps that a page of `values` values and `bytes` bytes in `encoding` may end for its
/// bytes: each has a value, any two that follow each other have more than [`EXPANDED`] bytes, and
/// no value is longer than the page.
pub(super) fn pieces(encoding: i32, values: u64, bytes: u64) -> u64 {
    if encoding == DELTA_BYTE_ARRAY {
        values.min(2 * (values.saturating_mul(bytes) / widen(EXPANDED)))
    } else {
        0
    }
}

/// Makes room in `v` for `room` items in all.
pub(super) fn reserve<T>(v: &mut Vec<T>, room: usize) -> Result<(), ParquetError> {
    v.try_reserve_exact(room.saturating_sub(v.len()))
        .map_err(|_| {
            ParquetError::Memory(MemoryError::AllocationFailed {
                purpose: "parquet pages",
                bytes: widen(room).saturating_mul(widen(size_of::<T>())),
            })
        })
}

/// One value of a row.
#[derive(Clone, Copy, Debug)]
pub(super) enum Cell<'a> {
    Int(i64),
    Unsigned(u64),
    Float(f32),
    Double(f64),
    /// The three little-endian words of an `INT96`.
    Int96([u32; 3]),
    Bytes(&'a [u8]),
}

impl<'a> Cell<'a> {
    /// The value as an identifier.
    pub(super) fn key(self) -> Key<'a> {
        match self {
            Self::Int(v) => Key::Int(v),
            Self::Unsigned(v) => Key::UInt(v),
            Self::Bytes(v) => Key::Bytes(v),
            Self::Float(_) | Self::Double(_) | Self::Int96(_) => {
                unreachable!("no identifier is of this type")
            }
        }
    }
}

/// Values of one type, a null as any value.
#[derive(Debug)]
enum Values {
    Int(Vec<i64>),
    Unsigned(Vec<u64>),
    Float(Vec<f32>),
    Double(Vec<f64>),
    Int96(Vec<[u32; 3]>),
    /// Where the first one starts, and where each one ends, in bytes held apart.
    Bytes(usize, Vec<usize>),
}

/// What of a type is held in the same [`Values`]: files whose columns differ in it are not one
/// table.
pub(super) fn held_alike(a: Leaf, b: Leaf) -> bool {
    std::mem::discriminant(&Values::of(a)) == std::mem::discriminant(&Values::of(b))
        && a.is_uuid() == b.is_uuid()
}

impl Values {
    /// None yet, of a column of `leaf`.
    fn of(leaf: Leaf) -> Self {
        match leaf.physical {
            Physical::Int32 | Physical::Int64 if leaf.logical == Logical::Unsigned => {
                Self::Unsigned(Vec::new())
            }
            Physical::Int32 | Physical::Int64 => Self::Int(Vec::new()),
            Physical::Int96 => Self::Int96(Vec::new()),
            Physical::Float => Self::Float(Vec::new()),
            Physical::Double => Self::Double(Vec::new()),
            Physical::ByteArray | Physical::Fixed(_) => Self::Bytes(0, Vec::new()),
            Physical::Boolean => unreachable!("no role reads booleans"),
        }
    }

    /// The bytes that one takes.
    const fn width(&self) -> usize {
        match self {
            Self::Int(_) | Self::Unsigned(_) | Self::Double(_) | Self::Bytes(..) => 8,
            Self::Float(_) => 4,
            Self::Int96(_) => 12,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Int(v) => v.len(),
            Self::Unsigned(v) => v.len(),
            Self::Float(v) => v.len(),
            Self::Double(v) => v.len(),
            Self::Int96(v) => v.len(),
            Self::Bytes(_, v) => v.len(),
        }
    }

    fn reserve(&mut self, room: usize) -> Result<(), ParquetError> {
        match self {
            Self::Int(v) => reserve(v, room),
            Self::Unsigned(v) => reserve(v, room),
            Self::Float(v) => reserve(v, room),
            Self::Double(v) => reserve(v, room),
            Self::Int96(v) => reserve(v, room),
            Self::Bytes(_, v) => reserve(v, room),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Int(v) => v.clear(),
            Self::Unsigned(v) => v.clear(),
            Self::Float(v) => v.clear(),
            Self::Double(v) => v.clear(),
            Self::Int96(v) => v.clear(),
            Self::Bytes(first, v) => {
                *first = 0;
                v.clear();
            }
        }
    }

    /// Adds the numbers of type `physical` whose little-endian bytes `word` gives, one after
    /// the other.
    fn numbers<'p>(&mut self, physical: Physical, words: impl Iterator<Item = &'p [u8]>) {
        fn of<const N: usize>(word: &[u8]) -> [u8; N] {
            word.try_into().expect("a word of the width of its type")
        }
        match self {
            Self::Int(v) if physical == Physical::Int32 => {
                v.extend(words.map(|w| i64::from(i32::from_le_bytes(of(w)))));
            }
            Self::Int(v) => v.extend(words.map(|w| i64::from_le_bytes(of(w)))),
            Self::Unsigned(v) if physical == Physical::Int32 => {
                v.extend(words.map(|w| u64::from(u32::from_le_bytes(of(w)))));
            }
            Self::Unsigned(v) => v.extend(words.map(|w| u64::from_le_bytes(of(w)))),
            Self::Float(v) => v.extend(words.map(|w| f32::from_le_bytes(of(w)))),
            Self::Double(v) => v.extend(words.map(|w| f64::from_le_bytes(of(w)))),
            Self::Int96(v) => {
                v.extend(words.map(|w| [0, 4, 8].map(|at| u32::from_le_bytes(of(&w[at..at + 4])))));
            }
            Self::Bytes(..) => unreachable!("bytes are no numbers"),
        }
    }

    /// Value `at`, whose bytes, if it is one of these, are in `bytes`.
    fn cell<'b>(&self, at: usize, bytes: &'b [u8]) -> Cell<'b> {
        match self {
            Self::Int(v) => Cell::Int(v[at]),
            Self::Unsigned(v) => Cell::Unsigned(v[at]),
            Self::Float(v) => Cell::Float(v[at]),
            Self::Double(v) => Cell::Double(v[at]),
            Self::Int96(v) => Cell::Int96(v[at]),
            Self::Bytes(first, ends) => {
                Cell::Bytes(&bytes[at.checked_sub(1).map_or(*first, |at| ends[at])..ends[at]])
            }
        }
    }

    /// Whether each of the values `rows`, if they are bytes, which are in `bytes`, is UTF-8.
    fn are_utf8(&self, rows: Range<usize>, bytes: &[u8]) -> bool {
        let Self::Bytes(first, ends) = self else {
            return true;
        };
        let mut start = rows.start.checked_sub(1).map_or(*first, |at| ends[at]);
        let ends = &ends[rows];
        // They lie one after the other.
        let end = ends.last().map_or(start, |&end| end);
        bytes[start..end].is_ascii()
            || ends.iter().all(|&end| {
                let value = &bytes[std::mem::replace(&mut start, end)..end];
                std::str::from_utf8(value).is_ok()
            })
    }

    /// Writes these UUIDs, whose bytes are in `bytes`, out in `text`, and makes them those.
    fn write_uuids(&mut self, bytes: &[u8], text: &mut Vec<u8>) {
        let Self::Bytes(first, ends) = self else {
            unreachable!("UUIDs are bytes")
        };
        text.clear();
        let mut start = std::mem::take(first);
        for end in ends {
            write_uuid(&bytes[start..*end], text);
            start = std::mem::replace(end, text.len());
        }
    }

    /// The values of `rows`, an identifier each.
    fn keys<'b>(&'b self, rows: Range<usize>, bytes: &'b [u8]) -> Keys<'b> {
        match self {
            Self::Int(v) => Keys::Int(&v[rows]),
            Self::Unsigned(v) => Keys::UInt(&v[rows]),
            Self::Bytes(first, ends) => Keys::Bytes {
                bytes,
                first: rows.start.checked_sub(1).map_or(*first, |at| ends[at]),
                ends: &ends[rows],
            },
            Self::Float(_) | Self::Double(_) | Self::Int96(_) => {
                unreachable!("no identifier is of this type")
            }
        }
    }
}

/// Spreads the values of `v`, one for each row that `nulls` has none in, over all the rows.
fn spread<T: Copy + Default>(v: &mut Vec<T>, nulls: &[bool]) {
    let mut left = v.len();
    v.resize(nulls.len(), T::default());
    for (row, null) in nulls.iter().enumerate().rev() {
        if left == row + 1 {
            return;
        }
        if !null {
            left -= 1;
            v[row] = v[left];
        }
    }
}

/// How the values left in a page are encoded, and where they are in it.
#[derive(Clone, Copy, Debug)]
enum Encoded {
    /// End to end, those of text with a length before each; the next one is at this byte.
    Plain(usize),
    /// Byte `b` of value `i` at `start + b × stride + i`; the next value is `next`.
    Split {
        start: usize,
        stride: usize,
        next: usize,
    },
    Deltas(Run),
    /// The lengths of values that lie end to end from `at` on.
    Lengths {
        lengths: Run,
        at: usize,
    },
    /// How much of the value before each one begins with, and the length of the rest, which
    /// lie end to end from `at` on.
    Prefixed {
        prefixes: Run,
        suffixes: Run,
        at: usize,
        /// Whether the last value read is the first of the next step: this one had no room.
        kept: bool,
    },
    /// Positions in the dictionary.
    Indices(Hybrid),
}

/// The buffers of a column, made once and kept from block to block, and its place in the
/// current one.
#[derive(Debug)]
pub(super) struct Column {
    leaf: Leaf,
    room: Room,
    /// Rows of a step.
    step: usize,
    cursor: Cursor,
    page: Vec<u8>,
    encoded: Encoded,
    /// The levels of the rows of the page that are not in `nulls`.
    levels: Hybrid,
    /// The rows of the page that are not in the step or before it.
    page_rows: usize,
    /// The dictionary, once the block needs it: its bytes, its values, whether one is empty, and
    /// whether each is UTF-8.
    dictionary: Vec<u8>,
    entries: Values,
    empty_entry: bool,
    utf8_entries: bool,
    has_entries: bool,
    /// The step: its values, or their positions in the dictionary where it is `coded`.
    values: Values,
    codes: Vec<u32>,
    coded: bool,
    /// The bytes of text that no page holds, and its last value.
    expanded: Vec<u8>,
    previous: Vec<u8>,
    /// The text of the UUIDs of the step, and of those of the dictionary.
    uuids: Vec<u8>,
    uuid_entries: Vec<u8>,
    /// Which rows are null, of an optional column: those of the step, then more of the page.
    nulls: Vec<bool>,
    /// The rows of the step, and those already given.
    rows: usize,
    given: usize,
}

impl Column {
    pub(super) fn new(leaf: Leaf, room: Room, step: usize) -> Self {
        Self {
            leaf,
            room,
            step,
            cursor: Cursor::new(leaf, room),
            page: Vec::new(),
            encoded: Encoded::Plain(0),
            levels: Hybrid::default(),
            page_rows: 0,
            dictionary: Vec::new(),
            entries: Values::of(leaf),
            empty_entry: false,
            utf8_entries: true,
            has_entries: false,
            values: Values::of(leaf),
            codes: Vec::new(),
            coded: false,
            expanded: Vec::new(),
            previous: Vec::new(),
            uuids: Vec::new(),
            uuid_entries: Vec::new(),
            nulls: Vec::new(),
            rows: 0,
            given: 0,
        }
    }

    /// The bytes that text of no page takes: a step of `DELTA_BYTE_ARRAY` and its last value,
    /// or the values of a page of `BYTE_STREAM_SPLIT`.
    fn expanded_room(room: Room, leaf: Leaf) -> (usize, usize) {
        if room.uses(DELTA_BYTE_ARRAY) {
            (room.page.max(EXPANDED), room.page)
        } else if room.uses(BYTE_STREAM_SPLIT) && matches!(Values::of(leaf), Values::Bytes(..)) {
            (room.page, 0)
        } else {
            (0, 0)
        }
    }

    /// The bytes that a column of `leaf` in `room` holds, `step` rows at a time.
    pub(super) fn bytes(leaf: Leaf, room: Room, step: usize) -> u64 {
        let width = widen(Values::of(leaf).width());
        let (expanded, previous) = Self::expanded_room(room, leaf);
        // A null takes a byte, whatever file has the column optional.
        let row = width + 1 + if room.entries > 0 { 4 } else { 0 };
        let uuids = if leaf.is_uuid() {
            step.saturating_add(room.entries)
        } else {
            0
        };
        [
            widen(step).saturating_mul(row),
            widen(room.entries).saturating_mul(width),
            widen(expanded),
            widen(previous),
            widen(uuids).saturating_mul(widen(UUID_TEXT)),
        ]
        .into_iter()
        .fold(room.bytes(), u64::saturating_add)
    }

    /// Goes to the first row of a block, at `start` of a chunk in `source`.
    pub(super) fn go_to<S: ByteSource>(
        &mut self,
        source: &S,
        start: Start,
    ) -> Result<(), ParquetError> {
        self.leaf = start.leaf;
        let (expanded, previous) = Self::expanded_room(self.room, self.leaf);
        reserve(&mut self.page, self.room.page)?;
        reserve(&mut self.dictionary, self.room.dictionary)?;
        reserve(&mut self.expanded, expanded)?;
        reserve(&mut self.previous, previous)?;
        if self.leaf.is_uuid() {
            reserve(&mut self.uuids, self.step * UUID_TEXT)?;
            reserve(&mut self.uuid_entries, self.room.entries * UUID_TEXT)?;
        }
        self.entries.reserve(self.room.entries)?;
        self.values.reserve(self.step)?;
        if self.room.entries > 0 {
            reserve(&mut self.codes, self.step)?;
        }
        if self.leaf.optional {
            reserve(&mut self.nulls, self.step)?;
        }
        self.nulls.clear();
        (self.page_rows, self.rows, self.given) = (0, 0, 0);
        self.has_entries = false;
        self.cursor.go_to(start)?;
        if start.skip() > 0 {
            self.skip(source, start.skip())?;
        }
        Ok(())
    }

    /// Goes past the first `rows` rows of the next page, and not past its last.
    fn skip<S: ByteSource>(&mut self, source: &S, rows: u64) -> Result<(), ParquetError> {
        let page = self.cursor.next(source, &mut self.page)?;
        self.open(source, page)?;
        let left = usize::try_from(rows).ok();
        self.page_rows = (left.and_then(|rows| self.page_rows.checked_sub(rows)))
            .filter(|&left| left > 0)
            .ok_or(ParquetError::Changed)?;
        let mut values = rows;
        if self.leaf.optional {
            values = 0;
            let rows = usize::try_from(rows).map_err(|_| ParquetError::Changed)?;
            self.levels.take(&self.page, rows, |level, run| {
                values += u64::from(level) * widen(run);
                Ok(())
            })?;
        }
        match &mut self.encoded {
            Encoded::Indices(indices) => return indices.pass(&self.page, values),
            Encoded::Prefixed { .. } => {
                return (0..values).try_for_each(|_| self.next_prefixed());
            }
            _ => {}
        }
        while values > 0 {
            let n = usize::try_from(values).map_or(self.step, |left| left.min(self.step));
            self.values.clear();
            self.decode(n)?;
            values -= widen(n);
        }
        Ok(())
    }

    /// The rows of the step that are not given yet.
    pub(super) fn ready(&self) -> usize {
        self.rows - self.given
    }

    /// Gives the next `rows` rows: they are the rows from [`given`](Self::given) on until then.
    pub(super) fn give(&mut self, rows: usize) {
        self.given += rows;
    }

    /// The next `rows` rows, in the step.
    fn next_rows(&self, rows: usize) -> Range<usize> {
        self.given..self.given + rows
    }

    /// Decodes the next step, all of the one before being given: at most `most` rows, which
    /// are no more than a step has.
    pub(super) fn fill<S: ByteSource>(
        &mut self,
        source: &S,
        most: usize,
    ) -> Result<(), ParquetError> {
        if self.leaf.optional {
            self.nulls.drain(..self.rows);
        }
        (self.rows, self.given) = (0, 0);
        if self.page_rows == 0 {
            let page = self.cursor.next(source, &mut self.page)?;
            self.open(source, page)?;
        }
        let mut rows = most.min(self.page_rows);
        let mut present = rows;
        if self.leaf.optional {
            let more = rows.saturating_sub(self.nulls.len());
            let nulls = &mut self.nulls;
            self.levels.take(&self.page, more, |level, run| {
                nulls.extend(std::iter::repeat_n(level == 0, run));
                Ok(())
            })?;
            present -= self.nulls[..rows].iter().filter(|&&null| null).count();
        }
        self.values.clear();
        self.codes.clear();
        let read = self.decode(present)?;
        if self.leaf.is_uuid() && !self.coded {
            let mut text = std::mem::take(&mut self.uuids);
            let mut values = std::mem::replace(&mut self.values, Values::Bytes(0, Vec::new()));
            values.write_uuids(self.decoded(), &mut text);
            (self.values, self.uuids) = (values, text);
        }
        if read < present {
            // The step ends before the row of the next value.
            let mut values = 0;
            let next = self.nulls.iter().position(|&null| {
                values += usize::from(!null);
                values > read
            });
            rows = if self.leaf.optional {
                next.unwrap_or(rows)
            } else {
                read
            };
        }
        if read < rows {
            self.spread(rows);
        }
        self.rows = rows;
        self.page_rows -= rows;
        if self.page_rows == 0 {
            self.close()?;
        }
        Ok(())
    }

    /// Starts to decode the page just read.
    fn open<S: ByteSource>(&mut self, source: &S, page: PageOf) -> Result<(), ParquetError> {
        let bytes = page.values..self.page.len();
        let (physical, values) = (self.leaf.physical, page.present);
        self.levels = Hybrid::new(page.levels.0..page.levels.1, 1);
        self.page_rows = page.rows as usize;
        self.coded = indexed(page.encoding);
        self.encoded = match page.encoding {
            encoding if indexed(encoding) => {
                if !self.has_entries {
                    self.read_dictionary(source)?;
                }
                Encoded::Indices(Hybrid::indices(&self.page, bytes)?)
            }
            PLAIN | BYTE_STREAM_SPLIT => {
                if physical != Physical::ByteArray {
                    let width = physical.plain_bytes().unwrap_or(0);
                    if width.checked_mul(values as usize) != Some(bytes.len()) {
                        return Err(invalid("a page's values do not fill it"));
                    }
                }
                if page.encoding == PLAIN {
                    Encoded::Plain(bytes.start)
                } else {
                    Encoded::Split {
                        start: bytes.start,
                        stride: values as usize,
                        next: 0,
                    }
                }
            }
            DELTA_BINARY_PACKED => {
                let width = if physical == Physical::Int32 { 32 } else { 64 };
                Encoded::Deltas(Run::new(&self.page, bytes, values, width)?)
            }
            DELTA_LENGTH_BYTE_ARRAY => {
                let lengths = Run::new(&self.page, bytes, values, 32)?;
                let at = lengths.passed(&self.page)?;
                Encoded::Lengths { lengths, at }
            }
            DELTA_BYTE_ARRAY => {
                let prefixes = Run::new(&self.page, bytes.clone(), values, 32)?;
                let at = prefixes.passed(&self.page)?;
                let suffixes = Run::new(&self.page, at..bytes.end, values, 32)?;
                let at = suffixes.passed(&self.page)?;
                self.previous.clear();
                Encoded::Prefixed {
                    prefixes,
                    suffixes,
                    at,
                    kept: false,
                }
            }
            _ => unreachable!("an encoding that the cursor checked"),
        };
        Ok(())
    }

    /// Whether the bytes of the page are used to the last once its values are read.
    fn close(&self) -> Result<(), ParquetError> {
        let end = self.page.len();
        match self.encoded {
            Encoded::Plain(at) if at != end => {
                Err(invalid("plain byte arrays do not fill their page"))
            }
            Encoded::Lengths { at, .. } | Encoded::Prefixed { at, .. } if at != end => {
                Err(bad_run())
            }
            _ => Ok(()),
        }
    }

    fn read_dictionary<S: ByteSource>(&mut self, source: &S) -> Result<(), ParquetError> {
        let count = self.cursor.dictionary(source, &mut self.dictionary)?;
        self.entries.clear();
        let end = plain(
            &mut self.entries,
            self.leaf.physical,
            &mut self.dictionary,
            0,
            0,
            count,
        )?;
        if self.leaf.physical == Physical::ByteArray && end != self.dictionary.len() {
            return Err(invalid("plain byte arrays do not fill their page"));
        }
        if self.leaf.is_uuid() {
            self.entries
                .write_uuids(&self.dictionary, &mut self.uuid_entries);
        }
        self.empty_entry = match &self.entries {
            Values::Bytes(first, ends) => {
                let starts = std::iter::once(first).chain(ends);
                starts.zip(ends).any(|(start, end)| start == end)
            }
            _ => false,
        };
        self.utf8_entries = (self.entries).are_utf8(0..self.entries.len(), self.entry_bytes());
        self.has_entries = true;
        Ok(())
    }

    /// Decodes the next `n` values of the page, or fewer where the bytes of a step end, and
    /// returns their number.
    fn decode(&mut self, n: usize) -> Result<usize, ParquetError> {
        let physical = self.leaf.physical;
        let page = &mut self.page;
        match &mut self.encoded {
            Encoded::Plain(at) => {
                // The values of the steps before are given: the text of this one goes over them.
                *at = plain(&mut self.values, physical, page, *at, *at, n)?;
            }
            Encoded::Split {
                start,
                stride,
                next,
            } => {
                let width = physical.plain_bytes().unwrap_or(0);
                let byte = |value: usize, b: usize| page[*start + b * *stride + value];
                if let Values::Bytes(_, ends) = &mut self.values {
                    self.expanded.clear();
                    for value in *next..*next + n {
                        self.expanded.extend((0..width).map(|b| byte(value, b)));
                        ends.push(self.expanded.len());
                    }
                } else {
                    let mut word = [0_u8; 12];
                    for value in *next..*next + n {
                        (0..width).for_each(|b| word[b] = byte(value, b));
                        (self.values).numbers(physical, std::iter::once(&word[..width]));
                    }
                }
                *next += n;
            }
            Encoded::Deltas(run) => {
                for _ in 0..n {
                    let value = run.next(page)?;
                    match &mut self.values {
                        Values::Int(v) => v.push(value),
                        Values::Unsigned(v) if physical == Physical::Int32 => {
                            v.push(value.cast_unsigned() & u64::from(u32::MAX));
                        }
                        Values::Unsigned(v) => v.push(value.cast_unsigned()),
                        _ => unreachable!("deltas are of integers"),
                    }
                }
            }
            Encoded::Lengths { lengths, at } => {
                let Values::Bytes(first, ends) = &mut self.values else {
                    unreachable!("lengths are of text")
                };
                *first = *at;
                for _ in 0..n {
                    *at = (at.checked_add(lengths.length(page)?))
                        .filter(|&end| end <= page.len())
                        .ok_or_else(bad_run)?;
                    ends.push(*at);
                }
            }
            Encoded::Prefixed { .. } => return self.decode_prefixed(n),
            Encoded::Indices(indices) => {
                let (codes, entries) = (&mut self.codes, self.entries.len());
                indices.take(page, n, |code, run| {
                    if code as usize >= entries {
                        return Err(invalid(
                            "a dictionary index is past the end of the dictionary",
                        ));
                    }
                    codes.extend(std::iter::repeat_n(code, run));
                    Ok(())
                })?;
            }
        }
        Ok(n)
    }

    /// [`decode`](Self::decode) of `DELTA_BYTE_ARRAY`.
    fn decode_prefixed(&mut self, n: usize) -> Result<usize, ParquetError> {
        self.expanded.clear();
        for read in 0..n {
            self.next_prefixed()?;
            let (Encoded::Prefixed { kept, .. }, Values::Bytes(_, ends)) =
                (&mut self.encoded, &mut self.values)
            else {
                unreachable!("called for these values")
            };
            let bytes = self.expanded.len() + self.previous.len();
            if read > 0 && bytes > self.room.page.max(EXPANDED) {
                *kept = true;
                return Ok(read);
            }
            self.expanded.extend_from_slice(&self.previous);
            ends.push(bytes);
        }
        Ok(n)
    }

    /// Makes `previous` the next value of a page of `DELTA_BYTE_ARRAY`: the bytes that it begins
    /// with are there.
    fn next_prefixed(&mut self) -> Result<(), ParquetError> {
        let Encoded::Prefixed {
            prefixes,
            suffixes,
            at,
            kept,
        } = &mut self.encoded
        else {
            unreachable!("called for these values")
        };
        if std::mem::take(kept) {
            return Ok(());
        }
        let page = &self.page;
        let (prefix, suffix) = (prefixes.length(page)?, suffixes.length(page)?);
        if prefix > self.previous.len() || suffix > page.len() - *at {
            return Err(bad_run());
        }
        // No more than the suffixes read, which are in the page.
        self.previous.truncate(prefix);
        self.previous.extend_from_slice(&page[*at..*at + suffix]);
        *at += suffix;
        if matches!(self.leaf.physical, Physical::Fixed(width) if width != self.previous.len()) {
            return Err(invalid("a value has not the length of its column"));
        }
        Ok(())
    }

    /// Gives each of the `rows` rows of the step that is null some value.
    fn spread(&mut self, rows: usize) {
        let nulls = &self.nulls[..rows];
        if self.coded {
            return spread(&mut self.codes, nulls);
        }
        match &mut self.values {
            Values::Int(v) => spread(v, nulls),
            Values::Unsigned(v) => spread(v, nulls),
            Values::Float(v) => spread(v, nulls),
            Values::Double(v) => spread(v, nulls),
            Values::Int96(v) => spread(v, nulls),
            Values::Bytes(first, ends) => {
                // A null is empty: it ends where the value before it does.
                let mut left = ends.len();
                ends.resize(nulls.len(), 0);
                for (row, null) in nulls.iter().enumerate().rev() {
                    ends[row] = left.checked_sub(1).map_or(*first, |at| ends[at]);
                    left -= usize::from(!null);
                }
            }
        }
    }

    /// The bytes that the text of the step is in.
    fn text(&self) -> &[u8] {
        if self.leaf.is_uuid() {
            return &self.uuids;
        }
        self.decoded()
    }

    /// The bytes that the values of the dictionary are in.
    fn entry_bytes(&self) -> &[u8] {
        if self.leaf.is_uuid() {
            return &self.uuid_entries;
        }
        &self.dictionary
    }

    /// The bytes of the values of the step, as their page has them.
    fn decoded(&self) -> &[u8] {
        match self.encoded {
            Encoded::Split { .. } | Encoded::Prefixed { .. } => &self.expanded,
            _ => &self.page,
        }
    }

    /// The bytes of the text of the step that its page does not have as they are.
    pub(super) fn made(&self) -> usize {
        match self.encoded {
            _ if self.leaf.is_uuid() => self.uuids.len(),
            Encoded::Split { .. } | Encoded::Prefixed { .. } => self.expanded.len(),
            _ => 0,
        }
    }

    /// Whether one of the next `rows` rows is null.
    pub(super) fn has_null(&self, rows: usize) -> bool {
        self.leaf.optional && self.nulls[self.next_rows(rows)].contains(&true)
    }

    /// Whether one of the next `rows` rows may hold empty text.
    pub(super) fn has_empty(&self, rows: usize) -> bool {
        match &self.values {
            _ if self.coded => self.empty_entry,
            Values::Bytes(first, ends) => {
                let Range { start, end } = self.next_rows(rows);
                let first = start.checked_sub(1).map_or(*first, |at| ends[at]);
                let starts = std::iter::once(&first).chain(&ends[start..end]);
                starts.zip(&ends[start..end]).any(|(a, b)| a == b)
            }
            _ => false,
        }
    }

    /// Whether the text of the next `rows` rows is UTF-8: `false` also where another value of
    /// their dictionary is not.
    pub(super) fn is_utf8(&self, rows: usize) -> bool {
        if self.coded {
            self.utf8_entries
        } else {
            self.values.are_utf8(self.next_rows(rows), self.text())
        }
    }

    /// The value of row `row` of the next ones, `None` for a null.
    pub(super) fn cell(&self, row: usize) -> Option<Cell<'_>> {
        let row = self.given + row;
        if self.leaf.optional && self.nulls[row] {
            return None;
        }
        Some(if self.coded {
            self.entries
                .cell(self.codes[row] as usize, self.entry_bytes())
        } else {
            self.values.cell(row, self.text())
        })
    }

    /// Calls `f` on the value of each of the next `rows` rows, `None` for a null: a loop for
    /// each type, so that what `f` does of a value is chosen once.
    #[inline]
    pub(super) fn each(&self, rows: usize, mut f: impl FnMut(Option<Cell<'_>>)) {
        let range = self.next_rows(rows);
        if !self.coded && !self.leaf.optional {
            match &self.values {
                Values::Int(v) => return v[range].iter().for_each(|&v| f(Some(Cell::Int(v)))),
                Values::Double(v) => {
                    return v[range].iter().for_each(|&v| f(Some(Cell::Double(v))));
                }
                _ => {}
            }
        }
        (0..rows).for_each(|row| f(self.cell(row)));
    }

    /// The values of the dictionary, where the step is coded by them.
    pub(super) fn dictionary(&self) -> Option<Keys<'_>> {
        (self.coded).then(|| self.entries.keys(0..self.entries.len(), self.entry_bytes()))
    }

    /// The next `rows` rows as identifiers; `dictionary` is [`dictionary`](Self::dictionary).
    pub(super) fn keys<'k>(&'k self, rows: usize, dictionary: Option<&'k Keys<'k>>) -> Keys<'k> {
        let rows = self.next_rows(rows);
        match dictionary {
            Some(values) => Keys::Coded {
                values,
                codes: &self.codes[rows],
            },
            None => self.values.keys(rows, self.text()),
        }
    }

    /// Moves the rows that `valid` keeps, of the next ones, to the front of these.
    pub(super) fn keep(&mut self, valid: &[bool]) {
        let start = self.given;
        if self.coded {
            return keep(&mut self.codes[start..], valid);
        }
        match &mut self.values {
            Values::Int(v) => keep(&mut v[start..], valid),
            Values::Unsigned(v) => keep(&mut v[start..], valid),
            Values::Float(_) | Values::Double(_) | Values::Int96(_) => {
                unreachable!("no identifier is of this type")
            }
            Values::Bytes(first, ends) => {
                let text = match self.encoded {
                    _ if self.leaf.is_uuid() => &mut self.uuids,
                    Encoded::Split { .. } | Encoded::Prefixed { .. } => &mut self.expanded,
                    _ => &mut self.page,
                };
                let mut from = start.checked_sub(1).map_or(*first, |at| ends[at]);
                let (mut to, mut row) = (from, start);
                for (at, &valid) in (start..).zip(valid) {
                    let value = from..ends[at];
                    from = value.end;
                    if valid {
                        let end = to + value.len();
                        text.copy_within(value, to);
                        to = end;
                        ends[row] = end;
                        row += 1;
                    }
                }
            }
        }
    }
}

/// Moves the items of `v` that `valid` keeps to its front.
pub(super) fn keep<T: Copy>(v: &mut [T], valid: &[bool]) {
    let kept = valid.iter().enumerate().filter(|&(_, &valid)| valid);
    for (to, (at, _)) in kept.enumerate() {
        v[to] = v[at];
    }
}

/// Decodes `n` plain values of type `physical` from byte `at` of `page` into `values`, and
/// returns where they end. Text is moved together, to byte `to` on, which is not after `at`.
fn plain(
    values: &mut Values,
    physical: Physical,
    page: &mut [u8],
    mut at: usize,
    mut to: usize,
    n: usize,
) -> Result<usize, ParquetError> {
    let past = || invalid("plain byte arrays run past their page");
    match values {
        Values::Bytes(first, ends) => {
            *first = to;
            for _ in 0..n {
                let (start, end) = match physical {
                    Physical::Fixed(width) => (at, at.checked_add(width)),
                    _ => {
                        let length = page.get(at..).and_then(<[u8]>::first_chunk);
                        let length = u32::from_le_bytes(*length.ok_or_else(past)?) as usize;
                        (at + 4, (at + 4).checked_add(length))
                    }
                };
                let end = end.filter(|&end| end <= page.len()).ok_or_else(past)?;
                if start != to {
                    page.copy_within(start..end, to);
                }
                to += end - start;
                at = end;
                ends.push(to);
            }
            Ok(at)
        }
        _ => {
            let width = physical.plain_bytes().unwrap_or(1);
            let end = at + n * width;
            let words = page.get(at..end).ok_or_else(past)?;
            values.numbers(physical, words.chunks_exact(width));
            Ok(end)
        }
    }
}
