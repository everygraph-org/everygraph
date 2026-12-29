// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The reserve: the memory a process holds that no ledger counts (`docs/ux-contract.md`,
//! P-21). A budget is the process's; its ledger gets the budget less the reserve. The
//! measurements are in `docs/FINDINGS.md`, "Memory and native I/O".

/// The process before any work: the runtime's data, the main thread's stack, the
/// allocator's first arena, and what the kernel holds for the process. A process holds
/// it once, whatever number of calls it makes at a time.
pub const PROCESS_RESERVE: u64 = 16 << 20;

/// The purpose under which a process's ledger holds [`PROCESS_RESERVE`]. That part is
/// room for what no ledger counts, not memory the ledger tracks: the count of heap
/// beyond the ledger ([`untracked`](crate::untracked)) leaves it out, so heap that a
/// process holds outside its ledger shows in that count below the reserve too.
pub const PROCESS_ITSELF: &str = "the process itself";

/// Each thread of a call: the touched pages of its stack, its kernel stack (16 KiB on
/// Linux), one write of at most 256 KiB not yet on the drive beyond the room the ledger
/// leaves (`everygraph_io::WRITE_PIECE`), and the heap it holds beyond the ledger. The
/// heap part is a count
/// ([`untracked`](crate::untracked)), which the no-OOM suite checks against
/// `reserve(threads, FileBytes::NONE, 0)`. The validation matrix checks the whole: no kill
/// and no anonymous peak above the budget (`docs/FINDINGS.md`, "Memory and native I/O").
const PER_THREAD: u64 = 2 << 20;

/// Bytes of memory per byte of page table: an 8-byte entry for each 4 KiB page, of a
/// mapped file or of anonymous memory, and for each table of 512 entries an entry in
/// the level above, up to the top: `1/512 + 1/512² + …` is `1/511`. Larger pages need
/// fewer, so the term is a bound. A table is a whole page: the part of a page that the
/// last table of each upper level leaves is in the process's part.
const PAGE_TABLE_SHARE: u64 = 511;

/// Bytes of a file read through the page cache, through a map or by buffered reads, per
/// byte of the index that the page cache keeps of its pages, at the most. On Linux the
/// index is a tree of nodes: one for each 64 pages of 4 KiB
/// that were read, and one above each 64 nodes. A control group is charged 592 bytes for
/// a node, so the share is `4096 × 63 / 592`, rounded down. The charge goes to the group
/// that reads a page first through the page cache, as kernel memory. It stays when the
/// page is dropped: the node then holds the page's shadow entry, and the kernel frees
/// such nodes only once they are many against the group's memory. So a run that reads a
/// cold file through its map under a hard limit can hold the whole index beside its
/// ledger. The term is a bound: a direct read, and a file that another group read first,
/// charge nothing (`docs/FINDINGS.md`, "Memory and native I/O").
const PAGE_INDEX_SHARE: u64 = 435;

/// The bytes of files that a call holds through the system, as the terms of the
/// [`reserve`] count them. A part of a file that the call reads direct is in neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileBytes {
    /// Bytes that the call maps: the page tables' term.
    pub mapped: u64,
    /// Bytes that the call reads through the page cache, through a map or by buffered
    /// reads: the index's term.
    pub cached: u64,
}

impl FileBytes {
    /// No file.
    pub const NONE: Self = Self::mapped(0);

    /// Files of `bytes` bytes read through their map.
    #[must_use]
    pub const fn mapped(bytes: u64) -> Self {
        Self {
            mapped: bytes,
            cached: bytes,
        }
    }

    /// What a call holds when the process still holds `left` of the same files from
    /// earlier calls: each term counts the larger of the two.
    ///
    /// ```
    /// use everygraph_core::FileBytes;
    ///
    /// let left = FileBytes { mapped: 10, cached: 80 };
    /// let held = FileBytes::mapped(40).at_least(left);
    /// assert_eq!(held, FileBytes { mapped: 40, cached: 80 });
    /// ```
    #[must_use]
    pub const fn at_least(self, left: Self) -> Self {
        Self {
            mapped: if self.mapped > left.mapped {
                self.mapped
            } else {
                left.mapped
            },
            cached: if self.cached > left.cached {
                self.cached
            } else {
                left.cached
            },
        }
    }
}

/// The page tables of `bytes` bytes of anonymous memory, or of a mapped file: the term of
/// the [`reserve`] for the ledger and the mapped files, and what an allocator counts beside
/// the blocks that it keeps ([`Kept`](super::Kept)).
///
/// A page table is a whole page, so a block smaller than what one of them maps (2 MiB with
/// pages of 4 KiB) can hold more than this: the rest is in the process's part of the
/// reserve.
///
/// ```
/// use everygraph_core::page_tables;
///
/// // A table of 4 KiB for each 2 MiB, and 8 bytes a table in the level above.
/// assert!(page_tables(1 << 30) >= 512 * (4096 + 8));
/// assert_eq!((page_tables(1), page_tables(0)), (1, 0));
/// ```
#[must_use]
pub const fn page_tables(bytes: u64) -> u64 {
    bytes.div_ceil(PAGE_TABLE_SHARE)
}

/// The reserve of a call on `threads` threads that holds `files` through the system and
/// `ledger` bytes in its ledger: the process, the threads, the page tables of the mapped
/// files and of the ledger, and the page cache's index of the files read through it.
///
/// ```
/// use everygraph_core::{FileBytes, PROCESS_RESERVE, reserve};
///
/// let none = FileBytes::NONE;
/// assert!(reserve(1, none, 0) < reserve(16, none, 0));
/// // A GiB holds 2 MiB of page tables, and a page of the level above them.
/// assert!(reserve(1, none, 1 << 30) - reserve(1, none, 0) >= (2 << 20) + 4096);
/// // A mapped byte holds more than a byte of the ledger: its part of the index.
/// let file = FileBytes::mapped(1 << 30);
/// assert!(reserve(1, file, 0) > reserve(1, none, 1 << 30));
/// // A part read by buffered reads holds its index and no page table.
/// let buffered = FileBytes { mapped: 0, ..file };
/// assert!(reserve(1, none, 0) < reserve(1, buffered, 0));
/// assert!(reserve(1, buffered, 0) < reserve(1, file, 0));
/// assert_eq!(reserve(0, none, 0), PROCESS_RESERVE);
/// ```
#[must_use]
pub fn reserve(threads: usize, files: FileBytes, ledger: u64) -> u64 {
    PROCESS_RESERVE
        .saturating_add(crate::widen(threads).saturating_mul(PER_THREAD))
        .saturating_add(page_tables(files.mapped.saturating_add(ledger)))
        .saturating_add(files.cached.div_ceil(PAGE_INDEX_SHARE))
}

/// The smallest budget of a call that holds `ledger` bytes in its ledger, on `threads`
/// threads that hold `files`: those bytes and the [`reserve`] beside them.
///
/// ```
/// use everygraph_core::{FileBytes, budget_for, ledger_within};
///
/// let files = FileBytes::mapped(1 << 28);
/// let budget = budget_for(1 << 20, 4, files);
/// assert!(ledger_within(budget, 4, files) >= 1 << 20);
/// assert!(ledger_within(budget - 1, 4, files) < 1 << 20);
/// ```
#[must_use]
pub fn budget_for(ledger: u64, threads: usize, files: FileBytes) -> u64 {
    ledger.saturating_add(reserve(threads, files, ledger))
}

/// The most a ledger can hold within `budget`, beside the reserve of a call on `threads`
/// threads that holds `files`: the largest `ledger` whose [`budget_for`] is not above it,
/// or 0.
///
/// ```
/// use everygraph_core::{FileBytes, budget_for, ledger_within};
///
/// let (budget, files) = (1 << 30, FileBytes::mapped(1 << 28));
/// let ledger = ledger_within(budget, 4, files);
/// assert!(budget_for(ledger, 4, files) <= budget);
/// assert!(budget_for(ledger + 1, 4, files) > budget);
/// assert_eq!(ledger_within(1 << 20, 4, FileBytes::NONE), 0);
/// ```
#[must_use]
pub fn ledger_within(budget: u64, threads: usize, files: FileBytes) -> u64 {
    let fits = |ledger: u64| budget_for(ledger, threads, files) <= budget;
    if !fits(0) {
        return 0;
    }
    // The ledger and its page tables take about `ledger × (1 + 1 / PAGE_TABLE_SHARE)`:
    // start just above the answer and step down; the rounding of `div_ceil` moves it by
    // a few bytes.
    let room = budget - reserve(threads, files, 0);
    let (share, whole) = (
        u128::from(PAGE_TABLE_SHARE),
        u128::from(PAGE_TABLE_SHARE + 1),
    );
    let mut ledger = u64::try_from(u128::from(room) * share / whole).unwrap_or(u64::MAX) + 2;
    while ledger > 0 && !fits(ledger) {
        ledger -= 1;
    }
    ledger
}
