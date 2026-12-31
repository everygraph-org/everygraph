// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether a disk has room for what a step writes (`everygraph_host::disks`).

use everygraph_core::Sure;
use everygraph_host::disks::check_file;
use everygraph_oracle::scratch::Dir;

/// A file is refused by the bytes that it surely takes and warned of by the most, and in a
/// directory that compresses its files, where it may take fewer, it is only warned of. The source
/// of truth is that no disk has 2^62 bytes free; on Windows `compact` makes such a directory. It
/// fails when an estimate refuses, or when the check does not ask whether the directory compresses.
#[test]
fn a_file_is_refused_by_its_least_where_it_takes_its_bytes() {
    const NO_ROOM: u64 = 1 << 62;
    let dir = Dir::new(env!("CARGO_TARGET_TMPDIR"), "disk-of-a-file");
    let check = |least, most| {
        let file = dir.path().join("rows.csv");
        check_file("export", &file, (Sure::counted(least), most))
    };
    assert_eq!(check(0, 0).unwrap(), None);
    let warned = check(0, NO_ROOM).unwrap().unwrap();
    assert_eq!(warned.code, "low-disk");
    if !everygraph_io::compresses(dir.path()) {
        check(NO_ROOM, NO_ROOM).unwrap_err();
    }
    #[cfg(windows)]
    {
        let compact = std::process::Command::new("compact")
            .arg("/C")
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(compact.status.success(), "{compact:?}");
        assert_eq!(check(NO_ROOM, NO_ROOM).unwrap(), Some(warned));
    }
}
