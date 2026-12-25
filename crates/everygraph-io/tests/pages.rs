// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The page backend keeps freed blocks for reuse, inside the ledger of a root budget
//! (`everygraph_io::pages`). One test, so that no other test of the binary takes or
//! keeps blocks, or maps memory, meanwhile.
//!
//! Why safe code is not enough: the page backend is an `Allocator`, whose blocks are raw
//! pointers; writing and reading them, and `deallocate`, are `unsafe`.
//!
//! Miri test: `cargo +nightly miri test -p everygraph-io --test pages`.

#![cfg(unix)]
#![allow(unsafe_code)]

use std::alloc::Layout;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemoryKind, NodeArray, page_tables};
use everygraph_io::{KEPT_BLOCKS, LARGE_BLOCK, PAGES, kept_blocks};

const MIB: usize = 1 << 20;

fn layout(size: usize) -> Layout {
    Layout::from_size_align(size, 8).unwrap()
}

/// The size of a page.
fn page_size() -> usize {
    // SAFETY: `sysconf` takes an integer and returns one.
    usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap()
}

/// The process's virtual size (`VmSize` of `/proc/self/status`), in bytes.
fn virtual_size() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmSize:")).unwrap();
    let kib: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kib * 1024
}

#[test]
fn freed_blocks_are_reused_and_counted_by_the_root() {
    let pages = PAGES.allocator();
    // A freed block is kept, and the next request of its size gets it, zeroed when
    // asked: the same pages, no fresh faults.
    let first = pages.allocate(layout(MIB)).unwrap().cast::<u8>();
    // SAFETY: the block is 1 MiB, live, and used by no one else.
    unsafe { first.as_ptr().write_bytes(7, MIB) };
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(first, layout(MIB)) };
    assert_eq!(kept_blocks(), MIB as u64);
    let with_tables = MIB as u64 + page_tables(MIB as u64);
    assert_eq!(PAGES.kept(), with_tables, "a root counts its page tables");
    let again = pages.allocate_zeroed(layout(MIB)).unwrap().cast::<u8>();
    assert_eq!(again, first);
    assert_eq!(kept_blocks(), 0);
    // SAFETY: the block is 1 MiB and live.
    let bytes = unsafe { std::slice::from_raw_parts(again.as_ptr(), MIB) };
    assert!(bytes.iter().all(|&b| b == 0));
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(again, layout(MIB)) };

    // A smaller request takes the smallest kept block that holds it, cut to its size.
    // Miri unmaps only whole regions, so there a block is reused at its own length only
    // and the request maps fresh pages.
    let big = pages.allocate(layout(4 * MIB)).unwrap().cast::<u8>();
    // SAFETY: allocated above, not used again.
    unsafe { pages.deallocate(big, layout(4 * MIB)) };
    assert_eq!(kept_blocks(), 5 * MIB as u64);
    let cut = pages.allocate(layout(LARGE_BLOCK)).unwrap().cast::<u8>();
    if cfg!(miri) {
        assert_eq!(kept_blocks(), 5 * MIB as u64);
    } else {
        assert_eq!(
            cut, first,
            "the 1 MiB block is the smallest that holds 128 KiB"
        );
        assert_eq!(kept_blocks(), 4 * MIB as u64);
    }
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(cut, layout(LARGE_BLOCK)) };

    // A block of 2 MiB or more is reused too: it starts on a huge page.
    let before = kept_blocks();
    let again = pages.allocate(layout(4 * MIB)).unwrap().cast::<u8>();
    assert_eq!(again, big);
    assert_eq!(kept_blocks(), before - 4 * MIB as u64);
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(again, layout(4 * MIB)) };
    // Giving back unmaps the largest kept blocks first, and no more than it is asked.
    PAGES.give_back(4 * MIB as u64);
    assert_eq!(kept_blocks(), before - 4 * MIB as u64);

    // A mapped block grows and keeps its bytes on every Unix; where the kernel moves
    // maps (Linux), by moving its pages, leaving no block behind. A fresh block maps its
    // whole pages and no more: what aligns it on a huge page is unmapped.
    PAGES.give_back(u64::MAX);
    let small = pages.allocate(layout(MIB)).unwrap().cast::<u8>();
    // SAFETY: the block is 1 MiB, live, and used by no one else.
    unsafe { small.as_ptr().write_bytes(3, MIB) };
    // SAFETY: allocated above with this layout; on success only `grown` is used.
    let grown = unsafe { pages.grow(small, layout(MIB), layout(3 * MIB)) }.unwrap();
    // SAFETY: the grown block is 3 MiB and live; its first MiB was written above.
    let kept_bytes = unsafe { std::slice::from_raw_parts(grown.cast::<u8>().as_ptr(), MIB) };
    assert!(kept_bytes.iter().all(|&b| b == 3));
    if cfg!(target_os = "linux") && !cfg!(miri) {
        assert_eq!(kept_blocks(), 0, "a grown block leaves nothing behind");
    }
    // SAFETY: grown above to this layout, not used again.
    unsafe { pages.deallocate(grown.cast(), layout(3 * MIB)) };
    PAGES.give_back(u64::MAX);
    if cfg!(target_os = "linux") && !cfg!(miri) {
        let size = 5 * MIB + 4096;
        let before = virtual_size();
        let block = pages.allocate(layout(size)).unwrap();
        let whole = size.next_multiple_of(page_size()) as u64;
        assert_eq!(virtual_size() - before, whole, "whole pages, no more");
        // SAFETY: allocated above with this layout, not used again.
        unsafe { pages.deallocate(block.cast(), layout(size)) };
    }

    // No more than KEPT_BLOCKS are kept: the shelf, emptied, takes that many and unmaps
    // the rest.
    PAGES.give_back(u64::MAX);
    let blocks: Vec<_> = (0..KEPT_BLOCKS + 8)
        .map(|_| pages.allocate(layout(LARGE_BLOCK)).unwrap().cast::<u8>())
        .collect();
    for b in blocks {
        // SAFETY: allocated above with this layout, not used again.
        unsafe { pages.deallocate(b, layout(LARGE_BLOCK)) };
    }
    assert_eq!(kept_blocks(), (KEPT_BLOCKS * LARGE_BLOCK) as u64);

    // A root counts the kept blocks: a reservation that would take the ledger and the
    // kept blocks past its limit has blocks given back first.
    let kept = PAGES.kept();
    let limit = kept + 8 * MIB as u64;
    let root = Arc::new(Budget::new(limit).with_pages(PAGES));
    let memory = Memory::from(Arc::clone(&root));
    let held = memory
        .reserve("state", MemoryKind::Anonymous, 16 * MIB as u64)
        .unwrap();
    assert!(root.used() + PAGES.kept() <= limit);
    drop(held);
    // The containers draw on the kept blocks: an array as large as a kept block takes it.
    let ranks = NodeArray::try_from_fn(&memory, "ranks", LARGE_BLOCK / 4, |_| 0_u32).unwrap();
    assert!(ranks.as_slice().unwrap().iter().all(|&r| r == 0));
    drop(ranks);
    PAGES.give_back(u64::MAX);
    assert_eq!(kept_blocks(), 0);

    // Inside a call's claim too: a root of 10 MiB, a call that
    // claims 9; 4 MiB reserved, allocated, freed and released, then 8 MiB. The 4 MiB
    // block is kept when it is freed, and must be given back before the 8 MiB block is
    // mapped beside it.
    let root = Arc::new(Budget::new(10 * MIB as u64).with_pages(PAGES));
    let call = Arc::new(Budget::within(&root, 10 * MIB as u64, 9 * MIB as u64).unwrap());
    let memory = Memory::from(Arc::clone(&call));
    let held = memory
        .reserve("first", MemoryKind::Anonymous, 4 * MIB as u64)
        .unwrap();
    let block = pages.allocate(layout(4 * MIB)).unwrap().cast::<u8>();
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(block, layout(4 * MIB)) };
    drop(held);
    assert_eq!(kept_blocks(), 4 * MIB as u64);
    let held = memory
        .reserve("second", MemoryKind::Anonymous, 8 * MIB as u64)
        .unwrap();
    let block = pages.allocate(layout(8 * MIB)).unwrap().cast::<u8>();
    let live = 8 * MIB as u64;
    assert!(
        live + PAGES.kept() <= root.limit(),
        "{} B live and kept in a root of {} B",
        live + PAGES.kept(),
        root.limit()
    );
    // SAFETY: allocated above with this layout, not used again.
    unsafe { pages.deallocate(block, layout(8 * MIB)) };
    drop(held);
    PAGES.give_back(u64::MAX);
}
