// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The identity of a graph whose record says `duplicates` = `sum`, whose pairs are
//! counted in the column `edges` (`docs/spec/eg-container.md` § 6): that of the same
//! rows kept as events, checked by `verify --deep` with the lists, and refused where a
//! record gives the identity of the pairs alone, as files written before did.
//!
//! Not run under Miri: safe code, and hashing makes it take minutes there.

#![cfg(not(miri))]

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, par};
use everygraph_format::columns::{
    ColumnSpec, ColumnType, SectionNames, TimeUnit, Values, write_column,
};
use everygraph_format::container::{
    Container, ContainerError, Domain, Entry, GraphIdentity, Kind, Provenance, ResultKey, Role,
    Writer,
};
use everygraph_format::identity::{self, GROUP, seal};
use everygraph_format::verify::{Depth, Problem, verify};
use everygraph_oracle::tier::tier;

use crate::support::{Counting, Failing, Unmapped, add_summed, add_with_events};

type Mem = MemorySource<Vec<u8>>;

/// A graph as lists of (neighbour, rows), each list strictly increasing.
type Lists = Vec<Vec<(u32, u64)>>;

const OUT: &str = "adjacency.out";
const RECORD: &str = "provenance/ingest";

fn record(duplicates: &str, directed: bool) -> Provenance {
    let directed = if directed { "true" } else { "false" };
    Provenance {
        operation: "ingest".into(),
        parameters: [
            ("directed", directed),
            ("self_loops", "keep"),
            ("duplicates", duplicates),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into(),
        ..Provenance::default()
    }
}

/// The file `add` fills, sealed as a build with `duplicates` seals it.
fn sealed(duplicates: &str, directed: bool, add: impl FnOnce(&mut Writer<Mem>)) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    add(&mut w);
    let record = record(duplicates, directed);
    seal(&mut w, RECORD, record, directed, &Memory::unlimited()).unwrap();
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// A sink that is read by copies, as the file that a build writes: no read of it fails.
fn copied() -> Failing<Mem> {
    Failing {
        inner: Mem::default(),
        bad: 0..0,
    }
}

/// The directed graph of `lists`, its rows counted in batches of `batch_rows` rows.
fn summed(lists: &Lists, batch_rows: Option<u64>) -> Vec<u8> {
    sealed("sum", true, |w| add_summed(w, OUT, lists, batch_rows))
}

fn identity(file: &[u8]) -> Result<GraphIdentity, ContainerError> {
    Container::open(MemorySource::new(file))?.graph_identity()
}

/// What `verify --deep` finds; the same from a source that is not mapped.
fn problems(file: &[u8]) -> Vec<Problem> {
    let memory = Memory::unlimited();
    let mapped = verify(&MemorySource::new(file), Depth::Deep, &memory).unwrap();
    let copied = verify(&Unmapped(MemorySource::new(file)), Depth::Deep, &memory).unwrap();
    assert_eq!(mapped, copied);
    assert!(mapped.unchecked.is_empty(), "{mapped:?}");
    mapped.problems
}

fn oracle(lists: &Lists) -> GraphIdentity {
    let hash = |b: &[u8]| *blake3::hash(b).as_bytes();
    GraphIdentity::from_bytes(everygraph_oracle::identity::graph_identity(
        true, lists, hash,
    ))
}

/// A graph of several groups of nodes and of entries: a hub longer than a group, and
/// lists of up to 40 neighbours, each pair with `rows(entry)` rows.
fn lists(rows: impl Fn(u64) -> u64) -> Lists {
    let n = GROUP + 500;
    let mut entry = 0;
    (0..n)
        .map(|v| {
            let step = if v == 7 { 1 } else { 1 + n / (1 + v % 41) };
            (v % step..n)
                .step_by(step as usize)
                .map(|t| {
                    entry += 1;
                    (t, rows(entry - 1))
                })
                .collect()
        })
        .collect()
}

/// The identity covers the rows of each pair as it covers events: however the counts
/// are cut into batches, read from memory or by copies, and where one pair alone, the
/// last, has a second row. Without one, it is the identity of the pairs met once.
#[test]
fn a_summed_graph_has_the_identity_of_the_same_rows_as_events() {
    let entries = lists(|_| 1).iter().map(Vec::len).sum::<usize>() as u64;
    let last = |entry| 1 + u64::from(entry == entries - 1);
    let mut seen = Vec::new();
    for lists in [
        lists(|_| 1),
        lists(|entry| 1 + entry % 5),
        lists(last),
        vec![vec![(1, 3)], Vec::new()],
        vec![Vec::new(); 3],
        Vec::new(),
    ] {
        let events = sealed("events", true, |w| add_with_events(w, OUT, &lists));
        let id = identity(&events).unwrap();
        assert_eq!(id, oracle(&lists));
        // Each batch takes 4 KiB of the file and more: the least size is for a few pairs, or
        // for a night.
        let least = if lists.len() > 3 {
            tier().pick(1 << 12, 8, 8)
        } else {
            8
        };
        for batch_rows in [None, Some(least), Some(1 << 16)] {
            let file = summed(&lists, batch_rows);
            assert_eq!(identity(&file).unwrap(), id);
            assert_eq!(problems(&file), []);
        }
        // Computed from a source read by copies, as a build reads its own file.
        let mut w = Writer::create(copied()).unwrap();
        add_summed(&mut w, OUT, &lists, Some(1024));
        let record = record("sum", true);
        seal(&mut w, RECORD, record, true, &Memory::unlimited()).unwrap();
        assert_eq!(w.graph_identity().unwrap(), id);
        assert!(!seen.contains(&id));
        seen.push(id);
    }
}

/// The counts are read without a byte of heap to plan: the seal of a summed graph holds
/// at most what it holds when no pair has a second row, whose counts are not hashed.
#[test]
fn the_counts_add_nothing_to_what_a_build_plans() {
    let peak = |lists: &Lists| {
        let mut w = Writer::create(copied()).unwrap();
        add_summed(&mut w, OUT, lists, None);
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let record = record("sum", true);
        par::with_threads(NonZeroUsize::MIN, || {
            seal(&mut w, RECORD, record, true, &memory).unwrap();
        })
        .unwrap();
        budget.peak()
    };
    assert_eq!(peak(&lists(|entry| 1 + entry % 5)), peak(&lists(|_| 1)));
}

/// A result of the pairs each met once, as `"collapse"` keeps them, is not one of the same
/// pairs with their rows summed, in either form of a result: the writer does not keep it
/// in the summed file, and where its sections were copied there it is served for neither
/// graph. Both files hold the same lists, and the results have the same parameters.
#[test]
fn a_result_of_the_collapsed_rows_is_not_served_for_the_summed_ones() {
    let rows: Lists = vec![vec![(1, 3), (2, 1)], vec![(2, 2)], Vec::new()];
    let once: Lists = rows
        .iter()
        .map(|l| l.iter().map(|&(t, _)| (t, 1)).collect())
        .collect();
    let mut summed = Writer::update(Mem::new(summed(&rows, None))).unwrap();
    let collapsed = sealed("collapse", true, |w| add_with_events(w, OUT, &once));
    let mut collapsed = Writer::update(Mem::new(collapsed)).unwrap();
    let lists = |w: &Writer<Mem>| {
        let hash = |part: &str| w.get(&format!("{OUT}{part}")).unwrap().hash;
        (hash(".index"), hash(".data"))
    };
    assert_eq!(lists(&summed), lists(&collapsed));

    let keys = |w: &Writer<Mem>| {
        let key = |operation| ResultKey::new(w.graph_identity().unwrap(), operation, 1, true);
        let ranks = key("pagerank").unwrap().with("weight", "edges").unwrap();
        let ranks = ranks.describe(Domain::Nodes, [("rank", Role::Value)]);
        (key("measure").unwrap(), ranks.unwrap())
    };
    let store = |w: &mut Writer<Mem>,
                 (measure, ranks): &(ResultKey, ResultKey),
                 x: f64|
     -> Result<(), ContainerError> {
        let about = Provenance::default();
        w.add_result(measure, &about, &[x])?;
        w.begin_result(ranks, &about)?;
        let spec = ColumnSpec::new("rank", ColumnType::Float64, 3);
        let mut column = w.result_column(ranks, &spec).unwrap();
        column.write_batch(&[Values::F64(&[x; 3])], &[]).unwrap();
        column.finish().unwrap();
        w.commit().map(drop)
    };
    let (of_once, of_rows) = (keys(&collapsed), keys(&summed));
    store(&mut collapsed, &of_once, 0.25).unwrap();
    for refused in [
        summed
            .add_result(&of_once.0, &Provenance::default(), &[0.25])
            .map(drop),
        summed.begin_result(&of_once.1, &Provenance::default()),
    ] {
        let error = refused.unwrap_err().to_string();
        assert!(error.contains("of another graph"), "{error}");
    }

    // Copied section by section, as a program that does not ask for the identity would.
    let file = Container::open(MemorySource::new(collapsed.sink().as_slice().unwrap())).unwrap();
    let results = file
        .entries()
        .iter()
        .filter(|e| e.name.starts_with("results/"));
    let (records, sections): (Vec<&Entry>, Vec<_>) =
        results.partition(|e| e.kind == Kind::PROVENANCE);
    for e in records {
        let record = file.read_provenance(&e.name).unwrap();
        summed.add_provenance(&e.name, &record).unwrap();
    }
    for e in sections {
        let mut bytes = vec![0; usize::try_from(e.len).unwrap()];
        file.source().read_at(e.offset, &mut bytes).unwrap();
        summed
            .add_section(&e.name, e.kind, &bytes, e.provenance.as_deref())
            .unwrap();
    }
    summed.commit().unwrap();
    let served = |w: &Writer<Mem>, (measure, ranks): &(ResultKey, ResultKey)| {
        let file = Container::open(MemorySource::new(w.sink().as_slice().unwrap())).unwrap();
        let measure = file.find_result(measure).unwrap().is_some();
        (measure, file.find_columns(ranks).unwrap().is_some())
    };
    assert_eq!(served(&collapsed, &of_once), (true, true));
    assert_eq!(served(&summed, &of_once), (false, false));
    assert_eq!(served(&summed, &of_rows), (false, false));
    store(&mut summed, &of_rows, 0.5).unwrap();
    assert_eq!(served(&summed, &of_rows), (true, true));
}

/// The rows of a pair are its count only where the record says so: a column `edges` of
/// a graph read with another option is the user's, and stays outside the identity.
#[test]
fn a_column_named_edges_of_another_graph_stays_outside() {
    let once: Lists = vec![vec![(1, 1), (2, 1)], vec![(2, 1)], Vec::new()];
    for duplicates in ["events", "collapse"] {
        let plain = sealed(duplicates, true, |w| add_with_events(w, OUT, &once));
        let with_column = sealed(duplicates, true, |w| {
            add_with_events(w, OUT, &once);
            let spec = ColumnSpec::new("edges", ColumnType::UInt64, 3);
            write_column(w, "adjacency.out.pair", &spec, &[4_u64, 5, 6][..], None).unwrap();
        });
        assert_eq!(identity(&plain).unwrap(), identity(&with_column).unwrap());
        assert_eq!(problems(&with_column), []);
    }
}

/// `file` with the parameters `with` put into the record of its graph.
fn recorded(file: Vec<u8>, with: &[(&str, String)]) -> Vec<u8> {
    let w = Writer::update(Mem::new(file)).unwrap();
    let old = Container::open(MemorySource::new(w.sink().as_slice().unwrap())).unwrap();
    let mut record = old.read_provenance(RECORD).unwrap();
    drop(old);
    for (key, value) in with {
        record.parameters.insert((*key).into(), value.clone());
    }
    under(w, "provenance/other", &record)
}

/// The file `w` holds with `record` added as `name` and named by every section.
fn under(mut w: Writer<Mem>, name: &str, record: &Provenance) -> Vec<u8> {
    let kind = |e: &Entry| e.kind != Kind::PROVENANCE;
    let sections = w.entries().filter(|e| kind(e)).map(|e| e.name.to_string());
    let sections: Vec<String> = sections.collect();
    w.add_provenance(name, record).unwrap();
    for section in sections {
        w.set_provenance(&section, Some(name)).unwrap();
    }
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// A file sealed when the identity left the counts out gives none: its record names the
/// index and the data alone as what the identity was computed from. It must be built
/// again. So must one whose counts were written again, and one that lost them. The first
/// is whole: `verify --deep` finds no problem, and says that the identity is unchecked.
#[test]
fn an_identity_that_left_the_counts_out_is_not_read() {
    let lists: Lists = vec![vec![(1, 3)], Vec::new()];
    let once: Lists = vec![vec![(1, 1)], Vec::new()];
    let file = summed(&lists, None);
    let container = Container::open(MemorySource::new(&file[..])).unwrap();
    let hash = |name: &str| container.get(name).unwrap().hash;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&hash("adjacency.out.index"));
    hasher.update(&hash("adjacency.out.data"));
    let pairs_alone = hasher.finalize().to_hex().to_string();
    let old = recorded(
        file.clone(),
        &[
            ("graph", oracle(&once).to_string()),
            ("graph.sections", pairs_alone),
        ],
    );
    assert!(matches!(identity(&old), Err(ContainerError::NoIdentity)));
    let report = verify(&Mem::new(old.clone()), Depth::Deep, &Memory::unlimited()).unwrap();
    assert!(report.is_intact() && report.notes.is_empty(), "{report:?}");
    assert_eq!(report.unchecked.len(), 1, "{report:?}");
    assert!(report.unchecked[0].contains("built again"), "{report:?}");

    let edges = SectionNames::new("adjacency.out.pair", "edges");
    let without = |old: &[u8]| {
        let mut w = Writer::update(Mem::new(old.to_vec())).unwrap();
        for name in [&edges.column, &edges.layout, &edges.stats] {
            w.remove(name).unwrap();
        }
        w
    };
    for old in [&file, &old] {
        let mut w = without(old);
        w.commit().unwrap();
        let found = w.graph_identity();
        assert!(matches!(found, Err(ContainerError::NoIdentity)));
    }
    let mut w = without(&file);
    let spec = ColumnSpec::new("edges", ColumnType::UInt64, 1);
    write_column(&mut w, "adjacency.out.pair", &spec, &[4_u64][..], None).unwrap();
    w.commit().unwrap();
    let found = w.graph_identity();
    assert!(matches!(found, Err(ContainerError::NoIdentity)));
    let report = verify(w.sink(), Depth::Deep, &Memory::unlimited()).unwrap();
    let other = |p: &Problem| p.what.contains("the identity of other sections");
    assert!(report.problems.iter().any(other), "{report:?}");
}

/// `verify --deep` computes the identity of a summed graph from its counts: the identity
/// of the pairs alone is a wrong one, though its record names the right sections.
#[test]
fn verify_finds_the_wrong_identity_of_a_summed_graph() {
    let once: Lists = vec![vec![(1, 1)], Vec::new()];
    let file = summed(&vec![vec![(1, 3)], Vec::new()], None);
    let wrong = recorded(file, &[("graph", oracle(&once).to_string())]);
    let found = problems(&wrong);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].section.as_deref(), Some("adjacency.out.index"));
    assert!(found[0].what.contains("gives the graph identity"));
}

/// The counts are checked with the lists: those of an in-adjacency are the transpose's,
/// and those of an undirected graph are the same at both ends of a pair, though every
/// column has the same values and so the same statistics.
#[test]
fn the_counts_of_a_pair_are_the_same_at_both_ends() {
    let out: Lists = vec![vec![(1, 3), (2, 5)], vec![(2, 1)], Vec::new()];
    let both = |inn: &Lists| {
        problems(&sealed("sum", true, |w| {
            add_summed(w, OUT, &out, None);
            add_summed(w, "adjacency.in", inn, None);
        }))
    };
    assert_eq!(
        both(&vec![Vec::new(), vec![(0, 3)], vec![(0, 5), (1, 1)]]),
        []
    );
    let found = both(&vec![Vec::new(), vec![(0, 5)], vec![(0, 3), (1, 1)]]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].what.contains("is not the transpose"), "{found:?}");

    let undirected = |lists: &Lists| {
        problems(&sealed("sum", false, |w| {
            add_summed(w, OUT, lists, None);
        }))
    };
    assert_eq!(undirected(&vec![vec![(1, 3)], vec![(0, 3)]]), []);
    let found = undirected(&vec![vec![(1, 3)], vec![(0, 4)]]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].what.contains("not symmetric"), "{found:?}");
}

/// Counts that are not one `uint64` of at least 1 for each pair, in sections of the kinds
/// of a column, and events beside them, give no identity and are found.
#[test]
fn counts_of_another_form_are_refused() {
    let once: Lists = vec![vec![(1, 1), (2, 1)], vec![(2, 1)], Vec::new()];
    let edges = |ty, rows, nullable| ColumnSpec {
        nullable,
        ..ColumnSpec::new("edges", ty, rows)
    };
    let time = ColumnType::Timestamp(TimeUnit::Second);
    let signed = [1_i64, 2, 3];
    for (spec, values) in [
        (edges(time, 3, false), Values::I64(&signed)),
        (edges(ColumnType::Int64, 3, false), Values::I64(&signed)),
        (edges(ColumnType::UInt64, 2, false), Values::U64(&[1, 2])),
        (edges(ColumnType::UInt64, 3, true), Values::U64(&[1, 2, 3])),
    ] {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_with_events(&mut w, OUT, &once);
        write_column(&mut w, "adjacency.out.pair", &spec, values, None).unwrap();
        refused(w, "is not one uint64 for each pair");
    }
    let mut w = Writer::create(Mem::default()).unwrap();
    add_with_events(&mut w, OUT, &once);
    refused(w, "the column edges of its pairs is missing");
    let mut w = Writer::create(Mem::default()).unwrap();
    let mut events = once.clone();
    events[0][0].1 = 2;
    add_with_events(&mut w, OUT, &events);
    refused(w, "an events section in a graph that sums its duplicates");

    // A pair of no row, met before a pair with two and after it.
    for zero in [[0_u64, 1, 1], [0, 2, 1], [2, 1, 0]] {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_with_events(&mut w, OUT, &once);
        let spec = edges(ColumnType::UInt64, 3, false);
        write_column(&mut w, "adjacency.out.pair", &spec, &zero[..], None).unwrap();
        refused(w, "a pair of 0 edges");
    }

    // The bytes of the column and of its layout, each in a section of another kind.
    let names = SectionNames::new("adjacency.out.pair", "edges");
    for name in [&names.column, &names.layout] {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_summed(&mut w, OUT, &once, None);
        let bytes = section(&w, name);
        w.remove(name).unwrap();
        w.add_section(name, Kind::PRIVATE, &bytes, None).unwrap();
        refused(w, "the column edges of its pairs is missing");
    }
}

/// The bytes of section `name` of the file that `w` writes.
fn section(w: &Writer<Mem>, name: &str) -> Vec<u8> {
    let entry = w.get(name).unwrap();
    let mut bytes = vec![0; usize::try_from(entry.len).unwrap()];
    w.sink().read_at(entry.offset, &mut bytes).unwrap();
    bytes
}

/// What reading a file costs follows its length, whatever its counts claim: here 2^20
/// pairs whose 64 batches of counts all start at the same 128 KiB, 8 MiB of counts to
/// read. With a data part of another length than its index says, the counts are not read
/// at all. With the right one, each pair has a byte of data or more to pay for its 8
/// bytes of counts, which are read twice: once for a pair of two rows, then to hash.
#[test]
fn counts_that_claim_more_than_the_file_holds_cost_no_more_than_its_length() {
    let (batch, batches) = (1_u64 << 14, 64);
    let nodes = 1 << 10;
    let lists: Lists = vec![(0..nodes).map(|t| (t, 1)).collect(); nodes as usize];
    let mut whole = Writer::create(Mem::default()).unwrap();
    add_summed(&mut whole, OUT, &lists, Some(batch));
    let edges = SectionNames::new("adjacency.out.pair", "edges");
    let (column, mut layout) = (
        section(&whole, &edges.column),
        section(&whole, &edges.layout),
    );
    let records = layout.len() - 40 * batches;
    let first = layout[records + 24..records + 32].to_vec();
    for record in layout[records..].chunks_exact_mut(40) {
        record[24..32].copy_from_slice(&first);
    }
    let start = usize::try_from(u64::from_le_bytes(first.try_into().unwrap())).unwrap();
    let column = &column[..start + 8 * usize::try_from(batch).unwrap()];
    let (index, data) = (
        section(&whole, "adjacency.out.index"),
        section(&whole, "adjacency.out.data"),
    );
    for (data, times) in [(&data[..64], 4), (&data[..], 16)] {
        let mut w = Writer::create(Mem::default()).unwrap();
        for (name, kind, bytes) in [
            ("adjacency.out.index", Kind::ADJACENCY_INDEX, &index[..]),
            ("adjacency.out.data", Kind::ADJACENCY_DATA, data),
            (&edges.column, Kind::COLUMN, column),
            (&edges.layout, Kind::COLUMN_LAYOUT, &layout),
        ] {
            w.add_section(name, kind, bytes, None).unwrap();
        }
        let file = under(w, RECORD, &record("sum", true));
        let source = Counting::new(MemorySource::new(&file[..]));
        let memory = Memory::unlimited();
        let report = verify(&source, Depth::Deep, &memory).unwrap();
        assert!(!report.is_intact());
        let most = times * file.len() as u64;
        let read = source.bytes.swap(0, Ordering::Relaxed);
        assert!(read <= most, "verify read {read} B of {} B", file.len());
        let container = Container::open(&source).unwrap();
        identity::compute(&source, container.entries(), (true, true), &memory).unwrap_err();
        let read = source.bytes.load(Ordering::Relaxed);
        assert!(read <= most, "compute read {read} B of {} B", file.len());
    }
}

/// Checks that no summed graph is sealed from `w`, for the reason `why`, and that
/// `verify` finds it in the file that is written with the record of one.
fn refused(mut w: Writer<Mem>, why: &str) {
    let memory = Memory::unlimited();
    let error = seal(&mut w, RECORD, record("sum", true), true, &memory).unwrap_err();
    assert!(error.to_string().contains(why), "{error}");
    let mut record = record("sum", true);
    let digests = identity::compute(w.sink(), w.entries(), (true, false), &memory).unwrap();
    record.parameters.extend(digests.parameters());
    let file = under(w, RECORD, &record);
    let report = verify(&Mem::new(file), Depth::Deep, &memory).unwrap();
    let found = report.problems;
    assert!(found.iter().any(|p| p.what.contains(why)), "{found:?}");
}

/// A layout whose batches point past the column, or that is cut short, is an error, not
/// a read of other bytes.
#[test]
fn a_layout_that_points_outside_its_column_is_refused() {
    let lists: Lists = vec![(0..20).map(|t| (t, 2)).collect(); 20];
    let mut w = Writer::create(Mem::default()).unwrap();
    add_summed(&mut w, OUT, &lists, Some(64));
    let edges = SectionNames::new("adjacency.out.pair", "edges");
    let layout = section(&w, &edges.layout);
    let column_len = w.get(&edges.column).unwrap().len;
    // The last batch: 400 pairs in batches of 64 leave it 16 rows, 128 bytes.
    let last = layout.len() - 16;
    let at = |start: u64| {
        let mut layout = layout.clone();
        layout[last..last + 8].copy_from_slice(&start.to_le_bytes());
        layout
    };
    for (damaged, sound) in [
        (at(column_len - 128), true),
        (at(column_len - 127), false),
        (at(u64::MAX - 7), false),
        (layout[..last].to_vec(), false),
        (layout[..79].to_vec(), false),
        (Vec::new(), false),
    ] {
        let mut w = Writer::create(Mem::default()).unwrap();
        add_summed(&mut w, OUT, &lists, Some(64));
        w.remove(&edges.layout).unwrap();
        w.add_section(&edges.layout, Kind::COLUMN_LAYOUT, &damaged, None)
            .unwrap();
        let memory = Memory::unlimited();
        let error = seal(&mut w, RECORD, record("sum", true), true, &memory)
            .unwrap_err()
            .to_string();
        // Within the column, the digest of the column finds the wrong position.
        let by_digest = error.contains("not the one its shape implies");
        assert_eq!(by_digest, sound, "{error}");
    }
}
