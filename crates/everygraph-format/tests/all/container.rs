// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of the `.eg` container (`docs/spec/eg-container.md`): round trips, the crash
//! guarantees of the update protocol under injected faults, forward compatibility,
//! damage detection, and the cost of opening.
//!
//! Not run under Miri: the container is safe code, and these tests hash thousands of
//! images (hours there). Miri runs the container's unit tests, which reach BLAKE3.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use crate::support;

use std::collections::BTreeMap;

use everygraph_core::{ByteSink, ByteSource, MemorySource, ReadError, WriteError};
use everygraph_format::container::{
    Codec, Container, ContainerError, Entry, Input, Kind, MAX_PROVENANCE_BYTES, MAX_TOC_BYTES,
    Provenance, REQUIRED_SEGMENTS, ResultKey, Writer, compact,
};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;
use support::{Counting, Failing, bytes};

type Mem = MemorySource<Vec<u8>>;

/// Bytes of an entry of the table of contents.
const ENTRY: usize = 80;

fn kind(code: u32) -> Kind {
    Kind::new(code).unwrap()
}

fn record(operation: &str) -> Provenance {
    Provenance {
        engine: "everygraph test".into(),
        operation: operation.into(),
        started: Some(1),
        finished: Some(2),
        inputs: vec![Input {
            name: "edges.csv".into(),
            bytes: 10,
            modified: None,
            algorithm: "blake3".into(),
            digest: vec![9; 32],
        }],
        // The container reads the graph identity from the graph's record, made for the
        // adjacency sections of `base_file` (spec § 6).
        parameters: [
            ("graph", "ab".repeat(32)),
            ("graph.sections", base_sections()),
            ("seed", "42".to_owned()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    }
}

/// The content of every section of a container, by name.
fn contents<S: ByteSource>(file: &Container<S>) -> BTreeMap<String, Vec<u8>> {
    file.entries()
        .iter()
        .map(|e| {
            let section = file.section(&e.name).unwrap();
            let mut buf = vec![0; usize::try_from(section.len()).unwrap()];
            section.read_at(0, &mut buf).unwrap();
            (e.name.to_string(), buf)
        })
        .collect()
}

/// What the identity of `base_file`'s record was computed from: BLAKE3 of the hashes of
/// its adjacency's index and data.
fn base_sections() -> String {
    let mut hashes = blake3::hash(&bytes(1, 300)).as_bytes().to_vec();
    hashes.extend_from_slice(blake3::hash(&bytes(2, 5000)).as_bytes());
    blake3::hash(&hashes).to_hex().to_string()
}

/// A small graph-like file: a provenance record, two sections that refer to it, one
/// of an unknown kind, one empty.
fn base_file() -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_provenance("provenance/ingest", &record("ingest"))
        .unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        &bytes(1, 300),
        Some("provenance/ingest"),
    )
    .unwrap();
    w.add_section(
        "adjacency.out.data",
        Kind::ADJACENCY_DATA,
        &bytes(2, 5000),
        Some("provenance/ingest"),
    )
    .unwrap();
    w.add_section("x.unknown", kind(0x8000_0007), &bytes(3, 17), None)
        .unwrap();
    w.add_section("ids.header", Kind::ID_DICTIONARY, &[], None)
        .unwrap();
    assert_eq!(w.commit().unwrap(), 1);
    w.into_sink().into_inner()
}

#[test]
fn a_written_file_reads_back_with_its_provenance() {
    let file = Container::open(Mem::new(base_file())).unwrap();
    assert_eq!(file.generation(), 1);
    assert_eq!(file.recovered_from(), None);
    let names: Vec<&str> = file.entries().iter().map(|e| &*e.name).collect();
    assert_eq!(
        names,
        [
            "adjacency.out.data",
            "adjacency.out.index",
            "ids.header",
            "provenance/ingest",
            "x.unknown"
        ]
    );
    file.verify_all().unwrap();
    let c = contents(&file);
    assert_eq!(c["adjacency.out.data"], bytes(2, 5000));
    assert_eq!(c["ids.header"], b"");
    assert_eq!(
        file.provenance("adjacency.out.index").unwrap(),
        Some(record("ingest"))
    );
    assert_eq!(file.provenance("x.unknown").unwrap(), None);
    // Sections are block-aligned, with at least 16 zero bytes after each.
    for e in file.entries() {
        assert_eq!(e.offset % 4096, 0);
        assert!(e.offset >= 8192);
    }
    assert!(!file.get("x.unknown").unwrap().kind.is_known());
    assert_eq!(file.reclaimable_bytes(), 0);
    assert_eq!(file.live_bytes(), file.source().len());
    // A zero-copy view of a section of an in-memory file.
    let data = file.section("adjacency.out.data").unwrap();
    assert_eq!(data.as_slice().unwrap(), &bytes(2, 5000)[..]);
}

#[test]
fn an_update_appends_and_never_changes_a_byte_the_file_held() {
    let before = base_file();
    let mut w = Writer::update(Mem::new(before.clone())).unwrap();
    w.add_provenance("provenance/pagerank", &record("pagerank"))
        .unwrap();
    w.add_section(
        "results/pagerank",
        kind(0x8000_0001),
        &bytes(4, 9000),
        Some("provenance/pagerank"),
    )
    .unwrap();
    w.remove("x.unknown").unwrap();
    assert_eq!(w.commit().unwrap(), 2);
    let after = w.into_sink().into_inner();
    // Only the header block that did not hold the last commit changed below the old end.
    let header_block_1 = 4096..8192;
    for (i, (a, b)) in before.iter().zip(&after).enumerate() {
        assert!(a == b || header_block_1.contains(&i), "byte {i} changed");
    }
    let file = Container::open(Mem::new(after.clone())).unwrap();
    assert_eq!(file.generation(), 2);
    assert!(file.get("x.unknown").is_none());
    file.verify_all().unwrap();
    assert!(file.reclaimable_bytes() > 0);

    // The next commit goes to block 0 again, and so on.
    let mut w = Writer::update(Mem::new(after)).unwrap();
    w.remove("results/pagerank").unwrap();
    w.remove("provenance/pagerank").unwrap();
    assert_eq!(w.commit().unwrap(), 3);
    let file = Container::open(w.into_sink()).unwrap();
    assert_eq!(file.generation(), 3);
    assert_eq!(file.entries().len(), 4);
}

/// A section longer than a copy's piece (1 MiB) is copied whole, piece by piece, from
/// a source that lends its bytes and from one that is read.
#[test]
fn a_section_of_many_pieces_is_copied_whole() {
    let long = bytes(7, 3 * (1 << 20) + 5);
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_section("before", Kind::PRIVATE, &bytes(8, 100), None)
        .unwrap();
    w.add_section("long", Kind::PRIVATE, &long, None).unwrap();
    w.add_section("after", Kind::PRIVATE, &bytes(9, 100), None)
        .unwrap();
    w.commit().unwrap();
    let image = w.into_sink();
    let lent = Container::open(&image).unwrap();
    let read = Container::open(support::Unmapped(&image)).unwrap();
    for copied in [
        Writer::create(Mem::default())
            .unwrap()
            .copy_section(&lent, "long"),
        Writer::create(Mem::default())
            .unwrap()
            .copy_section(&read, "long"),
    ] {
        assert_eq!(copied.unwrap().len, long.len() as u64);
    }
    let mut w = Writer::create(Mem::default()).unwrap();
    w.copy_section(&read, "long").unwrap();
    w.commit().unwrap();
    let copy = Container::open(w.into_sink()).unwrap();
    copy.verify("long").unwrap();
    assert_eq!(contents(&copy)["long"], long);
}

#[test]
fn compaction_keeps_the_live_sections_and_drops_everything_else() {
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    w.remove("adjacency.out.data").unwrap();
    w.add_section(
        "adjacency.out.data",
        Kind::ADJACENCY_DATA,
        &bytes(5, 7000),
        Some("provenance/ingest"),
    )
    .unwrap();
    w.commit().unwrap();
    // A section appended but never committed, left behind by a "crash".
    w.add_section("abandoned", kind(0x8000_0002), &bytes(6, 3000), None)
        .unwrap();
    let grown = w.into_sink();
    let file = Container::open(grown).unwrap();
    let expected = contents(&file);
    let reclaimable = file.reclaimable_bytes();
    assert!(reclaimable >= 3000 + 5000);

    let compacted = compact(&file, Mem::default(), |_| true).unwrap();
    let small = Container::open(compacted).unwrap();
    assert_eq!(small.generation(), 1);
    assert_eq!(contents(&small), expected);
    small.verify_all().unwrap();
    assert_eq!(small.reclaimable_bytes(), 0);
    assert_eq!(
        small.source().len() + reclaimable,
        file.source().len(),
        "compaction reclaims exactly what reclaimable_bytes reports"
    );
    let hashes = |c: &Container<Mem>| {
        c.entries()
            .iter()
            .map(|e| (e.name.clone(), e.hash, e.kind, e.provenance.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(hashes(&small), hashes(&file));
}

/// Each change the specification forbids is refused for its reason and changes nothing:
/// a name taken, empty or past 1024 bytes; a provenance reference to no section or to a
/// section that is not a record; a record given as a section; a record still referred
/// to, or a missing section, removed; and the names and the manifest kind reserved for
/// segments, which 1.0 does not write.
#[test]
fn the_writer_refuses_what_the_specification_forbids() {
    type Change = fn(&mut Writer<Mem>) -> Result<Entry, ContainerError>;
    type Matches = fn(&ContainerError) -> bool;
    let k = kind(0x8000_0000);
    let cases: [(Change, Matches); 11] = [
        (
            |w| w.add_section("ids.header", kind(0x8000_0000), b"", None),
            |e| matches!(e, ContainerError::NameTaken(_)),
        ),
        (
            |w| w.add_section("", kind(0x8000_0000), b"", None),
            |e| matches!(e, ContainerError::InvalidName),
        ),
        (
            |w| w.add_section(&"n".repeat(1025), kind(0x8000_0000), b"", None),
            |e| matches!(e, ContainerError::InvalidName),
        ),
        (
            |w| w.add_section("a", kind(0x8000_0000), b"", Some("nope")),
            |e| matches!(e, ContainerError::NoSuchSection(_)),
        ),
        (
            |w| w.add_section("a", kind(0x8000_0000), b"", Some("x.unknown")),
            |e| matches!(e, ContainerError::NotProvenance(_)),
        ),
        (
            |w| w.add_section("a", Kind::PROVENANCE, b"", None),
            |e| matches!(e, ContainerError::NotProvenance(_)),
        ),
        (
            |w| w.remove("provenance/ingest"),
            |e| matches!(e, ContainerError::StillReferenced { .. }),
        ),
        (
            |w| w.remove("nope"),
            |e| matches!(e, ContainerError::NoSuchSection(_)),
        ),
        (
            |w| {
                w.add_section(
                    "seg/0000002a/adjacency.out.index",
                    kind(0x8000_0000),
                    b"",
                    None,
                )
            },
            |e| matches!(e, ContainerError::Reserved(_)),
        ),
        (
            |w| w.add_section("segments", Kind::SEGMENTS, b"", None),
            |e| matches!(e, ContainerError::Reserved(_)),
        ),
        (
            |w| {
                w.add_provenance("p", &Provenance::default())
                    .and_then(|_| w.add_provenance("p", &Provenance::default()))
            },
            |e| matches!(e, ContainerError::NameTaken(_)),
        ),
    ];
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    for (i, (change, matches)) in cases.into_iter().enumerate() {
        let error = change(&mut w).unwrap_err();
        assert!(matches(&error), "case {i}: {error:?}");
    }
    assert_eq!(Kind::new(0), None);
    // `.events` sections (kind 5) are part of 1.0.
    assert!(Kind::ADJACENCY_EVENTS.is_known());
    // Nothing above changed what the file holds, but the one record of the last case
    // and the name of 1024 bytes, the longest.
    w.add_section(&"n".repeat(1024), k, b"", None).unwrap();
    assert_eq!(w.commit().unwrap(), 2);
    let names: Vec<String> = w.entries().map(|e| e.name.to_string()).collect();
    let mut expected: Vec<String> = Container::open(Mem::new(base_file()))
        .unwrap()
        .entries()
        .iter()
        .map(|e| e.name.to_string())
        .chain(["n".repeat(1024), "p".to_owned()])
        .collect();
    expected.sort();
    assert_eq!(names, expected);
    // A commit with nothing new writes nothing.
    let len = w.sink().len();
    assert_eq!(w.commit().unwrap(), 2);
    assert_eq!(w.sink().len(), len);
}

#[test]
fn an_empty_container_is_valid() {
    let mut w = Writer::create(Mem::default()).unwrap();
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    assert!(file.entries().is_empty());
    assert_eq!(file.source().len(), 8192 + 4096);
}

// ---------------------------------------------------------------------------------
// Header patching, to make files that a later version or a damaged disk would make.

/// Rewrites header block `block` with `edit` and fixes its hash.
fn patch_header(file: &mut [u8], block: usize, edit: impl FnOnce(&mut [u8])) {
    let b = &mut file[block * 4096..block * 4096 + 128];
    edit(b);
    let own = blake3::hash(&b[..96]);
    b[96..128].copy_from_slice(own.as_bytes());
}

/// The block holding the newest commit.
fn newest_block(file: &[u8]) -> usize {
    let generation = |i: usize| {
        let b = &file[i * 4096..i * 4096 + 128];
        if b[..8] == *b"\x89EGRAPH\n" && blake3::hash(&b[..96]).as_bytes()[..] == b[96..128] {
            u64::from_le_bytes(b[24..32].try_into().unwrap())
        } else {
            0
        }
    };
    usize::from(generation(1) > generation(0))
}

/// Rewrites the newest table of contents with `edit` and fixes its hash and the
/// header's.
fn patch_toc(file: &mut [u8], edit: impl FnOnce(&mut [u8])) {
    let block = newest_block(file);
    let h = &file[block * 4096..];
    let at = usize::try_from(u64::from_le_bytes(h[48..56].try_into().unwrap())).unwrap();
    let len = usize::try_from(u64::from_le_bytes(h[56..64].try_into().unwrap())).unwrap();
    edit(&mut file[at..at + len]);
    let hash = *blake3::hash(&file[at..at + len]).as_bytes();
    patch_header(file, block, |b| b[64..96].copy_from_slice(&hash));
}

/// A header that points at its table of contents somewhere it cannot be is refused
/// for that reason, before the table is read: not at a block boundary, inside the
/// header blocks, shorter than the table's own header, above the 16 MiB a reader
/// accepts, or ending past 2^64. A table of exactly 16 MiB passes that check.
#[test]
fn a_table_of_contents_where_none_can_be_is_refused_before_it_is_read() {
    let base = base_file();
    let opened = |edit: &dyn Fn(&mut [u8])| {
        let mut file = base.clone();
        let block = newest_block(&file);
        patch_header(&mut file, block, |b| edit(b));
        match Container::open(Mem::new(file)) {
            Err(e) => e.to_string(),
            Ok(_) => "opened".to_owned(),
        }
    };
    let offset = |x: u64| move |b: &mut [u8]| b[48..56].copy_from_slice(&x.to_le_bytes());
    let len = |x: u64| move |b: &mut [u8]| b[56..64].copy_from_slice(&x.to_le_bytes());
    type Edit<'e> = &'e dyn Fn(&mut [u8]);
    let cases: [(Edit<'_>, &str); 6] = [
        (&offset(3 * 4096 + 8), "not at a block boundary"),
        (&offset(4096), "not at a block boundary"),
        (&len(31), "shorter than its header"),
        (&len(MAX_TOC_BYTES + 1), "larger than the 16 MiB"),
        (&offset(u64::MAX - 4095), "ends past 2^64"),
        (&len(1 << 40), "larger than the 16 MiB"),
    ];
    for (edit, why) in cases {
        let e = opened(edit);
        assert!(e.contains(why), "{why}: {e}");
    }
    let e = opened(&len(MAX_TOC_BYTES));
    assert!(!e.contains("16 MiB"), "{e}");
    // A table at a good place, with the hash of its bytes, but no magic.
    let mut file = base.clone();
    patch_toc(&mut file, |toc| toc[0] ^= 1);
    let e = Container::open(Mem::new(file)).err().map(|e| e.to_string());
    assert!(
        e.as_deref().is_some_and(|e| e.contains("no magic")),
        "{e:?}"
    );
}

/// Each limit of a container is its last accepted value, on both sides: a section name
/// of 1024 bytes and a provenance record of 16 MiB are written and read back; one byte
/// more is refused. A table entry with an empty name, or entries of a size that is not
/// a multiple of 8, are refused for that reason.
#[test]
fn each_limit_of_a_container_is_accepted_and_one_past_it_refused() {
    let long = "n".repeat(1024);
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_section(&long, Kind::PRIVATE, b"x", None).unwrap();
    assert!(
        w.add_section(&format!("{long}m"), Kind::PRIVATE, b"x", None)
            .is_err()
    );
    let with_value = |n: usize| Provenance {
        parameters: [("k".to_owned(), "v".repeat(n))].into(),
        ..Provenance::default()
    };
    w.add_provenance("p0", &with_value(0)).unwrap();
    let overhead = usize::try_from(w.get("p0").unwrap().len).unwrap();
    let most = usize::try_from(MAX_PROVENANCE_BYTES).unwrap() - overhead;
    w.add_provenance("p", &with_value(most)).unwrap();
    assert_eq!(w.get("p").unwrap().len, MAX_PROVENANCE_BYTES);
    assert!(matches!(
        w.add_provenance("q", &with_value(most + 1)),
        Err(ContainerError::TooLarge(_))
    ));
    w.commit().unwrap();
    let file = w.into_sink().into_inner();
    let opened = Container::open(Mem::new(file.clone())).unwrap();
    assert!(opened.get(&long).is_some());
    assert_eq!(
        opened.read_provenance("p").unwrap().parameters["k"].len(),
        most
    );
    let refused = |edit: &dyn Fn(&mut [u8])| {
        let mut file = file.clone();
        patch_toc(&mut file, |toc| edit(toc));
        Container::open(Mem::new(file))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    // The first entry's name length, then the entry size.
    let e = refused(&|toc| toc[32 + 60..32 + 64].copy_from_slice(&0_u32.to_le_bytes()));
    assert!(e.contains("empty or longer"), "{e}");
    let e = refused(&|toc| toc[12..16].copy_from_slice(&76_u32.to_le_bytes()));
    assert!(e.contains("entries have an invalid size"), "{e}");
}

/// A table of contents of exactly 16 MiB is written and read back; one byte more is
/// refused when the commit encodes it. 32 header bytes, 80 an entry, and the names.
#[test]
fn a_table_of_contents_of_16_mib_is_the_largest() {
    let n = 15_400_usize;
    let names = usize::try_from(MAX_TOC_BYTES).unwrap() - 32 - ENTRY * n;
    let (short, longer) = (names / n, names % n);
    for extra in [0, 1] {
        let mut w = Writer::create(Mem::default()).unwrap();
        for i in 0..n {
            let len = short + usize::from(i < longer + extra);
            let name = format!("{i:06}{}", "x".repeat(len - 6));
            w.add_section(&name, Kind::PRIVATE, &[], None).unwrap();
        }
        if extra == 0 {
            w.commit().unwrap();
            let opened = Container::open(w.into_sink()).unwrap();
            assert_eq!(opened.entries().len(), n);
        } else {
            assert!(matches!(w.commit(), Err(ContainerError::TooLarge(_))));
        }
    }
}

/// A source that fails while the padding after the table of contents is read gives
/// that failure, not a claim that the padding is damaged.
#[test]
fn a_failed_read_of_the_padding_is_a_read_error() {
    let file = base_file();
    let h = &file[newest_block(&file) * 4096..];
    let toc_end = u64::from_le_bytes(h[48..56].try_into().unwrap())
        + u64::from_le_bytes(h[56..64].try_into().unwrap());
    let source = Failing {
        inner: Mem::new(file),
        bad: toc_end..u64::MAX,
    };
    let opened = Container::open(source).unwrap();
    assert!(matches!(
        opened.verify_all(),
        Err(ContainerError::Read(ReadError::Backend(_)))
    ));
}

/// Each file a reader must not read is refused at open for its own reason, and a writer
/// refuses it the same way: what is not a container or was never committed; required
/// feature bits it does not know (bit 0, `segments`, is reserved: a file built by appends
/// is never read as its base run alone); a segment manifest or a `seg/` name without that
/// bit (damage, so that no reader, writer or `compact` meets one in a file it accepts); a
/// later major version, also in the block beside a valid one (it may hold the newest
/// commit, which an update would destroy); the other byte order; a damaged table of
/// contents with no older commit.
#[test]
fn a_file_a_reader_must_not_read_is_refused_for_its_reason() {
    type Matches = fn(&ContainerError) -> bool;
    let header = |file: Vec<u8>, block: usize, edit: &dyn Fn(&mut [u8])| {
        let mut file = file;
        patch_header(&mut file, block, |b| edit(b));
        file
    };
    let toc = |edit: &dyn Fn(&mut [u8])| {
        let mut file = base_file();
        patch_toc(&mut file, |t| edit(t));
        file
    };
    let damaged_toc = {
        let mut file = base_file();
        let at = file.len() - 4096 + 40;
        file[at] ^= 1;
        file
    };
    let never_committed = Writer::create(Mem::default())
        .unwrap()
        .into_sink()
        .into_inner();
    let cases: [(&str, Vec<u8>, Matches, &str); 13] = [
        (
            "empty",
            Vec::new(),
            |e| matches!(e, ContainerError::NotAContainer),
            "not an Everygraph graph file",
        ),
        (
            "zeros",
            vec![0; 20_000],
            |e| matches!(e, ContainerError::NotAContainer),
            "not an Everygraph graph file",
        ),
        (
            "never committed",
            never_committed,
            |e| matches!(e, ContainerError::NotAContainer),
            "not an Everygraph graph file",
        ),
        (
            "an unknown required bit",
            header(base_file(), 0, &|b| b[32] = 0b100),
            |e| matches!(e, ContainerError::UnsupportedFeatures { required: 0b100 }),
            "does not have (bits 0x4)",
        ),
        (
            "the segments bit",
            header(base_file(), 0, &|b| b[32] = 1),
            |e| matches!(e, ContainerError::UnsupportedFeatures { required } if *required == REQUIRED_SEGMENTS),
            "built by appends (segments)",
        ),
        (
            "a manifest without the segments bit",
            toc(&|t| {
                t[32 + 4 * ENTRY..32 + 4 * ENTRY + 4]
                    .copy_from_slice(&Kind::SEGMENTS.code().to_le_bytes());
            }),
            |e| matches!(e, ContainerError::Corrupt(_)),
            "damaged",
        ),
        (
            "a seg/ name without the segments bit",
            toc(&|t| {
                let end = t.len();
                assert_eq!(&t[end - 9..], b"x.unknown");
                t[end - 9..].copy_from_slice(b"seg/known");
            }),
            |e| matches!(e, ContainerError::Corrupt(_)),
            "damaged",
        ),
        (
            "a later number",
            header(base_file(), 0, &|b| b[14] += 1),
            |e| matches!(e, ContainerError::UnsupportedVersion { .. }),
            "a later version of Everygraph wrote the graph file",
        ),
        (
            "an earlier number",
            header(base_file(), 0, &|b| b[14] -= 1),
            |e| matches!(e, ContainerError::UnsupportedVersion { .. }),
            "an earlier version of Everygraph wrote the graph file",
        ),
        (
            "the number of the files from before the first number",
            header(base_file(), 0, &|b| {
                b[12..16].copy_from_slice(&[1, 0, 0, 0]);
            }),
            |e| matches!(e, ContainerError::UnsupportedVersion { .. }),
            "an earlier version of Everygraph wrote the graph file: it has format 1.0",
        ),
        (
            "a later number beside a valid block",
            header(two_commits(), 1, &|b| b[14] += 1),
            |e| matches!(e, ContainerError::UnsupportedVersion { .. }),
            "a later version",
        ),
        (
            "big-endian",
            header(base_file(), 0, &|b| b[8..12].reverse()),
            |e| matches!(e, ContainerError::UnsupportedByteOrder),
            "big-endian",
        ),
        (
            "a damaged table and no older commit",
            damaged_toc,
            |e| matches!(e, ContainerError::Corrupt(_)),
            "damaged",
        ),
    ];
    for (what, file, matches, says) in cases {
        let Err(opened) = Container::open(Mem::new(file.clone())) else {
            panic!("{what}: opened");
        };
        assert!(matches(&opened), "{what}: {opened:?}");
        assert!(opened.to_string().contains(says), "{what}: {opened}");
        let Err(updated) = Writer::update(Mem::new(file)) else {
            panic!("{what}: updated");
        };
        assert_eq!(updated.to_string(), opened.to_string(), "{what}");
    }
}

/// Optional feature bits a reader does not know are read, and kept by an update and by
/// a compaction.
#[test]
fn unknown_optional_features_are_kept() {
    let mut file = base_file();
    patch_header(&mut file, 0, |b| b[40] = 1);
    let opened = Container::open(Mem::new(file.clone())).unwrap();
    assert_eq!(opened.optional_features(), 1);
    let mut w = Writer::update(Mem::new(file)).unwrap();
    w.add_section("more", kind(0x8000_0000), b"x", None)
        .unwrap();
    w.commit().unwrap();
    let opened = Container::open(w.into_sink()).unwrap();
    assert_eq!(opened.optional_features(), 1);
    assert_eq!(
        compact(&opened, Mem::default(), |_| true)
            .map(|s| Container::open(s).unwrap().optional_features())
            .unwrap(),
        1
    );
}

#[test]
fn a_section_with_an_unknown_codec_is_listed_verified_and_copied_but_not_read() {
    let mut file = base_file();
    // Entries are sorted by name; entry 4 is "x.unknown". Its codec is at byte 4.
    patch_toc(&mut file, |toc| toc[32 + 4 * ENTRY + 4] = 9);
    let opened = Container::open(Mem::new(file)).unwrap();
    let e = opened.get("x.unknown").unwrap();
    assert_eq!(e.codec, Codec::new(9));
    assert!(!e.codec.is_known());
    assert!(Codec::NONE.is_known());
    opened.verify("x.unknown").unwrap();
    assert!(matches!(
        opened.section("x.unknown"),
        Err(ContainerError::UnsupportedCodec { .. })
    ));
    let copy = Container::open(compact(&opened, Mem::default(), |_| true).unwrap()).unwrap();
    assert_eq!(copy.get("x.unknown").unwrap().codec, Codec::new(9));
    copy.verify_all().unwrap();
}

#[test]
fn damage_is_detected_and_never_copied() {
    let file = base_file();
    let opened = Container::open(Mem::new(file.clone())).unwrap();
    let data = opened.get("adjacency.out.data").unwrap().clone();
    let at = |x: u64| usize::try_from(x).unwrap();

    let mut damaged = file.clone();
    damaged[at(data.offset + 100)] ^= 1;
    let c = Container::open(Mem::new(damaged)).unwrap();
    assert!(matches!(
        c.verify("adjacency.out.data"),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));
    assert!(matches!(
        c.verify_all(),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));
    assert!(matches!(
        compact(&c, Mem::default(), |_| true),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));

    // Non-zero padding is damage too.
    let mut damaged = file.clone();
    damaged[at(data.offset + data.len + 3)] = 1;
    let c = Container::open(Mem::new(damaged)).unwrap();
    assert!(matches!(
        c.verify("adjacency.out.data"),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));

    // A damaged provenance record is refused, not misread.
    let record = opened.get("provenance/ingest").unwrap().clone();
    let mut damaged = file.clone();
    damaged[at(record.offset + 20)] ^= 0x40;
    let c = Container::open(Mem::new(damaged)).unwrap();
    assert!(matches!(
        c.provenance("adjacency.out.data"),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));
}

#[test]
fn a_damaged_newest_table_falls_back_to_the_older_commit() {
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    w.add_section("late", kind(0x8000_0000), &bytes(8, 100), None)
        .unwrap();
    w.commit().unwrap();
    let mut file = w.into_sink().into_inner();
    let newest = Container::open(Mem::new(file.clone())).unwrap();
    let toc = usize::try_from(newest.committed_len()).unwrap() - 4096;
    file[toc + 40] ^= 1;
    let opened = Container::open(Mem::new(file.clone())).unwrap();
    assert_eq!(opened.generation(), 1);
    assert_eq!(opened.recovered_from(), Some(2));
    assert!(opened.get("late").is_none());
    opened.verify_all().unwrap();
    // An update would write over the newer commit: refused unless asked for.
    assert!(matches!(
        Writer::update(Mem::new(file.clone())),
        Err(ContainerError::Recovered)
    ));
    let mut w = Writer::update_recovered(Mem::new(file)).unwrap();
    w.add_section("again", kind(0x8000_0000), &bytes(9, 100), None)
        .unwrap();
    assert_eq!(w.commit().unwrap(), 2);
    let opened = Container::open(w.into_sink()).unwrap();
    assert_eq!(opened.recovered_from(), None);
    assert!(opened.get("again").is_some());
    opened.verify_all().unwrap();
}

/// `base_file` with a second commit (generation 2, in header block 1).
fn two_commits() -> Vec<u8> {
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    w.add_section("late", kind(0x8000_0000), &bytes(8, 100), None)
        .unwrap();
    assert_eq!(w.commit().unwrap(), 2);
    w.into_sink().into_inner()
}

#[test]
fn one_unreadable_header_block_does_not_hide_the_other() {
    let file = two_commits();
    // Block 1 (the newest commit) cannot be read: block 0's commit opens, flagged.
    let opened = Container::open(Failing {
        inner: Mem::new(file.clone()),
        bad: 4096..4224,
    })
    .unwrap();
    assert_eq!(opened.generation(), 1);
    assert_eq!(opened.unreadable_block(), Some(1));
    opened.verify_all().unwrap();
    // Block 0 cannot be read: block 1's commit, the newest, opens, still flagged.
    let opened = Container::open(Failing {
        inner: Mem::new(file.clone()),
        bad: 0..128,
    })
    .unwrap();
    assert_eq!(opened.generation(), 2);
    assert_eq!(opened.unreadable_block(), Some(0));
    // Neither: the read error.
    assert!(matches!(
        Container::open(Failing {
            inner: Mem::new(file),
            bad: 0..8192,
        }),
        Err(ContainerError::Read(ReadError::Backend(_)))
    ));
}

#[test]
fn an_unreadable_newest_table_opens_the_older_commit_and_an_update_needs_consent() {
    let file = two_commits();
    let newest = Container::open(Mem::new(file.clone())).unwrap();
    let toc = newest.committed_len() - 4096;
    let failing = || Failing {
        inner: Mem::new(file.clone()),
        bad: toc..toc + 1,
    };
    let opened = Container::open(failing()).unwrap();
    assert_eq!(opened.generation(), 1);
    assert_eq!(opened.recovered_from(), Some(2));
    // A writer would overwrite the commit it could not read: refused unless asked.
    assert!(matches!(
        Writer::update(failing()),
        Err(ContainerError::Recovered)
    ));
    // The same for an unreadable header block.
    let unreadable = Failing {
        inner: Mem::new(file.clone()),
        bad: 4096..4224,
    };
    assert!(matches!(
        Writer::update(unreadable),
        Err(ContainerError::Recovered)
    ));
    let mut w = Writer::update_recovered(failing()).unwrap();
    w.add_section("again", kind(0x8000_0000), b"x", None)
        .unwrap();
    assert_eq!(w.commit().unwrap(), 2);
    let file = w.into_sink().inner;
    let opened = Container::open(file).unwrap();
    assert!(opened.get("again").is_some() && opened.get("late").is_none());
}

#[test]
fn the_generation_counter_cannot_wrap() {
    let mut file = base_file();
    patch_header(&mut file, 0, |b| {
        b[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
    });
    let before = file.clone();
    let mut w = Writer::update(Mem::new(file)).unwrap();
    assert_eq!(w.generation(), u64::MAX);
    w.add_section("more", kind(0x8000_0000), b"x", None)
        .unwrap();
    assert!(matches!(
        w.commit(),
        Err(ContainerError::GenerationExhausted)
    ));
    // Nothing a reader sees has changed: the same commit, the same header bytes.
    let after = w.into_sink().into_inner();
    assert_eq!(after[..8192], before[..8192]);
    let opened = Container::open(Mem::new(after)).unwrap();
    assert_eq!(opened.generation(), u64::MAX);
    assert!(opened.get("more").is_none());
    // Generation 0 is never valid.
    let mut file = base_file();
    patch_header(&mut file, 0, |b| b[24..32].fill(0));
    assert!(matches!(
        Container::open(Mem::new(file)),
        Err(ContainerError::NotCommitted)
    ));
}

#[test]
fn on_a_tie_block_0_wins() {
    let mut file = two_commits();
    // Both blocks at generation 2: block 0 holds the first commit's table.
    patch_header(&mut file, 0, |b| {
        b[24..32].copy_from_slice(&2u64.to_le_bytes());
    });
    // If block 0's table is unusable, block 1 opens, flagged, and an update needs
    // consent, although the generations are equal.
    let mut broken = file.clone();
    let toc = usize::try_from(u64::from_le_bytes(broken[48..56].try_into().unwrap())).unwrap();
    broken[toc + 40] ^= 1;
    let fallback = Container::open(Mem::new(broken.clone())).unwrap();
    assert!(fallback.get("late").is_some());
    assert_eq!(fallback.recovered_from(), Some(2));
    assert!(matches!(
        Writer::update(Mem::new(broken)),
        Err(ContainerError::Recovered)
    ));
    let opened = Container::open(Mem::new(file)).unwrap();
    assert_eq!(opened.generation(), 2);
    assert!(opened.get("late").is_none(), "block 1's table was used");
    assert_eq!(
        contents(&opened),
        contents(&Container::open(Mem::new(base_file())).unwrap())
    );
}

#[test]
fn a_commit_after_an_abandoned_tail_overwrites_it_and_cuts_it_off() {
    // A writer appended 30 KB and never committed (a crash, or a dropped writer).
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    w.add_section("abandoned", kind(0x8000_0002), &[0xAB; 30_000], None)
        .unwrap();
    let with_tail = w.into_sink();
    // The next writer commits a small section over the start of that tail.
    let mut w = Writer::update(with_tail).unwrap();
    w.add_section("small", kind(0x8000_0002), &bytes(10, 50), None)
        .unwrap();
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    // The table's padding was written, not inherited from the tail, and the tail
    // past the table is gone.
    file.verify_all().unwrap();
    assert_eq!(file.source().len(), file.committed_len());
    assert!(file.get("abandoned").is_none());
}

// ---------------------------------------------------------------------------------
// The cost of opening.

#[test]
fn opening_costs_one_header_read_and_one_table_read() {
    let mut w = Writer::update(Mem::new(base_file())).unwrap();
    for i in 0..50 {
        w.add_section(
            &format!("results/{i}"),
            kind(0x8000_0000),
            &bytes(i, 64),
            None,
        )
        .unwrap();
    }
    w.commit().unwrap();
    let source = Counting::new(w.into_sink());
    let file = Container::open(&source).unwrap();
    assert_eq!(file.entries().len(), 55);
    // 4,224 bytes of header, and the table: 32 + 55 × 80 bytes plus the names.
    let names: u64 = file.entries().iter().map(|e| e.name.len() as u64).sum();
    assert_eq!(
        source.counts(),
        (2, 4096 + 128 + 32 + 55 * ENTRY as u64 + names)
    );
}

/// A file of `len` bytes that holds `pieces` and zeros elsewhere, without the zeros in
/// memory.
struct Sparse {
    len: u64,
    pieces: Vec<(u64, Vec<u8>)>,
}

impl ByteSource for Sparse {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let end = offset + buf.len() as u64;
        assert!(end <= self.len);
        buf.fill(0);
        for (at, bytes) in &self.pieces {
            let (lo, hi) = (offset.max(*at), end.min(at + bytes.len() as u64));
            if lo < hi {
                // Positions in the file stay `u64` (they pass 4 GiB); only the distances
                // inside `buf` and `bytes` become `usize`.
                let index = |x: u64| usize::try_from(x).unwrap();
                let (dst, src, n) = (index(lo - offset), index(lo - at), index(hi - lo));
                buf[dst..dst + n].copy_from_slice(&bytes[src..src + n]);
            }
        }
        Ok(())
    }
}

/// Opening a file of 15 GB, three sections of 5 GB and the table of contents past
/// 4 GiB, costs the same two reads. The i686 run of `tools/gate.sh full` runs it on a
/// 32-bit target, where it checks that no position the reader handles goes through
/// `usize`.
#[test]
fn opening_a_15_gb_file_costs_the_same_two_reads() {
    let mut w = Writer::create(Mem::default()).unwrap();
    for name in ["adjacency.out.data", "adjacency.out.index", "ids.keys"] {
        w.add_section(name, Kind::ID_DICTIONARY, b"x", None)
            .unwrap();
    }
    w.commit().unwrap();
    let mut file = w.into_sink().into_inner();
    let block = newest_block(&file);
    let h = &file[block * 4096..];
    let toc_at = usize::try_from(u64::from_le_bytes(h[48..56].try_into().unwrap())).unwrap();
    let toc_len = usize::try_from(u64::from_le_bytes(h[56..64].try_into().unwrap())).unwrap();
    let mut toc = file[toc_at..toc_at + toc_len].to_vec();
    // Each section 5 GB, then at least 16 zero bytes, 8 bytes for each 4096 of it, and 8 for
    // each 4096 of those, to a multiple of 4096.
    let len = 5_000_000_000_u64;
    let values = 8 * (1_220_704 + 2_385);
    let padded = |x: u64| x.div_ceil(4096) * 4096;
    let mut offset = 8192_u64;
    for i in 0..3 {
        let entry = &mut toc[32 + ENTRY * i..];
        entry[8..16].copy_from_slice(&offset.to_le_bytes());
        entry[16..24].copy_from_slice(&len.to_le_bytes());
        offset = padded(offset + len + 16 + values);
    }
    let toc_offset = offset;
    assert!(toc_offset > u64::from(u32::MAX));
    let toc_hash = *blake3::hash(&toc).as_bytes();
    patch_header(&mut file, block, |b| {
        b[48..56].copy_from_slice(&toc_offset.to_le_bytes());
        b[64..96].copy_from_slice(&toc_hash);
    });
    let source = Counting::new(Sparse {
        len: padded(toc_offset + toc_len as u64 + 16),
        pieces: vec![(0, file[..8192].to_vec()), (toc_offset, toc)],
    });
    assert!((15_029_000_000..15_030_000_000).contains(&source.len()));
    let opened = Container::open(&source).unwrap();
    let placed: Vec<(&str, u64, u64)> = opened
        .entries()
        .iter()
        .map(|e| (&*e.name, e.offset, e.len))
        .collect();
    assert_eq!(
        placed,
        [
            ("adjacency.out.data", 8192, len),
            ("adjacency.out.index", 5_009_793_024, len),
            ("ids.keys", 10_019_577_856, len)
        ]
    );
    assert_eq!(source.counts().0, 2);
}

// ---------------------------------------------------------------------------------
// Crash injection.

/// One operation on a sink.
#[derive(Clone, Debug)]
enum Op {
    Write(u64, Vec<u8>),
    SetLen(u64),
    Sync,
}

/// A sink that records every operation.
struct Recording {
    image: Mem,
    ops: Vec<Op>,
}

impl Recording {
    fn new(image: Vec<u8>) -> Self {
        Self {
            image: Mem::new(image),
            ops: Vec::new(),
        }
    }

    fn record(&mut self, op: Op) -> Result<(), WriteError> {
        apply(&mut self.image, &op);
        self.ops.push(op);
        Ok(())
    }
}

impl ByteSource for Recording {
    fn len(&self) -> u64 {
        self.image.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.image.read_at(offset, buf)
    }
}

impl ByteSink for Recording {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.record(Op::Write(offset, data.to_vec()))
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.record(Op::SetLen(len))
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.record(Op::Sync)
    }
}

fn apply(image: &mut Mem, op: &Op) {
    match op {
        Op::Write(at, data) => image.write_at(*at, data).unwrap(),
        Op::SetLen(len) => image.set_len(*len).unwrap(),
        Op::Sync => {}
    }
}

/// Whether `op` writes a header block (the commit point).
fn is_flip(op: &Op) -> bool {
    matches!(op, Op::Write(at, data) if *at < 8192 && data.len() == 128)
}

/// How a pending (not yet synced) operation reached the disk in one crash image.
#[derive(Clone, Copy, Debug)]
enum Fate {
    Lost,
    Whole,
    /// Only the first `n` bytes of a write.
    Prefix(usize),
    /// Only the 512-byte sectors (counted from the start of the file) whose bit is set.
    Sectors(u64),
    /// The write's bytes replaced by garbage (seeded), not zeros: what a device may
    /// leave in a range written but never synced.
    Garbage(u64),
}

/// Applies `op` with `fate`; returns whether it reached the disk whole.
fn apply_with(image: &mut Mem, op: &Op, fate: Fate) -> bool {
    match (op, fate) {
        (_, Fate::Lost) => false,
        (_, Fate::Whole) => {
            apply(image, op);
            true
        }
        (Op::Write(at, data), Fate::Prefix(n)) => {
            image.write_at(*at, &data[..n.min(data.len())]).unwrap();
            // What is lost may be what was there: a hash that ends with a zero byte.
            image.slice(*at..*at + data.len() as u64) == Some(&data[..])
        }
        (Op::Write(at, data), Fate::Sectors(mask)) => {
            let mut whole = true;
            let mut i = 0;
            while i < data.len() {
                let abs = *at + i as u64;
                let sector_end = (abs / 512 + 1) * 512;
                let n = usize::try_from(sector_end - abs)
                    .unwrap()
                    .min(data.len() - i);
                if mask >> ((abs / 512) % 64) & 1 == 1 {
                    image.write_at(abs, &data[i..i + n]).unwrap();
                } else {
                    whole = false;
                }
                i += n;
            }
            whole
        }
        (Op::Write(at, data), Fate::Garbage(seed)) => {
            image.write_at(*at, &bytes(seed, data.len())).unwrap();
            false
        }
        (_, _) => {
            apply(image, op);
            true
        }
    }
}

/// Every crash image of `ops` applied to `start` that the sink contract allows when
/// the crash happens before operation `k`: what was synced is there; of what followed,
/// any part may be.
fn crash_images(start: &[u8], ops: &[Op], k: usize, rng: &mut SplitMix64) -> Vec<(Mem, Vec<bool>)> {
    let pending = &ops[synced_before(ops, k)..k];
    let mut fates: Vec<Vec<Fate>> = Vec::new();
    let n = pending.len();
    // The process was killed: everything written is there.
    fates.push(vec![Fate::Whole; n]);
    // Power was lost: nothing, each prefix in order and each suffix (the first writes
    // lost), each operation alone, each operation torn or turned to garbage, random
    // subsets with torn sectors and garbage.
    fates.push(vec![Fate::Lost; n]);
    for p in 1..n {
        fates.push(
            (0..n)
                .map(|i| if i < p { Fate::Whole } else { Fate::Lost })
                .collect(),
        );
        // And the reverse: the writes issued first lost, the later ones on the disk.
        fates.push(
            (0..n)
                .map(|i| if i < p { Fate::Lost } else { Fate::Whole })
                .collect(),
        );
    }
    for (i, op) in pending.iter().enumerate() {
        fates.push(
            (0..n)
                .map(|j| if j == i { Fate::Whole } else { Fate::Lost })
                .collect(),
        );
        if let Op::Write(_, data) = op {
            // A header write is torn at every byte (a tear inside bytes 8..16 must
            // read as torn, not as a foreign file); other writes at three places.
            let cuts: Vec<usize> = if is_flip(op) {
                (0..data.len()).collect()
            } else {
                vec![1, data.len() / 2, data.len().saturating_sub(1)]
            };
            let torn = cuts
                .into_iter()
                .map(Fate::Prefix)
                .chain([Fate::Garbage(rng.next_u64())]);
            for fate in torn {
                fates.push(
                    (0..n)
                        .map(|j| match j.cmp(&i) {
                            std::cmp::Ordering::Less => Fate::Whole,
                            std::cmp::Ordering::Equal => fate,
                            std::cmp::Ordering::Greater => Fate::Lost,
                        })
                        .collect(),
                );
            }
        }
    }
    // Every pair of writes alone: most crash bugs need one or two writes of the
    // unsynced window to reach the disk (LeBlanc et al., EuroSys'23, "Chipmunk").
    for i in 0..n {
        for j in i + 1..n {
            fates.push(
                (0..n)
                    .map(|x| {
                        if x == i || x == j {
                            Fate::Whole
                        } else {
                            Fate::Lost
                        }
                    })
                    .collect(),
            );
        }
    }
    for _ in 0..12 {
        fates.push(
            (0..n)
                .map(|_| match rng.below(5) {
                    0 => Fate::Lost,
                    1 => Fate::Whole,
                    2 => Fate::Garbage(rng.next_u64()),
                    _ => Fate::Sectors(rng.next_u64()),
                })
                .collect(),
        );
    }
    fates
        .into_iter()
        .map(|fate| crash_image(start, ops, k, &fate))
        .collect()
}

/// The index after the last sync before operation `k`.
fn synced_before(ops: &[Op], k: usize) -> usize {
    ops[..k]
        .iter()
        .rposition(|op| matches!(op, Op::Sync))
        .map_or(0, |s| s + 1)
}

/// The crash image of `ops` applied to `start`, the crash happening before operation `k`,
/// each pending operation meeting its `fate`; and whether each operation reached the
/// disk whole.
fn crash_image(start: &[u8], ops: &[Op], k: usize, fate: &[Fate]) -> (Mem, Vec<bool>) {
    let synced = synced_before(ops, k);
    let mut image = Mem::new(start.to_vec());
    for op in &ops[..synced] {
        apply(&mut image, op);
    }
    let mut whole = vec![true; synced];
    for (op, f) in ops[synced..k].iter().zip(fate) {
        whole.push(apply_with(&mut image, op, *f));
    }
    (image, whole)
}

/// What a file must read as: the sections of each generation, by name.
type States = BTreeMap<u64, BTreeMap<String, Vec<u8>>>;

/// Runs `script` against a recording sink over `start`, then checks every crash image
/// at every step: the file opens (or, for a file never committed, is refused as
/// such), reads as exactly the newest generation whose header block reached the disk
/// whole, every section verifies, and the file can be updated again.
fn check_crashes(start: Vec<u8>, script: impl Fn(&mut Writer<&mut Recording>) -> States) {
    let mut sink = Recording::new(start.clone());
    let mut states = States::new();
    let first_generation = Container::open(Mem::new(start.clone())).ok().map(|file| {
        states.insert(file.generation(), contents(&file));
        file.generation()
    });
    let committed = {
        let mut writer = if first_generation.is_some() {
            Writer::update(&mut sink).unwrap()
        } else {
            Writer::create(&mut sink).unwrap()
        };
        script(&mut writer)
    };
    let ops = sink.ops.clone();
    // The generation each header write commits, in order.
    let flips: Vec<(usize, u64)> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| is_flip(op))
        .map(|(i, _)| i)
        .zip(committed.keys().copied())
        .collect();
    assert_eq!(flips.len(), committed.len());
    states.extend(committed);
    let mut rng = SplitMix64::new(0x5EED);
    let mut images = 0;
    for k in 0..=ops.len() {
        for (image, whole) in crash_images(&start, &ops, k, &mut rng) {
            images += 1;
            let expected = flips
                .iter()
                .filter(|(i, _)| whole.get(*i).copied().unwrap_or(false))
                .map(|&(_, g)| g)
                .max()
                .or(first_generation);
            let opened = Container::open(image);
            let Some(generation) = expected else {
                assert!(
                    matches!(
                        opened,
                        Err(ContainerError::NotAContainer | ContainerError::NotCommitted)
                    ),
                    "crash before op {k}: a file never committed must be refused as such, got {opened:?}"
                );
                continue;
            };
            let file = opened.unwrap_or_else(|e| panic!("crash before op {k}: {e}"));
            assert_eq!(file.generation(), generation, "crash before op {k}");
            if k == ops.len() {
                // Once `commit` has returned, its state survives any crash.
                assert_eq!(Some(generation), flips.last().map(|f| f.1));
            }
            assert_eq!(file.recovered_from(), None, "crash before op {k}");
            file.verify_all().unwrap();
            assert_eq!(contents(&file), states[&generation], "crash before op {k}");
            // The file can be written again, and the new commit holds everything.
            let mut w = Writer::update(file.source().clone()).unwrap();
            w.add_section("after-crash", kind(0x8000_0009), &bytes(77, 33), None)
                .unwrap();
            w.commit().unwrap();
            let again = Container::open(w.into_sink()).unwrap();
            again.verify_all().unwrap();
            let mut want = states[&generation].clone();
            want.insert("after-crash".into(), bytes(77, 33));
            assert_eq!(contents(&again), want);
        }
    }
    assert!(images > ops.len());
}

#[test]
fn a_crash_at_any_step_of_creating_a_file_leaves_none_or_the_whole_file() {
    check_crashes(Vec::new(), |w| {
        w.add_provenance("p", &record("ingest")).unwrap();
        w.add_section("a", Kind::ADJACENCY_INDEX, &bytes(10, 700), Some("p"))
            .unwrap();
        w.add_section("b", Kind::ADJACENCY_DATA, &bytes(11, 5000), Some("p"))
            .unwrap();
        let generation = w.commit().unwrap();
        let file = Container::open(w.sink().image.clone()).unwrap();
        [(generation, contents(&file))].into_iter().collect()
    });
}

#[test]
fn a_crash_at_any_step_of_an_update_leaves_the_previous_or_the_new_state() {
    check_crashes(base_file(), |w| {
        w.add_provenance("provenance/pagerank", &record("pagerank"))
            .unwrap();
        w.add_section(
            "results/pagerank",
            kind(0x8000_0001),
            &bytes(12, 6000),
            Some("provenance/pagerank"),
        )
        .unwrap();
        w.remove("x.unknown").unwrap();
        w.remove("adjacency.out.index").unwrap();
        w.add_section(
            "adjacency.out.index",
            Kind::ADJACENCY_INDEX,
            &bytes(13, 400),
            Some("provenance/ingest"),
        )
        .unwrap();
        let generation = w.commit().unwrap();
        let file = Container::open(w.sink().image.clone()).unwrap();
        [(generation, contents(&file))].into_iter().collect()
    });
}

/// An update of the base file: a result and its record, and one section removed.
fn add_a_result(w: &mut Writer<&mut Recording>) -> States {
    w.add_provenance("provenance/pagerank", &record("pagerank"))
        .unwrap();
    w.add_section(
        "results/pagerank",
        kind(0x8000_0001),
        &bytes(14, 5000),
        Some("provenance/pagerank"),
    )
    .unwrap();
    w.remove("x.unknown").unwrap();
    let generation = w.commit().unwrap();
    let file = Container::open(w.sink().image.clone()).unwrap();
    [(generation, contents(&file))].into_iter().collect()
}

/// Storing a result and then replacing it (`Writer::add_result`, spec § 6) are two
/// commits of the protocol: a crash at any step leaves no result, the first or the
/// second, whole.
#[test]
fn a_crash_while_storing_or_replacing_a_result_leaves_one_whole_state() {
    check_crashes(base_file(), |w| {
        let key = ResultKey::new(w.graph_identity().unwrap(), "pagerank", 1, true)
            .unwrap()
            .with("damping", "0.85")
            .unwrap();
        let mut states = States::new();
        for values in [vec![0.5_f64; 900], vec![0.25_f64; 1700]] {
            w.add_result(&key, &Provenance::default(), &values).unwrap();
            let generation = w.commit().unwrap();
            let file = Container::open(w.sink().image.clone()).unwrap();
            let stored = file.find_result(&key).unwrap().unwrap();
            let mut got = vec![0.0; values.len()];
            stored.read(0, &mut got).unwrap();
            assert_eq!(got, values);
            states.insert(generation, contents(&file));
        }
        states
    });
}

#[test]
fn crash_recover_commit_crash() {
    // A first update crashes at every step, as a process kill (its tail stays), a
    // power cut that keeps nothing pending, or one that keeps one pending write, whole,
    // torn half way or, for a header write, turned to garbage (most crash bugs need one
    // write of the window to reach the disk, LeBlanc et al., EuroSys'23); the file is
    // then updated again, and that second update is crash-checked at every step from
    // that image.
    let start = base_file();
    let mut sink = Recording::new(start.clone());
    add_a_result(&mut Writer::update(&mut sink).unwrap());
    let ops = sink.ops.clone();
    for k in 0..=ops.len() {
        let pending = &ops[synced_before(&ops, k)..k];
        let n = pending.len();
        let mut fates = vec![vec![Fate::Whole; n], vec![Fate::Lost; n]];
        for (i, op) in pending.iter().enumerate() {
            let half = match op {
                Op::Write(_, data) => data.len() / 2,
                _ => 0,
            };
            // Garbage in a header block: the second update writes that block and its
            // own tears leave the new magic over the garbage.
            let garbage = is_flip(op).then_some(Fate::Garbage(0x6A12_BA6E ^ k as u64));
            for fate in [Fate::Whole, Fate::Prefix(half)].into_iter().chain(garbage) {
                let mut one = vec![Fate::Lost; n];
                one[i] = fate;
                fates.push(one);
            }
        }
        for fate in fates {
            let (image, _) = crash_image(&start, &ops, k, &fate);
            check_crashes(image.into_inner(), |w| {
                w.add_section("second", kind(0x8000_0003), &bytes(15, 3000), None)
                    .unwrap();
                let generation = w.commit().unwrap();
                let file = Container::open(w.sink().image.clone()).unwrap();
                [(generation, contents(&file))].into_iter().collect()
            });
        }
    }
}

#[test]
fn a_crash_while_committing_to_a_recovered_file_leaves_the_older_or_the_new_commit() {
    // The newest table is damaged (a disk that lied about a sync); the caller accepts
    // the older commit and commits over the damaged one; that commit crashes at every
    // step.
    let mut start = two_commits();
    let toc = usize::try_from(
        Container::open(Mem::new(start.clone()))
            .unwrap()
            .committed_len(),
    )
    .unwrap()
        - 4096;
    start[toc + 40] ^= 1;
    let older = Container::open(Mem::new(start.clone())).unwrap();
    assert_eq!(older.recovered_from(), Some(2));
    let older = contents(&older);
    let mut sink = Recording::new(start.clone());
    let newer = {
        let mut w = Writer::update_recovered(&mut sink).unwrap();
        w.add_section("after", kind(0x8000_0004), &bytes(16, 6000), None)
            .unwrap();
        assert_eq!(w.commit().unwrap(), 2);
        contents(&Container::open(w.sink().image.clone()).unwrap())
    };
    let ops = sink.ops.clone();
    let flip = ops.iter().position(is_flip).unwrap();
    let mut rng = SplitMix64::new(0xFA11);
    for k in 0..=ops.len() {
        for (image, whole) in crash_images(&start, &ops, k, &mut rng) {
            let file = Container::open(image).unwrap_or_else(|e| panic!("op {k}: {e}"));
            file.verify_all().unwrap();
            if whole.get(flip).copied().unwrap_or(false) {
                assert_eq!(file.generation(), 2, "op {k}");
                assert_eq!(file.recovered_from(), None, "op {k}");
                assert_eq!(contents(&file), newer, "op {k}");
            } else {
                // Still the older commit (the damaged one, if its block is intact,
                // is still skipped).
                assert_eq!(file.generation(), 1, "op {k}");
                assert_eq!(contents(&file), older, "op {k}");
            }
        }
    }
}

#[test]
fn a_crash_between_commits_of_one_writer_leaves_one_of_the_generations() {
    // The phases of `map` commit one by one (docs/ux-contract.md § 5.1).
    check_crashes(base_file(), |w| {
        let mut states = States::new();
        for (i, phase) in ["communities", "hierarchy", "layout"].iter().enumerate() {
            let record = format!("provenance/{phase}");
            w.add_provenance(&record, &self::record(phase)).unwrap();
            let seed = 20 + u64::try_from(i).unwrap();
            w.add_section(
                phase,
                kind(0x8000_0010),
                &bytes(seed, 3000 + 1000 * i),
                Some(&record),
            )
            .unwrap();
            let generation = w.commit().unwrap();
            let file = Container::open(w.sink().image.clone()).unwrap();
            states.insert(generation, contents(&file));
        }
        states
    });
}

// ---------------------------------------------------------------------------------
// Round trips.

/// An action of the round-trip test.
#[derive(Clone, Debug)]
enum Action {
    Add { name: u8, len: usize, seed: u64 },
    Remove { name: u8 },
    Commit,
    Reopen,
}

fn action() -> impl Strategy<Value = Action> {
    prop_oneof![
        4 => (0u8..12, 0usize..6000, any::<u64>()).prop_map(|(name, len, seed)| Action::Add { name, len, seed }),
        2 => (0u8..12).prop_map(|name| Action::Remove { name }),
        1 => Just(Action::Commit),
        1 => Just(Action::Reopen),
    ]
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    #[test]
        fn random_appends_removals_and_reopens_round_trip(actions in prop::collection::vec(action(), 1..40)) {
        let mut committed: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut pending = committed.clone();
        let mut w = Writer::create(Mem::default()).unwrap();
        w.commit().unwrap();
        for a in actions {
            match a {
                Action::Add { name, len, seed } => {
                    let name = format!("s{name}");
                    let data = bytes(seed, len);
                    match w.add_section(&name, kind(0x8000_0000 + u32::try_from(name.len()).unwrap()), &data, None) {
                        Ok(_) => { pending.insert(name, data); }
                        Err(ContainerError::NameTaken(_)) => prop_assert!(pending.contains_key(&name)),
                        Err(e) => panic!("{e}"),
                    }
                }
                Action::Remove { name } => {
                    let name = format!("s{name}");
                    prop_assert_eq!(w.remove(&name).is_ok(), pending.remove(&name).is_some());
                }
                Action::Commit => {
                    w.commit().unwrap();
                    committed = pending.clone();
                }
                Action::Reopen => {
                    // Whatever was not committed is gone.
                    let file = Container::open(w.into_sink()).unwrap();
                    prop_assert_eq!(contents(&file), committed.clone());
                    file.verify_all().unwrap();
                    pending = committed.clone();
                    w = Writer::update(file.source().clone()).unwrap();
                }
            }
        }
        w.commit().unwrap();
        let file = Container::open(w.into_sink()).unwrap();
        prop_assert_eq!(contents(&file), pending.clone());
        let compacted = Container::open(compact(&file, Mem::default(), |_| true).unwrap()).unwrap();
        prop_assert_eq!(contents(&compacted), pending);
        prop_assert_eq!(compacted.reclaimable_bytes(), 0);
        let entries = |c: &Container<Mem>| c.entries().iter().map(|e| (e.name.clone(), e.hash)).collect::<Vec<_>>();
        prop_assert_eq!(entries(&compacted), entries(&file));
    }
}

#[test]
fn a_section_can_be_written_in_pieces() {
    let data = bytes(40, 70_000);
    let mut w = Writer::create(Mem::default()).unwrap();
    let mut section = w.begin_section("big", kind(0x8000_0000), None).unwrap();
    assert!(section.is_empty());
    for piece in data.chunks(999) {
        section.write(piece).unwrap();
    }
    assert_eq!((section.len(), section.is_empty()), (70_000, false));
    let entry: Entry = section.finish().unwrap();
    assert_eq!(entry.hash, *blake3::hash(&data).as_bytes());
    // An abandoned section is not added and its bytes are reused.
    let abandoned = w.begin_section("gone", kind(0x8000_0000), None).unwrap();
    drop(abandoned);
    assert!(w.get("gone").is_none());
    w.commit().unwrap();
    // A writer poisoned by its caller refuses every change and commit; the file reads
    // as its last commit.
    w.poison();
    assert!(matches!(
        w.add_section("late", kind(0x8000_0000), b"x", None),
        Err(ContainerError::Poisoned)
    ));
    assert!(matches!(w.commit(), Err(ContainerError::Poisoned)));
    let file = Container::open(w.into_sink()).unwrap();
    assert_eq!(contents(&file)["big"], data);
    assert!(file.get("late").is_none());
}

/// A record added after its sections: they are pointed at it before the commit; a
/// record cannot point at a record, and a section cannot point at a non-record.
#[test]
fn sections_can_be_pointed_at_a_record_added_after_them() {
    let mut writer = Writer::create(Mem::new(Vec::new())).unwrap();
    writer
        .add_section("adjacency.out.data", Kind::ADJACENCY_DATA, b"abc", None)
        .unwrap();
    assert!(matches!(
        writer.set_provenance("adjacency.out.data", Some("provenance/ingest")),
        Err(ContainerError::NoSuchSection(_))
    ));
    writer
        .add_provenance("provenance/ingest", &record("ingest"))
        .unwrap();
    writer
        .set_provenance("adjacency.out.data", Some("provenance/ingest"))
        .unwrap();
    assert!(matches!(
        writer.set_provenance("provenance/ingest", Some("provenance/ingest")),
        Err(ContainerError::NotProvenance(_))
    ));
    assert!(matches!(
        writer.set_provenance("adjacency.out.data", Some("adjacency.out.data")),
        Err(ContainerError::NotProvenance(_))
    ));
    assert!(matches!(
        writer.set_provenance("missing", None),
        Err(ContainerError::NoSuchSection(_))
    ));
    writer.commit().unwrap();
    let file = Container::open(writer.into_sink()).unwrap();
    assert_eq!(
        file.provenance("adjacency.out.data").unwrap(),
        Some(record("ingest"))
    );
}

/// A source that records the ranges it is advised of.
struct Advised<'a> {
    bytes: &'a [u8],
    advised: std::sync::Mutex<Vec<std::ops::Range<u64>>>,
}

impl ByteSource for Advised<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        MemorySource::new(self.bytes).read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        Some(self.bytes)
    }

    fn advise(&self, range: std::ops::Range<u64>, _: everygraph_core::AccessHint) {
        self.advised.lock().unwrap().push(range);
    }
}

/// A section is a byte source of its own bytes: every range of it slices and reads as
/// the section's bytes, a range past its end is refused, and advice is clamped to it
/// and moved to where it is in the file.
#[test]
fn a_section_is_a_byte_source_of_its_bytes() {
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    w.add_section("a", Kind::PRIVATE, &bytes(1, 100), None)
        .unwrap();
    let content = bytes(2, 37);
    w.add_section("b", Kind::PRIVATE, &content, None).unwrap();
    w.commit().unwrap();
    let file = w.into_sink().into_inner();
    let source = Advised {
        bytes: &file,
        advised: std::sync::Mutex::new(Vec::new()),
    };
    let c = Container::open(&source).unwrap();
    let entry = c.get("b").unwrap().clone();
    let s = c.section("b").unwrap();
    assert_eq!((s.offset(), s.len()), (entry.offset, 37));
    let n = content.len();
    let at = |x: usize| x as u64;
    for start in 0..=n + 1 {
        for end in 0..=n + 1 {
            let want = (start <= end && end <= n).then(|| &content[start..end]);
            assert_eq!(s.slice(at(start)..at(end)), want, "{start}..{end}");
            if start <= end {
                let mut buf = vec![0; end - start];
                let read = s.read_at(at(start), &mut buf).ok().map(|()| &buf[..]);
                assert_eq!(read, want, "read {start}..{end}");
            }
        }
    }
    source.advised.lock().unwrap().clear();
    s.advise(5..1000, everygraph_core::AccessHint::Sequential);
    let advised = source.advised.lock().unwrap();
    assert_eq!(advised.len(), 1);
    assert_eq!(advised[0], entry.offset + 5..entry.offset + at(n));
}

/// A container moves to another source only if that source holds the committed part
/// of the file: one byte short is refused, the same length or longer is not. A new file
/// sets no optional feature, and its padding after the table of contents is zero.
#[test]
fn a_container_moves_to_a_source_that_holds_its_committed_part() {
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    w.add_section("a", Kind::PRIVATE, &bytes(3, 5000), None)
        .unwrap();
    w.commit().unwrap();
    let mut file = w.into_sink().into_inner();
    let c = Container::open(MemorySource::new(&file[..])).unwrap();
    assert_eq!(c.optional_features(), 0);
    let committed = usize::try_from(c.committed_len()).unwrap();
    let mut longer = file.clone();
    longer.extend_from_slice(&[0; 100]);
    for (len, ok) in [(committed - 1, false), (committed, true)] {
        let moved = Container::open(MemorySource::new(&file[..]))
            .unwrap()
            .with_source(MemorySource::new(&file[..len]));
        assert_eq!(moved.is_ok(), ok, "{len} of {committed} bytes");
    }
    let moved = c.with_source(MemorySource::new(&longer[..]));
    assert!(moved.is_ok());
    // A byte in the padding after the table of contents.
    let last = committed - 1;
    assert_eq!(file[last], 0, "the table is followed by padding");
    file[last] = 1;
    let damaged = Container::open(MemorySource::new(&file[..])).unwrap();
    assert!(matches!(
        damaged.verify_all(),
        Err(ContainerError::Corrupt(_))
    ));
}
