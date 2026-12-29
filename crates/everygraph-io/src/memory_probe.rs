// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`SystemMemoryProbe`]: what the operating system states about the memory of the
//! machine and of the control group or job object the process runs in.

#[cfg(any(target_os = "linux", target_os = "android"))]
use std::fs;
use std::io;
use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "android"))]
use std::path::PathBuf;

use everygraph_core::{MemoryProbe, SystemMemory};
#[cfg(any(target_os = "linux", target_os = "android"))]
use everygraph_core::{PROCESS_RESERVE, widen};

/// Cgroup v1 reports "no limit" as a number near `i64::MAX` rounded to a page; any
/// value from here up means unlimited.
#[cfg(any(target_os = "linux", target_os = "android"))]
const V1_UNLIMITED: u64 = 1 << 62;

/// Asks the operating system for its memory figures (ADR 0031: a query of what the
/// system states, not a probe of the hardware). The default budget is a function of
/// them (`SystemMemory::default_budget`, `docs/ux-contract.md` P-11).
///
/// - **Linux:** `/proc/meminfo` (`MemTotal`, `MemAvailable`) and the memory limits of
///   the process's control group, below.
/// - **macOS:** the physical memory (`sysctl hw.memsize`) and, as what is available, the
///   free pages and the pages the system can drop at once: those of files and the
///   purgeable ones (the counters `vm.page_…` of `sysctl`). That is the installed memory
///   less what Activity Monitor shows as used. macOS sets no memory limit on a process.
/// - **Windows:** the physical memory in all and available, the commit charge the
///   system has left (`GlobalMemoryStatusEx`), and the memory limits of the process's
///   innermost job object: a limit on each process less what this process has
///   committed, a limit on the whole job less the most the job's processes have
///   committed at once. Windows commits memory when it is allocated, so an allocation
///   beyond the commit charge left fails at once. Only the innermost job is read (no
///   public call reads the job that holds it): a limit set only on an outer job, with an
///   inner job between it and the process, is not seen.
/// - **Elsewhere** (iOS too, whose limit of a process the probe does not read): no
///   figure; the probe is an error.
///
/// On Linux the limit is the tightest one on the way from the process's own group to
/// the root of the hierarchy: `systemd-run -p MemoryMax=…` sets it on the scope, a
/// container runtime or a parent slice may set it higher up, and a group whose own
/// `memory.max` is `max` is still bounded by its parents. Both cgroup v2 and the
/// memory controller of v1 are read. At each v2 level the limit is the tighter of
/// `memory.max` and `memory.high`: above `memory.high` the kernel throttles the group
/// and reclaims its memory hard. What is free under a limit is the limit minus the
/// group's usage, not counting the page cache on its file LRU lists (reclaimable, as
/// `MemAvailable` treats it on the machine; shmem and tmpfs are not), at the level that
/// leaves the least. A cgroup file that is missing, or that the process may not read (a
/// sandbox profile), is skipped: the figures are the tightest of those read. A value
/// that cannot be parsed is an error, never a guess. Two readings of what a limit leaves
/// differ, though the group holds no more: the figures have an estimate of by how much
/// (`SystemMemory::limit_apart`).
#[derive(Clone, Debug)]
pub struct SystemMemoryProbe {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    proc: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    cgroup: PathBuf,
    /// The processors that are online: `/sys/devices/system/cpu/online`.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    online: PathBuf,
}

impl SystemMemoryProbe {
    /// The probe of this machine.
    #[must_use]
    pub fn new() -> Self {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            Self::with_roots("/proc", "/sys/fs/cgroup")
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            Self {}
        }
    }

    /// A probe that reads `proc` instead of `/proc` and `cgroup` instead of
    /// `/sys/fs/cgroup` (for tests, and for a probe run on another root).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn with_roots(proc: impl Into<PathBuf>, cgroup: impl Into<PathBuf>) -> Self {
        Self {
            proc: proc.into(),
            cgroup: cgroup.into(),
            online: "/sys/devices/system/cpu/online".into(),
        }
    }
}

impl Default for SystemMemoryProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryProbe for SystemMemoryProbe {
    #[cfg(windows)]
    fn probe(&self) -> io::Result<SystemMemory> {
        crate::sys::windows_memory()
    }

    #[cfg(target_os = "macos")]
    fn probe(&self) -> io::Result<SystemMemory> {
        crate::sys::macos_memory()
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn probe(&self) -> io::Result<SystemMemory> {
        let meminfo = read(&self.proc.join("meminfo"))?;
        let total = meminfo_field(&meminfo, "MemTotal")?;
        let available = meminfo_field(&meminfo, "MemAvailable")?;
        let (limit, limit_available) = match read_optional(&self.proc.join("self/cgroup"))? {
            Some(membership) => self.limits(&membership)?,
            None => (None, None),
        };
        let memory = SystemMemory::new(total, available, limit, limit_available);
        let resident = read_optional(&self.proc.join("self/status"))?;
        let resident = resident.and_then(|status| anonymous(&status).ok());
        let memory = memory.with_resident(resident.unwrap_or(0));
        if limit.is_none() {
            return Ok(memory);
        }
        let online = read_optional(&self.online).ok().flatten();
        let online = online.and_then(|text| processors(&text));
        Ok(memory.with_limit_apart(limit_apart(online, widen(crate::pages::page_size()))))
    }

    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )))]
    fn probe(&self) -> io::Result<SystemMemory> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this platform reports no memory figure",
        ))
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
impl SystemMemoryProbe {
    /// The tightest limit and the least free memory under a limit, from the lines of
    /// `/proc/self/cgroup`.
    fn limits(&self, membership: &str) -> io::Result<(Option<u64>, Option<u64>)> {
        let mut limit: Option<u64> = None;
        let mut free: Option<u64> = None;
        for line in membership.lines() {
            let mut fields = line.splitn(3, ':');
            let (Some(_), Some(controllers), Some(path)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (root, files) = if controllers.is_empty() {
                (self.cgroup.clone(), &V2)
            } else if controllers.split(',').any(|c| c == "memory") {
                (self.cgroup.join("memory"), &V1)
            } else {
                continue;
            };
            let leaf = root.join(path.trim_start_matches('/'));
            for dir in leaf.ancestors().take_while(|dir| dir.starts_with(&root)) {
                let Some(max) = files.limit(dir)? else {
                    continue;
                };
                limit = Some(limit.map_or(max, |l| l.min(max)));
                let used = files.unreclaimable_usage(dir)?.unwrap_or(0);
                let left = max.saturating_sub(used);
                free = Some(free.map_or(left, |f| f.min(left)));
            }
        }
        Ok((limit, free))
    }
}

/// An estimate of how far apart two readings of what a control group's limit leaves are though
/// the group holds no more, on `online` processors with pages of `page` bytes. Linux keeps the
/// counts of both figures by processor, the usage and the file pages that are left out of it, so
/// each processor can hide this many pages:
///
/// - 64 in the usage, a batch that no page has taken yet (`MEMCG_CHARGE_BATCH`);
/// - 63 file pages whose count it has not told, and 64 told: a reader adds the counts only once
///   those told are more than a batch for each processor;
/// - 31 file pages that wait for their place on a list (`PAGEVEC_SIZE`).
///
/// All at once are far more than is seen: 0.5 MB on 4 processors, up to 2.8 MB on 32
/// (exploratory). So it is at most the reserve of a process, whatever the machine, and that
/// where the processors are not known. They are those of the machine: the kernel counts by them,
/// however few of them this process may use.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn limit_apart(online: Option<u64>, page: u64) -> u64 {
    const PAGES: u64 = 64 + 63 + 64 + 31;
    let hidden = online.map_or(u64::MAX, |online| {
        online.saturating_mul(PAGES).saturating_mul(page)
    });
    hidden.min(PROCESS_RESERVE)
}

/// The processors in a list of Linux: `0-3,6` are five.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn processors(list: &str) -> Option<u64> {
    let count = |range: &str| {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let (first, last) = (first.parse::<u64>().ok()?, last.parse::<u64>().ok()?);
        last.checked_sub(first)?.checked_add(1)
    };
    let counts = list.trim().split(',').map(count);
    counts.sum::<Option<u64>>()
}

/// The file names of one cgroup version.
#[cfg(any(target_os = "linux", target_os = "android"))]
struct Files {
    /// The limits of a level; the tightest set one binds.
    limits: &'static [&'static str],
    usage: &'static str,
    /// The `memory.stat` keys of the pages on the file LRU lists: the page cache that
    /// reclaim can drop. Not `file` (v2) or `total_cache` (v1): those include shmem
    /// (tmpfs, `/dev/shm`), which lives on the anonymous LRU lists and, without swap,
    /// cannot be reclaimed at all. The LRU keys also leave out unevictable (mlocked)
    /// file pages, which `file − shmem` would count as free.
    reclaimable: [&'static str; 2],
}

#[cfg(any(target_os = "linux", target_os = "android"))]
const V2: Files = Files {
    limits: &["memory.max", "memory.high"],
    usage: "memory.current",
    reclaimable: ["active_file", "inactive_file"],
};

#[cfg(any(target_os = "linux", target_os = "android"))]
const V1: Files = Files {
    limits: &["memory.limit_in_bytes"],
    usage: "memory.usage_in_bytes",
    reclaimable: ["total_active_file", "total_inactive_file"],
};

#[cfg(any(target_os = "linux", target_os = "android"))]
impl Files {
    /// The tightest limit set on `dir`, if any.
    fn limit(&self, dir: &Path) -> io::Result<Option<u64>> {
        let mut tightest: Option<u64> = None;
        for name in self.limits {
            let path = dir.join(name);
            let Some(text) = read_optional(&path)? else {
                continue;
            };
            let text = text.trim();
            if text == "max" {
                continue;
            }
            let bytes = parse(text, &path)?;
            if bytes < V1_UNLIMITED {
                tightest = Some(tightest.map_or(bytes, |t| t.min(bytes)));
            }
        }
        Ok(tightest)
    }

    /// What the group uses, minus the page cache reclaim can drop. A missing key counts
    /// as nothing reclaimable.
    fn unreclaimable_usage(&self, dir: &Path) -> io::Result<Option<u64>> {
        let Some(usage) = read_optional(&dir.join(self.usage))? else {
            return Ok(None);
        };
        let usage = parse(usage.trim(), &dir.join(self.usage))?;
        let mut reclaimable: u64 = 0;
        if let Some(stat) = read_optional(&dir.join("memory.stat"))? {
            for line in stat.lines() {
                let Some((key, value)) = line.split_once(' ') else {
                    continue;
                };
                if self.reclaimable.contains(&key) {
                    let bytes = parse(value.trim(), &dir.join("memory.stat"))?;
                    reclaimable = reclaimable.saturating_add(bytes);
                }
            }
        }
        Ok(Some(usage.saturating_sub(reclaimable)))
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn read(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

/// The file's text, or `None` if it does not exist (a controller that is not enabled,
/// a level without limits) or the process may not read it (a sandbox profile).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse(text: &str, path: &Path) -> io::Result<u64> {
    text.parse().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: not a number of bytes: {text:?}", path.display()),
        )
    })
}

/// A field of `/proc/meminfo`, in bytes (the file gives kB).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn meminfo_field(meminfo: &str, name: &str) -> io::Result<u64> {
    kib_field(meminfo, "/proc/meminfo", name)
}

/// A field `name: N kB` of `text`, the contents of the file `file` of `/proc`, in bytes.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn kib_field(text: &str, file: &str, name: &str) -> io::Result<u64> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{file}: no readable {name} line"),
        )
    };
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .ok_or_else(invalid)?;
    let kib: u64 = line
        .trim()
        .strip_suffix("kB")
        .ok_or_else(invalid)?
        .trim()
        .parse()
        .map_err(|_| invalid())?;
    kib.checked_mul(1024).ok_or_else(invalid)
}

/// The most memory the process has held, as its operating system counts it: what a
/// run writes in its record beside its ledger's peak (ADR 0030). It is not the same
/// figure on every system, so it comes with its [`PeakKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessPeak {
    /// What is counted.
    pub kind: PeakKind,
    /// The peak, in bytes.
    pub bytes: u64,
}

/// What a [`ProcessPeak`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeakKind {
    /// The resident pages, those of mapped files included: `VmHWM` of
    /// `/proc/self/status` on Linux, `resident_size_peak` of `task_info` on macOS.
    Resident,
    /// The commit charge, the private memory the system promised the process:
    /// `PeakPagefileUsage` of `GetProcessMemoryInfo` on Windows, which a job object's
    /// limit on each process bounds.
    Commit,
}

impl PeakKind {
    /// The name in a record: `peak resident` or `peak commit`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Resident => "peak resident",
            Self::Commit => "peak commit",
        }
    }
}

/// The process's own anonymous memory, from its `/proc/self/status`.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn anonymous(status: &str) -> io::Result<u64> {
    kib_field(status, "/proc/self/status", "RssAnon")
}

/// The process's peak so far ([`ProcessPeak`]); `None` where the system does not say or
/// the query fails.
#[must_use]
pub fn process_peak() -> Option<ProcessPeak> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let peak = read(Path::new("/proc/self/status"))
        .and_then(|status| kib_field(&status, "/proc/self/status", "VmHWM"))
        .map(|bytes| (PeakKind::Resident, bytes));
    #[cfg(target_os = "macos")]
    let peak = crate::sys::mach_peak_resident().map(|bytes| (PeakKind::Resident, bytes));
    #[cfg(windows)]
    let peak = crate::sys::windows_peak_commit().map(|bytes| (PeakKind::Commit, bytes));
    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )))]
    let peak: io::Result<(PeakKind, u64)> = Err(io::ErrorKind::Unsupported.into());
    peak.ok().map(|(kind, bytes)| ProcessPeak { kind, bytes })
}

/// The bytes that the process has read from the disk so far, those of the pages of a mapped
/// file included and those that the page cache served left out: `read_bytes` of
/// `/proc/self/io`. `None` where the system does not say.
#[must_use]
pub fn disk_read() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let read = fs::read_to_string("/proc/self/io").ok().and_then(|io| {
        let bytes = io.lines().find_map(|l| l.strip_prefix("read_bytes: "));
        bytes?.trim().parse().ok()
    });
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let read = None;
    read
}

/// `statfs` types of the file systems held in memory (Linux `magic.h`: tmpfs, ramfs).
#[cfg(target_os = "linux")]
pub(crate) const MEMORY_FILE_SYSTEMS: [u32; 2] = [0x0102_1994, 0x8584_58f6];

/// The `statfs` type of the file system that holds `dir`: a 32-bit magic number, which
/// i686 stores signed.
#[cfg(target_os = "linux")]
pub(crate) fn magic(dir: &Path) -> Option<u32> {
    // `allow`, not `expect`: the field is an `i64` on 64-bit targets and an `i32` on
    // i686, so which of the two lints fires depends on the target.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "statfs magic numbers are 32 bits"
    )]
    rustix::fs::statfs(dir).ok().map(|s| s.f_type as u32)
}

/// Whether the file system that holds `file` keeps its files in memory.
#[cfg(target_os = "linux")]
pub(crate) fn memory_backed_file(file: &std::fs::File) -> bool {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "statfs magic numbers are 32 bits"
    )]
    rustix::fs::fstatfs(file).is_ok_and(|s| MEMORY_FILE_SYSTEMS.contains(&(s.f_type as u32)))
}

/// Whether the file system that holds `dir` keeps its files in memory (tmpfs, ramfs):
/// scratch there is memory (`docs/ux-contract.md` P-18). `false` where this cannot be
/// told (other platforms, or a directory that cannot be queried).
#[must_use]
pub fn memory_backed(dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        magic(dir).is_some_and(|t| MEMORY_FILE_SYSTEMS.contains(&t))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::test_dir::TestDir;

    const GIB: u64 = 1 << 30;

    /// A fake `/proc` and `/sys/fs/cgroup` under a fresh directory.
    struct Root(TestDir);

    impl Root {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = Self(TestDir::new(&format!(
                "probe-{}",
                NEXT.fetch_add(1, Ordering::Relaxed)
            )));
            root.write(
                "proc/meminfo",
                "MemTotal:       65536000 kB\nMemFree:  1 kB\nMemAvailable:   40960000 kB\n",
            );
            root
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn probe(&self) -> io::Result<SystemMemory> {
            let probe = SystemMemoryProbe::with_roots(self.0.join("proc"), self.0.join("cgroup"));
            let online = self.0.join("online");
            SystemMemoryProbe { online, ..probe }.probe()
        }
    }

    /// Two readings of what a limit leaves are apart by the processors of the machine that are
    /// online, whatever this process may use: a list of 5 of them, and of 300, which this
    /// machine has not. The estimate holds what was measured, and all that the causes of
    /// the difference hide at once, up to a limit that does not grow with the processors, nor
    /// with the page. There is none where no limit is set.
    #[test]
    fn two_readings_of_what_a_limit_leaves_are_apart_by_the_processors_of_the_machine() {
        const KIB: u64 = 1 << 10;
        // What each of 4 processors hides: charged ahead, counted by itself, told and not read,
        // and waiting for a list.
        let hidden = [256, 252, 256, 124].map(|kib| 4 * kib * KIB);
        assert_eq!(limit_apart(Some(4), 4 * KIB), hidden.iter().sum());
        assert!(limit_apart(Some(4), 4 * KIB) >= 499_712);
        assert!(limit_apart(Some(32), 4 * KIB) >= 2_800_000);
        for (online, page) in [
            (Some(32), 4 * KIB),
            (Some(256), 4 * KIB),
            (Some(256), 64 * KIB),
            (Some(u64::MAX), 64 * KIB),
            (None, 4 * KIB),
        ] {
            assert_eq!(limit_apart(online, page), 16 << 20, "{online:?} {page}");
        }

        let root = Root::new();
        root.write("online", "0-3,8\n");
        assert_eq!(root.probe().unwrap().limit_apart, 0);
        root.write("proc/self/cgroup", "0::/a\n");
        root.write("cgroup/a/memory.max", &format!("{GIB}\n"));
        let page = widen(crate::pages::page_size());
        for (list, processors) in [("0-3,8\n", Some(5)), ("0-299\n", Some(300)), ("?", None)] {
            root.write("online", list);
            let apart = root.probe().unwrap().limit_apart;
            assert_eq!(apart, limit_apart(processors, page), "{list}");
        }
    }

    /// The limit and what it leaves, from fake `/proc` and cgroup trees: the tightest
    /// of `memory.max` and `memory.high` over every level of the process's group, less
    /// the usage that cannot be reclaimed (the file cache, but not shared memory); cgroup
    /// v1 too, without its "unlimited" value; none when no file says one.
    #[test]
    fn the_limit_is_the_tightest_level_less_what_cannot_be_reclaimed() {
        let g = |n: u64| format!("{}\n", n * GIB / 4);
        // A case: its name, its files, and the limit and what it leaves in quarters of
        // a GiB.
        type Case = (
            &'static str,
            Vec<(&'static str, String)>,
            Option<(u64, u64)>,
        );
        let cases: Vec<Case> = vec![
            ("no file", vec![], None),
            (
                "no group",
                vec![("proc/self/cgroup", "0::/nowhere\n".into())],
                None,
            ),
            (
                "max everywhere",
                vec![
                    ("proc/self/cgroup", "0::/user.slice/a.scope\n".into()),
                    ("cgroup/user.slice/a.scope/memory.max", "max\n".into()),
                    ("cgroup/user.slice/memory.max", "max\n".into()),
                ],
                None,
            ),
            // The leaf says `max` and the limit sits on its parent. 3 GiB used, 1 GiB of
            // it file cache.
            (
                "on a parent",
                vec![
                    ("proc/self/cgroup", "0::/slice/job.scope\n".into()),
                    ("cgroup/slice/job.scope/memory.max", "max\n".into()),
                    ("cgroup/slice/job.scope/memory.current", g(4)),
                    ("cgroup/slice/memory.max", g(32)),
                    ("cgroup/slice/memory.current", g(12)),
                    (
                        "cgroup/slice/memory.stat",
                        format!(
                            "anon {}\nfile {GIB}\nkernel 0\nshmem 0\nactive_file {}\ninactive_file {}\n",
                            2 * GIB,
                            GIB / 4,
                            3 * GIB / 4
                        ),
                    ),
                ],
                Some((32, 24)),
            ),
            // tmpfs and `/dev/shm` pages are counted as file cache but live on the
            // anonymous lists: without swap they free nothing.
            (
                "shared memory, v2",
                vec![
                    ("proc/self/cgroup", "0::/job\n".into()),
                    ("cgroup/job/memory.max", g(16)),
                    ("cgroup/job/memory.current", g(8)),
                    (
                        "cgroup/job/memory.stat",
                        format!(
                            "anon {GIB}\nfile {GIB}\nshmem {GIB}\nactive_file 0\ninactive_file 0\n"
                        ),
                    ),
                ],
                Some((16, 8)),
            ),
            (
                "shared memory, v1",
                vec![
                    ("proc/self/cgroup", "4:memory:/job\n".into()),
                    ("cgroup/memory/job/memory.limit_in_bytes", g(16)),
                    ("cgroup/memory/job/memory.usage_in_bytes", g(8)),
                    (
                        "cgroup/memory/job/memory.stat",
                        format!(
                            "total_cache {GIB}\ntotal_shmem {GIB}\ntotal_active_file 0\ntotal_inactive_file 0\n"
                        ),
                    ),
                ],
                Some((16, 8)),
            ),
            // The outer group has 1 GiB left of its looser limit.
            (
                "tightest level",
                vec![
                    ("proc/self/cgroup", "0::/outer/inner\n".into()),
                    ("cgroup/outer/inner/memory.max", g(16)),
                    ("cgroup/outer/inner/memory.current", g(4)),
                    ("cgroup/outer/memory.max", g(24)),
                    ("cgroup/outer/memory.current", g(20)),
                ],
                Some((16, 4)),
            ),
            // `systemd-run -p MemoryHigh=…` or the memory QoS of Kubernetes sets
            // `memory.high` alone.
            (
                "memory.high on the leaf",
                vec![
                    ("proc/self/cgroup", "0::/pod/app\n".into()),
                    ("cgroup/pod/app/memory.max", g(32)),
                    ("cgroup/pod/app/memory.high", g(24)),
                    ("cgroup/pod/app/memory.current", g(4)),
                    ("cgroup/pod/memory.max", "max\n".into()),
                    ("cgroup/pod/memory.high", "max\n".into()),
                ],
                Some((24, 20)),
            ),
            (
                "memory.high on a parent",
                vec![
                    ("proc/self/cgroup", "0::/pod/app\n".into()),
                    ("cgroup/pod/app/memory.max", g(32)),
                    ("cgroup/pod/app/memory.high", "max\n".into()),
                    ("cgroup/pod/app/memory.current", g(4)),
                    ("cgroup/pod/memory.high", g(16)),
                    ("cgroup/pod/memory.current", g(12)),
                ],
                Some((16, 4)),
            ),
            // A container with its own cgroup namespace: the group is `/`.
            (
                "private namespace",
                vec![
                    ("proc/self/cgroup", "0::/\n".into()),
                    ("cgroup/memory.max", g(8)),
                    ("cgroup/memory.current", g(2)),
                ],
                Some((8, 6)),
            ),
            (
                "cgroup v1",
                vec![
                    (
                        "proc/self/cgroup",
                        "12:cpu,cpuacct:/x\n7:memory:/docker/abc\n0::/\n".into(),
                    ),
                    ("cgroup/memory/docker/abc/memory.limit_in_bytes", g(8)),
                    ("cgroup/memory/docker/abc/memory.usage_in_bytes", g(4)),
                    (
                        "cgroup/memory/memory.limit_in_bytes",
                        "9223372036854771712\n".into(),
                    ),
                ],
                Some((8, 4)),
            ),
            // From 2^62 bytes on, a value is cgroup v1's "unlimited".
            (
                "cgroup v1, unlimited",
                vec![
                    ("proc/self/cgroup", "7:memory:/job\n".into()),
                    (
                        "cgroup/memory/job/memory.limit_in_bytes",
                        format!("{}\n", 1_u64 << 62),
                    ),
                ],
                None,
            ),
        ];
        for (name, files, expected) in cases {
            let root = Root::new();
            for (path, text) in &files {
                root.write(path, text);
            }
            let memory = root.probe().unwrap();
            assert_eq!(
                (memory.machine_total, memory.machine_available),
                (65_536_000 * 1024, 40_960_000 * 1024),
                "{name}"
            );
            let got = (memory.limit, memory.limit_available);
            let quarters = expected.map(|(l, a)| (l * GIB / 4, a * GIB / 4));
            assert_eq!(got, quarters.unzip(), "{name}");
            if let Some((limit, available)) = quarters {
                assert_eq!(
                    (memory.total(), memory.available()),
                    (limit, available),
                    "{name}"
                );
            }
        }
    }

    /// A cgroup file the process may not read (an `AppArmor` or sandbox profile) is
    /// skipped: the machine's figures and the limits that could be read are kept.
    #[test]
    fn a_cgroup_file_that_may_not_be_read_is_skipped() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let root = Root::new();
        root.write("proc/self/cgroup", "0::/outer/inner\n");
        root.write("cgroup/outer/inner/memory.max", &format!("{}\n", 2 * GIB));
        root.write("cgroup/outer/memory.max", &format!("{}\n", 4 * GIB));
        root.write("cgroup/outer/memory.current", &format!("{GIB}\n"));
        root.write("proc/self/status", "VmRSS: 900 kB\nRssAnon:\t     700 kB\n");
        let refused = root.0.join("cgroup/outer/inner/memory.max");
        fs::set_permissions(&refused, fs::Permissions::from_mode(0o000)).unwrap();
        let memory = root.probe().unwrap();
        assert_eq!(memory.machine_total, 65_536_000 * 1024);
        assert_eq!(memory.limit, Some(4 * GIB));
        assert_eq!(memory.limit_available, Some(3 * GIB));
        assert_eq!(memory.resident, 700 * 1024);
    }

    #[test]
    fn unreadable_values_are_errors_not_guesses() {
        let root = Root::new();
        root.write("proc/self/cgroup", "0::/a\n");
        root.write("cgroup/a/memory.max", "lots\n");
        let error = root.probe().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("memory.max"), "{error}");

        // A file that is not text is an error too, not a missing file.
        let root = Root::new();
        root.write("proc/self/cgroup", "0::/a\n");
        root.write("cgroup/a/memory.max", "");
        fs::write(root.0.join("cgroup/a/memory.max"), [0xff, b'\n']).unwrap();
        assert_eq!(root.probe().unwrap_err().kind(), io::ErrorKind::InvalidData);

        let root = Root::new();
        root.write("proc/meminfo", "MemTotal: 100 kB\n");
        let error = root.probe().unwrap_err();
        assert!(error.to_string().contains("MemAvailable"), "{error}");

        let root = Root::new();
        let _ = fs::remove_file(root.0.join("proc/meminfo"));
        assert_eq!(root.probe().unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
