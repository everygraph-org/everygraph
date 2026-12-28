// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `verify --deep` on property columns (`docs/spec/eg-columns.md` § 6, § 7): sound
//! columns are intact; a column without its layout, statistics that are not those of
//! the values, a stored value that is not canonical, rows that do not fit the
//! adjacency's scope, a scope whose adjacency is missing, and derived data that does
//! not fit (`multiplicity.max`, `edges`, `first` and `last`) are each found, behind
//! valid section hashes.

use everygraph_core::{Budget, ByteSource, Memory, MemorySource};
use everygraph_format::adjacency::encode;
use everygraph_format::columns::{
    Bits, CodeWidth, ColumnSpec, ColumnType, ColumnWriter, Dictionary, SectionNames,
    Values as ColumnValues, write_column,
};
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::verify::{Depth, Problem, Report, verify};

use crate::support;

use support::seal;

type Mem = MemorySource<Vec<u8>>;

/// The sections of a file: name, kind, bytes.
type Sections = Vec<(String, Kind, Vec<u8>)>;

/// A file with the directed adjacency 0→1, 0→2, 1→2 (3 entries) and the pair column
/// `w` of `rows` rows.
fn file(rows: u64) -> Sections {
    let mut w = Writer::create(Mem::default()).unwrap();
    let e = encode(&[0, 2, 3, 3], &[1, 2, 2]).unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
        .unwrap();
    let values: Vec<f64> = (0..rows).map(|i| i as f64 / 2.0).collect();
    let spec = ColumnSpec::new("w", ColumnType::Float64, rows);
    write_column(&mut w, "adjacency.out.pair", &spec, &values[..], None).unwrap();
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    file.entries()
        .iter()
        .map(|e| {
            let section = file.section(&e.name).unwrap();
            let mut bytes = vec![0; usize::try_from(section.len()).unwrap()];
            section.read_at(0, &mut bytes).unwrap();
            (e.name.to_string(), e.kind, bytes)
        })
        .collect()
}

/// The record of a directed graph.
fn directed_graph() -> Provenance {
    Provenance {
        parameters: [("directed".to_owned(), "true".to_owned())].into(),
        ..Provenance::default()
    }
}

fn rebuild(sections: &Sections) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    for (name, kind, bytes) in sections {
        w.add_section(name, *kind, bytes, None).unwrap();
    }
    seal(&mut w, "provenance/ingest", directed_graph());
    w.commit().unwrap();
    w.into_sink().into_inner()
}

fn problems(sections: &Sections) -> Vec<String> {
    let bytes = rebuild(sections);
    let report = verify(
        &MemorySource::new(&bytes[..]),
        Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    report.problems.into_iter().map(|p| p.what).collect()
}

fn names() -> SectionNames {
    SectionNames::new("adjacency.out.pair", "w")
}

#[test]
fn a_sound_column_is_intact() {
    assert_eq!(problems(&file(3)), Vec::<String>::new());
}

#[test]
fn a_column_must_have_the_rows_of_its_scope() {
    let found = problems(&file(4));
    assert!(found.iter().any(|p| p.contains("4 rows")), "{found:?}");
}

#[test]
fn a_column_needs_its_layout_and_a_numeric_one_its_statistics() {
    // The identity cannot be computed of a file without its layout, which is a problem too.
    let without = |missing: String| {
        let mut sections = file(3);
        sections.retain(|s| s.0 != missing);
        let mut found = problems(&sections);
        found.retain(|p| !p.contains("graph identity"));
        found
    };
    for missing in [names().layout, names().stats] {
        assert_eq!(without(missing.clone()).len(), 1, "{missing}");
    }
    assert_eq!(without(names().column).len(), 2);
}

#[test]
fn statistics_must_be_those_of_the_values() {
    let mut sections = file(3);
    let at = sections.iter().position(|s| s.0 == names().stats).unwrap();
    // A valid record, with another sum.
    let sum = f64::from_le_bytes(sections[at].2[40..48].try_into().unwrap());
    sections[at].2[40..48].copy_from_slice(&(sum + 1.0).to_bits().to_le_bytes());
    let found = problems(&sections);
    assert!(
        found.iter().any(|p| p.contains("not those of its values")),
        "{found:?}"
    );
}

#[test]
fn a_value_that_is_not_canonical_is_found() {
    let mut sections = file(3);
    let column = sections.iter().position(|s| s.0 == names().column).unwrap();
    // The values 0.0, 0.5, 1.0 start a page of the section; make the first −0.0.
    let bytes = &mut sections[column].2;
    let page = (4096..bytes.len())
        .step_by(4096)
        .find(|&p| bytes[p + 8..p + 16] == 0.5f64.to_le_bytes())
        .unwrap();
    bytes[page..page + 8].copy_from_slice(&(-0.0f64).to_le_bytes());
    let found = problems(&sections);
    assert!(
        found.iter().any(|p| p.contains("not canonical")),
        "{found:?}"
    );
}

/// A dictionary string that is not UTF-8 is found wherever its bad byte is: in the
/// first piece of a string read in pieces, at a piece's end, in its last piece, and as a
/// character cut off at the string's end.
#[test]
fn a_dictionary_string_that_is_not_utf8_is_found_in_every_piece() {
    let long = "é".repeat(5_000);
    for (at, byte) in [(1, 0xff), (4_095, 0xff), (9_000, 0x80), (9_999, 0xc3)] {
        let mut sections = file(3);
        let mut w = Writer::create(Mem::default()).unwrap();
        let (offsets, bytes) = Dictionary::parts(&["a", &long]);
        let spec = ColumnSpec {
            dictionary: Some(Dictionary {
                offsets: &offsets,
                bytes: &bytes,
            }),
            ..ColumnSpec::new("kind", ColumnType::Dictionary(CodeWidth::U8), 3)
        };
        write_column(&mut w, "adjacency.out.pair", &spec, &[0_u8, 1, 1][..], None).unwrap();
        w.commit().unwrap();
        let file = Container::open(w.into_sink()).unwrap();
        for e in file.entries() {
            let section = file.section(&e.name).unwrap();
            let mut bytes = vec![0; usize::try_from(section.len()).unwrap()];
            section.read_at(0, &mut bytes).unwrap();
            if *e.name == SectionNames::new("adjacency.out.pair", "kind").column {
                let start = bytes.windows(4).position(|w| w == "éé".as_bytes()).unwrap();
                bytes[start + at] = byte;
            }
            sections.push((e.name.to_string(), e.kind, bytes));
        }
        let found = problems(&sections);
        assert!(
            found.iter().any(|p| p.contains("not UTF-8")),
            "byte {at}: {found:?}"
        );
    }
}

/// Values of one test column.
enum Values {
    F64(Vec<f64>),
    U64(Vec<u64>),
    Time(Vec<i64>),
    /// Times with nulls.
    Times(Vec<Option<i64>>),
    /// Values of a type of 8 bytes, in batches of the rows given.
    Of(ColumnType, u64, Vec<i64>),
    /// `fixed_size_binary` values of the width given, one after another.
    Bytes(u32, Vec<u8>),
}

const TIME: ColumnType = ColumnType::Timestamp(everygraph_format::columns::TimeUnit::Microsecond);

/// The problems of [`graphs`]'s file.
fn graph(params: &[(&str, &str)], columns: &[(&str, &str, Values)]) -> Vec<String> {
    graphs(params, columns, &[], &Memory::unlimited())
        .problems
        .into_iter()
        .map(|p| p.what)
        .collect()
}

/// The deep check under `memory` of the directed adjacency of [`file`], 3 entries and no
/// `.events` section, built as `params` say, with `columns` (scope, name, values) and the
/// sections `extra` (name, kind, bytes).
fn graphs(
    params: &[(&str, &str)],
    columns: &[(&str, &str, Values)],
    extra: &[(&str, Kind, &[u8])],
    memory: &Memory,
) -> Report {
    let bytes = graph_file(params, columns, extra);
    verify(&MemorySource::new(&bytes[..]), Depth::Deep, memory).unwrap()
}

/// The file [`graphs`] checks: the pairs 0→1, 0→2 and 1→2.
fn graph_file(
    params: &[(&str, &str)],
    columns: &[(&str, &str, Values)],
    extra: &[(&str, Kind, &[u8])],
) -> Vec<u8> {
    file_of((&[0, 2, 3, 3], &[1, 2, 2]), params, columns, extra)
}

/// A file of the graph of `offsets` and `targets`.
fn file_of(
    (offsets, targets): (&[u64], &[u32]),
    params: &[(&str, &str)],
    columns: &[(&str, &str, Values)],
    extra: &[(&str, Kind, &[u8])],
) -> Vec<u8> {
    let mut w = Writer::create(Mem::default()).unwrap();
    let provenance = Provenance {
        operation: "ingest".into(),
        parameters: params
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        ..Provenance::default()
    };
    let e = encode(offsets, targets).unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
        .unwrap();
    for (scope, name, values) in columns {
        let rows = |n: usize| u64::try_from(n).unwrap();
        match values {
            Values::F64(v) => {
                let spec = ColumnSpec::new(name, ColumnType::Float64, rows(v.len()));
                write_column(&mut w, scope, &spec, &v[..], None).unwrap();
            }
            Values::U64(v) => {
                let spec = ColumnSpec::new(name, ColumnType::UInt64, rows(v.len()));
                write_column(&mut w, scope, &spec, &v[..], None).unwrap();
            }
            Values::Time(v) => {
                let spec = ColumnSpec::new(name, TIME, rows(v.len()));
                write_column(&mut w, scope, &spec, &v[..], None).unwrap();
            }
            Values::Of(ty, batch_rows, v) => {
                let spec = ColumnSpec {
                    batch_rows: *batch_rows,
                    ..ColumnSpec::new(name, *ty, rows(v.len()))
                };
                write_column(&mut w, scope, &spec, &v[..], None).unwrap();
            }
            Values::Times(v) => {
                let spec = ColumnSpec {
                    nullable: true,
                    ..ColumnSpec::new(name, TIME, rows(v.len()))
                };
                let valid = [v
                    .iter()
                    .enumerate()
                    .fold(0_u8, |b, (i, x)| b | u8::from(x.is_some()) << i)];
                let values: Vec<i64> = v.iter().map(|x| x.unwrap_or(0)).collect();
                let mut c = ColumnWriter::begin(&mut w, scope, &spec, None).unwrap();
                let bits = Bits {
                    bytes: &valid,
                    offset: 0,
                    len: rows(v.len()),
                };
                c.write_batch(&[(&values[..]).into()], &[bits]).unwrap();
                c.finish().unwrap();
            }
            Values::Bytes(width, v) => {
                let ty = ColumnType::FixedSizeBinary(*width);
                let spec = ColumnSpec::new(name, ty, rows(v.len()) / u64::from(*width));
                write_column(&mut w, scope, &spec, ColumnValues::Bytes(v), None).unwrap();
            }
        }
    }
    seal(&mut w, "provenance/ingest", provenance);
    for (name, kind, bytes) in extra {
        w.add_section(name, *kind, bytes, None).unwrap();
    }
    w.commit().unwrap();
    w.into_sink().into_inner()
}

const PAIR: &str = "adjacency.out.pair";

fn summed(edges: Vec<u64>, first: Vec<i64>, last: Vec<i64>, most: &str) -> Vec<String> {
    graph(
        &[("duplicates", "sum"), ("multiplicity.max", most)],
        &[
            (PAIR, "edges", Values::U64(edges)),
            (PAIR, "first", Values::Time(first)),
            (PAIR, "last", Values::Time(last)),
        ],
    )
}

#[test]
fn the_largest_multiplicity_must_be_the_adjacency_s() {
    let events = [("duplicates", "events"), ("multiplicity.max", "1")];
    assert_eq!(graph(&events, &[]), Vec::<String>::new());
    let found = graph(&[("duplicates", "events"), ("multiplicity.max", "2")], &[]);
    assert!(
        found.iter().any(|p| p.contains("multiplicity.max 2")),
        "{found:?}"
    );
    let ok = summed(vec![1, 3, 2], vec![5, 1, 2], vec![5, 4, 2], "3");
    assert_eq!(ok, Vec::<String>::new());
    let found = summed(vec![1, 3, 2], vec![5, 1, 2], vec![5, 4, 2], "1");
    assert!(found.iter().any(|p| p.contains("its pairs 3")), "{found:?}");
}

/// The problem names the section that holds the wrong count, wherever the first pair with
/// more than one row is.
#[test]
fn a_pair_of_no_row_is_a_problem_of_the_column_that_says_so() {
    for edges in [[0, 1, 1], [2, 1, 0]] {
        let sum = [("duplicates", "sum"), ("multiplicity.max", "2")];
        let column = [(PAIR, "edges", Values::U64(edges.to_vec()))];
        let report = graphs(&sum, &column, &[], &Memory::unlimited());
        let of_none = |p: &&Problem| p.what.contains("a pair of 0 edges");
        let found = report.problems.iter().find(of_none).unwrap();
        let section = found.section.as_deref();
        assert_eq!(section, Some("adjacency.out.pair/arrow/edges"), "{edges:?}");
    }
}

#[test]
fn summed_pairs_have_an_edge_and_a_first_time_not_after_the_last() {
    let found = summed(vec![1, 0, 2], vec![5, 1, 2], vec![5, 4, 2], "2");
    assert!(
        found.iter().any(|p| p.contains("a pair of 0 edges")),
        "{found:?}"
    );
    let found = summed(vec![1, 3, 2], vec![5, 1, 3], vec![5, 4, 2], "3");
    assert!(found.iter().any(|p| p.contains("row 2")), "{found:?}");
    let found = graph(&[("duplicates", "sum"), ("multiplicity.max", "1")], &[]);
    assert!(
        found
            .iter()
            .any(|p| p.contains("adjacency.out.pair/arrow/edges is missing")),
        "{found:?}"
    );
}

#[test]
fn a_column_of_an_adjacency_the_file_does_not_hold_is_a_problem() {
    let found = graph(
        &[],
        &[("adjacency.in.pair", "w", Values::F64(vec![1.0; 3]))],
    );
    assert!(
        found.iter().any(|p| p.contains("does not hold")),
        "{found:?}"
    );
}

#[test]
fn a_statistics_section_of_another_length_is_refused_before_it_is_read() {
    let mut sections = file(3);
    let at = sections.iter().position(|s| s.0 == names().stats).unwrap();
    sections[at].2 = vec![0; 1 << 20];
    let found = problems(&sections);
    assert!(
        found.iter().any(|p| p.contains("not 112 bytes")),
        "{found:?}"
    );
}

#[test]
fn a_column_of_an_in_adjacency_must_hold_the_values_of_its_out_adjacency() {
    let directed = |w_in: Vec<f64>| {
        let mut w = Writer::create(Mem::default()).unwrap();
        for side in ["out", "in"] {
            // 0→1, 0→2, 1→2, and its transpose.
            let (offsets, targets): (&[u64], &[u32]) = if side == "out" {
                (&[0, 2, 3, 3], &[1, 2, 2])
            } else {
                (&[0, 0, 1, 3], &[0, 0, 1])
            };
            let e = encode(offsets, targets).unwrap();
            w.add_section(
                &format!("adjacency.{side}.index"),
                Kind::ADJACENCY_INDEX,
                e.index.as_bytes(),
                None,
            )
            .unwrap();
            w.add_section(
                &format!("adjacency.{side}.data"),
                Kind::ADJACENCY_DATA,
                &e.data,
                None,
            )
            .unwrap();
        }
        let spec = ColumnSpec::new("w", ColumnType::Float64, 3);
        write_column(&mut w, PAIR, &spec, &[1.0, 2.0, 3.0][..], None).unwrap();
        write_column(&mut w, "adjacency.in.pair", &spec, &w_in[..], None).unwrap();
        seal(&mut w, "provenance/ingest", directed_graph());
        w.commit().unwrap();
        let bytes = w.into_sink().into_inner();
        let report = verify(
            &MemorySource::new(&bytes[..]),
            Depth::Deep,
            &Memory::unlimited(),
        )
        .unwrap();
        report
            .problems
            .into_iter()
            .map(|p| p.what)
            .collect::<Vec<_>>()
    };
    assert_eq!(directed(vec![1.0, 2.0, 3.0]), Vec::<String>::new());
    let found = directed(vec![1.0, 2.0, 4.0]);
    assert!(
        found.iter().any(|p| p.contains("out-adjacency")),
        "{found:?}"
    );
}

/// A column's digest (`docs/spec/eg-container.md` § 6) is computed again from its
/// values: a record that gives another digest, or none, is a problem.
#[test]
fn a_column_digest_must_be_that_of_its_values() {
    let found = |digest: Option<String>| -> Vec<String> {
        let mut w = Writer::create(Mem::default()).unwrap();
        let e = encode(&[0, 2, 3, 3], &[1, 2, 2]).unwrap();
        w.add_section(
            "adjacency.out.index",
            Kind::ADJACENCY_INDEX,
            e.index.as_bytes(),
            None,
        )
        .unwrap();
        w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
            .unwrap();
        let spec = ColumnSpec::new("w", ColumnType::Float64, 3);
        write_column(&mut w, PAIR, &spec, &[0.5, 1.0, 2.0][..], None).unwrap();
        seal(&mut w, "provenance/ingest", Provenance::default());
        if let Some(digest) = digest {
            let mut other = Provenance::default();
            let hash = w.get(&format!("{PAIR}/arrow/w")).unwrap().hash;
            let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
            if !digest.is_empty() {
                // The digest, of the bytes the section holds (spec § 6).
                let value = digest.replace("HASH", &hash);
                other
                    .parameters
                    .insert(format!("digest.{PAIR}/arrow/w"), value);
            }
            w.add_provenance("provenance/other", &other).unwrap();
            w.set_provenance(&format!("{PAIR}/arrow/w"), Some("provenance/other"))
                .unwrap();
        }
        w.commit().unwrap();
        let bytes = w.into_sink().into_inner();
        let report = verify(
            &MemorySource::new(&bytes[..]),
            Depth::Deep,
            &Memory::unlimited(),
        );
        report
            .unwrap()
            .problems
            .into_iter()
            .map(|p| p.what)
            .collect()
    };
    assert_eq!(found(None), Vec::<String>::new());
    let wrong = found(Some(format!("{} HASH", "00".repeat(32))));
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert!(wrong[0].starts_with(&format!(
        "its provenance gives the digest {}",
        "00".repeat(32)
    )));
    let none = [format!(
        "its provenance holds no digest of these bytes (digest.{PAIR}/arrow/w)"
    )];
    assert_eq!(found(Some(String::new())), none);
    // A digest of other bytes is no digest of these.
    assert_eq!(
        found(Some(format!("{} {}", "00".repeat(32), "11".repeat(32)))),
        none
    );
}

/// A file with the adjacency of [`file`] and the pair column `w` of type `ty` holding
/// the three values `values`, each `width` bytes, little-endian; then the first value
/// replaced by `first`.
fn decimals(ty: ColumnType, values: &[i128], width: usize, first: i128) -> Vec<String> {
    let mut w = Writer::create(Mem::default()).unwrap();
    let e = encode(&[0, 2, 3, 3], &[1, 2, 2]).unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
        .unwrap();
    let encoded = |x: i128| {
        let mut b = x.to_le_bytes().to_vec();
        b.resize(width, if x < 0 { 0xFF } else { 0 });
        b
    };
    let bytes: Vec<u8> = values.iter().flat_map(|&x| encoded(x)).collect();
    let spec = ColumnSpec::new("w", ty, 3);
    if width == 16 {
        write_column(&mut w, "adjacency.out.pair", &spec, values, None).unwrap();
    } else {
        let v = everygraph_format::columns::Values::Bytes(&bytes);
        write_column(&mut w, "adjacency.out.pair", &spec, v, None).unwrap();
    }
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    let mut sections: Sections = file
        .entries()
        .iter()
        .map(|e| {
            let section = file.section(&e.name).unwrap();
            let mut bytes = vec![0; usize::try_from(section.len()).unwrap()];
            section.read_at(0, &mut bytes).unwrap();
            (e.name.to_string(), e.kind, bytes)
        })
        .collect();
    let column = sections.iter().position(|s| s.0 == names().column).unwrap();
    let column = &mut sections[column].2;
    let at = (0..column.len())
        .step_by(4096)
        .find(|&p| column[p..].starts_with(&bytes))
        .unwrap();
    column[at..at + width].copy_from_slice(&encoded(first));
    problems(&sections)
}

/// A decimal of more digits than its precision is a problem; one of exactly that many
/// is not, for decimal128 and decimal256, of either sign.
#[test]
fn a_decimal_beyond_its_precision_is_found() {
    for (ty, width) in [
        (
            ColumnType::Decimal128 {
                precision: 3,
                scale: 0,
            },
            16,
        ),
        (
            ColumnType::Decimal256 {
                precision: 3,
                scale: 0,
            },
            32,
        ),
    ] {
        for sign in [1, -1] {
            let found = decimals(ty, &[1, 2, 3], width, sign * 999);
            // The statistics no longer match the values: only that.
            assert!(
                found.iter().all(|p| !p.contains("precision")),
                "{ty:?}: {found:?}"
            );
            let found = decimals(ty, &[1, 2, 3], width, sign * 1000);
            assert!(
                found.iter().any(|p| p.contains("precision")),
                "{ty:?}: {found:?}"
            );
        }
    }
}

/// What is derived from the events is checked only where the build derives it: `first`
/// and `last` only under `duplicates="sum"` and only when both are stored, and only
/// without nulls.
#[test]
fn first_and_last_are_checked_only_when_summed_and_both_stored() {
    let later_first = || Values::Time(vec![5, 1, 3]);
    let events = graph(
        &[("duplicates", "events"), ("multiplicity.max", "1")],
        &[
            (PAIR, "first", later_first()),
            (PAIR, "last", Values::Time(vec![5, 4, 2])),
        ],
    );
    assert_eq!(events, Vec::<String>::new());
    for column in ["first", "last"] {
        let one = graph(
            &[("duplicates", "sum"), ("multiplicity.max", "3")],
            &[
                (PAIR, "edges", Values::U64(vec![1, 3, 2])),
                (PAIR, column, later_first()),
            ],
        );
        assert_eq!(one, Vec::<String>::new(), "{column}");
    }
    let nulls = graph(
        &[("duplicates", "sum"), ("multiplicity.max", "3")],
        &[
            (PAIR, "edges", Values::U64(vec![1, 3, 2])),
            (PAIR, "first", Values::Times(vec![Some(5), None, Some(2)])),
            (PAIR, "last", Values::Time(vec![5, 4, 2])),
        ],
    );
    let refused = "invalid property column: first and last are not timestamps of the same \
                   rows without nulls";
    assert_eq!(nulls, [refused]);
    // Other rows, another type, other batches: each alone is refused.
    let ns = ColumnType::Timestamp(everygraph_format::columns::TimeUnit::Nanosecond);
    let rows = TIME.default_batch_rows();
    for first in [
        Values::Time(vec![5, 1, 2, 0]),
        Values::Of(ns, rows, vec![5, 1, 2]),
        Values::Of(TIME, 2, vec![5, 1, 2]),
    ] {
        let found = graph(
            &[("duplicates", "sum"), ("multiplicity.max", "3")],
            &[
                (PAIR, "edges", Values::U64(vec![1, 3, 2])),
                (PAIR, "first", first),
                (PAIR, "last", Values::Time(vec![5, 4, 2])),
            ],
        );
        assert!(found.iter().any(|p| p == refused), "{found:?}");
    }
}

/// `first` and `last` are read only when both layouts and the buffers of their times
/// fit the budget, all held at once: the smallest budget at which nothing is left
/// unchecked for want of memory is four times their two layouts plus the times of the
/// rows read at a time, and just below it only they are left unchecked. A column of fewer
/// rows than a full read needs buffers of its rows.
#[test]
fn first_and_last_need_room_for_both_layouts() {
    // Every pair of 60 nodes: its lists take less memory than its times.
    let (nodes, rows) = (60, 60 * 60);
    let offsets: Vec<u64> = (0..=nodes).map(|v| v * nodes).collect();
    let targets: Vec<u32> = (0..60).flat_map(|_| 0..60).collect();
    let times = || Values::Time(vec![5; targets.len()]);
    let file = file_of(
        (&offsets, &targets),
        &[("duplicates", "sum"), ("multiplicity.max", "3")],
        &[
            (PAIR, "edges", Values::U64(vec![3; targets.len()])),
            (PAIR, "first", times()),
            (PAIR, "last", times()),
        ],
        &[],
    );
    let left = |budget: u64| -> Vec<String> {
        let memory = Memory::from(std::sync::Arc::new(Budget::new(budget)));
        verify(&MemorySource::new(&file[..]), Depth::Deep, &memory)
            .unwrap()
            .unchecked
            .into_iter()
            .filter(|u| u.contains("not enough memory"))
            .collect()
    };
    let (mut lo, mut hi) = (0_u64, 1 << 30);
    while lo < hi {
        let mid = u64::midpoint(lo, hi);
        if left(mid).is_empty() {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let container = Container::open(MemorySource::new(&file[..])).unwrap();
    let layout = |column: &str| {
        container
            .get(&SectionNames::new(PAIR, column).layout)
            .unwrap()
            .len
    };
    // Both layouts, each read and parsed, then the times (8 bytes) of every row of
    // the two columns, fewer than a check reads at a time.
    assert_eq!(lo, 4 * (layout("first") + layout("last")) + 2 * rows * 8);
    assert_eq!(
        left(lo - 1),
        [format!(
            "{PAIR}: first and last (not enough memory for their layouts and buffers)"
        )]
    );
}

/// A column is checked when its layout, read and parsed with its column's footer (four
/// times the layout), and the buffers of the rows a check reads at a time fit the budget: the values and the validity bits, each at least
/// a smallest block of 8 bytes. The rows are those of the column, 3 of 8 bytes here;
/// 2,616 of 3,000 rows of 100 bytes, the most rows, a multiple of 8, whose values fit
/// in 256 KiB; or 8 of the 17 rows of values of 2^20 bytes, the widest. Just below that it
/// is left unchecked.
#[test]
fn a_column_needs_room_for_its_layout_and_the_buffers_of_its_rows() {
    let times = Values::Times(vec![Some(5), None, Some(2)]);
    budget_of_the_check(PAIR, times, 3 * 8 + 1 + 16);
    let middle = Values::Bytes(100, vec![7; 3000 * 100]);
    budget_of_the_check("nodes", middle, 2616 * 100 + 2616 / 8 + 16);
    let widest = Values::Bytes(1 << 20, vec![7; 17 << 20]);
    budget_of_the_check("nodes", widest, (8 << 20) + 1 + 16);
}

/// The budget below which column `w` of `scope`, holding `values`, is left unchecked: four
/// times its layout and `buffers`.
fn budget_of_the_check(scope: &str, values: Values, buffers: u64) {
    let file = graph_file(&[], &[(scope, "w", values)], &[]);
    let left = |budget: u64| {
        let memory = Memory::from(std::sync::Arc::new(Budget::new(budget)));
        let report = verify(&MemorySource::new(&file[..]), Depth::Deep, &memory).unwrap();
        let column = format!("{scope}/arrow/w");
        let mut unchecked = report.unchecked.iter();
        unchecked.any(|u| u.starts_with(&column) && u.contains("not enough memory"))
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
    let container = Container::open(MemorySource::new(&file[..])).unwrap();
    let layout = container
        .get(&SectionNames::new(scope, "w").layout)
        .unwrap()
        .len;
    assert_eq!(lo, 4 * layout + buffers);
}

/// A column section's name is `<scope>/<role>/<column>`, neither part empty.
#[test]
fn a_column_section_needs_a_scope_and_a_name() {
    for (name, role) in [
        ("/arrow/x", "arrow"),
        ("s/arrow/", "arrow"),
        ("/layout/x", "layout"),
    ] {
        let kind = if role == "arrow" {
            Kind::COLUMN
        } else {
            Kind::COLUMN_LAYOUT
        };
        let report = graphs(&[], &[], &[(name, kind, b"")], &Memory::unlimited());
        let found: Vec<(Option<String>, String)> = report
            .problems
            .into_iter()
            .map(|p| (p.section, p.what))
            .collect();
        assert_eq!(
            found,
            [(
                Some(name.to_owned()),
                format!("a column section whose name is not <scope>/{role}/<column>")
            )],
        );
    }
}

/// The rows of a column of an adjacency whose lists are damaged cannot be checked: that
/// is said, and is not a missing adjacency.
#[test]
fn the_rows_of_a_column_of_an_adjacency_not_checked_are_unchecked() {
    let mut w = Writer::create(Mem::default()).unwrap();
    let e = encode(&[0, 2, 3, 3], &[1, 2, 2]).unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        e.index.as_bytes(),
        None,
    )
    .unwrap();
    let mut data = e.data.clone();
    data[0] ^= 0xff;
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &data, None)
        .unwrap();
    let spec = ColumnSpec::new("w", ColumnType::Float64, 3);
    write_column(&mut w, PAIR, &spec, &[1.0, 2.0, 3.0][..], None).unwrap();
    w.commit().unwrap();
    let bytes = w.into_sink().into_inner();
    let report = verify(
        &MemorySource::new(&bytes[..]),
        Depth::Deep,
        &Memory::unlimited(),
    )
    .unwrap();
    let column = format!("{PAIR}/arrow/w");
    assert!(
        report
            .problems
            .iter()
            .all(|p| p.section.as_deref() != Some(&column)),
        "{:?}",
        report.problems
    );
    assert!(
        report.unchecked.contains(&format!(
            "{column}: its rows (its adjacency adjacency.out was not checked)"
        )),
        "{:?}",
        report.unchecked
    );
}

/// The first row whose first time is after its last is found wherever it is: in any
/// batch, the last one short, and past the pieces the check reads at a time.
#[test]
fn a_first_time_after_the_last_is_found_in_every_batch_and_piece() {
    const ROWS: u32 = 2 * (1 << 14) + 12_000;
    // The star 0 → 1 … ROWS: one pair per row.
    let targets: Vec<u32> = (1..=ROWS).collect();
    let mut offsets = vec![0, u64::from(ROWS)];
    offsets.extend(std::iter::repeat_n(u64::from(ROWS), ROWS as usize));
    let e = encode(&offsets, &targets).unwrap();
    let file = |later: Option<usize>| {
        let mut w = Writer::create(Mem::default()).unwrap();
        w.add_section(
            "adjacency.out.index",
            Kind::ADJACENCY_INDEX,
            e.index.as_bytes(),
            None,
        )
        .unwrap();
        w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
            .unwrap();
        let rows = u64::from(ROWS);
        let spec = |name, ty| ColumnSpec {
            batch_rows: 1 << 14,
            ..ColumnSpec::new(name, ty, rows)
        };
        let edges = vec![1_u64; ROWS as usize];
        let last: Vec<i64> = (0..i64::from(ROWS)).collect();
        let mut first = last.clone();
        if let Some(r) = later {
            first[r] += 1;
        }
        write_column(
            &mut w,
            PAIR,
            &spec("edges", ColumnType::UInt64),
            &edges[..],
            None,
        )
        .unwrap();
        write_column(&mut w, PAIR, &spec("first", TIME), &first[..], None).unwrap();
        write_column(&mut w, PAIR, &spec("last", TIME), &last[..], None).unwrap();
        let provenance = Provenance {
            operation: "ingest".into(),
            parameters: [("duplicates", "sum"), ("multiplicity.max", "1")]
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..Provenance::default()
        };
        seal(&mut w, "provenance/ingest", provenance);
        w.commit().unwrap();
        let bytes = w.into_sink().into_inner();
        verify(
            &MemorySource::new(&bytes[..]),
            Depth::Deep,
            &Memory::unlimited(),
        )
        .unwrap()
        .problems
        .into_iter()
        .map(|p| p.what)
        .collect::<Vec<_>>()
    };
    assert_eq!(file(None), Vec::<String>::new());
    for r in [
        0,
        8_191,
        8_192,
        16_383,
        16_384,
        24_576,
        32_768,
        ROWS as usize - 1,
    ] {
        assert_eq!(
            file(Some(r)),
            [format!("row {r}: the first time is after the last")],
            "{r}"
        );
    }
}

/// A layout section is read only up to 16 MiB, and statistics only from a section of
/// the statistics kind.
#[test]
fn a_layout_over_16_mib_or_statistics_of_another_kind_are_refused() {
    let over = "invalid property column: a layout section over 16 MiB";
    for (len, refused) in [((16 << 20) + 1, true), (16 << 20, false)] {
        let mut sections = file(3);
        let at = sections.iter().position(|s| s.0 == names().layout).unwrap();
        sections[at].2 = vec![0; len];
        let found = problems(&sections);
        assert_eq!(found.iter().any(|p| p == over), refused, "{len}: {found:?}");
        assert!(!found.is_empty(), "{len}");
    }
    let mut sections = file(3);
    let at = sections.iter().position(|s| s.0 == names().stats).unwrap();
    sections[at].1 = Kind::PRIVATE;
    assert_eq!(
        problems(&sections),
        ["invalid property column: a numeric column without statistics"]
    );
}
