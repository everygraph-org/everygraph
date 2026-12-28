// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The blocks of [`Heap`](crate::Heap) from a page up to
//! [`LARGE_BLOCK`](crate::LARGE_BLOCK): slots of slabs that this module maps.
//!
//! A system allocator keeps such a block after its free. glibc keeps it in the heap of
//! the thread that made it, and gives a heap's memory back only from its top: one small
//! block in use above the freed ones holds them all, on every thread, outside every
//! ledger (`docs/FINDINGS.md`, "Memory and native I/O"). Here a slab is [`SLAB`] bytes
//! of address space cut into slots of one size, a whole number of pages. A freed slot is
//! free for every thread, and the pages of freed slots go back to the system once they
//! pass [`KEPT`] bytes: the oldest first, down to half of it, so that blocks made and
//! freed in turn reuse pages that are still resident. A slab with no slot in use is
//! unmapped then. What the process holds of freed blocks of these sizes is therefore at
//! most `KEPT` bytes, whatever the threads and the order of the frees, beside the count
//! of the blocks in use (jemalloc and
//! mimalloc give freed pages back the same way, by time; here by bytes, so that the
//! bound does not depend on a clock). Blocks below a page stay with the system
//! allocator.
//!
//! One lock guards every slab: a block of these sizes is made or freed in the time it
//! takes to fill a small part of it. The system calls of a new slab and of the pages
//! given back run under it. A fork holds the lock (`heap::fork`). Shards of the slabs,
//! each with its lock and its freed slots, remove the lock's waits, but each shard
//! maps slabs of its own: a header page and a page of page tables for each slab of each
//! slot size each thread uses, which no term of the reserve holds, and product runs are
//! no faster (`docs/FINDINGS.md`, "Memory and native I/O").
//!
//! Why safe code is not enough: the slabs are anonymous maps, their headers live at
//! their start and are reached from a block's address, and pages go back to the system
//! with `madvise` (Linux) or a fresh map over them (elsewhere). Each `unsafe` block is
//! one of: a header read or written through its pointer under the lock, a system call
//! on a region this module mapped, or zeroing a slot before its caller gets it.
//!
//! Miri test: `cargo +nightly miri test -p everygraph-io --lib slabs::` and `heap::`.
//! Miri has no map at a chosen alignment and no `madvise`: there a slab comes from the
//! system allocator, and pages given back are zeroed instead.

#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::LARGE_BLOCK;
use crate::pages::sys::{HUGE_PAGE, page};

/// Bytes of a slab. A map of this size starts at a multiple of it
/// ([`fresh`](crate::pages::sys::fresh)), so the address of a block gives its slab.
pub(crate) const SLAB: usize = HUGE_PAGE;

/// Slots of a slab, at most: the bits of its header.
const SLOTS: usize = 512;

/// Bytes of freed slots whose pages stay resident, at most: one slab's.
pub(crate) const KEPT: usize = SLAB;

/// Bytes of the slabs in use: the headers and the slots of live blocks.
static HELD: AtomicU64 = AtomicU64::new(0);

/// What [`HELD`] counts.
pub(crate) fn held() -> u64 {
    HELD.load(Ordering::Relaxed)
}

/// Whether a block of `size` bytes aligned to `align` is a slot of a slab.
pub(crate) fn slabbed(size: usize, align: usize) -> bool {
    cfg!(unix) && size < LARGE_BLOCK && size >= page().max(SLAB / SLOTS) && align <= page()
}

/// Bytes of the slot of a block of `size` bytes: whole pages.
pub(crate) fn slot(size: usize) -> usize {
    size.next_multiple_of(page())
}

/// A block of `size` bytes, zeroed if `zeroed`; `None` when the system has no memory
/// for a new slab.
pub(crate) fn alloc(size: usize, zeroed: bool) -> Option<NonNull<u8>> {
    let (block, dirty) = lock().take(slot(size))?;
    if zeroed && dirty {
        // SAFETY: the slot is `size` bytes or more, taken above, and the caller gets it
        // only after this.
        unsafe { block.as_ptr().write_bytes(0, size) };
    }
    crate::pages::allocated();
    Some(block)
}

/// Frees a block.
///
/// # Safety
///
/// `block` came from [`alloc`] with a size of the same [`slot`] as `size`, and nothing
/// uses it any more.
pub(crate) unsafe fn free(block: NonNull<u8>, size: usize) {
    let start = block.as_ptr().map_addr(|a| a & !(SLAB - 1));
    let Some(header) = NonNull::new(start.cast::<Slab>()) else {
        return;
    };
    // SAFETY: the block is a slot of a live slab, which starts at a multiple of `SLAB`
    // with its header.
    let slab = unsafe { SlabRef::new(header) };
    let slot = slot(size);
    let at = (block.addr().get() - start.addr() - page()) / slot;
    lock().give(slab, at, slot);
    crate::pages::allocated();
}

/// A set of slots of one slab.
#[derive(Clone, Copy)]
struct Bits([u64; SLOTS / 64]);

impl Bits {
    const NONE: Self = Self([0; SLOTS / 64]);

    /// The slots `0 .. count`.
    fn first(count: usize) -> Self {
        let mut bits = Self::NONE;
        (0..count).for_each(|at| bits.insert(at));
        bits
    }

    fn insert(&mut self, at: usize) {
        self.0[at / 64] |= 1 << (at % 64);
    }

    fn remove(&mut self, at: usize) {
        self.0[at / 64] &= !(1 << (at % 64));
    }

    fn has(&self, at: usize) -> bool {
        self.0[at / 64] >> (at % 64) & 1 == 1
    }

    fn is_empty(&self) -> bool {
        self.0 == Self::NONE.0
    }

    fn lowest(&self) -> Option<usize> {
        let word = self.0.iter().position(|&w| w != 0)?;
        Some(word * 64 + self.0[word].trailing_zeros() as usize)
    }

    fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Each run of slots that follow each other: its first slot and its length.
    fn runs(self) -> impl Iterator<Item = (usize, usize)> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let first = (at..SLOTS).find(|&s| self.has(s))?;
            at = (first..SLOTS).find(|&s| !self.has(s)).unwrap_or(SLOTS);
            Some((first, at - first))
        })
    }
}

/// The header of a slab, in its first page. The slots follow it.
struct Slab {
    /// Bytes of a slot.
    slot: usize,
    /// Slots in use.
    used: usize,
    /// The slots not in use.
    free: Bits,
    /// The free slots whose pages may be resident, with the bytes of a freed block.
    dirty: Bits,
    /// Its neighbours among the slabs with a dirty slot, and among the slabs of its
    /// slot size with a free slot.
    links: [Link; 2],
}

#[derive(Clone, Copy)]
struct Link {
    before: Option<SlabRef>,
    after: Option<SlabRef>,
}

/// The header of a live slab, dropped from every list before the slab is unmapped.
#[derive(Clone, Copy)]
struct SlabRef(NonNull<Slab>);

impl SlabRef {
    /// # Safety
    ///
    /// `header` is the header of a live slab, written when [`sys::map`] mapped it.
    unsafe fn new(header: NonNull<Slab>) -> Self {
        Self(header)
    }

    /// The slot `at` of a slab whose slots are `slot` bytes.
    fn slot(self, at: usize, slot: usize) -> Option<NonNull<u8>> {
        NonNull::new(
            self.0
                .as_ptr()
                .cast::<u8>()
                .wrapping_add(page() + at * slot),
        )
    }
}

/// The first and the last slab of a list.
#[derive(Clone, Copy)]
struct Ends {
    first: Option<SlabRef>,
    last: Option<SlabRef>,
}

/// The list of the slabs with a dirty slot, the one that got its first such slot longest
/// ago first. The list of the slabs with a free slot of `n` pages is the list `n`: the
/// slabs with a dirty slot first, the one that a block was freed in last before the
/// others, so that a block takes pages that are resident while its size has any.
const DIRTY: usize = 0;

pub(super) struct State {
    lists: [Ends; LARGE_BLOCK / (SLAB / SLOTS) + 1],
    /// Bytes of the dirty slots.
    dirty: usize,
}

// SAFETY: the state owns the headers its lists point to, and they are read and written
// only through it, under its lock.
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State {
    lists: [Ends {
        first: None,
        last: None,
    }; LARGE_BLOCK / (SLAB / SLOTS) + 1],
    dirty: 0,
});

/// The slabs locked; what a fork holds too.
pub(super) fn lock() -> MutexGuard<'static, State> {
    super::fork::register();
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(bytes: usize) -> u64 {
    everygraph_core::widen(bytes)
}

impl State {
    fn header(&mut self, slab: SlabRef) -> &mut Slab {
        // SAFETY: a `SlabRef` is the header of a live slab, written when it was mapped.
        // Headers are reached only here, with the lock that `&mut self` proves, and the
        // borrow of `self` keeps a second one from living beside this one.
        unsafe { &mut *slab.0.as_ptr() }
    }

    fn link(&mut self, list: usize, slab: SlabRef) -> &mut Link {
        &mut self.header(slab).links[usize::from(list != DIRTY)]
    }

    /// Puts `slab` on `list`, first if `first`, else last.
    fn push(&mut self, list: usize, slab: SlabRef, first: bool) {
        let ends = self.lists[list];
        let link = if first {
            Link {
                before: None,
                after: ends.first,
            }
        } else {
            Link {
                before: ends.last,
                after: None,
            }
        };
        *self.link(list, slab) = link;
        self.join(list, link, Some(slab), Some(slab));
    }

    /// Takes `slab` off `list`.
    fn remove(&mut self, list: usize, slab: SlabRef) {
        let link = *self.link(list, slab);
        self.join(list, link, link.after, link.before);
    }

    /// Makes `after` follow the slab before `link`, and `before` precede the one after.
    fn join(&mut self, list: usize, link: Link, after: Option<SlabRef>, before: Option<SlabRef>) {
        match link.before {
            Some(slab) => self.link(list, slab).after = after,
            None => self.lists[list].first = after,
        }
        match link.after {
            Some(slab) => self.link(list, slab).before = before,
            None => self.lists[list].last = before,
        }
    }

    /// A free slot of `slot` bytes, and whether it may hold the bytes of a freed block:
    /// a dirty one first, whose pages are resident.
    fn take(&mut self, slot: usize) -> Option<(NonNull<u8>, bool)> {
        let list = slot / page();
        let slab = match self.lists[list].first {
            Some(slab) => slab,
            None => {
                let slab = sys::map(slot)?;
                HELD.fetch_add(count(page()), Ordering::Relaxed);
                self.push(list, slab, true);
                slab
            }
        };
        let header = self.header(slab);
        let (at, dirty) = match header.dirty.lowest() {
            Some(at) => (at, true),
            None => (header.free.lowest()?, false),
        };
        header.free.remove(at);
        header.dirty.remove(at);
        header.used += 1;
        let (full, clean) = (header.free.is_empty(), header.dirty.is_empty());
        if full || dirty && clean {
            self.remove(list, slab);
        }
        if dirty {
            self.dirty -= slot;
            if clean {
                self.remove(DIRTY, slab);
                if !full {
                    self.push(list, slab, false);
                }
            }
        }
        HELD.fetch_add(count(slot), Ordering::Relaxed);
        Some((slab.slot(at, slot)?, dirty))
    }

    /// Frees the slot `at` of `slab`, of `slot` bytes.
    fn give(&mut self, slab: SlabRef, at: usize, slot: usize) {
        let list = slot / page();
        let header = self.header(slab);
        let (full, clean) = (header.free.is_empty(), header.dirty.is_empty());
        header.free.insert(at);
        header.dirty.insert(at);
        header.used -= 1;
        if !full {
            self.remove(list, slab);
        }
        self.push(list, slab, true);
        if clean {
            self.push(DIRTY, slab, false);
        }
        HELD.fetch_sub(count(slot), Ordering::Relaxed);
        self.dirty += slot;
        if self.dirty > KEPT {
            self.give_back(KEPT / 2);
        }
    }

    /// Gives the pages of dirty slots back to the system, the slabs dirty for longest
    /// first, until at most `kept` bytes are dirty.
    fn give_back(&mut self, kept: usize) {
        while self.dirty > kept {
            let Some(slab) = self.lists[DIRTY].first else {
                break;
            };
            let header = self.header(slab);
            let (slot, used, dirty) = (header.slot, header.used, header.dirty);
            let bytes = dirty.count() * slot;
            self.remove(DIRTY, slab);
            if used == 0 {
                self.remove(slot / page(), slab);
                // SAFETY: no slot of the slab is in use and no list holds it.
                if unsafe { sys::unmap(slab) } {
                    HELD.fetch_sub(count(page()), Ordering::Relaxed);
                    self.dirty -= bytes;
                    continue;
                }
                // The system refused (the unmap would split a map at `vm.max_map_count`):
                // the slab stays, and its pages are given back.
                self.push(slot / page(), slab, true);
            }
            let given = dirty.runs().all(|(first, slots)| {
                slab.slot(first, slot).is_some_and(|start| {
                    // SAFETY: the slots are free, so nothing refers to their pages,
                    // which lie inside the slab.
                    unsafe { sys::give_back(start, slots * slot) }
                })
            });
            if !given {
                // The system refused: the slots stay dirty, for a later free.
                self.push(DIRTY, slab, false);
                break;
            }
            self.header(slab).dirty = Bits::NONE;
            self.remove(slot / page(), slab);
            self.push(slot / page(), slab, false);
            self.dirty -= bytes;
        }
    }
}

mod sys {
    use std::ptr::NonNull;

    use super::{Bits, Link, SLAB, Slab, SlabRef, page};

    /// A new slab of slots of `slot` bytes, all free, of zeroed pages.
    pub(super) fn map(slot: usize) -> Option<SlabRef> {
        let slab = pages()?.cast::<Slab>();
        let link = Link {
            before: None,
            after: None,
        };
        let header = Slab {
            slot,
            used: 0,
            free: Bits::first((SLAB - page()) / slot),
            dirty: Bits::NONE,
            links: [link; 2],
        };
        // SAFETY: the slab is `SLAB` bytes of fresh pages at a multiple of `SLAB`, which
        // hold a header and align it, and nothing else refers to them yet.
        unsafe { slab.write(header) };
        // SAFETY: the header was written above.
        Some(unsafe { SlabRef::new(slab) })
    }

    #[cfg(not(miri))]
    fn pages() -> Option<NonNull<u8>> {
        let start = crate::pages::sys::fresh(SLAB)?;
        // A huge page would make the whole slab resident at its first write, and would
        // be split when a slot's pages go back.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: the region was mapped above; the advice changes no byte of it.
        unsafe {
            libc::madvise(start.as_ptr().cast(), SLAB, libc::MADV_NOHUGEPAGE);
        }
        Some(start)
    }

    #[cfg(miri)]
    fn pages() -> Option<NonNull<u8>> {
        // SAFETY: the layout has a size above zero.
        NonNull::new(unsafe { std::alloc::GlobalAlloc::alloc_zeroed(&std::alloc::System, LAYOUT) })
    }

    #[cfg(miri)]
    const LAYOUT: std::alloc::Layout = match std::alloc::Layout::from_size_align(SLAB, SLAB) {
        Ok(layout) => layout,
        Err(_) => panic!("a slab's size is a power of two"),
    };

    /// Unmaps a slab; `false` when the system refused, and the slab is unchanged.
    ///
    /// # Safety
    ///
    /// [`map`] made the slab, and nothing refers to it any more.
    pub(super) unsafe fn unmap(slab: SlabRef) -> bool {
        #[cfg(not(miri))]
        // SAFETY: the caller's guarantee; `map` mapped `SLAB` bytes there.
        unsafe {
            crate::pages::sys::unmap(slab.0.as_ptr().cast(), SLAB)
        }
        #[cfg(miri)]
        // SAFETY: the caller's guarantee; `map` allocated it with this layout.
        unsafe {
            std::alloc::GlobalAlloc::dealloc(&std::alloc::System, slab.0.as_ptr().cast(), LAYOUT);
            true
        }
    }

    /// Gives the pages of `start .. start + len` back to the system: they read as zero
    /// afterwards. `false` when the system refused, and the pages are unchanged.
    ///
    /// # Safety
    ///
    /// The region is whole pages of a slab, and nothing refers to them.
    pub(super) unsafe fn give_back(start: NonNull<u8>, len: usize) -> bool {
        #[cfg(miri)]
        // SAFETY: the caller's guarantee.
        unsafe {
            start.as_ptr().write_bytes(0, len);
            true
        }
        #[cfg(all(not(miri), any(target_os = "linux", target_os = "android")))]
        // SAFETY: the caller's guarantee; on Linux the advice frees the pages of a
        // private anonymous map at once.
        unsafe {
            libc::madvise(start.as_ptr().cast(), len, libc::MADV_DONTNEED) == 0
        }
        #[cfg(all(unix, not(miri), not(any(target_os = "linux", target_os = "android"))))]
        // SAFETY: the caller's guarantee; a fixed map over pages of a map of ours
        // replaces them with fresh ones and touches nothing else.
        unsafe {
            libc::mmap(
                start.as_ptr().cast(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED,
                -1,
                0,
            ) != libc::MAP_FAILED
        }
        #[cfg(not(any(unix, miri)))]
        {
            let _ = (start, len);
            unreachable!("only Unix has slabs")
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Bytes of the slabs in use and bytes of the dirty slots.
    fn state() -> (u64, usize) {
        (held(), lock().dirty)
    }

    /// Blocks of every slot size are page-aligned and whole, and counted with a page
    /// for each slab; freed in an order that leaves every slab partly in use, their
    /// slots hold at most [`KEPT`] dirty bytes; a dirty slot is given out again, zeroed
    /// when asked; and once every block is freed and the dirty slots are given back,
    /// nothing is counted. The sources of truth are the bytes written and the
    /// addresses of the blocks.
    #[test]
    fn freed_slots_are_reused_and_given_back_beyond_the_kept_bytes() {
        let _alone = crate::pages::tests::alone();
        lock().give_back(0);
        assert_eq!(state(), (0, 0));
        let page = page();
        let sizes: Vec<usize> = (1..LARGE_BLOCK / page)
            .flat_map(|pages| [pages * page, pages * page + 1])
            .filter(|&size| slabbed(size, 8))
            .collect();
        // Under Miri fewer blocks: enough to pass `KEPT`.
        let rounds = if cfg!(miri) { 2 } else { 12 };
        let mut blocks = Vec::new();
        for round in 0..rounds {
            for (k, &size) in sizes.iter().enumerate() {
                let block = alloc(size, false).unwrap();
                assert_eq!(block.addr().get() % page, 0);
                let value = u8::try_from((round * sizes.len() + k) % 251).unwrap();
                // SAFETY: the block is `size` bytes, allocated above.
                unsafe { block.as_ptr().write_bytes(value, size) };
                blocks.push((block, size, value));
            }
        }
        let bytes: usize = blocks.iter().map(|&(_, size, _)| slot(size)).sum();
        let mut slabs: Vec<usize> = blocks
            .iter()
            .map(|(block, ..)| block.addr().get() / SLAB)
            .collect();
        slabs.sort_unstable();
        slabs.dedup();
        assert_eq!(state(), (count(bytes + slabs.len() * page), 0));
        let whole = |&(block, size, value): &(NonNull<u8>, usize, u8)| {
            // SAFETY: the block is live, `size` bytes, written above.
            let held = unsafe { std::slice::from_raw_parts(block.as_ptr(), size) };
            // Under Miri its two ends: every byte takes minutes.
            let ends = [held[0], held[size - 1]] == [value; 2];
            let whole = ends && (cfg!(miri) || held.iter().all(|&b| b == value));
            assert!(whole, "a block of {size} bytes");
        };
        blocks.iter().for_each(whole);

        // Every second block is freed: each slab stays partly in use.
        let mut kept = Vec::new();
        let (mut freed, mut last) = (0, 0);
        for (k, block) in blocks.into_iter().enumerate() {
            if k % 2 == 0 {
                kept.push(block);
            } else {
                let before = state().1;
                // SAFETY: allocated above with this size, and not used again.
                unsafe { free(block.0, block.1) };
                freed += slot(block.1);
                last = block.1;
                let dirty = state().1;
                // Nothing goes back before the freed slots pass `KEPT`.
                let all = before + slot(block.1);
                assert!(
                    if all <= KEPT {
                        dirty == all
                    } else {
                        dirty <= KEPT / 2
                    },
                    "{dirty} bytes dirty, {before} before a free of {}",
                    block.1
                );
            }
        }
        assert!(freed > KEPT);
        kept.iter().for_each(whole);
        let (in_use, dirty) = state();
        assert_eq!(in_use, count(bytes - freed + slabs.len() * page));

        // A dirty slot is given out first, and zeroed when asked: the size freed last
        // has one.
        let again = alloc(last, true).unwrap();
        assert_eq!(state().1, dirty - slot(last));
        // SAFETY: the block is `last` bytes, initialized as zero.
        let zero = unsafe { std::slice::from_raw_parts(again.as_ptr(), last) };
        assert!(zero.iter().all(|&b| b == 0));
        // SAFETY: allocated above with this size, and not used again.
        unsafe { free(again, last) };

        for (block, size, _) in kept {
            // SAFETY: allocated above with this size, and not used again.
            unsafe { free(block, size) };
        }
        assert!(state().1 <= KEPT);
        lock().give_back(0);
        assert_eq!(state(), (0, 0), "a slab with no slot in use is unmapped");

        // One slab of a size filled, and a second begun. A slot freed in the first is
        // the next one given out, before the clean slots of the second. With both
        // filled, the slot freed again and its pages given back, it is the one free
        // slot, and it reads as zero though `alloc_zeroed` zeroes only dirty slots.
        let size = 16 * page;
        let per_slab = (SLAB - page) / size;
        let fill = |count| {
            (0..count)
                .map(|_| {
                    let block = alloc(size, false).unwrap();
                    // SAFETY: the block is `size` bytes, allocated above.
                    unsafe { block.as_ptr().write_bytes(0xFF, size) };
                    block
                })
                .collect::<Vec<_>>()
        };
        let mut full = fill(per_slab + 1);
        let first = full[0];
        // SAFETY: allocated above with this size, and not used again.
        unsafe { free(first, size) };
        let again = alloc(size, false).unwrap();
        assert_eq!(again, first, "the dirty slot of the first slab comes first");
        full.extend(fill(per_slab - 1));
        // SAFETY: as above.
        unsafe { free(again, size) };
        lock().give_back(0);
        let zeroed = alloc(size, true).unwrap();
        assert_eq!(zeroed, first);
        // SAFETY: the block is `size` bytes, initialized as zero.
        let bytes = unsafe { std::slice::from_raw_parts(zeroed.as_ptr(), size) };
        let ends = [bytes[0], bytes[size - 1]] == [0; 2];
        assert!(
            ends && (cfg!(miri) || bytes.iter().all(|&b| b == 0)),
            "pages given back read as zero"
        );
        for block in full {
            // SAFETY: allocated above with this size, and not used again.
            unsafe { free(block, size) };
        }
        lock().give_back(0);
        assert_eq!(state(), (0, 0));
    }

    /// The runs of a set of slots are its slots, in order, each run as long as it can
    /// be.
    #[test]
    fn the_runs_of_a_set_are_its_slots() {
        let mut bits = Bits::NONE;
        assert!(bits.is_empty() && bits.lowest().is_none());
        for at in [0, 1, 2, 63, 64, 65, 200, SLOTS - 1] {
            bits.insert(at);
        }
        bits.remove(1);
        assert_eq!(
            bits.runs().collect::<Vec<_>>(),
            [(0, 1), (2, 1), (63, 3), (200, 1), (SLOTS - 1, 1)]
        );
        assert_eq!((bits.count(), bits.lowest()), (7, Some(0)));
        let first = Bits::first(130);
        assert_eq!(first.runs().collect::<Vec<_>>(), [(0, 130)]);
        assert!(first.has(129) && !first.has(130));
    }
}
