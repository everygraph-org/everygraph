// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The container on untrusted bytes: nothing may panic, and what is accepted must be
//! consistent.
//!
//! The first byte picks the mode:
//! - 0: a table of contents, decoded at the offset the next 8 bytes give; one that
//!   decodes encodes and decodes again to the same entries;
//! - 1: a provenance record; one that decodes encodes and decodes again to itself;
//! - 2: a whole file: opened, verified (`verify_all` and a deep `verify`, which must
//!   agree), its records read, its graph identity, column digests, the statistics of
//!   its adjacencies (one that reads writes the same bytes again) and results (with the
//!   inputs that make them stale, and every value of every column of a result in its
//!   stored form, which a file `verify` calls intact must give) read, and compacted into
//!   a copy that verifies;
//! - 3: a decision seed: the first half of the input is a list of writer operations that
//!   build a valid file (a graph with its statistics, identity and column digests, its
//!   duplicates summed or not, results in their stored form, of three domains with facts
//!   and nulls, some that read a column), the second half damages it. `verify --deep`
//!   agrees with the identity and digests the writer recorded and finds nothing in its
//!   results; whatever part of a section the damaged file gives, from memory or by copies,
//!   is what was written; a `verify` that calls the file intact must read every section;
//!   and the damaged file goes through mode 2, which reaches `verify_all` and `compact` on
//!   real files.

use std::collections::BTreeMap;

use everygraph_core::{ByteSource, Memory, MemorySource, ReadError};
use everygraph_format::adjacency::{
    AdjacencyIndex, AdjacencyStats, DegreeProfile, InListsCounter, ListCounts, encode,
};
use everygraph_format::columns::{Bits, ColumnError, ColumnSpec, ColumnType, Values, write_column};
use everygraph_format::container::{
    Container, ContainerError, Domain, FACTS, Form, Kind, Provenance, ResultColumns, ResultKey,
    Role, Writer, compact, fuzzing,
};
use everygraph_format::identity::{self, DigestError};
use everygraph_format::verify::{Depth, verify};
use everygraph_fuzz_harness::{Linear, Outcome, Target};

pub const TARGET: Target = Target {
    name: "container",
    run,
    // Work: sections and section bytes read back. A pass reads each section once, and
    // a target reads a file at most seven times. A file is the input (mode 2), or has at
    // most ten sections of at most 255 × 37 bytes (mode 3) and the column of 25 counts of
    // a summed graph, in 4 batches, together under 128 KiB, and what its
    // results append: each operation of 4 bytes appends at most three columns with a
    // record, under 64 KiB with their 4 KiB pages, so 16 KiB per input byte. Heap: about
    // four copies of that file, and the maps of its sections.
    work: Linear {
        per_byte: 7 * (16 << 10),
        fixed: 11 << 17,
    },
    heap: Linear {
        per_byte: 4 * (16 << 10),
        fixed: 4 << 20,
    },
    file: Some(whole_file),
};

type Mem = MemorySource<Vec<u8>>;

fn toc(bytes: &[u8], seen: &mut Outcome) {
    let Some((offset, toc)) = bytes.split_first_chunk::<8>() else {
        return;
    };
    let offset = u64::from_le_bytes(*offset);
    let decoded = fuzzing::decode_toc(toc, offset);
    seen.see(&decoded);
    let Ok(entries) = decoded else {
        return;
    };
    seen.work(1 + entries.len());
    let again = fuzzing::encode_toc(&entries).expect("a decoded table encodes");
    assert_eq!(fuzzing::decode_toc(&again, offset).unwrap(), entries);
}

fn provenance(bytes: &[u8], seen: &mut Outcome) {
    let decoded = fuzzing::decode_provenance(bytes);
    seen.see(&decoded);
    let Ok(record) = decoded else {
        return;
    };
    let again = fuzzing::encode_provenance(&record).expect("a decoded record encodes");
    assert_eq!(fuzzing::decode_provenance(&again).unwrap(), record);
}

fn contents<S: ByteSource>(file: &Container<S>, seen: &mut Outcome) -> BTreeMap<String, Vec<u8>> {
    let read: BTreeMap<String, Vec<u8>> = file
        .entries()
        .iter()
        .filter_map(|e| {
            let section = file.section(&e.name).ok()?;
            let mut buf = vec![0; usize::try_from(e.len).ok()?];
            section.read_at(0, &mut buf).ok()?;
            Some((e.name.to_string(), buf))
        })
        .collect();
    for body in read.values() {
        seen.work(1 + body.len());
    }
    read
}

/// A source that is not in memory: a reader copies what it reads.
struct Copied<'a>(MemorySource<&'a [u8]>);

impl ByteSource for Copied<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.0.read_at(offset, buf)
    }
}

/// Reads the sections of `file` `piece` bytes at a time: what a piece gives is what was
/// `written`, whatever happened to the file since.
fn pieces<S: ByteSource>(
    file: &Container<S>,
    written: &BTreeMap<String, Vec<u8>>,
    piece: usize,
    seen: &mut Outcome,
) {
    for (name, body) in written {
        seen.work(1 + body.len());
        let section = match file.section(name) {
            Ok(section) => section,
            Err(e) => {
                assert!(
                    matches!(e, ContainerError::Read(ReadError::Damaged { .. })),
                    "{name}: {e}"
                );
                continue;
            }
        };
        for (i, want) in body.chunks(piece).enumerate() {
            let mut got = vec![0; want.len()];
            let read = section.read_at((i * piece) as u64, &mut got);
            seen.see(&read.is_ok());
            match read {
                Ok(()) => assert_eq!(got, want, "{name}: other bytes with no word"),
                Err(e) => assert!(matches!(e, ReadError::Damaged { .. }), "{name}: {e}"),
            }
        }
    }
}

fn file(bytes: &[u8], seen: &mut Outcome) {
    let source = MemorySource::new(bytes);
    let report = verify(&source, Depth::Deep, &Memory::unlimited()).expect("memory does not fail");
    seen.see(&report);
    let Ok(file) = Container::open(&source) else {
        assert!(!report.is_intact());
        return;
    };
    let shallow = file.verify_all();
    seen.see(&shallow);
    if report.is_intact() {
        assert!(
            shallow.is_ok(),
            "verify finds nothing that verify_all finds: {shallow:?}"
        );
    }
    let read = contents(&file, seen);
    for e in file.entries() {
        if e.kind == Kind::PROVENANCE {
            seen.see(&file.read_provenance(&e.name));
        }
        if e.kind == Kind::ADJACENCY_STATS {
            stats(&file, &read, &e.name, seen);
        }
        if e.kind == Kind::COLUMN {
            seen.see(&file.column_digest(&e.name));
        }
    }
    let identity = file.graph_identity();
    seen.see(&identity);
    if let Ok(listed) = file.results() {
        for r in &listed {
            assert!(
                !r.of_this_graph || identity.is_ok(),
                "a result of no identity"
            );
            if r.form == Form::Columns {
                let read = file.listed_columns(r).and_then(|c| read_columns(&c, seen));
                seen.see(&read);
                assert!(
                    read.is_ok() || !report.is_intact(),
                    "a result verify calls intact that does not read: {read:?}"
                );
            }
        }
    }
    if let Ok(copy) = compact(&file, Mem::default()) {
        let copy = Container::open(copy).expect("a compacted file opens");
        assert!(copy.verify_all().is_ok());
        assert_eq!(contents(&copy, seen), contents(&file, seen));
        if let Ok(id) = identity {
            assert_eq!(
                copy.graph_identity().ok(),
                Some(id),
                "compaction keeps the identity"
            );
        }
    }
}

/// Every value and validity bit of every column of `result`.
fn read_columns<S: ByteSource>(
    result: &ResultColumns<'_, S>,
    seen: &mut Outcome,
) -> Result<(), ContainerError> {
    for (name, _) in &result.descriptor().columns {
        let column = result.column(name)?;
        let rows = usize::try_from(column.layout().rows())
            .map_err(|_| ContainerError::InvalidResult("rows past the address space"))?;
        let open = column.open()?;
        seen.work(1 + rows);
        let mut valid = vec![false; rows];
        open.read_valid(0, &mut valid)?;
        match column.layout().ty() {
            ColumnType::UInt32 => open.read(0, &mut vec![0_u32; rows])?,
            ColumnType::UInt64 => open.read(0, &mut vec![0_u64; rows])?,
            ColumnType::Int64 => open.read(0, &mut vec![0_i64; rows])?,
            ColumnType::Float32 => open.read(0, &mut vec![0_f32; rows])?,
            ColumnType::Float64 => open.read(0, &mut vec![0_f64; rows])?,
            ColumnType::Bool => open.read_bools(0, &mut vec![false; rows])?,
            _ => {}
        }
    }
    Ok(())
}

impl From<ColumnError> for Fail {
    fn from(e: ColumnError) -> Self {
        Self(ContainerError::from(e))
    }
}

/// A writer's error, from the container or a column of a result.
struct Fail(ContainerError);

impl From<ContainerError> for Fail {
    fn from(e: ContainerError) -> Self {
        Self(e)
    }
}

/// The `.stats` section `name`, read against the index beside it and the binding of
/// its sections: what reads writes the same bytes.
fn stats<S: ByteSource>(
    file: &Container<S>,
    read: &BTreeMap<String, Vec<u8>>,
    name: &str,
    seen: &mut Outcome,
) {
    let base = name.strip_suffix(".stats").unwrap_or(name);
    let index_name = format!("{base}.index");
    let (Some(index), Some(bytes)) = (read.get(&index_name), read.get(name)) else {
        return;
    };
    let Ok(index) = AdjacencyIndex::parse(index) else {
        return;
    };
    let hash = |name: &str| file.get(name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(&hash(&index_name), &hash(&format!("{base}.data")));
    let parsed = AdjacencyStats::parse(bytes, &index, &binding);
    seen.see(&parsed);
    if let Ok(Some(stats)) = parsed {
        assert_eq!(
            &stats.to_bytes(&binding),
            bytes,
            "a .stats section reads back to itself"
        );
    }
}

/// Builds a file from `ops`, four bytes per operation.
fn build(ops: &[u8]) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    for op in ops.as_chunks::<4>().0 {
        let name = format!("s{}", op[1] % 8);
        let body: Vec<u8> = (0..usize::from(op[3]) * 37)
            .map(|i| op[2] ^ i as u8)
            .collect();
        let _ = match op[0] % 8 {
            0 => w.add_section(&name, Kind::PRIVATE, &body, None).map(drop),
            1 => {
                let record = Provenance {
                    engine: name.clone(),
                    ..Default::default()
                };
                w.add_provenance(&format!("p{}", op[1] % 2), &record)
                    .map(drop)
            }
            2 => w.remove(&name).map(drop),
            3 => w.commit().map(drop),
            4 => {
                w.commit().unwrap();
                w = Writer::update(w.into_sink()).unwrap();
                Ok(())
            }
            5 => graph(&mut w, op),
            6 => result(&mut w, op),
            _ => {
                // An adjacency of a few lists taken from the operation's bytes.
                let lists = [vec![1u32, 2], vec![u32::from(op[2] % 4)], vec![0, 1]];
                let offsets = [0u64, 2, 3, 5];
                let targets: Vec<u32> = lists.concat();
                match encode(&offsets, &targets) {
                    Ok(e) => w
                        .add_section(
                            &format!("{name}.index"),
                            Kind::ADJACENCY_INDEX,
                            e.index.as_bytes(),
                            None,
                        )
                        .and_then(|_| {
                            w.add_section(
                                &format!("{name}.data"),
                                Kind::ADJACENCY_DATA,
                                &e.data,
                                None,
                            )
                        })
                        .map(drop),
                    Err(_) => Ok(()),
                }
            }
        };
    }
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// The graph `adjacency.out` (lists from `op`) and a column of its nodes, with the
/// identity and the digest the build records; when `op` says so, one that sums its
/// duplicates, whose pairs are counted in the column `edges`, in batches of 8.
fn graph(w: &mut Writer<Mem>, op: &[u8]) -> Result<(), ContainerError> {
    if w.get("adjacency.out.index").is_some() {
        return Ok(());
    }
    let n = u32::from(op[1] % 5) + 1;
    let lists: Vec<Vec<u32>> = (0..n)
        .map(|v| {
            (0..n)
                .filter(|&t| (u32::from(op[2]) >> ((v + t) % 8)) & 1 == 1)
                .collect()
        })
        .collect();
    let mut offsets = vec![0u64];
    for l in &lists {
        offsets.push(offsets.last().unwrap() + l.len() as u64);
    }
    let e = encode(&offsets, &lists.concat()).unwrap();
    let mut counts = ListCounts::default();
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), n).unwrap();
    for (v, list) in (0..).zip(&lists) {
        counts.add_list(v, list.iter().copied());
        for &t in list {
            in_lists.add(v, t);
        }
    }
    let index = e.index;
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        index.as_bytes(),
        None,
    )?;
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)?;
    let hash = |name| w.get(name).map_or([0; 32], |e| e.hash);
    let binding =
        AdjacencyStats::binding(&hash("adjacency.out.index"), &hash("adjacency.out.data"));
    let stats = AdjacencyStats::new(DegreeProfile::of(&index), counts, in_lists.finish());
    let stats = stats.to_bytes(&binding);
    w.add_section("adjacency.out.stats", Kind::ADJACENCY_STATS, &stats, None)?;
    let values: Vec<u32> = (0..n).map(|v| v * u32::from(op[3])).collect();
    let spec = ColumnSpec::new("c", ColumnType::UInt32, u64::from(n));
    write_column(w, "nodes", &spec, &values[..], None).expect("a column in memory");
    let mut record = Provenance::default();
    record.parameters.insert("directed".into(), "true".into());
    if op[1] >= 128 {
        let rows: Vec<u64> = (0..index.entries())
            .map(|e| 1 + (u64::from(op[3]) >> (e % 8)) % 4)
            .collect();
        let spec = ColumnSpec {
            batch_rows: 8,
            ..ColumnSpec::new("edges", ColumnType::UInt64, index.entries())
        };
        write_column(w, "adjacency.out.pair", &spec, &rows[..], None).expect("a column in memory");
        let duplicates = [("duplicates", "sum"), ("self_loops", "keep")];
        record
            .parameters
            .extend(duplicates.map(|(k, v)| (k.to_owned(), v.to_owned())));
    }
    match identity::seal(w, "provenance/ingest", record, true, &Memory::unlimited()) {
        Err(DigestError::Container(e)) => Err(e),
        other => {
            other.expect("the graph just written");
            Ok(())
        }
    }
}

/// A result of the graph in its stored form, of a domain `op` picks: one row of a count,
/// rows keyed by node 0 with a nullable real, or a pair with a flag; with the facts of
/// its run, and which read its column when `op` says so.
fn result(w: &mut Writer<Mem>, op: &[u8]) -> Result<(), ContainerError> {
    let make = |w: &mut Writer<Mem>| -> Result<(), Fail> {
        let key = ResultKey::new(w.graph_identity()?, &format!("op{}", op[1] % 3), 1, true)?;
        let (domain, columns): (Domain, &[(&str, Role)]) = match op[1] % 3 {
            0 => (Domain::One, &[("x", Role::Value)]),
            1 => (Domain::Rows, &[("node", Role::Node), ("y", Role::Value)]),
            _ => (
                Domain::Pairs,
                &[("a", Role::Node), ("b", Role::Node), ("f", Role::Value)],
            ),
        };
        let key = key.describe(domain, columns.iter().copied())?;
        let mut about = Provenance::default();
        about
            .parameters
            .insert(format!("{FACTS}iterations"), op[2].to_string());
        if op[2] % 2 == 1
            && let Some(d) = w.column_digest("nodes/arrow/c")?
        {
            about.inputs.push(d.input("nodes/arrow/c"));
        }
        w.begin_result(&key, &about)?;
        let mut column = |spec: ColumnSpec<'_>, values: Values<'_>, valid: &[Bits<'_>]| {
            let mut c = w.result_column(&key, &spec)?;
            c.write_batch(&[values], valid)?;
            c.finish().map(drop)
        };
        match op[1] % 3 {
            0 => column(
                ColumnSpec::new("x", ColumnType::UInt64, 1),
                (&[u64::from(op[3])]).into(),
                &[],
            )?,
            1 => {
                column(
                    ColumnSpec::new("node", ColumnType::UInt32, 2),
                    (&[0_u32, 0]).into(),
                    &[],
                )?;
                let spec = ColumnSpec {
                    nullable: true,
                    ..ColumnSpec::new("y", ColumnType::Float64, 2)
                };
                let bits = [Bits {
                    bytes: &[1],
                    offset: 0,
                    len: 2,
                }];
                column(spec, (&[f64::from(op[3]), 0.0]).into(), &bits)?;
            }
            _ => {
                for name in ["a", "b"] {
                    column(
                        ColumnSpec::new(name, ColumnType::UInt32, 1),
                        (&[0_u32]).into(),
                        &[],
                    )?;
                }
                column(
                    ColumnSpec::new("f", ColumnType::Bool, 1),
                    Values::Bool(&[op[3].is_multiple_of(2)]),
                    &[],
                )?;
            }
        }
        Ok(())
    };
    make(w).map_err(|Fail(e)| e)
}

/// The file of mode 3: built from the first half of `bytes`, damaged by the second.
fn built_then_damaged(bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (ops, damage) = bytes.split_at(bytes.len() / 2);
    let clean = build(ops);
    let mut damaged = clean.clone();
    for hit in damage.as_chunks::<3>().0 {
        let at = usize::from(u16::from_le_bytes([hit[0], hit[1]])) * 7 % damaged.len();
        damaged[at] ^= hit[2];
    }
    (clean, damaged)
}

fn damaged(bytes: &[u8], seen: &mut Outcome) {
    let (clean, damaged) = built_then_damaged(bytes);
    let (generation, written) = {
        let file = Container::open(MemorySource::new(clean.as_slice())).unwrap();
        (file.generation(), contents(&file, seen))
    };
    let report = verify(
        &MemorySource::new(clean.as_slice()),
        Depth::Deep,
        &Memory::unlimited(),
    );
    let report = report.unwrap();
    assert!(
        report.notes.is_empty(),
        "a file written without failures has nothing to note"
    );
    assert!(
        !report.problems.iter().any(|p| {
            p.what.contains("identity")
                || p.what.contains("digest")
                || p.section
                    .as_deref()
                    .is_some_and(|s| s.starts_with("results/"))
        }),
        "verify computes the identity and digests the writer recorded, and finds nothing \
         in its results: {:?}",
        report.problems
    );
    file(&damaged, seen);
    let source = MemorySource::new(damaged.as_slice());
    let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
    if let Ok(file) = Container::open(&source)
        && file.generation() == generation
    {
        pieces(&file, &written, 1000, seen);
        let copied = Copied(MemorySource::new(&damaged[..]));
        pieces(&Container::open(copied).unwrap(), &written, 5000, seen);
    }
    if report.is_intact() {
        let file = Container::open(&source).unwrap();
        if file.generation() == generation {
            assert_eq!(
                contents(&file, seen),
                written,
                "damage that verify did not see"
            );
        } else {
            // A damaged newest table or header block reads like a commit cut short: the
            // older commit is whole, and verify names the lost one or notes the block.
            assert!(
                report.lost_generation.is_some() || !report.notes.is_empty(),
                "a commit lost without a word"
            );
        }
    }
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    match mode % 4 {
        0 => toc(rest, seen),
        1 => provenance(rest, seen),
        2 => file(rest, seen),
        _ => damaged(rest, seen),
    }
}

/// The whole file of modes 2 and 3.
fn whole_file(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&mode, rest) = bytes.split_first()?;
    match mode % 4 {
        2 => Some(rest.to_vec()),
        3 => Some(built_then_damaged(rest).1),
        _ => None,
    }
}
