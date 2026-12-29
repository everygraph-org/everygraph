// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of `verify`: every single-bit flip of a graph file is found, and so
//! is every structural fault that the hashes cannot see because the writer hashed it.
//!
//! Not run under Miri: they hash and decode a file tens of thousands of times.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{
    Budget, ByteSink, ByteSource, Memory, MemorySource, ReadError, WriteError, par,
};
use everygraph_format::adjacency::encode_events;
use everygraph_format::adjacency::{
    AdjacencyStats, DegreeProfile, InListsCounter, ListCounts, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
    encode,
};
use everygraph_format::container::{Container, Kind, MAX_TOC_BYTES, Provenance, Writer};
use everygraph_format::verify::{Depth, Problem, Report, verify};
use proptest::prelude::*;

use crate::support;

use support::{Counting, Failing, Unmapped, add_with_events, csr, seal, streamed};

type Mem = MemorySource<Vec<u8>>;

/// The provenance an ingest would write for an adjacency.
fn built_with(params: &[(&str, &str)]) -> Provenance {
    Provenance {
        engine: "everygraph test".into(),
        operation: "ingest".into(),
        parameters: params
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        ..Provenance::default()
    }
}

/// Adds adjacency `name` holding `lists`, made as `provenance` says.
fn add_adjacency(w: &mut Writer<Mem>, name: &str, lists: &[Vec<u32>], provenance: Option<&str>) {
    let (offsets, targets) = csr(lists);
    let e = encode(&offsets, &targets).unwrap();
    let index = format!("{name}.index");
    w.add_section(
        &index,
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        provenance,
    )
    .unwrap();
    w.add_section(
        &format!("{name}.data"),
        Kind::ADJACENCY_DATA,
        &e.data,
        provenance,
    )
    .unwrap();
}

/// A file holding one adjacency, `adjacency.out`, declared with `params`.
fn graph(lists: &[Vec<u32>], params: &[(&str, &str)]) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    add_adjacency(&mut w, "adjacency.out", lists, None);
    seal(&mut w, "provenance/ingest", built_with(params));
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// The triangle 0–1–2 with a pendant node 3, undirected, without loops.
fn triangle() -> Vec<Vec<u32>> {
    vec![vec![1, 2, 3], vec![0, 2], vec![0, 1], vec![0]]
}

const UNDIRECTED: &[(&str, &str)] = &[("directed", "false"), ("self_loops", "drop")];

fn check(file: &[u8], depth: Depth) -> Report {
    verify(&MemorySource::new(file), depth, &Memory::unlimited()).unwrap()
}

/// The problems a deep check finds, the same whether the file is mapped or read.
fn problems(file: &[u8]) -> Vec<Problem> {
    let report = check(file, Depth::Deep);
    assert_eq!(
        verify(
            &Unmapped(MemorySource::new(file)),
            Depth::Deep,
            &Memory::unlimited()
        )
        .unwrap(),
        report
    );
    report.problems
}

#[test]
fn a_sound_file_is_intact_where_every_byte_was_read() {
    let file = graph(&triangle(), UNDIRECTED);
    for (depth, intact, read) in [
        (Depth::Quick, None, 1),
        (Depth::Bytes, Some(true), 3),
        (Depth::Deep, Some(true), 3),
    ] {
        let report = check(&file, depth);
        assert_eq!(report.intact(), intact, "{depth:?}: {:?}", report.problems);
        assert_eq!(report.is_intact(), intact.is_some());
        assert_eq!(report.generation, Some(1));
        assert_eq!((report.sections, report.sections_read), (3, read));
        assert!(report.unchecked.is_empty(), "{:?}", report.unchecked);
        // The second header block of a file of one commit is all zero: no note.
        assert!(report.notes.is_empty(), "{depth:?}: {:?}", report.notes);
        let bytes: u64 = Container::open(MemorySource::new(&file[..]))
            .unwrap()
            .entries()
            .iter()
            .map(|e| e.len)
            .sum();
        assert_eq!(report.bytes_read + report.bytes_unread, bytes);
        assert_eq!(report.bytes_unread > 0, intact.is_none());
        assert_eq!(report.reclaimable_bytes, 0);
    }
    let deep = check(&file, Depth::Deep);
    assert_eq!(deep.adjacencies.len(), 1);
    assert_eq!(
        (deep.adjacencies[0].nodes, deep.adjacencies[0].entries),
        (4, 8)
    );
}

/// Flips every bit of `file` in turn and returns the bits whose report at `depth` `expected`
/// rejects.
#[expect(
    clippy::disallowed_methods,
    reason = "a test may use threads; the crate's code goes through par, sequential here"
)]
fn flips(
    file: &[u8],
    depth: Depth,
    expected: impl Fn(usize, &Report) -> bool + Sync,
) -> Vec<usize> {
    let bits = file.len() * 8;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let expected = &expected;
                scope.spawn(move || {
                    let mut damaged = file.to_vec();
                    let mut missed = Vec::new();
                    for bit in (t..bits).step_by(threads) {
                        damaged[bit / 8] ^= 1 << (bit % 8);
                        if !expected(bit, &check(&damaged, depth)) {
                            missed.push(bit);
                        }
                        damaged[bit / 8] ^= 1 << (bit % 8);
                    }
                    missed
                })
            })
            .collect();
        let mut missed: Vec<usize> = workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect();
        missed.sort_unstable();
        missed
    })
}

/// Bits of the 128 used bytes of header block `b`.
fn head(b: usize) -> std::ops::Range<usize> {
    b * 4096 * 8..(b * 4096 + 128) * 8
}

/// Acceptance: "every single-bit flip injected into a test file is detected". The file
/// is written once, so every byte belongs to a header block, a section, the table of
/// contents or their padding, and each must be checked. A flip in the used bytes of
/// header block 1, which the file does not read from, cannot be told from a commit cut
/// short: it is a note; every other flip is a problem. Neither file is intact.
#[test]
fn every_single_bit_flip_is_detected() {
    let file = graph(&triangle(), UNDIRECTED);
    assert!(check(&file, Depth::Deep).is_intact());
    let missed = flips(&file, Depth::Deep, |bit, report| {
        let noted = usize::from(head(1).contains(&bit));
        report.intact() == Some(false)
            && (report.problems.is_empty(), report.notes.len()) == (noted == 1, noted)
    });
    assert!(
        missed.is_empty(),
        "{} flips missed: {missed:?}",
        missed.len()
    );
}

/// The same on a file of two commits, at each depth: whatever loses the newest one, no check says
/// that the file is intact. A flip in the newest header block (block 1) makes the file read as
/// generation 1: it cannot be told from a second commit cut short while its header block was
/// written, so it is a note, and generation 2, whose table of contents is whole, is named as lost.
/// A flip in the newest table of contents makes the file read as generation 1
/// too, with generation 2 named as lost. A flip in the table of generation 1, which no reader of
/// generation 2 reads, changes nothing.
#[test]
fn every_single_bit_flip_of_a_file_of_two_commits_is_detected_or_harmless() {
    let mut w = Writer::update(Mem::new(graph(&triangle(), UNDIRECTED))).unwrap();
    let old_end = w.sink().len();
    w.add_section("results/x", Kind::PRIVATE, b"a result", None)
        .unwrap();
    w.commit().unwrap();
    let file = w.into_sink().into_inner();
    let toc_len = |block: usize| {
        let at = block * 4096 + 56;
        usize::try_from(u64::from_le_bytes(file[at..at + 8].try_into().unwrap())).unwrap()
    };
    // Each table is in the last block of its commit, with its padding.
    let bits =
        |end: u64| usize::try_from(end - 4096).unwrap() * 8..usize::try_from(end).unwrap() * 8;
    let (old_toc, new_toc) = (bits(old_end), bits(file.len() as u64));
    let new_table = new_toc.start..new_toc.start + toc_len(1) * 8;
    for depth in [Depth::Quick, Depth::Bytes, Depth::Deep] {
        assert_eq!(check(&file, depth).generation, Some(2));
        assert_ne!(check(&file, depth).intact(), Some(false));
        let missed = flips(&file, depth, |bit, report| {
            let noted = report.intact() == Some(false) && report.problems.is_empty();
            let reads_as = |generation, lost| {
                noted
                    && report.notes.len() == 1
                    && (report.generation, report.lost_generation) == (Some(generation), lost)
            };
            if new_table.contains(&bit) {
                reads_as(1, Some(2))
            } else if old_toc.contains(&bit) {
                report.intact() == check(&file, depth).intact() && report.notes.is_empty()
            } else if head(0).contains(&bit) {
                reads_as(2, None)
            } else if head(1).contains(&bit) {
                reads_as(1, Some(2))
            } else {
                // Of the sections, the quick check reads the record of the graph only.
                report.intact() == Some(false) || depth == Depth::Quick && report.intact().is_none()
            }
        });
        assert!(
            missed.is_empty(),
            "{} flips missed at {depth:?}: {missed:?}",
            missed.len()
        );
    }
}

/// A commit whose header block is lost whole, or whose bytes were cut away, leaves no file that
/// is intact: a file of more than one commit has two header blocks, the newest one points to a
/// table that must be there, and a table that no block points to is that of a lost commit. The
/// same for a file of two commits, which reads as one that was never updated.
#[test]
fn a_file_cut_before_its_newest_commit_or_with_an_empty_block_is_not_intact() {
    let commits = |n: usize| {
        let mut w = Writer::create(Mem::default()).unwrap();
        let mut ends = Vec::new();
        for name in &["a", "b", "c"][..n] {
            w.add_section(name, Kind::PRIVATE, name.as_bytes(), None)
                .unwrap();
            w.commit().unwrap();
            ends.push(w.sink().len());
        }
        (w.into_sink().into_inner(), ends)
    };
    let (file, ends) = commits(3);
    // Generation 3 is in block 0, generation 2 in block 1.
    let empty = |block: usize| {
        let mut file = file.clone();
        file[block * 4096..][..4096].fill(0);
        file
    };
    let cut = |end: u64| file[..usize::try_from(end).unwrap()].to_vec();
    let mut two_empty = commits(2).0;
    two_empty[4096..8192].fill(0);
    // The write of the block of generation 3 was lost: what it replaces is still there.
    let mut older = file.clone();
    older[..4096].copy_from_slice(&commits(1).0[..4096]);
    // The table of a commit that only removes a section starts where the commit before ends.
    let mut w = Writer::update(MemorySource::new(commits(2).0)).unwrap();
    w.remove("a").unwrap();
    w.commit().unwrap();
    let mut removed = w.into_sink().into_inner();
    removed[..4096].copy_from_slice(&commits(1).0[..4096]);
    // Its header block is empty, and it was cut in the padding of its table: of 192 bytes.
    let mut in_padding = two_empty.clone();
    in_padding.truncate(two_empty.len() - 4096 + 200);
    for (what, file, generation, lost) in [
        ("cut after generation 2", cut(ends[1]), 2, Some(3)),
        ("cut in generation 3", cut(ends[1] + 4096), 2, Some(3)),
        ("block 0 is empty", empty(0), 2, Some(3)),
        ("block 1 is empty", empty(1), 3, None),
        ("block 1 of two commits is empty", two_empty, 1, Some(2)),
        ("block 0 is that of generation 1", older, 2, Some(3)),
        ("the lost commit only removed", removed, 2, Some(3)),
        ("cut in the padding of a table", in_padding, 1, Some(2)),
    ] {
        for depth in [Depth::Quick, Depth::Bytes, Depth::Deep] {
            let report = check(&file, depth);
            assert_eq!(report.intact(), Some(false), "{what}: {report:?}");
            assert!(report.problems.is_empty(), "{what}: {report:?}");
            assert_eq!(report.notes.len(), 1, "{what}: {report:?}");
            assert_eq!(
                (report.generation, report.lost_generation),
                (Some(generation), lost),
                "{what}"
            );
        }
    }
}

/// A file that nobody can shorten, as Windows has them while another process maps the file
/// (`docs/spec/eg-container.md` § 11), and whose header blocks cannot be written while `refused`.
struct Uncut {
    file: Mem,
    refused: bool,
}

impl ByteSource for Uncut {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.file.read_at(offset, buf)
    }
}

impl ByteSink for Uncut {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        if self.refused && offset < 8192 {
            return Err(WriteError::Backend("the disk is gone".into()));
        }
        self.file.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.file.set_len(len.max(self.file.len()))
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.file.sync()
    }
}

/// A commit that failed after its table leaves the table in a file that is not cut, and a
/// shorter commit after it leaves the older table past its end: that is no lost commit, whether
/// the two have sections in common or not. A commit that is lost after that is found, in front
/// of the older table.
///
/// It fails when each whole table past the end is taken for a later one, and when the search
/// ends at the first table.
#[test]
fn a_table_that_an_older_write_left_past_the_end_is_no_lost_commit() {
    for (long, short) in [(["a", "b", "c", "d"], "a"), (["b", "c", "d", "e"], "a")] {
        let mut w = Writer::create(Mem::default()).unwrap();
        w.add_section("first", Kind::PRIVATE, b"first", None)
            .unwrap();
        w.commit().unwrap();
        let file = w.into_sink();
        let mut w = Writer::update(Uncut {
            file,
            refused: true,
        })
        .unwrap();
        for name in long {
            w.add_section(name, Kind::PRIVATE, name.as_bytes(), None)
                .unwrap();
        }
        w.commit().unwrap_err();
        let mut sink = w.into_sink();
        assert_eq!(
            check(&sink.file.clone().into_inner(), Depth::Quick).lost_generation,
            Some(2),
            "what the cut commit left is a later table"
        );
        sink.refused = false;
        let mut w = Writer::update(sink).unwrap();
        w.add_section(short, Kind::PRIVATE, short.as_bytes(), None)
            .unwrap();
        w.commit().unwrap();
        let end = w.sink().len();
        let shorter = w.into_sink().file.into_inner();
        let read = Container::open(MemorySource::new(&shorter)).unwrap();
        assert!(
            read.committed_len() < end,
            "the older table is past the end"
        );
        let report = check(&shorter, Depth::Deep);
        assert!(report.is_intact(), "{long:?}, {short}: {report:?}");

        // The next section and its table take less room than what is left before the older one.
        let mut w = Writer::update(Uncut {
            file: MemorySource::new(shorter),
            refused: true,
        })
        .unwrap();
        w.add_section("next", Kind::PRIVATE, b"next", None).unwrap();
        w.commit().unwrap_err();
        let report = check(&w.into_sink().file.into_inner(), Depth::Quick);
        assert_eq!(report.lost_generation, Some(3), "{report:?}");
    }
}

/// The quick check does not say that a file is intact: of a damaged section that it does not
/// read, it says that nobody knows. The check of the bytes finds it, in the section and in the
/// values of its blocks.
#[test]
fn a_check_says_intact_only_of_what_it_read() {
    let big = vec![7u8; 3 << 20];
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_section("results/big", Kind::new(0x8000_0001).unwrap(), &big, None)
        .unwrap();
    w.commit().unwrap();
    let file = w.into_sink().into_inner();
    let bytes = "its bytes are not those that were written";
    let values = "the values of its blocks are not those that were written";
    let after = 8192 + big.len() + 16;
    for (at, what) in [
        (8192 + 1000, bytes),
        // A value of the first page and of the second, and the value of the second page.
        (after, values),
        (after + 4096, values),
        (after + 768 * 8 + 8, values),
    ] {
        let mut file = file.clone();
        file[at] ^= 1;
        let quick = check(&file, Depth::Quick);
        assert_eq!((quick.intact(), quick.sections_read), (None, 0));
        assert_eq!(quick.bytes_unread, big.len() as u64);
        for depth in [Depth::Bytes, Depth::Deep] {
            let report = check(&file, depth);
            assert_eq!(report.intact(), Some(false));
            assert_eq!(report.problems.len(), 1);
            assert_eq!(report.problems[0].section.as_deref(), Some("results/big"));
            assert_eq!(report.problems[0].what, what, "{at}");
        }
    }
}

/// A file holding adjacency `adjacency.out` made of `index` and `data` as given, and
/// the `extra` sections.
fn raw(index: &[u8], data: &[u8], extra: &[(&str, Kind)]) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_section("adjacency.out.index", Kind::ADJACENCY_INDEX, index, None)
        .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, data, None)
        .unwrap();
    for (name, kind) in extra {
        w.add_section(name, *kind, &[], None).unwrap();
    }
    seal(&mut w, "provenance/ingest", built_with(UNDIRECTED));
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// Records that the writer hashed but that do not decode as their index says.
#[test]
fn records_that_do_not_decode_or_do_not_increase_are_found() {
    // Node 0 of 20 lists 0 to 14 and 14 + 2^24 + 2: a control byte for each 4 of its words,
    // the last of four bytes and the others of one.
    let targets: Vec<u32> = (0..15).chain([14 + (1 << 24) + 2]).collect();
    let mut offsets = [16; 21];
    offsets[0] = 0;
    let e = encode(&offsets, &targets).unwrap();
    let mut data = [0; 23];
    data[3] = 0b1100_0000;
    data[19..].copy_from_slice(&[1, 0, 0, 1]);
    assert_eq!(e.data, data);
    let index = e.index.as_bytes();
    let first = |file: &[u8]| problems(file).remove(0).what;
    let with = |at: usize, bytes: &[u8]| {
        let mut data = data;
        data[at..][..bytes.len()].copy_from_slice(bytes);
        first(&raw(index, &data, &[]))
    };
    // The control byte asks for a first word of two bytes: one byte more than the record.
    assert_eq!(with(0, &[1]), "node 0: its list does not decode");
    // The last gap wraps past 2^32, to neighbour 13.
    assert_eq!(
        with(19, &[0xfe, 0xff, 0xff, 0xff]),
        "node 0: its list is not strictly increasing"
    );
    let far = "node 0: a neighbour is not below the number of nodes";
    assert_eq!(with(0, &[]), far);
    // Node 0 lists 0 and 2, a byte each. A short list that does not rise does not decode: its
    // reader sees it.
    let e = encode(&[0, 2, 2, 2], &[0, 2]).unwrap();
    assert_eq!(e.data, [0, 2]);
    let index = e.index.as_bytes();
    assert_eq!(
        first(&raw(index, &[2, 2], &[])),
        "node 0: its list does not decode"
    );
    let events = raw(
        index,
        &e.data,
        &[("adjacency.out.events", Kind::ADJACENCY_EVENTS)],
    );
    assert_eq!(
        first(&events),
        "an events section, but adjacency.out.index does not announce one"
    );
}

/// Spec § 7, "No amplification": one large provenance record that a hundred adjacencies
/// refer to is read once, not once for each.
#[test]
fn a_provenance_record_is_read_once_however_many_sections_refer_to_it() {
    let mut record = built_with(UNDIRECTED);
    record
        .parameters
        .extend((0..1_100).map(|i| (format!("key{i:05}"), "v".repeat(40))));
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_provenance("provenance/big", &record).unwrap();
    for i in 0..100 {
        add_adjacency(
            &mut w,
            &format!("a{i:03}"),
            &[vec![]],
            Some("provenance/big"),
        );
    }
    let big = w.get("provenance/big").unwrap().len;
    w.commit().unwrap();
    let file = w.into_sink().into_inner();
    // Read for each of them, it alone would be more than the bound below.
    assert!(100 * big > 3 * file.len() as u64, "{big} of {}", file.len());
    let source = Counting::new(MemorySource::new(&file));
    let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
    let (_, read) = source.counts();
    assert!(
        read < 3 * file.len() as u64,
        "{read} bytes read of a file of {}",
        file.len()
    );
}

/// From a source that is not mapped, the data is read a group at a time, each buffer
/// reserved against the budget; what does not fit is unchecked, never allocated. A mapped
/// source needs no buffer for the data.
#[test]
fn a_source_that_is_not_mapped_is_read_in_pieces_within_the_budget() {
    let lists: Vec<Vec<u32>> = (0..2000u32)
        .map(|v| (0..2000).filter(|&t| t != v && (t + v) % 7 == 0).collect())
        .collect();
    let file = graph(&lists, UNDIRECTED);
    let data = Writer::update(Mem::new(file.clone()))
        .unwrap()
        .get("adjacency.out.data")
        .unwrap()
        .len;
    let with = |limit: u64, source: &dyn Fn(&Memory) -> Report| {
        let budget = Arc::new(Budget::new(limit));
        let report = source(&Memory::from(Arc::clone(&budget)));
        let purposes = budget.report().purposes;
        let lists = purposes.iter().find(|p| p.purpose == "graph digest");
        (report, lists.map_or(0, |p| p.peak))
    };
    let read =
        |memory: &Memory| verify(&Unmapped(MemorySource::new(&file)), Depth::Deep, memory).unwrap();
    let mapped = |memory: &Memory| verify(&MemorySource::new(&file), Depth::Deep, memory).unwrap();
    let (report, peak) = with(data / 2, &read);
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
    assert!(
        (1..data / 2).contains(&peak),
        "the lists held {peak} B of a {data}-byte section"
    );
    let (report, _) = with(80 << 10, &read);
    assert!(report.is_intact());
    assert_eq!(
        report.unchecked,
        ["adjacency.out: its structure (not enough memory for its buffers)"]
    );
    let (report, _) = with(80 << 10, &mapped);
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
}

/// From a source that is not mapped, the sections are hashed through buffers that the
/// budget names: one a thread, of the longest section up to 1 MiB, or smaller where the
/// budget holds less, or one of 4 KiB; a budget that holds none leaves the hashes
/// unchecked. Damage is found at each size.
#[test]
fn the_hash_buffers_are_reserved_and_fit_the_budget() {
    let sections = |lens: &[usize]| {
        let mut w = Writer::create(Mem::default()).unwrap();
        for (i, &len) in lens.iter().enumerate() {
            let bytes = support::bytes(i as u64, len);
            w.add_section(&format!("x.{i}"), Kind::PRIVATE, &bytes, None)
                .unwrap();
        }
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    // As many threads as asked for, or one where the core is built without them.
    let threads = |asked: usize| {
        let asked = NonZeroUsize::new(asked).unwrap();
        par::with_threads(asked, || par::sum_over_threads(|| Some(1)).unwrap()).unwrap()
    };
    let run = |file: &[u8], threads: usize, limit: u64, depth| {
        let budget = Arc::new(Budget::new(limit));
        let memory = Memory::from(Arc::clone(&budget));
        let source = Unmapped(MemorySource::new(file));
        let threads = NonZeroUsize::new(threads).unwrap();
        let report = par::with_threads(threads, || verify(&source, depth, &memory).unwrap());
        let held: Vec<(&str, u64)> = budget
            .report()
            .purposes
            .iter()
            .map(|p| (p.purpose, p.peak))
            .collect();
        assert_eq!(budget.used(), 0);
        (report.unwrap(), held)
    };
    let mib = 1 << 20;
    let file = sections(&[3 * mib + 5, 700, 0, 40_000]);
    let short = sections(&[5000, 70]);
    let mut damaged = file.clone();
    let at = Container::open(MemorySource::new(&file[..]))
        .unwrap()
        .get("x.0")
        .unwrap()
        .offset;
    damaged[usize::try_from(at).unwrap() + 3 * mib + 4] ^= 1;
    let mib = mib as u64;
    let cases = [1, 3].into_iter().flat_map(|asked| {
        let t = threads(asked);
        [
            (&file, asked, u64::MAX, Depth::Deep, t * mib),
            (&file, asked, u64::MAX, Depth::Bytes, t * mib),
            (&file, asked, t * mib - 1, Depth::Deep, t * mib / 2),
            (&file, asked, t << 12, Depth::Deep, t << 12),
            // One buffer for all the threads.
            (&file, asked, 1 << 12, Depth::Deep, 1 << 12),
            (&file, asked, (2 << 12) - 1, Depth::Deep, 1 << 12),
            (&short, asked, u64::MAX, Depth::Deep, t * 5000),
            (&short, asked, t * 5000 - 1, Depth::Deep, t << 12),
        ]
    });
    for (file, threads, limit, depth, buffers) in cases {
        let (report, held) = run(file, threads, limit, depth);
        let case = format!("{threads} threads, {limit} B");
        assert_eq!(held, [("section hashes", buffers)], "{case}");
        assert!(report.problems.is_empty() && report.unchecked.is_empty());
        assert_eq!(report.sections_read, report.sections, "{case}");
    }
    for limit in [u64::MAX, 3 << 12, 1 << 12] {
        let (report, _) = run(&damaged, 3, limit, Depth::Deep);
        let found: Vec<_> = report.problems.iter().map(|p| &p.section).collect();
        assert_eq!(found, [&Some("x.0".to_owned())], "{limit}");
    }
    let (report, held) = run(&file, 3, (1 << 12) - 1, Depth::Deep);
    assert!(held.is_empty() && report.sections_read == 0, "{held:?}");
    assert_eq!(report.intact(), None);
    assert_eq!(
        report.unchecked,
        ["the bytes of the sections (not enough memory for their buffers)"]
    );
}

/// Faults the writer hashed as if they were right: only the structure finds them.
#[test]
fn structural_faults_behind_valid_hashes_are_found() {
    let found = |file: &[u8]| -> Vec<String> {
        problems(file)
            .into_iter()
            .map(|p| format!("{}: {}", p.section.unwrap_or_default(), p.what))
            .collect()
    };
    let one_way = vec![vec![1], vec![], vec![]];
    assert_eq!(
        found(&graph(&one_way, UNDIRECTED)),
        ["adjacency.out.data: the lists are not symmetric, but the graph is undirected"]
    );
    assert!(
        found(&graph(
            &one_way,
            &[("directed", "true"), ("self_loops", "drop")]
        ))
        .is_empty()
    );
    let looped = vec![vec![0, 1], vec![0]];
    assert_eq!(
        found(&graph(&looped, UNDIRECTED)),
        ["adjacency.out.data: 1 self-loops, but the graph was built with self-loops dropped"]
    );
    assert!(
        found(&graph(
            &looped,
            &[("directed", "false"), ("self_loops", "keep")]
        ))
        .is_empty()
    );
    let outside = vec![vec![5], vec![]];
    assert_eq!(
        found(&graph(&outside, &[])),
        ["adjacency.out.data: node 0: a neighbour is not below the number of nodes"]
    );
}

#[test]
fn what_the_provenance_does_not_declare_is_reported_as_unchecked() {
    let report = check(&graph(&triangle(), &[]), Depth::Deep);
    assert!(report.is_intact());
    assert_eq!(
        report.unchecked,
        [
            "adjacency.out: self-loops (its provenance does not say whether they were kept)",
            "adjacency.out: symmetry (its provenance does not say whether the graph is directed)",
            "adjacency.out: the graph identity (its provenance does not give it, or does not \
             say whether the graph is directed)",
        ]
    );
}

/// The graph identity (`docs/spec/eg-container.md` § 6) is computed again from the
/// lists: a record that gives another one, or none, is a problem.
#[test]
fn the_graph_identity_must_be_that_of_the_lists() {
    // What the sealed record says the identity was computed from.
    let sections = Container::open(Mem::new(graph_of_triangle()))
        .unwrap()
        .provenance("adjacency.out.index")
        .unwrap()
        .unwrap()
        .parameters["graph.sections"]
        .clone();
    let with = |graph: Option<String>, directed: &str| -> Vec<Problem> {
        let mut w = Writer::update(Mem::new(graph_of_triangle())).unwrap();
        let mut record = built_with(&[("directed", directed), ("self_loops", "drop")]);
        if let Some(graph) = graph {
            let (graph, made_for) = graph.split_once(' ').unwrap_or((&graph, &sections));
            record.parameters.insert("graph".into(), graph.to_owned());
            record
                .parameters
                .insert("graph.sections".into(), made_for.to_owned());
        }
        w.add_provenance("provenance/other", &record).unwrap();
        w.set_provenance("adjacency.out.index", Some("provenance/other"))
            .unwrap();
        w.commit().unwrap();
        problems(&w.into_sink().into_inner())
    };
    let sealed = Writer::update(Mem::new(graph_of_triangle()))
        .unwrap()
        .graph_identity()
        .unwrap()
        .to_string();
    assert!(with(Some(sealed.clone()), "false").is_empty());
    for (graph, directed, what) in [
        (
            Some("00".repeat(32)),
            "false",
            "its provenance gives the graph identity 0000",
        ),
        // The identity holds whether the graph is directed.
        (
            Some(sealed.clone()),
            "true",
            "its provenance gives the graph identity",
        ),
        (
            None,
            "false",
            "its provenance holds no graph identity (`graph`)",
        ),
        // The identity of other sections.
        (
            Some(format!("{sealed} {}", "00".repeat(32))),
            "false",
            "its provenance gives the identity of other sections",
        ),
    ] {
        let found = with(graph, directed);
        let found: Vec<&Problem> = found
            .iter()
            .filter(|p| !p.what.contains("symmetric"))
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].section.as_deref(), Some("adjacency.out.index"));
        assert!(found[0].what.starts_with(what), "{found:?}");
    }
}

fn graph_of_triangle() -> Vec<u8> {
    graph(&triangle(), UNDIRECTED)
}

/// A directed graph: the out-adjacency and the in-adjacency built from `arcs`.
fn directed(nodes: usize, arcs: &[(u32, u32)], in_arcs: &[(u32, u32)]) -> Vec<u8> {
    let lists = |arcs: &[(u32, u32)]| {
        let mut lists = vec![BTreeSet::new(); nodes];
        for &(u, v) in arcs {
            lists[u as usize].insert(v);
        }
        lists
            .into_iter()
            .map(|l| l.into_iter().collect())
            .collect::<Vec<Vec<u32>>>()
    };
    let reversed: Vec<(u32, u32)> = in_arcs.iter().map(|&(u, v)| (v, u)).collect();
    let mut w = Writer::create(Mem::default()).unwrap();
    add_adjacency(&mut w, "adjacency.out", &lists(arcs), None);
    add_adjacency(&mut w, "adjacency.in", &lists(&reversed), None);
    let params = [("directed", "true"), ("self_loops", "drop")];
    seal(&mut w, "provenance/ingest", built_with(&params));
    w.commit().unwrap();
    w.into_sink().into_inner()
}

#[test]
fn an_in_adjacency_must_be_the_transpose_of_its_out_adjacency() {
    let arcs = [(0, 1), (1, 2), (2, 0), (0, 2)];
    assert!(problems(&directed(3, &arcs, &arcs)).is_empty());
    for wrong in [&arcs[..3], &[(0, 1), (1, 2), (2, 0), (2, 1)][..]] {
        let found = problems(&directed(3, &arcs, wrong));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].section.as_deref(), Some("adjacency.in.data"));
    }
    // A cycle against the reversed cycle: every node has the same degrees both ways,
    // so only the pairs themselves tell them apart.
    let (cycle, reversed) = ([(0, 1), (1, 2), (2, 0)], [(1, 0), (2, 1), (0, 2)]);
    let found = problems(&directed(3, &cycle, &reversed));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].section.as_deref(), Some("adjacency.in.data"));
    // The same pairs over one more node: only the node counts differ.
    let mut w = Writer::create(Mem::default()).unwrap();
    let lists = vec![vec![1, 2], vec![2], vec![0]];
    let reversed = vec![vec![2], vec![0], vec![0, 1], vec![]];
    add_adjacency(&mut w, "adjacency.out", &lists, None);
    add_adjacency(&mut w, "adjacency.in", &reversed, None);
    let params = [("directed", "true"), ("self_loops", "drop")];
    seal(&mut w, "provenance/ingest", built_with(&params));
    w.commit().unwrap();
    let found = problems(&w.into_sink().into_inner());
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].what.contains("is not the transpose"), "{found:?}");
}

/// Adds adjacency `name` with the pairs of `arcs` and their stored events (the times a
/// pair is listed); with a `.events` section when a pair repeats.
fn add_arcs(w: &mut Writer<Mem>, name: &str, nodes: usize, arcs: &[(u32, u32)]) {
    let mut lists = vec![std::collections::BTreeMap::new(); nodes];
    for &(u, v) in arcs {
        *lists[u as usize].entry(v).or_insert(0_u64) += 1;
    }
    let lists: Vec<Vec<(u32, u64)>> = lists.into_iter().map(|l| l.into_iter().collect()).collect();
    add_with_events(w, name, &lists);
}

/// A directed graph whose out-adjacency holds the events `arcs` and whose in-adjacency
/// holds the events `in_arcs`, reversed.
fn directed_events(nodes: usize, arcs: &[(u32, u32)], in_arcs: &[(u32, u32)]) -> Vec<u8> {
    let reversed: Vec<(u32, u32)> = in_arcs.iter().map(|&(u, v)| (v, u)).collect();
    let mut w = Writer::create(Mem::default()).unwrap();
    add_arcs(&mut w, "adjacency.out", nodes, arcs);
    add_arcs(&mut w, "adjacency.in", nodes, &reversed);
    let params = [("directed", "true"), ("self_loops", "keep")];
    seal(&mut w, "provenance/ingest", built_with(&params));
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// With repeated pairs, the in-adjacency is the transpose of the out-adjacency event for
/// event: both have a `.events` section, with the same events and the same multiplicity
/// for each reversed pair.
#[test]
fn an_in_adjacency_must_have_the_events_of_its_out_adjacency() {
    let arcs = [
        (0, 1),
        (0, 1),
        (1, 2),
        (2, 0),
        (0, 2),
        (0, 2),
        (0, 2),
        (1, 1),
    ];
    let report = check(&directed_events(3, &arcs, &arcs), Depth::Deep);
    assert!(report.is_intact(), "{:?}", report.problems);
    let events: Vec<_> = report.adjacencies.iter().map(|a| a.events).collect();
    assert_eq!(events, [Some(8), Some(8)]);
    let swapped = [
        (0, 1),
        (0, 1),
        (0, 1),
        (1, 2),
        (2, 0),
        (0, 2),
        (0, 2),
        (1, 1),
    ];
    let single = [(0, 1), (1, 2), (2, 0), (0, 2), (1, 1)];
    for (wrong, section, what) in [
        (&swapped[..], "adjacency.in.data", "is not the transpose"),
        (&single[..], "adjacency.in.index", "differ in their events"),
    ] {
        let found = problems(&directed_events(3, &arcs, wrong));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].section.as_deref(), Some(section));
        assert!(found[0].what.contains(what), "{found:?}");
    }
    // An index that announces a `.events` section that is not there.
    let file = directed_events(3, &arcs, &arcs);
    let mut w = Writer::update(Mem::new(file)).unwrap();
    w.remove("adjacency.in.events").unwrap();
    w.commit().unwrap();
    let found = problems(&w.into_sink().into_inner());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].section.as_deref(), Some("adjacency.in.index"));
}

#[test]
fn adjacency_sections_must_come_in_pairs_with_the_right_names() {
    let mut w = Writer::create(Mem::default()).unwrap();
    let e = encode(&[0, 0], &[]).unwrap();
    w.add_section(
        "lonely.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("a.data.x", Kind::ADJACENCY_DATA, &e.data, None)
        .unwrap();
    w.add_section("b.events", Kind::new(0x8000_0002).unwrap(), &[], None)
        .unwrap();
    w.add_section("lonely.events", Kind::ADJACENCY_EVENTS, &[], None)
        .unwrap();
    w.add_section("nowhere.stats", Kind::ADJACENCY_STATS, &[], None)
        .unwrap();
    w.add_section("x.stats", Kind::new(0x8000_0002).unwrap(), &[], None)
        .unwrap();
    w.commit().unwrap();
    let found: Vec<String> = problems(&w.into_sink().into_inner())
        .into_iter()
        .map(|p| format!("{}: {}", p.section.unwrap(), p.what))
        .collect();
    assert_eq!(
        found,
        [
            "a.data.x: an adjacency section whose name does not end in .data",
            "b.events: it is named like an events section but is not one",
            "lonely.index: the adjacency has no lonely.data section",
            "nowhere.stats: the adjacency has no nowhere.index section",
            "x.stats: it is named like a statistics section but is not one",
        ]
    );
}

/// Three commits; then the newest table of contents, or the newest header block, is
/// damaged. Either way the file reads as generation 2, whole, and generation 3 is named,
/// also where the damage is in the magic, in the generation or in the pointer that the block
/// gives.
#[test]
fn a_file_that_reads_as_an_older_commit_names_the_lost_one() {
    let mut w = Writer::create(Mem::default()).unwrap();
    for name in ["a", "b", "c"] {
        w.add_section(name, Kind::PRIVATE, name.as_bytes(), None)
            .unwrap();
        w.commit().unwrap();
    }
    let file = w.into_sink().into_inner();
    let newest_block = 0; // generation 3: blocks alternate 0, 1, 0.
    let toc = file.len() - 4096;
    for at in [0, 24, 31, 50, 70, 100]
        .map(|at| newest_block * 4096 + at)
        .into_iter()
        .chain([toc])
    {
        let mut damaged = file.clone();
        damaged[at] ^= 1;
        let report = check(&damaged, Depth::Quick);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        assert_eq!(
            (report.generation, report.lost_generation),
            (Some(2), Some(3))
        );
    }
    assert_eq!(check(&file, Depth::Quick).lost_generation, None);
}

/// A table of contents that no header block points to is looked for in at most 4,097 blocks,
/// and the tables read are together no longer than one can be, whatever the bytes after the
/// committed end claim. Bytes that
/// hold no table are those of a write that no commit acknowledged: the file lost nothing.
#[test]
fn the_search_for_a_lost_table_is_bounded_and_names_no_table_that_is_not_whole() {
    let one = graph(&triangle(), UNDIRECTED);
    let mut magic = vec![0u8; 4096];
    magic[..8].copy_from_slice(b"EGTOC\0\0\0");
    let with = |entries: u32, names: u64| {
        let mut block = magic.clone();
        block[8..12].copy_from_slice(&entries.to_le_bytes());
        block[12..16].copy_from_slice(&80u32.to_le_bytes());
        block[16..24].copy_from_slice(&names.to_le_bytes());
        block
    };
    let blocks = usize::try_from(MAX_TOC_BYTES / 4096).unwrap();
    for (what, tail) in [
        ("a write that was cut short", vec![7u8; 5 * 4096 + 9]),
        ("a header and no more", with(1, 0)),
        ("a length past every bound", with(u32::MAX, u64::MAX)),
        ("a table that is longer than one can be", {
            [with(0, MAX_TOC_BYTES), vec![0; blocks * 4096]].concat()
        }),
        ("a table in each block", with(0, 4000).repeat(2 * blocks)),
        ("no table in all of it", vec![7u8; 2 * blocks * 4096]),
    ] {
        let file = [&one[..], &tail].concat();
        let source = Counting::new(MemorySource::new(&file[..]));
        let report = verify(&source, Depth::Quick, &Memory::unlimited()).unwrap();
        assert_eq!(report.lost_generation, None, "{what}");
        assert!(report.notes.is_empty(), "{what}: {report:?}");
        let (reads, bytes) = source.counts();
        assert!(
            reads < 8_300 && bytes < MAX_TOC_BYTES + (1 << 20),
            "{what}: {reads}, {bytes} bytes"
        );
    }
}

/// Two crashes in a row: a power cut leaves garbage in header block 1, and the
/// next commit, which writes that block, is torn after `cut` bytes. Its magic, byte
/// order and even a major version from the garbage must not make the file foreign: it
/// opens at generation 1, and a deep check notes the torn block and names generation 2, whose
/// table is whole.
#[test]
fn a_commit_torn_over_a_garbage_header_block_reads_as_the_older_commit() {
    let one = graph(&triangle(), UNDIRECTED);
    let mut w = Writer::update(Mem::new(one)).unwrap();
    w.add_section("results/x", Kind::PRIVATE, b"a result", None)
        .unwrap();
    w.commit().unwrap();
    let two = w.into_sink().into_inner();
    let garbage = support::bytes(519, 128);
    // Cut after byte 12, the block names a major version that is neither 0 nor 1.
    let mut over = garbage.clone();
    over[..12].copy_from_slice(&two[4096..4096 + 12]);
    assert!(!matches!(u16::from_le_bytes([over[12], over[13]]), 0 | 1));
    for cut in 0..128 {
        let mut file = two.clone();
        file[4096..4096 + 128].copy_from_slice(&garbage);
        file[4096..4096 + cut].copy_from_slice(&two[4096..4096 + cut]);
        let opened = Container::open(MemorySource::new(&file[..])).unwrap();
        assert_eq!(
            (opened.generation(), opened.recovered_from()),
            (1, None),
            "cut {cut}"
        );
        let report = check(&file, Depth::Deep);
        assert_eq!(report.intact(), Some(false), "cut {cut}");
        assert!(report.problems.is_empty(), "cut {cut}: {report:?}");
        assert_eq!(report.generation, Some(1), "cut {cut}");
        assert!(
            report.notes.len() == 1 && report.notes[0].what.starts_with("header block 1 "),
            "cut {cut}: {:?}",
            report.notes
        );
        assert_eq!(report.lost_generation, Some(2), "cut {cut}");
    }
}

#[test]
fn what_is_not_a_graph_file_is_a_problem_and_a_failing_source_an_error() {
    let report = check(b"source,target\n1,2\n", Depth::Quick);
    assert_eq!(report.generation, None);
    assert_eq!(report.problems.len(), 1);

    let failing = Failing {
        inner: MemorySource::new(vec![0; 1 << 20]),
        bad: 0..u64::MAX,
    };
    assert!(matches!(
        verify(&failing, Depth::Quick, &Memory::unlimited()),
        Err(ReadError::Backend(_))
    ));
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    /// The pair-hash symmetry check against the definition: an undirected graph is
    /// sound exactly when every arc has its reverse.
    #[test]
    fn symmetry_is_found_exactly_when_it_holds(
        arcs in proptest::collection::btree_set((0u32..12, 0u32..12), 0..40),
        symmetrize in any::<bool>(),
    ) {
        let mut set: BTreeSet<(u32, u32)> = arcs.into_iter().filter(|(u, v)| u != v).collect();
        if symmetrize {
            set = set.iter().flat_map(|&(u, v)| [(u, v), (v, u)]).collect();
        }
        let mut lists = vec![Vec::new(); 12];
        for &(u, v) in &set {
            lists[u as usize].push(v);
        }
        let symmetric = set.iter().all(|&(u, v)| set.contains(&(v, u)));
        prop_assert_eq!(problems(&graph(&lists, UNDIRECTED)).is_empty(), symmetric);
    }
}

/// A directed cycle stored as an undirected graph is not symmetric, though each node
/// has as many entries as it is the target of.
#[test]
fn a_cycle_one_way_is_not_symmetric() {
    let found = problems(&graph(&[vec![1], vec![2], vec![0]], UNDIRECTED));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].what.contains("not symmetric"), "{found:?}");
}

/// An adjacency with repeated pairs: index flag bit 1 and a `.events` section, both or
/// neither (`docs/spec/eg-adjacency.md` § 3, § 5), and the section checked whole.
#[test]
fn an_events_section_is_found_exactly_where_the_index_announces_one() {
    let lists = triangle();
    let entries: u64 = lists.iter().map(|l| l.len() as u64).sum();
    let mut multiplicities = vec![1_u64; usize::try_from(entries).unwrap()];
    multiplicities[0] = 3;
    let events = encode_events(entries, entries + 2, multiplicities).unwrap();
    let with = |events_flag: bool, section: Option<&[u8]>| {
        let (index, data) = streamed(&lists, events_flag);
        let mut w = Writer::create(Mem::default()).unwrap();
        w.add_section("adjacency.out.index", Kind::ADJACENCY_INDEX, &index, None)
            .unwrap();
        w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &data, None)
            .unwrap();
        if let Some(section) = section {
            w.add_section(
                "adjacency.out.events",
                Kind::ADJACENCY_EVENTS,
                section,
                None,
            )
            .unwrap();
        }
        let params = [("directed", "true"), ("self_loops", "keep")];
        seal(&mut w, "provenance/ingest", built_with(&params));
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    let first = |file: &[u8]| problems(file).remove(0).what;
    let sound = with(true, Some(&events));
    assert_eq!(problems(&sound), Vec::new());
    let report = check(&sound, Depth::Deep);
    assert_eq!(report.adjacencies[0].events, Some(entries + 2));
    assert_eq!(
        first(&with(false, Some(&events))),
        "an events section, but adjacency.out.index does not announce one"
    );
    assert_eq!(
        first(&with(true, None)),
        "it announces an events section, and adjacency.out.events is missing"
    );
    // A sequence with no set bit, behind a valid hash.
    let mut flat = events.clone();
    flat[32..].fill(0);
    assert!(!problems(&with(true, Some(&flat))).is_empty());
}

/// A graph file with a result whose part is the adjacency `lists` (kinds 11 and 12).
fn with_result_adjacency(lists: &[Vec<u32>]) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    add_adjacency(&mut w, "adjacency.out", &triangle(), None);
    seal(&mut w, "provenance/ingest", built_with(UNDIRECTED));
    let key = everygraph_format::container::ResultKey::new(
        w.graph_identity().unwrap(),
        "communities",
        1,
        true,
    )
    .unwrap();
    w.add_result(&key, &Provenance::default(), &[0_u64])
        .unwrap();
    let (offsets, targets) = csr(lists);
    let e = encode(&offsets, &targets).unwrap();
    for (part, kind, bytes) in [
        ("q.index", Kind::RESULT_ADJACENCY_INDEX, e.index.as_bytes()),
        ("q.data", Kind::RESULT_ADJACENCY_DATA, &e.data),
    ] {
        let mut s = w.begin_result_part(&key, part, kind).unwrap();
        s.write(bytes).unwrap();
        s.finish().unwrap();
    }
    w.commit().unwrap();
    w.into_sink().into_inner()
}

#[test]
fn the_adjacency_of_a_result_is_checked_but_is_not_the_graph() {
    // Loops are allowed; the graph's adjacency is the only one listed.
    let report = check(&with_result_adjacency(&[vec![0, 1], vec![0]]), Depth::Deep);
    assert!(report.is_intact(), "{:?}", report.problems);
    assert_eq!(report.adjacencies.len(), 1);
    let report = check(&with_result_adjacency(&[vec![1], vec![]]), Depth::Deep);
    assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
    assert!(report.problems[0].what.contains("not symmetric"));
    let report = check(&with_result_adjacency(&[vec![1], vec![2]]), Depth::Deep);
    assert!(
        report.problems[0]
            .what
            .contains("below the number of nodes")
    );
}

/// A bucket of the degree histogram holds the entries its lists can have, both ends
/// checked: one entry moved from the bucket of degrees 4 to 7 into that of degrees 2 to
/// 3 puts the first below its least or the second above its most.
#[test]
fn the_entries_of_a_bucket_fit_its_degrees_at_both_ends() {
    // Bucket k of the histogram: its lists at byte 128 + 8k, its entries at 392 + 8k.
    let moved = |b: &mut Vec<u8>| {
        for (k, change) in [(2, 1_u64), (3, u64::MAX)] {
            let at = 392 + 8 * k;
            let word = u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
            b[at..at + 8].copy_from_slice(&word.wrapping_add(change).to_le_bytes());
        }
    };
    // Degrees 3, 5 and 9 (the second bucket goes above 3), and 2, 4 and 9 (the third
    // goes below 4).
    for degrees in [[3_u32, 5, 9], [2, 4, 9]] {
        let mut lists = vec![Vec::new(); 12];
        for (v, &d) in (0..).zip(&degrees) {
            lists[usize::try_from(v).unwrap()] = (v + 1..=v + d).collect::<Vec<u32>>();
        }
        assert!(problems(&stats_file(&lists, "true", |_| {})).is_empty());
        let found = problems(&stats_file(&lists, "true", moved));
        assert!(
            found.iter().any(|p| p
                .what
                .contains("entries of a bucket do not fit its degrees")),
            "{degrees:?}: {found:?}"
        );
    }
}

/// The triangle with a pendant node and a loop, and its `.stats` section
/// ([`stats_file`]).
fn with_stats(damage: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut lists = triangle();
    lists[3].push(3);
    stats_file(&lists, "false", damage)
}

/// The graph of `lists`, `directed` or not, and its `.stats` section as `damage` leaves its
/// bytes; the section's hash is that of the damaged bytes.
fn stats_file(lists: &[Vec<u32>], directed: &str, damage: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let (mut offsets, mut targets) = (vec![0u64], Vec::new());
    let mut counts = ListCounts::default();
    let nodes = u32::try_from(lists.len()).unwrap();
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), nodes).unwrap();
    for (v, list) in (0..).zip(lists) {
        counts.add_list(v, list.iter().copied());
        for &t in list {
            in_lists.add(v, t);
        }
        targets.extend_from_slice(list);
        offsets.push(targets.len() as u64);
    }
    let e = encode(&offsets, &targets).unwrap();
    let mut w = Writer::create(Mem::default()).unwrap();
    add_adjacency(&mut w, "adjacency.out", lists, None);
    let hash = |name| w.get(name).unwrap().hash;
    let binding =
        AdjacencyStats::binding(&hash("adjacency.out.index"), &hash("adjacency.out.data"));
    let stats = AdjacencyStats::new(DegreeProfile::of(&e.index), counts, in_lists.finish());
    let mut stats = stats.to_bytes(&binding);
    damage(&mut stats);
    w.add_section("adjacency.out.stats", Kind::ADJACENCY_STATS, &stats, None)
        .unwrap();
    seal(
        &mut w,
        "provenance/ingest",
        built_with(&[("directed", directed), ("self_loops", "keep")]),
    );
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// `verify --deep` counts the in-lists of a graph of many groups (more than `GROUP`
/// nodes), whose records it reads a piece at a time: a sound record is intact, and one
/// whose in-lists' data bytes or longest in-list is off by one is a problem. Its 2^17
/// nodes make the record as long as a statistics section can be.
#[test]
fn the_in_lists_of_a_graph_of_many_groups_are_counted_again() {
    let n = 1_u32 << 17;
    assert_eq!(AdjacencyStats::section_bytes(n), MAX_SECTION_BYTES);
    let lists: Vec<Vec<u32>> = (0..n)
        .map(|v| {
            let mut l = vec![(v + 1) % n, (v * 7 + 3) % n, (v / 3) % n];
            l.sort_unstable();
            l.dedup();
            l
        })
        .collect();
    let sound = stats_file(&lists, "true", |_| {});
    let report = check(&sound, Depth::Deep);
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
    for (at, what) in [(112, "in-lists' data bytes"), (104, "longest in-list")] {
        let file = stats_file(&lists, "true", |b| b[at] += 1);
        assert_eq!(
            problems(&file)[0].what,
            format!("its {what} differ from the lists")
        );
    }
    // The counts of the lists, and those that the section holds beside them.
    let budget = Arc::new(Budget::new(u64::MAX));
    let file = MemorySource::new(sound);
    verify(&file, Depth::Deep, &Memory::from(Arc::clone(&budget))).unwrap();
    let held = budget.report().purposes;
    let counts = STATS_HEAP_BYTES + DegreeProfile::heap_bytes_for(n);
    let checking = held.iter().find(|p| p.purpose == "verify").unwrap();
    assert_eq!(checking.peak, counts as u64, "{held:?}");
}

/// A file whose data part reads as `then` from its read `after` on.
struct Changing<'a> {
    file: &'a [u8],
    data: u64,
    then: &'a [u8],
    after: u64,
    reads: AtomicU64,
}

impl ByteSource for Changing<'_> {
    fn len(&self) -> u64 {
        self.file.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        MemorySource::new(self.file).read_at(offset, buf)?;
        if offset == self.data && buf.len() == self.then.len() {
            if self.reads.fetch_add(1, Ordering::Relaxed) >= self.after {
                buf.copy_from_slice(self.then);
            }
        }
        Ok(())
    }
}

/// `verify --deep` reads the lists again to count the in-lists. A list that is another one
/// then, though it still decodes, is a problem of the data section that names its node: a
/// target past the nodes, at the end of the list or in its middle, or a pair twice.
#[test]
fn a_list_that_changes_while_it_is_checked_is_a_problem() {
    // A record of 16 words: 4 control bytes, then each word in 1, 2 or 4 bytes.
    let record = |words: [u32; 16]| {
        let (mut control, mut data) = ([0_u8; 4], Vec::new());
        for (i, word) in words.into_iter().enumerate() {
            let len = word.to_le_bytes().iter().rposition(|&b| b > 0).unwrap_or(0) + 1;
            control[i / 4] |= u8::try_from((len - 1) << (2 * (i % 4))).unwrap();
            data.extend_from_slice(&word.to_le_bytes()[..len]);
        }
        [&control[..], &data].concat()
    };
    let words = |first: &[u32]| {
        let mut words = [0; 16];
        words[..first.len()].copy_from_slice(first);
        record(words)
    };
    // The list of node 0: 0, 300, 600, 900, and the 12 after it.
    let mut lists = vec![Vec::new(); 1000];
    lists[0] = [0, 300, 600].into_iter().chain(900..913).collect();
    let bytes = stats_file(&lists, "true", |_| {});
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let data = file.get("adjacency.out.data").unwrap().offset;
    let sound = words(&[0, 299, 299, 299]);
    let at = usize::try_from(data).unwrap();
    assert_eq!(bytes[at..at + sound.len()], sound);
    let run = |then: &[u8], after| {
        let source = Changing {
            file: &bytes,
            data,
            then,
            after,
            reads: AtomicU64::new(0),
        };
        let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
        (report, source.reads.into_inner())
    };
    let (report, reads) = run(&sound, 0);
    assert!(report.is_intact() && reads > 1, "{reads} reads: {report:?}");
    for (what, then) in [
        ("1,000 at its end", words(&[0, 299, 299, 387])),
        (
            "1,024 in its middle",
            words(&[0, 255, 255, 255, 255, 0_u32.wrapping_sub(1001)]),
        ),
        ("0 twice", words(&[0, u32::MAX])),
    ] {
        assert_eq!(then.len(), sound.len(), "{what}");
        let (report, _) = run(&then, reads - 1);
        assert!(report.unchecked.is_empty(), "{what}: {report:?}");
        let [problem] = &report.problems[..] else {
            panic!("{what}: {:?}", report.problems)
        };
        assert_eq!(
            (problem.section.as_deref(), &*problem.what),
            (
                Some("adjacency.out.data"),
                "node 0: its list changed while it was checked"
            ),
            "{what}"
        );
    }
}

/// A damaged index is found by its hash. What is wrong in its structure is a second problem,
/// and where the structure is whole, as with one neighbour changed, there is none: the hash
/// is not told twice.
#[test]
fn a_damaged_index_whose_structure_is_whole_is_one_problem() {
    let sound = graph(&triangle(), UNDIRECTED);
    let file = Container::open(MemorySource::new(&sound[..])).unwrap();
    let index = file.get("adjacency.out.index").unwrap();
    let whole = (index.offset..index.offset + index.len).filter(|&byte| {
        let mut damaged = sound.clone();
        damaged[usize::try_from(byte).unwrap()] ^= 1;
        let found = problems(&damaged);
        assert_eq!(found[0].what, "its bytes are not those that were written");
        for problem in &found {
            assert_eq!(problem.section.as_deref(), Some("adjacency.out.index"));
        }
        found.len() == 1
    });
    assert!(whole.count() > 0);
}

/// `verify --deep` counts every field of a `.stats` section again, the in-lists' size
/// included: a section written with its counts is intact, and one with any count or its
/// binding changed, behind a valid hash, is a problem of that section, whether the
/// change breaks a rule of the record or only disagrees with the lists. A record of
/// another version, or longer than its nodes give, is noted as unchecked, as readers
/// ignore it.
#[test]
fn every_count_of_a_stats_section_is_counted_again() {
    let sound = with_stats(|_| {});
    assert!(check(&sound, Depth::Deep).is_intact());
    let len = AdjacencyStats::section_bytes(4);
    for at in (16..len).step_by(8) {
        for change in [1u64, u64::MAX] {
            let file = with_stats(|b| {
                let word = u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
                b[at..at + 8].copy_from_slice(&word.wrapping_add(change).to_le_bytes());
            });
            let found = problems(&file);
            assert!(
                found
                    .iter()
                    .any(|p| p.section.as_deref() == Some("adjacency.out.stats")),
                "word at {at} changed by {change}: {found:?}"
            );
        }
    }
    // Only the counts the lists alone give: the problem names them.
    let file = with_stats(|b| b[72] += 1);
    assert_eq!(problems(&file)[0].what, "its loops differ from the lists");
    let file = with_stats(|b| b[112] += 1);
    assert_eq!(
        problems(&file)[0].what,
        "its in-lists' data bytes differ from the lists"
    );
    let file = with_stats(|b| b[16] ^= 1);
    assert_eq!(
        problems(&file)[0].what,
        "it was counted from other index or data sections"
    );
    let file = with_stats(|b| b.truncate(b.len() - 8));
    assert!(
        problems(&file)[0].what.contains("bytes"),
        "{:?}",
        problems(&file)
    );
    for other in [
        with_stats(|b| b.push(0)),
        with_stats(|b| b[8] = 4),
        with_stats(|b| b[8] = 2),
        with_stats(|b| b.resize(9000, 1)),
    ] {
        let report = check(&other, Depth::Deep);
        assert!(report.is_intact(), "{:?}", report.problems);
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.starts_with("adjacency.out.stats")),
            "{:?}",
            report.unchecked
        );
    }
}

/// The section and the two counts of the lists are held in the budget: where they do not
/// fit, the section is unchecked, and named.
#[test]
fn the_counts_of_the_lists_are_reserved_and_fit_the_budget() {
    let file = MemorySource::new(with_stats(|_| {}));
    let within = |limit| {
        let budget = Arc::new(Budget::new(limit));
        verify(&file, Depth::Deep, &Memory::from(budget)).unwrap()
    };
    let report = within(STATS_HEAP_BYTES as u64);
    assert!(report.is_intact(), "{report:?}");
    assert_eq!(
        report.unchecked,
        ["adjacency.out.stats: its counts (not enough memory to count them)"]
    );
    let report = within(2 * STATS_HEAP_BYTES as u64);
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
}

/// A record left beside index and data sections it was not counted from, of the same
/// nodes and entries (one edge moved), is found: its binding is not theirs.
#[test]
fn a_stats_record_of_other_lists_is_found() {
    let sound = with_stats(|_| {});
    let mut w = Writer::update(MemorySource::new(sound)).unwrap();
    // One edge moved: 0–3 becomes 1–3; the loop at 3 stays.
    let moved = vec![vec![1, 2], vec![0, 2, 3], vec![0, 1], vec![1, 3]];
    w.remove("adjacency.out.index").unwrap();
    w.remove("adjacency.out.data").unwrap();
    add_adjacency(&mut w, "adjacency.out", &moved, Some("provenance/ingest"));
    w.commit().unwrap();
    let found = problems(&w.into_sink().into_inner());
    assert!(
        found
            .iter()
            .any(|p| p.section.as_deref() == Some("adjacency.out.stats")
                && p.what == "it was counted from other index or data sections"),
        "{found:?}"
    );
}

/// An adjacency with no entry has a largest multiplicity of 0; one with entries and no
/// events, 1.
#[test]
fn the_largest_multiplicity_of_an_adjacency_without_events() {
    for (lists, max) in [(vec![vec![]; 3], 0), (triangle(), 1)] {
        let deep = check(&graph(&lists, UNDIRECTED), Depth::Deep);
        assert!(deep.is_intact(), "{:?}", deep.problems);
        assert_eq!(deep.adjacencies[0].multiplicity_max, max);
    }
}

/// Each part of the adjacency of a result needs its partner, as a graph's does.
#[test]
fn a_part_of_a_result_adjacency_without_its_partner_is_a_problem() {
    for (name, kind) in [
        ("q.index", Kind::RESULT_ADJACENCY_INDEX),
        ("q.data", Kind::RESULT_ADJACENCY_DATA),
        ("q.events", Kind::RESULT_ADJACENCY_EVENTS),
    ] {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_adjacency(&mut w, "adjacency.out", &triangle(), None);
        w.add_section(name, kind, b"alone", None).unwrap();
        seal(&mut w, "provenance/ingest", built_with(UNDIRECTED));
        w.commit().unwrap();
        let report = check(&w.into_sink().into_inner(), Depth::Quick);
        assert!(
            report
                .problems
                .iter()
                .any(|p| p.section.as_deref() == Some(name)),
            "{name}: {:?}",
            report.problems
        );
    }
}

/// A header block that names an older commit than the one the file reads, with its
/// table of contents whole, is not a lost commit: only a newer one is.
#[test]
fn a_damaged_block_of_an_older_commit_loses_no_generation() {
    let mut file = graph(&triangle(), UNDIRECTED);
    for name in ["results/a", "results/b"] {
        let mut w = Writer::update(Mem::new(file)).unwrap();
        w.add_section(name, Kind::PRIVATE, b"a result", None)
            .unwrap();
        w.commit().unwrap();
        file = w.into_sink().into_inner();
    }
    // Generation 3 is in block 0; block 1 holds generation 2. Its own hash is damaged.
    file[4096 + 100] ^= 1;
    let report = check(&file, Depth::Quick);
    assert_eq!((report.generation, report.lost_generation), (Some(3), None));
    assert_eq!(report.notes.len(), 1, "{:?}", report.notes);
}

/// Spec § 6: a provenance record whose hash holds is a problem of the deep check exactly
/// when it does not decode, though no section refers to it. The records are every cut
/// of a sound one and every copy of it with one byte changed.
#[test]
fn a_record_whose_hash_holds_is_a_problem_exactly_when_it_does_not_decode() {
    let sound = {
        let mut w = Writer::create(Mem::default()).unwrap();
        w.add_provenance("p", &built_with(UNDIRECTED)).unwrap();
        w.commit().unwrap();
        let file = Container::open(w.into_sink()).unwrap();
        let mut bytes = vec![0; usize::try_from(file.get("p").unwrap().len).unwrap()];
        file.section("p").unwrap().read_at(0, &mut bytes).unwrap();
        bytes
    };
    let cuts = (0..=sound.len()).map(|n| sound[..n].to_vec());
    let changed = (0..sound.len()).map(|i| {
        let mut r = sound.clone();
        r[i] ^= 0xff;
        r
    });
    let mut seen = [0usize; 2];
    for record in cuts.chain(changed) {
        let file = with_record(&record);
        let decodes = Container::open(MemorySource::new(&file[..]))
            .unwrap()
            .read_provenance("provenance/other")
            .is_ok();
        seen[usize::from(decodes)] += 1;
        let found: Vec<Option<String>> = problems(&file).into_iter().map(|p| p.section).collect();
        let expected = if decodes {
            vec![]
        } else {
            vec![Some("provenance/other".to_owned())]
        };
        assert_eq!(found, expected, "{record:?}");
        assert!(check(&file, Depth::Bytes).is_intact());
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
}

/// The sound graph of `triangle`, and a provenance record `record` that no section
/// refers to, written with its own hash as a writer would never write it: as a private
/// section whose kind is then made [`Kind::PROVENANCE`] in the table of contents.
fn with_record(record: &[u8]) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    add_adjacency(&mut w, "adjacency.out", &triangle(), None);
    seal(&mut w, "provenance/ingest", built_with(UNDIRECTED));
    let entry = w
        .add_section("provenance/other", Kind::PRIVATE, record, None)
        .unwrap();
    w.commit().unwrap();
    let mut file = w.into_sink().into_inner();
    // One commit: its header is block 0. An entry is a kind (u32), a codec (u16), two
    // bytes of padding, then its offset (spec § 5).
    let toc = |file: &[u8], at: usize| {
        usize::try_from(u64::from_le_bytes(file[at..at + 8].try_into().unwrap())).unwrap()
    };
    let (at, len) = (toc(&file, 48), toc(&file, 56));
    let offset = entry.offset.to_le_bytes();
    let kind = (at..at + len - 16)
        .find(|&i| {
            file[i + 8..i + 16] == offset && file[i..i + 4] == Kind::PRIVATE.code().to_le_bytes()
        })
        .unwrap();
    file[kind..kind + 4].copy_from_slice(&Kind::PROVENANCE.code().to_le_bytes());
    let hash = *blake3::hash(&file[at..at + len]).as_bytes();
    file[64..96].copy_from_slice(&hash);
    let own = *blake3::hash(&file[..96]).as_bytes();
    file[96..128].copy_from_slice(&own);
    file
}

/// The names of adjacency sections against their kinds (spec § 5), for every kind that
/// is a part of an adjacency, with and without its partner, under its own suffix and
/// another; and a section of another kind named like a part. The problems the quick
/// check finds on the section are exactly those the rules give.
#[test]
fn each_part_of_an_adjacency_is_named_for_its_kind_and_has_its_partner() {
    use Kind as K;
    let parts = [
        (K::ADJACENCY_INDEX, ".index", (".data", K::ADJACENCY_DATA)),
        (K::ADJACENCY_DATA, ".data", (".index", K::ADJACENCY_INDEX)),
        (
            K::ADJACENCY_EVENTS,
            ".events",
            (".index", K::ADJACENCY_INDEX),
        ),
        (K::ADJACENCY_STATS, ".stats", (".index", K::ADJACENCY_INDEX)),
        (
            K::RESULT_ADJACENCY_INDEX,
            ".index",
            (".data", K::RESULT_ADJACENCY_DATA),
        ),
        (
            K::RESULT_ADJACENCY_DATA,
            ".data",
            (".index", K::RESULT_ADJACENCY_INDEX),
        ),
        (
            K::RESULT_ADJACENCY_EVENTS,
            ".events",
            (".index", K::RESULT_ADJACENCY_INDEX),
        ),
    ];
    let found = |sections: &[(&str, Kind)], name: &str| -> Vec<String> {
        let mut w = Writer::create(Mem::default()).unwrap();
        for (s, kind) in sections {
            w.add_section(s, *kind, b"", None).unwrap();
        }
        w.commit().unwrap();
        check(&w.into_sink().into_inner(), Depth::Quick)
            .problems
            .into_iter()
            .filter(|p| p.section.as_deref() == Some(name))
            .map(|p| p.what)
            .collect()
    };
    let other = Kind::new(0x8000_0002).unwrap();
    for (kind, suffix, (partner, partner_kind)) in parts {
        let name = format!("x{suffix}");
        let with = found(
            &[(&name, kind), (&format!("x{partner}"), partner_kind)],
            &name,
        );
        assert!(with.is_empty(), "{kind:?} {name}: {with:?}");
        // The partner of the wrong kind is no partner.
        for partner_kind in [other, K::ADJACENCY_STATS] {
            let wrong = found(
                &[(&name, kind), (&format!("x{partner}"), partner_kind)],
                &name,
            );
            assert_eq!(
                wrong,
                [format!("the adjacency has no x{partner} section")],
                "{kind:?}"
            );
        }
        let alone = found(&[(&name, kind)], &name);
        assert_eq!(
            alone,
            [format!("the adjacency has no x{partner} section")],
            "{kind:?}"
        );
        let misnamed = found(&[("x.part", kind)], "x.part");
        assert_eq!(
            misnamed,
            [format!(
                "an adjacency section whose name does not end in {suffix}"
            )],
            "{kind:?}"
        );
        let like = found(&[(&name, other)], &name);
        let expected: &[&str] = match suffix {
            ".events" => &["it is named like an events section but is not one"],
            ".stats" => &["it is named like a statistics section but is not one"],
            _ => &[],
        };
        assert_eq!(like, expected, "{name}");
    }
}

/// Only the graph's own adjacency is hashed into the graph identity: another adjacency
/// of the graph needs the memory of its structure only, as the same lists do as the
/// adjacency of a result. The smallest budget that leaves nothing unchecked is the same.
#[test]
fn only_the_graph_adjacency_holds_the_buffers_of_the_identity() {
    // A cycle of 3,000 nodes, both ways: symmetric, and many groups.
    let n = 3_000_u32;
    let lists: Vec<Vec<u32>> = (0..n)
        .map(|v| {
            let mut l = vec![(v + 1) % n, (v + n - 1) % n];
            l.sort_unstable();
            l
        })
        .collect();
    let other = {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_adjacency(&mut w, "adjacency.out", &triangle(), None);
        add_adjacency(&mut w, "other.out", &lists, None);
        seal(&mut w, "provenance/ingest", built_with(UNDIRECTED));
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    let result = with_result_adjacency(&lists);
    let smallest = |file: &[u8]| {
        let left = |budget: u64| {
            let memory = Memory::from(std::sync::Arc::new(everygraph_core::Budget::new(budget)));
            verify(&MemorySource::new(file), Depth::Deep, &memory)
                .unwrap()
                .unchecked
                .iter()
                .any(|u| u.contains("not enough memory"))
        };
        let (mut lo, mut hi) = (0_u64, 1 << 30);
        while lo < hi {
            let mid = u64::midpoint(lo, hi);
            if left(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    assert!(check(&other, Depth::Deep).is_intact());
    assert_eq!(smallest(&other), smallest(&result));
}

/// The rows of a column of an adjacency with repeated pairs: one per pair in its `.pair`
/// scope, one per event in its `.event` scope.
#[test]
fn a_column_has_a_row_per_pair_or_per_event_of_its_adjacency() {
    use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
    // 3 pairs, 5 events.
    let arcs = [(0, 1), (0, 1), (0, 2), (1, 2), (1, 2)];
    let file = |pair_rows: u64, event_rows: u64| {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_arcs(&mut w, "adjacency.out", 3, &arcs);
        for (scope, rows) in [
            ("adjacency.out.pair", pair_rows),
            ("adjacency.out.event", event_rows),
        ] {
            let values: Vec<f64> = (0..rows).map(|i| i as f64).collect();
            let spec = ColumnSpec::new("w", ColumnType::Float64, rows);
            write_column(&mut w, scope, &spec, &values[..], None).unwrap();
        }
        seal(
            &mut w,
            "provenance/ingest",
            built_with(&[("directed", "true"), ("self_loops", "keep")]),
        );
        w.commit().unwrap();
        problems(&w.into_sink().into_inner())
            .into_iter()
            .map(|p| p.what)
            .collect::<Vec<_>>()
    };
    assert_eq!(file(3, 5), Vec::<String>::new());
    assert_eq!(file(5, 5), ["5 rows, but its adjacency gives its scope 3"]);
    assert_eq!(file(3, 3), ["3 rows, but its adjacency gives its scope 5"]);
}
