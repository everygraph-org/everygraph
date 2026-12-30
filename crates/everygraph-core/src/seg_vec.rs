// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`SegVec`]: a vector made of fixed-size segments, every byte of it reserved.

use std::alloc::Allocator;
use std::fmt;
use std::num::NonZeroUsize;
use std::ops::{Index, IndexMut, Range};

use crate::memory::{Memory, MemoryError, MemoryKind, Reservation};
use crate::par::{self, Columns};
use crate::{MAX_SEGMENT_BYTES, widen};

/// The largest buffer that code which cuts its work by bytes allocates at once, on
/// every target: 1 GiB. It is the segment of wasm32 ([`MAX_SEGMENT_BYTES`]): wasm32
/// refuses any single allocation above 2 GiB (ADR 0002), and a 1 GiB ceiling leaves room
/// for the allocator's own rounding. Arrays of per-node and per-entry state follow
/// [`MAX_SEGMENT_BYTES`] instead.
pub const MAX_ALLOCATION_BYTES: u64 = 1 << 30;

/// Smallest capacity a growing vector allocates, in elements.
const MIN_GROWTH: usize = 4;

/// One allocation of a [`SegVec`], from the accountant's [`Pages`](crate::Pages).
type Segment<T> = Vec<T, &'static (dyn Allocator + Sync)>;

/// A vector of `T` that grows, stored as segments of `2^k` elements, each one allocation
/// of at most [`MAX_SEGMENT_BYTES`], with every byte of capacity reserved against a
/// [`Memory`] budget before it is allocated.
///
/// **Accounting.** The reservation always equals the capacity in bytes. Growth reserves
/// before it allocates — including, when the last segment is reallocated, the moment
/// when the old and the new buffer both exist — and a growth that does not fit is
/// refused before anything is allocated. There is no `Clone` (an untracked copy) and no
/// access to the segments as `Vec`s (untracked growth): [`try_clone`](Self::try_clone)
/// reserves, and segments are lent out as slices. Dropping the vector releases its
/// reservation. Segments are allocated from the accountant's
/// [`Pages`](crate::Pages) ([`Memory::pages`]).
///
/// **Elements are `Copy`**: an element that owned heap memory (a `Vec`, a `String`)
/// would allocate it outside the budget, through every clone and push.
///
/// **Layout.** Element `i` lives in segment `i >> k` at offset `i & (2^k − 1)`. Every
/// segment but the last holds exactly `2^k` elements. By default `k` is the largest
/// that keeps a segment within [`MAX_SEGMENT_BYTES`], the segment rule of ADR 0002: on
/// 64-bit targets the vector is one segment, which grows by doubling; on wasm32 it has
/// segments of 1 GiB (`2^28` elements of a 4-byte type). [`as_slice`](Self::as_slice)
/// gives one slice to code that wants one, whenever the vector is one segment.
///
/// **Hot loops** iterate over slices: [`segments`](Self::segments),
/// [`range_slices`](Self::range_slices) (the parts of an index range, usually one), and
/// [`for_each_chunk_mut`](Self::for_each_chunk_mut) for parallel writes. Inside a slice
/// the compiler removes bounds checks as for any slice. Indexing (`v[i]`) costs what a
/// slice index costs within the first segment; beyond it, a shift, a mask, a load of
/// the segment's address and two bounds checks. Random access spread over many
/// segments is much slower than over one (ADR 0002).
///
/// A result must not depend on where segments end: their length depends on
/// `size_of::<T>()`, and code that reduces per segment would change its answer with it
/// (ADR 0014). Chunks of [`for_each_chunk_mut`](Self::for_each_chunk_mut) and of
/// [`par`] are placed by the grain only.
pub struct SegVec<T: Copy> {
    // Dropped before the reservation: memory is freed before it is given back.
    segments: Vec<Segment<T>>,
    len: usize,
    bits: u32,
    reservation: Reservation,
}

impl<T: Copy> SegVec<T> {
    /// `k` of the default layout: the largest segment within [`MAX_SEGMENT_BYTES`].
    /// Evaluating it rejects, at compile time, a zero-sized `T` and one larger than a
    /// segment.
    const MAX_BITS: u32 = {
        let size = size_of::<T>() as u64;
        assert!(size > 0, "SegVec does not hold zero-sized types");
        assert!(
            size <= MAX_SEGMENT_BYTES,
            "an element is larger than a segment"
        );
        (MAX_SEGMENT_BYTES / size).ilog2()
    };

    /// An empty vector, allocating nothing, whose memory will be reserved for `purpose`.
    pub fn new(memory: &Memory, purpose: &'static str) -> Self {
        Self::with_segment_bits(memory, purpose, Self::MAX_BITS)
    }

    /// An empty vector with segments of `2^bits` elements. Smaller segments than the
    /// default are for tests, and for callers that want memory to grow in smaller
    /// steps.
    ///
    /// # Panics
    ///
    /// If a segment of `2^bits` elements would exceed [`MAX_SEGMENT_BYTES`].
    pub fn with_segment_bits(memory: &Memory, purpose: &'static str, bits: u32) -> Self {
        assert!(
            bits <= Self::MAX_BITS,
            "segments of 2^{bits} elements of {} bytes exceed MAX_SEGMENT_BYTES",
            size_of::<T>()
        );
        Self {
            segments: Vec::new(),
            len: 0,
            bits,
            reservation: Reservation::empty(memory, purpose, MemoryKind::Anonymous),
        }
    }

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

    /// Elements that fit without allocating.
    #[must_use]
    pub fn capacity(&self) -> usize {
        match self.segments.len() {
            0 => 0,
            n => ((n - 1) << self.bits) + self.segments[n - 1].capacity(),
        }
    }

    /// Bytes reserved, which is the capacity in bytes.
    #[must_use]
    pub const fn reserved_bytes(&self) -> u64 {
        self.reservation.bytes()
    }

    /// What the memory is reserved for.
    #[must_use]
    pub const fn purpose(&self) -> &'static str {
        self.reservation.purpose()
    }

    /// Elements per segment: a power of two.
    #[must_use]
    pub const fn segment_len(&self) -> usize {
        1 << self.bits
    }

    /// The slices holding the elements, in order: every one but the last is
    /// [`segment_len`](Self::segment_len) long, and none is empty.
    pub fn segments(&self) -> impl ExactSizeIterator<Item = &[T]> + '_ {
        self.segments[..self.used_segments()]
            .iter()
            .map(Vec::as_slice)
    }

    /// The slices holding the elements, mutably, in order.
    pub fn segments_mut(&mut self) -> impl ExactSizeIterator<Item = &mut [T]> + '_ {
        let used = self.used_segments();
        self.segments[..used].iter_mut().map(Vec::as_mut_slice)
    }

    /// The elements as one slice, when they are in a single segment (always the case
    /// below [`segment_len`](Self::segment_len) elements).
    #[must_use]
    pub fn as_slice(&self) -> Option<&[T]> {
        match self.used_segments() {
            0 => Some(&[]),
            1 => Some(&self.segments[0]),
            _ => None,
        }
    }

    /// The elements as one mutable slice, when they are in a single segment.
    #[must_use]
    pub fn as_mut_slice(&mut self) -> Option<&mut [T]> {
        match self.used_segments() {
            0 => Some(&mut []),
            1 => Some(&mut self.segments[0]),
            _ => None,
        }
    }

    /// The element at `index`, if there is one.
    #[must_use]
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        if let Some(first) = self.segments.first() {
            if index < first.len() {
                return first.get(index);
            }
        }
        self.segments
            .get(index >> self.bits)?
            .get(index & self.mask())
    }

    /// The element at `index`, mutably, if there is one.
    #[must_use]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        let mask = self.mask();
        self.segments
            .get_mut(index >> self.bits)?
            .get_mut(index & mask)
    }

    /// The elements in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        self.segments().flatten()
    }

    /// The elements of `range` as consecutive slices: one, unless the range crosses
    /// the end of a segment.
    ///
    /// # Panics
    ///
    /// If the range is decreasing or ends beyond [`len`](Self::len), as slice indexing
    /// does.
    pub fn range_slices(&self, range: Range<usize>) -> impl Iterator<Item = &[T]> + '_ {
        assert!(
            range.start <= range.end && range.end <= self.len,
            "range {range:?} out of bounds for a SegVec of length {}",
            self.len
        );
        let Range { mut start, end } = range;
        std::iter::from_fn(move || {
            if start == end {
                return None;
            }
            let segment = &self.segments[start >> self.bits];
            let offset = start & self.mask();
            let take = (end - start).min(segment.len() - offset);
            start += take;
            Some(&segment[offset..offset + take])
        })
    }

    /// Calls `f(start, chunk)` for chunks of `grain` elements, possibly in parallel,
    /// where `start` is the index of the chunk's first element: chunk `i` covers
    /// `i * grain .. min((i + 1) * grain, len)`, exactly as
    /// [`par::for_each_chunk_mut`] on a flat slice.
    ///
    /// # Panics
    ///
    /// If `grain` does not divide [`segment_len`](Self::segment_len) (a power of two: the
    /// grain must be a power of two no larger), so that no chunk straddles two segments. This is checked
    /// whatever the length, so that a wrong grain fails on small inputs too.
    pub fn for_each_chunk_mut<F>(&mut self, grain: NonZeroUsize, f: F)
    where
        T: Send,
        F: Fn(usize, &mut [T]) + Send + Sync,
    {
        let segment_len = self.segment_len();
        assert!(
            grain.is_power_of_two() && grain.get() <= segment_len,
            "a grain of {grain} does not divide segments of {segment_len} elements"
        );
        for (index, segment) in self.segments_mut().enumerate() {
            let base = index * segment_len;
            par::for_each_chunk_mut(segment, grain, |start, chunk| f(base + start, chunk));
        }
    }

    /// Calls `f(i, rows offsets[i]..offsets[i + 1])` for each `i` below
    /// `offsets.len() - 1`, possibly in parallel: [`SegColumns::for_each_range_mut`] on
    /// one vector, which states the rules.
    ///
    /// # Errors
    ///
    /// As [`SegColumns::for_each_range_mut`].
    ///
    /// # Panics
    ///
    /// As [`SegColumns::for_each_range_mut`].
    pub fn for_each_range_mut<O, F>(
        &mut self,
        offsets: &[O],
        grain: NonZeroUsize,
        f: F,
    ) -> Result<(), MemoryError>
    where
        T: Send + 'static,
        O: Copy + Sync,
        usize: TryFrom<O>,
        F: Fn(usize, &mut [T]) + Send + Sync,
    {
        SegColumns::for_each_range_mut(self, offsets, grain, f)
    }

    /// Reserves room for at least `additional` more elements, exactly as many as
    /// asked.
    ///
    /// # Errors
    ///
    /// [`MemoryError::Budget`] if the budget does not have room, before anything is
    /// allocated; [`MemoryError::AllocationFailed`] if the allocator refused. The
    /// vector's elements are unchanged either way.
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), MemoryError> {
        let target = self
            .len
            .checked_add(additional)
            .ok_or_else(|| self.unaddressable())?;
        self.grow_to(target)
    }

    /// Appends `value`, growing as a `Vec` would (doubling within the first segment,
    /// then one segment at a time).
    ///
    /// # Errors
    ///
    /// As [`try_reserve`](Self::try_reserve); `value` is dropped then.
    pub fn try_push(&mut self, value: T) -> Result<(), MemoryError> {
        let needed = self
            .len
            .checked_add(1)
            .ok_or_else(|| self.unaddressable())?;
        self.grow_to(self.amortized(needed))?;
        let index = self.len;
        self.segments[index >> self.bits].push(value);
        self.len += 1;
        Ok(())
    }

    /// Shortens the vector to `len` elements, keeping the capacity (and its
    /// reservation). Nothing happens if it is not longer.
    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        let bits = self.bits;
        for (index, segment) in self.segments.iter_mut().enumerate() {
            segment.truncate(len.saturating_sub(index << bits));
        }
        self.len = len;
    }

    /// Removes every element, keeping the capacity.
    pub fn clear(&mut self) {
        self.truncate(0);
    }

    /// Its segments, its length, the bits of a segment and its reservation.
    pub(crate) fn into_parts(self) -> (Vec<Segment<T>>, usize, u32, Reservation) {
        (self.segments, self.len, self.bits, self.reservation)
    }

    /// Frees the capacity beyond the length, and its reservation. Shrinking the last
    /// segment may move it, so it is shrunk only if the budget has room for the
    /// smaller copy next to the old one; otherwise that segment keeps its capacity.
    pub fn shrink_to_fit(&mut self) {
        let used = self.used_segments();
        while self.segments.len() > used {
            if let Some(segment) = self.segments.pop() {
                let bytes = Self::bytes_of(segment.capacity());
                drop(segment);
                self.reservation.shrink(bytes);
            }
        }
        self.shrink_last();
    }

    /// Bytes of `elements` elements; only for counts that fit in memory, whose size
    /// cannot overflow a `u64`.
    const fn bytes_of(elements: usize) -> u64 {
        widen(elements) * (size_of::<T>() as u64)
    }

    const fn mask(&self) -> usize {
        self.segment_len() - 1
    }

    fn used_segments(&self) -> usize {
        self.len.div_ceil(self.segment_len())
    }

    fn unaddressable(&self) -> MemoryError {
        MemoryError::AllocationFailed {
            purpose: self.purpose(),
            bytes: u64::MAX,
        }
    }

    /// The capacity to grow to when `needed` elements must fit and more will follow.
    fn amortized(&self, needed: usize) -> usize {
        let segment_len = self.segment_len();
        let capacity = self.capacity();
        if needed <= capacity {
            capacity
        } else if needed <= segment_len {
            needed
                .max(capacity.saturating_mul(2))
                .max(MIN_GROWTH)
                .min(segment_len)
        } else {
            // Round up to whole segments: one more segment at a time, not twice the
            // memory.
            needed
                .checked_next_multiple_of(segment_len)
                .unwrap_or(needed)
        }
    }

    /// Makes the capacity exactly `target` elements if it is less, reserving first.
    fn grow_to(&mut self, target: usize) -> Result<(), MemoryError> {
        let capacity = self.capacity();
        if target <= capacity {
            return Ok(());
        }
        let segment_len = self.segment_len();
        let Some(target_bytes) = Self::bytes_for(widen(target)) else {
            return Err(self.unaddressable());
        };
        let growth = target_bytes - Self::bytes_of(capacity);

        // The last segment, if it is not full-sized, is reallocated: its old buffer
        // exists next to the new one until the data has moved, so that is reserved
        // too. A refusal here comes before anything is allocated.
        let base = self.segments.len().saturating_sub(1) << self.bits;
        let reallocated = self
            .segments
            .last()
            .map(Vec::capacity)
            .filter(|&last| last < segment_len);
        let transient = reallocated.map_or(0, Self::bytes_of);
        let Some(planned) = growth.checked_add(transient) else {
            return Err(self.unaddressable());
        };
        self.reservation.try_grow(planned)?;
        let mut pending = planned;

        let mut covered = capacity;
        if let (Some(old), Some(last)) = (reallocated, self.segments.last_mut()) {
            let new = (target - base).min(segment_len);
            if last.try_reserve_exact(new - last.len()).is_err() {
                self.reservation.shrink(pending);
                return Err(self.allocation_failed(new));
            }
            // The old buffer is gone; what is left pending is the new segments.
            pending -= Self::bytes_of(new - old) + transient;
            self.reservation.shrink(transient);
            covered = base + new;
        }
        while covered < target {
            let size = (target - covered).min(segment_len);
            let mut segment = Vec::new_in(self.allocator());
            if self.segments.try_reserve(1).is_err() || segment.try_reserve_exact(size).is_err() {
                self.reservation.shrink(pending);
                return Err(self.allocation_failed(size));
            }
            self.segments.push(segment);
            pending -= Self::bytes_of(size);
            covered += size;
        }
        debug_assert_eq!(pending, 0);
        Ok(())
    }

    /// Shrinks the last segment to its length if the budget has room for the smaller
    /// buffer next to the old one while the allocator moves it; otherwise keeps it.
    fn shrink_last(&mut self) {
        let Some(last) = self.segments.last_mut() else {
            return;
        };
        let (len, capacity) = (last.len(), last.capacity());
        if len == capacity || self.reservation.try_grow(Self::bytes_of(len)).is_err() {
            return;
        }
        // `shrink_to` is not fallible: if the allocator cannot give the smaller buffer,
        // the process aborts, as for any reallocation in `std`.
        last.shrink_to(len);
        self.reservation.shrink(Self::bytes_of(capacity));
    }

    fn allocator(&self) -> &'static (dyn Allocator + Sync) {
        self.reservation.memory().pages().allocator()
    }

    fn allocation_failed(&self, elements: usize) -> MemoryError {
        MemoryError::AllocationFailed {
            purpose: self.purpose(),
            bytes: Self::bytes_of(elements),
        }
    }
}

impl<T: Copy> SegVec<T> {
    /// Makes the length `len`, appending copies of `value` or truncating.
    ///
    /// # Errors
    ///
    /// As [`try_reserve`](Self::try_reserve), with the elements unchanged.
    pub fn try_resize(&mut self, len: usize, value: T) -> Result<(), MemoryError> {
        if len <= self.len {
            self.truncate(len);
            return Ok(());
        }
        self.grow_to(len)?;
        let bits = self.bits;
        for (index, segment) in self.segments.iter_mut().enumerate() {
            let wanted = len.saturating_sub(index << bits).min(1 << bits);
            if segment.len() < wanted {
                segment.resize(wanted, value);
            }
        }
        self.len = len;
        Ok(())
    }

    /// Appends copies of `values`.
    ///
    /// # Errors
    ///
    /// As [`try_push`](Self::try_push), with the elements unchanged.
    pub fn try_extend_from_slice(&mut self, values: &[T]) -> Result<(), MemoryError> {
        let needed = self
            .len
            .checked_add(values.len())
            .ok_or_else(|| self.unaddressable())?;
        self.grow_to(self.amortized(needed))?;
        let mut rest = values;
        while !rest.is_empty() {
            let room = self.segment_len() - (self.len & self.mask());
            let segment = &mut self.segments[self.len >> self.bits];
            // Bounded by the segment's length too, so that an allocator giving more
            // capacity than asked cannot put an element in the wrong segment.
            let room = room.min(segment.capacity() - segment.len());
            let (now, later) = rest.split_at(rest.len().min(room));
            segment.extend_from_slice(now);
            self.len += now.len();
            rest = later;
        }
        Ok(())
    }

    /// A copy, reserved for the same purpose with exactly the length as capacity.
    ///
    /// # Errors
    ///
    /// As [`try_reserve`](Self::try_reserve).
    pub fn try_clone(&self) -> Result<Self, MemoryError> {
        let mut copy =
            Self::with_segment_bits(self.reservation.memory(), self.purpose(), self.bits);
        copy.grow_to(self.len)?;
        for segment in self.segments() {
            copy.try_extend_from_slice(segment)?;
        }
        Ok(copy)
    }

    /// Sets every element to `value`.
    pub fn fill(&mut self, value: T) {
        for segment in self.segments_mut() {
            segment.fill(value);
        }
    }
}

/// The row slices of segmented columns, for any borrow: `&mut [T]` for a
/// [`SegVec<T>`], a pair of them for a pair. It names the type that
/// [`SegColumns::for_each_range_mut`] lends to its closure.
pub trait SegRows {
    /// The slices, borrowed for `'s`.
    type Rows<'s>: Columns;
}

impl<T: Copy + Send + 'static> SegRows for SegVec<T> {
    type Rows<'s> = &'s mut [T];
}

impl<A: SegRows, B: SegRows> SegRows for (A, B) {
    type Rows<'s> = (A::Rows<'s>, B::Rows<'s>);
}

/// The rows of `S`, borrowed for `'s`.
type RowsOf<'s, S> = <<S as SegColumns>::Of as SegRows>::Rows<'s>;

/// Segmented columns of equal length: `&mut SegVec<T>`, or a pair of [`SegColumns`]
/// (nest pairs for more). All columns must have the same segment length (make them
/// with the same [`SegVec::with_segment_bits`]), so that their segments end at the same
/// rows. Element types are plain data (`'static`).
pub trait SegColumns: Send + Sized {
    /// The [`SegRows`] that names the lent slices.
    type Of: SegRows;
    /// Buffers that hold one range of every column, with their reservation.
    type Scratch: Send;

    /// Number of rows.
    ///
    /// # Panics
    ///
    /// For a pair, if the columns have different lengths.
    fn rows(&self) -> usize;

    /// Rows per segment.
    ///
    /// # Panics
    ///
    /// For a pair, if the columns have different segment lengths.
    fn segment_rows(&self) -> usize;

    /// The rows of `range`, cut at segment ends: one piece per segment it touches.
    ///
    /// # Panics
    ///
    /// If the range is decreasing or ends beyond [`rows`](Self::rows).
    fn parts(&mut self, range: Range<usize>) -> Vec<RowsOf<'_, Self>>;

    /// Empty buffers with room for `rows` rows, reserved before they are allocated.
    ///
    /// # Errors
    ///
    /// [`MemoryError::Budget`] if they do not fit; [`MemoryError::AllocationFailed`] if
    /// `rows` is larger than a segment or the allocator refused.
    fn scratch(&self, rows: usize) -> Result<Self::Scratch, MemoryError>;

    /// Copies the rows of `range` into `scratch`, replacing what it held.
    fn load(&self, range: Range<usize>, scratch: &mut Self::Scratch);

    /// The rows held in `scratch`.
    fn lend(scratch: &mut Self::Scratch) -> RowsOf<'_, Self>;

    /// Copies the rows of `scratch` back, from row `start` on.
    fn store(&mut self, start: usize, scratch: &Self::Scratch);

    /// Calls `f(i, rows offsets[i]..offsets[i + 1])` for each `i` below
    /// `offsets.len() - 1`, possibly in parallel: [`par::for_each_range_mut`] for
    /// segmented columns, with the same rules for the offsets and the grain. The
    /// segments run in parallel with each other.
    ///
    /// A range that crosses the end of a segment cannot be lent in place. It is copied
    /// into a scratch buffer, `f` runs on the copy, and the copy is written back. These
    /// calls run one after the other on the calling thread. There is at most one such
    /// range per segment end. The buffer is as long as the longest of them, and is
    /// reserved before `f` is called for any range.
    ///
    /// # Errors
    ///
    /// [`MemoryError::Budget`] if the scratch buffer does not fit, and
    /// [`MemoryError::AllocationFailed`] if a range is longer than a segment (it can
    /// never be one slice) or the allocator refused; in all cases before `f` is called.
    ///
    /// # Panics
    ///
    /// If an offset is smaller than the one before it, or the last is larger than
    /// [`rows`](Self::rows), before `f` is called.
    fn for_each_range_mut<O, F>(
        mut self,
        offsets: &[O],
        grain: NonZeroUsize,
        f: F,
    ) -> Result<(), MemoryError>
    where
        O: Copy + Sync,
        usize: TryFrom<O>,
        F: for<'s> Fn(usize, RowsOf<'s, Self>) + Send + Sync,
    {
        const CHECK_GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).unwrap();
        let Some(ranges) = offsets.len().checked_sub(1) else {
            return Ok(());
        };
        let (len, segment_len) = (self.rows(), self.segment_rows());
        let at = |i| par::offset_at(offsets, i);
        let sorted = par::map_ranges(ranges, CHECK_GRAIN, |mut r| r.all(|i| at(i) <= at(i + 1)));
        assert!(
            sorted.into_iter().all(|ok| ok) && at(ranges) <= len,
            "offsets decrease or end beyond columns of length {len}"
        );

        // Each range goes to the segment it starts in. The last range of a segment may
        // cross its end; it goes through the scratch buffer. The last segment takes the
        // remaining ranges, also the empty ones at `len`.
        let segments = len.div_ceil(segment_len).max(1);
        let mut inner = Vec::with_capacity(segments);
        let mut crossing = Vec::new();
        let mut low = 0;
        for segment in 1..=segments {
            let mut high = ranges;
            if segment < segments {
                let end = segment * segment_len;
                high = offsets
                    .partition_point(|&o| usize::try_from(o).unwrap_or(usize::MAX) < end)
                    .clamp(low, ranges);
                if high > low && at(high) > end {
                    inner.push(low..high - 1);
                    crossing.push(high - 1);
                    low = high;
                    continue;
                }
            }
            inner.push(low..high);
            low = high;
        }
        let longest = crossing
            .iter()
            .map(|&i| at(i + 1) - at(i))
            .max()
            .unwrap_or(0);
        let mut scratch = self.scratch(longest)?;

        let mut jobs = Vec::with_capacity(segments);
        let parts = self
            .parts(0..len)
            .into_iter()
            .chain(std::iter::repeat_with(Default::default));
        for ((segment, range), part) in inner.into_iter().enumerate().zip(parts) {
            if !range.is_empty() {
                let (start, end, base) = (at(range.start), at(range.end), segment * segment_len);
                let part = part.split_rows(end - base).0.split_rows(start - base).1;
                jobs.push((part, start, range));
            }
        }
        par::for_each_chunk_mut(&mut jobs, NonZeroUsize::MIN, |_, job| {
            let (part, start, range) = std::mem::take(&mut job[0]);
            let offsets = &offsets[range.start..=range.end];
            par::ranges_mut(part, start, offsets, range.start, grain.get(), &f);
        });
        drop(jobs);
        for i in crossing {
            let range = at(i)..at(i + 1);
            self.load(range.clone(), &mut scratch);
            f(i, Self::lend(&mut scratch));
            self.store(range.start, &scratch);
        }
        Ok(())
    }
}

impl<T: Copy + Send + 'static> SegColumns for &mut SegVec<T> {
    type Of = SegVec<T>;
    type Scratch = (Segment<T>, Reservation);

    fn rows(&self) -> usize {
        self.len
    }

    fn segment_rows(&self) -> usize {
        SegVec::segment_len(self)
    }

    fn parts(&mut self, range: Range<usize>) -> Vec<&mut [T]> {
        assert!(
            range.start <= range.end && range.end <= self.len,
            "range {range:?} out of bounds for a SegVec of length {}",
            self.len
        );
        let bits = self.bits;
        let mut parts = Vec::new();
        for (index, segment) in self.segments_mut().enumerate() {
            let base = index << bits;
            let (low, high) = (range.start.max(base), range.end.min(base + segment.len()));
            if low < high {
                parts.push(&mut segment[low - base..high - base]);
            }
        }
        parts
    }

    fn scratch(&self, rows: usize) -> Result<Self::Scratch, MemoryError> {
        if rows > SegVec::segment_len(self) {
            return Err(self.allocation_failed(rows));
        }
        let memory = self.reservation.memory();
        let bytes = SegVec::<T>::bytes_of(rows);
        let reservation = memory.reserve(self.purpose(), MemoryKind::Anonymous, bytes)?;
        let mut buffer = Vec::new_in(self.allocator());
        buffer
            .try_reserve_exact(rows)
            .map_err(|_| self.allocation_failed(rows))?;
        Ok((buffer, reservation))
    }

    fn load(&self, range: Range<usize>, scratch: &mut Self::Scratch) {
        scratch.0.clear();
        for part in self.range_slices(range) {
            scratch.0.extend_from_slice(part);
        }
    }

    fn lend(scratch: &mut Self::Scratch) -> &mut [T] {
        &mut scratch.0
    }

    fn store(&mut self, start: usize, scratch: &Self::Scratch) {
        let mut rest = &scratch.0[..];
        for part in self.parts(start..start + rest.len()) {
            let (now, later) = rest.split_at(part.len());
            part.copy_from_slice(now);
            rest = later;
        }
    }
}

impl<A: SegColumns, B: SegColumns> SegColumns for (A, B) {
    type Of = (A::Of, B::Of);
    type Scratch = (A::Scratch, B::Scratch);

    fn rows(&self) -> usize {
        let rows = self.0.rows();
        assert_eq!(rows, self.1.rows(), "columns of different lengths");
        rows
    }

    fn segment_rows(&self) -> usize {
        let rows = self.0.segment_rows();
        assert_eq!(
            rows,
            self.1.segment_rows(),
            "columns of different segment lengths"
        );
        rows
    }

    fn parts(&mut self, range: Range<usize>) -> Vec<RowsOf<'_, Self>> {
        self.segment_rows();
        let first = self.0.parts(range.clone());
        first.into_iter().zip(self.1.parts(range)).collect()
    }

    fn scratch(&self, rows: usize) -> Result<Self::Scratch, MemoryError> {
        Ok((self.0.scratch(rows)?, self.1.scratch(rows)?))
    }

    fn load(&self, range: Range<usize>, scratch: &mut Self::Scratch) {
        self.0.load(range.clone(), &mut scratch.0);
        self.1.load(range, &mut scratch.1);
    }

    fn lend(scratch: &mut Self::Scratch) -> RowsOf<'_, Self> {
        (A::lend(&mut scratch.0), B::lend(&mut scratch.1))
    }

    fn store(&mut self, start: usize, scratch: &Self::Scratch) {
        self.0.store(start, &scratch.0);
        self.1.store(start, &scratch.1);
    }
}

impl<T: Copy> Index<usize> for SegVec<T> {
    type Output = T;

    #[inline]
    fn index(&self, index: usize) -> &T {
        // The first segment is checked on its own: in a loop the compiler keeps its
        // address in a register, and an array of one segment then costs what a slice
        // costs.
        if let Some(first) = self.segments.first() {
            if index < first.len() {
                return &first[index];
            }
        }
        &self.segments[index >> self.bits][index & self.mask()]
    }
}

impl<T: Copy> IndexMut<usize> for SegVec<T> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut T {
        let mask = self.mask();
        &mut self.segments[index >> self.bits][index & mask]
    }
}

impl<T: Copy> fmt::Debug for SegVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SegVec")
            .field("purpose", &self.purpose())
            .field("len", &self.len)
            .field("segment_len", &self.segment_len())
            .field("reserved_bytes", &self.reserved_bytes())
            .finish_non_exhaustive()
    }
}
