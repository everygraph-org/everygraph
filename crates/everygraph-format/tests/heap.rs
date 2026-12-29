// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Each sizing rule of the format against the heap it sizes, as the counting allocator
//! sees it: a rule that says fewer bytes than its buffers hold is memory
//! outside the ledger. The structures a caller sizes before it reserves (a decode batch,
//! a parsed index, a degree profile, an `.events` section) hold what their rule says;
//! the operations that reserve for themselves (an index built, a merge, the digests,
//! `verify --deep`, a list read) hold no heap beyond their reservations; an open file holds
//! for the blocks of its sections what it reserves; and a dictionary string read into a buffer
//! too small replaces it rather than grows it.
//!
//! Not run under Miri: the counting allocator's `unsafe` is checked in
//! `everygraph-memtest`, and the graphs here take minutes there.

#![cfg(not(miri))]

mod support;

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{
    Budget, ByteSource, Memory, MemoryKind, MemorySource, NodeId, Pages, Reservation, par, usize_of,
};
use everygraph_format::adjacency::{
    Adjacency, AdjacencyIndex, AdjacencyStats, Batch, DegreeProfile, InLists, ListCounts,
    ListWriter, MAX_RANGES, Output, STATS_HEAP_BYTES, encode_within, encoder_bytes,
    index_bytes_bound, merge,
};
use everygraph_format::adjacency::{encode_events, events_section_bytes};
use everygraph_format::columns::{
    CodeWidth, ColumnLayout, ColumnReader, ColumnSpec, ColumnType, Dictionary, SectionNames,
    Values, write_column,
};
use everygraph_format::container::{
    Container, Domain, GraphIdentity, Input, Kind, Provenance, ResultKey, Role, Writer,
};
use everygraph_format::identity::{compute, seal};
use everygraph_format::verify::{Depth, verify};
use everygraph_oracle::rng::SplitMix64;
use support::{Unmapped, add_summed, add_with_events};

// The no-OOM suite's counting allocator and ledger, shared: a global allocator needs
// `unsafe` (CONTRIBUTING.md, "`unsafe`"), checked under Miri in `everygraph-memtest`.
#[path = "../../everygraph-memtest/src/counting.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod counting;
#[path = "../../everygraph-memtest/src/ledger.rs"]
#[allow(
    dead_code,
    reason = "the no-OOM suite uses all of it, this binary a part"
)]
mod ledger;

use counting::peak_of;

#[global_allocator]
static HEAP: counting::Counting = counting::Counting;

/// Runs `test` in a scope of the counting allocator on a pool of one thread: only that
/// thread counts, not another test's. Returns what `test` returns.
fn counted<R: Send>(test: impl FnOnce() -> R + Send) -> R {
    counting::scope_of_pool(NonZeroUsize::MIN, test)
}

/// What an operation may allocate without a reservation: small vectors of its control
/// flow and the metadata it returns.
const UNRESERVED: u64 = 16 << 10;

type Mem = MemorySource<Vec<u8>>;

/// A graph as lists of (neighbour, events), each list strictly increasing.
type Lists = Vec<Vec<(u32, u64)>>;

/// `n` nodes of about `degree` neighbours, a hub linked to every tenth node, and every
/// seventh node isolated; pairs with 1 to `events` events.
fn graph(seed: u64, n: u32, degree: u64, events: u64) -> Lists {
    let mut rng = SplitMix64::new(seed);
    (0..n)
        .map(|v| {
            let mut list: Vec<u32> = match v {
                0 => (0..n).step_by(10).collect(),
                v if v % 7 == 3 => Vec::new(),
                _ => (0..rng.next_u64() % (2 * degree + 1))
                    .map(|_| u32::try_from(rng.next_u64() % u64::from(n)).unwrap())
                    .collect(),
            };
            list.sort_unstable();
            list.dedup();
            list.into_iter()
                .map(|t| (t, 1 + rng.next_u64() % events))
                .collect()
        })
        .collect()
}

/// Runs `op` against a fresh ledger: its result, and the most heap held beyond the
/// ledger in each phase where there was some.
fn beyond_ledger<R>(op: impl FnOnce(&Memory) -> R) -> (R, Vec<(&'static str, u64)>) {
    let ledger = Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
    let memory = Memory::from(Arc::clone(&ledger));
    counting::start();
    let result = op(&memory);
    (result, counting::untracked_by_phase())
}

/// Checks that no phase of `what` held more than [`UNRESERVED`] bytes beyond the ledger.
fn within(what: &str, phases: &[(&str, u64)]) {
    for &(phase, bytes) in phases {
        assert!(
            bytes <= UNRESERVED,
            "{what}: {bytes} B beyond the ledger in {phase:?}, above {UNRESERVED}"
        );
    }
}

/// Bytes the heap holds after `f`, above what it held before (below zero if it holds
/// less), and its result.
fn kept_by<R>(f: impl FnOnce() -> R) -> (R, i64) {
    let live = || i64::try_from(counting::live()).unwrap();
    let start = live();
    let result = f();
    (result, live() - start)
}

/// What the threads of the pool may allocate or free while a test counts on its own
/// thread: the frees a parallel step defers, done later on any thread.
const NOISE: u64 = 1 << 10;

/// Checks that `counted` bytes, seen by the allocator, are `expected` to within
/// [`NOISE`].
fn near(what: &str, counted: i64, expected: usize) {
    let expected = i64::try_from(expected).unwrap();
    assert!(
        counted.abs_diff(expected) <= NOISE,
        "{what}: {counted} B counted, {expected} B said"
    );
}

/// The out-adjacency of `lists`, with its `.events` section when a pair has more than
/// one event, written under a ledger: the index, the data, the events.
fn encode(lists: &Lists) -> (AdjacencyIndex, Vec<u8>, Option<Vec<u8>>) {
    let n = u32::try_from(lists.len()).unwrap();
    let ms: Vec<u64> = lists.iter().flatten().map(|&(_, m)| m).collect();
    let (entries, repeated) = (widen(ms.len()), ms.iter().any(|&m| m > 1));
    // Not reserved, so given all its room before the measure.
    let mut data = Vec::with_capacity(5 * ms.len());
    let (index, phases) = beyond_ledger(|memory| {
        let mut writer = ListWriter::new(memory, 0).unwrap();
        for list in lists {
            let targets = list.iter().map(|&(t, _)| t);
            writer.push(targets, &mut data).unwrap();
        }
        writer.finish(repeated, &mut data).unwrap()
    });
    within("an adjacency written", &phases);
    assert!(
        index.heap_bytes() <= index_bytes_bound(u64::from(n), entries),
        "the index above its bound"
    );
    let events = repeated.then(|| {
        let events: u64 = ms.iter().sum();
        let (section, heap) =
            peak_of(|| encode_events(entries, events, ms.iter().copied()).unwrap());
        let bytes = events_section_bytes(entries, events).unwrap();
        assert_eq!(widen(section.len()), bytes);
        assert!(
            heap <= 2 * bytes + NOISE,
            ".events: {heap} B held, above twice its {bytes} B"
        );
        section
    });
    (index, data, events)
}

fn widen(n: usize) -> u64 {
    u64::try_from(n).unwrap()
}

/// The decode batch holds what [`Batch::bytes_for`] says once sized, and a decode into
/// it allocates nothing; the index holds its `heap_bytes`, and the degree profile its
/// own, within [`DegreeProfile::heap_bytes_for`].
fn sized_structures(index_bytes: &[u8], data: &[u8]) {
    // Beside its bytes, the ledger without a limit that `parse` gives it.
    let (_ledger, own) = kept_by(|| {
        let memory = Memory::unlimited();
        memory.reserve("nothing", MemoryKind::Anonymous, 0).unwrap()
    });
    let (index, parsed) = kept_by(|| AdjacencyIndex::parse(index_bytes).unwrap());
    let said = usize::try_from(index.heap_bytes()).unwrap();
    near("the parsed index", parsed - own, said);
    let (profile, held) = kept_by(|| DegreeProfile::of(&index));
    near("the degree profile", held, profile.heap_bytes());
    assert!(profile.heap_bytes() <= DegreeProfile::heap_bytes_for(index.nodes()));
    let adjacency = Adjacency::new(&index, data).unwrap();
    let n = index.nodes();
    for (max_entries, max_lists) in [(1000, 100), (5000, 1000), (usize::MAX, 1 << 16)] {
        let mut at = 0;
        while at < n {
            let end = n.min(at.saturating_add(max_lists));
            let lists = usize::try_from(end - at).unwrap();
            let entries = adjacency.room_for(at, usize::MAX, max_entries);
            let first = usize_of(index.degree(NodeId::new(at))).max(15);
            assert!(entries <= Batch::entries_for(first.max(max_entries)));
            let (mut batch, held) = kept_by(|| {
                let mut batch = Batch::default();
                batch.reserve(entries, lists);
                batch
            });
            near("a batch sized", held, batch.heap_bytes());
            let said = Batch::bytes_for(widen(entries), lists);
            assert_eq!(widen(batch.heap_bytes()), said);
            assert_eq!(batch.capacity(), (entries, lists));
            let (next, grew) = peak_of(|| {
                adjacency
                    .decode_nodes(at..end, max_entries, &mut batch)
                    .unwrap()
            });
            assert!(
                grew <= NOISE,
                "a decode into a sized batch allocated {grew} B"
            );
            at = next;
        }
    }
}

/// A graph file of `lists` with two columns of edges (a float, in batches of
/// `weight_rows` rows, and a dictionary of strings), sealed as a build seals it. The
/// digests are computed first under a ledger. When `summed`, the rows of each pair are in
/// the column `edges` of its pairs, not events.
/// The dictionary's first rows name long strings: two of 16,000 bytes, which fill the
/// digest's buffer, then strings of 100,000 and 100,001 bytes, each longer than the one
/// before, which a buffer grown string by string would hold twice.
fn file(lists: &Lists, summed: bool, weight_rows: u64) -> Mem {
    let mut w = Writer::create(Mem::default()).unwrap();
    if summed {
        add_summed(&mut w, "adjacency.out", lists, None);
    } else {
        add_with_events(&mut w, "adjacency.out", lists);
    }
    let rows = lists.iter().map(Vec::len).sum::<usize>();
    let weights: Vec<f64> = (0..rows).map(|i| (i % 1000) as f64 / 8.0).collect();
    let spec = ColumnSpec {
        batch_rows: weight_rows,
        ..ColumnSpec::new("weight", ColumnType::Float64, widen(rows))
    };
    write_column(&mut w, "edges", &spec, &weights[..], None).unwrap();
    // Values wider than a number: the value check reads fewer rows at a time.
    #[allow(clippy::cast_possible_truncation)]
    let hashes: Vec<u8> = (0..rows * 100).map(|i| i as u8).collect();
    let spec = ColumnSpec::new("hash", ColumnType::FixedSizeBinary(100), widen(rows));
    write_column(&mut w, "edges", &spec, Values::Bytes(&hashes), None).unwrap();
    let long = ["c".repeat(16_000), "a".repeat(100_000), "b".repeat(100_001)];
    let (offsets, bytes) = Dictionary::parts(&[
        "mint",
        "swap",
        "burn",
        "a longer string",
        &long[0],
        &long[1],
        &long[2],
    ]);
    let codes: Vec<u8> = (0..rows)
        .map(|i| match i {
            0 | 1 => 4,
            2 => 5,
            3 => 6,
            i => u8::try_from(i % 4).unwrap(),
        })
        .collect();
    let spec = ColumnSpec {
        dictionary: Some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("kind", ColumnType::Dictionary(CodeWidth::U8), widen(rows))
    };
    write_column(&mut w, "edges", &spec, &codes[..], None).unwrap();
    let (digests, phases) =
        beyond_ledger(|memory| compute(w.sink(), w.entries(), (true, summed), memory).unwrap());
    within("the digests", &phases);
    assert_eq!(digests.columns.len(), 3 + usize::from(summed));
    let record = Provenance {
        parameters: [
            ("directed", "true"),
            ("self_loops", "keep"),
            ("duplicates", if summed { "sum" } else { "events" }),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
        ..Provenance::default()
    };
    // Not measured: here the record goes into a sink that grows without a reservation,
    // where a build gives its sink spare capacity.
    seal(&mut w, "build", record, true, &Memory::unlimited()).unwrap();
    w.commit().unwrap();
    w.into_sink()
}

/// What reads a graph file reserves for itself covers its heap: `verify --deep` of a
/// file held in memory and of one read into buffers, a merge of two adjacencies, and
/// every list read through a reservation.
fn operations(lists: &Lists, other: &Lists) {
    let batch_rows = ColumnType::Float64.default_batch_rows();
    let (bytes, summed) = (
        file(lists, false, batch_rows),
        file(lists, true, batch_rows),
    );
    let deep = |source: &(dyn ByteSource + Sync)| {
        let (report, phases) =
            beyond_ledger(|memory| verify(&source, Depth::Deep, memory).unwrap());
        assert!(
            report.problems.is_empty() && report.unchecked.is_empty(),
            "{report:?}"
        );
        within("verify --deep", &phases);
    };
    // In memory, and from a source that lends no slice, whose sections are hashed first.
    for file in [&bytes, &summed] {
        deep(file);
        deep(&Unmapped(file));
    }
    dictionary_entries(&bytes);
    let (a_index, a_data, _) = encode(lists);
    let (b_index, b_data, _) = encode(other);
    let a = Adjacency::new(&a_index, &a_data).unwrap();
    let b = Adjacency::new(&b_index, &b_data).unwrap();
    let (_, phases) = beyond_ledger(|memory| merge(&a, &b, memory).unwrap());
    within("a merge", &phases);
    let ((), phases) = beyond_ledger(|memory| {
        let mut held = Reservation::empty(memory, "list", MemoryKind::Anonymous);
        let mut buf = Vec::new();
        for v in 0..a_index.nodes() {
            a.neighbors(NodeId::new(v), &mut buf, &mut held).unwrap();
        }
    });
    within("lists read", &phases);
}

/// The strings of the dictionary column of [`file`], read in turn into one buffer: a
/// string longer than the buffer replaces it, so the old block is freed before the new
/// one is allocated and the heap grows by no more than the difference.
fn dictionary_entries(bytes: &Mem) {
    let container = Container::open(bytes).unwrap();
    let names = SectionNames::new("edges", "kind");
    let layout = container.section(&names.layout).unwrap();
    let mut layout_bytes = vec![0; usize::try_from(layout.len()).unwrap()];
    layout.read_at(0, &mut layout_bytes).unwrap();
    let layout = ColumnLayout::parse(&layout_bytes).unwrap();
    let column = ColumnReader::open(&layout, container.section(&names.column).unwrap()).unwrap();
    let mut buf = Vec::new();
    for (code, len) in [(4, 16_000), (5, 100_000), (6, 100_001), (0, 4)] {
        let before = buf.capacity();
        let (read, grew) = peak_of(|| column.dictionary_entry(code, &mut buf).unwrap().len());
        assert_eq!(read, len);
        assert!(
            grew <= widen(len.saturating_sub(before)) + NOISE,
            "a string of {len} B read into a buffer of {before} B grew the heap by {grew} B"
        );
    }
}

/// A commit holds its table of contents, not the file: its heap does not grow with the
/// sections it commits (the sink here has room for the file in advance).
#[test]
fn a_commit_holds_its_table_not_the_file() {
    counted(|| {
        let section = vec![7_u8; 1 << 20];
        let mut w = Writer::create(Mem::new(Vec::with_capacity(4 << 20))).unwrap();
        w.add_section("big", Kind::PRIVATE, &section, None).unwrap();
        let (_, peak) = peak_of(|| w.commit().unwrap());
        assert!(peak < 1 << 16, "a commit of a file of 1 MiB held {peak} B");
    });
}

/// What a container reserves for the values of the blocks is what it holds once each section
/// was asked for, to the byte: fails for a rule that counts less, or that counts what is not held.
#[test]
fn an_open_file_reserves_what_it_holds_for_the_blocks_of_its_sections() {
    counted(|| {
        let mut w = Writer::create(Mem::default()).unwrap();
        // Around a page of values, 512 blocks, and a word of bits, 64 blocks.
        for blocks in [0, 1, 64, 65, 512, 513, 1100] {
            let section = vec![7; blocks * 4096];
            w.add_section(&format!("s{blocks}"), Kind::PRIVATE, &section, None)
                .unwrap();
        }
        w.commit().unwrap();
        let file = Container::open(w.into_sink()).unwrap();
        let file = file.within(&Memory::unlimited()).unwrap();
        let ((), held) = kept_by(|| {
            for entry in file.entries() {
                file.section(&entry.name).unwrap();
            }
        });
        assert!(held > 0, "the sections hold nothing");
        assert_eq!(u64::try_from(held).unwrap(), file.held_bytes());
    });
}

#[test]
fn every_sizing_rule_covers_the_heap_it_sizes() {
    counted(|| {
        for (seed, n, degree, events) in [(1, 3000, 4, 1), (2, 20_000, 8, 3), (3, 70_000, 2, 2)] {
            let lists = graph(seed, n, degree, events);
            let (index, data, _) = encode(&lists);
            sized_structures(index.as_bytes(), &data);
            operations(&lists, &graph(seed + 100, n, degree / 2 + 1, 1));
        }
    });
}

/// A column of one-row batches, the most layout and footer a column can have for its
/// rows (40 and 24 bytes a batch), is digested and checked within its reservations.
#[test]
fn a_column_of_one_row_batches_is_read_within_its_reservations() {
    counted(|| {
        let bytes = file(&graph(5, 600, 2, 1), false, 1);
        let (report, phases) = beyond_ledger(|memory| verify(&bytes, Depth::Deep, memory).unwrap());
        assert!(report.problems.is_empty(), "{report:?}");
        within("verify --deep", &phases);
    });
}

/// A column of a stored result with the largest layout a reader accepts, 64 KiB, is opened
/// in at most 256 KiB, a fixed size that needs no reservation (below 1 MiB, ADR 0035).
#[test]
fn a_column_of_a_result_is_opened_in_a_small_fixed_size() {
    counted(|| {
        let batches = ((64 << 10) - 88) / 40;
        let mut w = Writer::create(Mem::default()).unwrap();
        let graph = GraphIdentity::of_no_graph();
        let key = ResultKey::new(graph, "op", 1, true).unwrap();
        let key = key.describe(Domain::Pairs, [("x", Role::Value)]).unwrap();
        w.begin_result(&key, &Provenance::default()).unwrap();
        let spec = ColumnSpec {
            batch_rows: 8,
            ..ColumnSpec::new("x", ColumnType::UInt32, 8 * batches)
        };
        let mut column = w.result_column(&key, &spec).unwrap();
        for _ in 0..batches {
            column.write_batch(&[Values::U32(&[7; 8])], &[]).unwrap();
        }
        column.finish().unwrap();
        w.commit().unwrap();
        let file = Container::open(Unmapped(w.into_sink())).unwrap();
        let found = file.find_columns(&key).unwrap().unwrap();
        let ((), peak) = peak_of(|| {
            let column = found.column("x").unwrap();
            assert_eq!(column.layout().batches().len(), 1636);
            column.open().unwrap();
        });
        assert!((64 << 10..=256 << 10).contains(&peak), "{peak} B");
    });
}

/// A provenance record of the largest size a reader accepts, 64 KiB, is read in less than 1 MiB, a
/// fixed size that needs no reservation (ADR 0035): also one of the fields that take the most memory
/// for their bytes, inputs without a name and parameters of short names.
#[test]
fn a_record_is_read_in_a_small_fixed_size() {
    counted(|| {
        let inputs = |count| Provenance {
            inputs: vec![Input::default(); count],
            ..Provenance::default()
        };
        let parameters = |count: usize| Provenance {
            parameters: (0..count)
                .map(|i| (format!("{i:x}"), String::new()))
                .collect(),
            ..Provenance::default()
        };
        let text = |count| Provenance {
            engine: "e".repeat(count),
            ..Provenance::default()
        };
        let records: [(&str, &dyn Fn(usize) -> Provenance); 3] = [
            ("inputs", &inputs),
            ("parameters", &parameters),
            ("text", &text),
        ];
        for (what, record) in records {
            // The most of them that a record holds.
            let holds = |count| {
                let mut w = Writer::create(Mem::default()).unwrap();
                w.add_provenance("p", &record(count)).ok()?;
                w.commit().unwrap();
                Some(w.into_sink())
            };
            let (mut some, mut none) = (0, 64 << 10);
            while some + 1 < none {
                let middle = usize::midpoint(some, none);
                match holds(middle) {
                    Some(_) => some = middle,
                    None => none = middle,
                }
            }
            let file = Container::open(Unmapped(holds(some).unwrap())).unwrap();
            assert!(
                file.get("p").unwrap().len > (64 << 10) - 64,
                "{what}: {some}"
            );
            let (_, peak) = peak_of(|| file.read_provenance("p").unwrap());
            assert!((64 << 10..1 << 20).contains(&peak), "{what}: {peak} B");
        }
    });
}

/// A merge holds each union of two lists in its reservation, also where one side is
/// empty: a hub of 7,000 entries merged with a graph without edges; and where a task's
/// union grows, from a list of 5,000 entries to one of 10,000, it does not hold the old
/// buffer beside the new one.
#[test]
fn a_merge_with_an_empty_side_holds_the_union_in_its_reservation() {
    counted(|| {
        let hub = graph(4, 70_000, 2, 1);
        let mut grows: Lists = vec![Vec::new(); 20_000];
        grows[0] = (1..5_001).map(|t| (t, 1)).collect();
        grows[1] = (2..10_002).map(|t| (t, 1)).collect();
        for lists in [hub, grows] {
            let empty: Lists = vec![Vec::new(); lists.len()];
            let ((a_index, a_data, _), (b_index, b_data, _)) = (encode(&lists), encode(&empty));
            let a = Adjacency::new(&a_index, &a_data).unwrap();
            let b = Adjacency::new(&b_index, &b_data).unwrap();
            for (x, y) in [(&a, &b), (&b, &a)] {
                let (_, phases) = beyond_ledger(|memory| merge(x, y, memory).unwrap());
                within("a merge with an empty side", &phases);
            }
        }
    });
}

/// The digests hold the list they decode in their reservation: one hub of 2^18
/// entries, 1 MiB of ids, in a file whose index is small beside it.
#[test]
fn the_digests_hold_a_hub_list_in_their_reservation() {
    counted(|| {
        let n = 1_u32 << 18;
        let mut lists: Lists = vec![Vec::new(); n as usize + 1];
        lists[0] = (1..=n).map(|t| (t, 1)).collect();
        let (index, data, _) = encode(&lists);
        let mut w = Writer::create(Mem::default()).unwrap();
        let index = index.as_bytes();
        w.add_section("adjacency.out.index", Kind::ADJACENCY_INDEX, index, None)
            .unwrap();
        w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &data, None)
            .unwrap();
        let (_, phases) =
            beyond_ledger(|memory| compute(w.sink(), w.entries(), (true, false), memory).unwrap());
        within("the digests of a hub", &phases);
    });
}

/// The bytes of a data part, counted and not kept.
struct Counted(u64);

impl Output for Counted {
    fn len(&self) -> u64 {
        self.0
    }

    fn put(&mut self, bytes: &[u8]) {
        self.0 += widen(bytes.len());
    }

    fn zeros(&mut self, count: usize) {
        self.0 += widen(count);
    }

    fn set(&mut self, _: u64, _: u8) {}
}

/// An index made holds no more than [`index_bytes_bound`], and neither it nor its writer a
/// byte beyond the ledger, on shapes whose lines and items each take their largest share of
/// the bound. And the bound is not loose: where every line is of empty lists or of wide
/// items, the index is within 1/64 of it and 4 lines.
#[test]
fn an_index_made_holds_no_more_than_its_bound() {
    // A shape: its name, its lists, the degree of list `v`, and whether the bound is near.
    type Shape = (&'static str, u32, fn(u32) -> u32, bool);
    let shapes: [Shape; 6] = [
        ("one short list", 1, |_| 5, true),
        ("2^20 nodes without an edge", 1 << 20, |_| 0, true),
        ("2^17 + 3 nodes of degree 1", (1 << 17) + 3, |_| 1, false),
        ("lists of 16 entries", 100_000, |_| 16, false),
        ("lists of 2^16 entries", 200, |_| 1 << 16, true),
        (
            "mixed degrees",
            70_001,
            |v| (v * 7919) % 97 + (u32::from(v % 1000 == 0) << 16),
            false,
        ),
    ];
    let beyond = counted(|| {
        let mut beyond = Vec::new();
        for (shape, lists, degree, tight) in shapes {
            let entries: u64 = (0..lists).map(|v| u64::from(degree(v))).sum();
            let (index, phases) = beyond_ledger(|memory| {
                let mut data = Counted(0);
                let mut writer = ListWriter::new(memory, 0).unwrap();
                writer.reserve(lists, entries).unwrap();
                for v in 0..lists {
                    writer.push(0..degree(v), &mut data).unwrap();
                }
                writer.finish(false, &mut data).unwrap().heap_bytes()
            });
            if !phases.is_empty() {
                beyond.push((shape, phases));
            }
            let bound = index_bytes_bound(u64::from(lists), entries);
            assert!(index <= bound, "{shape}: {index} B above {bound} B");
            assert!(
                !tight || bound <= index + index / 64 + 256,
                "{shape}: a bound of {bound} B for an index of {index} B"
            );
        }
        beyond
    });
    assert_eq!(beyond, [], "heap held beyond the ledger");
}

/// The encoder of lists in memory reserves no more than [`encoder_bytes`], and holds nothing beyond
/// the ledger, on shapes where each of its three steps holds the most, on one thread and on four.
/// And the bound is not loose: where the data is most of what it holds, it is within 1/8 of it.
#[test]
fn the_encoder_holds_no_more_than_its_bound() {
    // A shape: its name, its lists, the degree of list `v`, and whether the bound is near.
    type Shape = (&'static str, u32, fn(u32) -> u32, bool);
    let shapes: [Shape; 6] = [
        ("no list", 0, |_| 0, false),
        ("one short list", 1, |_| 5, false),
        ("2^17 nodes without an edge", 1 << 17, |_| 0, false),
        ("lists of 16 entries", 50_000, |_| 16, false),
        ("lists of 100 entries", 100_000, |_| 100, true),
        ("lists of 2^16 entries", 200, |_| 1 << 16, true),
    ];
    counted(|| {
        for (shape, nodes, degree, tight) in shapes {
            let ends = (0..nodes).scan(0, |end, v| {
                *end += u64::from(degree(v));
                Some(*end)
            });
            let offsets: Vec<u64> = std::iter::once(0).chain(ends).collect();
            let targets: Vec<u32> = (0..nodes).flat_map(|v| 0..degree(v)).collect();
            for threads in [1, 4] {
                let budget = Arc::new(Budget::unlimited());
                let memory = Memory::new(budget.clone());
                let threads = NonZeroUsize::new(threads).unwrap();
                let encoded =
                    par::with_threads(threads, || encode_within(&offsets, &targets, &memory));
                let (encoded, held) = encoded.unwrap().unwrap();
                let (entries, data) = (widen(targets.len()), widen(encoded.data.len()));
                assert_eq!(held.bytes(), data, "{shape}");
                let bound = encoder_bytes(nodes, entries, data, threads.get());
                let peak = budget.peak();
                assert!(peak <= bound, "{shape}: {peak} B above {bound} B");
                assert!(
                    !tight || bound - peak <= peak / 8,
                    "{shape}: {peak}, {bound} B"
                );
            }
            let (_, phases) = beyond_ledger(|memory| encode_within(&offsets, &targets, memory));
            within(shape, &phases);
        }
    });
}

/// The statistics of an adjacency (`docs/spec/eg-adjacency.md` § 3.3), counted from the
/// index with all the partial counts at once (2^22 nodes are 64 tasks): the heap they add
/// stays within what a build reserves for them, [`STATS_HEAP_BYTES`], whatever the node
/// count.
///
/// The most heap the code can hold, as it holds it, is below the reservation, and every
/// count measured is below that: while the profile is counted, the 64 partial counts,
/// each a whole [`DegreeProfile`] with its own entries per range (at most [`MAX_RANGES`]
/// in all), and the merged entries per range as they grow (the old block and a new one
/// of at most twice as many); then the merged entries and the largest section. About
/// 70,656 B on 64-bit targets, 3,728 B below the reservation, which counts a partial
/// count as the section's fixed part.
#[test]
fn the_statistics_add_at_most_their_reservation() {
    let ranges = usize::try_from(MAX_RANGES).unwrap() * size_of::<u64>();
    let counting = 64 * size_of::<DegreeProfile>() + ranges + 3 * ranges;
    let writing = ranges + AdjacencyStats::section_bytes(u32::MAX);
    let most = counting.max(writing);
    // And not far above it: a looser reservation refuses budgets that fit.
    assert!(
        most <= STATS_HEAP_BYTES && STATS_HEAP_BYTES < 2 * most,
        "the statistics can hold {most} B, against their {STATS_HEAP_BYTES} B"
    );
    counted(|| {
        for nodes in [1_000_u32, 70_000, 1 << 22] {
            let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
            let (mut lists, mut data) = (ListCounts::default(), Counted(0));
            for v in 0..nodes {
                let d = v % 7;
                writer.push(0..d, &mut data).unwrap();
                lists.add_list(v, 0..d);
            }
            let index = writer.finish(false, &mut data).unwrap();
            let in_lists = InLists {
                data_bytes: index.data_bytes(),
                max_degree: 6,
            };
            let (bytes, heap) = peak_of(|| {
                AdjacencyStats::new(DegreeProfile::of(&index), lists, in_lists).to_bytes(&[0; 32])
            });
            assert_eq!(bytes.len(), AdjacencyStats::section_bytes(nodes));
            assert!(
                heap <= widen(most) + NOISE,
                "{nodes} nodes: {heap} bytes above the {most} B the code can hold"
            );
        }
    });
}
