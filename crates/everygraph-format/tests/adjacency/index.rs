// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Hostile indexes: each breaks one rule of `docs/spec/eg-adjacency.md` § 5, and each must be
//! refused for it. The good index is written field by field, as the specification lays it out,
//! so that a field may disagree with the others.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use everygraph_core::{Budget, ByteSource, Memory, MemoryError, MemorySource, ReadError};
use everygraph_format::adjacency::FormatError;
use everygraph_format::adjacency::{
    Adjacency, AdjacencyIndex, Batch, IndexError, List, index_bytes_bound,
};
use everygraph_format::container::{Container, Entry, Kind, Writer};
use everygraph_io::faults::{FaultPlan, Faulty};

use super::support::MIRI;
use super::{decoded, encoded, id, rising};
use everygraph_oracle::ix;

const EVENTS: u32 = 1 << 1;

#[derive(Clone)]
struct Line {
    place: u64,
    entries: u64,
    wide: bool,
    first: u32,
    codes: Vec<u8>,
}

/// An index as fields; `bytes()` lays them out as the specification says.
#[derive(Clone)]
struct Raw {
    magic: [u8; 8],
    version: u32,
    flags: u32,
    nodes: u64,
    entries: u64,
    data_bytes: u64,
    units: u64,
    spare: [u8; 16],
    lines: Vec<Line>,
    /// `(E, S)`, narrow or wide as their line.
    items: Vec<Vec<(u64, u64)>>,
}

/// 50 nodes. Node 0 has 16 entries in 20 bytes, node 1 two of one byte, node 2 17 in 22 bytes;
/// node 48 has 16 entries in 20 bytes, and node 49 one of a byte.
fn good() -> Raw {
    let line = |place, entries, first, codes: &[u8]| Line {
        place,
        entries,
        wide: false,
        first,
        codes: codes.to_vec(),
    };
    Raw {
        magic: *b"EGADJIDX",
        version: 2,
        flags: 0,
        nodes: 50,
        entries: 52,
        data_bytes: 65,
        units: 3,
        spare: [0; 16],
        lines: vec![
            line(42, 0, 0, &[0x80, 2 << 2, 0x80]),
            line(64, 35, 2, &[0x80, 1 << 2]),
            line(65, 52, 3, &[]),
        ],
        items: vec![vec![(16, 42), (33, 22)], vec![(16, 20)]],
    }
}

impl Raw {
    fn bytes(&self) -> Vec<u8> {
        let mut out = self.magic.to_vec();
        out.extend(self.version.to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        for x in [self.nodes, self.entries, self.data_bytes, self.units] {
            out.extend(x.to_le_bytes());
        }
        out.extend(self.spare);
        for line in &self.lines {
            let first = u64::from(line.first);
            out.extend((line.place | (first & 0xffff) << 48).to_le_bytes());
            let wide = u64::from(line.wide) << 47;
            out.extend((line.entries | wide | (first >> 16) << 48).to_le_bytes());
            let mut codes = line.codes.clone();
            codes.resize(48, 0);
            out.extend(codes);
        }
        for (line, items) in self.lines.iter().zip(&self.items) {
            for &(entries, back) in items {
                if line.wide {
                    out.extend([entries, back].map(u64::to_le_bytes).concat());
                } else {
                    let half = |x| u16::try_from(x).unwrap().to_le_bytes();
                    out.extend([half(entries), half(back)].concat());
                }
            }
        }
        out
    }

    fn with(change: impl FnOnce(&mut Self)) -> Vec<u8> {
        let mut raw = good();
        change(&mut raw);
        raw.bytes()
    }
}

fn refused(bytes: &[u8]) -> FormatError {
    AdjacencyIndex::parse(bytes).expect_err("a hostile index must be refused")
}

#[test]
fn the_good_index_is_what_the_writer_writes() {
    let mut lists = vec![Vec::new(); 50];
    (lists[0], lists[1], lists[2]) = (rising(16, 1, 1), vec![5, 9], rising(17, 3, 1));
    (lists[48], lists[49]) = (rising(16, 48, 1), vec![49]);
    let e = encoded(&lists);
    assert_eq!(good().bytes(), e.index.as_bytes());
    assert_eq!(AdjacencyIndex::parse(&good().bytes()), Ok(e.index));
}

#[test]
fn hostile_headers_are_refused() {
    let b = good().bytes();
    assert_eq!(refused(&b[..63]), FormatError::Truncated);
    // The header alone is not truncated: it says how long the parts after it are.
    let (expected, actual) = (b.len() as u64, 64);
    assert_eq!(refused(&b[..64]), FormatError::Length { expected, actual });
    let magic = Raw::with(|r| r.magic[0] ^= 1);
    assert_eq!(refused(&magic), FormatError::BadMagic);
    for version in [0, 1, 3] {
        let e = refused(&Raw::with(|r| r.version = version));
        assert_eq!(e, FormatError::UnsupportedVersion(version));
    }
    for flags in [1, 3, 4, 1 << 31] {
        let e = refused(&Raw::with(|r| r.flags = flags));
        assert_eq!(e, FormatError::UnsupportedFlags(flags));
    }
    let events = AdjacencyIndex::parse(&Raw::with(|r| r.flags = EVENTS)).unwrap();
    assert!(events.has_events() && !AdjacencyIndex::parse(&b).unwrap().has_events());
    for at in [0, 15] {
        let e = refused(&Raw::with(|r| r.spare[at] = 1));
        assert_eq!(e, FormatError::Invalid("the end of the header is not zero"));
    }
    let longer = [&b[..], &[0; 4]].concat();
    for bytes in [&longer[..], &b[..b.len() - 1]] {
        assert!(matches!(refused(bytes), FormatError::Length { .. }));
    }
    let e = refused(&Raw::with(|r| r.nodes = 1 << 32));
    assert_eq!(e, FormatError::Invalid("more than 2^32 - 1 nodes"));
    // Counts for which the length wraps, or is none that this target can hold.
    for units in [u64::MAX / 4, u64::MAX, 1 << 62] {
        let e = refused(&Raw::with(|r| r.units = units));
        assert!(matches!(e, FormatError::Length { .. }), "{e:?}");
    }
    let e = refused(&Raw::with(|r| r.nodes = u32::MAX.into()));
    assert!(matches!(e, FormatError::Length { .. }), "{e:?}");
}

/// Each rule of a line, broken in the first line and in the second: the refusal names the rule
/// and the nodes of the line, with those of the line beside it that the rule compares it with.
#[test]
fn hostile_lines_are_refused_by_name() {
    let (items, place, entries) = (
        "the items in the table",
        "the place in the data",
        "the entries",
    );
    let case = |l: u32, what: &'static str, change: &dyn Fn(&mut Raw)| {
        let first = if what == place { 0 } else { 48 * l };
        let with_next = what == items || what == entries;
        let end = if l == 1 || with_next { 50 } else { 48 };
        let e = refused(&Raw::with(change));
        assert_eq!(e, FormatError::Nodes { first, end, what });
        let text = e.to_string();
        assert!(
            text.contains(&format!("{first}..{end}")) && text.contains(what),
            "{text}"
        );
    };
    for code in [1, 2, 3, 0x40, 0x7f, 0x81, 0xff] {
        case(0, "a node byte", &|r| r.lines[0].codes[1] = code);
        case(1, "a node byte", &|r| r.lines[1].codes[1] = code);
    }
    case(0, items, &|r| r.lines[1].first = 1);
    case(0, items, &|r| r.lines[1].first = 3);
    case(0, items, &|r| r.lines[1].first = u32::MAX);
    // A long list more than there are items, and one less.
    case(0, items, &|r| r.lines[0].codes.push(0x80));
    case(0, items, &|r| r.lines[0].codes[0] = 0);
    case(1, items, &|r| r.lines[1].codes[1] = 0x80);
    // More long lists than the whole table has items, with a next line that agrees.
    case(0, items, &|r| {
        (r.lines[0].codes, r.lines[1].first) = (vec![0x80; 5], 5);
    });
    let degree = "the degree of a long list";
    case(0, degree, &|r| r.items[0][0].0 = 15);
    case(0, degree, &|r| r.items[0][1].0 = 31);
    case(0, degree, &|r| r.items[0][1].0 = 10);
    case(1, degree, &|r| r.items[1][0].0 = 0);
    // 16 entries take 20 to 68 bytes.
    let length = "the length of a long list";
    case(0, length, &|r| r.items[0][0].1 = 41);
    case(0, length, &|r| r.items[0][0].1 = 22 + 69);
    case(0, length, &|r| r.items[0][0].1 = 21);
    case(1, length, &|r| r.items[1][0].1 = 19);
    case(0, place, &|r| r.lines[0].place = 43);
    case(0, place, &|r| r.items[0][0].1 = 43);
    case(1, place, &|r| r.lines[1].place = 63);
    case(1, place, &|r| r.lines[1].place = 19);
    // A width more: the lists of the line before end later.
    case(1, place, &|r| r.lines[0].codes[1] |= 1);
    case(0, entries, &|r| r.lines[1].entries = 34);
    case(0, entries, &|r| r.lines[0].codes[1] = 3 << 2 | 1);
    case(1, entries, &|r| r.lines[1].codes[1] = 2 << 2);
    // Bit 47 of word 1: items of four units, where the line has them of one.
    let mut wide = good().bytes();
    wide[64 + 8 + 5] |= 0x80;
    let (first, end, what) = (0, 50, items);
    assert_eq!(refused(&wide), FormatError::Nodes { first, end, what });
    // Two broken lines: the first is named.
    case(0, "a node byte", &|r| {
        (r.lines[0].codes[1], r.lines[1].codes[1]) = (1, 1);
    });
}

#[test]
fn hostile_ends_are_refused() {
    let refused = |what: &'static str, change: &dyn Fn(&mut Raw)| {
        assert_eq!(refused(&Raw::with(change)), FormatError::Invalid(what));
    };
    let last = "the last line";
    refused(last, &|r| r.data_bytes = 66);
    refused(last, &|r| r.entries = u64::MAX);
    refused(last, &|r| r.lines[2].place = 64);
    refused(last, &|r| r.lines[2].entries = 51);
    refused(last, &|r| r.lines[2].first = 2);
    refused(last, &|r| r.lines[2].wide = true);
    refused(last, &|r| r.lines[2].codes = vec![4]);
    let refused = |(first, end): (u32, u32), what: &'static str, change: &dyn Fn(&mut Raw)| {
        let e = self::refused(&Raw::with(change));
        assert_eq!(e, FormatError::Nodes { first, end, what });
    };
    let what = "the lists do not end where the data does";
    refused((48, 50), what, &|r| {
        (r.data_bytes, r.lines[2].place) = (66, 66);
    });
    // The width of the last list.
    refused((48, 50), what, &|r| r.lines[1].codes[1] |= 1);
    let start = "the first line does not start at 0";
    refused((0, 48), start, &|r| r.lines[0].entries = 1);
    refused((0, 48), start, &|r| r.lines[0].first = 1);
    let past = "a node byte past the last node";
    refused((48, 50), past, &|r| r.lines[1].codes.push(4));
    refused((48, 50), past, &|r| {
        r.lines[1].codes.resize(47, 0);
        r.lines[1].codes.push(1);
    });
}

/// An index is checked 2,048 lines a task: one of 2,050 lines opens, and a damaged line on either
/// side of the cut is named, with the one after it.
#[test]
#[cfg_attr(miri, ignore = "an index of 2,050 lines")]
fn an_index_of_many_lines_is_checked_in_parts() {
    let n = 2050 * 48 - 5;
    let lists: Vec<_> = (0..n)
        .map(|v| rising([1, 0, 16, 3][ix(v % 4)], v, 1))
        .collect();
    let index = encoded(&lists).index;
    assert_eq!(AdjacencyIndex::parse(index.as_bytes()).as_ref(), Ok(&index));
    for l in [0, 2046, 2047, 2048, 2049] {
        // Two bytes for the entry of the first node of the line.
        let mut damaged = index.as_bytes().to_vec();
        damaged[64 * (ix(l) + 1) + 16] |= 1;
        let what = if l == 2049 {
            "the lists do not end where the data does"
        } else {
            "the place in the data"
        };
        let (first, end) = (48 * l, n.min(48 * (l + 2)));
        assert_eq!(refused(&damaged), FormatError::Nodes { first, end, what });
    }
}

/// A wide line is one that must be: with its first record 65,536 bytes back, or that many
/// entries in its long lists.
#[test]
fn a_line_is_wide_only_when_it_must_be() {
    let one = |d: u64, bytes: u64, wide: bool| {
        Raw::with(|r| {
            (r.nodes, r.entries, r.data_bytes) = (1, d, bytes);
            (r.units, r.items) = (if wide { 4 } else { 1 }, vec![vec![(d, bytes)]]);
            let line = |entries, wide, first, codes| Line {
                place: bytes,
                entries,
                wide,
                first,
                codes,
            };
            r.lines = vec![
                line(0, wide, 0, vec![0x80]),
                line(d, false, if wide { 4 } else { 1 }, vec![]),
            ];
        })
    };
    for (d, bytes, wide) in [
        (52_428, 65_535, false),
        (52_429, 65_537, true),
        (20_000, 65_535, false),
        (20_000, 65_536, true),
        // The longest list, in the most bytes: past 2^32 in both.
        (
            u64::from(u32::MAX),
            (1 << 30) + 4 * u64::from(u32::MAX),
            true,
        ),
    ] {
        let index = AdjacencyIndex::parse(&one(d, bytes, wide)).unwrap();
        assert_eq!(u64::from(index.degree(id(0))), d);
        assert_eq!(
            (index.entry_offset(id(1)).get(), index.data_bytes()),
            (d, bytes)
        );
        if d < 1 << 16 && bytes < 1 << 16 {
            let e = refused(&one(d, bytes, true));
            assert!(matches!(
                e,
                FormatError::Nodes {
                    what: "the size of the items",
                    ..
                }
            ));
        }
    }
    // One entry more than a degree can count, and one byte more or less than the list can take.
    let bad = [
        ((1 << 32, 3 << 30), "the degree of a long list"),
        ((1 << 20, (5 << 18) - 1), "the length of a long list"),
        ((1 << 20, (17 << 18) + 1), "the length of a long list"),
    ];
    for ((d, bytes), rule) in bad {
        let e = refused(&one(d, bytes, true));
        assert!(
            matches!(e, FormatError::Nodes { what, .. } if what == rule),
            "{e:?}"
        );
    }
}

/// The lists of nodes past 4 GiB of data: node 0 has the longest list there is, whose record no
/// test holds. The offsets of the others fit a 32-bit `usize` only from the window's start, and
/// they decode there, with room for a batch and not for the entries of the graph.
#[test]
fn a_window_past_4_gib_decodes_on_every_target() {
    let (d, record) = (u64::from(u32::MAX), (1 << 30) + u64::from(u32::MAX));
    let index = AdjacencyIndex::parse(&Raw::with(|r| {
        // After node 0: a list of two bytes, and in the next line a list of 16 entries.
        (r.nodes, r.entries, r.data_bytes) = (50, d + 18, record + 22);
        r.lines[0] = Line {
            place: record,
            entries: 0,
            wide: true,
            first: 0,
            codes: vec![0x80, 8],
        };
        r.lines[1] = Line {
            place: record + 22,
            entries: d + 2,
            wide: false,
            first: 4,
            codes: vec![0, 0x80],
        };
        r.lines[2] = Line {
            place: record + 22,
            entries: d + 18,
            wide: false,
            first: 5,
            codes: vec![],
        };
        (r.units, r.items) = (5, vec![vec![(d, record)], vec![(16, 20)]]);
    }))
    .unwrap();
    let mut data = vec![0xff, 0x01, 0, 0, 0, 0];
    data.resize(22, 0);
    let ranges = index.data_ranges(1..50);
    assert_eq!(ranges, [record..record + 22, 0..0]);
    let whole = Adjacency::window(&index, 1..50, [&data, &[]]).unwrap();
    for decoder in everygraph_format::adjacency::Decoder::available() {
        let window = whole.with_decoder(decoder);
        let mut batch = Batch::default();
        let room = window.room_for(1, usize::MAX, 8192);
        assert_eq!(room, Batch::entries_for(8192));
        assert_eq!(window.decode_nodes(1..50, 8192, &mut batch), Ok(50));
        let last = rising(16, 49, 1);
        let of = |list: List<'_>| (list.targets.to_vec(), list.entry);
        assert_eq!(of(batch.list(0)), (vec![0, 2], d));
        assert_eq!(of(batch.list(48)), (last.clone(), d + 2));
        let alone = window.decode_list(id(49), &mut batch).unwrap();
        assert_eq!(of(alone), (last, d + 2));
    }
}

/// `index` as a section of a file: the file, and its entry in the table of contents.
fn stored(index: &[u8]) -> (Vec<u8>, Entry) {
    let mut writer = Writer::create(MemorySource::new(Vec::new())).unwrap();
    writer
        .add_section("out.index", Kind::ADJACENCY_INDEX, index, None)
        .unwrap();
    writer.commit().unwrap();
    let file = writer.into_sink().into_inner();
    let container = Container::open(MemorySource::new(&file)).unwrap();
    let entry = container.entries()[0].clone();
    (file, entry)
}

/// A source whose header reads differently the first time.
struct Changed(Vec<u8>, AtomicU32);

impl ByteSource for Changed {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        MemorySource::new(&self.0).read_at(offset, buf)?;
        if self.1.fetch_add(1, Ordering::Relaxed) == 0 {
            buf[12] ^= 2;
        }
        Ok(())
    }
}

/// An index is read from its section, held in the budget, and checked against its hash.
#[test]
fn an_index_opens_from_its_section() {
    let bytes = good().bytes();
    let (file, section) = stored(&bytes);
    let source = MemorySource::new(&file);
    let bound = index_bytes_bound(50, 52);
    let budget = Arc::new(Budget::new(bound));
    let memory = Memory::new(budget.clone());
    let index = AdjacencyIndex::open(&source, &section, &memory).unwrap();
    assert_eq!(index.as_bytes(), bytes);
    assert_eq!(
        (budget.used(), index.heap_bytes()),
        (index.heap_bytes(), budget.used())
    );
    let held = budget.used();
    drop(index);
    assert_eq!(budget.used(), 0);

    let short = Memory::new(Arc::new(Budget::new(held - 1)));
    let e = AdjacencyIndex::open(&source, &section, &short).unwrap_err();
    assert!(
        matches!(e, IndexError::Memory(MemoryError::Budget(_))),
        "{e}"
    );
    // Bytes that keep the format, but not those that the table of contents names.
    let is_damaged = |e: &IndexError| matches!(e, IndexError::Read(ReadError::Damaged { section: s }) if *s == section.name);
    let (_, other) = stored(&[&bytes[1..], &[0]].concat());
    let e = AdjacencyIndex::open(&source, &other, &memory).unwrap_err();
    assert!(is_damaged(&e), "{e}");
    let mut damaged = file.clone();
    damaged[usize::try_from(section.offset).unwrap() + 64 + 64 + 16 + 1] = 0xff;
    let e = AdjacencyIndex::open(&MemorySource::new(&damaged), &section, &memory).unwrap_err();
    assert!(
        matches!(e, IndexError::Format(FormatError::Nodes { first: 48, .. })),
        "{e}"
    );
    let changed = Changed(file.clone(), AtomicU32::new(0));
    let e = AdjacencyIndex::open(&changed, &section, &memory).unwrap_err();
    assert!(
        matches!(e, IndexError::Format(FormatError::Invalid(_))),
        "{e}"
    );
    for at in [0, 1] {
        let faulty = Faulty::new(MemorySource::new(&file), FaultPlan::at(at));
        let e = AdjacencyIndex::open(&faulty, &section, &memory).unwrap_err();
        assert!(matches!(e, IndexError::Read(_)), "{e}");
    }
    assert_eq!(budget.used(), 0);
}

/// The bound of an index holds what the index holds, for lists that make it largest: every list
/// long, and every line wide, also with nearly the fewest entries that make a line so.
#[test]
fn an_index_is_within_its_bound() {
    // 255 differences of 4 bytes and 87 of 3 after the first: 1,368 bytes a list.
    let costly = (0..343).map(|j: u32| j.min(255) * (1 << 24 | 1) + j.saturating_sub(255) * 65_537);
    let costly = vec![costly.collect::<Vec<_>>(); 48];
    let wide = if MIRI { 0 } else { 60_000 };
    let mostly_long: Vec<_> = (0..200).map(|v| rising(16, v, 1)).collect();
    let mut wide_lines = vec![rising(16, 0, 1); 480];
    for v in (0..480).step_by(48) {
        wide_lines[v] = rising(wide.max(16), 0, 1);
    }
    for lists in [vec![], vec![vec![]; 49], mostly_long, wide_lines, costly] {
        let e = encoded(&lists);
        let entries = e.index.entries();
        assert!(e.index.heap_bytes() <= index_bytes_bound(lists.len() as u64, entries));
        assert!(decoded(&e).count() > 0);
    }
}
