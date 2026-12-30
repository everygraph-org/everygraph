// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bytes written and not yet on the drive stay within the room that a root budget of
//! `PAGES` leaves beside its ledger, beside one `WRITE_PIECE` per thread that writes:
//! on spill files written by several threads at once, on large writes in place, on
//! tables in every format, beside a kept block and its page tables, when a reservation
//! takes the room, and on every way a file ends (into its handle, a sync, a drop). With
//! no limit nothing is written back. A file that leaves the count under its name holds no
//! dirty page, as the kernel's `cachestat` says. One test in its own binary, so that no
//! other test writes meanwhile.
//!
//! Why safe code is not enough: `cachestat` is a system call that the libc crate does not
//! name, made with `libc::syscall`.
//!
//! Miri test: none possible. Miri cannot run foreign calls; the test runs natively on
//! Linux.

#![cfg(target_os = "linux")]
#![allow(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code sizes its buffers directly"
)]

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use everygraph_core::{Budget, ByteSink, Memory, MemoryKind, NodeArray, widen};
use everygraph_io::table::{Format, TableWriter, Type, Values};
use everygraph_io::{
    AppendSink, FileSink, LARGE_BLOCK, MmapSource, PAGES, ScratchFile, WRITE_PIECE, unsynced,
};

const THREADS: usize = 4;
const MIB: u64 = 1 << 20;

fn within(room: u64) {
    let now = unsynced();
    let bound = room + widen(THREADS * WRITE_PIECE);
    assert!(
        now <= bound,
        "{now} bytes not on the drive, more than {bound}"
    );
}

/// Pages of the file at `path` dirty or being written back, by `cachestat` (Linux 6.5);
/// 0 on an older kernel, which cannot say.
fn unclean(path: &Path) -> u64 {
    let file = File::open(path).expect("the file");
    // `struct cachestat_range` (an offset, and a length of 0: to the end of the file) and
    // `struct cachestat` (pages cached, dirty, under writeback, evicted, recently evicted)
    // of `linux/mman.h`.
    let range = [0_u64; 2];
    let mut stat = [0_u64; 5];
    // SAFETY: `cachestat` (451) takes the descriptor of `file`, open for the whole call,
    // a pointer to a live `cachestat_range` that it reads, a pointer to a live
    // `cachestat` that it writes, and flags that must be 0.
    let status = unsafe {
        libc::syscall(
            451,
            file.as_raw_fd(),
            range.as_ptr(),
            stat.as_mut_ptr(),
            0_u32,
        )
    };
    if status == 0 { stat[1] + stat[2] } else { 0 }
}

/// A spill file under `dir`, unlinked as `JobScratch` makes them.
fn unlinked(dir: &Path, name: &str) -> ScratchFile {
    let path = dir.join(name);
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("a file");
    std::fs::remove_file(path).expect("unlinked");
    ScratchFile::new(file)
}

#[test]
fn written_bytes_not_on_the_drive_stay_within_the_room_beside_the_ledger() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eg-written-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");

    // With no limit, whatever the ledger holds, nothing is written back: a file that
    // ends keeps its dirty pages. A block that the pages keep once it is freed does not
    // bound the room either.
    let open = Arc::new(Budget::unlimited().with_pages(PAGES));
    let unlimited = Memory::from(Arc::clone(&open));
    drop(
        NodeArray::try_from_fn(&unlimited, "block", LARGE_BLOCK / 4, |_| 0_u32).expect("no limit"),
    );
    let held = unlimited
        .reserve("held", MemoryKind::Anonymous, MIB)
        .expect("no limit");
    let kept = dir.join("kept");
    let mut file = ScratchFile::new(File::create(&kept).expect("a file"));
    file.write_all(&[b'k'; 4096]).expect("a write");
    // `cachestat` sees the page dirty, unless the kernel cannot say or wrote it back
    // already; then it says nothing here.
    let dirty = unclean(&kept);
    drop(file.into_file().expect("the file"));
    assert!(
        dirty == 0 || unclean(&kept) > 0,
        "with no limit, nothing is written back"
    );
    let mut spill = unlinked(&dir, "open");
    spill.write_all(&[b'o'; 4096]).expect("a write");
    assert_eq!(unsynced(), 4096, "counted, and not written back");
    drop(spill);
    assert_eq!(
        unsynced(),
        0,
        "a file without a name leaves the count with its pages"
    );
    drop((held, unlimited, open));

    // The page tables of a kept block take their part of the room: a block of 512 MiB,
    // never written, leaves 2 MiB of this root, and its page tables half of them.
    let large = 512 * MIB;
    let root = Arc::new(Budget::new(large + 2 * MIB).with_pages(PAGES));
    let mut block: Vec<u8, _> = Vec::new_in(PAGES.allocator());
    let len = usize::try_from(large).expect("a length");
    block.try_reserve_exact(len).expect("a map");
    drop(block);
    let mut beside = unlinked(&dir, "tables");
    beside.write_all(&vec![b't'; 7 << 18]).expect("a write");
    let bound = MIB + widen(WRITE_PIECE);
    assert!(unsynced() <= bound, "{} B, more than {bound}", unsynced());
    drop((beside, root));
    PAGES.give_back(u64::MAX);

    let root = Arc::new(Budget::new(64 * MIB).with_pages(PAGES));
    let memory = Memory::from(Arc::clone(&root));
    let mut held = memory
        .reserve("held", MemoryKind::Anonymous, 56 * MIB)
        .expect("room");
    let room = 8 * MIB;

    // A pipe has no pages to write back (`sync_file_range` fails with `ESPIPE`): its
    // writes go through, uncounted, also when the room is bounded.
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    let mut pipe = ScratchFile::new(File::from(OwnedFd::from(writer)));
    pipe.write_all(&[b'p'; 4096]).expect("a write");
    assert_eq!(unsynced(), 0, "a pipe is not counted");
    drop(pipe.into_file().expect("no writeback"));
    let mut read = Vec::new();
    reader.read_to_end(&mut read).expect("the bytes");
    assert_eq!(read.len(), 4096);

    // A block that the pages keep takes its part of the room: with 4 MiB kept beside the
    // 56 MiB held, a write of 6 MiB is written back to stay within the 4 MiB left. A
    // reservation that would take the room has the block given back.
    drop(NodeArray::try_from_fn(&memory, "block", 1 << 20, |_| 0_u32).expect("room"));
    let mut beside = unlinked(&dir, "beside");
    beside.write_all(&vec![b'b'; 6 << 20]).expect("a write");
    within(4 * MIB);
    let more = memory
        .reserve("more", MemoryKind::Anonymous, 8 * MIB)
        .expect("room");
    drop((more, beside));

    // Spill files of every write size, from a byte to several rooms; even threads read
    // theirs back, odd ones drop them.
    let sizes = [1, 4096, 65_536, WRITE_PIECE + 1, 3 << 20, 9 << 20];
    std::thread::scope(|s| {
        for t in 0..THREADS {
            let path = dir.join(format!("spill-{t}"));
            s.spawn(move || {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&path)
                    .expect("a file");
                let mut file = ScratchFile::new(file);
                let mut len = 0;
                for i in 0..sizes.len() * 2 {
                    let size = sizes[(i + t) % sizes.len()];
                    file.write_all(&vec![b'w'; size]).expect("a write");
                    len += size;
                    within(room);
                }
                if t % 2 == 0 {
                    let file = file.into_file().expect("the file");
                    assert_eq!(file.metadata().expect("its length").len(), widen(len));
                }
            });
        }
    });
    within(room);
    assert_eq!(
        unsynced(),
        0,
        "every file ended was written back or lost its pages"
    );
    for t in 0..THREADS {
        let path = dir.join(format!("spill-{t}"));
        assert_eq!(unclean(&path), 0, "{} holds no dirty page", path.display());
    }

    // A sink's claim goes when the sink ends, in its thread, also while another thread
    // writes its file back: the path is free at once for the next sink or map. A file
    // that leaves the count (`into_file`, `finish`) waits for such a writeback to let it
    // go. Three threads write spill files past the room meanwhile, and write the
    // largest back.
    let stop = AtomicBool::new(false);
    let refused = std::thread::scope(|s| {
        for t in 0..3 {
            let (dir, stop) = (&dir, &stop);
            s.spawn(move || {
                for i in 0.. {
                    if stop.load(Relaxed) {
                        break;
                    }
                    let mut spill = unlinked(dir, &format!("busy-{t}-{i}"));
                    spill.write_all(&vec![b'b'; 3 << 20]).expect("a busy write");
                }
            });
        }
        let path = dir.join("reopened");
        let piece = vec![b'r'; 2 << 20];
        let mut refused = Vec::new();
        for round in 0..400 {
            let again = match round % 5 {
                0 => FileSink::create(&path)
                    .and_then(|mut sink| sink.write_at(0, &piece).map_err(std::io::Error::other))
                    .and_then(|()| FileSink::open(&path).map(drop)),
                1 => AppendSink::create(&path)
                    .and_then(|mut sink| sink.write_all(&piece))
                    .and_then(|()| AppendSink::create(&path).map(drop)),
                2 => AppendSink::create(&path)
                    .and_then(|mut sink| sink.write_all(&piece))
                    .and_then(|()| MmapSource::open(&path).map(drop)),
                3 => AppendSink::create(&path)
                    .and_then(|mut sink| sink.write_all(&piece).map(|()| sink))
                    .and_then(AppendSink::finish)
                    .and_then(|_| AppendSink::create(&path).map(drop)),
                _ => File::create(&path)
                    .map(ScratchFile::new)
                    .and_then(|mut file| file.write_all(&piece).map(|()| file))
                    .and_then(ScratchFile::into_file)
                    .and_then(|file| file.metadata())
                    .and_then(|meta| match meta.len() == widen(piece.len()) {
                        true => Ok(()),
                        false => Err(std::io::Error::other(format!("{} bytes", meta.len()))),
                    }),
            };
            if let Err(e) = again {
                refused.push(format!("round {round}: {e}"));
            }
        }
        stop.store(true, Relaxed);
        refused
    });
    assert!(refused.is_empty(), "{} refused: {refused:?}", refused.len());

    // One large write in place, then a reservation that leaves less room: what is not
    // on the drive is written back before the reservation returns.
    let mut sink = FileSink::create(dir.join("graph")).expect("a sink");
    sink.write_at(0, &vec![7; 20 << 20]).expect("a large write");
    within(room);
    sink.write_at(20 << 20, &vec![8; 3 << 20]).expect("a write");
    let more = memory
        .reserve("more", MemoryKind::Anonymous, 6 * MIB)
        .expect("room");
    within(2 * MIB);
    drop(more);
    sink.write_at(0, &vec![9; 2 << 20]).expect("a write");
    sink.sync().expect("a sync");
    assert_eq!(unsynced(), 0, "a synced file holds nothing back");
    sink.write_at(0, &vec![9; 2 << 20]).expect("a write");
    drop(sink);
    assert_eq!(unsynced(), 0, "a dropped file is written back");
    assert_eq!(unclean(&dir.join("graph")), 0, "and holds no dirty page");

    // A table counts its bytes as it writes them, in every format, and is synced when it
    // ends: the count rises past the sink's buffer and falls to nothing. The table's
    // reservations take room: the test gives it 24 MiB more.
    held.shrink(24 * MIB);
    let values: Vec<Option<u64>> = (0..1 << 16).map(|i| Some(i << 20)).collect();
    for format in [Format::Parquet, Format::Arrow, Format::Csv] {
        let path = dir.join(format!("table-{format:?}"));
        let file = File::create(&path).expect("a file");
        let mut table = TableWriter::create(file, format, &[("v", Type::U64(false))], &[], &memory)
            .expect("a table");
        for _ in 0..8 {
            table.write(&[Values::U64(&values)]).expect("a batch");
            within(4 * room);
        }
        assert!(unsynced() > 0, "{format:?}: the table's bytes are counted");
        table.finish().expect("the table");
        assert_eq!(
            unsynced(),
            0,
            "{format:?}: a finished table is written back"
        );
        assert_eq!(unclean(&path), 0, "{format:?}: and holds no dirty page");
    }
    held.try_grow(24 * MIB).expect("room");

    drop(held);
    let _ = std::fs::remove_dir_all(&dir);
}
