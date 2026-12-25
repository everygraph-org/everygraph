// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the machine has besides memory (`docs/ux-contract.md` P-2): the physical cores
//! the process may run on, and the storage of a directory.

use std::num::NonZeroUsize;
use std::path::Path;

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

/// The distinct cores of the CPUs in the calling thread's affinity mask.
#[cfg(target_os = "linux")]
fn affine_cores() -> Option<NonZeroUsize> {
    let set = rustix::thread::sched_getaffinity(None).ok()?;
    let mut cores = std::collections::HashSet::new();
    for cpu in (0..rustix::thread::CpuSet::MAX_CPU).filter(|&c| set.is_set(c)) {
        let topology = format!("/sys/devices/system/cpu/cpu{cpu}/topology");
        let read = |name: &str| std::fs::read_to_string(format!("{topology}/{name}")).ok();
        cores.insert((read("physical_package_id")?, read("core_id")?));
    }
    NonZeroUsize::new(cores.len())
}

/// The storage that holds the file or directory `path`: whether it is memory-backed (as
/// [`crate::memory_backed`] says) and the bytes free there. `None` where it cannot be
/// read, and on platforms other than Linux and macOS.
#[must_use]
pub fn storage(path: &Path) -> Option<Storage> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let fs = rustix::fs::statvfs(path).ok()?;
        Some(Storage {
            memory_backed: crate::memory_backed(path),
            free_bytes: fs.f_bavail.saturating_mul(fs.f_frsize),
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = path;
        None
    }
}
