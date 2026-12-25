// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The probe of the machine besides memory: cores, the storage of a directory, and the
//! wall time.

#![forbid(unsafe_code)]

use everygraph_io::{now_ns, physical_cores};

/// The wall time a file records is the system's, in nanoseconds since 1970.
#[test]
fn now_is_the_system_time_in_nanoseconds() {
    let system = || {
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        i64::try_from(since.as_nanos()).unwrap()
    };
    let before = system();
    let now = now_ns().unwrap();
    assert!((before..=system()).contains(&now), "{before} {now}");
}

#[test]
fn physical_cores_are_at_most_the_threads_the_process_may_use() {
    let threads = std::thread::available_parallelism().unwrap();
    assert!(physical_cores() <= threads);
}

/// A thread whose affinity mask holds one CPU sees one core, as under `taskset -c 0`
/// or a cpuset of one CPU. Two CPUs of one core are one core, and two CPUs of different
/// cores are two, as the kernel's list of the first CPU's siblings says.
#[test]
#[cfg(target_os = "linux")]
fn physical_cores_follow_the_affinity_mask() {
    use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};
    std::thread::spawn(|| {
        let mine = sched_getaffinity(None).unwrap();
        let allowed: Vec<usize> = (0..CpuSet::MAX_CPU).filter(|&c| mine.is_set(c)).collect();
        let first = allowed[0];
        // The physical cores, and the threads the process may use, under a mask.
        let cores = |cpus: &[usize]| {
            let mut set = CpuSet::new();
            for &cpu in cpus {
                set.set(cpu);
            }
            sched_setaffinity(None, &set).unwrap();
            let threads = std::thread::available_parallelism().unwrap().get();
            (physical_cores().get(), threads)
        };
        assert_eq!(cores(&[first]).0, 1);
        let Some(siblings) = siblings(first) else {
            return;
        };
        for &cpu in allowed.iter().filter(|&&c| c != first).take(64) {
            let one_core = siblings.contains(&cpu);
            let (got, threads) = cores(&[first, cpu]);
            // A CPU quota of the control group may leave one thread.
            let expected = if one_core { 1 } else { threads.min(2) };
            assert_eq!(got, expected, "CPUs {first} and {cpu}");
        }
    })
    .join()
    .unwrap();
}

/// The CPUs that share a core with `cpu`, from `thread_siblings_list` (`0,16` or `0-1`);
/// `None` where the kernel does not say.
#[cfg(target_os = "linux")]
fn siblings(cpu: usize) -> Option<Vec<usize>> {
    let path = format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list");
    let list = std::fs::read_to_string(path).ok()?;
    list.trim()
        .split(',')
        .map(|part| {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            Some(from.parse::<usize>().ok()?..=to.parse::<usize>().ok()?)
        })
        .try_fold(Vec::new(), |mut all, range| {
            all.extend(range?);
            Some(all)
        })
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn the_storage_of_a_directory_says_whether_it_is_memory_and_its_free_bytes() {
    use everygraph_io::{memory_backed, storage};
    let dir = crate::scratch::scratch("storage");
    let s = storage(&dir).expect("statvfs of the scratch directory");
    // Memory-backed exactly when `memory_backed` says so, as the plan's scratch needs.
    assert_eq!(s.memory_backed, memory_backed(&dir), "{s:?}");
    assert!(s.free_bytes.is_none_or(|free| free > 0), "{s:?}");
    assert!(storage(std::path::Path::new("/no/such/directory")).is_none());
}
