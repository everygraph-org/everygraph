// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Counting`], a global allocator that passes every call to `System` and counts the
//! bytes the program asks for: the bytes in use, their peak, and, per phase, the most
//! bytes in use beyond what the ledger holds. A test binary installs it with
//! `#[global_allocator] static HEAP: Counting = Counting;`.
//!
//! The bytes beyond the ledger are one counter, which every allocation and free and
//! every reservation and release of a [`Ledger`](crate::ledger::Ledger) changes with one
//! atomic operation: the figure after each change pairs the heap and the ledger at the
//! same point, whatever the threads do. A copy of a ledger's total stored after each
//! change could be overwritten by an older copy from another thread, and a heap figure
//! read before a ledger figure would miss the frees in between.
//!
//! The counts are requested sizes, so they do not depend on the allocator underneath, or
//! the whole pages of the large blocks while a caller counts them so ([`in_pages`]);
//! what an allocator keeps after a free is measured by the control group
//! ([`cgroup`](crate::cgroup)).
//!
//! Every thread counts, except while a scope is open: then only the threads of the
//! scope count, for their allocations, frees, reservations and releases alike. A scope
//! names its threads: the thread that runs the measured call (a thread of the pool the
//! scope makes, or, when the core is built without its `parallel` feature, the thread
//! that opens it) and the other threads of that pool. With `parallel`, the thread that
//! opens the scope only waits for the call, and its wait (a lock and a condition
//! variable, which allocate on first use on macOS) does not count. A [`scope_of_pool`]
//! counts only these threads; a [`scope`] also counts each thread that first uses the
//! allocator while it is open, for a call that starts threads of its own (a pool, a
//! scoped thread). A thread that used the allocator before the scope opened does not
//! count in it: the test harness's threads, other tests' threads, and the threads of an
//! earlier scope's pool that still exit while the next one measures.
//!
//! A block allocated by a thread of the scope and freed by another thread stays counted,
//! and a block allocated by another thread and freed by one of the scope lowers the
//! count. With one test per process (`cargo nextest`) both are rare (memory that a
//! parallel step frees later, on any thread) and small. Under `cargo test`, which runs
//! several tests in one process, a thread that another test starts while a [`scope`] is
//! open counts in it (its first allocation, before its test runs), and a block another
//! test made can be freed in it: a binary whose [`scope`]s measure runs with one test
//! thread under `cargo test` (`-- --test-threads=1`). A [`scope_of_pool`] counts no
//! other test's thread.
//!
//! A phase is the purpose of the last reservation made on the thread that allocates, or,
//! on a thread that made none since [`start`], the last purpose reserved on any thread
//! (the map of maxima of `PerfFuzz`).
//! A release made before the free of what it covered puts bytes beyond the ledger with
//! no allocation: it is recorded in the phase of the reservation released.
//!
//! Why safe code is not enough: safe code cannot replace the global allocator. Each
//! `unsafe` block is one call to `System`.
//!
//! Miri test: `MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-ignore-leaks" cargo +nightly miri
//! test -p everygraph-memtest --test counting --test readers`.
//!
//! The heap tests of other crates (`everygraph-core`'s `tests/heap.rs`,
//! `everygraph-format`'s `tests/heap.rs`, `everygraph-ingest`'s `tests/heap_peak/`,
//! `everygraph-community`'s `tests/heap.rs`) include this file and
//! [`ledger`](crate::ledger) by `#[path]`, so that a mutant of those crates meets them;
//! they have no `unsafe` of their own. The two may use only `std`, `everygraph_core` and
//! each other; in the core's test they compile under the core's lint lists (its
//! `clippy.toml`, `tools/check_core_portability.py`).

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use everygraph_core::{Rounding, par};

/// Phases told apart: the purposes of all operations of the suite fit, and any further
/// one shares the last phase, [`OTHER`].
const PHASES: usize = 512;

/// The name of phase 0: no reservation made yet.
const NONE: &str = "(before any reservation)";

/// The name of the last phase, shared by the purposes beyond the others. No known
/// finding exempts it.
const OTHER: &str = "(other phases)";

/// Bytes in use, signed as [`BEYOND`] is: in a scope, a free of a block allocated outside
/// it takes the count below the true value, even below zero.
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
/// Bytes in use less the anonymous bytes the ledgers hold.
static BEYOND: AtomicIsize = AtomicIsize::new(0);
/// [`BEYOND`] at [`start`].
static BASE: AtomicIsize = AtomicIsize::new(0);
/// Incremented by [`start`], so that the phase a thread kept from an earlier run is
/// not used.
static GENERATION: AtomicUsize = AtomicUsize::new(0);
/// The phase of the last reservation on any thread.
static LAST: AtomicUsize = AtomicUsize::new(0);
static NAMES: [OnceLock<&'static str>; PHASES] = [const { OnceLock::new() }; PHASES];
/// The bytes from which a block counts as whole pages, and of a page ([`in_pages`]).
static ROUNDED: [AtomicU64; 2] = [
    AtomicU64::new(Rounding::NONE.from),
    AtomicU64::new(Rounding::NONE.page),
];
static CLAIMED: AtomicUsize = AtomicUsize::new(1);
static UNTRACKED: [AtomicUsize; PHASES] = [const { AtomicUsize::new(0) }; PHASES];

/// The number of the scope open now, with [`JOINS`] set for a [`scope`], or
/// [`NO_SCOPE`]: one word, so that no thread reads one scope's number with another's
/// rule.
static OPEN: AtomicU64 = AtomicU64::new(NO_SCOPE);
/// The number of the next scope: numbers are even, so that [`JOINS`] is free.
static SCOPES: AtomicU64 = AtomicU64::new(2);
/// Held while a scope is open: one at a time.
static ONE_SCOPE: Mutex<()> = Mutex::new(());

/// No scope is open: every thread counts.
const NO_SCOPE: u64 = 0;
/// The bit of [`OPEN`] set while a [`scope`] is open: a thread that first uses the
/// allocator then belongs to it.
const JOINS: u64 = 1;
/// A thread that has not used the allocator yet.
const UNSEEN: u64 = 0;
/// A thread that first used the allocator while no scope that it joins was open.
const OUTSIDE: u64 = u64::MAX;

thread_local! {
    /// (generation, phase) of the last reservation on this thread.
    static TAG: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    /// The number of the scope this thread belongs to: the last one that named it, else
    /// the one it joined when it first used the allocator ([`UNSEEN`], [`OUTSIDE`]).
    static MEMBER: Cell<u64> = const { Cell::new(UNSEEN) };
}

/// Runs `f` with only its own threads counted (module documentation): the threads of
/// a pool of `threads` threads made for it, each of which has started before `f` runs
/// (a thread allocates its state when it first runs), and the threads that start while
/// it runs. Scopes run one at a time; a scope opened inside another waits for ever.
///
/// # Panics
///
/// If the pool cannot be made.
pub fn scope<R: Send>(threads: NonZeroUsize, f: impl FnOnce() -> R + Send) -> R {
    open(threads, JOINS, f)
}

/// As [`scope`], for a call that starts no thread of its own: a thread that starts while
/// it runs does not count, such as another test's thread under `cargo test`.
///
/// # Panics
///
/// If the pool cannot be made.
pub fn scope_of_pool<R: Send>(threads: NonZeroUsize, f: impl FnOnce() -> R + Send) -> R {
    open(threads, 0, f)
}

fn open<R: Send>(threads: NonZeroUsize, joins: u64, f: impl FnOnce() -> R + Send) -> R {
    /// Closes the scope when dropped, also on a panic.
    struct Open;
    impl Drop for Open {
        fn drop(&mut self) {
            OPEN.store(NO_SCOPE, Relaxed);
        }
    }
    let _one = ONE_SCOPE.lock().unwrap_or_else(PoisonError::into_inner);
    let id = SCOPES.fetch_add(2, Relaxed);
    OPEN.store(id | joins, Relaxed);
    let _open = Open;
    par::with_threads(threads, || {
        // Names each thread of the pool, `f`'s among them, and returns when all are;
        // without the core's `parallel` feature, the one thread that runs `f`.
        par::sum_over_threads(|| {
            let _ = MEMBER.try_with(|member| member.set(id));
            Some(0)
        });
        f()
    })
    .expect("a pool of threads")
}

/// Whether what this thread does now counts.
fn counts() -> bool {
    let open = OPEN.load(Relaxed);
    let scope = open & !JOINS;
    MEMBER
        .try_with(|member| {
            let mut of = member.get();
            if of == UNSEEN {
                of = if open & JOINS == 0 { OUTSIDE } else { scope };
                member.set(of);
            }
            open == NO_SCOPE || of == scope
        })
        .unwrap_or(open == NO_SCOPE)
}

/// Bytes in use now; in a scope, below zero after frees of blocks allocated outside it.
pub fn live() -> isize {
    LIVE.load(Relaxed)
}

/// The most bytes in use since [`start`].
pub fn peak() -> isize {
    PEAK.load(Relaxed)
}

/// Runs `f` with each block counted as `rounding` holds it: a page backend, and the system's
/// allocator from the size of a block that it maps, give one whole pages.
pub fn in_pages<R>(rounding: Rounding, f: impl FnOnce() -> R) -> R {
    let set = |Rounding { from, page }| {
        for (part, bytes) in ROUNDED.iter().zip([from, page]) {
            part.store(bytes, Relaxed);
        }
    };
    set(rounding);
    let result = f();
    set(Rounding::NONE);
    result
}

/// The bytes that a block of `bytes` counts for.
fn held(bytes: usize) -> isize {
    let [from, page] = [0, 1].map(|part| ROUNDED[part].load(Relaxed));
    signed(Rounding { from, page }.block(bytes as u64))
}

/// Whether [`Counting`] is the global allocator of this program.
pub fn installed() -> bool {
    // Nothing else changes the counter, and a test harness has allocated by now.
    std::hint::black_box(Box::new(0_u8));
    live() > 0
}

/// Starts a measurement: the peak and the per-phase maxima restart from the bytes in
/// use now, which are returned.
pub fn start() -> isize {
    let now = live();
    BASE.store(BEYOND.load(Relaxed), Relaxed);
    PEAK.store(now, Relaxed);
    LAST.store(0, Relaxed);
    GENERATION.fetch_add(1, Relaxed);
    for max in &UNTRACKED {
        max.store(0, Relaxed);
    }
    now
}

/// Runs `f` as a measurement ([`start`]): its result, and the bytes the heap gained at
/// its peak.
pub fn peak_of<R>(f: impl FnOnce() -> R) -> (R, u64) {
    let start = start();
    let result = f();
    (result, u64::try_from(peak() - start).unwrap_or(0))
}

/// The most bytes in use above the start and beyond the ledger, by phase, for each
/// phase where it was above zero.
pub fn untracked_by_phase() -> Vec<(&'static str, u64)> {
    // Read before the vector below is allocated, which would count.
    let maxima: [usize; PHASES] = std::array::from_fn(|i| UNTRACKED[i].load(Relaxed));
    (0..PHASES)
        .filter_map(|i| {
            let max = maxima[i];
            let name = match i {
                0 => Some(&NONE),
                i if i == PHASES - 1 => Some(&OTHER),
                i => NAMES[i].get(),
            };
            Some((*name?, u64::try_from(max).ok()?)).filter(|&(_, b)| b > 0)
        })
        .collect()
}

/// Counts `bytes` reserved, before they are allocated.
pub(crate) fn reserved(bytes: u64) {
    if counts() {
        BEYOND.fetch_sub(signed(bytes), Relaxed);
    }
}

/// Counts `bytes` of a reservation for `purpose` released. A release before the free
/// of what it covered puts those bytes beyond the ledger at once: it is recorded in the
/// phase of `purpose`.
pub(crate) fn released(purpose: &'static str, bytes: u64) {
    if !counts() {
        return;
    }
    let bytes = signed(bytes);
    let beyond = BEYOND.fetch_add(bytes, Relaxed).saturating_add(bytes);
    record(phase_of(purpose), beyond);
}

fn signed(bytes: u64) -> isize {
    isize::try_from(bytes).unwrap_or(isize::MAX)
}

/// Records `beyond`, a value [`BEYOND`] just took, in the maximum of `phase`. The
/// arithmetic saturates: an unlimited ledger may hold a reservation of `u64::MAX`
/// bytes, and the allocator must not panic.
fn record(phase: usize, beyond: isize) {
    let beyond = beyond.saturating_sub(BASE.load(Relaxed));
    if let Ok(beyond @ 1..) = usize::try_from(beyond) {
        UNTRACKED[phase].fetch_max(beyond, Relaxed);
    }
}

/// The phase of this thread (module documentation).
fn this_phase() -> usize {
    let generation = GENERATION.load(Relaxed);
    TAG.try_with(Cell::get)
        .ok()
        .filter(|&(g, _)| g == generation)
        .map_or_else(|| LAST.load(Relaxed), |(_, p)| p)
}

fn freed(bytes: usize) {
    let bytes = held(bytes);
    LIVE.fetch_sub(bytes, Relaxed);
    BEYOND.fetch_sub(bytes, Relaxed);
}

/// Makes `purpose` the phase of this thread, and the last phase.
pub(crate) fn enter(purpose: &'static str) {
    if !counts() {
        return;
    }
    let phase = phase_of(purpose);
    LAST.store(phase, Relaxed);
    let generation = GENERATION.load(Relaxed);
    let _ = TAG.try_with(|tag| tag.set((generation, phase)));
}

/// The phase that `purpose` names, claimed if new. Allocates nothing: this runs inside
/// reservations, which may be made while the allocator counts.
fn phase_of(purpose: &'static str) -> usize {
    let claimed = CLAIMED.load(Relaxed).min(PHASES - 1);
    if let Some(i) = (1..claimed).find(|&i| NAMES[i].get() == Some(&purpose)) {
        return i;
    }
    let i = CLAIMED.fetch_add(1, Relaxed);
    if i >= PHASES - 1 {
        return PHASES - 1;
    }
    let _ = NAMES[i].set(purpose);
    i
}

fn grew(bytes: usize) {
    let bytes = held(bytes);
    // Saturating: a panic in the allocator would hang the program.
    let now = LIVE.fetch_add(bytes, Relaxed).saturating_add(bytes);
    PEAK.fetch_max(now, Relaxed);
    let beyond = BEYOND.fetch_add(bytes, Relaxed).saturating_add(bytes);
    record(this_phase(), beyond);
}

/// The counting allocator (module documentation).
#[derive(Debug)]
pub struct Counting;

// SAFETY: every block comes from `System` and goes back to it with the layout it was
// allocated with; the counters do not touch the blocks, and counting allocates nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc` is passed on unchanged.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() && counts() {
            grew(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() && counts() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if counts() {
            freed(layout.size());
        }
        // SAFETY: `ptr` was allocated by `System` with `layout` (every block of this
        // allocator is).
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let counts = counts();
        // The old and the new block may both exist while the data moves.
        if counts {
            grew(new_size);
        }
        // SAFETY: `ptr` was allocated by `System` with `layout`, and the caller
        // guarantees that `new_size` is valid for it.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if counts {
            freed(if p.is_null() { new_size } else { layout.size() });
        }
        p
    }
}
