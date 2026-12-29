// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The memory query on the machine the test runs on, and the default budget from it
//! (`docs/ux-contract.md` P-11), and the process's peak. CI runs it on Linux, macOS and
//! Windows runners; the Windows job objects with a memory limit are in
//! `tests/commit_limit.rs` and `tests/job_memory_limit.rs`. On Windows the test reads
//! the system's own figures with `unsafe` calls.
//!
//! Why safe code is not enough: the oracle of the probe's Windows figures is
//! `GlobalMemoryStatusEx` itself, a foreign call; the function `status` reads it into a
//! local structure of the size it states.
//!
//! Miri test: none possible. Miri cannot run foreign calls; the Windows runner of
//! `ci.yml`'s platforms job runs the test.

use everygraph_core::{FileBytes, MemoryProbe};
use everygraph_io::SystemMemoryProbe;

/// Linux, macOS and Windows state their memory, the default budget follows P-11's rule
/// on those figures, and the system gives a process what that budget allows.
#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn the_system_states_its_memory_and_the_default_budget_follows_the_rule() {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory, NodeArray, ledger_within, reserve};
    use everygraph_io::{PAGES, physical_cores};

    let memory = SystemMemoryProbe::new()
        .probe()
        .expect("this platform reports its memory");
    // No 0.1 platform runs on less than 64 MiB, and free memory is never all of it.
    assert!(memory.machine_total >= 64 << 20, "{memory:?}");
    assert!(
        memory.machine_available > 0 && memory.machine_available < memory.machine_total,
        "{memory:?}"
    );
    assert_eq!(
        memory.commit_available.is_some(),
        cfg!(windows),
        "{memory:?}"
    );
    if let Some(limit) = memory.limit {
        assert!(memory.limit_available.is_some_and(|left| left <= limit));
    }
    assert!(memory.available() <= memory.total(), "{memory:?}");

    // The rule, written here a second time on the figures read.
    let threads = physical_cores().get();
    let may_use = memory
        .limit
        .map_or(memory.machine_total, |l| l.min(memory.machine_total));
    let machine = memory
        .commit_available
        .map_or(memory.machine_available, |c| {
            c.min(memory.machine_available)
        });
    let room = (1 << 30).min(machine / 2);
    let limited = memory.limit_available.or(memory.limit).unwrap_or(u64::MAX);
    let free = machine.min(limited);
    assert!(
        free >= reserve(threads, FileBytes::NONE, 0),
        "too little is free here for the test: {memory:?}"
    );
    let share = may_use / 5 * 4 + may_use % 5 * 4 / 5;
    let budget = memory.default_budget(threads);
    assert_eq!(budget, share.min(machine - room).min(limited), "{memory:?}");
    assert!(budget > 0 && budget <= free, "{memory:?}");

    // The budget is real: the system gives an array inside its ledger, here a sixteenth
    // of it and at most 256 MiB, and every byte of it can be written.
    let budget = Arc::new(Budget::new(ledger_within(budget, 1, FileBytes::NONE)).with_pages(PAGES));
    let ledger = Memory::from(Arc::clone(&budget));
    let len = usize::try_from((budget.limit() / 16).min(256 << 20) / 8).unwrap();
    let ranks = NodeArray::try_from_fn(&ledger, "ranks", len, |i| i as u64).unwrap();
    assert_eq!(
        ranks.iter().copied().max(),
        len.checked_sub(1).map(|i| i as u64)
    );

    // The process's peak, as the system counts it, holds the array it wrote: resident
    // pages on Linux and macOS, commit charge on Windows. Once the array is freed and
    // its block unmapped, the peak still holds it, and on Linux the process's anonymous
    // memory no longer does: a current figure read as the peak would fail here.
    let peak = everygraph_io::process_peak().expect("this platform reports its peak");
    let (kind, name) = if cfg!(windows) {
        (everygraph_io::PeakKind::Commit, "peak commit")
    } else {
        (everygraph_io::PeakKind::Resident, "peak resident")
    };
    assert_eq!((peak.kind, peak.kind.name()), (kind, name));
    let bytes = (len * 8) as u64;
    assert!(peak.bytes >= bytes, "{peak:?}, {len} words");
    drop(ranks);
    PAGES.give_back(u64::MAX);
    // Linux reads its peak from counters that may lag by a batch per processor, so the
    // peak is compared with the array, not with the peak read before.
    let after = everygraph_io::process_peak().unwrap();
    assert!(
        after.bytes >= bytes,
        "{after:?} after {peak:?}, {bytes} freed"
    );
    if let Some(anon) = everygraph_io::own_anon() {
        assert!(anon < bytes, "{anon} anonymous bytes, {bytes} freed");
    }
}

/// A platform with no memory query reports no figure, never a guess.
#[test]
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
fn a_platform_without_a_memory_query_reports_no_figure() {
    let none = SystemMemoryProbe::new().probe().unwrap_err();
    assert_eq!(none.kind(), std::io::ErrorKind::Unsupported);
}

/// macOS: the figures are those the system's own tools print. `sysctl` gives the same
/// physical memory. `vm_stat` prints the same sum of pages (free without the
/// speculative ones, of files, purgeable), read a moment apart: so it lies between the
/// probes taken before and after it, within 32 MiB for what `vm_stat` itself moves. A
/// busy runner can move more than that meanwhile, so the test reads up to 10 times and
/// needs one quiet reading. A probe that kept the speculative pages, added the inactive
/// ones or left out those of files is off by more on every reading.
#[test]
#[cfg(target_os = "macos")]
fn the_macos_figures_are_those_of_sysctl_and_vm_stat() {
    let run = |program: &str, args: &[&str]| {
        let out = std::process::Command::new(program)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{program}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let probe = || SystemMemoryProbe::new().probe().unwrap();
    let memory = probe();
    let total: u64 = run("sysctl", &["-n", "hw.memsize"]).trim().parse().unwrap();
    assert_eq!(memory.machine_total, total);
    assert_eq!((memory.limit, memory.limit_available), (None, None));

    let number = |line: &str| -> u64 {
        let digits: String = line.chars().filter(char::is_ascii_digit).collect();
        digits.parse().unwrap()
    };
    let slack = 32 << 20;
    let mut readings = Vec::new();
    for _ in 0..10 {
        let before = probe().machine_available;
        let text = run("vm_stat", &[]);
        let after = probe().machine_available;
        let page = number(text.lines().next().unwrap());
        let pages = |name: &str| {
            let line = text.lines().find(|l| l.starts_with(name));
            number(line.unwrap_or_else(|| panic!("no {name:?} line in {text}")))
        };
        // `vm_stat` prints the free pages without the speculative ones.
        let shown =
            (pages("Pages free:") + pages("File-backed pages:") + pages("Pages purgeable:")) * page;
        let (low, high) = (before.min(after), before.max(after));
        if low.saturating_sub(slack) <= shown && shown <= high + slack {
            return;
        }
        readings.push(format!("vm_stat {shown}, probe {low} to {high}"));
    }
    panic!("vm_stat never within the probes:\n{}", readings.join("\n"));
}

/// Windows: the figures are those of `GlobalMemoryStatusEx`, field by field (the
/// physical memory available, not the commit charge left, is what the machine has
/// available), read a moment apart: so each lies between the system's figures read
/// before and after the probe, within 32 MiB for what moves meanwhile.
#[test]
#[cfg(windows)]
fn the_windows_figures_are_those_of_global_memory_status() {
    #[allow(unsafe_code)]
    fn status() -> windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).unwrap(),
            ..MEMORYSTATUSEX::default()
        };
        // SAFETY: `status` is a live MEMORYSTATUSEX whose `dwLength` is its size.
        let read = unsafe { GlobalMemoryStatusEx(&raw mut status) };
        assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
        status
    }
    let before = status();
    let memory = SystemMemoryProbe::new().probe().unwrap();
    let after = status();
    assert_eq!(memory.machine_total, before.ullTotalPhys);
    let slack = 32 << 20;
    let within =
        |got: u64, a: u64, b: u64| a.min(b).saturating_sub(slack) <= got && got <= a.max(b) + slack;
    assert!(
        within(
            memory.machine_available,
            before.ullAvailPhys,
            after.ullAvailPhys
        ),
        "{memory:?}, available physical memory {} to {}",
        before.ullAvailPhys,
        after.ullAvailPhys
    );
    let commit = memory.commit_available.unwrap();
    assert!(
        within(commit, before.ullAvailPageFile, after.ullAvailPageFile),
        "{memory:?}, commit charge left {} to {}",
        before.ullAvailPageFile,
        after.ullAvailPageFile
    );
}
