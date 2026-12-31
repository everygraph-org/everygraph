// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the machine has besides memory (`docs/ux-contract.md` P-2): the physical cores
//! the process may run on, and the storage of a directory.

use std::num::NonZeroUsize;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::{Mutex, PoisonError};

use everygraph_core::Storage;

/// The physical cores this process may run on: on Linux, the distinct cores (package
/// and core id, `/sys/devices/system/cpu/cpuN/topology`) of the CPUs in its affinity
/// mask, at most `std::thread::available_parallelism()`, which also follows the CPU
/// quota of its control group. Elsewhere, and where the topology cannot be read,
/// `available_parallelism()` alone, which on macOS and Windows counts hardware threads.
#[must_use]
pub fn physical_cores() -> NonZeroUsize {
    let threads = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    #[cfg(target_os = "linux")]
    if let Some(cores) = affine_cores() {
        return cores.min(threads);
    }
    threads
}

/// The distinct cores of the CPUs in the calling thread's affinity mask. The system tells them in
/// two files for each CPU, longer to read than a query takes: they are read again when the mask
/// is another one.
#[cfg(target_os = "linux")]
fn affine_cores() -> Option<NonZeroUsize> {
    static LAST: Mutex<Option<(rustix::thread::CpuSet, NonZeroUsize)>> = Mutex::new(None);
    let set = rustix::thread::sched_getaffinity(None).ok()?;
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, cores)) = last.as_ref().filter(|(of, _)| *of == set) {
        return Some(*cores);
    }
    let cores = cores_of(&set)?;
    *last = Some((set, cores));
    Some(cores)
}

#[cfg(target_os = "linux")]
fn cores_of(set: &rustix::thread::CpuSet) -> Option<NonZeroUsize> {
    let mut cores = std::collections::HashSet::new();
    for cpu in (0..rustix::thread::CpuSet::MAX_CPU).filter(|&c| set.is_set(c)) {
        let topology = format!("/sys/devices/system/cpu/cpu{cpu}/topology");
        let read = |name: &str| std::fs::read_to_string(format!("{topology}/{name}")).ok();
        cores.insert((read("physical_package_id")?, read("core_id")?));
    }
    NonZeroUsize::new(cores.len())
}

/// Whether the paths `a` and `b` lead to one file, whatever their spelling and through
/// symbolic and hard links: its device and its number there are the same. On Windows a file
/// system may give no number: two files that it does not tell apart are then one. On a
/// platform with neither, their canonical paths are the same. False where either is
/// missing, or where the system does not describe it.
#[must_use]
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        crate::sys::same_path(a, b)
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        let file = |path| {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(path)
                .ok()
                .map(|m: std::fs::Metadata| (m.dev(), m.ino()))
        };
        #[cfg(not(unix))]
        let file = |path| std::fs::canonicalize(path).ok();
        file(a).is_some_and(|a| file(b) == Some(a))
    }
}

/// Whether the files or directories `a` and `b` are on one file system, whatever their
/// paths, so that they share its free bytes: their device, or on Windows their volume, is
/// the same. False where the system does not say it, and for two subvolumes of btrfs or two
/// datasets of a ZFS pool, which share their free bytes and not their device.
#[must_use]
pub fn same_disk(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    let device = crate::sys::volume;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let device = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| m.dev())
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let device = |_: &Path| None::<u64>;
    device(a).is_some_and(|a| device(b) == Some(a))
}

/// The storage that holds the file or directory `path`: whether it is memory-backed (as
/// [`crate::memory_backed`] says) and the bytes free there. `None` where it cannot be
/// read, and on platforms other than Linux, macOS and Windows.
#[must_use]
pub fn storage(path: &Path) -> Option<Storage> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let fs = rustix::fs::statvfs(path).ok()?;
        Some(Storage {
            memory_backed: crate::memory_backed(path),
            free_bytes: free_bytes(fs.f_blocks, fs.f_bavail, fs.f_frsize),
        })
    }
    #[cfg(windows)]
    {
        Some(Storage {
            memory_backed: crate::memory_backed(path),
            free_bytes: Some(crate::sys::windows_free_bytes(path)?),
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = path;
        None
    }
}

/// `statfs` types of the file systems that can compress what is written to them (Linux `magic.h`,
/// and the sources of ZFS and of bcachefs): btrfs, ZFS, bcachefs, F2FS.
#[cfg(target_os = "linux")]
const COMPRESSING_FILE_SYSTEMS: [u32; 4] = [0x9123_683e, 0x2fc1_2fc1, 0xca45_1a4e, 0xf2f5_2010];

/// Whether a file written in the directory `dir` may take fewer bytes of its disk than it has:
/// where its file system can compress it, whether or not it is set to, and on Windows where the
/// directory has its new files compressed. False where this cannot be told.
#[must_use]
pub fn compresses(dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::memory_probe::magic(dir).is_some_and(|t| COMPRESSING_FILE_SYSTEMS.contains(&t))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const COMPRESSED: u32 = windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_COMPRESSED;
        std::fs::metadata(dir).is_ok_and(|dir| dir.file_attributes() & COMPRESSED != 0)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = dir;
        false
    }
}

/// The free bytes of a file system of `blocks` blocks of `size` bytes, `free` of them free
/// to this user. One that reports no blocks at all does not say its size.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn free_bytes(blocks: u64, free: u64, size: u64) -> Option<u64> {
    (blocks > 0).then(|| free.saturating_mul(size))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::free_bytes;

    /// A mount without a size needs a privilege: the rule is checked on its figures.
    #[test]
    fn a_file_system_without_a_size_has_unknown_free_bytes_and_a_full_one_none() {
        assert_eq!(free_bytes(0, 0, 4096), None);
        assert_eq!(free_bytes(64, 0, 4096), Some(0));
        assert_eq!(free_bytes(64, 3, 4096), Some(3 * 4096));
        assert_eq!(free_bytes(u64::MAX, u64::MAX, 4096), Some(u64::MAX));
    }
}
