// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::fs::{File, OpenOptions};
use std::io;
use std::ops::Range;
use std::path::Path;

use everygraph_core::AccessHint;
use memmap2::Mmap;

/// Fills `buf` from `offset`, looping over short reads.
pub(crate) fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let (mut buf, mut offset) = (buf, offset);
        while !buf.is_empty() {
            match std::os::windows::fs::FileExt::seek_read(file, buf, offset) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, offset);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Reads into `buf` from an aligned `offset` of a file opened for direct I/O, until
/// `buf` is full or the file ends; returns the number of bytes read.
///
/// A direct read comes back short of a whole block only at the end of the file, and the
/// next read would start at an unaligned offset, which Windows refuses (error 87) where
/// Linux returns 0. So a short read that is not a whole number of blocks ends the loop.
pub(crate) fn read_up_to(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    read_up_to_with(buf, offset, |piece, at| {
        #[cfg(unix)]
        let result = std::os::unix::fs::FileExt::read_at(file, piece, at);
        #[cfg(windows)]
        let result = std::os::windows::fs::FileExt::seek_read(file, piece, at);
        #[cfg(not(any(unix, windows)))]
        let result: io::Result<usize> = {
            let _ = (file, piece, at);
            Err(io::ErrorKind::Unsupported.into())
        };
        result
    })
}

/// The loop of [`read_up_to`], over any positional read (a test passes a fake one).
pub(super) fn read_up_to_with(
    buf: &mut [u8],
    offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match read(&mut buf[done..], offset + done as u64) {
            Ok(0) => break,
            Ok(n) => {
                done += n;
                if n % everygraph_core::SEGMENT_ALIGN != 0 {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// Writes all of `buf` at `offset`.
pub(crate) fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let (mut buf, mut offset) = (buf, offset);
        while !buf.is_empty() {
            match std::os::windows::fs::FileExt::seek_write(file, buf, offset) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    buf = &buf[n..];
                    offset += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, offset);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Opens `path` with `options`, bypassing the page cache where the platform and the
/// file system allow it. The flag says whether they did.
pub(crate) fn open_uncached(options: &OpenOptions, path: &Path) -> io::Result<(File, bool)> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut direct = options.clone();
        direct.custom_flags(libc::O_DIRECT);
        match direct.open(path) {
            Ok(file) => Ok((file, true)),
            // The file system does not support O_DIRECT.
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok((options.open(path)?, false)),
            Err(e) => Err(e),
        }
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::fd::AsRawFd;
        let file = options.open(path)?;
        // SAFETY: `fcntl(F_NOCACHE)` takes the descriptor of `file`, which is open for
        // the whole call, and an integer; it touches no memory of ours.
        let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
        Ok((file, status != -1))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_NO_BUFFERING (winbase.h). Offsets, lengths and buffer addresses must
        // then be multiples of the sector size; 4 KiB is.
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        let mut direct = options.clone();
        direct.custom_flags(FILE_FLAG_NO_BUFFERING);
        match direct.open(path) {
            Ok(file) => Ok((file, true)),
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok((options.open(path)?, false)),
            Err(e) => Err(e),
        }
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        windows
    )))]
    {
        Ok((options.open(path)?, false))
    }
}

/// Opens the file of `file` again, for direct reads that bypass the page cache: Linux
/// only, and not on a file system held in memory, where every byte is cached and a
/// direct read is a copy from the cache (tmpfs takes `O_DIRECT` since Linux 6.6). The
/// open goes through `/proc/self/fd`, so it is the same file even if its path now names
/// another. One aligned block is read at once: a file system may take the open and refuse
/// the reads (a device whose blocks are larger than 4 KiB), and a run must learn that
/// before it starts, not in its first pass.
pub(crate) fn reopen_direct(file: &File) -> Result<File, everygraph_core::NoDirect> {
    #[cfg(target_os = "linux")]
    {
        use everygraph_core::{AlignedBuf, NoDirect, SEGMENT_ALIGN};
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        if crate::memory_probe::memory_backed_file(file) {
            return Err(NoDirect::MemoryBacked);
        }
        let direct = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECT)
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .map_err(|e| match e.raw_os_error() {
                Some(libc::EINVAL) => NoDirect::Refused,
                _ => NoDirect::Unopened,
            })?;
        let mut block = AlignedBuf::try_zeroed(SEGMENT_ALIGN).map_err(|_| NoDirect::Refused)?;
        read_up_to(&direct, block.as_mut_slice(), 0).map_err(|_| NoDirect::Refused)?;
        Ok(direct)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        Err(everygraph_core::NoDirect::Platform)
    }
}

/// Makes `file` `len` bytes long with its blocks allocated, so that writers filling it
/// in parallel do not contend on block allocation. Where the file system cannot
/// allocate ahead (or `off_t` is too narrow), the file is extended sparsely instead.
pub(crate) fn preallocate(file: &File, len: u64) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        if let Ok(off_len) = libc::off_t::try_from(len) {
            if off_len > 0 {
                // SAFETY: `fallocate` takes the descriptor of `file`, open for the whole
                // call, and integers; it touches no memory of ours.
                let status = unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, off_len) };
                if status == 0 {
                    return Ok(());
                }
                let error = io::Error::last_os_error();
                if !matches!(error.raw_os_error(), Some(libc::EOPNOTSUPP | libc::ENOSYS)) {
                    return Err(error);
                }
            }
        }
    }
    file.set_len(len)
}

/// Starts writing the dirty pages of `file` to the drive, and with `wait` also waits
/// until every page dirty before the call is written (`sync_file_range` on Linux: data
/// only, so the pages become clean without a journal commit; not durable). Elsewhere it
/// does nothing.
pub(crate) fn write_back(file: &File, wait: bool) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let flags = if wait {
            libc::SYNC_FILE_RANGE_WAIT_BEFORE
                | libc::SYNC_FILE_RANGE_WRITE
                | libc::SYNC_FILE_RANGE_WAIT_AFTER
        } else {
            libc::SYNC_FILE_RANGE_WRITE
        };
        // SAFETY: `sync_file_range` takes the descriptor of `file`, open for the whole
        // call, and integers; it touches no memory of ours.
        if unsafe { libc::sync_file_range(file.as_raw_fd(), 0, 0, flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, wait);
    }
    Ok(())
}

/// Passes an access hint for `range` of `file` on to the kernel's page cache. Advice
/// only: failures are ignored.
pub(crate) fn fadvise(file: &File, range: Range<u64>, hint: AccessHint) {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    {
        use std::os::fd::AsRawFd;
        let advice = match hint {
            AccessHint::Sequential => libc::POSIX_FADV_SEQUENTIAL,
            AccessHint::Random => libc::POSIX_FADV_RANDOM,
            AccessHint::WillNeed => libc::POSIX_FADV_WILLNEED,
            _ => libc::POSIX_FADV_NORMAL,
        };
        let (Ok(offset), Ok(len)) = (
            libc::off_t::try_from(range.start),
            libc::off_t::try_from(range.end - range.start),
        ) else {
            return;
        };
        // SAFETY: `posix_fadvise` takes the descriptor of `file`, open for the whole
        // call, and integers; it touches no memory of ours.
        let _ = unsafe { libc::posix_fadvise(file.as_raw_fd(), offset, len, advice) };
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    {
        let _ = (file, range, hint);
    }
}

/// Maps `len` bytes of `file` from `offset`, read-only. memmap2 maps from the page
/// boundary at or below `offset` and hands out exactly the bytes asked for.
///
/// Sound only under the invariant of `design/DECISIONS.md`, "Memory-mapped files are read
/// through a safe constructor", which `MmapSource` documents: no writer, in this process
/// or any other, modifies the mapped bytes or truncates the file into them while they
/// are mapped.
pub(crate) fn map(file: &File, offset: u64, len: usize) -> io::Result<Mmap> {
    let mut options = memmap2::MmapOptions::new();
    options.offset(offset).len(len);
    // SAFETY: `map` is sound while nothing modifies the mapped bytes or truncates the
    // file into them for the life of the map: the bytes are handed out as `&[u8]`, and a
    // write by anyone (this process included) would change them under that borrow, a
    // truncation would make reading them raise SIGBUS. That is not enforced against
    // other processes or against `std::fs` writes in this one; it is the invariant
    // accepted by the decision above. Inside the process the sinks of this crate refuse
    // to write a mapped range (`claim`). The caller (`MmapSource`) holds that claim
    // before calling this, and read the file's length and checked the range under the
    // claim's lock, so that `offset + len` is inside the file and no sink of this
    // process can shorten the file into the range from then on.
    unsafe { options.map(file) }
}
