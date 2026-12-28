// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether two paths lead to one file on Windows, which gives no file number in std.

#[cfg(windows)]
use std::fs::File;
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

/// Whether two paths lead to one file, from what the system says of each: always when they
/// are `one_path` once resolved. Else their numbers decide where both are usable (not all
/// zeros or all ones) and of one volume. Else (FAT and exFAT give none, a network drive may
/// not, and a server can show one file under two shares with two serial numbers) their
/// creation times and lengths do: two files that agree by chance are only refused as an
/// output.
pub(super) fn one_file(one_path: bool, a: Option<Identity>, b: Option<Identity>) -> bool {
    let usable = |i: Identity| i.id.filter(|(_, n)| *n != [0; 16] && *n != [0xff; 16]);
    one_path
        || a.zip(b).is_some_and(|(a, b)| match (usable(a), usable(b)) {
            (Some(a), Some(b)) if a.0 == b.0 => a.1 == b.1,
            _ => a.facts == b.facts,
        })
}

/// Whether the paths `a` and `b` lead to one file, as [`one_file`] says. False where either
/// is missing, or where the system does not describe it.
#[cfg(windows)]
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let real = |path| std::fs::canonicalize(path).ok();
    let one_path = real(a).is_some_and(|a| real(b) == Some(a));
    // Both stay open until both are described: a number is sure only while its file is open.
    let (file_a, file_b) = (open(a), open(b));
    one_file(
        one_path,
        identity(a, file_a.as_ref()),
        identity(b, file_b.as_ref()),
    )
}

/// The file at `path`, through links, open for what the system says of it. No access to the
/// content is asked for, so no other program's open refuses it.
#[cfg(windows)]
pub(super) fn open(path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    File::options().access_mode(0).open(path).ok()
}

/// The identity of `file`, or without it what the system says of `path` alone; `None` where
/// it says nothing.
#[cfg(windows)]
pub(super) fn identity(path: &Path, file: Option<&File>) -> Option<Identity> {
    use std::os::windows::fs::MetadataExt as _;
    let facts = file.map_or_else(|| std::fs::metadata(path), File::metadata);
    let facts = facts.ok()?;
    Some(Identity {
        id: file.and_then(file_id),
        facts: (facts.creation_time(), facts.file_size()),
    })
}

/// The volume and the number of `file`; `None` where the system refuses.
#[cfg(windows)]
fn file_id(file: &File) -> Option<(u64, [u8; 16])> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };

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
