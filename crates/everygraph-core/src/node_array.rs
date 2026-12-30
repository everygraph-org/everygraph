// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`NodeArray`]: a fixed-length array of per-node or per-entry state, every byte of it
//! reserved.

mod fill;

use std::alloc::Allocator;
use std::fmt;
use std::num::NonZeroUsize;
use std::ops::{Index, IndexMut, Range};

use crate::memory::{Memory, MemoryError, MemoryKind};
use crate::{MAX_ALLOCATION_BYTES, Reservation, SegVec, par, widen};

/// The segment rule of ADR 0002: the most bytes in one segment of a [`NodeArray`] or a
/// [`SegVec`](crate::SegVec). On 64-bit targets an array is one segment as large as the
/// budget allows; the limit is the largest allocation Rust makes, `isize::MAX` bytes. On
/// 32-bit targets (wasm32) it is [`MAX_ALLOCATION_BYTES`], because wasm32 refuses a
/// single allocation above 2 GiB.
pub const MAX_SEGMENT_BYTES: u64 = if cfg!(target_pointer_width = "64") {
    widen(usize::MAX >> 1)
} else {
    MAX_ALLOCATION_BYTES
};

/// One allocation of a [`NodeArray`], from the accountant's [`Pages`](crate::Pages).
type Segment<T> = Vec<T, &'static (dyn Allocator + Sync)>;

/// Elements per task when an array is made or filled.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// Where the pages of a [`NodeArray`] live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Placement {
    /// Each page lives on the memory node of the thread that writes it first. Arrays are
    /// filled in parallel, so their pages spread over the threads that run the work.
    #[default]
    FirstTouch,
}

/// A fixed-length array of per-node or per-entry state: plain values (`NodeArray<f64>`)
/// or atomics (`NodeArray<AtomicU32>`). Every byte is reserved against a [`Memory`]
/// budget before it is allocated, and the reservation is released on drop.
///
/// **Made once, in parallel.** The length is set when the array is made and never
/// changes, so the array never holds an old and a new buffer at once. The elements are
/// written in parallel when it is made, which places its pages ([`Placement`]). A vector
/// that grows is a [`SegVec`](crate::SegVec). Both take their memory from the
/// accountant's [`Pages`](crate::Pages) ([`Memory::pages`]).
///
/// **Elements own no memory**: a type that needs drop (a `Vec`, a `String`) would
/// allocate outside the budget. There is no `Clone`, which would be an untracked copy.
///
/// **The segment rule** (ADR 0002) is [`MAX_SEGMENT_BYTES`], and
/// [`try_from_fn`](Self::try_from_fn) applies it. On 64-bit targets the array is one
/// segment, as large as it needs, limited only by the budget. On 32-bit targets
/// (wasm32) its segments hold at most 1 GiB.
/// [`try_from_fn_segmented`](Self::try_from_fn_segmented) makes smaller segments on any
/// target, for tests. Element `i` lives in segment `i >> k` at offset `i & (2^k − 1)`;
/// every segment but the last holds `2^k` elements.
///
/// **Pages.** The reservation is what the accountant's [`Pages`](crate::Pages) hold for
/// the segments: each segment's bytes rounded up to the pages the backend maps for it
/// ([`Pages::rounding`](crate::Pages::rounding)). An array is reserved whole before
/// any page is allocated, so where the system commits memory when it is allocated
/// (Windows), the ledger has counted every committed byte first.
///
/// **Hot loops** take [`as_slice`](Self::as_slice) once and index the slice: for an
/// array made by `try_from_fn` on a 64-bit target it is always the whole array.
/// Indexing the array (`a[i]`) costs what a slice index costs within the first segment.
///
/// **Indices** are `usize`, so node ids wider than `u32` need no change here. Kernels
/// index with their own checked node type, through the slice.
///
/// A result must not depend on where segments end (ADR 0014): their length depends
/// on the target and on `size_of::<T>()`.
pub struct NodeArray<T> {
    /// Elements `0..min(len, 2^bits)`: all of them under the 64-bit rule.
    first: Segment<T>,
    /// The other segments, in order.
    rest: Vec<Segment<T>>,
    len: usize,
    bits: u32,
    placement: Placement,
    // Dropped after the segments: memory is freed before it is given back.
    reservation: Reservation,
}

impl<T> NodeArray<T> {
    /// `k` of the segment rule on this target. Evaluating it rejects, at compile time, a
    /// zero-sized `T`, one that needs drop, and one larger than a segment.
    const SEGMENT_BITS: u32 = {
        let size = size_of::<T>() as u64;
        assert!(size > 0, "a NodeArray does not hold zero-sized types");
        assert!(
            !std::mem::needs_drop::<T>(),
            "a NodeArray holds elements that own no memory"
        );
        assert!(
            size <= MAX_SEGMENT_BYTES,
            "an element is larger than a segment"
        );
        (MAX_SEGMENT_BYTES / size).ilog2()
    };

    /// Bytes that `len` elements take, computed in `u64` so that a planner can ask
    /// about sizes this target cannot address. `None` if it does not fit in a `u64`.
    #[must_use]
    pub const fn bytes_for(len: u64) -> Option<u64> {
        len.checked_mul(size_of::<T>() as u64)
    }

    /// Number of elements.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether there are no elements.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Bytes reserved: the elements' size, rounded up to the pages that hold them.
    #[must_use]
    pub const fn reserved_bytes(&self) -> u64 {
        self.reservation.bytes()
    }

    /// What the memory is reserved for.
    #[must_use]
    pub const fn purpose(&self) -> &'static str {
        self.reservation.purpose()
    }

    /// Where the pages live.
    #[must_use]
    pub const fn placement(&self) -> Placement {
        self.placement
    }

    /// The elements as one slice, when they are in one segment: always for an array
    /// made by [`try_from_fn`](Self::try_from_fn) on a 64-bit target.
    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> Option<&[T]> {
        self.rest.is_empty().then_some(&self.first)
    }

    /// The elements as one mutable slice, when they are in one segment.
    #[inline]
    #[must_use]
    pub fn as_mut_slice(&mut self) -> Option<&mut [T]> {
        self.rest.is_empty().then_some(&mut self.first)
    }

    /// The slices holding the elements, in order: none for an empty array.
    pub fn segments(&self) -> impl Iterator<Item = &[T]> + '_ {
        let first = (!self.first.is_empty()).then_some(self.first.as_slice());
        first.into_iter().chain(self.rest.iter().map(Vec::as_slice))
    }

    /// The slices holding the elements, mutably, in order.
    pub fn segments_mut(&mut self) -> impl Iterator<Item = &mut [T]> + '_ {
        let first = (!self.first.is_empty()).then_some(self.first.as_mut_slice());
        first
            .into_iter()
            .chain(self.rest.iter_mut().map(Vec::as_mut_slice))
    }

    /// The elements in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        self.segments().flatten()
    }

    /// The element at `index`, if there is one.
    #[inline]
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&T> {
        match self.first.get(index) {
            Some(x) => Some(x),
            None => self
                .rest
                .get((index >> self.bits).checked_sub(1)?)?
                .get(index & self.mask()),
        }
    }

    /// The element at `index`, mutably, if there is one.
    #[inline]
    #[must_use]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index < self.first.len() {
            return self.first.get_mut(index);
        }
        let mask = self.mask();
        self.rest
            .get_mut((index >> self.bits).checked_sub(1)?)?
            .get_mut(index & mask)
    }

    const fn mask(&self) -> usize {
        (1 << self.bits) - 1
    }
}

impl<T: Send> NodeArray<T> {
    /// An array of `len` elements, element `i` being `f(i)`, written in parallel. The
    /// whole size is reserved before anything is allocated, so a refusal allocates
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`MemoryError::Budget`] if `len` elements do not fit in the budget;
    /// [`MemoryError::AllocationFailed`] if the allocator refused, or their size does
    /// not fit in a `u64`.
    pub fn try_from_fn<F>(
        memory: &Memory,
        purpose: &'static str,
        len: usize,
        f: F,
    ) -> Result<Self, MemoryError>
    where
        F: Fn(usize) -> T + Send + Sync,
    {
        Self::try_from_fn_segmented(memory, purpose, len, Self::SEGMENT_BITS, f)
    }

    /// [`try_from_fn`](Self::try_from_fn) in segments of `2^bits` elements. Tests use
    /// small segments to cross segment ends on every target; the product uses the
    /// target's rule.
    ///
    /// # Errors
    ///
    /// As [`try_from_fn`](Self::try_from_fn).
    ///
    /// # Panics
    ///
    /// If segments of `2^bits` elements are larger than the target's rule allows.
    pub fn try_from_fn_segmented<F>(
        memory: &Memory,
        purpose: &'static str,
        len: usize,
        bits: u32,
        f: F,
    ) -> Result<Self, MemoryError>
    where
        F: Fn(usize) -> T + Send + Sync,
    {
        Self::make(memory, purpose, len, bits, &|range: Range<usize>| {
            range.map(&f)
        })
    }

    /// An array of `len` elements written in parallel by chunks: the elements of each
    /// chunk `range` are the items of `chunk(range)`, in order. For values that a decoder
    /// gives faster in a run than one at a time.
    ///
    /// # Errors
    ///
    /// As [`try_from_fn`](Self::try_from_fn).
    ///
    /// # Panics
    ///
    /// If an iterator gives fewer items than its range.
    pub fn try_from_chunks<I, F>(
        memory: &Memory,
        purpose: &'static str,
        len: usize,
        chunk: F,
    ) -> Result<Self, MemoryError>
    where
        I: Iterator<Item = T>,
        F: Fn(Range<usize>) -> I + Send + Sync,
    {
        Self::make(memory, purpose, len, Self::SEGMENT_BITS, &chunk)
    }

    /// The array of `len` elements in segments of `2^bits`, made by chunks.
    fn make<I, F>(
        memory: &Memory,
        purpose: &'static str,
        len: usize,
        bits: u32,
        chunk: &F,
    ) -> Result<Self, MemoryError>
    where
        I: Iterator<Item = T>,
        F: Fn(Range<usize>) -> I + Sync,
    {
        assert!(
            bits <= Self::SEGMENT_BITS,
            "segments of 2^{bits} elements of {} bytes are larger than this target allows",
            size_of::<T>()
        );
        let failed = |elements: usize| MemoryError::AllocationFailed {
            purpose,
            bytes: Self::bytes_for(widen(elements)).unwrap_or(u64::MAX),
        };
        let pages = memory.pages();
        let segment_len = 1_usize << bits;
        let (full, last) = (len / segment_len, len % segment_len);
        let rounding = pages.rounding();
        let held = |elements: usize| Self::bytes_for(widen(elements)).map(|b| rounding.block(b));
        let bytes = held(segment_len)
            .and_then(|b| b.checked_mul(widen(full)))
            .zip(held(last))
            .and_then(|(a, b)| a.checked_add(b))
            .ok_or_else(|| failed(len))?;
        let reservation = memory.reserve(purpose, MemoryKind::Anonymous, bytes)?;
        let allocator = pages.allocator();
        let segment = |start: usize| {
            let size = (len - start).min(segment_len);
            fill::segment(allocator, start, size, chunk).ok_or_else(|| failed(size))
        };
        let first = segment(0)?;
        let mut rest = Vec::new();
        let others = len.div_ceil(segment_len).saturating_sub(1);
        rest.try_reserve_exact(others).map_err(|_| failed(len))?;
        for s in 1..=others {
            rest.push(segment(s << bits)?);
        }
        Ok(Self {
            first,
            rest,
            len,
            bits,
            placement: Placement::FirstTouch,
            reservation,
        })
    }
}

/// The same elements where they are, in the reservation of the vector: also the room that it
/// has left.
impl<T: Copy> From<SegVec<T>> for NodeArray<T> {
    fn from(vector: SegVec<T>) -> Self {
        let (mut segments, len, bits, reservation) = vector.into_parts();
        // Segments without an element are after the others.
        segments.truncate(len.div_ceil(1 << bits));
        let mut segments = segments.into_iter();
        Self {
            first: (segments.next())
                .unwrap_or_else(|| Vec::new_in(reservation.memory().pages().allocator())),
            rest: segments.collect(),
            len,
            bits,
            placement: Placement::FirstTouch,
            reservation,
        }
    }
}

impl<T: Copy + Send + Sync> NodeArray<T> {
    /// Sets every element to `value`, in parallel.
    pub fn fill(&mut self, value: T) {
        for segment in self.segments_mut() {
            par::for_each_chunk_mut(segment, GRAIN, |_, chunk| chunk.fill(value));
        }
    }
}

impl<T> Index<usize> for NodeArray<T> {
    type Output = T;

    #[inline]
    fn index(&self, index: usize) -> &T {
        match self.get(index) {
            Some(x) => x,
            None => panic!(
                "index {index} out of bounds for a NodeArray of length {}",
                self.len
            ),
        }
    }
}

impl<T> IndexMut<usize> for NodeArray<T> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut T {
        let len = self.len;
        match self.get_mut(index) {
            Some(x) => x,
            None => panic!("index {index} out of bounds for a NodeArray of length {len}"),
        }
    }
}

impl<T> fmt::Debug for NodeArray<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeArray")
            .field("purpose", &self.purpose())
            .field("len", &self.len)
            .field(
                "segments",
                &(usize::from(!self.first.is_empty()) + self.rest.len()),
            )
            .field("placement", &self.placement)
            .field("reserved_bytes", &self.reserved_bytes())
            .finish()
    }
}
