// SPDX-License-Identifier: Apache-2.0 OR MIT

#[cfg(target_os = "linux")]
use std::fs::File;
use std::io;

#[cfg(target_os = "linux")]
use super::cache::{SYS_CACHESTAT, cached_bytes, cachestat, may_see_cache, mincore};
use super::file::read_up_to_with;
use super::identity::{Identity, one_file};
use super::process::job_limit;

/// After a buffered read of a file, both queries count all of it, and fewer bytes
/// after `POSIX_FADV_DONTNEED`. The file is beside the test binary, on a disk: a
/// file system held in memory keeps every page. `cachestat` is checked where the
/// kernel has it (Linux 6.5). The file is longer than one 16 MiB piece of `mincore`,
/// and ranges start or end past it. The process owns the file, so it sees its cache, also once
/// the file is read-only.
#[cfg(target_os = "linux")]
#[test]
fn cached_bytes_follow_the_page_cache() {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::test_dir::TestDir::new("cached-bytes");
    let path = dir.join("file");
    let len: u64 = (19 << 20) + 4095;
    let bytes: Vec<u8> = (0..len).map(|i| (i % 251).to_le_bytes()[0]).collect();
    File::create(&path).unwrap().write_all(&bytes).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    let file = File::open(&path).unwrap();
    file.sync_all().unwrap();
    assert!(may_see_cache(&file));
    let in_memory = crate::memory_probe::memory_backed_file(&file);
    let have_cachestat = cachestat(&file, 0..1).is_ok();
    let ranges = [
        0..len,
        4096..len,
        100..(2 << 20) + 7,
        9..9,
        (16 << 20) + 5..len,
        4096..(18 << 20) + 3,
    ];
    for range in ranges.clone() {
        let mut whole = Vec::new();
        File::open(&path).unwrap().read_to_end(&mut whole).unwrap();
        let all = range.end - range.start;
        assert_eq!(
            mincore(&file, range.clone()).unwrap(),
            all,
            "mincore {range:?}"
        );
        if have_cachestat {
            assert_eq!(
                cachestat(&file, range.clone()).unwrap(),
                all,
                "cachestat {range:?}"
            );
        }
        assert_eq!(cached_bytes(&file, range.clone()), Some(all));
    }
    if !in_memory {
        fadvise_dontneed(&file);
        for range in ranges.into_iter().filter(|r| !r.is_empty()) {
            let all = range.end - range.start;
            assert!(
                mincore(&file, range.clone()).unwrap() < all,
                "mincore {range:?}"
            );
            if have_cachestat {
                assert!(
                    cachestat(&file, range.clone()).unwrap() < all,
                    "cachestat {range:?}"
                );
            }
        }
    }
    // Before Linux 6.5 only mincore is checked.
}

/// Linux keeps the page cache of a file this process neither owns nor may write to
/// itself: the query says it does not know, never that every page is cached.
#[cfg(target_os = "linux")]
#[test]
fn the_cache_of_a_file_of_another_user_is_unknown() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let file = File::open("/bin/sh").unwrap();
    let len = file.metadata().unwrap().len();
    assert!(!may_see_cache(&file));
    assert_eq!(cached_bytes(&file, 0..len), None);
}

/// Set in the child of the seccomp test, to the error its filter gives `cachestat`.
#[cfg(target_os = "linux")]
const SECCOMP_ERRNO: &str = "EVERYGRAPH_TEST_SECCOMP_ERRNO";

/// Where `cachestat` fails for a file the process may see: under a seccomp filter that
/// answers it with `EPERM`, the query says it does not know (as a container runtime's
/// filter that predates the call makes it); with `ENOSYS` (before Linux 6.5) it asks
/// `mincore`. The filter is installed by an unprivileged child (`no_new_privs`), in the
/// thread that queries.
#[cfg(target_os = "linux")]
#[test]
fn a_cachestat_refused_by_seccomp_is_unknown_and_a_missing_one_asks_mincore() {
    if let Some(errno) = std::env::var_os(SECCOMP_ERRNO) {
        let errno: u16 = errno.to_str().unwrap().parse().unwrap();
        refuse_cachestat(errno);
        let dir = crate::test_dir::TestDir::new("seccomp");
        let path = dir.join("file");
        std::fs::write(&path, [1_u8; 4096]).unwrap();
        let file = File::open(&path).unwrap();
        assert_eq!(
            cachestat(&file, 0..4096).unwrap_err().raw_os_error(),
            Some(i32::from(errno))
        );
        let known = cached_bytes(&file, 0..4096);
        if i32::from(errno) == libc::EPERM {
            assert_eq!(known, None);
        } else {
            assert!(known.is_some(), "mincore answers");
        }
        return;
    }
    for errno in [libc::EPERM, libc::ENOSYS] {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sys::tests::a_cachestat_refused_by_seccomp_is_unknown_and_a_missing_one_asks_mincore",
            ])
            .env(SECCOMP_ERRNO, errno.to_string())
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        // A name that matches no test passes too, having run nothing.
        assert!(
            child.status.success() && out.contains("test result: ok. 1 passed"),
            "errno {errno}: {}\n{out}{}",
            child.status,
            String::from_utf8_lossy(&child.stderr)
        );
    }
}

/// Installs a seccomp filter on the calling thread that fails `cachestat` with `errno`
/// and allows every other call.
#[cfg(target_os = "linux")]
fn refuse_cachestat(errno: u16) {
    let code = |c: u32| u16::try_from(c).unwrap();
    let mut program = [
        // The number of the call: the first field of `struct seccomp_data`.
        libc::sock_filter {
            code: code(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS),
            jt: 0,
            jf: 0,
            k: 0,
        },
        libc::sock_filter {
            code: code(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K),
            jt: 0,
            jf: 1,
            k: u32::try_from(SYS_CACHESTAT).unwrap(),
        },
        libc::sock_filter {
            code: code(libc::BPF_RET | libc::BPF_K),
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ERRNO | u32::from(errno),
        },
        libc::sock_filter {
            code: code(libc::BPF_RET | libc::BPF_K),
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ALLOW,
        },
    ];
    let filter = libc::sock_fprog {
        len: u16::try_from(program.len()).unwrap(),
        filter: program.as_mut_ptr(),
    };
    let (one, zero): (libc::c_ulong, libc::c_ulong) = (1, 0);
    // SAFETY: `prctl(PR_SET_NO_NEW_PRIVS)` takes integers and touches no memory of ours.
    let status = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, zero, zero, zero) };
    assert_eq!(status, 0, "{}", io::Error::last_os_error());
    let mode = libc::c_ulong::from(libc::SECCOMP_MODE_FILTER);
    // SAFETY: `prctl(PR_SET_SECCOMP)` reads the live `filter` and the live array of
    // `filter.len` instructions it points to, and copies them into the kernel.
    let status = unsafe { libc::prctl(libc::PR_SET_SECCOMP, mode, &raw const filter) };
    assert_eq!(status, 0, "{}", io::Error::last_os_error());
}

#[cfg(target_os = "linux")]
fn fadvise_dontneed(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: `posix_fadvise` takes the descriptor of `file`, open for the whole
    // call, and integers.
    let status = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    assert_eq!(status, 0);
}

/// A Windows job's limits leave the limit on each process less this process's commit,
/// and the limit on the whole job less what all its processes committed at most: here
/// another process of the job holds 2 GiB.
#[test]
fn a_job_wide_limit_leaves_what_the_whole_job_has_not_committed() {
    const GIB: u64 = 1 << 30;
    let own = GIB / 4;
    let job_peak = own + 2 * GIB;
    assert_eq!(job_limit(None, None, own, job_peak), (None, None));
    assert_eq!(
        job_limit(Some(4 * GIB), None, own, job_peak),
        (Some(4 * GIB), Some(4 * GIB - own))
    );
    assert_eq!(
        job_limit(None, Some(4 * GIB), own, job_peak),
        (Some(4 * GIB), Some(4 * GIB - job_peak))
    );
    // Both set: the tighter limit, and the least either leaves.
    assert_eq!(
        job_limit(Some(3 * GIB), Some(4 * GIB), own, job_peak),
        (Some(3 * GIB), Some(4 * GIB - job_peak))
    );
    assert_eq!(
        job_limit(Some(GIB), Some(4 * GIB), own, job_peak),
        (Some(GIB), Some(GIB - own))
    );
    // A peak above the limit leaves nothing, never an overflow.
    assert_eq!(
        job_limit(None, Some(GIB), own, job_peak),
        (Some(GIB), Some(0))
    );
}

/// A direct-I/O file the way Windows serves one: a read at an unaligned offset is an
/// error (os error 87 there), and a read reaching the end comes back short.
fn windows_like(len: u64) -> impl FnMut(&mut [u8], u64) -> io::Result<usize> {
    move |piece, at| {
        if at % everygraph_core::SEGMENT_ALIGN as u64 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let n = usize::try_from(len.saturating_sub(at))
            .unwrap()
            .min(piece.len());
        piece[..n].fill(1);
        Ok(n)
    }
}

/// Pins the Windows fix on every platform: after a short read at the end of the
/// file, no further (unaligned) read is issued. An interrupted read is issued again; any
/// other error ends the loop.
#[test]
fn the_read_loop_ends_at_a_short_read_or_an_error_and_retries_an_interruption() {
    let mut buf = vec![0_u8; 3 * 4096];
    for (len, expected) in [(1, 1), (4095, 4095), (4096 + 10, 4096 + 10), (8192, 8192)] {
        let got = read_up_to_with(&mut buf, 0, windows_like(len)).unwrap();
        assert_eq!(got, expected, "file of {len} bytes");
    }
    // Whole blocks keep going, from aligned offsets, until the buffer is full.
    let mut calls = Vec::new();
    let mut inner = windows_like(1 << 20);
    let got = read_up_to_with(&mut buf, 4096, |piece, at| {
        calls.push(at);
        let n = piece.len().min(4096);
        inner(&mut piece[..n], at)
    })
    .unwrap();
    assert_eq!(got, buf.len());
    assert_eq!(calls, [4096, 8192, 12288]);

    for (error, expected) in [
        (io::ErrorKind::Interrupted, Ok(8192)),
        (io::ErrorKind::InvalidData, Err(io::ErrorKind::InvalidData)),
    ] {
        let mut inner = windows_like(8192);
        let mut first = true;
        let got = read_up_to_with(&mut buf, 0, |piece, at| {
            if std::mem::take(&mut first) {
                return Err(error.into());
            }
            inner(piece, at)
        });
        assert_eq!(got.map_err(|e| e.kind()), expected, "{error}");
    }
}

/// Two paths are of two files only where they differ, and one volume gives each a usable
/// number that differs, or their times or lengths do. The answers are written here: no
/// runner has a drive that gives no number.
#[test]
fn two_files_are_apart_only_by_two_numbers_of_one_volume_or_by_their_facts() {
    let file = |id, facts| Some(Identity { id, facts });
    let same = |a, b| one_file(false, a, b);
    let (one, two) = (Some((7, [1; 16])), Some((7, [2; 16])));
    let mut high = [1; 16];
    high[15] = 9;
    let (facts, others) = ((100, 8), [(101, 8), (100, 9)]);
    assert!(same(file(one, facts), file(one, others[0])));
    assert!(!same(file(one, facts), file(two, facts)));
    // The upper half of the number counts (`ReFS`).
    assert!(!same(file(one, facts), file(Some((7, high)), facts)));
    // No number, an unusable one, a number on one side only, and two volumes.
    let (zeros, ones) = (Some((7, [0; 16])), Some((7, [0xff; 16])));
    let elsewhere = Some((8, [2; 16]));
    for (a, b) in [
        (None, None),
        (zeros, zeros),
        (ones, ones),
        (zeros, one),
        (one, None),
        (one, elsewhere),
    ] {
        assert!(same(file(a, facts), file(b, facts)), "{a:?} {b:?}");
        for other in others {
            assert!(!same(file(a, facts), file(b, other)), "{a:?} {b:?}");
        }
    }
    // One path is one file, also when it grows between the two answers.
    assert!(one_file(true, file(None, facts), file(None, others[1])));
    assert!(one_file(true, file(one, facts), None));
    assert!(!same(file(one, facts), None));
}

/// The disk of the runner gives numbers, and a hard link has that of its file.
#[cfg(windows)]
#[test]
fn a_hard_link_is_the_same_file_and_a_copy_is_not() {
    use super::identity::{identity, open, same_path};
    let dir = crate::test_dir::TestDir::new("identity");
    let [file, link, copy] = ["file", "link", "copy"].map(|name| dir.join(name));
    std::fs::write(&file, "a b").unwrap();
    std::fs::hard_link(&file, &link).unwrap();
    std::fs::copy(&file, &copy).unwrap();
    assert!(identity(&file, open(&file).as_ref()).unwrap().id.is_some());
    assert!(same_path(&file, &link));
    assert!(!same_path(&file, &copy));
    assert!(!same_path(&file, &dir.join("missing")));
}
