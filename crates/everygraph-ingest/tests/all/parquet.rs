// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Parquet reader: tables written by arrow-rs's writer with every
//! option drawn, read back as the table holds them and as the text reader reads the
//! same table written as CSV, and in the budget a refusal names; files of three
//! production writers (`tests/parquet/`); files whose headers declare sizes their bytes
//! do not justify, or work out of proportion to them; a file rewritten while it is
//! read; and a source whose every read fails in turn.

#![forbid(unsafe_code)]

use crate::support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use everygraph_core::{Budget, Memory, MemorySource, widen};
use everygraph_ingest::hooks;
use everygraph_ingest::parquet::{
    ParquetError, ParquetOptions, ParquetReader, ProblemKind, Summary,
};
use everygraph_ingest::text::{
    Batch, Header, IdType, Ids, OnInvalid, TextError, TextOptions, TextReader, TimeUnit, Times,
};
use everygraph_io::faults::{FaultPlan, Faulty};
use parquet::basic::Compression;
use proptest::prelude::*;
use support::parquet::{
    Crafted, Ids as TableIds, Table, TimeType, Values, Writing, columns, delta_run, empty, gzip,
    wrapping_lengths,
};

/// One row as the tests compare it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) source: Key,
    pub(crate) target: Key,
    pub(crate) weight: Option<u64>,
    pub(crate) time: Option<i64>,
    kind: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Int(u64),
    Signed(i64),
    Bytes(Vec<u8>),
}

fn rows_of(batch: &Batch) -> Vec<Row> {
    let key = |ids: &Ids, i: usize| match ids {
        Ids::Integer(v) => Key::Int(v[i]),
        Ids::Signed(v) => Key::Signed(v[i]),
        Ids::String(s) => Key::Bytes(s.get(i).unwrap().to_vec()),
    };
    (0..batch.len())
        .map(|i| Row {
            source: key(&batch.source, i),
            target: key(&batch.target, i),
            weight: batch.weight.as_ref().map(|w| w[i].to_bits()),
            time: batch.time.as_ref().map(|t| t[i]),
            kind: batch.kind.as_ref().map(|k| k.get(i).unwrap().to_vec()),
        })
        .collect()
}

pub(crate) fn options_for(table: &Table) -> ParquetOptions {
    ParquetOptions {
        weight: table.weight.as_ref().map(|_| "w".to_owned()),
        time: table.time.as_ref().map(|_| "t".to_owned()),
        kind: table.kind.as_ref().map(|_| "k".to_owned()),
        time_unit: matches!(table.time, Some((TimeType::Seconds, _))).then_some(TimeUnit::Seconds),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    }
}

/// Reads `bytes` with `options`, `step` rows at a time, in a budget of what it reserves:
/// no batch holds more rows than a step.
fn read(
    bytes: Vec<u8>,
    options: &ParquetOptions,
    step: usize,
) -> Result<(Vec<Row>, Summary), ParquetError> {
    let memory = Memory::unlimited();
    let reader = ParquetReader::open(MemorySource::new(bytes), options, &memory)?;
    let reader = hooks::parquet_with_step(reader, step);
    let out = reader.read(&memory, |batch| {
        assert!(
            batch.len() <= step,
            "{} rows in a step of {step}",
            batch.len()
        );
        rows_of(batch)
    })?;
    Ok((out.batches.concat(), out.summary))
}

/// Microseconds in a day.
const DAY: i64 = 86_400_000_000;

/// The rows of `table` this reader keeps, and the number of rows it refuses.
pub(crate) fn expected(table: &Table) -> (Vec<Row>, u64) {
    let mut rows = Vec::new();
    let mut invalid = 0;
    for i in 0..table.rows() {
        let ids = match &table.ids {
            TableIds::Int64(s, d) => s[i].map(Key::Signed).zip(d[i].map(Key::Signed)),
            TableIds::UInt32(s, d) => {
                let key = |v: Option<u32>| v.map(|v| Key::Int(u64::from(v)));
                key(s[i]).zip(key(d[i]))
            }
            TableIds::Strings(s, d) => {
                let key = |v: &Option<Vec<u8>>| v.clone().filter(|v| !v.is_empty()).map(Key::Bytes);
                key(&s[i]).zip(key(&d[i]))
            }
        };
        let weight = table.weight.as_ref().map(|w| w[i].map(f64::to_bits));
        let time = table.time.as_ref().map(|(ty, t)| {
            t[i].and_then(|v| match ty {
                TimeType::Millis => v.checked_mul(1000),
                TimeType::Micros => Some(v),
                TimeType::Nanos => Some(v),
                TimeType::Date => v.checked_mul(DAY),
                TimeType::Seconds => v.checked_mul(1_000_000),
            })
        });
        let kind = table.kind.as_ref().map(|k| k[i].clone());
        let row = ids.and_then(|(source, target)| {
            Some(Row {
                source,
                target,
                weight: weight.map_or(Some(None), |w| w.map(Some))?,
                time: time.map_or(Some(None), |t| t.map(Some))?,
                kind: kind.map_or(Some(None), |k| k.map(Some))?,
            })
        });
        match row {
            Some(row) => rows.push(row),
            None => invalid += 1,
        }
    }
    (rows, invalid)
}

/// `table` as CSV, a null as an empty field, a time as microseconds (one that does not
/// fit, as a number too large for them).
pub(crate) fn csv(table: &Table) -> Vec<u8> {
    let mut out = b"src,dst".to_vec();
    for (name, present) in [
        ("w", table.weight.is_some()),
        ("t", table.time.is_some()),
        ("k", table.kind.is_some()),
    ] {
        if present {
            out.extend_from_slice(b",");
            out.extend_from_slice(name.as_bytes());
        }
    }
    out.push(b'\n');
    for i in 0..table.rows() {
        let mut fields: Vec<Vec<u8>> = Vec::new();
        let opt = |v: Option<String>| v.unwrap_or_default().into_bytes();
        match &table.ids {
            TableIds::Int64(s, d) => {
                fields.push(opt(s[i].map(|v| v.to_string())));
                fields.push(opt(d[i].map(|v| v.to_string())));
            }
            TableIds::UInt32(s, d) => {
                fields.push(opt(s[i].map(|v| v.to_string())));
                fields.push(opt(d[i].map(|v| v.to_string())));
            }
            TableIds::Strings(s, d) => {
                fields.push(s[i].clone().unwrap_or_default());
                fields.push(d[i].clone().unwrap_or_default());
            }
        }
        if let Some(w) = &table.weight {
            fields.push(opt(w[i].map(|v| v.to_string())));
        }
        if let Some((ty, t)) = &table.time {
            let micros = t[i].map(|v| {
                let m = match ty {
                    TimeType::Millis => v.checked_mul(1000),
                    TimeType::Micros => Some(v),
                    TimeType::Nanos => Some(v),
                    TimeType::Date => v.checked_mul(DAY),
                    TimeType::Seconds => v.checked_mul(1_000_000),
                };
                m.map_or_else(|| "99999999999999999999".to_owned(), |m| m.to_string())
            });
            fields.push(opt(micros));
        }
        if let Some(k) = &table.kind {
            fields.push(k[i].clone().unwrap_or_default());
            // An empty type is valid text: a null one makes the row invalid through its
            // source instead.
            if k[i].is_none() {
                fields[0].clear();
            }
        }
        out.extend_from_slice(&fields.join(&b','));
        out.push(b'\n');
    }
    out
}

/// How [`csv`] writes `table`.
pub(crate) fn text_options(table: &Table) -> TextOptions {
    TextOptions {
        delimiter: everygraph_ingest::text::Delimiter::Byte(b','),
        header: Header::Present,
        weight: table.weight.as_ref().map(|_| "w".to_owned()),
        time: table.time.as_ref().map(|_| "t".to_owned()),
        kind: table.kind.as_ref().map(|_| "k".to_owned()),
        ids: match table.ids {
            TableIds::Strings(..) => IdType::String,
            TableIds::Int64(..) => IdType::Signed,
            TableIds::UInt32(..) => IdType::Integer,
        },
        time_unit: Some(match table.time {
            Some((TimeType::Nanos, _)) => TimeUnit::Nanoseconds,
            _ => TimeUnit::Microseconds,
        }),
        on_invalid: OnInvalid::Skip,
        ..TextOptions::default()
    }
}

/// The rows of `table` as the text reader gives them; `None` when too few of the first are
/// valid for a table of edges.
fn text_rows(table: &Table) -> Option<(Vec<Row>, Summary)> {
    let source = MemorySource::new(csv(table));
    let reader = match TextReader::open_within(source, &text_options(table), &Memory::unlimited()) {
        Err(TextError::NotATable { .. }) => return None,
        opened => opened.unwrap(),
    };
    let out = reader.read(|b| rows_of(&b)).unwrap();
    let s = out.summary;
    Some((
        out.batches.concat(),
        Summary {
            rows: s.rows,
            invalid_rows: s.invalid_rows,
            rounded_weights: s.remarks.rounded_weights,
            truncated_times: s.remarks.truncated_times,
            problems: Vec::new(),
        },
    ))
}

/// `values`, and nulls if `nulls` (never otherwise, also while shrinking).
fn optional<T: Clone + std::fmt::Debug + 'static>(
    values: impl Strategy<Value = T> + 'static,
    nulls: bool,
) -> BoxedStrategy<Option<T>> {
    if nulls {
        prop_oneof![1 => Just(None), 8 => values.prop_map(Some)].boxed()
    } else {
        values.prop_map(Some).boxed()
    }
}

pub(crate) fn table() -> impl Strategy<Value = Table> {
    (
        0..120_usize,
        any::<bool>(),
        0..3_u8,
        any::<bool>(),
        0..6_u8,
        any::<bool>(),
    )
        .prop_flat_map(|(n, nullable, ids, weight, time, kind)| {
            let o = nullable;
            let text = || proptest::collection::vec(b'a'..=b'z', 0..6);
            let ids = match ids {
                0 => proptest::collection::vec((optional_i64(o, 40), optional_i64(o, 40)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::Int64(s, d)
                    })
                    .boxed(),
                1 => proptest::collection::vec((optional(0..50_u32, o), optional(0..50_u32, o)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::UInt32(s, d)
                    })
                    .boxed(),
                _ => proptest::collection::vec((optional(text(), o), optional(text(), o)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::Strings(s, d)
                    })
                    .boxed(),
            };
            let weights = proptest::collection::vec(optional(-1e6..1e6_f64, o), n);
            let ty = [
                TimeType::Millis,
                TimeType::Micros,
                TimeType::Nanos,
                TimeType::Date,
                TimeType::Seconds,
            ][usize::from(time % 5)];
            let range = if ty == TimeType::Date {
                -100_000..100_000_i64
            } else {
                i64::MIN / 2..i64::MAX / 2
            };
            let times = proptest::collection::vec(optional(range, o), n);
            let kinds = proptest::collection::vec(optional(text(), o), n);
            (ids, weights, times, kinds).prop_map(move |(ids, w, t, k)| Table {
                ids,
                weight: weight.then_some(w),
                time: (time < 5).then_some((ty, t)),
                kind: kind.then_some(k),
                optional: nullable,
            })
        })
}

fn optional_i64(nulls: bool, limit: i64) -> impl Strategy<Value = Option<i64>> {
    optional(-limit / 8..limit, nulls)
}

pub(crate) fn writing() -> impl Strategy<Value = Writing> {
    (
        0..4_u8,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        1..40_usize,
        1..90_usize,
    )
        .prop_map(
            |(codec, v2, dictionary, delta, split, rows_per_page, rows_per_group)| Writing {
                compression: match codec {
                    0 => Compression::UNCOMPRESSED,
                    1 => Compression::SNAPPY,
                    _ => gzip(),
                },
                v2,
                dictionary,
                delta,
                split,
                rows_per_page,
                rows_per_group,
                ..Writing::default()
            },
        )
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// Any table, written any way the writer allows, reads back as the table holds it,
    /// at any step, and as the text reader reads the same table as CSV.
    #[test]
    fn tables_read_back_as_written(table in table(), writing in writing(), step in 1..70_usize) {
        let bytes = table.write(&writing);
        let (rows, summary) = read(bytes, &options_for(&table), step).unwrap();
        let (want, invalid) = expected(&table);
        prop_assert_eq!(&rows, &want);
        prop_assert_eq!(summary.rows, widen(want.len()));
        prop_assert_eq!(summary.invalid_rows, invalid);
        if let Some((text, text_summary)) = text_rows(&table) {
            prop_assert_eq!(rows, text);
            prop_assert_eq!(summary.invalid_rows, text_summary.invalid_rows);
        }
    }

    /// A read refused by a budget that holds the buffers of every row group names a
    /// budget in which it reads the table.
    #[test]
    fn a_refusal_names_a_budget_that_reads(table in table(), writing in writing()) {
        let bytes = table.write(&writing);
        let options = options_for(&table);
        let reader =
            ParquetReader::open(MemorySource::new(bytes), &options, &Memory::unlimited()).unwrap();
        let (want, _) = expected(&table);
        let most = (0..reader.layout().row_groups)
            .map(|g| reader.row_group_memory(g))
            .max()
            .unwrap_or(0);
        let read_in = |bytes: u64| {
            let memory = Memory::from(Arc::new(Budget::new(bytes)));
            reader.read(&memory, rows_of).map(|o| o.batches.concat())
        };
        match read_in(most.saturating_sub(1)) {
            Ok(rows) => prop_assert_eq!(rows, want),
            Err(ParquetError::Budget(refused)) => {
                prop_assert_eq!(read_in(refused.needed).unwrap(), want);
            }
            Err(e) => panic!("{e}"),
        }
    }
}

/// The rows of the fixtures (`tests/parquet/fixtures.py`).
fn fixture_rows(strings: bool) -> (Vec<Row>, u64) {
    let mut rows = Vec::new();
    let mut invalid = 0;
    for i in 0..3000_u64 {
        if i % 97 == 0 {
            invalid += 1;
            continue;
        }
        let (s, d) = ((i * 7919) % 1000, (i * 104_729 + 3) % 1000);
        let key = |v: u64| {
            if strings {
                Key::Bytes(format!("u{v}").into_bytes())
            } else {
                Key::Signed(i64::try_from(v).unwrap())
            }
        };
        rows.push(Row {
            source: key(s),
            target: key(d),
            weight: Some((i as f64 / 2.0).to_bits()),
            time: Some(1_600_000_000_000_000 + i64::try_from(i).unwrap() * 1000),
            kind: Some(format!("n{}", i % 37).into_bytes()),
        });
    }
    (rows, invalid)
}

#[test]
fn files_of_production_writers_read_as_written() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parquet");
    let options = ParquetOptions {
        source: Some("src".to_owned()),
        target: Some("dst".to_owned()),
        weight: Some("w".to_owned()),
        time: Some("t".to_owned()),
        kind: Some("name".to_owned()),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    let mut files = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "parquet") {
            continue;
        }
        files += 1;
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let (want, invalid) = fixture_rows(name.contains("strings"));
        for step in [7, 1 << 15] {
            let (rows, summary) =
                read(bytes.clone(), &options, step).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(rows, want, "{name}");
            assert_eq!(summary.invalid_rows, invalid, "{name}");
            assert!(
                summary
                    .problems
                    .iter()
                    .all(|p| p.kind == ProblemKind::Null && p.column == "w")
            );
        }
    }
    assert_eq!(files, 6);
}

fn open(bytes: Vec<u8>) -> Result<ParquetReader<MemorySource<Vec<u8>>>, ParquetError> {
    let options = ParquetOptions::default();
    ParquetReader::open(MemorySource::new(bytes), &options, &Memory::unlimited())
}

fn read_all(reader: &ParquetReader<MemorySource<Vec<u8>>>) -> Result<u64, ParquetError> {
    Ok(reader.read(&Memory::unlimited(), Batch::len)?.summary.rows)
}

#[test]
fn a_file_made_byte_by_byte_reads() {
    let values: Vec<i64> = (0..100).collect();
    let reader = open(Crafted::of(&values).bytes()).unwrap();
    assert_eq!(read_all(&reader).unwrap(), 100);
    let dictionary: Vec<u8> = [5_i64, 7].iter().flat_map(|v| v.to_le_bytes()).collect();
    // 100 indices of 1 bit: a bit width, then one bit-packed run of 13 groups of 8.
    let mut page = vec![1_u8, (13 << 1) | 1];
    page.extend([0b1010_1010; 13]);
    let file = Crafted {
        page: page.clone(),
        declared_uncompressed: i32::try_from(page.len()).unwrap(),
        declared_compressed: i32::try_from(page.len()).unwrap(),
        dictionary: Some((dictionary, 2)),
        ..Crafted::of(&values)
    };
    assert_eq!(read_all(&open(file.bytes()).unwrap()).unwrap(), 100);
}

/// Whether `result` is a refusal of the input by the reader's checks, not by a panic of
/// `parquet` caught (on wasm32 a panic aborts).
fn is_invalid(result: Result<impl std::fmt::Debug, ParquetError>) -> bool {
    matches!(result, Err(ParquetError::InvalidInput(m)) if !m.starts_with("the Parquet decoder failed"))
}

/// Sizes that the file declares and its bytes do not justify are refused before they
/// are allocated (`tests/heap_peak/` checks that nothing of their size is allocated).
#[test]
fn sizes_the_bytes_do_not_justify_are_refused() {
    let values: Vec<i64> = (0..100).collect();
    let file = Crafted::of(&values);
    for codec in [0, 1, 2, 6] {
        let huge = Crafted {
            codec,
            declared_uncompressed: i32::MAX,
            ..file.clone()
        };
        assert!(is_invalid(open(huge.bytes())), "codec {codec}");
    }
    let footer = Crafted {
        footer_len: Some(u32::MAX),
        ..file.clone()
    };
    assert!(is_invalid(open(footer.bytes())));
    let groups = Crafted {
        declared_groups: Some(1 << 40),
        ..file.clone()
    };
    assert!(is_invalid(open(groups.bytes())));
    let dictionary = Crafted {
        dictionary: Some((vec![0; 16], i32::MAX)),
        ..file.clone()
    };
    assert!(is_invalid(open(dictionary.bytes())));
    // More values in the page than in the chunk, and a page past its chunk.
    let values = Crafted {
        values: 101,
        ..file.clone()
    };
    assert!(is_invalid(open(values.bytes())));
    let past = Crafted {
        declared_compressed: 801 + 100,
        declared_uncompressed: 801 + 100,
        ..file.clone()
    };
    assert!(is_invalid(open(past.bytes())));
    // Fewer bytes than the values need: refused by the decoder, not a panic.
    let short = Crafted {
        page: vec![0; 80],
        declared_compressed: 80,
        declared_uncompressed: 80,
        ..file.clone()
    };
    let reader = open(short.bytes()).unwrap();
    assert!(is_invalid(read_all(&reader)));
    // Two row groups of one column chunk: it would be decoded twice.
    let twice = Crafted {
        groups: 2,
        ..file.clone()
    };
    assert!(is_invalid(open(twice.bytes())));
    // A page header longer than 16 MiB.
    let long = Crafted {
        header_padding: 16 << 20,
        ..file
    };
    assert!(is_invalid(open(long.bytes())));
}

/// Pages whose work is out of proportion to their bytes are refused: a run of 2^21
/// rows from a dictionary of one value in a few bytes, and `DELTA_BYTE_ARRAY` values
/// each one byte longer than the one before, which copy n²/2 bytes from n.
#[test]
fn work_out_of_proportion_to_the_bytes_is_refused() {
    let rows = 1 << 21;
    let mut run = vec![0_u8];
    let mut header = rows << 1;
    while header >= 0x80 {
        run.push(u8::try_from(header & 0x7f).unwrap() | 0x80);
        header >>= 7;
    }
    run.push(u8::try_from(header).unwrap());
    let len = i32::try_from(run.len()).unwrap();
    let constant = Crafted {
        rows: i64::from(rows),
        values: rows,
        page: run,
        declared_uncompressed: len,
        declared_compressed: len,
        dictionary: Some((7_i64.to_le_bytes().to_vec(), 1)),
        ..Crafted::of(&[])
    };
    assert!(is_invalid(open(constant.bytes())));

    let n = 100_000;
    let mut page = delta_run(0, 1, n, 0);
    page.extend(delta_run(1, 0, n, 0));
    page.extend(vec![b'a'; n as usize]);
    let growing = Crafted::strings(page, n, 7);
    let reader = open(growing.bytes()).unwrap();
    let memory = Memory::from(Arc::new(Budget::new(256 << 20)));
    assert!(is_invalid(reader.read(&memory, Batch::len)));
}

/// Lengths that `parquet` decodes as 32-bit integers whose sums wrap are checked as it
/// decodes them: lengths that add up to the bytes left only as 64-bit integers whose
/// sum wraps are refused, in a release build as with overflow checks.
#[test]
fn lengths_are_checked_as_parquet_decodes_them() {
    let (page, n) = wrapping_lengths();
    let reader = open(Crafted::strings(page, n, 6).bytes()).unwrap();
    let result = read_all(&reader);
    let shown = format!("{result:?}");
    assert!(is_invalid(result), "{shown}");
}

/// A data page of a dictionary in `PLAIN_DICTIONARY`, as Parquet 1.0 writers mark it,
/// reads as one in `RLE_DICTIONARY`.
#[test]
fn a_page_of_dictionary_indices_reads_under_either_name() {
    let values: Vec<i64> = (0..100).collect();
    let dictionary: Vec<u8> = [5_i64, 7].iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut page = vec![1_u8, (13 << 1) | 1];
    page.extend([0b1010_1010; 13]);
    let len = i32::try_from(page.len()).unwrap();
    for encoding in [2, 8] {
        let file = Crafted {
            page: page.clone(),
            declared_uncompressed: len,
            declared_compressed: len,
            dictionary: Some((dictionary.clone(), 2)),
            encoding: Some(encoding),
            ..Crafted::of(&values)
        };
        assert_eq!(read_all(&open(file.bytes()).unwrap()).unwrap(), 100);
    }
}

/// Ids are compared by their bytes: a column whose equal values may differ in their
/// bytes, or that holds numbers, is refused as ids on every physical type
/// (`docs/spec/graph-semantics.md` § 2.6); text, an enumeration, a UUID are read.
#[test]
fn ids_whose_bytes_are_not_their_identity_are_refused() {
    let bytes: Vec<u8> = [1_u32, 2]
        .iter()
        .flat_map(|&n| {
            let mut v = n.to_le_bytes().to_vec();
            v.extend(vec![b'x'; n as usize]);
            v
        })
        .collect();
    let file = |converted| Crafted {
        converted,
        ..Crafted::strings(bytes.clone(), 2, 0)
    };
    for (converted, accepted) in [
        (None, true),
        (Some(0), true),
        (Some(4), true),
        (Some(5), false),
    ] {
        let opened = open(file(converted).bytes());
        assert_eq!(opened.is_ok(), accepted, "{converted:?}: {opened:?}");
    }
    let decimal = Crafted {
        converted: Some(5),
        ..Crafted::of(&[1, 2])
    };
    assert!(matches!(
        open(decimal.bytes()),
        Err(ParquetError::Unsupported(_))
    ));
}

/// A fixed-length column holds the bytes of a step's values only when it is decoded
/// from `BYTE_STREAM_SPLIT`: one value of 1 MiB in the plain encoding needs a few MiB.
#[test]
fn long_fixed_length_values_are_reserved_as_they_are_held() {
    let n = 1 << 20;
    let file = Crafted {
        physical: 7,
        type_length: Some(n),
        rows: 1,
        values: 1,
        page: vec![3; 1 << 20],
        declared_uncompressed: n,
        declared_compressed: n,
        ..Crafted::of(&[])
    };
    let reader = open(file.bytes()).unwrap();
    // Two columns of it.
    assert!(
        reader.row_group_memory(0) < 10 << 20,
        "{}",
        reader.row_group_memory(0)
    );
    let memory = Memory::from(Arc::new(Budget::new(reader.row_group_memory(0))));
    assert_eq!(reader.read(&memory, Batch::len).unwrap().summary.rows, 1);
}

/// A file rewritten after the reader walked its pages is refused, not trusted: its
/// page header now declares 10 times the bytes of its page.
#[test]
fn a_file_rewritten_while_it_is_read_is_refused() {
    let file = Crafted::of(&(0..100).collect::<Vec<i64>>());
    let rewritten = Crafted {
        declared_uncompressed: 8000,
        declared_compressed: 8000,
        ..file.clone()
    };
    let (before, after) = (file.bytes(), rewritten.bytes());
    assert_eq!(before.len(), after.len());
    let source = support::Changing::new(before, after);
    let swapped = Arc::clone(&source.switched);
    let options = ParquetOptions::default();
    let reader = ParquetReader::open(source, &options, &Memory::unlimited()).unwrap();
    swapped.store(true, Ordering::Relaxed);
    let result = reader
        .read(&Memory::unlimited(), Batch::len)
        .map(|o| o.summary);
    assert!(matches!(result, Err(ParquetError::Changed)), "{result:?}");
}

/// A row group refuses to read in a budget smaller than it reserves, names a budget,
/// and reads in that budget exactly: for strings in the plain encoding, which the page
/// headers bound, it is the memory reserved before reading; for strings from a
/// dictionary, more.
#[test]
fn a_row_group_reads_in_the_budget_it_names() {
    let table = Table {
        ids: TableIds::Strings(
            (0..5000)
                .map(|i| Some(format!("node{}", i % 300).into_bytes()))
                .collect(),
            (0..5000)
                .map(|i| Some(format!("node{}", i % 7).into_bytes()))
                .collect(),
        ),
        weight: Some((0..5000).map(|i| Some(f64::from(i))).collect()),
        time: None,
        kind: None,
        optional: false,
    };
    for dictionary in [false, true] {
        let bytes = table.write(&Writing {
            compression: Compression::SNAPPY,
            dictionary,
            rows_per_page: 500,
            ..Writing::default()
        });
        let reader = ParquetReader::open(
            MemorySource::new(bytes),
            &options_for(&table),
            &Memory::unlimited(),
        )
        .unwrap();
        let need = reader.row_group_memory(0);
        let tight = Memory::from(Arc::new(Budget::new(need - 1)));
        let Err(ParquetError::Budget(refused)) = reader.read_row_group(0, &tight, &mut |_| {})
        else {
            panic!("read in a budget below the memory it reserves");
        };
        assert_eq!(
            refused.needed == need,
            !dictionary,
            "{} {need}",
            refused.needed
        );
        let budget = Arc::new(Budget::new(refused.needed));
        let memory = Memory::from(Arc::clone(&budget));
        let tally = reader.read_row_group(0, &memory, &mut |_| {}).unwrap();
        assert_eq!(tally.rows(), 5000);
        assert_eq!(budget.used(), 0);
    }
}

/// Row groups read in parallel fit every budget in which each reads alone: two row
/// groups of 100,000 ids of 34 bytes in pages of 20,000 rows, once refused in a budget
/// of the sum of their estimates, with strings in
/// the plain encoding, from a dictionary and in `DELTA_BYTE_ARRAY`. A budget a byte
/// below what one needs alone is refused, naming a budget that reads the file.
#[test]
fn parallel_reads_fit_where_each_row_group_fits_alone() {
    let n = 200_000_u64;
    let id = |i: u64| Some(format!("{:034}", (i * 7919) % (n / 4)).into_bytes());
    let table = Table {
        ids: TableIds::Strings(
            (0..n).map(id).collect(),
            (0..n).map(|i| id(i + 1)).collect(),
        ),
        weight: None,
        time: None,
        kind: None,
        optional: false,
    };
    for (dictionary, delta) in [(false, false), (true, false), (false, true)] {
        let bytes = table.write(&Writing {
            compression: Compression::SNAPPY,
            dictionary,
            delta,
            rows_per_page: 20_000,
            rows_per_group: 100_000,
            ..Writing::default()
        });
        let reader = ParquetReader::open(
            MemorySource::new(bytes),
            &options_for(&table),
            &Memory::unlimited(),
        )
        .unwrap();
        assert_eq!(reader.layout().row_groups, 2);
        let alone: Vec<u64> = (0..2)
            .map(|g| {
                let budget = Arc::new(Budget::new(u64::MAX));
                reader
                    .read_row_group(g, &Memory::from(Arc::clone(&budget)), &mut |_| {})
                    .unwrap();
                budget.peak()
            })
            .collect();
        let estimates: u64 = (0..2).map(|g| reader.row_group_memory(g)).sum();
        let read_in = |bytes: u64| {
            let budget = Arc::new(Budget::new(bytes));
            let rows = reader.read(&Memory::from(Arc::clone(&budget)), Batch::len);
            assert_eq!(budget.used(), 0);
            rows.map(|o| o.summary.rows)
        };
        let most = alone.iter().copied().max().unwrap();
        let what = format!("dictionary {dictionary}, delta {delta}: alone {alone:?}");
        assert_eq!(read_in(most.max(estimates)).unwrap(), n, "{what}");
        let Err(ParquetError::Budget(refused)) = read_in(most - 1) else {
            panic!("{what}: read in a budget below a row group's");
        };
        assert!(refused.needed >= most, "{what}: {refused}");
        assert_eq!(read_in(refused.needed).unwrap(), n, "{what}");
    }
}

/// Every read of the source fails in turn, as `EIO` and as a short read: the reader
/// returns the source's error, never a panic, and reads the file when none fails.
#[test]
fn every_failed_read_is_an_error() {
    let table = Table {
        ids: TableIds::Int64(
            (0..300).map(Some).collect(),
            (0..300).map(|i| Some(i / 3)).collect(),
        ),
        weight: None,
        time: None,
        kind: Some(
            (0..300)
                .map(|i| Some(vec![b'a' + u8::try_from(i % 26).unwrap()]))
                .collect(),
        ),
        optional: true,
    };
    let bytes = table.write(&Writing {
        compression: Compression::SNAPPY,
        dictionary: true,
        rows_per_page: 40,
        rows_per_group: 100,
        ..Writing::default()
    });
    let options = options_for(&table);
    let run = |plan: FaultPlan| {
        let source = Faulty::new(MemorySource::new(bytes.clone()), plan);
        let memory = Memory::unlimited();
        ParquetReader::open(source, &options, &memory)
            .and_then(|reader| reader.read(&memory, Batch::len).map(|o| o.summary.rows))
    };
    let clean = Faulty::new(MemorySource::new(bytes.clone()), FaultPlan::NONE);
    let memory = Memory::unlimited();
    let reader = ParquetReader::open(clean, &options, &memory).unwrap();
    assert_eq!(reader.read(&memory, Batch::len).unwrap().summary.rows, 300);
    let ops = reader_ops(&bytes, &options);
    assert!(ops > 10);
    for k in 0..ops {
        for short_read in [false, true] {
            match run(FaultPlan {
                short_read,
                ..FaultPlan::at(k)
            }) {
                Err(ParquetError::Read(_)) => {}
                other => panic!("read {k} failed (short: {short_read}): {other:?}"),
            }
        }
    }
}

/// Reads of a clean run of `bytes`.
fn reader_ops(bytes: &[u8], options: &ParquetOptions) -> u64 {
    let source = std::sync::Arc::new(Faulty::new(
        MemorySource::new(bytes.to_vec()),
        FaultPlan::NONE,
    ));
    let memory = Memory::unlimited();
    let shared = Shared(std::sync::Arc::clone(&source));
    let reader = ParquetReader::open(shared, options, &memory).unwrap();
    reader.read(&memory, Batch::len).unwrap();
    source.ops()
}

/// A source shared with the test, to count its reads after the reader is done.
struct Shared<S>(std::sync::Arc<S>);

impl<S: everygraph_core::ByteSource> everygraph_core::ByteSource for Shared<S> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), everygraph_core::ReadError> {
        self.0.read_at(offset, buf)
    }
}

/// The columns of the refusals below: each type a column may have, one of each.
const COLUMNS: &str = "message t {
    required int64 src; required int64 dst; required double w; required binary s (STRING);
    required boolean b; required int32 u (INTEGER(32,false)); required binary j (DECIMAL(10,2));
    required int32 d (DATE); required int64 ts (TIMESTAMP(MICROS,true));
    repeated int64 l;
    optional group n { optional int64 x; optional int64 y; }
    required int64 v (INTEGER(64,false)); required binary t (STRING);
}";

/// A column the table lacks, or that cannot take the role asked of it, is refused when
/// the file is opened, with a sentence that names the column and the role.
#[test]
fn a_column_that_cannot_take_its_role_is_refused_with_a_sentence_that_names_it() {
    let bytes = empty(COLUMNS);
    let name = |n: &str| Some(n.to_owned());
    let ids = |s: &str, t: &str| ParquetOptions {
        source: name(s),
        target: name(t),
        ..ParquetOptions::default()
    };
    for (options, said) in [
        (ids("nope", "dst"), "it has no column named nope"),
        (
            ParquetOptions {
                weight: Some("100".into()),
                ..ParquetOptions::default()
            },
            "it has 13 columns, so there is no column 100",
        ),
        (
            ids("l", "dst"),
            "the list column l as a source is not supported",
        ),
        (
            ids("src", "n"),
            "the nested column n as a target is not supported",
        ),
        (
            ids("w", "dst"),
            "the column w of type DOUBLE as a source is not supported",
        ),
        (
            ids("j", "s"),
            "the column j of type BYTE_ARRAY (with a logical type) as a source is not supported",
        ),
        (
            ids("src", "s"),
            "a source and a target column of different types is not supported",
        ),
        (
            ParquetOptions {
                weight: name("s"),
                ..ParquetOptions::default()
            },
            "the column s of type BYTE_ARRAY (string) as a weight is not supported",
        ),
        (
            ParquetOptions {
                time: name("b"),
                ..ParquetOptions::default()
            },
            "the column b of type BOOLEAN as a time is not supported",
        ),
        (
            ParquetOptions {
                time: name("l"),
                ..ParquetOptions::default()
            },
            "the list column l as a time is not supported",
        ),
        (
            ParquetOptions {
                kind: name("src"),
                ..ids("src", "dst")
            },
            "the column src of type INT64 as an edge type is not supported",
        ),
        (
            ParquetOptions {
                extra: vec!["ts".to_owned()],
                ..ParquetOptions::default()
            },
            "the column ts of type INT64 (timestamp) as an extra column is not supported",
        ),
    ] {
        let error = ParquetReader::open(
            MemorySource::new(bytes.clone()),
            &options,
            &Memory::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), said, "{options:?}");
    }
}

/// Columns are found by their name in any case, by their position, and without a
/// choice by a `from`/`to` or `source`/`target` pair, else as the first two; each role
/// takes the types the format gives it.
#[test]
fn each_role_takes_the_columns_named_for_it() {
    let bytes = empty(COLUMNS);
    let paired = empty(
        "message t { required binary name (STRING); required int64 To; required int64 FROM; }",
    );
    let name = |n: &str| Some(n.to_owned());
    for (bytes, options, roles, ids) in [
        (
            &bytes,
            ParquetOptions::default(),
            (0, 1, None, None, None, vec![]),
            IdType::Signed,
        ),
        (
            &paired,
            ParquetOptions::default(),
            (2, 1, None, None, None, vec![]),
            IdType::Signed,
        ),
        (
            &bytes,
            ParquetOptions {
                source: name("U"),
                target: Some("12".into()),
                weight: name("u"),
                time: name("d"),
                kind: name("s"),
                extra: vec!["j".to_owned()],
                ..ParquetOptions::default()
            },
            (5, 11, Some(5), Some(7), Some(3), vec![6]),
            IdType::Integer,
        ),
        (
            &bytes,
            ParquetOptions {
                source: name("s"),
                target: name("t"),
                weight: name("w"),
                time: name("ts"),
                ..ParquetOptions::default()
            },
            (3, 12, Some(2), Some(8), None, vec![]),
            IdType::String,
        ),
        (
            &bytes,
            ParquetOptions {
                time: name("w"),
                time_unit: Some(TimeUnit::Milliseconds),
                ..ParquetOptions::default()
            },
            (0, 1, None, Some(2), None, vec![]),
            IdType::Signed,
        ),
    ] {
        let reader = ParquetReader::open(
            MemorySource::new(bytes.clone()),
            &options,
            &Memory::unlimited(),
        )
        .unwrap_or_else(|e| panic!("{options:?}: {e}"));
        let layout = reader.layout();
        let found = (
            layout.source,
            layout.target,
            layout.weight,
            layout.time,
            layout.kind,
            layout.extra.clone(),
        );
        assert_eq!((found, layout.ids), (roles, ids), "{options:?}");
    }
}

/// Rows refused under `OnInvalid::Refuse` are counted in the error, and each problem
/// names its column: a null weight, a date too far from 1970.
#[test]
fn refused_rows_are_counted_and_each_problem_names_its_column() {
    let table = |weight: Vec<Option<f64>>, days: Vec<Option<i64>>| Table {
        ids: TableIds::Int64(vec![Some(1); 2], vec![Some(2); 2]),
        weight: Some(weight),
        time: Some((TimeType::Date, days)),
        kind: None,
        optional: true,
    };
    let far = i64::from(i32::MAX);
    for (table, refused, problems) in [
        (
            table(vec![None, Some(1.0)], vec![Some(0); 2]),
            "1 row is not valid",
            &["w is null"][..],
        ),
        (
            table(vec![None, Some(1.0)], vec![Some(0), Some(far)]),
            "2 rows are not valid",
            &["w is null", "t is too far from 1970"],
        ),
    ] {
        let bytes = table.write(&Writing::default());
        let options = ParquetOptions {
            on_invalid: OnInvalid::Refuse,
            ..options_for(&table)
        };
        let reader =
            ParquetReader::open(MemorySource::new(bytes), &options, &Memory::unlimited()).unwrap();
        let error = read_all(&reader).unwrap_err();
        assert_eq!(error.to_string(), refused);
        let ParquetError::InvalidRows(summary) = error else {
            panic!("{error:?}")
        };
        let said: Vec<String> = summary.problems.iter().map(ToString::to_string).collect();
        assert_eq!(said, problems);
    }
}

/// A file is Parquet when its name ends in `.parquet`, in any case, or when its bytes
/// start and end with the magic `PAR1`.
#[test]
fn a_parquet_file_is_known_by_its_name_or_by_its_magic_at_both_ends() {
    let file = empty("message t { required int64 a; }");
    let mut cut = file.clone();
    cut.pop();
    for (name, bytes, parquet) in [
        ("edges.parquet", &b"1 2\n"[..], true),
        ("EDGES.PARQUET", b"", true),
        ("edges", &file[..], true),
        ("edges.csv", b"PAR1PAR1", true),
        ("edges.csv", b"PAR1PAR", false),
        ("edges", &cut[..], false),
        ("edges.parquet.gz", &cut[..], false),
        ("parquet", b"1 2\n", false),
    ] {
        let found =
            everygraph_ingest::parquet::is_parquet(Path::new(name), &MemorySource::new(bytes));
        assert_eq!(found, parquet, "{name}");
    }
}

/// The source and the target of a table of `columns` that `asked` gives, or what is said when
/// there is none: the same from a text and from Parquet.
fn ends(columns: &[&str], asked: &TextOptions) -> Result<(String, String), String> {
    let of = |source: usize, target: usize| (columns[source].into(), columns[target].into());
    let row = ["1"].repeat(columns.len()).join(",");
    let text = format!("{}\n{row}\n", columns.join(","));
    let options = TextOptions {
        header: Header::Present,
        ..asked.clone()
    };
    let text = MemorySource::new(text.into_bytes());
    let of_text = TextReader::open_within(text, &options, &Memory::unlimited())
        .map(|r| of(r.layout().source, r.layout().target))
        .map_err(|e| e.to_string());

    let fields = columns.iter().map(|&name| {
        let bytes = asked.kind.iter().chain(&asked.extra).any(|n| n == name);
        let of_type = if bytes { "binary" } else { "int64" };
        format!("required {of_type} {name};")
    });
    let table = empty(&format!("message t {{ {} }}", fields.collect::<String>()));
    let options = ParquetOptions {
        source: asked.source.clone(),
        target: asked.target.clone(),
        weight: asked.weight.clone(),
        time: asked.time.clone(),
        kind: asked.kind.clone(),
        extra: asked.extra.clone(),
        ..ParquetOptions::default()
    };
    let of_table = ParquetReader::open(MemorySource::new(table), &options, &Memory::unlimited())
        .map(|r| of(r.layout().source, r.layout().target))
        .map_err(|e| e.to_string());
    assert_eq!(of_text, of_table, "{columns:?}, {asked:?}");
    of_text
}

/// The source and the target of a table when none, one or both are asked for, by name or by
/// position: a column that is not asked for is the other one of the pair that the names say,
/// else of the first two, and never the one that is. A weight and a time that are asked for,
/// wherever they are among the columns, change nothing.
#[test]
fn a_column_not_asked_for_is_not_the_one_asked_for() {
    let named = ["id", "source", "target"];
    let first = ["a", "b", "c"];
    let both = ["from", "to", "source", "target"];
    let same = "is asked for as the source and as the target";
    for (columns, source, target, found) in [
        (&named[..], None, None, Ok(("source", "target"))),
        (&named, Some("source"), None, Ok(("source", "target"))),
        (&named, None, Some("target"), Ok(("source", "target"))),
        (&named, Some("2"), None, Ok(("source", "target"))),
        (&named, None, Some("3"), Ok(("source", "target"))),
        (&named, Some("target"), None, Ok(("target", "source"))),
        (&named, None, Some("source"), Ok(("target", "source"))),
        (&named, Some("id"), None, Ok(("id", "target"))),
        (&named, None, Some("1"), Ok(("source", "id"))),
        (&named, Some("target"), Some("id"), Ok(("target", "id"))),
        (&named, Some("source"), Some("SOURCE"), Err("source")),
        (&named, Some("2"), Some("source"), Err("source")),
        (&first, None, None, Ok(("a", "b"))),
        (&first, Some("a"), None, Ok(("a", "b"))),
        (&first, Some("b"), None, Ok(("b", "a"))),
        (&first, Some("2"), None, Ok(("b", "a"))),
        (&first, Some("c"), None, Ok(("c", "b"))),
        (&first, None, Some("a"), Ok(("b", "a"))),
        (&first, None, Some("1"), Ok(("b", "a"))),
        (&first, None, Some("b"), Ok(("a", "b"))),
        (&first, None, Some("c"), Ok(("a", "c"))),
        (&first, Some("3"), Some("1"), Ok(("c", "a"))),
        (&first, Some("3"), Some("3"), Err("c")),
        (&["from", "x", "TO"], Some("TO"), None, Ok(("TO", "from"))),
        (&["a"], Some("a"), Some("1"), Err("a")),
        (&both, None, None, Ok(("from", "to"))),
        (&both, Some("source"), None, Ok(("source", "target"))),
        (&both, Some("4"), None, Ok(("target", "source"))),
        (&both, None, Some("target"), Ok(("source", "target"))),
        (&both, None, Some("source"), Ok(("target", "source"))),
        (&both, None, Some("to"), Ok(("from", "to"))),
        (&both, Some("to"), None, Ok(("to", "from"))),
    ] {
        let found = found
            .map(|(source, target)| (source.to_owned(), target.to_owned()))
            .map_err(|column| format!("{column} {same}"));
        let asked = |column: Option<&str>| column.map(str::to_owned);
        let options = TextOptions {
            source: asked(source),
            target: asked(target),
            ..TextOptions::default()
        };
        assert_eq!(ends(columns, &options), found);

        for weight in 0..=columns.len() {
            for time in 0..=columns.len() + 1 {
                let mut more = columns.to_vec();
                more.insert(weight, "w");
                more.insert(time, "t");
                // A position is that of the same column among more.
                let moved = |column: Option<&str>| {
                    let position = column?.parse::<usize>().ok();
                    let at = position.map(|p| more.iter().position(|c| *c == columns[p - 1]));
                    at.map_or(asked(column), |at| Some((at.unwrap() + 1).to_string()))
                };
                let options = TextOptions {
                    source: moved(source),
                    target: moved(target),
                    weight: asked(Some("w")),
                    time: asked(Some("t")),
                    ..TextOptions::default()
                };
                assert_eq!(ends(&more, &options), found, "{more:?}");
            }
        }
    }
}

/// A column asked for in another role, whichever it is, is an end only when it is asked for
/// as one too; a pair of names that lacks one of its two for that is none.
#[test]
fn a_column_of_another_role_is_no_end() {
    let some = |name: &str| Some(name.to_owned());
    type Role = fn(&mut TextOptions, String);
    let roles: [Role; 4] = [
        |o, name| o.weight = Some(name),
        |o, name| o.time = Some(name),
        |o, name| o.kind = Some(name),
        |o, name| o.extra.push(name),
    ];
    let left = "columns, and fewer than two are left for the source and the target";
    for role in roles {
        for (columns, other, source, found) in [
            (
                &["user", "time", "item"][..],
                "time",
                None,
                Ok(("user", "item")),
            ),
            (&["a", "b", "c"], "a", None, Ok(("b", "c"))),
            (&["a", "b", "c"], "a", Some("c"), Ok(("c", "b"))),
            (
                &["source", "target", "x"],
                "target",
                None,
                Ok(("source", "x")),
            ),
            (
                &["from", "to", "source", "target"],
                "to",
                None,
                Ok(("source", "target")),
            ),
            (
                &["from", "to", "source", "target"],
                "to",
                Some("from"),
                Ok(("from", "target")),
            ),
            (&["a", "b"], "b", None, Err(format!("it has 2 {left}"))),
            (&["a", "b", "c"], "b", Some("a"), Ok(("a", "c"))),
        ] {
            let mut options = TextOptions {
                source: source.map(str::to_owned),
                ..TextOptions::default()
            };
            role(&mut options, other.to_owned());
            let found = found.map(|(source, target)| (source.to_owned(), target.to_owned()));
            assert_eq!(ends(columns, &options), found, "{columns:?}, {options:?}");
        }
    }
    let options = TextOptions {
        source: some("a"),
        weight: some("a"),
        ..TextOptions::default()
    };
    let found = Ok(("a".to_owned(), "b".to_owned()));
    assert_eq!(ends(&["a", "b", "c"], &options), found);
}

/// A floating-point time, of 32 or of 64 bits, is the number that a text writes for it, a
/// whole one with all its digits, in each unit, and as many
/// of them lose a digit.
#[test]
fn a_time_of_a_float_is_the_one_of_its_text() {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    // Seconds of the years 1938 to 2033 with 0 to 7 decimals.
    let mut values: Vec<f64> = (0..20_000_u32)
        .map(|i| {
            let whole = i64::try_from(next() % 3_000_000_000).unwrap() - 1_000_000_000;
            format!("{whole}.{:07}", next() % 10_000_000)[..]
                .split_at_checked(whole.to_string().len() + 1 + (i % 8) as usize)
                .unwrap()
                .0
                .parse()
                .unwrap()
        })
        .collect();
    values.extend([0.0, -0.0, 0.1, 1e-9, -1e-300, 1e15, 9e12, 1.5, 1e-7]);
    // Whole numbers above 2^53, whose shortest decimal is another number.
    values.extend([
        9_007_199_254_740_994.0,
        1_764_547_200_123_456_768.0,
        -7.3e17,
    ]);
    // Of 32 bits, those, 0.0, 0.1, … 99.9, and whole numbers above 2^24.
    let singles: Vec<f32> = (0..1000_u16)
        .map(|tenths| f32::from(tenths) / 10.0)
        .chain([1_764_547_328.0, 16_777_218.0, -33_554_436.0])
        .chain(values.iter().map(|v| v.to_string().parse::<f32>().unwrap()))
        .collect();
    let table = |of_type: &str, times: Values, rows: usize| {
        let schema = format!(
            "message t {{ required int64 src; required int64 dst; required {of_type} t; }}"
        );
        let ids = || Values::Int64(vec![1; rows]);
        columns(&schema, &[ids(), ids(), times])
    };
    // A whole number is written with all its digits, as it is.
    let csv = |exact: f64, shortest: String| match exact.fract() == 0.0 {
        true => format!("1,1,{exact:.0}\n"),
        false => format!("1,1,{shortest}\n"),
    };
    for (table, csv) in [
        (
            table("float", Values::Float(singles.clone()), singles.len()),
            singles
                .iter()
                .map(|&v| csv(v.into(), v.to_string()))
                .collect(),
        ),
        (
            table("double", Values::Double(values.clone()), values.len()),
            values
                .iter()
                .map(|&v| csv(v, v.to_string()))
                .collect::<String>(),
        ),
    ] {
        for unit in [
            TimeUnit::Seconds,
            TimeUnit::Milliseconds,
            TimeUnit::Microseconds,
            TimeUnit::Nanoseconds,
        ] {
            let options = ParquetOptions {
                time: Some("t".into()),
                time_unit: Some(unit),
                on_invalid: OnInvalid::Skip,
                ..ParquetOptions::default()
            };
            let (of_table, summary) = read(table.clone(), &options, 1000).unwrap();
            let options = TextOptions {
                time: Some("3".into()),
                time_unit: Some(unit),
                on_invalid: OnInvalid::Skip,
                ..TextOptions::default()
            };
            let source = MemorySource::new(csv.as_bytes());
            let reader = TextReader::open_within(source, &options, &Memory::unlimited()).unwrap();
            let of_text = reader.read(|batch| batch.time.unwrap()).unwrap();
            let times: Vec<i64> = of_table.iter().map(|row| row.time.unwrap()).collect();
            assert!(times == of_text.batches.concat(), "{unit:?}");
            let truncated = of_text.summary.remarks.truncated_times;
            assert_eq!(summary.truncated_times, truncated, "{unit:?}");
            assert!(truncated > 0, "{unit:?}");
        }
    }
}

/// An empty identifier is no node, as in a text: its row is invalid.
#[test]
fn an_empty_identifier_makes_its_row_invalid() {
    let text = |values: &[&str]| Some(values.iter().map(|v| Some(v.as_bytes().to_vec())).collect());
    let table = Table {
        ids: TableIds::Strings(
            text(&["a", "", "b"]).unwrap(),
            text(&["b", "a", ""]).unwrap(),
        ),
        weight: None,
        time: None,
        kind: text(&["", "", ""]),
        optional: false,
    };
    let (rows, summary) = read(table.write(&Writing::default()), &options_for(&table), 2).unwrap();
    assert_eq!((rows.len(), summary.invalid_rows), (1, 2));
    let said: Vec<String> = summary.problems.iter().map(ToString::to_string).collect();
    assert_eq!(said, ["src is empty", "dst is empty"]);
}

/// A weight of an integer column reads as its nearest float, and is counted when it is
/// another number; a time of each type reads as that type says: a timestamp in microseconds
/// or nanoseconds, an `INT96` as its Julian day and nanoseconds, a number as it is or in the
/// unit asked. One that does not fit is a problem of its row, one that loses a digit is
/// counted, and a unit that a type does not take, or lacks, is refused.
#[test]
fn each_number_type_reads_as_a_weight_or_a_time() {
    const DAY: i64 = 86_400_000_000;
    // The Julian day of 1970-01-01.
    const EPOCH: u32 = 2_440_588;
    let schema = "message t {
        required int64 src; required int64 dst; required int64 wi;
        required int32 wu (INTEGER(32,false)); required double tf; required int96 t96;
        required int64 tms (TIMESTAMP(MILLIS,true)); required int64 tns (TIMESTAMP(NANOS,true));
        required int32 tu (INTEGER(32,false));
        required int64 wb; required int64 tb (INTEGER(64,false));
    }";
    let bytes = columns(
        schema,
        &[
            Values::Int64(vec![1, 2]),
            Values::Int64(vec![2, 3]),
            Values::Int64(vec![-3, 7]),
            Values::Int32(vec![u32::MAX.cast_signed(), 1]),
            Values::Double(vec![-1.5, 1e30]),
            Values::Int96(vec![[1500, 0, EPOCH + 1], [0, 0, EPOCH - 1]]),
            Values::Int64(vec![1, -2]),
            Values::Int64(vec![1999, -1999]),
            Values::Int32(vec![u32::MAX.cast_signed(), 0]),
            Values::Int64(vec![(1 << 53) + 1, -(1 << 53)]),
            Values::Int64(vec![-1, 5]),
        ],
    );
    let open = |weight: &str, time: &str, unit| {
        let options = ParquetOptions {
            weight: Some(weight.to_owned()),
            time: Some(time.to_owned()),
            time_unit: unit,
            on_invalid: OnInvalid::Skip,
            ..ParquetOptions::default()
        };
        ParquetReader::open(
            MemorySource::new(bytes.clone()),
            &options,
            &Memory::unlimited(),
        )
    };
    let read = |weight: &str, time: &str, unit| {
        let reader = open(weight, time, unit).unwrap();
        let out = reader
            .read(&Memory::unlimited(), |b| {
                (b.weight.clone().unwrap(), b.time.clone().unwrap())
            })
            .unwrap();
        let (weights, times): (Vec<_>, Vec<_>) = out.batches.into_iter().unzip();
        let problems: Vec<ProblemKind> = out.summary.problems.iter().map(|p| p.kind).collect();
        let times = (times.concat(), reader.layout().times.unwrap());
        let counts = (out.summary.rounded_weights, out.summary.truncated_times);
        (weights.concat(), times, problems, counts)
    };
    use TimeUnit::{Microseconds, Milliseconds, Nanoseconds, Seconds};
    let far = vec![ProblemKind::TimeOutOfRange];
    let both = [-3.0, 7.0];
    for (time, unit, times, read_as, problems) in [
        ("tms", None, vec![1000, -2000], Times::Dates, vec![]),
        (
            "tns",
            None,
            vec![1999, -1999],
            Times::Since1970(Nanoseconds),
            vec![],
        ),
        ("t96", None, vec![DAY + 1, -DAY], Times::Dates, vec![]),
        (
            "tf",
            Some(Seconds),
            vec![-1_500_000],
            Times::Since1970(Seconds),
            far.clone(),
        ),
        (
            "tf",
            Some(Milliseconds),
            vec![-1500],
            Times::Since1970(Milliseconds),
            far.clone(),
        ),
        (
            "tf",
            Some(Microseconds),
            vec![-1],
            Times::Since1970(Microseconds),
            far,
        ),
        (
            "tu",
            Some(Milliseconds),
            vec![4_294_967_295_000, 0],
            Times::Since1970(Milliseconds),
            vec![],
        ),
        ("tu", None, vec![4_294_967_295, 0], Times::Numbers, vec![]),
        (
            "wb",
            None,
            vec![(1 << 53) + 1, -(1 << 53)],
            Times::Numbers,
            vec![],
        ),
    ] {
        let weights = both[..times.len()].to_vec();
        // The `INT96` of 1,500 ns, and -1.5 where nothing after the point is kept.
        let truncated = time == "t96" || time == "tf" && unit == Some(Microseconds);
        let counts = (0, u64::from(truncated));
        assert_eq!(
            read("wi", time, unit),
            (weights, (times, read_as), problems, counts),
            "{time} {unit:?}"
        );
    }
    // A number that an `i64` does not hold, and an integer that a float does not hold.
    let (weights, times, problems, rounded) = read("wb", "tb", None);
    assert_eq!(
        (weights, times.0),
        (vec![-9_007_199_254_740_992.0], vec![5])
    );
    assert_eq!((problems, rounded), (vec![ProblemKind::OutsideI64], (0, 0)));
    let (weights, _, _, rounded) = read("wb", "tu", None);
    let nearest = 9_007_199_254_740_992.0;
    assert_eq!((weights, rounded), (vec![nearest, -nearest], (1, 0)));
    assert_eq!(read("wu", "tu", None).0, [4_294_967_295.0, 1.0]);
    // A type of times has its unit, and a number with a fraction needs one.
    for (time, unit, said) in [
        (
            "tms",
            Some(Milliseconds),
            "tms has dates, which take no unit",
        ),
        ("tf", None, "tf has numbers with a fraction, and no unit"),
    ] {
        assert_eq!(open("wi", time, unit).unwrap_err().to_string(), said);
    }
}
