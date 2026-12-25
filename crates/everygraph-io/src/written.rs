// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bytes written and not yet on the drive. They are held in memory, in the page cache.
//! On Linux that memory is charged to the process's control group, and the kernel
//! cannot drop a page while it is dirty or being written back. When the drive takes the
//! bytes more slowly than the process writes them, these pages fill the room that a
//! hard limit (`MemoryMax`) leaves beside the ledger, and the kernel kills the process.
//! In the nightly no-OOM runs on the GitHub runners, builds at a budget of 191 MB were
//! killed with 18 MB dirty and 43 MB under writeback beside 194 MB of anonymous memory,
//! and no other page to reclaim (exploratory).
//!
//! So every file that the sinks of this crate and [`ScratchFile`](crate::ScratchFile) write counts its bytes
//! not yet written back, in one count for the process. [`PAGES`](crate::PAGES) counts
//! them with its kept blocks (`everygraph_core::Kept`), so a root budget holds them
//! within its limit, beside its ledger:
//!
//! - a reservation that would take the ledger and them above the limit has them written
//!   back first;
//! - between reservations, a write reads the room: the limit less what the root holds
//!   (the ledger, and the reserve of the process and of each call) and what the kept
//!   blocks hold, their page tables too. Once a write takes them above half of the room,
//!   the writer starts the writeback of its file; above the room, the writer waits until
//!   the files with the most bytes are written back, down to half of the room.
//!
//! Writeback is `sync_file_range`, as `RocksDB`'s `strict_bytes_per_sync` and
//! `PostgreSQL`'s `backend_flush_after` bound the dirty pages of their writes: data only,
//! so a clean page needs no journal commit. A file written back is not durable; the
//! callers that need that still sync. A write is cut into pieces of at most
//! [`WRITE_PIECE`], so the count passes the room by at most one piece per thread that
//! writes, which the reserve's term for a thread holds (`docs/ux-contract.md` P-21).
//!
//! A writeback that fails is kept for its file, whichever thread met it: the file's next
//! write, settle and sync fail, and every one after. `sync_file_range` reports the error
//! once for the file's handle, and the sinks have one handle, so a later `fsync` would
//! not see it, and a sink could be renamed as durable without its lost pages
//! (`PostgreSQL` treats a failed writeback as lost data for the same reason).
//!
//! A file keeps its count until its pages are clean or gone with the file. A file that
//! leaves this crate (`into_file`, a `finish`), or is dropped under its name, is written
//! back first, because nothing counts its pages after.
//!
//! The root tells its limit when it is made and when it is raised (`raise_to`), and
//! each change of what its ledger holds, in it or in a budget inside it, as a change;
//! when it is dropped, it frees what it still holds. The pages keep the limit and the
//! sum of the changes, and read the room from them when a write asks. The bound holds
//! for one root of [`PAGES`](crate::PAGES) at a time: the limit is that of the root made
//! last, and stays after it is dropped. Before the first root, and under a
//! root without a limit, the room is unbounded: nothing is written back and nothing
//! waits (ADR 0031, "Written pages"). Only Linux charges the page cache to a limit that
//! the process runs under, so elsewhere nothing is counted; nor is a write to a pipe, a
//! FIFO, a socket or a character device, which holds no page of the page cache. A
//! direct write of a [`BlockWriter`](crate::BlockWriter) is not counted: the file
//! system is trusted to bypass the page cache (ADR 0031, "Linux").

use std::fs::File;
use std::io;
use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
use std::sync::atomic::{AtomicI32, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

use everygraph_core::widen;

use crate::claim::Claim;
use crate::sys;

/// The most bytes written to a file in one call of a sink of this crate.
pub const WRITE_PIECE: usize = 256 << 10;

/// Bytes written and not yet written back, of all the files: at least the sum of their
/// counts.
static UNSYNCED: AtomicU64 = AtomicU64::new(0);

/// The limit of the root of [`PAGES`](crate::PAGES); `u64::MAX` when nothing limits it.
static LIMIT: AtomicU64 = AtomicU64::new(u64::MAX);

/// What the root holds, as it tells it in changes, and the kept blocks with their page
/// tables, as `everygraph_core::Kept::bytes` has them: one count, so that a block that
/// moves between the two is never missed between two reads.
static HELD: AtomicU64 = AtomicU64::new(0);

/// The files that count, for the writer that waits for the largest.
static FILES: Mutex<Vec<Weak<Pending>>> = Mutex::new(Vec::new());

/// Signalled, under `FILES`'s lock, once a writer that wrote a file back has let it go.
static LET_GO: Condvar = Condvar::new();

/// The code of an input/output error, what a failed writeback reports.
#[cfg(unix)]
const EIO: i32 = libc::EIO;
#[cfg(not(unix))]
const EIO: i32 = 5;

/// The one handle of a file being written, its bytes written since its last writeback,
/// and the error of its first failed writeback.
#[derive(Debug)]
struct Pending {
    /// `None` only once the file was taken out, or while it closes.
    file: Option<File>,
    bytes: AtomicU64,
    /// The system's code of the error, or 0.
    failed: AtomicI32,
}

impl Pending {
    fn file(&self) -> &File {
        self.file
            .as_ref()
            .expect("the file closes only with its count")
    }

    /// Writes the file back and waits for it; returns the bytes taken off the count. A
    /// failure is kept.
    fn write_back(&self) -> u64 {
        let bytes = self.bytes.swap(0, AcqRel);
        if bytes == 0 {
            return 0;
        }
        let done = sys::write_back(self.file(), true);
        #[cfg(all(test, unix))]
        let done = done.and(tests::injected(self.file()));
        self.keep(done);
        UNSYNCED.fetch_sub(bytes, AcqRel);
        bytes
    }

    /// Keeps the error of a failed writeback, the first one.
    fn keep(&self, done: io::Result<()>) {
        if let Err(error) = done {
            // A writeback's errors come from the system; EIO for any other.
            let code = error.raw_os_error().filter(|&c| c != 0).unwrap_or(EIO);
            let _ = self.failed.compare_exchange(0, code, AcqRel, Acquire);
        }
    }

    /// The error of the file's first failed writeback, if one failed.
    fn kept(&self) -> io::Result<()> {
        match self.failed.load(Acquire) {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    /// Takes the file's bytes off the count without a writeback.
    fn forget(&self) {
        UNSYNCED.fetch_sub(self.bytes.swap(0, AcqRel), AcqRel);
    }

    /// Writes the file back and waits for it when the room is bounded; otherwise takes
    /// its bytes off the count.
    fn settle(&self) {
        if LIMIT.load(Acquire) == u64::MAX {
            self.forget();
        } else {
            self.write_back();
        }
    }
}

/// A file being written, with the count of its bytes not yet written back (module
/// documentation). It owns the file's one handle. Dropping it waits for what the file
/// still holds, unless the file has no name left (its pages go with it) or the room is
/// unbounded.
#[derive(Debug)]
pub(crate) struct Written {
    /// `None` only once [`into_file`](Self::into_file) took the file out.
    pending: Option<Arc<Pending>>,
    /// A regular file or a block device, on Linux. A pipe, a FIFO, a socket or a
    /// character device has no pages to write back (`sync_file_range` fails with
    /// `ESPIPE`): its writes go through.
    counted: bool,
    /// The claim of the sink that writes the file, released when the sink ends, in its
    /// thread: before the file closes, which another thread's writeback may delay. Once
    /// the last handle of a file without a name closes, the system gives its inode to
    /// the next file, which the claim would hold.
    claim: Option<Claim>,
}

impl Written {
    /// The count of `file`, which it now owns with the claim of its sink, if any.
    pub(crate) fn new(file: File, claim: Option<Claim>) -> Self {
        let counted = cfg!(target_os = "linux") && file.metadata().is_ok_and(|m| has_pages(&m));
        let pending = Arc::new(Pending {
            file: Some(file),
            bytes: AtomicU64::new(0),
            failed: AtomicI32::new(0),
        });
        if counted {
            let mut files = lock();
            files.retain(|f| f.strong_count() > 0);
            files.push(Arc::downgrade(&pending));
        }
        Self {
            pending: Some(pending),
            counted,
            claim,
        }
    }

    fn pending(&self) -> &Pending {
        self.pending
            .as_deref()
            .expect("the file is taken out only with the count")
    }

    /// The file, to write it or to read it.
    pub(crate) fn file(&self) -> &File {
        self.pending().file()
    }

    /// The claim of the sink that writes the file.
    pub(crate) fn claim(&self) -> &Claim {
        self.claim.as_ref().expect("only a sink asks for its claim")
    }

    /// Counts `bytes` just written to the file, and writes files back as the room says
    /// (module documentation).
    ///
    /// # Errors
    ///
    /// A writeback of this file failed, now or before.
    pub(crate) fn wrote(&self, bytes: usize) -> io::Result<()> {
        if !self.counted {
            return Ok(());
        }
        let pending = self.pending();
        let bytes = widen(bytes);
        // The total first: a writeback takes a file's bytes off it only after they are in
        // it.
        let total = UNSYNCED.fetch_add(bytes, AcqRel) + bytes;
        pending.bytes.fetch_add(bytes, AcqRel);
        let room = room();
        if total > room / 2 {
            pending.keep(sys::write_back(pending.file(), false));
        }
        if total > room {
            give_back(total - room / 2);
        }
        pending.kept()
    }

    /// Writes the file back and waits for it when the room is bounded; otherwise takes
    /// its bytes off the count. For a file that stays under its name.
    ///
    /// # Errors
    ///
    /// A writeback of this file failed, now or before.
    pub(crate) fn settle(&self) -> io::Result<()> {
        self.pending().settle();
        self.checked()
    }

    /// Syncs the file (`fsync`), which then leaves the count.
    ///
    /// # Errors
    ///
    /// The sync failed, or a writeback of this file failed before, which the sync may
    /// no longer see.
    pub(crate) fn sync(&self) -> io::Result<()> {
        let pending = self.pending();
        pending.file().sync_all()?;
        self.checked()?;
        pending.forget();
        Ok(())
    }

    /// The error of a failed writeback of the file, read once no other thread writes it
    /// back: a give-back that holds the file may have met an error that this thread's
    /// own writeback or sync no longer sees, and keeps it before it lets go.
    fn checked(&self) -> io::Result<()> {
        let pending = self
            .pending
            .as_ref()
            .expect("the file is taken out only with the count");
        // A give-back takes the file out of the list under this lock, and lets it go
        // before it signals under it, so no signal is lost between check and wait.
        let mut files = lock();
        while Arc::strong_count(pending) > 1 {
            #[cfg(all(test, unix))]
            tests::waiting(pending.file());
            files = LET_GO.wait(files).unwrap_or_else(PoisonError::into_inner);
        }
        drop(files);
        pending.kept()
    }

    /// The file, once [settled](Self::settle): it leaves the count.
    ///
    /// # Errors
    ///
    /// A writeback of this file failed, now or before.
    pub(crate) fn into_file(mut self) -> io::Result<File> {
        self.settle()?;
        let mut pending = self
            .pending
            .take()
            .expect("the file is taken out only with the count");
        // A writer that writes the largest files back holds one of them at a time, while
        // it writes it back: wait until it lets this one go.
        let mut files = lock();
        loop {
            match Arc::try_unwrap(pending) {
                Ok(mut alone) => {
                    return Ok(alone
                        .file
                        .take()
                        .expect("the file closes only with its count"));
                }
                Err(shared) => {
                    pending = shared;
                    files = LET_GO.wait(files).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        drop(self.claim.take());
        let Some(pending) = &self.pending else {
            return;
        };
        if pending.bytes.load(Acquire) == 0 {
            return;
        }
        // A file without a name and without a map loses its pages with its last handle,
        // and its bytes leave the count then (`Pending`'s drop).
        if !unlinked(pending.file()) {
            pending.settle();
        }
    }
}

impl Drop for Pending {
    /// The last handle closes first: the pages of a file without a name go with it, so
    /// its bytes leave the count only after its pages left the page cache. A file with
    /// a name was settled before (`Written`'s drop, `into_file`).
    fn drop(&mut self) {
        drop(self.file.take());
        self.forget();
    }
}

/// Whether a file of `meta` keeps written pages in the page cache: a regular file or a
/// block device.
fn has_pages(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        meta.is_file() || meta.file_type().is_block_device()
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(unix)]
fn unlinked(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    file.metadata().is_ok_and(|m| m.nlink() == 0)
}

#[cfg(not(unix))]
fn unlinked(_: &File) -> bool {
    false
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Weak<Pending>>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Bytes that the process holds written and not yet written back (0 off Linux).
#[must_use]
pub fn unsynced() -> u64 {
    UNSYNCED.load(Acquire)
}

/// A root is made with a limit of `limit` bytes (`everygraph_core::Kept::rooted`).
pub(crate) fn rooted(limit: u64) {
    LIMIT.store(limit, Release);
}

/// The root's limit rose to `limit`.
pub(crate) fn raised(limit: u64) {
    LIMIT.fetch_max(limit, AcqRel);
}

/// The root, or the kept blocks, hold `bytes` more.
pub(crate) fn held(bytes: u64) {
    HELD.fetch_add(bytes, AcqRel);
}

/// The root, or the kept blocks, hold `bytes` fewer.
pub(crate) fn freed(bytes: u64) {
    HELD.fetch_sub(bytes, AcqRel);
}

/// The room left to the written bytes: the limit less [`HELD`], `u64::MAX` with no
/// limit. With one root of [`PAGES`](crate::PAGES) at a time, the limit is read first:
/// while the root lives it only rises, so the limit read is at most the limit when what is
/// held is read, and the room is at most the room at that moment.
fn room() -> u64 {
    match LIMIT.load(Acquire) {
        u64::MAX => u64::MAX,
        limit => limit.saturating_sub(HELD.load(Acquire)),
    }
}

/// Writes back the files with the most bytes first, and waits for them, until `bytes`
/// are off the count or none is left. A failed writeback is kept for its file. It holds
/// no list of the files: it runs where memory is short.
pub(crate) fn give_back(bytes: u64) {
    let mut given = 0;
    while given < bytes {
        // One file held at a time, while it is written back (`Written::into_file`).
        let Some(file) = largest() else { break };
        let held = Holding(Some(file));
        given += held.0.as_ref().map_or(0, |file| file.write_back());
    }
}

/// The file with the most bytes not yet written back.
fn largest() -> Option<Arc<Pending>> {
    lock()
        .iter()
        .filter_map(Weak::upgrade)
        .map(|file| (file.bytes.load(Acquire), file))
        .filter(|(bytes, _)| *bytes > 0)
        .max_by_key(|(bytes, _)| *bytes)
        .map(|(_, file)| file)
}

/// A file held for its writeback, let go when dropped, also by a panic.
struct Holding(Option<Arc<Pending>>);

impl Drop for Holding {
    fn drop(&mut self) {
        if let Some(file) = self.0.take() {
            let_go(file);
        }
    }
}

/// Lets go of a file held for its writeback, and wakes an `into_file` that waits for
/// it. The hold goes before the lock is taken, so that a file that closes with it does
/// not close under the lock; `into_file` checks under the lock and waits in one step, so
/// the signal is not lost.
fn let_go(file: Arc<Pending>) {
    drop(file);
    let _files = lock();
    LET_GO.notify_all();
}

#[cfg(all(test, unix))]
mod tests {
    #[cfg(target_os = "linux")]
    use std::io::Write as _;
    use std::os::fd::{AsRawFd as _, OwnedFd};

    use super::*;

    /// The handle whose writebacks fail, or -1.
    static FAILING: AtomicI32 = AtomicI32::new(-1);

    /// The handle of the last file whose `checked` waited for a give-back, or -1.
    static WAITING: AtomicI32 = AtomicI32::new(-1);

    /// Called by `Written::checked` before it waits for a give-back.
    pub(super) fn waiting(file: &File) {
        WAITING.store(file.as_raw_fd(), Release);
    }

    /// `EIO` for a writeback of the file that a test makes fail.
    pub(super) fn injected(file: &File) -> io::Result<()> {
        if FAILING.load(Acquire) == file.as_raw_fd() {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }

    /// A writeback of a file that fails in another thread's give-back is kept for the
    /// file: its next write, settle and sync fail, the sync although its own `fsync`
    /// passes. The source of truth is the error put into the writeback.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_failed_writeback_fails_the_next_write_settle_and_sync_of_its_file() {
        let dir = crate::test_dir::TestDir::new("written-failed");
        let file = File::create(dir.join("file")).expect("a file");
        let written = Written::new(file, None);
        let write = |written: &Written| {
            written.file().write_all(&[1; 4096]).expect("a write");
            written.wrote(4096)
        };
        write(&written).expect("no writeback yet");
        FAILING.store(written.file().as_raw_fd(), Release);
        std::thread::scope(|s| s.spawn(|| give_back(u64::MAX)).join().expect("no panic"));
        FAILING.store(-1, Release);
        for (call, result) in [
            ("write", write(&written)),
            ("settle", written.settle()),
            ("sync", written.sync()),
        ] {
            let code = result.err().and_then(|e| e.raw_os_error());
            assert_eq!(code, Some(libc::EIO), "{call}");
        }
    }

    /// A give-back takes the file with the most bytes first, whatever the order of the
    /// list. It holds beside another test's give-back too, which takes them in the same
    /// order: the small file's count is read first.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_give_back_takes_the_largest_file_first() {
        let dir = crate::test_dir::TestDir::new("written-largest");
        let [small, large, middle] =
            [("small", 1), ("large", 3), ("middle", 2)].map(|(name, n)| {
                let written = Written::new(File::create(dir.join(name)).expect("a file"), None);
                let bytes = n * 4096;
                written
                    .file()
                    .write_all(&[1; 3 * 4096][..bytes])
                    .expect("a write");
                written.wrote(bytes).expect("no writeback yet");
                written
            });
        give_back(1);
        let [small, middle, large] =
            [&small, &middle, &large].map(|w| w.pending().bytes.load(Acquire));
        assert!(
            large == 0 || small > 0 && middle > 0,
            "{small} {middle} {large}"
        );
    }

    /// `into_file` gives the file's own handle back, also while a writeback holds the
    /// file: it waits until the writer lets it go, and needs no free handle.
    #[test]
    fn into_file_waits_for_a_writeback_and_keeps_its_handle() {
        let (_reader, writer) = std::io::pipe().expect("a pipe");
        let file = File::from(OwnedFd::from(writer));
        let fd = file.as_raw_fd();
        let written = Written::new(file, None);
        let held = Arc::clone(written.pending.as_ref().expect("the count"));
        std::thread::scope(|s| {
            let taker = s.spawn(|| written.into_file());
            for _ in 0..10_000 {
                if taker.is_finished() {
                    break;
                }
                std::thread::yield_now();
            }
            assert!(!taker.is_finished(), "into_file waits for the writeback");
            let_go(held);
            let file = taker.join().expect("no panic").expect("the file");
            assert_eq!(file.as_raw_fd(), fd, "the file's own handle");
        });
    }

    /// A writeback that another thread holds the file for, and that fails, fails the
    /// file's `into_file`, `sync` and `settle` though their own writeback found nothing
    /// left to write: each waits until the give-back lets the file go and reads the
    /// error it kept. The test thread plays the give-back: it holds the file, keeps an
    /// `EIO`, and lets go. The source of truth is the error put in.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_failed_writeback_in_another_thread_fails_into_file_sync_and_settle() {
        let dir = crate::test_dir::TestDir::new("written-held");
        type End = fn(Written) -> io::Result<()>;
        let ends: [(&str, End); 3] = [
            ("into_file", |w| w.into_file().map(drop)),
            ("sync", |w| w.sync()),
            ("settle", |w| w.settle()),
        ];
        for (k, (call, end)) in ends.into_iter().enumerate() {
            let file = File::create(dir.join(format!("file-{k}"))).expect("a file");
            let written = Written::new(file, None);
            let held = Arc::clone(written.pending.as_ref().expect("the count"));
            let fd = held.file().as_raw_fd();
            WAITING.store(-1, Release);
            std::thread::scope(|s| {
                let ender = s.spawn(|| end(written));
                while WAITING.load(Acquire) != fd && !ender.is_finished() {
                    std::thread::yield_now();
                }
                assert_eq!(WAITING.load(Acquire), fd, "{call} waits for the give-back");
                held.keep(Err(io::Error::from_raw_os_error(libc::EIO)));
                let_go(held);
                let code = ender.join().expect("no panic").err();
                assert_eq!(
                    code.and_then(|e| e.raw_os_error()),
                    Some(libc::EIO),
                    "{call}"
                );
            });
        }
    }

    /// A kept block counts as held while it is kept, as much as a root counts for it
    /// (`Kept::bytes`), and leaves the count when it is reused or given back.
    #[test]
    fn a_kept_block_leaves_what_is_held_when_it_is_reused() {
        let _alone = crate::pages::tests::alone();
        let beside = || HELD.load(Acquire).wrapping_sub(crate::pages::tests::held());
        let before = beside();
        for _ in 0..2 {
            let mut block: Vec<u8, _> = Vec::new_in(crate::PAGES.allocator());
            block
                .try_reserve_exact(crate::LARGE_BLOCK)
                .expect("a block");
        }
        crate::pages::give_back_blocks();
        assert_eq!(beside(), before);
    }
}
