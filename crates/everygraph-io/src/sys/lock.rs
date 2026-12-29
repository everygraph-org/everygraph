// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// What became of the lock of a file ([`try_lock`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lock {
    Taken,
    /// Another open file holds it.
    Held,
    /// The file system, or the system, has none. Only the in-process guard then keeps writers
    /// apart.
    #[cfg_attr(not(unix), expect(dead_code, reason = "a file that opens is locked"))]
    Missing,
}

/// Takes the advisory lock of `file` without waiting (`File::try_lock`, which is
/// `flock(LOCK_EX | LOCK_NB)` on Unix), alone or `shared` with others that share it. The lock
/// belongs to the open file and ends at [`unlock`], when the last copy of the open file is
/// closed, or when the process dies. Not on Windows: there `File::try_lock` is `LockFileEx`, a
/// mandatory lock under which other processes cannot even read the file, so Windows locks
/// through the share mode instead ([`lock_options`]), and a file that is open is locked.
pub(crate) fn try_lock(file: &File, shared: bool) -> io::Result<Lock> {
    #[cfg(unix)]
    {
        let taken = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match taken {
            Ok(()) => Ok(Lock::Taken),
            Err(std::fs::TryLockError::WouldBlock) => Ok(Lock::Held),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
                Ok(Lock::Missing)
            }
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (file, shared);
        Ok(Lock::Taken)
    }
}

/// Releases the lock that [`try_lock`] took. On an error the lock ends when the last
/// copy of the open file is closed.
pub(crate) fn unlock(file: &File) {
    #[cfg(unix)]
    {
        let _ = file.unlock();
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
}

/// On Windows, opens for writing so that no other handle may write the file while this
/// one is open: the share mode leaves out `FILE_SHARE_WRITE`. A second writer's open
/// then fails with a sharing violation ([`is_sharing_violation`]).
pub(crate) fn lock_options(options: &mut OpenOptions) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_DELETE (winnt.h).
        options.share_mode(0x1 | 0x4);
    }
    #[cfg(not(windows))]
    {
        let _ = options;
    }
}

/// Whether `error` is Windows' `ERROR_SHARING_VIOLATION` (32), what an open refused by
/// [`lock_options`] returns.
pub(crate) fn is_sharing_violation(error: &io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(32)
}

/// Whether `file` is still the file at `path`, by device and inode; always true where
/// there is no inode (Windows).
pub(crate) fn same_file(file: &File, path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (held, named) = (file.metadata()?, std::fs::metadata(path)?);
        Ok((held.dev(), held.ino()) == (named.dev(), named.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path);
        Ok(true)
    }
}

/// Whether `error` is Windows' `ERROR_USER_MAPPED_FILE` (1224): a file that a process
/// maps cannot be shortened.
pub(crate) fn is_user_mapped(error: &io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(1224)
}

/// The process that holds the `flock` of `file`, where the system tells: Linux lists
/// every lock in `/proc/locks` with its process and its device and inode. `None`
/// elsewhere, or when it is not found: `/proc/locks` writes the device of the file
/// system's superblock, which on btrfs and overlayfs is not the file's `st_dev`.
///
/// The kernel walks its list of locks again at each read of `/proc/locks`, about a page
/// a read, from the line where the last read ended: a lock released meanwhile shifts
/// the walk, and the line after it is skipped. So a holder not found is looked for
/// again, a few times, which is what makes it appear: the caller has just seen the lock
/// held. Large pieces only spare the small first reads of `read_to_string`.
pub(crate) fn lock_holder(file: &File) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read as _;
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().ok()?;
        // `/proc/locks` writes the device as major:minor in hexadecimal, then the inode.
        let id = format!(
            "{:02x}:{:02x}:{}",
            libc::major(meta.dev()),
            libc::minor(meta.dev()),
            meta.ino()
        );
        let holder = |locks: &[u8]| {
            String::from_utf8_lossy(locks).lines().find_map(|line| {
                // `N: FLOCK ADVISORY WRITE PID DEVICE:INODE START END`; a waiter has
                // `->` after `N:`.
                let fields: Vec<&str> = line.split_whitespace().collect();
                match fields[..] {
                    [_, "FLOCK", _, _, pid, at, ..] if at == id => pid.parse().ok(),
                    _ => None,
                }
            })
        };
        let (mut locks, mut piece) = (Vec::new(), [0_u8; 16 << 10]);
        (0..4).find_map(|_| {
            locks.clear();
            let mut list = File::open("/proc/locks").ok()?;
            loop {
                match list.read(&mut piece).ok()? {
                    0 => break holder(&locks),
                    n => locks.extend_from_slice(&piece[..n]),
                }
            }
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        None
    }
}
