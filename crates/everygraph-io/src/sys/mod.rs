// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Everything that differs between operating systems, and every `unsafe` block of the
//! crate.
//!
//! Why safe code is not enough: std has no memory maps, no way to preallocate a file, no
//! `posix_fadvise`, no `F_NOCACHE`, no way to ask what the page cache holds, no way to read
//! what memory macOS has free or Windows can commit, and no number of a file and no free
//! bytes of a disk on Windows. Each `unsafe` block below is one call into the C library,
//! the Mach interface or the Windows API (or memmap2's `MmapOptions::map`, which is one
//! `mmap`). A map of a range of a file is sound under the invariant that no writer modifies
//! the mapped bytes or truncates the file into them (`docs/spec/eg-container.md` § 11); in
//! the process, the sinks refuse every write that would reach a mapped range
//! (`src/claim.rs`).
//! The Unix calls pass no pointer, but for three: their arguments are a file descriptor
//! this module borrows from a live `File`, and integers. `cachestat` also passes pointers
//! to two local structures of the layout it is told, `mincore` the address of a live raw
//! map, whose bytes nothing reads, and a local array of a byte per page, and
//! `clock_gettime` a local `timespec`. The Windows calls of [`windows_memory`] and the
//! macOS calls of [`macos_memory`] and the process's peaks of [`windows_peak_commit`] and
//! [`mach_peak_resident`] pass a pointer to a local structure of the size they are told,
//! and `GetThreadTimes` pointers to four local `FILETIME`s. That of [`same_path`] and
//! [`volume`] passes the handle of a live `File` and a pointer to a local structure, and
//! that of [`windows_free_bytes`] a pointer to a local text that ends with a zero and one
//! to a local integer. `malloc_trim` takes an integer ([`trim_heap`]). A test's `prctl`
//! passes a pointer to a local seccomp filter.
//!
//! Miri test: none possible. Miri cannot run foreign calls or map files, nor model the real
//! hazard of a map, a writer outside the process. The crate's tests reach every block
//! natively instead: `tests/all/conformance.rs` (and that `fallocate` allocated the blocks
//! on Linux); `tests/written.rs` (`sync_file_range`);
//! `sys::tests::cached_bytes_follow_the_page_cache` (`cachestat` and `mincore` against a
//! read and `POSIX_FADV_DONTNEED`);
//! `a_cachestat_refused_by_seccomp_is_unknown_and_a_missing_one_asks_mincore` (`prctl`);
//! `sinks_refuse_a_mapped_file_and_maps_refuse_a_file_being_written` and
//! `a_file_sink_writes_beside_a_range_map_and_never_into_it` (the guard);
//! `tests/all/container.rs` (the lock across processes,
//! `a_second_writer_is_refused_while_the_first_lives_and_not_after_kill_9`, and a range map
//! against another process's commits); and, on the macOS and Windows runners of `ci.yml`'s
//! platforms job, `tests/all/memory_query.rs` (the process's peak against an array it
//! wrote, the figures against `sysctl` and `vm_stat`, and against `GlobalMemoryStatusEx`),
//! `tests/all/machine.rs` (the free bytes against `DriveInfo`), `tests/commit_limit.rs`,
//! `tests/job_memory_limit.rs` and
//! `sys::tests::a_hard_link_is_the_same_file_and_a_copy_is_not`. `malloc_trim` is reached
//! by `everygraph-cli`'s runs, through the monitor.
//!
//! Platforms: Linux and Android bypass the page cache with `O_DIRECT`, macOS and iOS
//! with `F_NOCACHE` (no `O_DIRECT` there), Windows with `FILE_FLAG_NO_BUFFERING`.
//! Elsewhere, and wherever the file system refuses, files are read through the cache
//! and the caller is told so.

#![allow(unsafe_code)]

mod cache;
mod file;
#[cfg(any(windows, test))]
mod identity;
mod lock;
mod process;
#[cfg(test)]
mod tests;

pub(crate) use cache::cached_bytes;
pub(crate) use file::{
    fadvise, map, open_uncached, preallocate, read_exact_at, read_up_to, reopen_direct,
    write_all_at, write_back,
};
#[cfg(windows)]
pub(crate) use identity::{same_path, volume, windows_free_bytes};
pub(crate) use lock::{
    Lock, is_sharing_violation, is_user_mapped, lock_holder, lock_options, same_file, try_lock,
    unlock,
};
#[cfg(target_os = "macos")]
pub(crate) use process::{mach_peak_resident, macos_memory};
pub(crate) use process::{thread_cpu_ns, trim_heap};
#[cfg(windows)]
pub(crate) use process::{windows_memory, windows_peak_commit};
