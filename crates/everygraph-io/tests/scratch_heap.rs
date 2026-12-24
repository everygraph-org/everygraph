// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The heap that scratch files hold beyond every ledger, as the counting allocator sees
//! it: at most [`ScratchFile::HEAP_BYTES`] a file, whatever their number, and nothing more
//! while they are written back because the room beside the ledger is full. One test in its
//! own binary: the list of the files is the process's.

#![deny(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "a test sizes its own small buffers"
)]

use std::fs::File;
use std::io::Write as _;
use std::num::NonZeroUsize;

use everygraph_core::{Budget, widen};
use everygraph_io::{PAGES, ScratchFile};

// The no-OOM suite's counting allocator, shared, as in `everygraph-format`'s
// `tests/heap.rs`: a global allocator needs `unsafe`.
#[path = "../../everygraph-memtest/src/counting.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod counting;
#[path = "support/scratch.rs"]
mod scratch_dir;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// Bytes written to each file.
const PIECE: usize = 16 << 10;

#[test]
fn scratch_files_hold_no_more_heap_than_their_bound() {
    let dir = scratch_dir::scratch("scratch-heap");
    // The room of two files: every later write has files written back (Linux).
    let _root = Budget::new(widen(2 * PIECE)).with_pages(PAGES);
    let bytes = vec![7_u8; PIECE];
    counting::scope_of_pool(NonZeroUsize::MIN, || {
        for count in [1, 2, 5, 200] {
            let files: Vec<File> = (0..count)
                .map(|i| File::create(dir.join(format!("{count}-{i}"))).unwrap())
                .collect();
            let mut written = Vec::with_capacity(count);
            let ((), heap) = counting::peak_of(|| {
                for file in files {
                    written.push(ScratchFile::new(file));
                }
            });
            let ((), writing) = counting::peak_of(|| {
                for file in &mut written {
                    file.write_all(&bytes).unwrap();
                }
            });
            assert_eq!(writing, 0, "{count} files written and written back");
            let bound = widen(count * ScratchFile::HEAP_BYTES);
            assert!(heap <= bound, "{count} files: {heap} B, more than {bound}");
            // Many files hold most of the bound: it is no guess. The count of a closed
            // file stays until the next one is made, so fewer files show less; and only
            // Linux lists the files.
            if cfg!(target_os = "linux") && count == 200 {
                assert!(2 * heap >= bound, "{heap} B of {bound}");
            }
        }
    });
}
