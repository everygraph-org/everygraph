// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the compressed stream reads, counted at its `ByteSource`: a full scan reads the
//! data part about once, and a scan whose filter passes few nodes reads only their
//! records, at 1 and 4 threads and at the smallest and a larger window. The kernels on
//! it give the in-memory bits (`tests/oracle.rs`, `tests/all/kernels.rs`); here the
//! components do too, in one read, on lists of each kind.
//! Every operation reads what its entry counts: its passes times the data bytes.

#![forbid(unsafe_code)]
// Test graphs are small buffers outside the budget; casts cannot truncate.
#![allow(clippy::disallowed_methods, clippy::cast_possible_truncation)]

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{
    Budget, ByteSource, Memory, MemoryError, MemorySource, NodeArray, ReadError, ReadMode,
    ReadModes, par,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, Encoded, encode};
use everygraph_io::FileRange;
use everygraph_kernels::components::wcc;
use everygraph_kernels::edge_map::{
    Compressed, EdgeMap, Error, FRONTIER_GRAIN, Node, Settings, Source,
};
use everygraph_kernels::operation::{
    Call, Counts, Fact, KernelInput, Output, Pass, Representation, Times, Usage,
};
use everygraph_oracle::generators::{Decorations, Family, GraphSpec, generate};
use everygraph_oracle::graph::{Duplicates, SelfLoops, Semantics};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::tier;

use crate::support::{Lists, with_loops};

/// A data part in memory that counts the bytes read from it. It is read as a file is:
/// a stream reads it in windows, unless it is made [`in_memory`](Self::in_memory).
pub(crate) struct Counted {
    bytes: MemorySource<Vec<u8>>,
    read: AtomicU64,
    in_memory: bool,
}

impl Counted {
    pub(crate) fn new(data: &[u8]) -> Self {
        Self {
            bytes: MemorySource::new(data.to_vec()),
            read: AtomicU64::new(0),
            in_memory: false,
        }
    }

    /// As [`new`](Self::new), and it lends its bytes as one slice.
    fn in_memory(data: &[u8]) -> Self {
        Self {
            in_memory: true,
            ..Self::new(data)
        }
    }

    /// Bytes read since the last call.
    fn take(&self) -> u64 {
        self.read.swap(0, Relaxed)
    }
}

impl ByteSource for Counted {
    fn len(&self) -> u64 {
        self.bytes.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.read.fetch_add(buf.len() as u64, Relaxed);
        self.bytes.read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.in_memory.then(|| self.bytes.as_slice()).flatten()
    }
}

/// Whether `v` is in one of the small components: four nodes in every 256.
fn small(v: u32) -> bool {
    v % 256 < 4
}

/// A symmetric graph of `n` nodes: the small nodes in pairs (`v`, `v + 1`), the others
/// one component in which each draws 100 neighbours, so lists of about 200 entries.
fn components(n: u32) -> (Vec<u64>, Vec<u32>) {
    let mut s = SplitMix64::new(3);
    let mut pairs = Vec::new();
    for v in 0..n {
        if small(v) {
            if v % 2 == 0 && v + 1 < n {
                pairs.extend([(v, v + 1), (v + 1, v)]);
            }
            continue;
        }
        for _ in 0..100 {
            let u = (s.next_u64() % u64::from(n)) as u32;
            if u != v && !small(u) {
                pairs.extend([(v, u), (u, v)]);
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let mut offsets = vec![0_u64; n as usize + 1];
    for &(v, _) in &pairs {
        offsets[v as usize + 1] += 1;
    }
    for v in 0..n as usize {
        offsets[v + 1] += offsets[v];
    }
    (offsets, pairs.iter().map(|p| p.1).collect())
}

/// The data part of [`components`], and its index.
fn encoded(n: u32) -> (Vec<u8>, AdjacencyIndex) {
    let (offsets, targets) = components(n);
    let Encoded { index, data } = encode(&offsets, &targets).unwrap();
    (data, index)
}

/// Bytes the stream counts in one scan of `stream` whose filter is `pass`, at `threads`
/// threads: the bytes `data` was read, when it counts them.
fn scan_reads(
    stream: &Compressed<'_>,
    data: Option<&Counted>,
    threads: usize,
    pass: fn(u32) -> bool,
) -> u64 {
    let memory = Memory::unlimited();
    data.map(Counted::take);
    let before = stream.bytes_read();
    EdgeMap::with(stream, &memory, stream.settings(), |plan| {
        par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
            plan.scan(
                (),
                |v: Node<'_>| pass(v.get()),
                |(): &mut (), (), _, _, _| (),
            )
            .unwrap();
        })
        .unwrap();
    });
    let counted = stream.bytes_read() - before;
    if let Some(data) = data {
        assert_eq!(counted, data.take(), "the stream's count of what it read");
    }
    counted
}

/// The most bytes that a full scan of `stream`, of `size` bytes, reads on `threads` threads,
/// however they share its tasks: each page once; for each task after the first the page that the
/// one before ends in; and for each reader 6 pages, since its buffer, when it grows from 1 page to
/// 2, to 4 and to its usual size, reads again what it held of one batch of lists: at most 1, 2 and
/// 3 pages here. There are no more readers than tasks, and no more pages than those of the data. A
/// second read is above it, of the data and of a task alone, which has all of it or about 64 pages.
fn most_read(stream: &Compressed<'_>, size: usize, threads: usize) -> u64 {
    // Every task but the last has its entries or more.
    let tasks = stream.entries().div_ceil(stream.settings().chunk_entries);
    let size = size as u64;
    let again = (tasks - 1 + 6 * tasks.min(threads as u64)).min(size / 4096);
    let task = if tasks == 1 { size } else { 50 * 4096 };
    assert!(4096 * again < task, "{again} pages for {tasks} tasks");
    size + 4096 * again
}

/// One full scan reads the data part about once: the tail a window holds is moved, not
/// read again, and a task starts at most 4 KiB before its first record.
#[test]
fn a_full_scan_reads_the_data_part_about_once() {
    let (records, index) = encoded(20_000);
    let data = Counted::new(&records);
    let size = records.len();
    for window in [0, 64 << 10] {
        let stream = Compressed::streamed(&index, &data, window).unwrap();
        for threads in [1, 4] {
            let read = scan_reads(&stream, Some(&data), threads, |_| true);
            assert!(
                read >= size as u64 && read <= most_read(&stream, size, threads),
                "window {window}, {threads} threads: {read} B for {size} B"
            );
        }
    }
}

/// A filter that passes the small nodes, four in every 256, reads their records only:
/// at most 0.15 times the data part. With a full scan's read-ahead instead, a 64 KiB
/// window reads nearly all of it.
#[test]
fn a_sparse_filter_reads_only_the_records_of_the_nodes_that_pass() {
    let (records, index) = encoded(20_000);
    let data = Counted::new(&records);
    let size = records.len() as f64;
    for window in [0, 64 << 10] {
        let stream = Compressed::streamed(&index, &data, window).unwrap();
        for threads in [1, 4] {
            let read = scan_reads(&stream, Some(&data), threads, small) as f64;
            assert!(
                read > 0.0 && read <= 0.15 * size,
                "window {window}, {threads} threads: {read} B for {size} B"
            );
        }
    }
}

/// Components of a stream read the data once, and give the labels of the lists in memory
/// and of a search: on the lists of one direction, on symmetric lists with a giant component,
/// which end in it, and on symmetric lists of a forest, which has none. Kills a pass that
/// ends the lists of one direction, and a second read.
#[test]
fn components_read_each_list_once() {
    let n = 20_000;
    let giant = components(n);
    let keep = |(offsets, targets): &(Vec<u64>, Vec<u32>), kept: fn(u32, u32) -> bool| {
        let mut out = (vec![0_u64], Vec::new());
        for (v, w) in (0..n).zip(offsets.windows(2)) {
            let list = &targets[w[0] as usize..w[1] as usize];
            out.1.extend(list.iter().copied().filter(|&u| kept(v, u)));
            out.0.push(out.1.len() as u64);
        }
        out
    };
    // A star of 16 nodes on each multiple of 16.
    let forest = |v: u32, u: u32| v / 16 == u / 16 && (v % 16 == 0 || u % 16 == 0);
    let stars = |v: u32| (v / 16 * 16..(v / 16 * 16 + 16).min(n)).filter(move |&u| u != v);
    let near: Vec<Vec<u32>> = (0..n).map(|v| stars(v).collect()).collect();
    let all = (
        std::iter::once(0)
            .chain(near.iter().scan(0, |at, l| {
                *at += l.len() as u64;
                Some(*at)
            }))
            .collect(),
        near.concat(),
    );
    let graphs = [
        ("one direction", keep(&giant, |v, u| v > u), false),
        ("a giant component", giant, true),
        ("a forest", keep(&all, forest), true),
    ];
    let memory = Memory::unlimited();
    let run = |source: &Compressed<'_>, settings, threads, symmetric| -> Vec<u32> {
        EdgeMap::with(source, &memory, settings, |plan| {
            let labels = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
                wcc(&plan, &memory, symmetric).unwrap()
            });
            labels.unwrap().iter().map(|a| a.load(Relaxed)).collect()
        })
    };
    for (name, (offsets, targets), symmetric) in graphs {
        let arcs = (0..n).zip(offsets.windows(2)).flat_map(|(v, w)| {
            let list = &targets[w[0] as usize..w[1] as usize];
            list.iter().map(move |&u| (v, u))
        });
        let expected = smallest_of_each(n, arcs);
        let Encoded { index, data } = encode(&offsets, &targets).unwrap();
        let heap = Compressed::new(Adjacency::new(&index, &data).unwrap());
        let counted = Counted::new(&data);
        let stream = Compressed::streamed(&index, &counted, 0).unwrap();
        for threads in [1, 4] {
            let got = run(&heap, Settings::default(), threads, symmetric);
            assert_eq!(got, expected, "{name}, {threads} threads");
            counted.take();
            let got = run(&stream, stream.settings(), threads, symmetric);
            assert_eq!(got, expected, "{name}, {threads} threads, streamed");
            let (read, size) = (counted.take(), data.len());
            assert!(
                read >= size as u64 && read <= most_read(&stream, size, threads),
                "{name}, {threads} threads: {read} B for {size} B"
            );
        }
    }
}

/// The smallest node of the component of each of `n` nodes, by a search along `arcs` both
/// ways.
fn smallest_of_each(n: u32, arcs: impl Iterator<Item = (u32, u32)>) -> Vec<u32> {
    let mut near = vec![Vec::new(); n as usize];
    for (v, u) in arcs {
        near[v as usize].push(u);
        near[u as usize].push(v);
    }
    let mut label = vec![u32::MAX; n as usize];
    for root in 0..n {
        let mut open = vec![root];
        while let Some(v) = open.pop() {
            if label[v as usize] == u32::MAX {
                label[v as usize] = root;
                open.extend(&near[v as usize]);
            }
        }
    }
    label
}

/// The bytes of each pass of a scan are counted by the stream, and are the same in each
/// read mode: buffered and direct reads of a file, at a data part that starts after
/// other bytes, as in a graph file, and reads of a source in memory. On Linux the direct
/// stream reads around the page cache. At one thread: on more, the bytes a reader reads
/// again when its window grows depend on the schedule.
#[test]
#[allow(clippy::disallowed_types, reason = "the test's data part is a file")]
fn each_pass_reads_the_same_bytes_in_every_read_mode() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-read-modes");
    std::fs::create_dir_all(&dir).unwrap();
    for (n, window) in [(3_000, 0), (20_000, 0), (20_000, 64 << 10)] {
        let (records, index) = encoded(n);
        let path = dir.join(format!("data-{n}-{window}"));
        let mut file = vec![0xEE_u8; 8192];
        file.extend_from_slice(&records);
        std::fs::write(&path, &file).unwrap();
        let part = FileRange::new(
            &std::fs::File::open(&path).unwrap(),
            8192..file.len() as u64,
        )
        .unwrap();
        let counted = Counted::new(&records);
        let in_memory = Compressed::streamed(&index, &counted, window).unwrap();
        let passes = |stream: &Compressed<'_>, data| -> Vec<u64> {
            [small as fn(u32) -> bool, |_| true, |v| v % 3 == 0, |_| true]
                .into_iter()
                .map(|pass| scan_reads(stream, data, 1, pass))
                .collect()
        };
        let expected = passes(&in_memory, Some(&counted));
        for mode in [ReadMode::Buffered, ReadMode::Direct] {
            let (data, got) = part.stream(mode);
            assert_eq!(
                got == ReadMode::Direct,
                mode == ReadMode::Direct && cfg!(target_os = "linux")
            );
            let stream = Compressed::streamed(&index, data, window).unwrap();
            assert_eq!(
                passes(&stream, None),
                expected,
                "{mode}, {n} nodes, window {window}"
            );
        }
        std::fs::remove_file(path).unwrap();
    }
}

/// A stream whose bytes are in memory decodes them in place, as the compressed format in
/// memory does: the components are the same, and nothing is read through the source.
#[test]
fn a_stream_of_bytes_in_memory_reads_nothing() {
    let (records, index) = encoded(20_000);
    let memory = Memory::unlimited();
    let components = |source: &Compressed<'_>, settings| {
        EdgeMap::with(source, &memory, settings, |plan| {
            let labels = wcc(&plan, &memory, true).unwrap();
            labels.iter().map(|l| l.load(Relaxed)).collect::<Vec<u32>>()
        })
    };
    let heap = Compressed::new(Adjacency::new(&index, &records).unwrap());
    let data = Counted::in_memory(&records);
    let stream = Compressed::streamed(&index, &data, 0).unwrap();
    let expected = components(&heap, Settings::default());
    // The settings of a streamed plan.
    let settings = Compressed::settings_for(index.entries(), index.data_bytes(), 0);
    assert_eq!(components(&stream, settings), expected);
    assert_eq!(data.take(), 0);
    assert_eq!(stream.bytes_read(), 0);
}

/// A reader that reads one short list reserves about its record, not a window: frontier
/// kernels make as many readers as the schedule needs, so a window each would make a
/// run's peak depend on the schedule.
#[test]
fn a_reader_of_one_short_list_reserves_about_its_record() {
    let (records, index) = encoded(20_000);
    let data = Counted::new(&records);
    let stream = Compressed::streamed(&index, &data, 0).unwrap();
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(budget.clone());
    let mut reader = stream
        .reader(&memory, Settings::default().batch_entries, FRONTIER_GRAIN)
        .unwrap();
    let before = budget.used();
    // A node of the giant component: about 200 entries, a record of a few hundred bytes.
    let (_, list) = stream.list(&mut reader, 10).unwrap();
    assert!(list.len() > 100);
    let record = index.data_ranges(10..11)[0].clone();
    let held = budget.used() - before;
    // The record across two 4 KiB pages, the buffer's alignment and the decode batch.
    let bound = (record.end - record.start) + 4 * 4096 + 4 * list.len() as u64;
    assert!(
        held <= bound,
        "{held} B held for a record of {} B",
        record.end - record.start
    );
}

/// A scan task that ends partway into a window, then a task over several windows of
/// records shorter than the window: the reader's buffer grows, and it never holds the old
/// buffer beside the new one, so its reservations stay within
/// [`Compressed::reader_bytes`].
#[test]
fn a_growing_window_stays_within_reader_bytes() {
    let n = 20_000;
    let (records, index) = encoded(n);
    let data = Counted::new(&records);
    let (window, batch) = (64 << 10, 64);
    let stream = Compressed::streamed(&index, &data, window).unwrap();
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(budget.clone());
    let lists = (n.div_ceil(4096).next_power_of_two().clamp(64, 4096) as usize).max(FRONTIER_GRAIN);
    let mut reader = stream.reader(&memory, batch, lists).unwrap();
    let ends = |from: u32, bytes: u64| {
        (from..n)
            .find(|&v| {
                let records = index.data_ranges(from..v)[0].clone();
                records.end - records.start >= bytes
            })
            .unwrap()
    };
    let first = ends(0, window as u64 * 9 / 10);
    let second = ends(first, 4 * window as u64);
    for task in [0..first, first..second] {
        stream.begin_task(&mut reader, task.clone());
        stream
            .scan(&mut reader, task, |_| true, |_, _, _| ())
            .unwrap();
    }
    let longest = index.degrees(0..n).max().unwrap();
    let bound = Compressed::reader_bytes(
        n,
        index.entries(),
        index.data_bytes(),
        longest,
        window,
        batch,
    );
    assert!(
        budget.peak() <= bound,
        "{} B reserved, {bound} B bound",
        budget.peak()
    );
}

/// One reader that reads three hubs, each longer than the last, without going back to
/// the pool between them: it frees each grown buffer before it grows again, so its
/// reservations never pass [`Compressed::reader_bytes`].
#[test]
fn a_reader_never_holds_more_than_reader_bytes() {
    let n = 500_000_u32;
    let hubs = [300_000_u32, 350_000, 400_000];
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..n {
        let d = hubs.get(v as usize).copied().unwrap_or(0);
        targets.extend((0..d).map(|k| (v + 1 + k) % n));
        let at = offsets[v as usize] as usize;
        targets[at..].sort_unstable();
        offsets.push(targets.len() as u64);
    }
    let Encoded { index, data } = encode(&offsets, &targets).unwrap();
    let data = Counted::new(&data);
    let stream = Compressed::streamed(&index, &data, 0).unwrap();
    let batch = Settings::default().batch_entries;
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(budget.clone());
    // As a plan makes it: lists of a block or of a frontier run, whichever is more.
    let lists = (n.div_ceil(4096).next_power_of_two().clamp(64, 4096) as usize).max(FRONTIER_GRAIN);
    let mut reader = stream.reader(&memory, batch, lists).unwrap();
    for v in 0..3 {
        let (_, list) = stream.list(&mut reader, v).unwrap();
        assert_eq!(list.len(), hubs[v as usize] as usize);
    }
    let bound = Compressed::reader_bytes(n, index.entries(), index.data_bytes(), hubs[2], 0, batch);
    assert!(
        budget.peak() <= bound,
        "{} B reserved, {bound} B bound",
        budget.peak()
    );
}

/// The longest record there is, 5 GiB, is more than a 32-bit target addresses, and no test holds
/// it: the budget refuses the buffer of a reader that is asked for it, on every target.
#[test]
fn a_record_past_4_gib_is_refused_by_the_budget() {
    /// A data part that nothing reads.
    struct Unread(u64);

    impl ByteSource for Unread {
        fn len(&self) -> u64 {
            self.0
        }

        fn read_at(&self, _: u64, _: &mut [u8]) -> Result<(), ReadError> {
            unreachable!("the budget has no room for the record")
        }
    }

    let (degree, record) = (u64::from(u32::MAX), (5 << 30) - 1);
    // The index of one node (`docs/spec/eg-adjacency.md` § 3): the header, the line of the node,
    // whose one long list is in four units of the table, the last line, and the table.
    let version = 2;
    let index: Vec<u8> = [
        [u64::from_le_bytes(*b"EGADJIDX"), version, 1, degree],
        [record, 4, 0, 0],
        [record, 1 << 47, 0x80, 0],
        [0; 4],
        [record | 4 << 48, degree, 0, 0],
        [0; 4],
    ]
    .as_flattened()
    .iter()
    .chain(&[degree, record])
    .flat_map(|word| word.to_le_bytes())
    .collect();
    let index = AdjacencyIndex::parse(&index).unwrap();
    let data = Unread(record);
    let stream = Compressed::streamed(&index, &data, 0).unwrap();
    let memory = Memory::from(Arc::new(Budget::new(1 << 20)));
    let mut reader = stream.reader(&memory, 64, 1).unwrap();
    let refused = stream.list(&mut reader, 0).unwrap_err();
    assert!(
        matches!(&refused, Error::Memory(MemoryError::Budget(e)) if e.needed > record),
        "{refused}"
    );
}

/// One reader that reads lists one by one, each much shorter than the window. The first takes two
/// pages, and a later one of the same length lies on three: the buffer then doubles, to more than
/// the longest record needs, and what the reader holds stays within [`Source::list_bytes`].
#[test]
fn a_buffer_that_doubles_for_a_list_stays_within_list_bytes() {
    let (n, lists, degree) = (500_000_u32, 60_u32, 1_860_u32);
    // Gaps of 257: two bytes each, so that a record is near the most that its entries take.
    let targets: Vec<u32> = (0..lists)
        .flat_map(|v| (0..degree).map(move |k| v + k * 257))
        .collect();
    let offsets: Vec<u64> = (0..=n)
        .map(|v| u64::from(v.min(lists)) * u64::from(degree))
        .collect();
    let Encoded { index, data } = encode(&offsets, &targets).unwrap();
    let data = Counted::new(&data);
    let stream = Compressed::streamed(&index, &data, 64 << 10).unwrap();
    let budget = Arc::new(Budget::unlimited());
    let mut reader = stream.reader(&budget.clone().into(), 64, 1).unwrap();
    let held = budget.used();
    for v in 0..lists {
        let (_, list) = stream.list(&mut reader, v).unwrap();
        assert_eq!(list.len(), degree as usize);
    }
    let (most, bound) = (
        budget.peak() - held,
        stream.list_bytes(degree.into(), degree.into(), 64),
    );
    assert!(most <= bound, "{most} B reserved, {bound} B bound");
}

/// A line of the format holds the records of its long lists, then its short lists. A stream reads
/// the short lists of a few nodes, and not the record of 400 KB of another node between: one page
/// for them, and one for the records before, within [`Compressed::reader_bytes`]. Every range of
/// the nodes, and nodes here and there of them, give the lists of the graph.
#[test]
fn a_stream_reads_the_short_lists_of_a_line_without_the_records_between() {
    let n = 400_000_u32;
    let degree = |v: u32| match v {
        5 | 8 => 40,
        20 => 100_000,
        0..=47 => v % 4,
        _ => 0,
    };
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..n {
        targets.extend((0..degree(v)).map(|k| 4 * k + v % 3));
        offsets.push(targets.len() as u64);
    }
    let list = |v: u32| &targets[offsets[v as usize] as usize..offsets[v as usize + 1] as usize];
    let Encoded { index, data } = encode(&offsets, &targets).unwrap();
    let [records, apart] = index.data_ranges(0..10);
    assert!(apart.start - records.end > 100_000 && !records.is_empty());
    let data = Counted::new(&data);
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(budget.clone());
    let (window, batch) = (4096, 64);
    let stream = Compressed::streamed(&index, &data, window).unwrap();
    let mut read = Vec::new();
    for from in 0..48 {
        for to in from..=48 {
            let mut reader = stream.reader(&memory, batch, FRONTIER_GRAIN).unwrap();
            read.clear();
            let nodes: Vec<u32> = (from..to).collect();
            let keep = |v: u32, _, l: &[u32]| read.push((v, l.to_vec()));
            stream.lists(&mut reader, &nodes, keep).unwrap();
            assert!(read.iter().all(|(v, l)| l == list(*v)), "{from}..{to}");
            assert!(read.iter().map(|(v, _)| v).eq(&nodes));
            if !(from..to).contains(&20) {
                assert!(data.take() <= 4 * 4096, "{from}..{to}");
            }
            data.take();
        }
    }
    let mut reader = stream.reader(&memory, batch, FRONTIER_GRAIN).unwrap();
    let mut state = SplitMix64::new(5);
    for _ in 0..200 {
        let picked = state.next_u64() & state.next_u64();
        for scan in [false, true] {
            read.clear();
            let keep = |v: u32, _, l: &[u32]| read.push((v, l.to_vec()));
            let pass = |v: u32| picked >> v & 1 == 1;
            let nodes: Vec<u32> = (0..64).filter(|&v| pass(v)).collect();
            if scan {
                stream.begin_task(&mut reader, 0..64);
                stream.scan(&mut reader, 0..64, pass, keep).unwrap();
            } else {
                stream.lists(&mut reader, &nodes, keep).unwrap();
            }
            assert!(read.iter().all(|(v, l)| l == list(*v)), "{nodes:?}");
            assert!(read.iter().map(|(v, _)| v).eq(&nodes));
        }
    }
    let sizes = (n, index.entries(), index.data_bytes());
    let bound = Compressed::reader_bytes(sizes.0, sizes.1, sizes.2, 100_000, window, batch);
    // The readers were alive one at a time, and the last beside none.
    assert!(budget.peak() <= bound, "{} > {bound}", budget.peak());
}

/// Records the ranges advised with `WillNeed`.
struct Advised {
    bytes: MemorySource<Vec<u8>>,
    ranges: std::sync::Mutex<Vec<std::ops::Range<u64>>>,
}

impl ByteSource for Advised {
    fn len(&self) -> u64 {
        self.bytes.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.bytes.read_at(offset, buf)
    }

    fn advise(&self, range: std::ops::Range<u64>, hint: everygraph_core::AccessHint) {
        if hint == everygraph_core::AccessHint::WillNeed {
            self.ranges.lock().unwrap().push(range);
        }
    }
}

/// A frontier in any order (Leiden's fast mode visits blocks of nodes in a drawn order)
/// has every record advised: a record before the last one advised starts a range of its
/// own instead of being taken into it.
#[test]
fn prefetch_advises_every_record_of_a_frontier_in_any_order() {
    let (records, index) = encoded(20_000);
    let data = Advised {
        bytes: MemorySource::new(records.clone()),
        ranges: std::sync::Mutex::new(Vec::new()),
    };
    let stream = Compressed::streamed(&index, &data, 0).unwrap();
    let mut state = SplitMix64::new(3);
    let nodes: Vec<u32> = (0..2000)
        .map(|_| (state.next_u64() % 20_000) as u32)
        .collect();
    stream.prefetch(&nodes);
    let ranges = data.ranges.into_inner().unwrap();
    for &v in &nodes {
        let r = index.data_ranges(v..v + 1)[0].clone();
        let covered = r.is_empty() || ranges.iter().any(|a| a.start <= r.start && r.end <= a.end);
        assert!(covered, "the record of {v}, {r:?}, is not advised");
    }
}

/// A graph of `family`, its pairs collapsed and its loops kept.
fn graph(name: &str, family: Family, directed: bool) -> (String, Projection) {
    let spec = GraphSpec {
        name: name.into(),
        family,
        directed,
        decorations: Decorations::default(),
        semantics: Semantics {
            self_loops: SelfLoops::Keep,
            duplicates: Duplicates::Collapse,
        },
        seed: 7,
    };
    (spec.name.clone(), Projection::new(&generate(&spec)))
}

/// The bytes that one pass over a data part of `data` bytes reads at the most: the part,
/// and the pages around the records of each task, 8 KiB a task of 128 KiB of records or
/// more (`Compressed::settings` makes them of about 256 KiB).
fn pass_bytes(data: u64) -> u64 {
    data + (data / (128 << 10) + 1) * (8 << 10)
}

/// Every call of every operation whose counted passes are a number, on lists streamed in
/// 4 KiB windows at 4 threads, on graphs with a giant component (random, a road-like
/// grid, hubs; undirected, and directed with its in-lists) and without one (trees, small
/// cliques): it reads at most its most passes over each data part it reads (the out-lists
/// and the in-lists each on its own), and over the out-lists alone at least its fewest. A convergence pass reads as many times as the run's
/// `iterations`. A count that the structure sets (a search's levels, a peel's rounds)
/// states no bound to check here.
#[test]
fn every_operation_reads_its_counted_passes() {
    let tier = tier();
    let n = tier.pick(30_000, 120_000, 120_000);
    let side = tier.pick(300, 600, 600);
    let graphs = [
        graph("random", Family::Gnm { n, m: 5 * n }, false),
        graph("random directed", Family::Gnm { n, m: 5 * n }, true),
        graph(
            "grid",
            Family::Grid {
                rows: side,
                cols: side,
            },
            false,
        ),
        graph(
            "hubs",
            Family::PowerLaw {
                n,
                m: 7 * n,
                exponent_tenths: 21,
            },
            false,
        ),
        graph(
            "trees",
            Family::Union {
                parts: vec![Family::Tree { n: 20 }; n as usize / 5],
            },
            false,
        ),
        graph(
            "cliques",
            Family::Union {
                parts: vec![Family::Clique { n: 6 }; n as usize / 4],
            },
            false,
        ),
    ];
    let memory = Memory::unlimited();
    let mut checked = 0;
    for (name, p) in &graphs {
        let projection = Streamed::new(&with_loops(&p.undirected, p));
        let (out, inn) = (
            Streamed::new(&with_loops(&p.out, p)),
            Streamed::new(&with_loops(&p.inn, p)),
        );
        for entry in everygraph_kernels::operations() {
            for call in entry.variants(1) {
                let Ok(needs) = call.needs(p.directed) else {
                    continue;
                };
                let directed = p.directed && !needs.reads(Representation::Projection);
                let (out, inn) = if !directed {
                    (if p.directed { &projection } else { &out }, None)
                } else if needs.get(Representation::InLists) == Usage::Never {
                    (&out, None)
                } else {
                    (&out, Some(&inn))
                };
                let weighted = needs.reads(Representation::Events);
                let counts = Counts {
                    nodes: p.n,
                    entries: out.entries,
                    max_degree: out.max_degree,
                    directed,
                    in_lists: inn.is_some(),
                    weighted,
                    repeats: false,
                    workers: 4,
                };
                // What it reads: the builds of the representations its entry declares, then
                // its kernel.
                let builds = needs
                    .declared()
                    .iter()
                    .flat_map(|d| (d.work)(&counts).passes);
                let work = call.work(&counts);
                let passes: Vec<Pass> = builds.chain(work.passes().copied()).collect();
                let Times::Between(low, high) = Times::of(&passes) else {
                    continue;
                };
                let output = out.run(&call, inn, directed, weighted, &memory);
                let (read_out, data_out) = (out.counted.take(), out.counted.len());
                let (read_in, data_in) =
                    inn.map_or((0, 0), |i| (i.counted.take(), i.counted.len()));
                let fixed: u64 = passes
                    .iter()
                    .filter_map(|pass| match pass.times {
                        Times::Between(a, b) if a == b => Some(a),
                        _ => None,
                    })
                    .sum();
                let made = match output.facts.iter().find(|(f, _)| *f == "iterations") {
                    Some((_, Fact::Count(iterations))) => Some(fixed + iterations),
                    _ => (low == high).then_some(low),
                };
                let at = format!(
                    "{name}, {} {:?}: {read_out} B read of {data_out} B out, {read_in} B of {data_in} B in, made {made:?}",
                    call.name(),
                    call.parameters()
                );
                let (fewest, most) = made.map_or((low, high), |m| (m, m));
                assert!(
                    low <= fewest && most <= high,
                    "{at}, declared {low} to {high}"
                );
                assert!(read_out <= most * pass_bytes(data_out), "{at}: out");
                assert!(read_in <= most * pass_bytes(data_in), "{at}: in");
                if inn.is_none() {
                    assert!(read_out >= fewest * data_out, "{at}");
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 6 * 5, "{checked} calls checked");
}

/// Lists encoded, with the weight of each entry, and a source that counts the bytes read
/// from them.
struct Streamed {
    index: AdjacencyIndex,
    counted: Counted,
    weight: Vec<f64>,
    entries: u64,
    max_degree: u32,
}

impl Streamed {
    fn new(l: &Lists) -> Self {
        let e = encode(&l.offsets, &l.targets).unwrap();
        let degrees = l.offsets.windows(2).map(|w| (w[1] - w[0]) as u32);
        Self {
            index: e.index,
            counted: Counted::new(&e.data),
            weight: l.weight.clone(),
            entries: l.targets.len() as u64,
            max_degree: degrees.max().unwrap_or(0),
        }
    }

    fn stream(&self) -> Compressed<'_> {
        Compressed::streamed(&self.index, &self.counted, 4096).unwrap()
    }

    fn weights(&self, memory: &Memory) -> NodeArray<f64> {
        NodeArray::try_from_fn(memory, "test", self.weight.len(), |e| self.weight[e]).unwrap()
    }

    /// `call` on these lists, and on `inn` as their in-lists, streamed in 4 KiB windows
    /// at 4 threads, with the weight of each entry when it is `weighted`.
    fn run(
        &self,
        call: &Call,
        inn: Option<&Self>,
        directed: bool,
        weighted: bool,
        memory: &Memory,
    ) -> Output {
        let w = weighted.then(|| (self.weights(memory), inn.map(|i| i.weights(memory))));
        let weights = w
            .as_ref()
            .map_or([None, None], |(o, i)| [Some(o), i.as_ref()]);
        let out = self.stream();
        let settings = out.settings();
        let threads = NonZeroUsize::new(4).unwrap();
        par::with_threads(threads, || match inn.map(Self::stream) {
            Some(inn) => EdgeMap::with_pair(&out, &inn, memory, settings, |o, i| {
                let lanes = KernelInput {
                    inn: Some(&i),
                    ..KernelInput::out(&o, directed)
                        .with_settings(settings)
                        .weighted(weights)
                };
                call.run(&lanes, memory)
            })
            .unwrap(),
            None => EdgeMap::with(&out, memory, settings, |o| {
                let lanes = KernelInput::out(&o, directed)
                    .with_settings(settings)
                    .weighted(weights);
                call.run(&lanes, memory)
            }),
        })
        .unwrap()
        .unwrap()
    }
}
