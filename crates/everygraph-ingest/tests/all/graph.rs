// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph file opened as the build wrote it, and files it refuses or reads without
//! their optional parts.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, NodeId, ReadError};
use everygraph_format::adjacency::{DegreeProfile, MAX_SECTION_BYTES};
use everygraph_format::container::{Container, Kind, Provenance, Writer};

use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::{
    self, BuildOptions, GraphOptions, IN_DATA, IN_INDEX, IN_STATS, OUT_DATA, OUT_EVENTS, OUT_INDEX,
    OUT_STATS, PROVENANCE, Silent,
};
use everygraph_ingest::graph::*;
use everygraph_ingest::ids::{Dictionary, DictionaryError, MemoryScratch, OwnedKey};
use everygraph_ingest::text::{TextOptions, TextReader};

use crate::support::build::all_options;

/// The bytes of the graph of the edge list `text`.
fn built(text: &str, directed: bool) -> Vec<u8> {
    built_with(text, directed, true, Provenance::default())
}

/// The same, with the in-adjacency of a directed graph or without, and `provenance`.
fn built_with(text: &str, directed: bool, in_adjacency: bool, provenance: Provenance) -> Vec<u8> {
    let reader = TextReader::open_within(
        MemorySource::new(text.as_bytes()),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .expect("a text edge list");
    let graph = GraphOptions {
        directed,
        ..GraphOptions::default()
    };
    let mut options = BuildOptions::new(graph, NonZeroUsize::MIN);
    options.in_adjacency = in_adjacency;
    let memory = Memory::unlimited();
    let sink = MemorySource::new(Vec::new());
    let unfinished =
        build::build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).expect("a build");
    unfinished
        .commit(provenance)
        .expect("a commit")
        .0
        .into_inner()
}

/// The bytes of section `name` of the file `bytes`.
fn section(bytes: &[u8], name: &str) -> Vec<u8> {
    let file = Container::open(MemorySource::new(bytes)).expect("a container");
    let s = file.section(name).expect("the section");
    let mut out = vec![0; usize::try_from(s.len()).expect("small")];
    s.read_at(0, &mut out).expect("read");
    out
}

/// Edits the bytes of a section, or drops it (`None`).
type Edit<'a> = &'a dyn Fn(&str, Vec<u8>) -> Option<Vec<u8>>;

/// The file `bytes` written again section by section: `parameters` edits the
/// provenance's parameters, and `edit` each other section's bytes, or drops it.
fn rewritten(
    bytes: &[u8],
    parameters: &dyn Fn(&mut BTreeMap<String, String>),
    edit: Edit<'_>,
) -> Vec<u8> {
    let file = Container::open(MemorySource::new(bytes)).expect("a container");
    let mut provenance = file.read_provenance(PROVENANCE).expect("a provenance");
    parameters(&mut provenance.parameters);
    let mut w = Writer::create(MemorySource::new(Vec::new())).expect("a writer");
    w.add_provenance(PROVENANCE, &provenance).expect("added");
    for e in file.entries().iter().filter(|e| &*e.name != PROVENANCE) {
        if let Some(b) = edit(&e.name, section(bytes, &e.name)) {
            w.add_section(&e.name, e.kind, &b, e.provenance.as_deref())
                .expect("added");
        }
    }
    w.commit().expect("a commit");
    w.into_sink().into_inner()
}

/// The bytes of a file whose reads fail from the `fail_from`-th on, and which hands out
/// slices of its bytes only if `slices`.
struct Flaky<'a> {
    bytes: &'a [u8],
    reads: AtomicUsize,
    fail_from: usize,
    slices: bool,
}

impl<'a> Flaky<'a> {
    fn new(bytes: &'a [u8], fail_from: usize, slices: bool) -> Self {
        Self {
            bytes,
            reads: AtomicUsize::new(0),
            fail_from,
            slices,
        }
    }
}

impl ByteSource for Flaky<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        if self.reads.fetch_add(1, Ordering::Relaxed) >= self.fail_from {
            return Err(ReadError::Backend("the disk is gone".into()));
        }
        MemorySource::new(self.bytes).read_at(offset, buf)
    }

    fn slice(&self, range: Range<u64>) -> Option<&[u8]> {
        let range = usize::try_from(range.start).ok()?..usize::try_from(range.end).ok()?;
        self.bytes.get(range).filter(|_| self.slices)
    }
}

/// Each piece that an [`Opening`] counts is what its reader reserves in a ledger of its own: the
/// most while it is opened, and what it then keeps. The files have a dense and a hashed
/// dictionary, events, both adjacencies, and statistics that can be used, that are of a later
/// version, or that are not there.
///
/// It fails when a piece leaves out a part of what its reader holds, such as the part table of a
/// hashed dictionary or the counts of a file without statistics.
#[test]
fn each_piece_of_an_opening_is_what_its_reader_reserves() {
    let as_written = |_: &mut BTreeMap<String, String>| ();
    let numbers = built("0 1\n1 2\n2 0\n5 1\n", false);
    let names = built("a b\na b\nb c\nc a\nd a\nd a\n", true);
    let uncounted = rewritten(&names, &as_written, &|name, bytes| {
        (!name.ends_with(".stats")).then_some(bytes)
    });
    let later = rewritten(&names, &as_written, &|name, mut bytes| {
        if name.ends_with(".stats") {
            bytes[8] += 1;
        }
        Some(bytes)
    });
    for (what, bytes, recorded) in [
        ("numbers", &numbers, true),
        ("names", &names, true),
        ("no statistics", &uncounted, false),
        ("later statistics", &later, false),
    ] {
        // The peak of the ledger of `read`, and what it holds when `read` says so.
        let reserved = |read: &dyn Fn(&Memory, &dyn Fn())| {
            let (budget, kept) = (Arc::new(Budget::new(u64::MAX)), Cell::new(0));
            read(&Memory::from(Arc::clone(&budget)), &|| {
                kept.set(budget.used());
            });
            (budget.peak(), kept.get())
        };
        // Of the opening of one piece, seen as what it adds to a larger piece after it.
        let counted = |opening: Opening| {
            let after = 1 << 40;
            (
                opening.peak(),
                opening.with("after", after, 0).peak() - after,
            )
        };
        let of = Opening::default;
        let source = || MemorySource::new(&bytes[..]);
        let file = Container::open(source()).expect("a container");
        let graph = Graph::open(source(), &Memory::unlimited()).expect("a graph");

        let checks = reserved(&|memory, kept| {
            let _file = Container::open(source()).unwrap().within(memory).unwrap();
            kept();
        });
        assert_eq!(counted(of().checks(&file)), checks, "{what}");
        assert!(checks.0 > 0, "{what}");
        let opened = reserved(&|memory, kept| {
            let _graph = Graph::open(source(), memory).unwrap();
            kept();
        });
        assert_eq!(counted(of().graph(&file)), opened, "{what}");
        let (most, stays) = reserved(&|memory, kept| {
            let _stats = (
                graph.stats(memory).unwrap(),
                graph.in_stats(memory).unwrap(),
            );
            kept();
        });
        let stats = counted(of().stats(&file));
        assert_eq!(stats.1, stays, "{what}");
        assert!(
            stats.0 >= most && (recorded || stats.0 == most),
            "{what}: {most} of {stats:?}"
        );
        let events = reserved(&|memory, kept| {
            let _events = (
                graph.events(memory).unwrap(),
                graph.in_events(memory).unwrap(),
            );
            kept();
        });
        assert_eq!(counted(of().events(&file)), events, "{what}");
        assert_eq!(events.0 > 0, what != "numbers", "{what}");
        let identifiers = reserved(&|memory, kept| {
            let _dictionary = graph.dictionary(memory).unwrap();
            kept();
        });
        assert_eq!(counted(of().identifiers(&file)), identifiers, "{what}");
        // From a source that is not in memory, also the buffer that it is read into.
        let read = Container::open(Flaky::new(bytes, usize::MAX, false)).unwrap();
        let (most, _) = reserved(&|memory, _| {
            Dictionary::open(memory.accountant(), |name| read.find(name)).unwrap();
        });
        assert!(of().identifiers(&read).peak() >= most, "{what}: {most}");
        let checked = reserved(&|memory, _| graph.dictionary(memory).unwrap().verify().unwrap());
        let count = of().checked_identifiers(&file).peak();
        assert_eq!(count, checked.0, "{what}");
        assert!(checked.0 > identifiers.1, "{what}");
    }
}

#[test]
fn opens_what_the_build_wrote() {
    let bytes = built("5 7\n7 9\n9 5\n5 7\n", false);
    let memory = Memory::unlimited();
    let g = Graph::open(MemorySource::new(&bytes[..]), &memory).expect("a graph");
    assert_eq!((g.nodes(), g.edges(), g.directed()), (3, 4, false));
    assert_eq!(g.index().entries(), 6);
    assert_eq!(g.data().expect("its data").len(), g.index().data_bytes());
    assert!(g.container().get(OUT_INDEX).is_some());
    assert_eq!(
        format!("{g:?}"),
        "Graph { nodes: 3, edges: 4, directed: false, .. }"
    );
    let d = g.dictionary(&memory).expect("its dictionary");
    let keys: Vec<OwnedKey> = (0..3)
        .map(|i| d.key(NodeId::new(i)).expect("a key"))
        .collect();
    assert_eq!(keys, [5, 7, 9].map(OwnedKey::UInt));
    let (events, _held) = g
        .events(&memory)
        .expect("a sound section")
        .expect("a repeated pair");
    let counts: Vec<u64> = events.multiplicities().expect("counts").collect();
    assert_eq!(counts.iter().sum::<u64>(), 8);
    assert_eq!(counts.iter().filter(|&&m| m == 2).count(), 2);
    assert!(g.in_index().is_none() && g.in_events(&memory).expect("none").is_none());
    let bytes = built("1 2\n1 2\n3 1\n", true);
    let d = Graph::open(MemorySource::new(&bytes[..]), &memory).expect("a graph");
    assert!(d.directed());
    let inn = d.in_index().expect("an in-adjacency");
    assert_eq!(
        (inn.degree(NodeId::new(0)), inn.degree(NodeId::new(1))),
        (1, 1)
    );
    assert_eq!(d.in_data().expect("its data").len(), inn.data_bytes());
    let (events, _held) = d
        .in_events(&memory)
        .expect("a sound section")
        .expect("a repeated pair");
    let counts: Vec<u64> = events.multiplicities().expect("counts").collect();
    assert_eq!(counts, [1, 2]);
}

#[test]
fn no_events_without_repeated_pairs() {
    let bytes = built("1 2\n2 3\n", false);
    let g = Graph::open(MemorySource::new(&bytes[..]), &Memory::unlimited()).expect("a graph");
    assert!(
        g.events(&Memory::unlimited())
            .expect("no section")
            .is_none()
    );
}

#[test]
fn refuses_what_is_not_a_whole_graph() {
    let memory = Memory::unlimited();
    let not_ours = Graph::open(MemorySource::new(&b"not a graph"[..]), &memory);
    assert!(matches!(not_ours, Err(OpenError::Corrupt { .. })));
    let mut bytes = built("1 2\n2 3\n", false);
    let file = Container::open(MemorySource::new(&bytes[..])).expect("a container");
    let at = usize::try_from(file.get(OUT_INDEX).expect("an index").offset).expect("small");
    bytes[at] ^= 0xFF;
    let damaged = Graph::open(MemorySource::new(&bytes[..]), &memory);
    assert!(
        matches!(&damaged, Err(OpenError::Read(ReadError::Damaged { section })) if **section == *OUT_INDEX),
        "{damaged:?}"
    );
}

/// Fails if the counts of a `.stats` section are read without a check of their blocks: a plan
/// would then count with another number.
#[test]
fn changed_statistics_are_named_and_give_no_count() {
    let memory = Memory::unlimited();
    let whole = built("1 2\n2 3\n3 1\n", true);
    for name in [OUT_STATS, IN_STATS] {
        let mut bytes = whole.clone();
        let file = Container::open(MemorySource::new(&bytes[..])).expect("a container");
        let offset = file.get(name).expect("a section").offset;
        // `gap_bits` (docs/spec/eg-adjacency.md § 3.3), which no other field contradicts.
        bytes[usize::try_from(offset).expect("small") + 80] ^= 1;
        let g = Graph::open(MemorySource::new(&bytes[..]), &memory).expect("a graph");
        let read = match name {
            OUT_STATS => g.stats(&memory).map(|_| ()),
            _ => g.in_stats(&memory).map(|_| ()),
        };
        assert!(
            matches!(&read, Err(OpenError::Read(ReadError::Damaged { section })) if **section == *name),
            "{read:?}"
        );
    }
}

/// A file without `.stats` sections reads the degree counts that the sections
/// hold, counted from the index, and without the list counts; the sections are the
/// only bytes the statistics add to the file.
#[test]
fn a_file_without_statistics_reads_the_same_degree_counts() {
    use everygraph_format::container::compact;

    // A hub, a ring and a loop, directed.
    let mut text: String = (1..300).map(|i| format!("0 {i}\n")).collect();
    text.extend((1..300).map(|i| format!("{i} {}\n", i % 299 + 1)));
    text.push_str("7 7\n");
    let bytes = built(&text, true);
    let memory = Memory::unlimited();
    let with = Graph::open(MemorySource::new(&bytes[..]), &memory).expect("a graph");
    let read = with.stats(&memory).expect("its statistics");
    let read_in = with
        .in_stats(&memory)
        .expect("sound")
        .expect("an in-adjacency");
    let counts = read.lists.expect("a .stats section");
    assert_eq!(counts.loops, 0, "loops dropped by default");
    assert!(read_in.lists.is_some());
    assert_eq!(read.profile.max_degree(), 299);
    assert_eq!(read.profile, DegreeProfile::of(with.index()));
    // What the budget holds is the entries per range the profile keeps.
    assert_eq!(read.held.bytes(), read.profile.heap_bytes() as u64);

    let file = Container::open(MemorySource::new(&bytes[..])).expect("a container");
    let stats: u64 = [OUT_STATS, IN_STATS]
        .map(|name| {
            let e = file.get(name).expect("a .stats section");
            assert!(e.len <= MAX_SECTION_BYTES as u64);
            // Its bytes and at least 16 zero bytes, to a multiple of 4096
            // (`docs/spec/eg-container.md` § 1).
            (e.len + 16).div_ceil(4096) * 4096
        })
        .iter()
        .sum();
    let mut writer = Writer::update(MemorySource::new(bytes.clone())).expect("a writer");
    writer.remove(OUT_STATS).expect("removed");
    writer.remove(IN_STATS).expect("removed");
    writer.commit().expect("a commit");
    let removed = Container::open(writer.into_sink()).expect("a container");
    let without = compact(&removed, MemorySource::new(Vec::new()), |_| true)
        .expect("compacted")
        .into_inner();
    let same = compact(&file, MemorySource::new(Vec::new()), |_| true).expect("compacted");
    let same = Container::open(same).expect("a container");
    let hash = same.get(OUT_STATS).map(|e| e.hash);
    assert_eq!(
        hash,
        file.get(OUT_STATS).map(|e| e.hash),
        "compact keeps it"
    );
    assert_eq!(
        same.source().len(),
        bytes.len() as u64,
        "the build left no slack"
    );
    let added = (bytes.len() - without.len()) as u64;
    assert!(
        (stats..=stats + 4096).contains(&added),
        "{added} bytes for {stats} of sections"
    );

    let g = Graph::open(MemorySource::new(&without[..]), &memory).expect("a graph");
    let counted = g.stats(&memory).expect("counted from the index");
    let counted_in = g
        .in_stats(&memory)
        .expect("sound")
        .expect("an in-adjacency");
    assert_eq!(counted.profile, read.profile);
    assert_eq!(counted_in.profile, read_in.profile);
    assert!(counted.lists.is_none() && counted_in.lists.is_none());
    assert_eq!(counted.held.bytes(), read.held.bytes());
}

/// A `.stats` record that this reader cannot use reads as if it were absent: one of
/// a later version and longer, and one left beside the index and data of another
/// graph of the same nodes and entries.
#[test]
fn a_stats_record_it_cannot_use_is_ignored_at_open() {
    type Change<'a> = &'a dyn Fn(&mut Writer<MemorySource<Vec<u8>>>);

    let memory = Memory::unlimited();
    let path = built("1 2\n2 3\n3 4\n", false);
    let star = built("1 2\n1 3\n1 4\n", false);
    let replace = |edit: Change<'_>| {
        let mut w = Writer::update(MemorySource::new(path.clone())).expect("a writer");
        edit(&mut w);
        w.commit().expect("a commit");
        w.into_sink().into_inner()
    };
    let record = section(&path, OUT_STATS);
    let mut later = record.clone();
    later[8] = 4;
    later.resize(9000, 1);
    let files = [
        replace(&|w| {
            w.remove(OUT_STATS).expect("removed");
            w.add_section(OUT_STATS, Kind::ADJACENCY_STATS, &later, None)
                .expect("added");
        }),
        replace(&|w| {
            for (name, kind) in [
                (OUT_INDEX, Kind::ADJACENCY_INDEX),
                (OUT_DATA, Kind::ADJACENCY_DATA),
            ] {
                w.remove(name).expect("removed");
                w.add_section(name, kind, &section(&star, name), Some(PROVENANCE))
                    .expect("added");
            }
        }),
    ];
    for bytes in &files {
        let g = Graph::open(MemorySource::new(&bytes[..]), &memory).expect("a graph");
        let read = g.stats(&memory).expect("counted from the index");
        assert_eq!(read.profile, DegreeProfile::of(g.index()));
        assert!(read.lists.is_none());
    }
    // The star's longest list, not the path's.
    let g = Graph::open(MemorySource::new(&files[1][..]), &memory).expect("a graph");
    assert_eq!(g.stats(&memory).expect("counted").profile.max_degree(), 3);
    // A section named as statistics but of another kind is never read as them: the
    // quick check refuses the file, as for a misnamed `.events` section.
    let misnamed = replace(&|w| {
        let private = Kind::new(0x8000_0001).expect("a kind");
        w.remove(OUT_STATS).expect("removed");
        w.add_section(OUT_STATS, private, &record, None)
            .expect("added");
    });
    let refused = Graph::open(MemorySource::new(&misnamed[..]), &memory);
    assert!(
        matches!(&refused, Err(OpenError::Corrupt { section: Some(s), .. }) if s == OUT_STATS),
        "{refused:?}"
    );
}

/// Each `.stats` record holds the size of its in-lists: the in-adjacency's for the
/// out-adjacency, whether the build wrote the in-adjacency or only counted it, the
/// out-adjacency's for the in-adjacency, its own on an undirected graph.
#[test]
fn the_statistics_hold_the_size_of_the_in_lists() {
    use everygraph_format::adjacency::InLists;

    let memory = Memory::unlimited();
    let size = |index: &everygraph_format::adjacency::AdjacencyIndex| InLists {
        data_bytes: index.data_bytes(),
        max_degree: DegreeProfile::of(index).max_degree(),
    };
    // A hub of in-lists far from the hub of out-lists, and a ring.
    let mut text: String = (1..300)
        .map(|i| {
            format!(
                "{i} 600
"
            )
        })
        .collect();
    text.extend((1..400).map(|i| {
        format!(
            "{i} {}
",
            (i * 7) % 401 + 1
        )
    }));
    let with = built(&text, true);
    let g = Graph::open(MemorySource::new(&with[..]), &memory).expect("a graph");
    let inn = g.in_index().expect("an in-adjacency");
    let out_stats = g.stats(&memory).expect("its statistics");
    let in_stats = g.in_stats(&memory).expect("sound").expect("in-adjacency");
    assert_eq!(out_stats.in_lists, Some(size(inn)));
    assert_eq!(in_stats.in_lists, Some(size(g.index())));
    assert!(size(inn).max_degree >= 299);

    let without = built_with(&text, true, false, Provenance::default());
    let g = Graph::open(MemorySource::new(&without[..]), &memory).expect("a graph");
    assert!(g.in_index().is_none());
    assert_eq!(g.stats(&memory).expect("sound").in_lists, Some(size(inn)));
    let file = Container::open(MemorySource::new(&with[..])).expect("a container");
    let counted = Container::open(MemorySource::new(&without[..])).expect("a container");
    assert_eq!(
        file.get(OUT_STATS).map(|e| e.hash),
        counted.get(OUT_STATS).map(|e| e.hash),
        "counted or transposed, the same record"
    );

    let undirected = built(&text, false);
    let g = Graph::open(MemorySource::new(&undirected[..]), &memory).expect("a graph");
    assert_eq!(
        g.stats(&memory).expect("sound").in_lists,
        Some(size(g.index()))
    );
}

#[test]
fn the_index_is_held_under_the_budget() {
    let bytes = built("1 2\n2 3\n", false);
    let tiny = Memory::from(std::sync::Arc::new(everygraph_core::Budget::new(16)));
    let refused = Graph::open(MemorySource::new(&bytes[..]), &tiny);
    assert!(matches!(refused, Err(OpenError::Budget(_))), "{refused:?}");
}

/// The bytes of a graph of rows with a weight and a time, read with the columns `weight` and
/// `time` of its header `from to w at`.
fn with_columns(weight: Option<&str>, time: Option<&str>, graph: GraphOptions) -> Vec<u8> {
    let options = TextOptions {
        weight: weight.map(Into::into),
        time: time.map(Into::into),
        ..TextOptions::default()
    };
    let text = "from\tto\tw\tat\n1\t2\t0.5\t9\n1\t2\t2\t7\n2\t3\t1\t8\n";
    let memory = Memory::unlimited();
    let reader =
        TextReader::open_within(MemorySource::new(text.as_bytes()), &options, &memory).unwrap();
    let provenance = Provenance {
        parameters: build::parameters(&graph, reader.layout()),
        ..Provenance::default()
    };
    let options = BuildOptions::new(graph, NonZeroUsize::MIN);
    let sink = MemorySource::new(Vec::new());
    let unfinished =
        build::build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
    unfinished.commit(provenance).unwrap().0.into_inner()
}

/// A graph gives back the weight and time columns its provenance records: each once,
/// in name order.
#[test]
fn a_graph_gives_back_the_edge_columns_it_was_read_with() {
    for (weight, time, columns) in [
        (None, None, &[][..]),
        (Some("w"), None, &["w"]),
        (None, Some("at"), &["at"]),
        (Some("w"), Some("at"), &["at", "w"]),
    ] {
        let bytes = with_columns(weight, time, GraphOptions::default());
        let graph = Graph::open(MemorySource::new(&bytes[..]), &Memory::unlimited()).unwrap();
        assert_eq!(graph.weight(), weight);
        assert_eq!(graph.edge_columns(), columns, "{weight:?} {time:?}");
    }
}

/// A file that lacks a section of a column that its record names (the weight, the time, or
/// what the build derives from them) is damaged: `verify` finds it at both depths, under the
/// index of the adjacency and with the name of the column, and the graph does not open. So
/// for every column of both adjacencies, whichever of its sections is gone, or is there with
/// the same bytes and a kind that no reader knows.
#[test]
fn a_file_without_a_column_that_its_record_names_is_refused() {
    let memory = Memory::unlimited();
    let mut columns = 0;
    for directed in [false, true] {
        for graph in all_options(directed) {
            let bytes = with_columns(Some("w"), Some("at"), graph);
            let source = MemorySource::new(&bytes[..]);
            assert!(verify(&source, Depth::Deep, &memory).unwrap().is_intact());
            let file = Container::open(source).unwrap();
            for e in file.entries() {
                let Some((scope, column)) = e.name.split_once("/arrow/") else {
                    continue;
                };
                columns += 1;
                let adjacency = scope.rsplit_once('.').unwrap().0;
                let index = format!("{adjacency}.index");
                let of = |part: &str| format!("{scope}/{part}/{column}");
                let parts = [of("arrow"), of("layout"), of("stats")];
                let cases = [&parts[..], &parts[..1], &parts[1..2], &parts[2..]];
                for (gone, kind) in cases
                    .into_iter()
                    .flat_map(|c| [(c, None), (c, Kind::new(999))])
                {
                    let mut w = Writer::update(MemorySource::new(bytes.clone())).unwrap();
                    for name in gone {
                        w.remove(name).unwrap();
                        if let Some(kind) = kind {
                            let same = section(&bytes, name);
                            w.add_section(name, kind, &same, Some(PROVENANCE)).unwrap();
                        }
                    }
                    w.commit().unwrap();
                    let without = w.into_sink().into_inner();
                    let source = MemorySource::new(&without[..]);
                    for depth in [Depth::Bytes, Depth::Deep] {
                        let found = verify(&source, depth, &memory).unwrap().problems;
                        let named = found.iter().any(|p| {
                            p.section.as_deref() == Some(&index)
                                && p.what.contains(&format!("the column {column:?}"))
                                && p.what.contains(&gone[0])
                        });
                        assert!(named, "{graph:?} {gone:?} {kind:?}: {found:?}");
                    }
                    let refused = Graph::open(source, &memory).unwrap_err();
                    assert!(matches!(refused, OpenError::Corrupt { .. }), "{refused:?}");
                }
            }
        }
    }
    // Twice, for loops dropped and kept: of an undirected and a directed graph, whose rows
    // are in one adjacency and in two, the columns of the events, collapsed and summed.
    assert_eq!(columns, 2 * (1 + 2) * (3 + 2 + 4));
}

/// One record says what the columns of a graph are: the one that its index refers to. The
/// check of the columns reads it, and so does the graph, whatever else the record of the build
/// says. A graph whose index refers to no record is damaged at both depths and does not open.
#[test]
fn the_columns_of_a_graph_are_those_of_the_record_of_its_index() {
    let memory = Memory::unlimited();
    let bytes = with_columns(Some("w"), Some("at"), GraphOptions::default());
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let mut second = file.read_provenance(PROVENANCE).unwrap();
    second.parameters.remove("weight");
    // The file whose index refers to `record`, without the columns `gone`.
    let referring = |record: Option<&str>, gone: &str| {
        let mut w = Writer::update(MemorySource::new(bytes.clone())).unwrap();
        w.add_provenance("provenance/second", &second).unwrap();
        w.set_provenance(OUT_INDEX, record).unwrap();
        for e in file.entries().iter().filter(|e| e.name.ends_with(gone)) {
            w.remove(&e.name).unwrap();
        }
        w.commit().unwrap();
        w.into_sink().into_inner()
    };
    let problems = |bytes: &[u8], depth| {
        let report = verify(&MemorySource::new(bytes), depth, &memory).unwrap();
        report.problems.into_iter().map(|p| (p.section, p.what))
    };

    let without = referring(Some("provenance/second"), "/w");
    assert_eq!(problems(&without, Depth::Deep).count(), 0);
    let graph = Graph::open(MemorySource::new(&without[..]), &memory).unwrap();
    assert_eq!((graph.weight(), graph.edge_columns()), (None, vec!["at"]));

    let none = referring(None, "/w");
    let what = "it refers to no provenance record";
    let found = (Some(OUT_INDEX.to_owned()), what.to_owned());
    for depth in [Depth::Bytes, Depth::Deep] {
        assert!(problems(&none, depth).any(|p| p == found), "{depth:?}");
    }
    let refused = Graph::open(MemorySource::new(&none[..]), &memory).unwrap_err();
    assert_eq!(refused.to_string(), format!("{OUT_INDEX}: {what}"));
}

/// Multiplicities of every size come back, those of one byte and of several (LEB128).
#[test]
fn a_graph_gives_back_large_multiplicities() {
    let counts = [1_u64, 2, 127, 128, 300, 20_000];
    let mut text = String::new();
    for (pair, &count) in counts.iter().enumerate() {
        for _ in 0..count {
            text.push_str(&format!("{pair} {}\n", pair + 100));
        }
    }
    let bytes = built(&text, false);
    let memory = Memory::unlimited();
    let graph = Graph::open(MemorySource::new(&bytes[..]), &memory).unwrap();
    let (events, _held) = graph.events(&memory).unwrap().unwrap();
    let mut got: Vec<u64> = events.multiplicities().unwrap().collect();
    got.sort_unstable();
    // Each undirected pair is in the lists of both its nodes.
    let expected: Vec<u64> = counts.iter().flat_map(|&c| [c, c]).collect();
    assert_eq!(got, expected);
}

/// A file whose parts pass the quick check but do not make one graph is refused, with
/// the section at fault and what is wrong: a provenance without the parameters a graph
/// needs, an in-adjacency or a data part of another graph, and, when they are read, an
/// `.events` section the index announces and the file lacks, and a dictionary of
/// another graph.
#[test]
fn a_file_whose_parts_do_not_make_one_graph_is_refused_with_the_part_at_fault() {
    type Parameters<'a> = &'a dyn Fn(&mut BTreeMap<String, String>);
    let memory = Memory::unlimited();
    let path = built("1 2\n1 2\n2 3\n", true);
    let ring = built("1 2\n2 3\n3 1\n", true);
    let longer = built("1 2\n1 2\n2 3\n3 4\n", true);
    let keep: Parameters<'_> = &|_| {};
    let from = |other: &[u8], names: &'static [&'static str]| {
        let other = other.to_vec();
        move |name: &str, b: Vec<u8>| {
            Some(if names.contains(&name) {
                section(&other, name)
            } else {
                b
            })
        }
    };
    let ring_in = from(&ring, &[IN_INDEX, IN_DATA, IN_STATS]);
    let ring_data = from(&ring, &[OUT_DATA]);
    let same = |_: &str, b: Vec<u8>| Some(b);
    let cases: [(&str, Parameters<'_>, Edit<'_>, &str); 5] = [
        (
            OUT_INDEX,
            &|p| drop(p.remove("directed")),
            &same,
            "its record has no parameter directed",
        ),
        (
            OUT_INDEX,
            &|p| drop(p.insert("directed".into(), "yes".into())),
            &same,
            "directed is not true or false in its record",
        ),
        (
            OUT_INDEX,
            &|p| drop(p.insert("counts.edges".into(), "many".into())),
            &same,
            "counts.edges is not a count in its record",
        ),
        (
            IN_INDEX,
            keep,
            &ring_in,
            "its nodes, entries or events flag are not the out-adjacency's",
        ),
        (
            OUT_DATA,
            keep,
            &ring_data,
            "its length is not the one its index gives",
        ),
    ];
    for (at, parameters, edit, what) in cases {
        let bytes = rewritten(&path, parameters, edit);
        let error = Graph::open(MemorySource::new(&bytes[..]), &memory).unwrap_err();
        assert!(
            matches!(&error, OpenError::Corrupt { section: Some(s), what: w } if s == at && w == what),
            "{error:?}"
        );
        assert_eq!(error.to_string(), format!("{at}: {what}"));
    }

    let without_events = rewritten(&path, keep, &|name, b| (name != OUT_EVENTS).then_some(b));
    let g = Graph::open(MemorySource::new(&without_events[..]), &memory).expect("a graph");
    let error = g.events(&memory).map(|_| ()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{OUT_EVENTS}: missing, though the index announces it")
    );
    let names = Container::open(MemorySource::new(&longer[..]))
        .expect("a container")
        .entries()
        .iter()
        .filter(|e| e.kind == Kind::ID_DICTIONARY)
        .map(|e| e.name.to_string())
        .collect::<Vec<_>>();
    let other_dictionary = rewritten(&path, keep, &|name, b| {
        Some(if names.iter().any(|n| n == name) {
            section(&longer, name)
        } else {
            b
        })
    });
    let g = Graph::open(MemorySource::new(&other_dictionary[..]), &memory).expect("a graph");
    assert!(matches!(
        g.dictionary(&memory),
        Err(DictionaryError::Corrupt(
            "the dictionary and the adjacency differ in nodes"
        ))
    ));
}

/// Every read of a graph file that fails, wherever it falls (the quick check, an index,
/// the statistics, the dictionary), is an error that keeps the system's sentence; with
/// no failed read every part reads. The `.events` sections are read from memory: a
/// source that holds no slice of them is refused.
#[test]
fn every_failed_read_of_a_graph_is_an_error() {
    let memory = Memory::unlimited();
    let bytes = built("1 2\n1 2\n3 1\n2 3\n", true);
    let mut failed = 0;
    for fail_from in 0.. {
        let source = Flaky::new(&bytes, fail_from, true);
        let read = |e: &OpenError| {
            matches!(e, OpenError::Read(_)) && e.to_string().contains("the disk is gone")
        };
        let g = match Graph::open(source, &memory) {
            Ok(g) => g,
            Err(e) => {
                assert!(read(&e), "{fail_from}: {e:?}");
                failed += 1;
                continue;
            }
        };
        let parts = [
            g.stats(&memory).map(|_| ()),
            g.in_stats(&memory).map(|_| ()),
            g.events(&memory).map(|_| ()),
            g.in_events(&memory).map(|_| ()),
        ];
        let dictionary = g.dictionary(&memory).and_then(|d| {
            d.key(NodeId::new(2))
                .map(|k| assert_eq!(k, OwnedKey::UInt(3)))
        });
        if parts.iter().all(Result::is_ok) && dictionary.is_ok() {
            break;
        }
        for e in parts.iter().filter_map(|p| p.as_ref().err()) {
            assert!(read(e), "{fail_from}: {e:?}");
        }
        if let Err(e) = dictionary {
            assert!(
                matches!(e, DictionaryError::Read(_)) && e.to_string().contains("the disk is gone"),
                "{fail_from}: {e:?}"
            );
        }
        failed += 1;
    }
    assert!(failed > 3, "{failed}");
    let g = Graph::open(Flaky::new(&bytes, usize::MAX, false), &memory).expect("a graph");
    let error = g.events(&memory).map(|_| ()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{OUT_EVENTS}: not held in memory")
    );
}
