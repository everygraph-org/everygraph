// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parquet edge tables: one edge per row, read through a [`ByteSource`] into the
//! [`Batch`]es of the text reader, row group by row group.
//!
//! The values are decoded by the column readers of arrow-rs's `parquet` crate
//! (definition levels, the plain, dictionary, delta and byte-stream-split encodings).
//! Everything before them is this module's own, because a Parquet file declares sizes
//! that a reader must not trust: `parquet` allocates from a footer's list lengths and a
//! page's declared sizes before it has read the bytes behind them, and it has no fuzz
//! target of its own.
//!
//! - **The footer** must lie inside the file. Its Thrift is read by a decoder that
//!   checks each declared length against the bytes left and allocates nothing; what is
//!   kept of it (the columns at the top of the schema, the chunks of the columns read)
//!   is reserved in the ledger before each vector grows. Every column chunk must lie
//!   between the magic at the start and the footer.
//! - **The pages** of every chunk read are walked at [`ParquetReader::open`], before any
//!   value is decoded: each page lies inside its chunk; it declares no more bytes than
//!   its codec can make of its compressed bytes (a page of `n` uncompressed bytes holds
//!   exactly `n`, Snappy at most `64n / 3`, gzip `1032n`, zstd `32768n`); a dictionary
//!   comes first and holds no more values than its bytes can; the data pages hold the
//!   chunk's values exactly, in encodings the column's type allows. The walk also finds
//!   the largest page and dictionary, from which the memory of a row group is counted
//!   ([`ParquetReader::row_group_memory`]).
//! - **Decoding** a row group reserves that memory first. A page is decompressed into a
//!   buffer of exactly its declared size, and refused if it makes more or fewer bytes;
//!   its header, read again, must fit what the walk found. Its definition levels are
//!   counted and its values walked before `parquet` sees them (module `check`): the
//!   lengths of plain and delta-encoded byte arrays, and the counts of delta runs, from
//!   which `parquet` allocates, decoded as `parquet` decodes them. A panic of `parquet`
//!   is caught all the same and becomes [`ParquetError::InvalidInput`]. On
//!   `wasm32-unknown-unknown` a panic aborts, so nothing is caught there: the checks
//!   before decoding are the only defence, and a panic caught in a native test is a
//!   defect of the checks.
//!
//! **Work.** The column chunks read may not overlap, so each byte of the file is
//! decoded once. A data page declares at most 32,768 values per byte it stores (its
//! header and its compressed bytes), and its `DELTA_BYTE_ARRAY` values copy at most
//! 32,768 bytes per byte it stores: the most a zstd block makes of a byte, the ratio
//! the text reader accepts. So the work of a read is at most linear in the bytes of the
//! file, with that factor; a run-length encoding still makes many rows of a few bytes,
//! and a caller that bounds its work tighter looks at [`ParquetLayout::rows`] first.
//!
//! # Columns
//!
//! Only columns at the top of the schema, neither nested nor repeated, are read. Ids are
//! integers (`INT32`, `INT64`: signed ones give [`Ids::Signed`], unsigned ones
//! [`Ids::Integer`]) or bytes (`BYTE_ARRAY`, `FIXED_LEN_BYTE_ARRAY`). A weight
//! is any integer or floating-point column, read as a 64-bit float; the integers that one
//! does not hold are counted ([`Summary::rounded_weights`]). A time is a `TIMESTAMP`, a
//! `DATE`, an `INT96` timestamp (truncated to microseconds, and counted then:
//! [`Summary::truncated_times`]), an integer in a unit of its own, or a number in
//! [`ParquetOptions::time_unit`], one with a fraction read as the text of it. The type
//! and extra columns are bytes. A null in a column read makes its row invalid, and so does an
//! empty identifier.
//!
//! Pages may be uncompressed or compressed with Snappy, gzip or zstd; LZ4, Brotli and
//! LZO are refused, as are encrypted files and column chunks in other files.

mod cells;
mod check;
mod decode;
mod meta;
mod options;
mod output;
mod pages;
mod select;
mod thrift;

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, Reservation, index, par, widen,
};

use crate::build::BuildError;
use crate::ids::KeyKind;
use crate::table::{BlockSizes, Column, Columns, Counts, EdgeTable, Edges, Say, Tallies};
use crate::text::{
    Batch, Ids, OnInvalid, ReaderBytes, Remarks, Strings, TimeUnit, grow_within, truncate,
};
use crate::zstd::decoder_bytes;
use cells::{id, push_id, time, weight};
use decode::{Cell, column_bytes, value_bytes};
use meta::{Codec, Footer, MAGIC, Physical, Unit};
pub use options::{ParquetLayout, ParquetOptions};
pub use output::{ParquetError, ParquetOutput, Problem, ProblemKind, Summary, Tally};
use output::{invalid, unsupported};
use pages::{BINARY_PACKED, BYTE_ARRAY, ChunkPlan, INDICES, LENGTH_BYTE_ARRAY, PLAIN_VALUES};
use select::select;

/// Rows decoded at a time: with two ids of 32 bytes in `parquet`'s buffers, 2 MiB.
const STEP: usize = 1 << 15;

/// Bytes a column reader of `parquet` holds beside the buffers the plan counts: its
/// decoders, their run-length state (a table of 1024 indices each) and bit readers.
const DECODER: u64 = 32 << 10;

/// Bytes a decompressor holds beside its output, for pages (the dictionary's too) of at
/// most `page` bytes and `compressed` compressed bytes: zlib-rs's state and window and
/// the buffer of `flate2`'s reader for gzip; [`decoder_bytes`] for zstd.
fn codec_bytes(codec: Codec, page: usize, compressed: usize) -> u64 {
    match codec {
        Codec::Uncompressed | Codec::Snappy => 0,
        Codec::Gzip => 256 << 10,
        Codec::Zstd => decoder_bytes(widen(page), widen(compressed)),
    }
}

/// The sum of `terms`, `u64::MAX` if it overflows: a reservation that large is refused.
fn total(terms: impl IntoIterator<Item = u64>) -> u64 {
    terms.into_iter().fold(0, u64::saturating_add)
}

/// How an id column is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// An unsigned integer id.
    Unsigned,
    /// A signed integer id.
    Signed,
    /// An id of bytes.
    Bytes,
}

/// How a time column is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Time {
    Timestamp(Unit),
    Date,
    Int96,
    Numbers,
    Since1970(TimeUnit),
}

/// What each column of a [`Batch`] reads: an index into the footer's columns read
/// (slots) and its role.
#[derive(Clone, Debug)]
struct Plan {
    source: (usize, Role),
    target: (usize, Role),
    weight: Option<usize>,
    time: Option<(usize, Time)>,
    kind: Option<usize>,
    extra: Vec<usize>,
}

/// Whether `path`, whose bytes are `source`, is a Parquet file: its name ends in
/// `.parquet`, or its bytes start and end with the magic `PAR1`. Its bytes are not
/// lines: a text reader must not take it.
#[must_use]
pub fn is_parquet<S: ByteSource>(path: &std::path::Path, source: &S) -> bool {
    let named = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("parquet"));
    let magic = |at: u64| {
        let mut bytes = [0_u8; 4];
        source.read_at(at, &mut bytes).is_ok() && bytes == *MAGIC
    };
    let len = source.len();
    named || (len >= 8 && magic(0) && magic(len - 4))
}

/// A Parquet edge table ready to be read, once or several times.
#[derive(Debug)]
pub struct ParquetReader<S> {
    source: Arc<S>,
    layout: ParquetLayout,
    footer: Footer,
    plan: Plan,
    /// The walk's [`ChunkPlan`] of each chunk, as `footer.chunks` orders them.
    chunk_plans: Vec<ChunkPlan>,
    /// The ledger's count of `chunk_plans` and of the layout's names.
    held: Reservation,
    on_invalid: OnInvalid,
    max_problems: usize,
    step: usize,
}

impl<S: ByteSource + Send + Sync + 'static> ParquetReader<S> {
    /// Reads the footer of `source`, settles its [`ParquetLayout`] and walks the pages
    /// of the columns read, within `memory`, which also holds what the reader keeps.
    ///
    /// # Errors
    ///
    /// [`ParquetError::Read`] if the source fails; [`ParquetError::InvalidInput`] if it
    /// is not valid Parquet or declares sizes its bytes do not justify;
    /// [`ParquetError::Unsupported`] for what this reader does not read;
    /// [`ParquetError::UnknownColumn`] or [`ParquetError::BeyondColumns`] for a column
    /// asked for that does not exist; [`ParquetError::SameColumn`] for one asked for as both
    /// ends, and [`ParquetError::NoColumnLeft`] if other roles leave fewer than two;
    /// [`ParquetError::Budget`] if what it keeps does not fit.
    pub fn open(
        source: S,
        options: &ParquetOptions,
        memory: &Memory,
    ) -> Result<Self, ParquetError> {
        let (footer, (mut layout, plan)) =
            meta::footer(&source, memory, |fields| select(fields, options))?;
        let mut held = Reservation::empty(memory, "parquet reader", MemoryKind::Anonymous);
        let names = footer
            .fields
            .iter()
            .map(|f| widen(f.name.len() + size_of::<String>()));
        held.try_grow(total(names))?;
        layout.columns = footer.fields.iter().map(|f| f.name.clone()).collect();
        layout.row_groups = footer.row_groups.len();
        layout.rows = footer.row_groups.last().map_or(0, |g| g.first_row + g.rows);
        held.try_grow(widen(footer.chunks.len()).saturating_mul(widen(size_of::<ChunkPlan>())))?;
        let slots = footer.read.len();
        let source = Arc::new(source);
        // Each row group's pages are walked in parallel, into the plans of its chunks.
        let mut chunk_plans = vec![ChunkPlan::default(); footer.chunks.len()];
        let failed: Mutex<Option<(usize, ParquetError)>> = Mutex::new(None);
        // The source is always read, so `slots` is at least 1.
        let grain = NonZeroUsize::new(slots).unwrap_or(NonZeroUsize::MIN);
        par::for_each_chunk_mut(&mut chunk_plans, grain, |start, plans| {
            let group = start / slots;
            let mut header =
                Reservation::empty(memory, "parquet page headers", MemoryKind::Anonymous);
            for (slot, plan) in plans.iter_mut().enumerate() {
                let chunk = footer.chunk(group, slot);
                let mut grow = |n| Ok(header.try_resize(widen(n))?);
                match pages::walk(&*source, chunk, footer.leaf(slot), &mut grow) {
                    Ok(walked) => *plan = walked,
                    Err(e) => {
                        // The error of the first row group, whatever the schedule.
                        let mut first = failed.lock().unwrap_or_else(PoisonError::into_inner);
                        if first.as_ref().is_none_or(|&(g, _)| group < g) {
                            *first = Some((group, e));
                        }
                        return;
                    }
                }
            }
        });
        if let Some((_, e)) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
            return Err(e);
        }
        let reader = Self {
            source,
            layout,
            footer,
            plan,
            chunk_plans,
            held,
            on_invalid: options.on_invalid,
            max_problems: options.max_problems,
            step: STEP,
        };
        // On a 32-bit target, a row group may need more than an allocation can hold.
        if (0..reader.layout.row_groups)
            .any(|g| isize::try_from(reader.row_group_memory(g)).is_err())
        {
            return Err(unsupported(
                "a row group larger than this machine can address",
            ));
        }
        Ok(reader)
    }

    #[cfg(feature = "test-hooks")]
    pub(crate) fn with_step(self, step: usize) -> Self {
        Self { step, ..self }
    }

    /// What [`open`](Self::open) settled.
    #[must_use]
    pub const fn layout(&self) -> &ParquetLayout {
        &self.layout
    }

    /// What is done with rows that cannot be read.
    #[must_use]
    pub const fn on_invalid(&self) -> OnInvalid {
        self.on_invalid
    }

    /// Bytes the reader keeps from [`open`](Self::open) on, all reserved in its budget.
    #[must_use]
    pub fn held(&self) -> u64 {
        self.footer.held() + self.held.bytes()
    }

    /// The bytes [`read_row_group`](Self::read_row_group) reserves for row group
    /// `group` before it reads. Per column: the largest page of each value encoding it
    /// uses, and the largest page once more (`parquet` keeps a decoder per encoding, each
    /// holding the last page it decoded, while the next is read: a step ends at the end
    /// of a page of each column, so that its values refer to one page); the lengths that
    /// delta-encoded byte arrays decode at once, in vectors that grow by doubling; the
    /// dictionary and its values, the compressed page and the decompressor, the
    /// decoder's state, two page headers and the values of a step. Then the rows of a
    /// step, and the strings of a step where the page headers bound them: plain and
    /// `DELTA_LENGTH_BYTE_ARRAY` strings lie in their page, fixed-length ones have their
    /// length. Strings from a dictionary and `DELTA_BYTE_ARRAY` values are reserved as
    /// they are decoded.
    ///
    /// # Panics
    ///
    /// If `group` is not below [`ParquetLayout::row_groups`].
    #[must_use]
    pub fn row_group_memory(&self, group: usize) -> u64 {
        let slots = self.footer.read.len();
        let columns = (0..slots).map(|slot| {
            let leaf = self.footer.leaf(slot);
            let chunk = self.footer.chunk(group, slot);
            let p = self.chunk_plan(group, slot);
            let retained = total(p.pages.map(widen));
            let lengths =
                8 * (widen(p.values[LENGTH_BYTE_ARRAY]) + 2 * widen(p.values[BYTE_ARRAY]));
            total([
                widen(p.compressed),
                codec_bytes(chunk.codec, p.page().max(p.dictionary), p.compressed),
                widen(p.dictionary),
                widen(p.dictionary_values).saturating_mul(widen(value_bytes(leaf.physical))),
                retained,
                widen(p.page()),
                lengths,
                DECODER,
                column_bytes(leaf, self.step, p),
            ])
        });
        let rows = widen(self.step).saturating_mul(self.row_bytes());
        total(columns.chain([self.string_credit(group), rows]))
    }

    fn chunk_plan(&self, group: usize, slot: usize) -> &ChunkPlan {
        &self.chunk_plans[group * self.footer.read.len() + slot]
    }

    /// The slot of each column of strings of a [`Batch`] (the source and the target may
    /// read one slot).
    fn string_slots(&self) -> impl Iterator<Item = usize> + '_ {
        let p = &self.plan;
        let ids = (p.source.1 == Role::Bytes).then_some([p.source.0, p.target.0]);
        ids.into_iter()
            .flatten()
            .chain(p.kind)
            .chain(p.extra.iter().copied())
    }

    /// The bytes of the strings of a step of `slot` in `group` and of their ends, the
    /// first where its page headers bound them.
    fn known_strings(&self, group: usize, slot: usize) -> (u64, u64) {
        let p = self.chunk_plan(group, slot);
        let count = widen(self.step.min(p.page_values()));
        let bytes = match self.footer.leaf(slot).physical {
            Physical::Fixed(n) => count.saturating_mul(widen(n)),
            _ => widen(p.pages[PLAIN_VALUES].max(p.pages[LENGTH_BYTE_ARRAY])),
        };
        (bytes, count * widen(size_of::<usize>()))
    }

    /// The bytes of the strings of a step of the columns of a [`Batch`], and of their
    /// ends, where the page headers of row group `group` bound them.
    fn string_credit(&self, group: usize) -> u64 {
        total(self.string_slots().map(|slot| {
            let (bytes, ends) = self.known_strings(group, slot);
            bytes.saturating_add(ends)
        }))
    }

    /// Whether decoding `slot` in `group` takes memory its page headers do not bound:
    /// strings from a dictionary, `DELTA_BYTE_ARRAY` values, the bit widths of delta
    /// runs.
    fn unbounded(&self, group: usize, slot: usize) -> bool {
        let p = self.chunk_plan(group, slot);
        let strings = self.footer.leaf(slot).physical == Physical::ByteArray;
        (strings && p.values[INDICES] > 0)
            || p.values[LENGTH_BYTE_ARRAY..=BYTE_ARRAY]
                .iter()
                .any(|&v| v > 0)
            || p.values[BINARY_PACKED] > 0
    }

    /// The budget that reads row group `group`: [`row_group_memory`] and what the
    /// columns that [`unbounded`](Self::unbounded) names take, found by walking their
    /// pages (the buffers of a page are reserved in `memory` meanwhile).
    ///
    /// [`row_group_memory`]: Self::row_group_memory
    fn need(&self, group: usize, memory: &Memory) -> Result<u64, ParquetError> {
        let mut need = self.row_group_memory(group);
        for slot in 0..self.footer.read.len() {
            if !self.unbounded(group, slot) {
                continue;
            }
            let p = self.chunk_plan(group, slot);
            let chunk = self.footer.chunk(group, slot);
            let leaf = self.footer.leaf(slot);
            let buffers = total([
                widen(p.compressed),
                widen(p.page().max(p.dictionary)),
                codec_bytes(chunk.codec, p.page().max(p.dictionary), p.compressed),
                widen(p.header),
            ]);
            let _held = memory.reserve("parquet page", MemoryKind::Anonymous, buffers)?;
            let stream = pages::PageStream::new(Arc::clone(&self.source), chunk, leaf, p, memory)?;
            let (strings, expanded) = stream.measure(memory)?;
            let columns = widen(self.string_slots().filter(|&s| s == slot).count());
            let more = strings.saturating_sub(self.known_strings(group, slot).0);
            need = total([need, expanded, columns.saturating_mul(more)]);
        }
        Ok(need)
    }

    /// `e`, or for a refusal by the budget, one that names a budget that reads each row
    /// group of `groups` alone. If even walking a row group's pages does not fit, it
    /// names the bytes reserved before reading, which are then too few for a row group
    /// that [`unbounded`](Self::unbounded) names.
    fn refusal(&self, e: ParquetError, groups: Range<usize>, memory: &Memory) -> ParquetError {
        if !matches!(e, ParquetError::Budget(_)) {
            return e;
        }
        let mut need = 0;
        for group in groups {
            let n = self
                .need(group, memory)
                .unwrap_or_else(|_| self.row_group_memory(group));
            need = need.max(n);
        }
        ParquetError::Budget(InsufficientBudget::new(
            "a parquet row group",
            need,
            memory.available(),
        ))
    }

    /// Bytes of a row of a [`Batch`] in its columns of numbers; the columns of strings
    /// are reserved step by step, as they fill.
    fn row_bytes(&self) -> u64 {
        let p = &self.plan;
        let numbers = usize::from(p.source.1 != Role::Bytes) * 2
            + usize::from(p.weight.is_some())
            + usize::from(p.time.is_some());
        widen(8 * numbers)
    }

    /// Decodes every row and calls `f` on each batch, row groups in parallel as far as
    /// `memory` allows; returns what `f` returned, in file order, and the counts.
    ///
    /// Row groups are read at once while their [`row_group_memory`] fits what is left
    /// of the budget. One that then needs more than is left (its strings from a
    /// dictionary or in `DELTA_BYTE_ARRAY`) is read again alone after the others, and
    /// `f` sees its batches again.
    ///
    /// # Errors
    ///
    /// [`ParquetError::Budget`] if a row group does not fit `memory` alone: it names a
    /// budget that reads each row group (as [`read_row_group`](Self::read_row_group)
    /// says); the other errors of [`read_row_group`](Self::read_row_group); and
    /// [`ParquetError::InvalidRows`] under [`OnInvalid::Refuse`] if any row is invalid
    /// (the whole file is read first, so that the count is exact).
    ///
    /// [`row_group_memory`]: Self::row_group_memory
    pub fn read<T, F>(&self, memory: &Memory, f: F) -> Result<ParquetOutput<T>, ParquetError>
    where
        T: Send,
        F: Fn(&Batch) -> T + Sync,
    {
        let groups = self.layout.row_groups;
        let mut batches = Vec::new();
        let mut tallies = Vec::with_capacity(groups);
        let mut first = 0;
        while first < groups {
            // Row groups read at once: as many as fit what is left of the budget.
            let available = memory.available();
            let (mut end, mut sum) = (first, 0_u64);
            while end < groups {
                let need = self.row_group_memory(end);
                if end > first && sum + need > available {
                    break;
                }
                sum += need;
                end += 1;
            }
            let group = |g: usize| {
                let mut out = Vec::new();
                let tally = self.read_reserved(g, memory, &mut |b| out.push(f(b)))?;
                Ok::<_, ParquetError>((out, tally))
            };
            let parts = par::map_ranges(end - first, NonZeroUsize::MIN, |range| {
                group(first + range.start)
            });
            for (g, part) in (first..end).zip(parts) {
                let part = match part {
                    Err(ParquetError::Budget(_)) if end - first > 1 => group(g),
                    part => part,
                };
                let (out, tally) = part.map_err(|e| self.refusal(e, 0..groups, memory))?;
                batches.extend(out);
                tallies.push(tally);
            }
            first = end;
        }
        let summary = self.summarize(tallies)?;
        Ok(ParquetOutput { batches, summary })
    }

    /// Decodes row group `group` and calls `f` on each batch of its valid rows, in
    /// order. The batch's buffers are made once and kept from step to step, within
    /// [`row_group_memory`](Self::row_group_memory) and the bytes of the strings it
    /// does not bound, all reserved in `memory` before they are allocated.
    ///
    /// # Errors
    ///
    /// [`ParquetError::Budget`] if the row group does not fit `memory`: it names a
    /// budget that reads it, found by walking the pages of the columns whose strings
    /// [`row_group_memory`](Self::row_group_memory) does not bound (or, if the budget
    /// does not hold a page of them, the bytes reserved before reading);
    /// [`ParquetError::Read`] if the source fails; [`ParquetError::InvalidInput`] if
    /// its pages or values are damaged.
    ///
    /// # Panics
    ///
    /// If `group` is not below [`ParquetLayout::row_groups`].
    pub fn read_row_group(
        &self,
        group: usize,
        memory: &Memory,
        f: &mut dyn FnMut(&Batch),
    ) -> Result<Tally, ParquetError> {
        self.read_reserved(group, memory, f)
            .map_err(|e| self.refusal(e, group..group + 1, memory))
    }

    /// [`read_row_group`](Self::read_row_group), with the refusal of the reservation
    /// that failed.
    fn read_reserved(
        &self,
        group: usize,
        memory: &Memory,
        f: &mut dyn FnMut(&Batch),
    ) -> Result<Tally, ParquetError> {
        let _held = memory.reserve(
            "parquet row group",
            MemoryKind::Anonymous,
            self.row_group_memory(group),
        )?;
        self.read_group(group, memory, Say::All(None), &mut |batch| {
            f(batch);
            ControlFlow::Continue(())
        })
    }

    /// Decodes row group `group` and calls `f` on each batch of its valid rows, in order, until
    /// it breaks. The caller has reserved [`row_group_memory`](Self::row_group_memory) in
    /// `memory`, where the strings that it does not bound are reserved as they come. The tally
    /// has what `say` asks for.
    fn read_group(
        &self,
        group: usize,
        memory: &Memory,
        say: Say,
        f: &mut dyn FnMut(&Batch) -> ControlFlow<()>,
    ) -> Result<Tally, ParquetError> {
        // The strings that `row_group_memory` bounds are reserved in it.
        let mut credit = self.string_credit(group);
        let mut strings = Reservation::empty(memory, "parquet strings", MemoryKind::Anonymous);
        let mut grow = |more: usize| {
            let free = widen(more).min(credit);
            credit -= free;
            strings.try_grow(widen(more) - free)
        };
        let slots = self.footer.read.len();
        let mut columns = Vec::with_capacity(slots);
        for slot in 0..slots {
            columns.push(decode::ChunkReader::new(
                Arc::clone(&self.source),
                self.footer.chunk(group, slot),
                self.footer.leaf(slot),
                &self.chunk_plans[group * slots + slot],
                memory,
                self.step,
            )?);
        }
        let mut batch = self.empty_batch();
        let mut tally = Tally {
            rows: 0,
            invalid: 0,
            rounded_weights: 0,
            truncated_times: 0,
            problems: Vec::new(),
        };
        let mut next = vec![0; slots];
        let mut row = self.footer.row_groups[group].first_row;
        let mut left = self.footer.row_groups[group].rows;
        while left > 0 {
            let mut n = left.min(widen(self.step));
            for column in &mut columns {
                n = n.min(column.page_rows()?);
            }
            let n = index(n);
            for column in &mut columns {
                catch_unwind(AssertUnwindSafe(|| column.read(n))).unwrap_or_else(|panic| {
                    Err(ParquetError::InvalidInput(format!(
                        "the Parquet decoder failed: {}",
                        panic_text(&*panic)
                    )))
                })?;
            }
            truncate(&mut batch, 0);
            self.room_for_strings(&columns, &mut batch, &mut grow)?;
            let whole = self.columns(&columns, n, say.only(), &mut batch, &mut tally);
            if whole.is_none() {
                truncate(&mut batch, 0);
                self.rows(&columns, (n, row), say, &mut next, &mut batch, &mut tally);
            }
            if !batch.is_empty() && f(&batch).is_break() {
                break;
            }
            left -= widen(n);
            row += widen(n);
        }
        Ok(tally)
    }

    /// The counts of a whole read from the tallies of every row group, in order, as
    /// [`read`](Self::read) returns them.
    ///
    /// # Errors
    ///
    /// [`ParquetError::InvalidRows`] under [`OnInvalid::Refuse`] if any row is invalid.
    pub fn summarize(
        &self,
        tallies: impl IntoIterator<Item = Tally>,
    ) -> Result<Summary, ParquetError> {
        let mut summary = Summary::default();
        for tally in tallies {
            summary.rows += tally.rows;
            summary.invalid_rows += tally.invalid;
            summary.rounded_weights += tally.rounded_weights;
            summary.truncated_times += tally.truncated_times;
            let room = self.max_problems - summary.problems.len();
            let more = tally.problems.len().min(room);
            grow_within(&mut summary.problems, more, self.max_problems);
            summary
                .problems
                .extend(tally.problems.into_iter().take(room));
        }
        if summary.invalid_rows > 0 && self.on_invalid == OnInvalid::Refuse {
            return Err(ParquetError::InvalidRows(Box::new(summary)));
        }
        Ok(summary)
    }

    fn empty_batch(&self) -> Batch {
        let ids = || match self.plan.source.1 {
            Role::Bytes => Ids::String(Strings::default()),
            Role::Signed => Ids::Signed(Vec::with_capacity(self.step)),
            Role::Unsigned => Ids::Integer(Vec::with_capacity(self.step)),
        };
        let p = &self.plan;
        Batch {
            source: ids(),
            target: ids(),
            weight: p.weight.map(|_| Vec::with_capacity(self.step)),
            time: p.time.map(|_| Vec::with_capacity(self.step)),
            kind: p.kind.map(|_| Strings::default()),
            extra: p.extra.iter().map(|_| Strings::default()).collect(),
        }
    }

    /// Makes each column of strings of `batch` hold room for the strings of its slot in
    /// this step; `grow` is told of the bytes of the room before it is taken.
    fn room_for_strings(
        &self,
        columns: &[decode::ChunkReader<S>],
        batch: &mut Batch,
        grow: &mut dyn FnMut(usize) -> Result<(), InsufficientBudget>,
    ) -> Result<(), ParquetError> {
        let p = &self.plan;
        let mut room = |slot: usize, s: &mut Strings| {
            let (count, bytes) = columns[slot].string_room();
            s.room(count, bytes, &mut *grow)
        };
        if let (Ids::String(s), Ids::String(t)) = (&mut batch.source, &mut batch.target) {
            room(p.source.0, s)?;
            room(p.target.0, t)?;
        }
        if let (Some(slot), Some(s)) = (p.kind, batch.kind.as_mut()) {
            room(slot, s)?;
        }
        for (&slot, s) in p.extra.iter().zip(&mut batch.extra) {
            room(slot, s)?;
        }
        Ok(())
    }

    /// Puts the `n` rows of the step into the empty `batch`, a column at a time, when all are
    /// valid and fit `only`. `None` when one is not or does not: a part of the columns may then
    /// be in `batch`, and nothing is counted.
    fn columns(
        &self,
        columns: &[decode::ChunkReader<S>],
        n: usize,
        only: Option<KeyKind>,
        batch: &mut Batch,
        tally: &mut Tally,
    ) -> Option<()> {
        if columns.iter().any(|column| column.values() < n) {
            return None;
        }
        let p = &self.plan;
        columns[p.source.0].ids(&mut batch.source)?;
        columns[p.target.0].ids(&mut batch.target)?;
        if only.is_some() && !(0..n).all(|row| self.fits(only, batch, row)) {
            return None;
        }
        let (mut rounded_weights, mut truncated_times) = (0, 0);
        if let (Some(slot), Some(weights)) = (p.weight, batch.weight.as_mut()) {
            columns[slot].each(|cell| {
                let (w, rounded) = weight(Some(cell)).ok()?;
                weights.push(w);
                rounded_weights += u64::from(rounded);
                Some(())
            })?;
        }
        if let (Some((slot, role)), Some(times)) = (p.time, batch.time.as_mut()) {
            columns[slot].each(|cell| {
                let (t, truncated) = time(Some(cell), role).ok()?;
                times.push(t);
                truncated_times += u64::from(truncated);
                Some(())
            })?;
        }
        let kind = p.kind.iter().zip(&mut batch.kind);
        for (&slot, strings) in kind.chain(p.extra.iter().zip(&mut batch.extra)) {
            columns[slot].each(|cell| {
                strings.push_bytes(cell.bytes()?);
                Some(())
            })?;
        }
        tally.rows += widen(n);
        tally.rounded_weights += rounded_weights;
        tally.truncated_times += truncated_times;
        Some(())
    }

    /// Puts the valid rows of the step, `n` rows from row `first` of the file, into the empty
    /// `batch`, and counts the others, with what `say` asks for. `next` holds a cursor per slot.
    fn rows(
        &self,
        columns: &[decode::ChunkReader<S>],
        (n, first): (usize, u64),
        say: Say,
        next: &mut [usize],
        batch: &mut Batch,
        tally: &mut Tally,
    ) {
        let p = &self.plan;
        let (only, most) = (say.only(), say.problems(self.max_problems));
        next.fill(0);
        for r in 0..n {
            let cell =
                |slot: usize| (!columns[slot].is_null(r)).then(|| columns[slot].cell(next[slot]));
            let checked = (|| {
                let source = id(cell(p.source.0)).map_err(|k| (p.source.0, k))?;
                let target = id(cell(p.target.0)).map_err(|k| (p.target.0, k))?;
                let weight = p
                    .weight
                    .map(|slot| weight(cell(slot)).map_err(|k| (slot, k)))
                    .transpose()?;
                let time = p
                    .time
                    .map(|(slot, role)| time(cell(slot), role).map_err(|k| (slot, k)))
                    .transpose()?;
                for slot in p.kind.iter().chain(&p.extra) {
                    if cell(*slot).is_none() {
                        return Err((*slot, ProblemKind::Null));
                    }
                }
                Ok((source, target, weight, time))
            })();
            match checked {
                Ok((source, target, weight, time)) => {
                    push_id(&mut batch.source, source);
                    push_id(&mut batch.target, target);
                    let remarked = self.fits(only, batch, batch.len() - 1);
                    if let (Some(column), Some((w, rounded))) = (batch.weight.as_mut(), weight) {
                        column.push(w);
                        tally.rounded_weights += u64::from(rounded && remarked);
                    }
                    if let (Some(column), Some((t, truncated))) = (batch.time.as_mut(), time) {
                        column.push(t);
                        tally.truncated_times += u64::from(truncated && remarked);
                    }
                    let bytes = |slot: usize| match cell(slot) {
                        Some(Cell::Bytes(b)) => b,
                        _ => unreachable!("checked above"),
                    };
                    if let (Some(slot), Some(column)) = (p.kind, batch.kind.as_mut()) {
                        column.push_bytes(bytes(slot));
                    }
                    for (&slot, column) in p.extra.iter().zip(&mut batch.extra) {
                        column.push_bytes(bytes(slot));
                    }
                }
                Err((slot, kind)) => {
                    tally.invalid += 1;
                    if tally.problems.len() < most {
                        grow_within(&mut tally.problems, 1, most);
                        tally.problems.push(Problem {
                            row: first + widen(r),
                            column: self.layout.columns[self.footer.read[slot]].clone(),
                            kind,
                        });
                    }
                }
            }
            for (slot, at) in next.iter_mut().enumerate() {
                *at += usize::from(!columns[slot].is_null(r));
            }
        }
        tally.rows += widen(batch.len());
    }

    /// Whether the two identifiers of row `row` of `batch` fit `only`.
    fn fits(&self, only: Option<KeyKind>, batch: &Batch, row: usize) -> bool {
        only.is_none_or(|kind| {
            [&batch.source, &batch.target]
                .into_iter()
                .all(|ids| kind.accepts(self.layout.ids.column(), ids.keys().key(row)))
        })
    }
}

/// A block is a row group. What the strings that [`ParquetReader::row_group_memory`] does not
/// bound take is reserved as they are decoded.
impl<S: ByteSource + Send + Sync + 'static> EdgeTable for ParquetReader<S> {
    type Buffers = Memory;
    type Tally = Tally;

    fn columns(&self) -> Columns {
        let layout = &self.layout;
        let column = |position: usize| Column {
            position,
            name: layout.columns[position].clone(),
        };
        Columns {
            ids: layout.ids,
            kind: None,
            source: column(layout.source),
            target: column(layout.target),
            weight: layout.weight.map(column),
            time: layout.time.map(column),
            times: layout.times,
            header: true,
            comments: false,
            drops_zeros: false,
            on_invalid: self.on_invalid,
        }
    }

    fn blocks(&self) -> Result<usize, BuildError> {
        Ok(self.layout.row_groups)
    }

    fn first_row(&self, block: usize) -> u64 {
        self.footer.row_groups[block].first_row
    }

    fn block_sizes(&self) -> BlockSizes {
        let groups = 0..self.layout.row_groups;
        // A batch ends where a page of any column does, and at a step, however few of its rows
        // are valid.
        let batches = |group: usize| {
            let pages = |slot| self.chunk_plan(group, slot).data_pages;
            let steps = self.footer.row_groups[group]
                .rows
                .div_ceil(widen(self.step));
            total((0..self.footer.read.len()).map(pages)).saturating_add(steps)
        };
        let name = self.layout.columns.iter().map(String::len).max();
        let most = widen(self.max_problems);
        let problems = |rows: u64| {
            let problems = most.min(rows);
            // The slots of a list that grows by `grow_within`.
            let slots = most.min(problems.saturating_mul(2).max(4));
            let slot = widen(size_of::<(usize, Problem)>());
            problems
                .saturating_mul(widen(name.unwrap_or(0)))
                .saturating_add(slots.saturating_mul(slot))
        };
        let rows = self.footer.row_groups.iter().map(|group| group.rows);
        BlockSizes {
            memory: (groups
                .clone()
                .map(|group| self.row_group_memory(group))
                .max())
            .unwrap_or(0),
            pages: 0,
            batch_rows: widen(self.step),
            batches: groups.map(batches).max().unwrap_or(0),
            tally: widen(size_of::<Option<Tally>>()),
            problems: problems(rows.max().unwrap_or(0)),
            kept: problems(self.layout.rows),
        }
    }

    fn holds(&self) -> ReaderBytes {
        // What it keeps is reserved in the budget it was opened in ([`ParquetReader::held`]).
        ReaderBytes::default()
    }

    fn ids_at_most(&self) -> u64 {
        self.layout.rows.saturating_mul(2)
    }

    fn tallies(&self, blocks: usize) -> Tallies<Tally> {
        Tallies::new(blocks, self.max_problems)
    }

    fn buffers(&self, memory: &Memory) -> Memory {
        memory.clone()
    }

    fn read_block<E: From<BuildError>>(
        &self,
        block: usize,
        memory: &mut Memory,
        say: Say,
        mut each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Tally, E> {
        let mut failed = None;
        let tally = self.read_group(block, memory, say, &mut |batch| match each(batch.edges()) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => {
                failed = Some(e);
                ControlFlow::Break(())
            }
        });
        match failed {
            Some(e) => Err(e),
            None => tally.map_err(|e| BuildError::from(e).of_block().into()),
        }
    }

    fn summarize(&self, tallies: impl Iterator<Item = Tally>) -> Result<Counts, BuildError> {
        let summary = Self::summarize(self, tallies)?;
        Ok(Counts {
            rows: summary.rows,
            invalid_rows: summary.invalid_rows,
            remarks: Remarks {
                rounded_weights: summary.rounded_weights,
                truncated_times: summary.truncated_times,
                ..Remarks::default()
            },
        })
    }
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".to_owned())
}
