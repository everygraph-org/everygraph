// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Monitor`]: what the kernel counts of the process while it runs, beside what its
//! ledger counts.
//!
//! The ledger counts the reservations; the kernel counts the pages. Between the two lie
//! what the allocator keeps after a free, thread stacks, and any buffer that nobody
//! reserved. The reserve covers that gap (`docs/ux-contract.md` P-21), and a run must not
//! pass it. `ClickHouse` resets its memory tracker to the control group's figure every
//! 50–100 ms, because a tracker that drifts makes every allocation fail
//! (`docs/research/sota-io-memory.md` § 4 C3). Here the ledger stays exact, and the
//! monitor acts on the process instead: every 100 ms it reads the process's
//! anonymous memory, and when that passes the root ledger's reservations, the blocks
//! [`PAGES`](crate::PAGES) keeps and the reserve, it has the kept blocks unmapped and, in
//! the command line, glibc's free heap memory given back too (`malloc_trim(0)`). It
//! never changes a result. The bytes written to files and not yet on the drive, which
//! `PAGES` counts beside its kept blocks for the root's limit, are left out: they are
//! page cache, not anonymous memory, and writing them back does not lower it.
//!
//! The figure it compares is the process's own anonymous memory (`RssAnon` of
//! `/proc/self/status`), not `anon` of its control group: a group may hold other
//! processes (the shell of a terminal, the other processes of a container), which the
//! process's ledger does not count. The group's figures ([`Reading`]) are read at each
//! step too, and kept for whoever needs the kernel's view of the run: the anonymous and
//! kernel memory, the refaults of file pages and the time spent waiting for memory.
//!
//! Linux only. Elsewhere [`Monitor::start`] starts nothing: macOS and Windows record
//! the process's peak at the end of a run instead ([`process_peak`](crate::process_peak)).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use everygraph_core::Budget;

/// What a control group (cgroup v2) states of its memory, in bytes, and of the work it
/// did to get memory, in events and microseconds. The counts run from the group's start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// `memory.current`: everything charged to the group, page cache included.
    pub current: u64,
    /// `anon` of `memory.stat`.
    pub anon: u64,
    /// `pagetables` of `memory.stat`.
    pub pagetables: u64,
    /// `kernel` of `memory.stat`.
    pub kernel: u64,
    /// `shmem` of `memory.stat`.
    pub shmem: u64,
    /// `workingset_refault_file` of `memory.stat`: file pages read again soon after
    /// reclaim dropped them, in pages.
    pub refaults: u64,
    /// `pgmajfault` of `memory.stat`: page faults that waited for the drive.
    pub major_faults: u64,
    /// `total` of the `some` line of `memory.pressure`: the microseconds during which at
    /// least one task of the group waited for memory. 0 where the kernel does not
    /// account pressure.
    pub some_us: u64,
    /// `total` of the `full` line: the microseconds during which all of them waited.
    pub full_us: u64,
}

impl Reading {
    /// The figures of the control group at `dir`.
    ///
    /// # Errors
    ///
    /// `memory.current` or `memory.stat` cannot be read, or a figure is not a number.
    pub fn of(dir: &Path) -> io::Result<Self> {
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", dir.join(name).display())))
        };
        let current = read("memory.current")?;
        let stat = read("memory.stat")?;
        let pressure = read("memory.pressure").unwrap_or_default();
        Self::parse(&current, &stat, &pressure).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: a memory figure is not a number", dir.display()),
            )
        })
    }

    fn parse(current: &str, stat: &str, pressure: &str) -> Option<Self> {
        let stat = |key: &str| -> Option<u64> {
            match stat
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
            {
                Some(value) => value.trim().parse().ok(),
                None => Some(0),
            }
        };
        let total = |line: &str| -> Option<u64> {
            match pressure.lines().find_map(|l| l.strip_prefix(line)) {
                Some(fields) => fields
                    .split_whitespace()
                    .find_map(|f| f.strip_prefix("total="))?
                    .parse()
                    .ok(),
                None => Some(0),
            }
        };
        Some(Self {
            current: current.trim().parse().ok()?,
            anon: stat("anon")?,
            pagetables: stat("pagetables")?,
            kernel: stat("kernel")?,
            shmem: stat("shmem")?,
            refaults: stat("workingset_refault_file")?,
            major_faults: stat("pgmajfault")?,
            some_us: total("some ")?,
            full_us: total("full ")?,
        })
    }
}

/// The control group of this process, from `/proc/self/cgroup`; `None` outside Linux
/// or outside cgroup v2.
#[must_use]
pub fn own_group() -> Option<PathBuf> {
    group_in(Path::new("/proc"), Path::new("/sys/fs/cgroup"))
}

/// [`own_group`] read from `proc` for `/proc` and `cgroup` for `/sys/fs/cgroup`.
pub(crate) fn group_in(proc: &Path, cgroup: &Path) -> Option<PathBuf> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    let membership = std::fs::read_to_string(proc.join("self/cgroup")).ok()?;
    let path = membership.lines().find_map(|l| l.strip_prefix("0::"))?;
    Some(cgroup.join(path.trim_start_matches('/')))
}

/// The process's own anonymous memory (`RssAnon` of `/proc/self/status`), in bytes;
/// `None` outside Linux.
#[must_use]
pub fn own_anon() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        crate::memory_probe::kib_field(&status, "/proc/self/status", "RssAnon").ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

/// Anonymous memory beyond what the ledger, the kept blocks and the reserve account for.
fn drift(anon: u64, used: u64, kept: u64, reserve: u64) -> u64 {
    anon.saturating_sub(used.saturating_add(kept).saturating_add(reserve))
}

/// What a [`Monitor`] saw so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Its steps: one every [`Monitor::INTERVAL`].
    pub steps: u64,
    /// The first step, counted from 1, at which the process's anonymous memory passed
    /// the ledger, the kept blocks and the reserve.
    pub first_drift: Option<u64>,
    /// The steps at which it did.
    pub drifts: u64,
    /// The most bytes by which it did.
    pub largest_drift: u64,
    /// What the kept blocks that it unmapped held, their page tables among it.
    pub given_back: u64,
    /// The last reading of the process's control group.
    pub last: Option<Reading>,
}

/// Watches the process beside its root ledger, on a thread of its own, until it is
/// dropped (module documentation).
#[derive(Debug)]
pub struct Monitor {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    seen: Arc<Mutex<Seen>>,
}

impl Monitor {
    /// How often the monitor reads.
    pub const INTERVAL: Duration = Duration::from_millis(100);

    /// Starts watching the process whose root ledger is `root`, beside which it holds
    /// `reserve` bytes the ledger does not count. With `trim`, a drift also has glibc
    /// give back its free heap memory: the command line's choice, since a library must
    /// not trim its host's heap. Outside Linux, or when no thread can start, it watches
    /// nothing.
    #[must_use]
    pub fn start(root: Arc<Budget>, reserve: u64, trim: bool) -> Self {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (stop, thread) = if cfg!(any(target_os = "linux", target_os = "android")) {
            let (stop, stopped) = mpsc::channel::<()>();
            let group = own_group();
            let shared = Arc::clone(&seen);
            let thread = std::thread::Builder::new()
                .name("everygraph-monitor".into())
                .spawn(move || {
                    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(Self::INTERVAL)
                    {
                        step(&root, reserve, trim, group.as_deref(), &shared);
                    }
                })
                .ok();
            (Some(stop), thread)
        } else {
            (None, None)
        };
        Self { stop, thread, seen }
    }

    /// What it saw so far.
    #[must_use]
    pub fn seen(&self) -> Seen {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One step of the monitor.
fn step(root: &Budget, reserve: u64, trim: bool, group: Option<&Path>, seen: &Mutex<Seen>) {
    let reading = group.and_then(|g| Reading::of(g).ok());
    let kept = crate::pages::kept_blocks();
    let over = own_anon().map_or(0, |anon| drift(anon, root.used(), kept, reserve));
    let given = if over > 0 {
        let given = crate::pages::give_back_blocks();
        if trim {
            crate::sys::trim_heap();
        }
        given
    } else {
        0
    };
    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    seen.steps += 1;
    seen.last = reading.or(seen.last);
    if over > 0 {
        seen.drifts += 1;
        seen.first_drift = seen.first_drift.or(Some(seen.steps));
        seen.largest_drift = seen.largest_drift.max(over);
        seen.given_back += given;
    }
}

#[cfg(test)]
mod tests {
    use super::{Reading, drift};

    #[test]
    fn a_reading_parses_the_files_of_a_control_group() {
        let stat = "anon 4096\nfile 8192\nkernel 300\nkernel_stack 7\npagetables 12\n\
                    shmem 5\nworkingset_refault_file 9\npgmajfault 3\n";
        let pressure = "some avg10=0.00 avg60=0.00 avg300=0.00 total=1234\n\
                        full avg10=0.00 avg60=0.00 avg300=0.00 total=56\n";
        let expected = Reading {
            current: 65536,
            anon: 4096,
            pagetables: 12,
            kernel: 300,
            shmem: 5,
            refaults: 9,
            major_faults: 3,
            some_us: 1234,
            full_us: 56,
        };
        assert_eq!(Reading::parse("65536\n", stat, pressure), Some(expected));
        // A kernel without pressure accounting, or without a key, counts nothing there.
        assert_eq!(
            Reading::parse("1", "anon 2\n", ""),
            Some(Reading {
                current: 1,
                anon: 2,
                ..Reading::default()
            })
        );
        assert_eq!(Reading::parse("max", stat, pressure), None);
        assert_eq!(Reading::parse("1", "anon x\n", ""), None);
        assert_eq!(Reading::parse("1", "", "some total=y\n"), None);
    }

    #[test]
    fn a_drift_is_what_passes_the_ledger_the_kept_blocks_and_the_reserve() {
        assert_eq!(drift(10, 4, 3, 3), 0);
        assert_eq!(drift(11, 4, 3, 3), 1);
        assert_eq!(drift(5, u64::MAX, 1, 1), 0);
    }
}
