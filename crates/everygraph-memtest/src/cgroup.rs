// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One operation in a child process inside `systemd-run --user --scope -p
//! MemoryMax=… -p MemorySwapMax=0`, measured by the control group: what only the kernel
//! sees (what the allocator keeps after a free, thread stacks, page tables) and whether
//! the kernel killed it.
//!
//! A scope's control group goes away with its last process, so the child reads its own:
//! it samples its anonymous memory and the kernel's figures of `memory.stat` while the
//! operation runs (cgroup v2 keeps a peak of the total only, `memory.peak`, which counts
//! the mapped graph file too), then prints a [`Record`]. The parent ([`run`]) starts it
//! in a slice of its own, which outlives the scope, and reads the record. A child killed
//! before it prints one (by the kernel's OOM killer, in the scope or for the whole
//! machine, or by a signal) still gets a record: the parent writes it from the exit
//! status and `oom_kill` of the slice's `memory.events`.

use std::alloc::System;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use everygraph_core::{Budget, Claim, PROCESS_RESERVE, untracked, widen};

use crate::counting;
use crate::ledger::Ledger;
use crate::ops::{Failure, Input, Op};

/// The variables that make a test binary the child, and say what it runs.
const OP: &str = "EVERYGRAPH_MEMTEST_OP";
const INPUT: &str = "EVERYGRAPH_MEMTEST_INPUT";
const BUDGET: &str = "EVERYGRAPH_MEMTEST_BUDGET";
const SCRATCH: &str = "EVERYGRAPH_MEMTEST_SCRATCH";
const MEMORY_MAX: &str = "EVERYGRAPH_MEMTEST_MEMORY_MAX";
const HOLDER: &str = "EVERYGRAPH_MEMTEST_HOLDER";

/// Set to `1` to skip the control-group tests where `systemd-run --user` does not work.
/// CI never sets it: there, a scope that cannot be made is a failure.
pub const SKIP: &str = "EVERYGRAPH_MEMTEST_NO_CGROUP";

/// The line the child prints its record on.
const MARK: &str = "memtest-record";

/// What a child measured.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// `done`, `refused` or `failed`, as the child printed it; `killed` (ended by a
    /// signal) or `crashed` (ended without a record), as the parent wrote it.
    pub outcome: String,
    /// The ledger's anonymous peak.
    pub ledger_peak: u64,
    /// `anon` of the control group just before the operation.
    pub anon_before: u64,
    /// The largest `anon` sampled while it ran (every millisecond).
    pub anon_peak: u64,
    /// The most, sampled at the same moments, of the anonymous memory above
    /// [`anon_before`](Self::anon_before) beyond what the ledger held and the freed
    /// blocks that the page backend kept. A root ledger counts those blocks as held and
    /// has them given back before a reservation passes its limit, so they are inside the
    /// budget (ADR 0035, decision 5); what is left is held outside every count, less what
    /// is reserved or kept and not resident. Each count is read on both sides of the
    /// memory and the larger taken: a buffer is reserved before it is mapped, and
    /// unmapped or kept before it is released.
    pub gap: i64,
    /// The most bytes of freed blocks that the page backend kept, sampled at the same
    /// moments.
    pub kept_peak: u64,
    /// `memory.peak`: the largest total since the scope began, page cache included.
    pub memory_peak: u64,
    /// `pagetables` of `memory.stat` just before the operation.
    pub pagetables_before: u64,
    /// The largest `pagetables` sampled while it ran (every millisecond).
    pub pagetables_peak: u64,
    /// `slab_reclaimable` of `memory.stat` just before the operation: among it, the page
    /// cache's index of the files that the group read first.
    pub slab_reclaimable_before: u64,
    /// The largest `slab_reclaimable` sampled while it ran.
    pub slab_reclaimable_peak: u64,
    /// The largest `kernel` sampled while it ran: the kernel's memory charged to the
    /// group, page tables and slab among it.
    pub kernel_peak: u64,
    /// `shmem` of `memory.stat` at the end.
    pub shmem: u64,
    /// `oom_kill` of `memory.events`.
    pub oom_kill: u64,
    /// The most bytes the process's allocator held beyond the process's ledger
    /// (`everygraph_core::untracked`), as the allocator of the test binary counted them.
    pub untracked: u64,
    /// The largest `file_dirty` + `file_writeback` of `memory.stat` sampled while it ran:
    /// the bytes written and not yet on the drive, which the kernel cannot drop.
    pub unsynced_peak: u64,
    /// The most, sampled at the same moments, by which those bytes passed the process's
    /// own count of them (`everygraph_io::unsynced`), which the root budget holds within
    /// the room beside its ledger. The count is read on both sides of `memory.stat` and
    /// the larger taken: it grows just after a write and falls just after a writeback, so
    /// a write that ends during the read is in the second and a writeback in the first.
    pub uncounted_peak: u64,
}

impl Record {
    /// Whether the run's memory was seen: a run that reserved something grew its
    /// anonymous memory. One that did not was not measured, and its gap says nothing.
    #[must_use]
    pub fn measured(&self) -> bool {
        self.ledger_peak == 0 || self.anon_peak > self.anon_before
    }

    fn line(&self) -> String {
        format!(
            "{MARK} outcome={} ledger_peak={} anon_before={} anon_peak={} gap={} \
             kept_peak={} memory_peak={} \
             pagetables_before={} pagetables_peak={} slab_reclaimable_before={} \
             slab_reclaimable_peak={} kernel_peak={} shmem={} oom_kill={} untracked={} \
             unsynced_peak={} uncounted_peak={}",
            self.outcome,
            self.ledger_peak,
            self.anon_before,
            self.anon_peak,
            self.gap,
            self.kept_peak,
            self.memory_peak,
            self.pagetables_before,
            self.pagetables_peak,
            self.slab_reclaimable_before,
            self.slab_reclaimable_peak,
            self.kernel_peak,
            self.shmem,
            self.oom_kill,
            self.untracked,
            self.unsynced_peak,
            self.uncounted_peak
        )
    }

    fn parse(line: &str) -> Option<Self> {
        // The test harness may print the test's name first, on the same line.
        let fields: BTreeMap<&str, &str> = line[line.find(MARK)? + MARK.len()..]
            .split_whitespace()
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let n = |k: &str| fields.get(k)?.parse().ok();
        Some(Self {
            outcome: (*fields.get("outcome")?).to_owned(),
            ledger_peak: n("ledger_peak")?,
            anon_before: n("anon_before")?,
            anon_peak: n("anon_peak")?,
            gap: fields.get("gap")?.parse().ok()?,
            kept_peak: n("kept_peak")?,
            memory_peak: n("memory_peak")?,
            pagetables_before: n("pagetables_before")?,
            pagetables_peak: n("pagetables_peak")?,
            slab_reclaimable_before: n("slab_reclaimable_before")?,
            slab_reclaimable_peak: n("slab_reclaimable_peak")?,
            kernel_peak: n("kernel_peak")?,
            shmem: n("shmem")?,
            oom_kill: n("oom_kill")?,
            untracked: n("untracked")?,
            unsynced_peak: n("unsynced_peak")?,
            uncounted_peak: n("uncounted_peak")?,
        })
    }
}

/// Whether the control-group tests run here: `systemd-run --user --scope` works (a
/// systemd user session), or [`SKIP`] is set and they are skipped.
///
/// # Panics
///
/// If the scope cannot be made and [`SKIP`] is not set: a test that cannot measure
/// does not pass.
#[must_use]
pub fn required() -> bool {
    if available() {
        return true;
    }
    assert!(
        std::env::var_os(SKIP).is_some_and(|v| v == "1"),
        "systemd-run --user --scope does not work here; set {SKIP}=1 to skip"
    );
    false
}

/// Whether `systemd-run --user --scope` works here (a systemd user session).
#[must_use]
pub fn available() -> bool {
    Command::new("systemd-run")
        .args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "MemoryMax=64M",
            "--",
            "true",
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs `op` on the input in `input` (written by [`Input::prepare`]) with a budget of
/// `budget` bytes (`None`: unlimited), in this test binary started again as test `test`
/// inside a scope of `memory_max` bytes. Once the page backend keeps `holder` bytes of
/// freed blocks, the child holds as many, to the operation's end, that nothing counts:
/// neither its ledger nor its allocator.
///
/// Returns the child's record and, when it printed none, its exit status and output
/// beside the record the parent wrote for it.
///
/// # Panics
///
/// If `systemd-run` cannot be started: [`required`] checks that it works.
pub fn run(
    test: &str,
    op: Op,
    input: &Path,
    budget: Option<u64>,
    memory_max: u64,
    holder: usize,
) -> (Record, Option<String>) {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let exe = std::env::current_exe().expect("the test binary");
    let scratch = input.join("child-scratch");
    // No `-` in the name: systemd makes a parent slice for each part before one.
    let slice = format!(
        "everygraph_memtest_{}_{}.slice",
        std::process::id(),
        RUNS.fetch_add(1, Relaxed)
    );
    let out = scope(memory_max)
        .arg(format!("--slice={slice}"))
        .args(command(&exe, test))
        .env(OP, op.name())
        .env(INPUT, input)
        .env(SCRATCH, &scratch)
        .env(MEMORY_MAX, memory_max.to_string())
        .env(HOLDER, holder.to_string())
        .env(
            BUDGET,
            budget.map_or_else(|| "none".into(), |b| b.to_string()),
        )
        .output()
        .expect("systemd-run started");
    let oom_kill = slice_oom_kills(&slice);
    let _ = std::fs::remove_dir_all(&scratch);
    let stdout = String::from_utf8_lossy(&out.stdout);
    match stdout
        .lines()
        .find_map(Record::parse)
        .filter(|_| out.status.success())
    {
        Some(record) => (record, None),
        None => {
            // `code` is `None` exactly when a signal ended the child.
            let outcome = if out.status.code().is_none() {
                "killed"
            } else {
                "crashed"
            };
            let record = Record {
                outcome: outcome.into(),
                oom_kill,
                ..Record::default()
            };
            let output = format!(
                "{} with budget {budget:?} under MemoryMax={memory_max}: {}; {stdout}{}",
                op.name(),
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            (record, Some(output))
        }
    }
}

/// `systemd-run`, ready to start a scope of `memory_max` bytes with no swap; the
/// command to run in it comes after the options the caller adds ([`command`]).
fn scope(memory_max: u64) -> Command {
    let mut scope = Command::new("systemd-run");
    scope
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg("-p")
        .arg(format!("MemoryMax={memory_max}"))
        .args(["-p", "MemorySwapMax=0"]);
    scope
}

/// The end of a `systemd-run` command line: test `test` of the test binary `exe`, alone.
fn command(exe: &Path, test: &str) -> Vec<std::ffi::OsString> {
    let mut args = vec!["--".into(), exe.into()];
    args.extend(["--exact", test, "--nocapture", "--test-threads", "1"].map(Into::into));
    args
}

/// This test binary started again as test `test`, alone, inside a scope of `memory_max`
/// bytes with no swap, with the variables `env`: a test that measures itself in a
/// control group of its own. Returns the child's output.
///
/// # Panics
///
/// If `systemd-run` cannot be started: [`required`] checks that it works.
pub fn scoped(test: &str, memory_max: u64, env: &[(&str, &str)]) -> std::process::Output {
    let exe = std::env::current_exe().expect("the test binary");
    scope(memory_max)
        .args(command(&exe, test))
        .envs(env.iter().copied())
        .output()
        .expect("systemd-run started")
}

/// `oom_kill` of the slice's `memory.events`, which counts the kills in the scope below
/// it, for the scope's limit or for the whole machine; then the slice is stopped.
fn slice_oom_kills(slice: &str) -> u64 {
    let systemctl = |args: &[&str]| {
        Command::new("systemctl")
            .args(["--user"])
            .args(args)
            .arg(slice)
            .output()
    };
    let group = systemctl(&["show", "--property=ControlGroup", "--value"])
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let kills = flat(
        &Path::new("/sys/fs/cgroup")
            .join(group.trim_start_matches('/'))
            .join("memory.events"),
    )
    .get("oom_kill")
    .copied()
    .unwrap_or(0);
    let _ = systemctl(&["stop"]);
    kills
}

/// In the child, runs what the parent asked for and prints its [`Record`]; elsewhere
/// does nothing and returns false.
///
/// # Panics
///
/// If the control group cannot be read: the child is only started inside a scope.
pub fn child() -> bool {
    let (Ok(op), Ok(input), Ok(budget), Ok(scratch)) = (
        std::env::var(OP),
        std::env::var(INPUT),
        std::env::var(BUDGET),
        std::env::var(SCRATCH),
    ) else {
        return false;
    };
    let op = Op::named(&op).expect("a known operation");
    let limit = budget.parse().ok();
    let scratch = PathBuf::from(scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("the scratch directory");
    let input = Input::reopen(Path::new(&input));
    let group = everygraph_io::own_group().expect("a cgroup v2 membership");
    // The scope is the child's own group, with the limit asked for (rounded down to a
    // whole page by the kernel), and its accounting.
    let asked: u64 = std::env::var(MEMORY_MAX)
        .ok()
        .and_then(|m| m.parse().ok())
        .expect("the scope's limit");
    let holder: usize = std::env::var(HOLDER)
        .ok()
        .and_then(|h| h.parse().ok())
        .expect("the holder's bytes");
    let applied: u64 = read(&group.join("memory.max"))
        .trim()
        .parse()
        .unwrap_or(u64::MAX);
    assert!(
        applied <= asked && asked - applied < 64 << 10,
        "memory.max of {} is {applied}, not {asked}",
        group.display()
    );
    assert!(
        stat(&group).contains_key("anon"),
        "no memory.stat in {}",
        group.display()
    );
    // The budget is the scope's: the ledger gets it less the reserve. The operation runs
    // as every call does, inside the process's root, on a claim of its whole ledger and of
    // its part of the reserve, so that its reservations take the claim's path
    // (`Budget::within`).
    let ledger_limit = limit.map_or(u64::MAX, |b: u64| input.ledger_within(b, op));
    let claim = limit.map_or(Claim::from(0), |b| Claim {
        ledger: ledger_limit,
        reserve: b.saturating_sub(PROCESS_RESERVE + ledger_limit),
    });
    let room = limit.map_or(u64::MAX, |_| claim.ledger + claim.reserve);
    let root = Arc::new(Budget::new(room).with_pages(everygraph_io::PAGES));
    let call = Budget::within(&root, ledger_limit, claim).expect("the root holds the claim");
    let ledger = Arc::new(Ledger::over(call));
    // The process's own anonymous memory (`RssAnon`), not the group's `memory.stat`:
    // the kernel flushes the group's counters lazily, so they lag by up to a few MiB and
    // read an allocation of 2 MiB as no growth for up to 2 s. The
    // child is alone in its scope.
    let anon_before = rss_anon();
    let peak = AtomicU64::new(anon_before);
    let (gap, kept_peak) = (AtomicI64::new(i64::MIN), AtomicU64::new(0));
    let sample_anon = || {
        let held = || (ledger.budget().used(), everygraph_io::kept_blocks());
        let (used_first, kept_first) = held();
        let anon = rss_anon();
        let (used, kept) = held();
        let (used, kept) = (used.max(used_first), kept.max(kept_first));
        peak.fetch_max(anon, Relaxed);
        kept_peak.fetch_max(kept, Relaxed);
        gap.fetch_max(signed(anon) - signed(anon_before + used + kept), Relaxed);
    };
    let before = stat(&group);
    let (unsynced_peak, uncounted_peak) = (AtomicU64::new(0), AtomicU64::new(0));
    let kernel_peaks = KERNEL_FIGURES.map(|k| AtomicU64::new(figure(&before, k)));
    let sample = || {
        let counted_before = everygraph_io::unsynced();
        let now = stat(&group);
        let counted = counted_before.max(everygraph_io::unsynced());
        let unsynced = figure(&now, "file_dirty") + figure(&now, "file_writeback");
        unsynced_peak.fetch_max(unsynced, Relaxed);
        uncounted_peak.fetch_max(unsynced.saturating_sub(counted), Relaxed);
        for (peak, key) in kernel_peaks.iter().zip(KERNEL_FIGURES) {
            peak.fetch_max(figure(&now, key), Relaxed);
        }
    };
    let done = AtomicBool::new(false);
    let untracked = untracked::Measure::start();
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            // From the system allocator itself: the test binary's own would count it.
            let mut outside: Vec<u8, _> = Vec::new_in(System);
            while !done.load(Relaxed) {
                if outside.is_empty() && everygraph_io::kept_blocks() >= widen(holder) {
                    outside.resize(holder, 1);
                }
                sample_anon();
                sample();
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(std::hint::black_box(outside));
        });
        let result = counting::scope(op.threads(), || op.run(&input, &ledger, &scratch));
        done.store(true, Relaxed);
        result
    });
    let outcome = match &result {
        Ok(()) => "done",
        Err(Failure::Budget(_)) => "refused",
        Err(Failure::Other(_)) => "failed",
    };
    sample_anon();
    sample();
    let end = stat(&group);
    let [pagetables_peak, slab_reclaimable_peak, kernel_peak] =
        kernel_peaks.each_ref().map(|p| p.load(Relaxed));
    let events = flat(&group.join("memory.events"));
    let record = Record {
        outcome: outcome.into(),
        ledger_peak: ledger.budget().peak(),
        anon_before,
        anon_peak: peak.into_inner(),
        gap: gap.into_inner(),
        kept_peak: kept_peak.into_inner(),
        memory_peak: read(&group.join("memory.peak")).trim().parse().unwrap_or(0),
        pagetables_before: figure(&before, "pagetables"),
        pagetables_peak,
        slab_reclaimable_before: figure(&before, "slab_reclaimable"),
        slab_reclaimable_peak,
        kernel_peak,
        shmem: figure(&end, "shmem"),
        oom_kill: events.get("oom_kill").copied().unwrap_or(0),
        untracked: untracked
            .peak()
            .expect("the test binary's allocator is `everygraph_io::Heap`"),
        unsynced_peak: unsynced_peak.into_inner(),
        uncounted_peak: uncounted_peak.into_inner(),
    };
    #[expect(clippy::print_stdout, reason = "the parent reads the record here")]
    {
        println!("{}", record.line());
        if let Err(e) = result {
            println!("error: {e:?}");
        }
    }
    true
}

/// The kernel's figures of `memory.stat` whose peaks a record holds, in its order.
const KERNEL_FIGURES: [&str; 3] = ["pagetables", "slab_reclaimable", "kernel"];

fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// The figure `key` of a `memory.stat`, 0 where it is absent.
fn figure(stat: &BTreeMap<String, u64>, key: &str) -> u64 {
    stat.get(key).copied().unwrap_or(0)
}

/// `RssAnon` of the process, in bytes.
///
/// # Panics
///
/// If it cannot be read: a run whose memory is not measured fails.
fn rss_anon() -> u64 {
    everygraph_io::own_anon().expect("RssAnon in /proc/self/status")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn flat(path: &Path) -> BTreeMap<String, u64> {
    read(path)
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(' ')?;
            Some((k.to_owned(), v.trim().parse().ok()?))
        })
        .collect()
}

/// The figures of `memory.stat` of the control group at `group`, the counts the kernel
/// keeps per processor added; none when it cannot be read.
fn stat(group: &Path) -> BTreeMap<String, u64> {
    // A read of `cpu.stat` makes the kernel add them: else `memory.stat` lags by up to 64
    // pages a processor (`memcg_vmstats_needs_flush` in `mm/memcontrol.c`).
    let _ = read(&group.join("cpu.stat"));
    flat(&group.join("memory.stat"))
}

#[cfg(test)]
mod tests {
    use super::Record;

    #[test]
    fn a_record_reads_back() {
        let r = Record {
            outcome: "refused".into(),
            ledger_peak: 1,
            anon_before: 2,
            anon_peak: 30,
            gap: -27,
            kept_peak: 11,
            memory_peak: 4,
            pagetables_before: 5,
            pagetables_peak: 50,
            slab_reclaimable_before: 6,
            slab_reclaimable_peak: 60,
            kernel_peak: 600,
            shmem: 7,
            oom_kill: 0,
            untracked: 8,
            unsynced_peak: 9,
            uncounted_peak: 10,
        };
        assert_eq!(Record::parse(&r.line()), Some(r));
        assert_eq!(Record::parse("other"), None);
    }
}
