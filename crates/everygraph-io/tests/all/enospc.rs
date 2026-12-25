// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A real full disk (`everygraph_oracle::scratch::small_disk`): a commit to a graph file on
//! a 256 KiB `tmpfs` fails with `ENOSPC`, and the file still reads as its last commit and
//! has its length, so the room it had taken is free again; a block writer larger than the
//! disk is refused when it allocates its blocks, not made sparse. The same failure at
//! every step is swept in memory by `everygraph-format`'s `tests/all/faults.rs`.

#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

use std::io;

use everygraph_core::{Memory, WriteError};
use everygraph_format::container::{Container, ContainerError, Kind, Writer};
use everygraph_format::verify::{Depth, verify};
use everygraph_io::{BlockWriter, FileSink, FileSource};
use everygraph_oracle::scratch::small_disk;

#[test]
fn a_full_disk_fails_the_commit_and_keeps_the_last_one() {
    const TEST: &str = "enospc::a_full_disk_fails_the_commit_and_keeps_the_last_one";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let dir = disk.as_path();
    let block = dir.join("blocks");
    let refused = BlockWriter::create(&block, 1 << 20, false).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
    let _ = std::fs::remove_file(&block);
    let path = dir.join("graph.eg");
    let kind = Kind::PRIVATE;
    let mut w = Writer::create(FileSink::create(&path).unwrap()).unwrap();
    w.add_section("a", kind, b"the first commit", None).unwrap();
    w.commit().unwrap();
    drop(w);
    let before = std::fs::metadata(&path).unwrap().len();
    let mut w = Writer::update(FileSink::open(&path).unwrap()).unwrap();
    let big = vec![1u8; 1 << 20];
    let error = w
        .add_section("big", kind, &big, None)
        .and_then(|_| w.commit())
        .unwrap_err();
    let ContainerError::Write(WriteError::Backend(cause)) = &error else {
        panic!("not a write error: {error}");
    };
    let kind_of = cause.downcast_ref::<io::Error>().map(io::Error::kind);
    assert_eq!(kind_of, Some(io::ErrorKind::StorageFull), "{error}");
    assert!(matches!(w.commit(), Err(ContainerError::Poisoned)));
    drop(w);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), before);
    let source = FileSource::open(&path).unwrap();
    let file = Container::open(&source).unwrap();
    assert_eq!(file.generation(), 1);
    assert!(file.get("big").is_none());
    assert!(
        verify(&source, Depth::Deep, &Memory::unlimited())
            .unwrap()
            .is_intact()
    );
    std::fs::remove_file(path).unwrap();
}
