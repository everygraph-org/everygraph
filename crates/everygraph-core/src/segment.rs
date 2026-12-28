// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounded, aligned chunks of a [`ByteSource`].
//!
//! [`Segments`] cuts `0..len` into ranges of a fixed size; [`SegmentReader`] reads one
//! range at a time into a buffer it reuses, or hands out the bytes in place when the
//! source is already in memory. Segment boundaries and the reader's buffer both sit on
//! multiples of [`SEGMENT_ALIGN`], which is what lets a direct-I/O backend (`O_DIRECT`)
//! read a segment straight into the buffer, without a second copy.
//!
//! Segment boundaries depend only on the length and the size passed in, never on the
//! machine, like the chunks of [`par`](crate::par). A parallel scan gives each worker
//! its own reader and distributes segment indices, of [`DEFAULT_SEGMENT_SIZE`] by
//! default.

use std::alloc::{Allocator, Global};
use std::collections::TryReserveError;
use std::ops::Range;

use crate::{ByteSource, ReadError};

/// Alignment of segment boundaries and of [`AlignedBuf`], in bytes. 4 KiB is the page
/// size of the common platforms and a multiple of every logical block size that direct
/// I/O requires on them.
pub const SEGMENT_ALIGN: usize = crate::PAGE;

/// The segment of one worker of a scan: 8 MiB.
pub const DEFAULT_SEGMENT_SIZE: u64 = 8 << 20;

const ALIGN: u64 = SEGMENT_ALIGN as u64;

/// A zero-filled heap buffer whose first byte is at a multiple of [`SEGMENT_ALIGN`].
///
/// It is built from a `Vec<u8>` of `SEGMENT_ALIGN - 1` bytes more than asked, without
/// `unsafe`, using `align_offset`, which is allowed to report that alignment is
/// impossible (no real allocator does). The buffer is then unaligned. For a buffer a
/// caller reads into, that costs speed only: a direct-I/O backend copies through its own
/// bounce buffer, which is aligned by its type. A caller that reserves for the buffer
/// reserves its length and those bytes.
#[derive(Debug)]
pub struct AlignedBuf {
    raw: Vec<u8, &'static (dyn Allocator + Sync)>,
    start: usize,
    len: usize,
}

impl Default for AlignedBuf {
    fn default() -> Self {
        Self {
            raw: Vec::new_in(&Global),
            start: 0,
            len: 0,
        }
    }
}

impl AlignedBuf {
    /// Allocates `len` zero bytes, aligned, from the global allocator.
    ///
    /// # Errors
    ///
    /// The allocation failed, or `len` plus the alignment slack overflows `usize`.
    /// Nothing is allocated in that case.
    pub fn try_zeroed(len: usize) -> Result<Self, TryReserveError> {
        Self::try_zeroed_in(len, &Global)
    }

    /// Allocates `len` zero bytes, aligned, from `allocator`: an accountant's
    /// [`Pages`](crate::Pages), so that a large buffer freed is not kept by the global
    /// allocator outside the ledger.
    ///
    /// # Errors
    ///
    /// As [`try_zeroed`](Self::try_zeroed).
    pub fn try_zeroed_in(
        len: usize,
        allocator: &'static (dyn Allocator + Sync),
    ) -> Result<Self, TryReserveError> {
        let mut raw = Vec::new_in(allocator);
        // `usize::MAX` makes `try_reserve_exact` fail with a capacity overflow, which is
        // the error the caller should see for a length that cannot be padded.
        raw.try_reserve_exact(len.saturating_add(SEGMENT_ALIGN - 1))?;
        raw.resize(raw.capacity(), 0);
        let offset = raw.as_ptr().align_offset(SEGMENT_ALIGN);
        let start = if offset < SEGMENT_ALIGN { offset } else { 0 };
        Ok(Self { raw, start, len })
    }

    /// Length in bytes, as asked for.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the buffer has no bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.raw[self.start..self.start + self.len]
    }

    /// The bytes, writable.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.raw[self.start..self.start + self.len]
    }
}

/// The segments of `0..len`: consecutive ranges of [`size`](Self::size) bytes, the last
/// one shorter. An iterator over the ranges, and random access with [`get`](Self::get)
/// for code that hands segment indices to workers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segments {
    len: u64,
    size: u64,
    next: u64,
}

impl Segments {
    /// Segments of `0..len` of `size` bytes, rounded up to a multiple of
    /// [`SEGMENT_ALIGN`] (a `size` of 0 means one alignment unit).
    #[must_use]
    pub const fn new(len: u64, size: u64) -> Self {
        let size = if size == 0 {
            ALIGN
        } else {
            match size.checked_next_multiple_of(ALIGN) {
                Some(rounded) => rounded,
                None => u64::MAX / ALIGN * ALIGN,
            }
        };
        Self { len, size, next: 0 }
    }

    /// The segments of `source`, of `size` bytes as in [`new`](Self::new).
    #[must_use]
    pub fn of<S: ByteSource + ?Sized>(source: &S, size: u64) -> Self {
        Self::new(source.len(), size)
    }

    /// Size of every segment but the last, a multiple of [`SEGMENT_ALIGN`].
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Number of segments in all; 0 for an empty source.
    #[must_use]
    pub const fn count_all(&self) -> u64 {
        self.len.div_ceil(self.size)
    }

    /// Range of segment `index`, or `None` past the last one.
    #[must_use]
    pub const fn get(&self, index: u64) -> Option<Range<u64>> {
        if index >= self.count_all() {
            return None;
        }
        // `index < ceil(len / size)` gives `index * size < len`: no overflow.
        let start = index * self.size;
        let rest = self.len - start;
        let end = start + if rest < self.size { rest } else { self.size };
        Some(start..end)
    }
}

impl Iterator for Segments {
    type Item = Range<u64>;

    fn next(&mut self) -> Option<Range<u64>> {
        let range = self.get(self.next)?;
        self.next += 1;
        Some(range)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.count_all().saturating_sub(self.next);
        usize::try_from(left).map_or((usize::MAX, None), |n| (n, Some(n)))
    }
}

/// Reads ranges of a [`ByteSource`] one at a time, reusing one aligned buffer.
///
/// For a source with [`as_slice`](ByteSource::as_slice) the bytes are returned in
/// place and nothing is allocated. Otherwise the buffer is allocated on first use and
/// grows to the longest range read; one reader per worker keeps that to one buffer each.
///
/// The buffer is not reserved in a [`Budget`](crate::Budget): the reader serves tests,
/// which run without one, and no product path reads through it. A product stream reserves
/// its buffer, as the edge-map stream's window does (`everygraph-kernels`,
/// `edge_map/compressed.rs`).
#[derive(Debug, Default)]
pub struct SegmentReader {
    buf: AlignedBuf,
}

impl SegmentReader {
    /// A reader with no buffer yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes of `range` in `source`.
    ///
    /// # Errors
    ///
    /// [`ReadError::OutOfBounds`] if `range` is not inside the source (or ends before
    /// it starts), and [`ReadError::Backend`] if the source failed, or if the buffer
    /// for a range of this length cannot be allocated (the allocation error is the
    /// cause).
    pub fn read<'a, S: ByteSource + ?Sized>(
        &'a mut self,
        source: &'a S,
        range: Range<u64>,
    ) -> Result<&'a [u8], ReadError> {
        let source_len = source.len();
        let out_of_bounds = || ReadError::OutOfBounds {
            offset: range.start,
            len: range.end.saturating_sub(range.start),
            source_len,
        };
        if range.start > range.end || range.end > source_len {
            return Err(out_of_bounds());
        }
        if let Some(bytes) = source.slice(range.clone()) {
            return Ok(bytes);
        }
        let len = usize::try_from(range.end - range.start)
            .map_err(|_| ReadError::Backend("segment is larger than the address space".into()))?;
        if self.buf.len() < len {
            let rounded = len.checked_next_multiple_of(SEGMENT_ALIGN).unwrap_or(len);
            // Drop the old buffer first, so that growing never holds both.
            self.buf = AlignedBuf::default();
            self.buf = AlignedBuf::try_zeroed(rounded).map_err(|e| ReadError::Backend(e.into()))?;
        }
        let buf = &mut self.buf.as_mut_slice()[..len];
        source.read_at(range.start, buf)?;
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemorySource, widen};

    /// A source without `as_slice`, so that the reader's buffer is used.
    struct Copying(Vec<u8>);

    impl ByteSource for Copying {
        fn len(&self) -> u64 {
            widen(self.0.len())
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            MemorySource::new(self.0.as_slice()).read_at(offset, buf)
        }
    }

    /// The buffer grows in whole aligned blocks to the longest range read, and stays
    /// empty for a source that hands out its bytes in place.
    #[test]
    fn the_buffer_grows_in_aligned_blocks_and_only_for_a_copying_source() {
        let bytes: Vec<u8> = (0..3 * SEGMENT_ALIGN).map(|i| i.to_le_bytes()[0]).collect();
        let source = Copying(bytes.clone());
        let mut reader = SegmentReader::new();
        assert_eq!(reader.read(&source, 5..9).unwrap(), &bytes[5..9]);
        assert_eq!(reader.buf.len(), SEGMENT_ALIGN);
        assert_eq!(reader.read(&source, 1..9000).unwrap(), &bytes[1..9000]);
        assert_eq!(reader.buf.len(), 3 * SEGMENT_ALIGN);
        assert_eq!(reader.read(&source, 7..7).unwrap(), &[] as &[u8]);

        let mut reader = SegmentReader::new();
        let _ = reader
            .read(&MemorySource::new(bytes.as_slice()), 10..20)
            .unwrap();
        assert!(reader.buf.is_empty());
    }
}
