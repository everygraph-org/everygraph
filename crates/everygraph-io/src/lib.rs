// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native I/O for Everygraph: the crate where the file system and the operating system
//! are allowed. Everything above reads through [`ByteSource`] and stays portable
//! (ADR 0002); this crate supplies the backends a native build plugs in.
//!
//! **Sources** (all implement [`ByteSource`] and are `Send + Sync`):
//!
//! | Backend | For | Zero-copy | Advice |
//! |---|---|---|---|
//! | [`MemorySource`] (from the core) | bytes already in memory | yes | ignored |
//! | [`MmapSource`] | the in-RAM mode: a mapped file, warm or under pressure (ADR 0011) | yes | `madvise` |
//! | [`FileSource::open`] | positional reads through the page cache | no | `posix_fadvise` |
//! | [`FileSource::open_direct`] | a large input read once (`O_DIRECT`, `F_NOCACHE` on macOS) | no | ignored |
//!
//! [`FileRange`] holds a range of a file (the data part of a graph file) for the engine,
//! which streams it in the read mode of its plan (`everygraph_core::ReadModes`): through
//! the page cache, or around it on Linux. It also says how many of its bytes the page
//! cache holds (`cachestat`, or `mincore` before Linux 6.5).
//!
//! [`Segments`](everygraph_core::Segments) and
//! [`SegmentReader`](everygraph_core::SegmentReader) read a source in bounded chunks,
//! which zero-copy backends serve in place and direct backends fill without a bounce
//! copy.
//!
//! **Sinks:** [`AppendSink`] (buffered, front to back), [`BlockWriter`] (a preallocated
//! file filled in aligned blocks by many threads), [`FileSink`] (a file read and written
//! in place, with `fsync`: the `ByteSink` of formats updated in place, such as the `.eg`
//! container), and [`persist`], the rename that makes a finished file take its name
//! durably. The [`sink`] module says why there are three.
//!
//! **Later backends** need no change here or in the trait. An HTTP-range source
//! implements `len` and `read_at` (one range request each) and may take
//! [`AccessHint::WillNeed`] as the signal to prefetch.
//!
//! **Tests:** with the feature `faults`, `faults::Faulty` wraps any source or sink, and
//! `faults::FaultyWriter` any writer, and fails the k-th operation (`ENOSPC`, `EIO`, a
//! short read), loses a synced write, or keeps the pages of a failed sync from ever
//! becoming durable.
//!
//! **Tables:** with the feature `tables`, `table::TableWriter` writes a result table as
//! Parquet, Arrow IPC, CSV or JSON.
//!
//! **Memory:** [`SystemMemoryProbe`], the implementation of
//! `everygraph_core::MemoryProbe` on Linux, macOS and Windows: the physical memory,
//! what is available now, the limits of the process's control group or job object, and
//! on Windows the commit charge left. [`PAGES`], the page backend of `everygraph_core::Budget`: buffers of
//! [`LARGE_BLOCK`] bytes or more are mapped on their own and unmapped when freed, so
//! the process gives them back to the system. [`Heap`], the global allocator of the
//! command line and of the Python module: it maps large blocks as `PAGES` does, serves
//! the blocks from a page up from slabs whose freed pages go back to the system, and
//! counts what the process holds beyond its ledger (`everygraph_core::untracked`).
//! [`memory_backed`]: whether a directory is on a file system held in memory, where
//! scratch counts as memory. [`Monitor`]: on Linux, the process's anonymous memory
//! against its root ledger every 100 ms, and the kept blocks given back on a drift;
//! [`process_peak`]: the process's peak as its system counts it, for a run's record.
//! [`disk_read`]: what the process read from the disk, for the line of a run that reads its
//! file again.
//!
//! **The rest of the machine:** [`physical_cores`], and [`storage`]: whether a directory
//! is memory-backed and the bytes free there, as the planner reads them. [`CallClock`]:
//! the wall time of a call and a thread's processor time, which a run measures its rates
//! with (`everygraph_core::Clock`). [`System`]: what a run ran on, for its record, and
//! [`KernelHeld`]: what the kernel holds for the process's control group.
//!
//! The `unsafe` blocks of the crate are in four private modules. `sys`: the memory map
//! of a file and calls into the C library; the map is safe to offer under the
//! invariant stated on [`MmapSource`], which the sinks enforce within the process, and
//! a graph file is mapped by range, which commits by any process leave alone. `pages`:
//! the allocator behind [`PAGES`], anonymous maps and their unmaps. `heap`: the global
//! allocator [`Heap`], and `heap::slabs`: its slabs.

// The allocation list of `clippy.toml` holds for the crate's own code; tests size their
// buffers directly.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "unit tests size their buffers directly"
    )
)]

#[cfg(feature = "faults")]
#[allow(
    clippy::disallowed_methods,
    reason = "fault injection for tests, never in a shipped build"
)]
pub mod faults;
pub mod sink;
#[cfg(feature = "tables")]
pub mod table;

mod claim;
mod clock;
mod file;
mod file_range;
mod heap;
mod machine;
mod memory_probe;
mod mmap;
mod monitor;
mod pages;
mod sys;
mod system;
#[cfg(test)]
mod test_dir;
mod written;

use std::io;

pub use everygraph_core::{AccessHint, ByteSource, MemorySource};
use everygraph_core::{ReadError, SEGMENT_ALIGN};

pub use clock::{CallClock, now_ns};
pub use file::FileSource;
pub use file_range::FileRange;
pub use heap::Heap;
pub use machine::{compresses, physical_cores, same_disk, same_file, storage};
pub use memory_probe::{
    PeakKind, ProcessPeak, SystemMemoryProbe, disk_read, memory_backed, process_peak,
};
pub use mmap::MmapSource;
pub use monitor::{Monitor, Reading, Seen, own_anon, own_group};
pub use pages::{KEPT_BLOCKS, LARGE_BLOCK, PAGES, kept_blocks};
pub use sink::{
    AppendSink, BlockWriter, FileSink, ScratchFile, can_create, nobody_writes, partial, persist,
};
pub use system::{KernelHeld, System};
pub use written::{WRITE_PIECE, unsynced};

/// The error for a read of `len` bytes at `offset` outside a source of `source_len`.
fn check_bounds(offset: u64, len: usize, source_len: u64) -> Result<(), ReadError> {
    let len = len as u64;
    match offset.checked_add(len) {
        Some(end) if end <= source_len => Ok(()),
        _ => Err(ReadError::OutOfBounds {
            offset,
            len,
            source_len,
        }),
    }
}

/// Bytes of a [`Bounce`]: 64 KiB.
const BOUNCE: usize = 64 << 10;

/// An aligned buffer for the parts of a direct read or write that are not aligned
/// ([`FileSource`], [`BlockWriter`]). It is on the stack of the thread that copies, and
/// only while it copies, so it is not heap outside the memory ledger that grows with the
/// threads. A longer copy is cut into pieces of [`BOUNCE`] bytes.
#[repr(C, align(4096))]
struct Bounce([u8; BOUNCE]);

const _: () = assert!(align_of::<Bounce>() == SEGMENT_ALIGN);

impl Bounce {
    const fn new() -> Self {
        Self([0; BOUNCE])
    }
}

fn backend_error(error: io::Error) -> ReadError {
    ReadError::Backend(Box::new(error))
}
