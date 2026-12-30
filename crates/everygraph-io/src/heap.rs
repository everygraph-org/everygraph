// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Heap`]: the global allocator of the command line and of the Python module, which
//! counts what it holds.
//!
//! Why safe code is not enough: replacing the global allocator is an `unsafe impl
//! GlobalAlloc`. Blocks of 128 KiB or more are mapped and unmapped through
//! `src/pages.rs`; blocks from a page up to that are slots of the slabs of
//! `src/heap/slabs.rs`; smaller blocks go to `System`, and their bytes are counted per
//! thread. The `unsafe` blocks: `System.alloc`, `alloc_zeroed`, `dealloc` and `realloc`
//! with the caller's arguments; the `mmap`, `munmap` and `mremap` of `src/pages.rs` for
//! mapped blocks; the free of a slot; the copy of a resize between two kinds; the
//! layout of a `realloc`; the registration of the handlers of a fork; and the `unsafe
//! impl` itself.
//!
//! Miri test: `cargo +nightly miri test -p everygraph-io --lib heap::` (blocks of each
//! kind resized across the sizes where the kind changes, called directly). `mremap` is
//! left out under Miri and reached by `tests/heap.rs`, which installs `Heap` as the
//! global allocator and checks its count against the blocks held on 8 threads.

#![allow(unsafe_code)]

mod slabs;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use crate::LARGE_BLOCK;
use crate::pages::{self, REMAP, mapped, sys};

/// A global allocator for a program or an extension module built on Everygraph. A block
/// of [`LARGE_BLOCK`] bytes or more is an anonymous map of its own, as the blocks of
/// [`PAGES`](crate::PAGES) are, and it is unmapped when it is freed. A block from a page
/// up to that size is a slot of a slab of 2 MiB that the allocator maps. A smaller block
/// comes from the system allocator. Where blocks are not mapped (see `PAGES`) every
/// block comes from the system allocator.
///
/// ```
/// #[global_allocator]
/// static HEAP: everygraph_io::Heap = everygraph_io::Heap;
/// ```
///
/// **Why large blocks are mapped.** `PAGES` serves the buffers that a ledger counts.
/// Other code takes large blocks from the global allocator: a section parsed whole, a
/// hash set of std, the columns of a piece of text. glibc raises its mmap and trim
/// thresholds each time such a block is freed (mallopt(3)), and each thread's heap then
/// keeps what it frees below them, outside every ledger, so a run can be killed at a
/// budget that it fits (`docs/FINDINGS.md`, "Memory and native I/O"). This allocator
/// gives glibc no large block of the Rust code it serves. In the command line, which has
/// no other code, no threshold then moves. In a Python process the host's own code (the
/// interpreter and its libraries) still frees large glibc blocks and raises the
/// thresholds for the whole process; glibc may then keep the blocks below a page of this
/// allocator too, outside every count, and the reserve covers that (`docs/ux-contract.md`
/// P-21). It sets nothing for the process (no `mallopt`), so an extension module can use
/// it.
///
/// **Why blocks from a page up are slots.** glibc keeps a freed block below its mmap
/// threshold in the heap of the thread that made it, and a heap shrinks only from its
/// top: the buffers of 16 to 32 KiB that the threads of a build free stay resident below
/// the small blocks made after them, outside every ledger (`docs/FINDINGS.md`, "Memory
/// and native I/O"). A freed slot is free for every thread, and the pages of freed slots
/// go back to the system once they pass 2 MiB, on every Unix. The blocks left to the
/// system allocator are below a page.
///
/// **What it counts.** The bytes of the blocks in use, mapped or not, less what the
/// ledger holds, is a fact of each run (`everygraph_core::untracked`). Mapped blocks and
/// slots are counted exactly, a slot as its whole pages and a slab with its first page,
/// which holds its header. Blocks of the system allocator are counted by each thread
/// and added to the total when the thread's count has moved by more than
/// [`LARGE_BLOCK`] bytes, as Polars and `ClickHouse` count theirs: the total is within
/// `LARGE_BLOCK` bytes a live thread of the truth, and an allocation costs one add to a
/// thread-local count. One of 4 KiB or more, which only a larger page leaves to the system
/// allocator (16 KiB on macOS), is added at once, as a slot is: else a kernel's per-node
/// blocks, which the ledger counts exactly, would lag here by up to that much. A thread adds
/// what is left when its thread-locals are destroyed. What it frees after that stays in
/// its count, so each ended thread can leave up to `LARGE_BLOCK` bytes uncounted.
///
/// **Resizes.** On Linux a mapped block grows or shrinks with `mremap`, which keeps its
/// pages. Elsewhere (macOS) each resize of a mapped block maps a new block and copies
/// the bytes; that cost is not measured.
#[derive(Clone, Copy, Debug, Default)]
pub struct Heap;

/// Bytes of the blocks of the system allocator in use, as the threads have added them.
static SMALL: AtomicI64 = AtomicI64::new(0);

/// Whether [`Heap`] serves this process: it has added a count.
static SERVES: AtomicBool = AtomicBool::new(false);

/// A block of the system allocator of this size or more is added to the total at once.
const AT_ONCE: u64 = 4 << 10;

/// The count of a thread that has not added to [`SMALL`] yet. Far from zero, so that the
/// thread's first allocation adds, which registers [`AtExit`].
const UNREGISTERED: i64 = i64::MIN / 2;

thread_local! {
    /// What this thread allocated (or freed, below zero) since it last added to the total.
    static DRIFT: Cell<i64> = const { Cell::new(UNREGISTERED) };
    /// Adds what is left of the thread's count when the thread ends. A second
    /// thread-local, because one with a destructor is slower to reach.
    static AT_EXIT: AtExit = const { AtExit(Cell::new(false)) };
}

struct AtExit(Cell<bool>);

impl Drop for AtExit {
    fn drop(&mut self) {
        add_drift();
    }
}

/// Bytes of the blocks below [`LARGE_BLOCK`] in use: those of the system allocator as
/// the threads have added them, and the slabs' exactly. `None` when [`Heap`] does not
/// serve this process.
pub(crate) fn small() -> Option<u64> {
    SERVES.load(Ordering::Relaxed).then(|| {
        u64::try_from(SMALL.load(Ordering::Relaxed))
            .unwrap_or(0)
            .saturating_add(slabs::held())
    })
}

/// Counts `bytes` allocated by this thread (freed, below zero).
#[inline]
fn count(bytes: i64) {
    if bytes.unsigned_abs() >= AT_ONCE {
        add(bytes);
        return;
    }
    // After the thread-local is gone (a destructor that frees, at thread exit) the bytes
    // go to the total at once.
    let counted = DRIFT.try_with(|drift| {
        let now = drift.get().wrapping_add(bytes);
        drift.set(now);
        if now.unsigned_abs() > LARGE_BLOCK as u64 {
            add_drift();
        }
    });
    if counted.is_err() {
        add(bytes);
    }
}

/// Adds what this thread counted to the total.
#[cold]
#[inline(never)]
fn add_drift() {
    let Ok(mut bytes) = DRIFT.try_with(|drift| drift.replace(0)) else {
        return;
    };
    // The first time, register the thread's last addition and remove the offset.
    if AT_EXIT
        .try_with(|first| !first.0.replace(true))
        .unwrap_or(false)
    {
        bytes = bytes.wrapping_sub(UNREGISTERED);
    }
    add(bytes);
}

fn add(bytes: i64) {
    SMALL.fetch_add(bytes, Ordering::Relaxed);
    // A load first: a store on every addition would write a line all threads read.
    if !SERVES.load(Ordering::Relaxed) {
        SERVES.store(true, Ordering::Relaxed);
    }
    pages::allocated();
}

/// The size of a block as a count.
fn signed(size: usize) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

/// Where a block comes from, by its layout alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A map of its own.
    Map,
    /// A slot of a slab.
    Slab,
    /// The system allocator.
    System,
}

impl Kind {
    fn of(layout: Layout) -> Self {
        if mapped(layout) {
            Self::Map
        } else if slabs::slabbed(layout.size(), layout.align()) {
            Self::Slab
        } else {
            Self::System
        }
    }
}

impl Heap {
    fn allocate(layout: Layout, zeroed: bool) -> *mut u8 {
        let block = match Kind::of(layout) {
            // Fresh anonymous pages are zero.
            Kind::Map => sys::map(layout.size()),
            Kind::Slab => slabs::alloc(layout.size(), zeroed),
            Kind::System => {
                let block = if zeroed {
                    // SAFETY: the layout has a size above zero: the caller's guarantee
                    // for `alloc_zeroed`.
                    unsafe { System.alloc_zeroed(layout) }
                } else {
                    // SAFETY: the same guarantee, for `alloc`.
                    unsafe { System.alloc(layout) }
                };
                let block = NonNull::new(block);
                if block.is_some() {
                    count(signed(layout.size()));
                }
                block
            }
        };
        block.map_or(ptr::null_mut(), NonNull::as_ptr)
    }
}

// SAFETY: where a block comes from is `Kind::of(layout)`, a function of the layout
// alone, and `dealloc` and `realloc` get the layout the block was made with, so each
// block is freed or resized the way it was made. A mapped block is `layout.size()` bytes
// of fresh, zeroed pages, page-aligned, owned by no one else until it is unmapped. A
// slot of a slab is `layout.size()` bytes or more, page-aligned, owned by no one else
// until it is freed, and zeroed when asked. `realloc` passes a block of the system
// allocator before and after to `System`, moves a mapped block to a mapped size with
// `mremap`, which keeps its bytes, leaves a block in its slot when the new size has the
// same slot, and makes any other change by allocate, copy, free. Counting touches no
// block and allocates nothing. No method unwinds.
//
// Not inlined: they are called from every allocation site, and inlined they make the
// Python extension grow ten times as much as called (`docs/FINDINGS.md`, "Memory and
// native I/O").
unsafe impl GlobalAlloc for Heap {
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::allocate(layout, false)
    }

    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::allocate(layout, true)
    }

    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match (Kind::of(layout), NonNull::new(block)) {
            // SAFETY: the block is mapped, so `alloc` or `realloc` made it with
            // `sys::map` or `sys::remap` at this size; the caller guarantees it is live
            // and not used again.
            (Kind::Map, Some(start)) => unsafe { sys::unmap_block(start, layout.size()) },
            // SAFETY: the block is a slot, so `slabs::alloc` made it at a size of this
            // slot; the caller guarantees it is live and not used again.
            (Kind::Slab, Some(start)) => unsafe { slabs::free(start, layout.size()) },
            _ => {
                count(-signed(layout.size()));
                // SAFETY: the block came from `System` with this layout; the caller's
                // guarantee for `dealloc`.
                unsafe { System.dealloc(block, layout) };
            }
        }
    }

    #[inline(never)]
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees that `new_size`, rounded up to the alignment,
        // fits an `isize`; the alignment is that of a valid layout.
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (Kind::of(layout), Kind::of(new), NonNull::new(block)) {
            (Kind::System, Kind::System, _) => {
                // SAFETY: the block came from `System` with `layout`; the caller's
                // guarantee for `realloc`.
                let moved = unsafe { System.realloc(block, layout, new_size) };
                if !moved.is_null() {
                    count(signed(new_size) - signed(layout.size()));
                }
                moved
            }
            (Kind::Map, Kind::Map, Some(start)) if REMAP => {
                // SAFETY: `start` is a mapped block of `layout.size()` bytes, which the
                // caller gives up on success.
                let moved = unsafe { sys::remap(start, layout.size(), new_size) };
                moved.map_or(ptr::null_mut(), NonNull::as_ptr)
            }
            (Kind::Slab, Kind::Slab, _) if slabs::slot(layout.size()) == slabs::slot(new_size) => {
                block
            }
            _ => {
                // SAFETY: `new` is a valid layout of a size above zero (the caller
                // gives no size of zero).
                let moved = unsafe { self.alloc(new) };
                if !moved.is_null() {
                    let kept = layout.size().min(new_size);
                    // SAFETY: both blocks are live, at least this long, and distinct.
                    unsafe { ptr::copy_nonoverlapping(block, moved, kept) };
                    // SAFETY: the caller's guarantee: the old block is live with
                    // `layout`, and is not used again.
                    unsafe { self.dealloc(block, layout) };
                }
                moved
            }
        }
    }
}

/// The allocator's locks across a `fork`. The child of a process with threads has only
/// the thread that forked, and a lock that another thread held at the fork stays held
/// there: the child's first block of that kind would wait forever, as in a Python
/// process that forks while another thread allocates. As glibc does for its arenas, the
/// thread that forks takes the lock of the slabs and that of the kept blocks of
/// [`PAGES`](crate::PAGES) before the fork, and both processes release them after it.
/// Neither is taken while the other is held, so their order is free.
#[cfg(all(unix, not(miri)))]
pub(crate) mod fork {
    use std::cell::RefCell;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::slabs;
    use crate::pages;

    type Held = (
        MutexGuard<'static, pages::Blocks>,
        MutexGuard<'static, slabs::State>,
    );

    thread_local! {
        static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
    }

    /// Registers the handlers, once: when the program or the module is loaded, before
    /// any thread can lock, and before each lock where the loader did not. It never
    /// waits for a registration of another thread: a fork during one would leave the
    /// child waiting for a thread it does not have.
    pub(crate) extern "C" fn register() {
        static REGISTERED: AtomicBool = AtomicBool::new(false);
        if REGISTERED.load(Ordering::Acquire) || REGISTERED.swap(true, Ordering::AcqRel) {
            return;
        }
        // SAFETY: the handlers take and release locks of this crate and allocate
        // nothing through it. A refusal (no memory) leaves a fork as it was.
        unsafe { libc::pthread_atfork(Some(hold), Some(release), Some(release)) };
    }

    /// [`register`] among the functions the loader runs at load time.
    // SAFETY: the loader calls each entry of this section once, with no arguments, as
    // the C runtime's constructors; the entry is a function of that type.
    #[used]
    #[cfg_attr(
        target_vendor = "apple",
        unsafe(link_section = "__DATA,__mod_init_func")
    )]
    #[cfg_attr(not(target_vendor = "apple"), unsafe(link_section = ".init_array"))]
    static AT_LOAD: extern "C" fn() = register;

    extern "C" fn hold() {
        let _ = HELD.try_with(|held| {
            let locks = (pages::lock_shelf(), slabs::lock());
            *held.borrow_mut() = Some(locks);
        });
    }

    extern "C" fn release() {
        let _ = HELD.try_with(|held| held.borrow_mut().take());
    }
}

/// Nothing forks here; Miri has no `pthread_atfork`.
#[cfg(not(all(unix, not(miri))))]
pub(crate) mod fork {
    pub(crate) fn register() {}
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::MutexGuard;

    use super::*;
    use crate::pages::tests;

    /// [`tests::alone`], and what this thread counted is in the total before the next test
    /// starts: a thread adds it only as it ends, when that test may already read the total.
    struct Alone(#[expect(dead_code, reason = "held until the drop")] MutexGuard<'static, ()>);

    fn alone() -> Alone {
        Alone(tests::alone())
    }

    impl Drop for Alone {
        fn drop(&mut self) {
            add_drift();
        }
    }

    /// A block keeps its bytes through every resize, also where its kind changes (the
    /// system allocator below a page, a slot up to [`LARGE_BLOCK`], a map from there);
    /// a block asked zeroed is zero where a freed block left its bytes; and a block is
    /// aligned as asked, also above a page. The sources of truth are the bytes written
    /// and the layout.
    #[test]
    fn a_block_keeps_its_bytes_across_the_kinds_and_a_zeroed_one_is_zero() {
        let _alone = alone();
        let page = sys::page();
        let sizes = [
            64,
            page - 1,
            page,
            3 * page + 1,
            4 * page,
            LARGE_BLOCK - 1,
            LARGE_BLOCK,
            LARGE_BLOCK + page,
            2 * page,
            page - 1,
            17,
        ];
        let layout = |size| Layout::from_size_align(size, 8).unwrap();
        // SAFETY: a layout of a size above zero.
        let mut block = unsafe { Heap.alloc(layout(sizes[0])) };
        let mut len = sizes[0];
        // SAFETY: the block is `len` bytes, allocated above.
        unsafe { block.write_bytes(0xA5, len) };
        for &size in &sizes[1..] {
            // SAFETY: the block is live with this layout, and `size` is above zero.
            block = unsafe { Heap.realloc(block, layout(len), size) };
            assert!(!block.is_null());
            let kept = len.min(size);
            // SAFETY: the first `kept` bytes of the block were written.
            let bytes = unsafe { std::slice::from_raw_parts(block, kept) };
            assert!(bytes.iter().all(|&b| b == 0xA5), "{len} to {size} bytes");
            // SAFETY: the block is `size` bytes.
            unsafe { block.write_bytes(0xA5, size) };
            len = size;
        }
        // SAFETY: the block is live with this layout, and not used again.
        unsafe { Heap.dealloc(block, layout(len)) };

        for size in [page, 5 * page + 3] {
            // SAFETY: a layout of a size above zero.
            let dirty = unsafe { Heap.alloc(layout(size)) };
            // SAFETY: the block is `size` bytes.
            unsafe { dirty.write_bytes(0xFF, size) };
            // SAFETY: allocated above with this layout, and not used again.
            unsafe { Heap.dealloc(dirty, layout(size)) };
            // SAFETY: a layout of a size above zero.
            let zeroed = unsafe { Heap.alloc_zeroed(layout(size)) };
            // SAFETY: the block is `size` bytes, initialized by `alloc_zeroed`.
            let bytes = unsafe { std::slice::from_raw_parts(zeroed, size) };
            assert!(bytes.iter().all(|&b| b == 0), "{size} bytes");
            // SAFETY: allocated above with this layout, and not used again.
            unsafe { Heap.dealloc(zeroed, layout(size)) };
        }

        // A block aligned to more than a page, of a slot's size, is aligned.
        for (size, align) in [(2 * page, 4 * page), (page, 2 * page), (5 * page, 8 * page)] {
            let wide = Layout::from_size_align(size, align).unwrap();
            // SAFETY: a layout of a size above zero.
            let block = unsafe { Heap.alloc(wide) };
            assert!(
                !block.is_null() && block.addr() % align == 0,
                "{size} bytes at {align}"
            );
            // SAFETY: allocated above with this layout, and not used again.
            unsafe { Heap.dealloc(block, wide) };
        }
    }

    /// A block of 4 KiB or more is in the count as soon as it is made, and out of it as soon as
    /// it is freed, whatever the size of a page.
    ///
    /// It fails on pages of 16 KiB when each thread keeps such a block to itself.
    #[test]
    fn a_block_of_four_kib_is_counted_at_once() {
        let _alone = alone();
        let counted = || {
            let slots = i64::try_from(slabs::held()).unwrap();
            SMALL.load(Ordering::Relaxed) + slots
        };
        let layout = Layout::from_size_align(5_000, 8).unwrap();
        // The first slab adds its header.
        // SAFETY: a layout of a size above zero.
        let first = unsafe { Heap.alloc(layout) };
        let before = counted();
        // SAFETY: a layout of a size above zero.
        let block = unsafe { Heap.alloc(layout) };
        let more = counted() - before;
        let most = i64::try_from(sys::page().max(8 << 10)).unwrap();
        assert!((5_000..=most).contains(&more), "{more} bytes");
        // SAFETY: allocated above with this layout, and not used again.
        unsafe { Heap.dealloc(block, layout) };
        assert_eq!(counted(), before);
        // SAFETY: allocated above with this layout, and not used again.
        unsafe { Heap.dealloc(first, layout) };
    }

    /// A child forked while other threads take and free slots and kept blocks takes
    /// every lock of the allocator: the fork held them all ([`fork`]). Without that, a
    /// lock another thread held at a fork stays held in the child, which waits for it
    /// forever, until an alarm ends it. The source of truth is how each child ends.
    #[test]
    #[cfg(not(miri))]
    fn a_child_of_a_fork_takes_every_lock_of_the_allocator() {
        use std::sync::atomic::AtomicBool;

        let _alone = alone();
        let slot = Layout::from_size_align(2 * sys::page(), 8).unwrap();
        let large = Layout::from_size_align(LARGE_BLOCK, 8).unwrap();
        let stop = AtomicBool::new(false);
        let failed = std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let pages = crate::PAGES.allocator();
                    while !stop.load(Ordering::Relaxed) {
                        // SAFETY: a layout of a size above zero.
                        let block = unsafe { Heap.alloc(slot) };
                        // SAFETY: allocated above with this layout, and not used again.
                        unsafe { Heap.dealloc(block, slot) };
                        let kept = pages.allocate(large).unwrap();
                        // SAFETY: allocated above with this layout, and not used again.
                        unsafe { pages.deallocate(kept.cast(), large) };
                    }
                });
            }
            let failed = (0..200).find_map(|k| {
                // SAFETY: the child takes the allocator's locks and exits, nothing more.
                match unsafe { libc::fork() } {
                    0 => {
                        // SAFETY: an alarm of the child alone.
                        unsafe { libc::alarm(10) };
                        drop((crate::pages::lock_shelf(), slabs::lock()));
                        // SAFETY: the child ends without running the parent's exit code.
                        unsafe { libc::_exit(0) }
                    }
                    child => {
                        let mut status = 0;
                        // SAFETY: `status` is a live integer the call writes.
                        unsafe { libc::waitpid(child, &raw mut status, 0) };
                        let ended = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
                        (!ended).then_some((k, status))
                    }
                }
            });
            stop.store(true, Ordering::Relaxed);
            failed
        });
        assert_eq!(failed, None, "a child (fork, status) did not end");
    }
}
