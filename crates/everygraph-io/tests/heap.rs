// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `Heap` as the global allocator of a process of its own (this test binary): what it
//! counts beyond the ledger, the bytes of blocks resized across the size from which they
//! are mapped, and what the process holds after large blocks are freed. One test, so
//! that no other test of the binary allocates meanwhile.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code sizes its buffers directly"
)]

use std::sync::{Arc, Barrier};

use everygraph_core::{Budget, Memory, MemoryAccountant, MemoryKind, untracked};
use everygraph_io::table::{Format, TableWriter, Type, Values};
use everygraph_io::{Heap, LARGE_BLOCK, PAGES};
use everygraph_oracle::rng::SplitMix64;

#[global_allocator]
static HEAP: Heap = Heap;

const MIB: usize = 1 << 20;

/// The most the count may be off: [`LARGE_BLOCK`] for each thread that may hold an
/// uncounted part (the workers, the thread that starts them, this one and the
/// harness's), and a few blocks of the harness.
fn slack(threads: usize) -> u64 {
    u64::try_from((threads + 3) * LARGE_BLOCK + 64 * 1024).unwrap()
}

/// A block of `MIB` bytes, mapped: the count is exact for it, and it makes the
/// allocator report.
fn probe() -> Vec<u8> {
    std::hint::black_box(vec![1_u8; MIB])
}

/// What a fresh measure sees while one mapped block of `MIB` bytes is held: the bytes
/// allocated now beyond the ledger, plus `MIB`. Only while no other measure lives:
/// measures that overlap share one window, and this would read its peak. Without
/// `mremap` (macOS) a resized block and its copy are both held for a moment, so that
/// peak passes the bytes held at the end. 0 when the ledger holds more than the heap.
fn now() -> u64 {
    let measure = untracked::Measure::start();
    let block = probe();
    let seen = measure.peak().expect("Heap counts");
    drop(block);
    seen.saturating_sub(u64::try_from(MIB).unwrap())
}

/// Blocks of random sizes on both sides of [`LARGE_BLOCK`], each filled with its own
/// value, made, grown, shrunk and checked by `threads` threads at once.
fn churn(seed: u64, threads: usize, held: &Barrier, freed: &Barrier) -> u64 {
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                s.spawn(move || {
                    let mut rng = SplitMix64::new(seed ^ (t as u64) << 32);
                    let mut blocks: Vec<Vec<u8>> = Vec::new();
                    for k in 0..48 {
                        let len = match rng.below(4) {
                            0 => rng.below(4096),
                            1 => rng.below(LARGE_BLOCK as u64 * 2),
                            2 => LARGE_BLOCK as u64 - 2 + rng.below(4),
                            _ => rng.below(3 * MIB as u64),
                        };
                        let value = u8::try_from(k % 251).unwrap();
                        let mut block = vec![value; usize::try_from(len).unwrap()];
                        // Grown or shrunk, the bytes stay.
                        match rng.below(3) {
                            0 => block.resize(block.len() * 2 + 1, value),
                            1 => {
                                block.truncate(block.len() / 3);
                                block.shrink_to_fit();
                            }
                            _ => {}
                        }
                        assert!(block.iter().all(|&b| b == value), "{len} bytes");
                        blocks.push(block);
                    }
                    // A mapped block holds whole pages, as `PAGES` rounds its blocks, and
                    // so does a slot of a slab, from a page on.
                    let rounding = PAGES.rounding();
                    let bytes: u64 = blocks
                        .iter()
                        .map(|b| match b.capacity() as u64 {
                            small if small < rounding.page => small,
                            whole => whole.next_multiple_of(rounding.page),
                        })
                        .sum();
                    held.wait();
                    freed.wait();
                    drop(blocks);
                    bytes
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).sum()
    })
}

#[test]
fn the_heap_counts_its_blocks_and_gives_large_ones_back() {
    let threads = 8;
    let base = now();

    // Blocks made on many threads are counted, within the slack, while they are held,
    // and no longer once they are freed.
    for seed in 0..3 {
        let held = Arc::new(Barrier::new(threads + 1));
        let freed = Arc::new(Barrier::new(threads + 1));
        let (h, f) = (Arc::clone(&held), Arc::clone(&freed));
        let worker = std::thread::spawn(move || churn(seed, threads, &h, &f));
        held.wait();
        let seen = now();
        // A measure that spans the frees keeps its largest figure: one allocation while
        // the blocks are held, then only frees.
        let measure = untracked::Measure::start();
        drop(probe());
        freed.wait();
        let bytes = worker.join().unwrap();
        let peak = measure.peak().unwrap();
        drop(measure);
        let expected = base + bytes;
        assert!(
            seen.abs_diff(expected) <= slack(threads),
            "seed {seed}: {seen} counted, {expected} held"
        );
        assert!(
            peak + slack(threads) >= expected,
            "seed {seed}: peak {peak}"
        );
        let after = now();
        assert!(
            after.abs_diff(base) <= slack(threads),
            "seed {seed}: {after} after, {base} before"
        );
    }

    // What a root ledger holds is not counted beyond it: blocks from the heap and from
    // the page backend, reserved first. The blocks the page backend keeps after a free
    // are left out, as the root counts them itself.
    let root = Arc::new(Budget::new(1 << 30).with_pages(PAGES));
    let reserved = 24 * MIB;
    root.try_reserve("blocks", MemoryKind::Anonymous, reserved as u64)
        .unwrap();
    let heap_part = vec![3_u8; 16 * MIB];
    let mut pages_part: Vec<u8, _> = Vec::with_capacity_in(8 * MIB, PAGES.allocator());
    pages_part.resize(8 * MIB, 4);
    let seen = now();
    assert!(
        seen.abs_diff(base) <= slack(1),
        "{seen} beyond, {base} before"
    );
    drop((heap_part, pages_part));
    root.release("blocks", MemoryKind::Anonymous, reserved as u64);
    let after = now();
    assert!(
        after.abs_diff(base) <= slack(1),
        "{after} after, {base} before"
    );
    // A kept block given out again is counted when it is taken.
    let measure = untracked::Measure::start();
    let again: Vec<u8, _> = Vec::with_capacity_in(8 * MIB, PAGES.allocator());
    let seen = measure.peak().unwrap();
    let expected = base + (8 << 20);
    assert!(
        seen.abs_diff(expected) <= slack(1),
        "{seen} beyond, {expected} held"
    );
    drop((again, measure));

    // A call's claim on the root is not counted as reserved: what the call reserves
    // is. Here the call holds 8 MiB more than it reserved.
    let call = Budget::within(&root, 1 << 30, 32 << 20).unwrap();
    call.try_reserve("part", MemoryKind::Anonymous, 8 << 20)
        .unwrap();
    let block = vec![5_u8; 16 * MIB];
    let seen = now();
    let expected = base + (8 << 20);
    assert!(
        seen.abs_diff(expected) <= slack(1),
        "{seen} beyond, {expected} held beyond"
    );
    drop(block);
    call.release("part", MemoryKind::Anonymous, 8 << 20);
    drop(call);

    // A table's batch reserves a bound of its copy as Arrow columns and of their
    // encoding before it makes them, and a Parquet writer's row groups' metadata stays
    // reserved: in every format, a write holds no heap beyond the ledger, at row counts
    // on both sides of a power of two, with short, URL-long and 4,000-byte text, values
    // repeated and then new; and over thousands of row groups the heap beyond the
    // ledger is flat.
    let memory = Memory::from(Arc::clone(&root));
    for (rows, long) in [
        (16_385, 8),
        (20_001, 8),
        (38_884, 40),
        (40_000, 8),
        (1 << 17, 8),
    ] {
        table_batches_are_reserved(&memory, rows, 2, long, 0);
    }
    table_batches_are_reserved(&memory, 2000, 3, 4000, 0);
    table_batches_are_reserved(&memory, 1 << 14, 32, 8, 16);
    table_batches_are_reserved(&memory, 997, 3000, 40, 0);
    export_batches_are_reserved(&memory);
    a_parquet_batch_takes_what_it_reserves();

    // Freed large blocks go back to the system, also once a large block was freed:
    // glibc alone raises its mmap threshold to that block's size, and its heap then
    // keeps the later blocks (`docs/FINDINGS.md`, "Memory and native I/O").
    #[cfg(target_os = "linux")]
    {
        drop(std::hint::black_box(vec![1_u8; 8 * MIB]));
        let before = rss_anon();
        let blocks: Vec<Vec<u8>> = (0..32).map(|_| vec![1_u8; MIB]).collect();
        // A block after them, still held, so that a heap could not shrink past them.
        let later = std::hint::black_box(vec![1_u8; 512 << 10]);
        drop(std::hint::black_box(blocks));
        let kept = rss_anon().saturating_sub(before);
        drop(later);
        assert!(kept < 8 << 20, "{kept} bytes kept of 32 MiB freed");

        for threads in [1, 2, 4, 8, 16] {
            freed_buffers_go_back(threads);
        }
    }
}

/// What a build does on `threads` threads: each fills buffers of 16 to 64 KiB that the
/// ledger holds, with a small block after each that lives on, and frees three in four
/// of the buffers, so that the slabs that hold them stay in use; then the next stage
/// holds as many bytes as were freed in one block. The process's anonymous memory never
/// passes what it was before by more than the ledger's peak and the fixed part of the
/// reserve: what the ledger gave back, the system has back. The sources of truth are the
/// kernel's count (`RssAnon`) and the ledger. glibc alone keeps every freed buffer below
/// the small block after it.
#[cfg(target_os = "linux")]
fn freed_buffers_go_back(threads: usize) {
    const BUFFERS: usize = 800;
    let root = Arc::new(Budget::new(1 << 40));
    let memory = Memory::from(Arc::clone(&root));
    let before = rss_anon();
    let held = Barrier::new(threads + 1);
    let freed = Barrier::new(threads + 1);
    let (filled, pins) = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut pins = Vec::with_capacity(BUFFERS);
                    let buffers: Vec<_> = (0..BUFFERS)
                        .map(|k| {
                            let len = [16, 24, 40, 64][k % 4] << 10;
                            let reserved = memory
                                .reserve("buffers", MemoryKind::Anonymous, len as u64)
                                .unwrap();
                            let buffer = std::hint::black_box(vec![1_u8; len]);
                            pins.push(std::hint::black_box(Box::new([1_u8; 64])));
                            (buffer, reserved)
                        })
                        .collect();
                    held.wait();
                    freed.wait();
                    let kept: Vec<_> = buffers
                        .into_iter()
                        .enumerate()
                        .filter_map(|(k, buffer)| (k % 16 < 4).then_some(buffer))
                        .collect();
                    (pins, kept)
                })
            })
            .collect();
        held.wait();
        let filled = rss_anon();
        freed.wait();
        let pins: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        (filled, pins)
    });
    let bytes = root.peak() - root.used();
    let reserved = memory
        .reserve("next stage", MemoryKind::Anonymous, bytes)
        .unwrap();
    let next = std::hint::black_box(vec![1_u8; usize::try_from(bytes).unwrap()]);
    let peak = filled.max(rss_anon()).saturating_sub(before);
    drop((next, reserved, pins));
    let allowed =
        root.peak() + everygraph_core::reserve(threads, everygraph_core::FileBytes::NONE, 0);
    assert!(
        peak <= allowed,
        "{threads} threads: {peak} bytes of anonymous memory above the start, {} beyond \
         the ledger's peak of {} and the reserve",
        peak - allowed,
        root.peak()
    );
}

/// Writes `batches` batches of `rows` rows of every type of column, nullable or not,
/// with text of `long` bytes: in the first `repeated` batches two values alternate, in
/// the others each value is new. In every format up to 4 batches, in Parquet alone past
/// that. Checks that no write holds heap beyond the ledger, and that between batches what
/// is beyond it does not grow, within [`slack`].
fn table_batches_are_reserved(
    memory: &Memory,
    rows: u32,
    batches: u32,
    long: usize,
    repeated: u32,
) {
    let columns = [
        ("t", Type::Text(true)),
        ("i", Type::I64(true)),
        ("u", Type::U64(true)),
        ("k", Type::U32(true)),
        ("n", Type::U32(false)),
        ("x", Type::F64(false)),
        ("y", Type::F32(false)),
        ("b", Type::Bool(true)),
    ];
    let formats: &[Format] = match batches {
        ..=4 => &[Format::Parquet, Format::Arrow, Format::Csv],
        _ => &[Format::Parquet],
    };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    for &format in formats {
        let path = dir.join(format!("heap-table-{}-{format:?}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut table = TableWriter::create(file, format, &columns, &[], memory).unwrap();
        let mut first = None;
        for b in 0..batches {
            let value = |i: u32| if b < repeated { i % 2 } else { b * rows + i };
            let text: Vec<Option<String>> = (0..rows)
                .map(|i| (i % 7 != 0).then(|| format!("{:0>long$}", value(i))))
                .collect();
            let signed: Vec<Option<i64>> = (0..rows)
                .map(|i| (i % 3 != 0).then_some(-i64::from(value(i))))
                .collect();
            let unsigned: Vec<Option<u64>> =
                (0..rows).map(|i| Some(u64::from(value(i) / 64))).collect();
            let ids: Vec<_> = (0..rows).map(|i| Some(value(i))).collect();
            let few: Vec<_> = (0..rows).map(|i| (i % 5 != 0).then(|| value(i))).collect();
            let reals: Vec<_> = (0..rows)
                .map(|i| Some(f64::from(value(i)) * 0.37))
                .collect();
            let small: Vec<_> = (0..rows).map(|i| Some((value(i) % 100) as f32)).collect();
            let flags: Vec<_> = (0..rows)
                .map(|i| (i % 5 != 0).then_some(i % 3 == 0))
                .collect();
            let batch = [
                Values::Text(&text),
                Values::I64(&signed),
                Values::U64(&unsigned),
                Values::U32(&few),
                Values::U32(&ids),
                Values::F64(&reals),
                Values::F32(&small),
                Values::Bool(&flags),
            ];
            let before = now();
            let first = *first.get_or_insert(before);
            assert!(
                before <= first + slack(1),
                "{format:?}, batch {b}: {before} beyond the ledger, {first} at the first"
            );
            let measure = untracked::Measure::start();
            table.write(&batch).unwrap();
            let peak = measure.peak().unwrap();
            drop(measure);
            assert!(
                peak <= before + slack(1),
                "{format:?}, batch {b} of {rows} rows of {long} bytes: {peak} beyond the \
                 ledger, {before} before"
            );
        }
        table.finish().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

/// An export's table: two columns of 32-bit values, 6 batches of 2^16 values not seen
/// before, in Parquet: no write holds heap beyond the ledger, within [`slack`]. Its
/// dictionaries grow at each batch, so a reservation that leaves out a batch's copy or
/// its pages falls short.
fn export_batches_are_reserved(memory: &Memory) {
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("heap-export-{}", std::process::id()));
    let columns = [("source", Type::U32(false)), ("target", Type::U32(false))];
    let file = std::fs::File::create(&path).unwrap();
    let mut table = TableWriter::create(file, Format::Parquet, &columns, &[], memory).unwrap();
    let rows = 1_u32 << 16;
    for b in 0..6 {
        let sources: Vec<_> = (0..rows).map(|i| Some(b * rows + i)).collect();
        let targets: Vec<_> = sources
            .iter()
            .map(|v| v.map(|v| v.wrapping_mul(2_654_435_761)))
            .collect();
        let before = now();
        let measure = untracked::Measure::start();
        table
            .write(&[Values::U32(&sources), Values::U32(&targets)])
            .unwrap();
        let peak = measure.peak().unwrap();
        drop(measure);
        assert!(
            peak <= before + slack(1),
            "batch {b}: {peak} beyond the ledger, {before} before"
        );
    }
    table.finish().unwrap();
    std::fs::remove_file(path).unwrap();
}

/// A batch of one column, `rows` rows of the type `ty`, and its bytes of text: each value is
/// new, or one of `among`.
struct Column {
    ty: Type,
    text: Vec<Option<String>>,
    wide: Vec<Option<u64>>,
    narrow: Vec<Option<u32>>,
    reals: Vec<Option<f64>>,
    flags: Vec<Option<bool>>,
}

impl Column {
    fn new(ty: Type, rows: u32, long: usize, among: u32) -> Self {
        // No value repeats its neighbour's bits.
        let value = |i: u32| (i % among).wrapping_mul(2_654_435_761);
        let nullable = !matches!(ty, Type::U32(false) | Type::F64(false) | Type::Bool(false));
        let valid = |i: u32| !nullable || i % 64 != 0;
        let of = |is: bool| 0..if is { rows } else { 0 };
        Self {
            ty,
            text: of(matches!(ty, Type::Text(_)))
                .map(|i| valid(i).then(|| format!("{:0>long$}", value(i))))
                .collect(),
            wide: of(matches!(ty, Type::U64(_)))
                .map(|i| valid(i).then(|| u64::from(value(i)) << 20))
                .collect(),
            narrow: of(matches!(ty, Type::U32(_)))
                .map(|i| valid(i).then(|| value(i)))
                .collect(),
            reals: of(matches!(ty, Type::F64(_)))
                .map(|i| valid(i).then(|| f64::from(value(i)) * 0.37))
                .collect(),
            flags: of(matches!(ty, Type::Bool(_)))
                .map(|i| valid(i).then(|| value(i) % 3 == 0))
                .collect(),
        }
    }

    fn values(&self) -> Values<'_> {
        match self.ty {
            Type::Text(_) => Values::Text(&self.text),
            Type::U64(_) => Values::U64(&self.wide),
            Type::U32(_) => Values::U32(&self.narrow),
            Type::Bool(_) => Values::Bool(&self.flags),
            _ => Values::F64(&self.reals),
        }
    }
}

/// A Parquet batch takes the heap that it reserves, and not much less: every value of its
/// columns distinct, one column or two, on both sides of the sizes where its hash table and its
/// keys double, its dictionary is full, and the buffer of its last page is. The reservation is
/// at most `percent` of the heap: more for text, for what doubles is reserved at the most that
/// it can grow to, and a page beside, for a system that copies a block to resize it. Where most
/// values repeat it stays enough.
fn a_parquet_batch_takes_what_it_reserves() {
    // Heap outside the ledger, so that what the batch does not take of its own is seen.
    let ballast = std::hint::black_box(vec![1_u8; 64 * MIB]);
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("heap-batch-{}", std::process::id()));
    for (ty, rows, long, percent) in [
        (Type::U32(false), 1 << 14, 0, 105),
        (Type::U32(false), 1 << 16, 0, 103),
        (Type::U32(true), 1 << 18, 0, 103),
        (Type::U64(true), 57_000, 0, 112),
        (Type::U64(true), 1 << 16, 0, 103),
        (Type::F64(false), 1 << 16, 0, 103),
        (Type::F64(false), 101 * 10_240, 0, 103),
        (Type::Bool(false), 1 << 14, 0, 110),
        (Type::Bool(true), 101 * 10_240, 0, 103),
        (Type::Text(true), 17_000, 40, 130),
        (Type::Text(true), 4 * 17_408, 58, 110),
        (Type::Text(true), 1 << 16, 100, 124),
        (Type::Text(true), 1 << 14, 1000, 122),
    ] {
        for (columns, among) in [(1, u32::MAX), (2, u32::MAX), (2, 1000)] {
            let column = Column::new(ty, rows, long, among);
            let budget = Arc::new(Budget::new(u64::MAX));
            let memory = Memory::from(Arc::clone(&budget));
            let file = std::fs::File::create(&path).unwrap();
            let names = &[("a", ty), ("b", ty)][..columns];
            let mut table =
                TableWriter::create(file, Format::Parquet, names, &[], &memory).unwrap();
            let (before, held) = (now(), budget.used());
            let measure = untracked::Measure::start();
            table.write(&[column.values(); 2][..columns]).unwrap();
            let peak = measure.peak().unwrap();
            drop(measure);
            table.finish().unwrap();
            let reserved = budget.peak() - held;
            let heap = (reserved + peak).checked_sub(before).unwrap();
            let what = format!("{columns} of {rows} {ty:?}, {long}: {heap} of heap, {reserved}");
            assert!(heap <= reserved + LARGE_BLOCK as u64, "{what}");
            let about =
                among < u32::MAX || 100 * reserved <= percent * heap + 100 * LARGE_BLOCK as u64;
            assert!(about, "{what}");
        }
    }
    std::fs::remove_file(path).unwrap();
    drop(ballast);
}

/// `RssAnon` of this process, in bytes.
#[cfg(target_os = "linux")]
fn rss_anon() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status");
    status
        .lines()
        .find_map(|l| l.strip_prefix("RssAnon:"))
        .and_then(|v| v.trim().strip_suffix("kB"))
        .and_then(|kib| kib.trim().parse::<u64>().ok())
        .expect("RssAnon")
        << 10
}
