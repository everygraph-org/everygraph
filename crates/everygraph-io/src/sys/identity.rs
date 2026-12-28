// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether two paths lead to one file on Windows, which gives no file number in std.

#[cfg(windows)]
use std::path::Path;

/// What the system says of a file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Identity {
    /// The serial number of its volume and its 128-bit number there (`FILE_ID_INFO`: the
    /// 64-bit file index is not unique on `ReFS`), where the system gives them.
    pub(super) id: Option<(u64, [u8; 16])>,
    /// Its creation time and its length.
    pub(super) facts: (u64, u64),
}

impl Identity {
    /// Whether `self` and `other` are one file: their numbers decide where both are usable
    /// (not all zeros or all ones) and of one volume. Else (FAT and exFAT give none, and a
    /// network drive may not) their creation times and lengths do: one file has the same by
    /// every path, and two files that agree by chance are only refused as an output.
    pub(super) fn same_file(&self, other: &Self) -> bool {
        let usable = |i: &Self| i.id.filter(|(_, n)| *n != [0; 16] && *n != [0xff; 16]);
        match (usable(self), usable(other)) {
            (Some(a), Some(b)) if a.0 == b.0 => a.1 == b.1,
            _ => self.facts == other.facts,
        }
    }
}

/// Whether the paths `a` and `b` lead to one file, as [`Identity::same_file`] says. False
/// where either is missing.
#[cfg(windows)]
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    identity(a).is_some_and(|a| identity(b).is_some_and(|b| a.same_file(&b)))
}

/// The identity of the file at `path`, through links; `None` where there is none.
#[cfg(windows)]
pub(super) fn identity(path: &Path) -> Option<Identity> {
    use std::os::windows::fs::MetadataExt as _;
    let facts = std::fs::metadata(path).ok()?;
    Some(Identity {
        id: file_id(path),
        facts: (facts.creation_time(), facts.file_size()),
    })
}

/// The volume and the number of the file at `path`; `None` where the system refuses.
#[cfg(windows)]
fn file_id(path: &Path) -> Option<(u64, [u8; 16])> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };

    // No access to the content is asked for, so no other program's open refuses it; the
    // flag opens a directory too.
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = FILE_ID_INFO::default();
    let size = u32::try_from(size_of::<FILE_ID_INFO>()).expect("a small structure");
    // SAFETY: the handle of `file`, which is open for the whole call, and a live
    // FILE_ID_INFO, which is what this class writes, of the size passed.
    let got = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size,
        )
    };
    (got != 0).then_some((info.VolumeSerialNumber, info.FileId.Identifier))
}
