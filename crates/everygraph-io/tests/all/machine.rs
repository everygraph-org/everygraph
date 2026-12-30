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

/// A directory and a file of it have the same storage. It fails when the system is asked about
/// directories alone, or when a path that is missing has a storage.
#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn the_storage_of_a_directory_says_whether_it_is_memory_and_its_free_bytes() {
    use everygraph_io::{memory_backed, same_disk, storage};
    let dir = crate::scratch::scratch("storage");
    let file = dir.join("file");
    std::fs::write(&file, "a b").unwrap();
    let missing = dir.join("missing");
    let s = storage(&dir).expect("the storage of the scratch directory");
    assert!(storage(&file).is_some());
    assert!(same_disk(&dir, &file) && !same_disk(&dir, &missing));
    // Memory-backed exactly when `memory_backed` says so, as the plan's scratch needs.
    assert_eq!(s.memory_backed, memory_backed(&dir), "{s:?}");
    assert!(s.free_bytes.is_none_or(|free| free > 0), "{s:?}");
    assert!(storage(&missing).is_none());
}

/// Linux: a directory is on a file system that compresses exactly when `stat` of GNU coreutils
/// names one that can: the project's disk, one held in memory, and one of the kernel. It fails when
/// the number of one of these four is that of another file system that is mounted here.
#[test]
#[cfg(target_os = "linux")]
fn a_file_system_that_compresses_is_one_that_stat_names() {
    let own = crate::scratch::scratch("compresses");
    for dir in [own.to_str().unwrap(), "/", "/dev/shm", "/proc"] {
        let asked = std::process::Command::new("stat")
            .args(["--file-system", "--format=%T"])
            .arg(dir)
            .output()
            .unwrap();
        let name = String::from_utf8_lossy(&asked.stdout);
        let can = ["btrfs", "zfs", "bcachefs", "f2fs"].contains(&name.trim());
        assert_eq!(
            everygraph_io::compresses(dir.as_ref()),
            can,
            "{dir}: {name}"
        );
    }
}

/// Windows: a directory whose new files `compact` has the system compress is one that compresses,
/// and another beside it is not. It fails when the attribute of the drive or of a file is read.
#[test]
#[cfg(windows)]
fn a_windows_directory_that_compresses_is_one_that_compact_sets() {
    let dir = crate::scratch::scratch("compresses");
    let [set, other] = ["set", "other"].map(|name| dir.join(name));
    for dir in [&set, &other] {
        std::fs::create_dir(dir).unwrap();
    }
    let compact = std::process::Command::new("compact")
        .arg("/C")
        .arg(&set)
        .output()
        .unwrap();
    assert!(compact.status.success(), "{compact:?}");
    assert!(everygraph_io::compresses(&set) && !everygraph_io::compresses(&other));
}

/// Windows: the free bytes are those that `DriveInfo` of .NET says of the drive, read a moment
/// apart: between the ones asked for before and after it, within 64 MiB for what other tests
/// write meanwhile, on one of ten readings. It fails when the bytes are those of the whole
/// volume, or of another drive.
#[test]
#[cfg(windows)]
fn the_free_bytes_of_a_windows_disk_are_those_that_the_system_shows() {
    let dir = crate::scratch::scratch("free");
    let drive = dir.to_str().unwrap().chars().next().unwrap();
    let free = || everygraph_io::storage(&dir).unwrap().free_bytes.unwrap();
    let mut readings = Vec::new();
    for _ in 0..10 {
        let before = free();
        let asked = format!("[IO.DriveInfo]::new('{drive}').AvailableFreeSpace");
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &asked])
            .output()
            .unwrap();
        let shown: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        let after = free();
        let (low, high) = (before.min(after), before.max(after));
        if low.saturating_sub(64 << 20) <= shown && shown <= high + (64 << 20) {
            return;
        }
        readings.push(format!("DriveInfo {shown}, asked for {low} to {high}"));
    }
    panic!("never within the readings:\n{}", readings.join("\n"));
}
