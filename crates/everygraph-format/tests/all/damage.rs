// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Damage of more than one bit (`docs/spec/eg-container.md` § 7): several flips and a
//! torn sector in a section of every kind, in pairs of sections, and in the newest table
//! of contents and header beside a section. `verify` names each damaged section of the
//! commit that the file reads as, and the commit that was lost whenever it reads an older
//! one. `verify.rs` flips every single bit.
//!
//! Not run under Miri: safe code, which hashes a file thousands of times.

#![cfg(not(miri))]

use std::ops::Range;

use everygraph_core::{Memory, MemorySource};
use everygraph_format::adjacency::encode_events;
use everygraph_format::adjacency::{
    AdjacencyIndex, AdjacencyStats, DegreeProfile, InListsCounter, ListCounts,
};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Container, Domain, Kind, Provenance, ResultKey, Role, Writer};
use everygraph_format::verify::{Depth, Report, verify};
use everygraph_oracle::rng::SplitMix64;

use crate::support::{self, Unmapped, add_with_events, seal, streamed};

type Mem = MemorySource<Vec<u8>>;

/// A file of two commits that holds a section of every kind this version writes: the
/// graph, its two adjacencies with events and statistics, a column and a dictionary, then
/// its results, as columns and with an adjacency of their own.
fn every_kind() -> Vec<u8> {
    let out: Vec<Vec<(u32, u64)>> = vec![vec![(1, 2), (2, 1)], vec![(2, 3)], Vec::new()];
    let inn = vec![Vec::new(), vec![(0, 2)], vec![(0, 1), (1, 3)]];
    let mut w = Writer::create(Mem::default()).unwrap();
    for (name, lists) in [("adjacency.out", &out), ("adjacency.in", &inn)] {
        add_with_events(&mut w, name, lists);
        let targets: Vec<Vec<u32>> = lists
            .iter()
            .map(|l| l.iter().map(|&(t, _)| t).collect())
            .collect();
        let (index, _) = streamed(&targets, true);
        let mut counts = ListCounts::default();
        let mut in_lists = InListsCounter::new(&Memory::unlimited(), 3).unwrap();
        for (v, list) in (0..).zip(&targets) {
            counts.add_list(v, list.iter().copied());
            list.iter().for_each(|&t| in_lists.add(v, t));
        }
        let profile = DegreeProfile::of(&AdjacencyIndex::parse(&index).unwrap());
        let hash = |part: &str| w.get(&format!("{name}{part}")).unwrap().hash;
        let binding = AdjacencyStats::binding(&hash(".index"), &hash(".data"));
        let stats = AdjacencyStats::new(profile, counts, in_lists.finish()).to_bytes(&binding);
        let name = format!("{name}.stats");
        w.add_section(&name, Kind::ADJACENCY_STATS, &stats, None)
            .unwrap();
    }
    let spec = ColumnSpec::new("age", ColumnType::UInt64, 3);
    write_column(&mut w, "nodes", &spec, &[7_u64, 8, 9][..], None).unwrap();
    let ids = support::bytes(3, 64);
    w.add_section("ids.header", Kind::ID_DICTIONARY, &ids, None)
        .unwrap();
    let mut record = Provenance::default();
    for (k, v) in [("directed", "true"), ("self_loops", "drop")] {
        record.parameters.insert(k.into(), v.into());
    }
    seal(&mut w, "provenance/ingest", record);
    w.commit().unwrap();

    let key = |operation| ResultKey::new(w.graph_identity().unwrap(), operation, 1, true);
    let parts = key("communities").unwrap();
    let columns = key("pagerank").unwrap();
    let columns = columns
        .describe(Domain::Nodes, [("rank", Role::Value)])
        .unwrap();
    w.add_result(&parts, &Provenance::default(), &[0_u64])
        .unwrap();
    let (index, data) = streamed(&[vec![0, 1], vec![0]], true);
    let events = encode_events(3, 4, [2, 1, 1]).unwrap();
    for (part, kind, bytes) in [
        ("q.index", Kind::RESULT_ADJACENCY_INDEX, &index),
        ("q.data", Kind::RESULT_ADJACENCY_DATA, &data),
        ("q.events", Kind::RESULT_ADJACENCY_EVENTS, &events),
    ] {
        let mut s = w.begin_result_part(&parts, part, kind).unwrap();
        s.write(bytes).unwrap();
        s.finish().unwrap();
    }
    w.begin_result(&columns, &Provenance::default()).unwrap();
    let spec = ColumnSpec::new("rank", ColumnType::Float64, 3);
    let mut column = w.result_column(&columns, &spec).unwrap();
    column
        .write_batch(&[(&[0.5, 0.25, 0.25][..]).into()], &[])
        .unwrap();
    column.finish().unwrap();
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// The report of the deep check, the same from memory and from a source read by copies.
fn deep(file: &[u8]) -> Report {
    let memory = Memory::unlimited();
    let report = verify(&MemorySource::new(file), Depth::Deep, &memory).unwrap();
    let copied = verify(&Unmapped(MemorySource::new(file)), Depth::Deep, &memory).unwrap();
    assert_eq!(report, copied);
    report
}

/// The ways a part of a file is damaged: this many bits of it flipped, anywhere in it, or
/// a sector of 512 bytes (or the whole part, when it is smaller) with every bit flipped.
#[derive(Clone, Copy, Debug)]
enum Damage {
    Bits(usize),
    Sector,
}

const DAMAGE: [Damage; 4] = [
    Damage::Bits(2),
    Damage::Bits(3),
    Damage::Bits(8),
    Damage::Sector,
];

impl Damage {
    fn apply(self, file: &mut [u8], part: &Range<usize>, rng: &mut SplitMix64) {
        let mut below = |n: usize| usize::try_from(rng.next_u64() % n as u64).unwrap();
        match self {
            Self::Bits(n) => {
                let mut bits = std::collections::BTreeSet::new();
                while bits.len() < n.min(8 * part.len()) {
                    bits.insert(below(8 * part.len()));
                }
                for bit in bits {
                    file[part.start + bit / 8] ^= 1 << (bit % 8);
                }
            }
            Self::Sector => {
                let len = part.len().min(512);
                let start = part.start + below(part.len() - len + 1);
                file[start..start + len].iter_mut().for_each(|b| *b = !*b);
            }
        }
    }
}

/// The sections of `file` and their bytes, by name.
fn sections(file: &[u8]) -> Vec<(String, Kind, Range<usize>)> {
    let at = |x: u64| usize::try_from(x).unwrap();
    Container::open(MemorySource::new(file))
        .unwrap()
        .entries()
        .iter()
        .map(|e| {
            let range = at(e.offset)..at(e.offset + e.len);
            (e.name.to_string(), e.kind, range)
        })
        .collect()
}

/// Whether `report` says that the bytes of section `name` are not those that were hashed.
fn names(report: &Report, name: &str) -> bool {
    report.problems.iter().any(|p| {
        p.section.as_deref() == Some(name) && p.what == "its bytes are not those that were written"
    })
}

/// Several flips in a section of any kind, and in any two sections, are damage of those
/// sections and of the commit they are in, never an older commit.
#[test]
fn damage_in_any_two_sections_names_both() {
    let file = every_kind();
    let report = deep(&file);
    assert!(
        report.is_intact() && report.unchecked.is_empty(),
        "{report:?}"
    );
    let sections = sections(&file);
    for kind in [
        Kind::PROVENANCE,
        Kind::ADJACENCY_INDEX,
        Kind::ADJACENCY_DATA,
        Kind::ID_DICTIONARY,
        Kind::ADJACENCY_EVENTS,
        Kind::COLUMN,
        Kind::COLUMN_LAYOUT,
        Kind::COLUMN_STATS,
        Kind::RESULT,
        Kind::RESULT_ADJACENCY_INDEX,
        Kind::RESULT_ADJACENCY_DATA,
        Kind::RESULT_ADJACENCY_EVENTS,
        Kind::ADJACENCY_STATS,
    ] {
        assert!(sections.iter().any(|s| s.1 == kind), "no {kind:?}");
    }
    let mut rng = SplitMix64::new(41);
    for (i, a) in sections.iter().enumerate() {
        // `a` alone, then beside each section after it.
        for b in std::iter::once(a).chain(&sections[i + 1..]) {
            for damage in DAMAGE {
                let mut damaged = file.clone();
                damage.apply(&mut damaged, &a.2, &mut rng);
                if a.0 != b.0 {
                    damage.apply(&mut damaged, &b.2, &mut rng);
                }
                let report = deep(&damaged);
                let case = format!("{damage:?} in {} and {}: {report:?}", a.0, b.0);
                assert_eq!(report.generation, Some(2), "{case}");
                assert_eq!(report.lost_generation, None, "{case}");
                for (name, ..) in &sections {
                    let expected = *name == a.0 || *name == b.0;
                    assert_eq!(names(&report, name), expected, "{name}: {case}");
                }
            }
        }
    }
}

/// Several flips in the newest table of contents, or in the newest header block, make the
/// file read as the commit before: the lost one is named, whichever section is damaged
/// too, and damage in what the older commit holds is still damage. Only a block whose
/// pointer to the table is damaged names no commit: a note says that a commit was cut
/// short or that the block is damaged.
#[test]
fn a_file_that_reads_as_an_older_commit_always_says_so() {
    let file = every_kind();
    let of_first = {
        let mut first = file.clone();
        first[4096..4096 + 128].fill(0);
        sections(&first)
    };
    let both = sections(&file);
    assert!(of_first.len() < both.len());
    let used = |start: u64, len: u64| {
        usize::try_from(start).unwrap()..usize::try_from(start + len).unwrap()
    };
    let word = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap());
    let table = used(word(4096 + 48), word(4096 + 56));
    let block = |bytes: Range<usize>| 4096 + bytes.start..4096 + bytes.end;
    let (fields, pointer, hash) = (block(0..48), block(48..96), block(96..128));
    let mut rng = SplitMix64::new(42);
    for (part, named) in [
        (&table, true),
        (&fields, true),
        (&hash, true),
        (&pointer, false),
    ] {
        for beside in std::iter::once(None).chain(both.iter().map(Some)) {
            for damage in DAMAGE {
                let mut damaged = file.clone();
                damage.apply(&mut damaged, part, &mut rng);
                if let Some((_, _, range)) = beside {
                    damage.apply(&mut damaged, range, &mut rng);
                }
                let report = deep(&damaged);
                let case = format!("{damage:?} at {part:?} and {beside:?}: {report:?}");
                assert_eq!(report.generation, Some(1), "{case}");
                assert_eq!(report.lost_generation, named.then_some(2), "{case}");
                assert_eq!(report.notes.len(), 1, "{case}");
                let held = beside.filter(|b| of_first.iter().any(|(name, ..)| *name == b.0));
                assert_eq!(report.intact(), Some(false), "{case}");
                assert_eq!(report.problems.is_empty(), held.is_none(), "{case}");
                if let Some((name, ..)) = held {
                    assert!(names(&report, name), "{case}");
                }
            }
        }
    }
}
