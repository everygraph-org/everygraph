// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The blocks of a section (`docs/spec/eg-container.md` § 3.1): each has a value, which a
//! reader checks the first time that it reads the block, so that a run never computes on
//! bytes that are not those that were written.
//!
//! The values follow the bytes of the section, and are blocks too, *pages of values*, each
//! with a value of its own. A reader holds the values of the pages, checked against the table
//! of contents, and a bit for each block that was checked ([`Blocks`]): 1/32,768 of the
//! section. It reads a page when it first checks a block that the page has the value of.
//! [`BlockValues`] makes the values while the section is written, in the same pass.
//!
//! The value is XXH3-64: ADR 0004 has the measurement and what was not taken.

use std::convert::Infallible;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::le::u64_at;
use everygraph_core::{ByteSource, Memory, MemoryError, ReadError, SegVec, widen};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

use super::Entry;
use super::layout::{section_end, small, values_start};
use crate::adjacency::DecodeError;

/// Bytes of a block. The last block of a section is as long as what is left. It is the page of
/// most systems: to check a list, a reader reads no more of the drive than to read it.
pub const BLOCK: u64 = widen(BYTES);
/// The same, as a length.
const BYTES: usize = 4096;

/// Bytes of the value of a block.
const VALUE: usize = size_of::<u64>();
/// Values in a page of them.
const PAGE: u64 = BLOCK / widen(VALUE);
/// The values that a writer holds are in segments of a page, `2^SEGMENT` values.
const SEGMENT: u32 = PAGE.ilog2();

/// The blocks of `len` bytes.
pub(crate) const fn count(len: u64) -> u64 {
    len.div_ceil(BLOCK)
}

/// Bytes of the values of the blocks of a section of `len` bytes.
const fn values_bytes(len: u64) -> u64 {
    count(len) * widen(VALUE)
}

/// Bytes of what follows a section of `len` bytes to check it: the values of its blocks, and
/// those of the pages that they fill.
pub(crate) const fn checks_bytes(len: u64) -> u64 {
    let values = values_bytes(len);
    values + values_bytes(values)
}

/// The bytes that a reader holds to check the blocks of a section of `len` bytes: the values of
/// the pages of values, and a bit for each page and for each block.
pub(crate) const fn held_bytes(len: u64) -> u64 {
    let (blocks, pages) = (count(len), count(values_bytes(len)));
    (pages + blocks.div_ceil(64) + pages.div_ceil(64)) * widen(VALUE)
}

/// The most that a [`Writer`](super::Writer) holds for the section that it writes, of at most
/// `len` bytes: the values of its blocks, a page at a time, or the first page as it grows.
#[must_use]
pub fn writing_bytes(len: u64) -> u64 {
    count(values_bytes(len)).max(2) * BLOCK
}

/// The values of the blocks of bytes that come in pieces of any length.
#[derive(Default)]
struct BlockHasher {
    /// The block that is not whole yet, and its bytes so far.
    open: Xxh3,
    filled: usize,
}

impl BlockHasher {
    /// Gives `out` the value of each block that `bytes`, which follow those of before, end.
    fn update<E>(
        &mut self,
        mut bytes: &[u8],
        mut out: impl FnMut(u64) -> Result<(), E>,
    ) -> Result<(), E> {
        while !bytes.is_empty() {
            let (now, rest) = bytes.split_at(bytes.len().min(BYTES - self.filled));
            bytes = rest;
            if now.len() == BYTES {
                out(xxh3_64(now))?;
                continue;
            }
            self.open.update(now);
            self.filled += now.len();
            if self.filled == BYTES {
                out(self.open.digest())?;
                self.open.reset();
                self.filled = 0;
            }
        }
        Ok(())
    }

    /// The value of the last block, when it is shorter than the others.
    fn last(&self) -> Option<u64> {
        (self.filled > 0).then(|| self.open.digest())
    }
}

/// The hash of the values of the pages, from the values of the blocks in order.
#[derive(Default)]
struct PagesHasher {
    pages: BlockHasher,
    top: Xxh3,
}

impl PagesHasher {
    /// The bytes of the values that follow those of before.
    fn update(&mut self, values: &[u8]) {
        let top = &mut self.top;
        let Ok(()) = self.pages.update(values, |page| {
            top.update(&page.to_le_bytes());
            Ok::<_, Infallible>(())
        });
    }

    fn finish(mut self) -> u64 {
        if let Some(page) = self.pages.last() {
            self.top.update(&page.to_le_bytes());
        }
        self.top.digest()
    }
}

/// What the table of contents has of the values of a section, from the bytes of the section in
/// order. It keeps no value.
#[derive(Default)]
struct SectionHasher {
    blocks: BlockHasher,
    values: PagesHasher,
}

impl SectionHasher {
    /// The bytes that follow those of before.
    fn update(&mut self, bytes: &[u8]) {
        let values = &mut self.values;
        let Ok(()) = self.blocks.update(bytes, |value| {
            values.update(&value.to_le_bytes());
            Ok::<_, Infallible>(())
        });
    }

    fn finish(mut self) -> u64 {
        if let Some(value) = self.blocks.last() {
            self.values.update(&value.to_le_bytes());
        }
        self.values.finish()
    }
}

/// What the table of contents has of the values of a section whose bytes are `bytes`.
pub(crate) fn hash_of(bytes: &[u8]) -> u64 {
    let mut hasher = SectionHasher::default();
    hasher.update(bytes);
    hasher.finish()
}

/// The check of a section that is read whole: that its bytes and the values that follow them
/// are those that the table of contents has a hash of.
#[derive(Default)]
pub(super) struct WholeCheck {
    section: SectionHasher,
    values: PagesHasher,
    pages: Xxh3,
}

impl WholeCheck {
    /// Bytes of the section, in order.
    pub(super) fn section(&mut self, bytes: &[u8]) {
        self.section.update(bytes);
    }

    /// Whether the bytes of the section are those that `entry` says.
    pub(super) fn end_section(&mut self, entry: &Entry) -> bool {
        std::mem::take(&mut self.section).finish() == entry.values
    }

    /// Bytes that follow the padding of a section of `len` bytes, from the place `at` among them
    /// on, in order: the values of its blocks, then those of their pages.
    pub(super) fn checks(&mut self, len: u64, at: u64, bytes: &[u8]) {
        let values = small(values_bytes(len).saturating_sub(at)).min(bytes.len());
        let (values, pages) = bytes.split_at(values);
        self.values.update(values);
        self.pages.update(pages);
    }

    /// Whether those bytes are the ones that `entry` says.
    pub(super) fn end(self, entry: &Entry) -> bool {
        self.values.finish() == entry.values && self.pages.digest() == entry.values
    }
}

/// The values of the blocks of a section, made while its bytes are written. It holds 8 bytes for
/// each block.
pub(crate) struct BlockValues {
    values: SegVec<u64>,
    blocks: BlockHasher,
}

impl fmt::Debug for BlockValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlockValues")
            .field("values", &self.values.len())
            .finish_non_exhaustive()
    }
}

impl BlockValues {
    pub(crate) fn new(memory: &Memory) -> Self {
        Self {
            values: SegVec::with_segment_bits(memory, "the values of the blocks", SEGMENT),
            blocks: BlockHasher::default(),
        }
    }

    /// The bytes that follow those of before.
    pub(crate) fn update(&mut self, bytes: &[u8]) -> Result<(), MemoryError> {
        let values = &mut self.values;
        self.blocks.update(bytes, |value| values.try_push(value))
    }

    /// Gives what follows the section to `out`, a piece at a time, and returns what the table of
    /// contents has of it.
    pub(crate) fn finish<E: From<MemoryError>>(
        mut self,
        mut out: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<u64, E> {
        if let Some(value) = self.blocks.last() {
            self.values.try_push(value)?;
        }
        let (mut top, mut piece) = (Xxh3::new(), [0; BYTES]);
        let mut left = self.values.len();
        // Twice: the values of the blocks, then those of the pages, which take the place of the
        // first of them.
        for pages in [false, true] {
            let mut written = 0;
            for from in (0..left).step_by(BYTES / VALUE) {
                let values = from..left.min(from + BYTES / VALUE);
                let bytes = &mut piece[..values.len() * VALUE];
                for (b, i) in bytes.as_chunks_mut().0.iter_mut().zip(values) {
                    *b = self.values[i].to_le_bytes();
                }
                out(bytes)?;
                match pages {
                    false => self.values[written] = xxh3_64(bytes),
                    true => top.update(bytes),
                }
                written += 1;
            }
            left = written;
        }
        Ok(top.digest())
    }
}

/// A bit for each of some things, 1 once it was checked.
#[derive(Debug)]
struct Checked(Vec<AtomicU64>);

impl Checked {
    fn none(things: u64) -> Self {
        let words = small(things.div_ceil(64));
        let mut bits = Vec::with_capacity(words);
        bits.resize_with(words, AtomicU64::default);
        Self(bits)
    }

    #[inline(always)]
    fn has(&self, i: u64) -> bool {
        self.0[small(i / 64)].load(Relaxed) >> (i % 64) & 1 != 0
    }

    /// Whether this call is the first that sets the bit: two threads may check one block at once.
    fn set(&self, i: u64) -> bool {
        let bit = 1 << (i % 64);
        self.0[small(i / 64)].fetch_or(bit, Relaxed) & bit == 0
    }
}

/// What checks the blocks of one section, and which of them were checked.
///
/// A block is checked once: a bit that changes afterwards, in memory or in a mapped file that
/// another program writes, is not found.
#[derive(Debug)]
pub(crate) struct Blocks {
    section: Arc<str>,
    len: u64,
    /// Where the values of the blocks start in the file.
    values_at: u64,
    /// The values of the pages of values.
    pages: Vec<u64>,
    /// The pages that were checked, of a file in memory: a page that is read is checked each time.
    checked_pages: Checked,
    checked: Checked,
    /// Blocks that were not checked.
    left: AtomicU64,
}

impl Blocks {
    /// Those of the section `entry` of `file`: the values of its pages, checked against the hash
    /// that the table of contents has of them. It holds [`held_bytes`] on the heap.
    pub(crate) fn load(file: &dyn ByteSource, entry: &Entry) -> Result<Self, ReadError> {
        // Nothing is held for a section that is not all in the file: a table of contents does not
        // make a reader hold more than the file has.
        if section_end(entry.offset, entry.len).is_none_or(|end| end > file.len()) {
            return Err(ReadError::OutOfBounds {
                offset: entry.offset,
                len: entry.len,
                source_len: file.len(),
            });
        }
        let values_at = values_start(entry.offset, entry.len);
        let values = values_bytes(entry.len);
        let mut pages = Vec::with_capacity(small(count(values)));
        let (mut top, mut piece) = (Xxh3::new(), [0; BYTES]);
        let mut at = values_at + values;
        while pages.len() < pages.capacity() {
            let bytes = &mut piece[..BYTES.min((pages.capacity() - pages.len()) * VALUE)];
            file.read_at(at, bytes)?;
            top.update(bytes);
            pages.extend(bytes.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b)));
            at += widen(bytes.len());
        }
        let section = Arc::clone(&entry.name);
        if top.digest() != entry.values {
            return Err(ReadError::Damaged { section });
        }
        let blocks = count(entry.len);
        Ok(Self {
            section,
            len: entry.len,
            values_at,
            checked_pages: Checked::none(widen(pages.len())),
            pages,
            checked: Checked::none(blocks),
            left: AtomicU64::new(blocks),
        })
    }

    fn damaged(&self) -> ReadError {
        ReadError::Damaged {
            section: Arc::clone(&self.section),
        }
    }

    /// Whether every block was checked.
    #[inline(always)]
    pub(crate) fn is_done(&self) -> bool {
        self.left.load(Relaxed) == 0
    }

    /// The bytes of `block` in the section.
    fn range(&self, block: u64) -> Range<u64> {
        let start = block * BLOCK;
        start..(start + BLOCK).min(self.len)
    }

    /// The blocks that have a byte in `range`. A hostile index can place a list past the end.
    #[inline(always)]
    fn of(&self, range: &Range<u64>) -> Range<u64> {
        let end = range.end.min(self.len);
        if range.start >= end {
            return 0..0;
        }
        range.start / BLOCK..(end - 1) / BLOCK + 1
    }

    /// Checks the blocks that have a byte in `range` and were not checked. `bytes` is the section
    /// from its byte `base` on: it holds each of these blocks whole. `file` is where the values
    /// are.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`] for a block that is not what was written; the errors of `file`,
    /// which one in memory does not have.
    #[inline(always)]
    pub(crate) fn check(
        &self,
        file: &dyn ByteSource,
        base: u64,
        bytes: &[u8],
        range: &Range<u64>,
    ) -> Result<(), ReadError> {
        let blocks = self.of(range);
        for block in blocks.clone() {
            if !self.checked.has(block) {
                return self.first(file, base, bytes, block..blocks.end);
            }
        }
        Ok(())
    }

    /// The check of blocks at their first read.
    #[cold]
    #[inline(never)]
    fn first(
        &self,
        file: &dyn ByteSource,
        base: u64,
        bytes: &[u8],
        blocks: Range<u64>,
    ) -> Result<(), ReadError> {
        let mut page = [0; BYTES];
        let mut held = None;
        for block in blocks.filter(|&block| !self.checked.has(block)) {
            let (p, i) = (block / PAGE, small(block % PAGE));
            let values = match (held, self.page(file, p)?) {
                (_, Some(values)) => values,
                (Some(of), None) if of == p => &page[..],
                (_, None) => {
                    self.read_page(file, p, &mut page)?;
                    held = Some(p);
                    &page
                }
            };
            let Range { start, end } = self.range(block);
            let bytes = &bytes[small(start - base)..small(end - base)];
            if xxh3_64(bytes) != u64_at(values, i * VALUE) {
                return Err(self.damaged());
            }
            if self.checked.set(block) {
                self.left.fetch_sub(1, Relaxed);
            }
        }
        Ok(())
    }

    /// The bytes of the page `p` of values in `file`.
    fn page_range(&self, p: u64) -> Range<u64> {
        let end = self.values_at + values_bytes(self.len);
        let start = self.values_at + p * BLOCK;
        start..end.min(start + BLOCK)
    }

    /// The page `p` of values, checked, when `file` has it in memory.
    fn page<'f>(&self, file: &'f dyn ByteSource, p: u64) -> Result<Option<&'f [u8]>, ReadError> {
        let Some(values) = file.slice(self.page_range(p)) else {
            return Ok(None);
        };
        if !self.checked_pages.has(p) {
            self.check_page(p, values)?;
            self.checked_pages.set(p);
        }
        Ok(Some(values))
    }

    fn read_page(&self, file: &dyn ByteSource, p: u64, page: &mut [u8]) -> Result<(), ReadError> {
        let range = self.page_range(p);
        let values = &mut page[..small(range.end - range.start)];
        file.read_at(range.start, values)?;
        self.check_page(p, values)
    }

    fn check_page(&self, p: u64, values: &[u8]) -> Result<(), ReadError> {
        match xxh3_64(values) == self.pages[small(p)] {
            true => Ok(()),
            false => Err(self.damaged()),
        }
    }

    /// Fills `buf` with the bytes of the section from `at` on, checked. The section starts at
    /// byte `start` of `file`, and `at` and the length of `buf` are inside it.
    pub(crate) fn read(
        &self,
        file: &dyn ByteSource,
        start: u64,
        at: u64,
        buf: &mut [u8],
    ) -> Result<(), ReadError> {
        if buf.is_empty() {
            return file.read_at(start + at, buf);
        }
        let mut rest = at..at + widen(buf.len());
        let place = |range: &Range<u64>| small(range.start - at)..small(range.end - at);
        // The blocks at the ends that `buf` does not hold whole are read apart.
        let blocks = self.of(&rest);
        for block in [blocks.start, blocks.end.wrapping_sub(1)] {
            let whole = self.range(block);
            let within = rest.start <= whole.start && whole.end <= rest.end;
            if rest.is_empty() || within || self.checked.has(block) {
                continue;
            }
            let part = rest.start.max(whole.start)..rest.end.min(whole.end);
            self.read_apart(file, start, block, part.start, &mut buf[place(&part)])?;
            rest = match part.start == rest.start {
                true => part.end..rest.end,
                false => rest.start..part.start,
            };
        }
        let bytes = &mut buf[place(&rest)];
        file.read_at(start + rest.start, bytes)?;
        self.check(file, rest.start, bytes, &rest)
    }

    /// Fills `buf` with the bytes from `at` on of `block`, which was not checked, through a copy
    /// of the block.
    #[cold]
    #[inline(never)]
    fn read_apart(
        &self,
        file: &dyn ByteSource,
        start: u64,
        block: u64,
        at: u64,
        buf: &mut [u8],
    ) -> Result<(), ReadError> {
        let range = self.range(block);
        let mut copy = [0; BYTES];
        let bytes = &mut copy[..small(range.end - range.start)];
        file.read_at(start + range.start, bytes)?;
        self.check(file, range.start, bytes, &range)?;
        buf.copy_from_slice(&bytes[small(at - range.start)..][..buf.len()]);
        Ok(())
    }
}

/// The blocks of a section, and the file that has their values.
#[derive(Clone, Copy)]
pub(crate) struct Checks<'a> {
    pub(crate) blocks: &'a Blocks,
    pub(crate) file: &'a (dyn ByteSource + Sync),
}

impl fmt::Debug for Checks<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.blocks.fmt(f)
    }
}

impl Checks<'_> {
    /// [`Blocks::check`], for a reader of lists whose bytes are in memory: one that cannot read
    /// the values either says that the section is damaged.
    #[inline(always)]
    pub(crate) fn check_lists(
        self,
        base: u64,
        bytes: &[u8],
        range: &Range<u64>,
    ) -> Result<(), DecodeError> {
        self.blocks
            .check(self.file, base, bytes, range)
            .map_err(|_| DecodeError::Damaged {
                section: Arc::clone(&self.blocks.section),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use everygraph_core::{ByteSource, MemorySource};

    use super::{BLOCK, BYTES, Blocks};
    use crate::container::{Container, Kind, Writer};

    /// Fails if a block that two threads check at once is taken from the count twice: the
    /// section would never be known as checked, or be so before it is.
    #[test]
    fn a_section_is_done_once_threads_have_read_all_its_blocks() {
        const BLOCKS: usize = 40;
        const LEN: usize = BLOCKS * BYTES - 100;
        let body: Vec<u8> = (0..LEN).map(|i| i.to_le_bytes()[0]).collect();
        for _ in 0..if cfg!(miri) { 1 } else { 50 } {
            let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
            w.add_section("s", Kind::PRIVATE, &body, None).unwrap();
            w.commit().unwrap();
            let file = Container::open(w.into_sink()).unwrap();
            let entry = file.get("s").unwrap();
            let blocks = &Blocks::load(file.source(), entry).unwrap();
            let source = file.source();
            let given = source
                .slice(entry.offset..entry.offset + entry.len)
                .unwrap();
            let start = std::sync::Barrier::new(3);
            std::thread::scope(|s| {
                for thread in 0..3 {
                    let (body, start) = (&body, &start);
                    s.spawn(move || {
                        start.wait();
                        for i in 0..BLOCKS - 1 {
                            let block = (i + thread) % (BLOCKS - 1);
                            let range = block * BYTES..(block + 1) * BYTES;
                            let wanted = range.start as u64..range.end as u64;
                            blocks.check(source, 0, given, &wanted).unwrap();
                            assert_eq!(given[range.clone()], body[range]);
                        }
                    });
                }
            });
            assert!(!blocks.is_done());
            assert_eq!(blocks.left.load(Relaxed), 1);
            let last = (LEN as u64) / BLOCK * BLOCK;
            blocks.check(source, 0, given, &(last..last + 1)).unwrap();
            assert!(blocks.is_done());
        }
    }
}
