// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Parquet reader: tables written by arrow-rs's writer with every
//! option drawn, read back as the table holds them and as the text reader reads the
//! same table written as CSV; files of three
//! production writers (`tests/parquet/`); files whose headers declare sizes their bytes
//! do not justify, or counts that do not agree; columns of few bytes and many rows; a file
//! rewritten while it is read; and a source whose every read fails in turn.

#![forbid(unsafe_code)]

use crate::support;

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use everygraph_core::{Budget, Memory, MemorySource, Pages, Rounding, par, widen};
use everygraph_ingest::hooks::{self, ParquetTuning};
use everygraph_ingest::ids::{self, Keys};
use everygraph_ingest::parquet::{
    Files, ParquetError, ParquetOptions, ParquetTable, ProblemKind, Summary,
};
use everygraph_ingest::table::{EdgeTable as _, Edges};
use everygraph_ingest::text::{
    Batch, Claim, Header, IdType, Ids, Layout, NameTwice, OnInvalid, Question, Reading, TextError,
    TextOptions, TextReader, TimeUnit, Times,
};
use everygraph_io::faults::{FaultPlan, Faulty};
use everygraph_oracle::rng::SplitMix64;
use parquet::basic::{Compression, LogicalType, Type as PhysicalType};
use proptest::prelude::*;
use support::parquet::{
    Crafted, Ids as TableIds, InMemory, Table, TimeType, Values, Writing, columns, declaring,
    delta_run, empty, empty_of, gzip, in_groups, integers, read_blocks, uuid_text, wide,
    wrapping_lengths,
};

/// One row as the tests compare it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) source: Key,
    pub(crate) target: Key,
    pub(crate) weight: Option<u64>,
    pub(crate) time: Option<i64>,
    pub(crate) types: Option<[Vec<u8>; 2]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Int(u64),
    Signed(i64),
    Bytes(Vec<u8>),
}

pub(crate) fn rows_of(batch: &Batch) -> Vec<Row> {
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
            types: (batch.types.as_ref())
                .map(|types| types.each_ref().map(|names| names.get(i).unwrap().to_vec())),
        })
        .collect()
}

/// The rows of a batch of a table.
fn rows_of_edges(edges: &Edges<'_>) -> Vec<Row> {
    let key = |keys: Keys<'_>, i: usize| match keys.key(i) {
        ids::Key::UInt(v) => Key::Int(v),
        ids::Key::Int(v) => Key::Signed(v),
        ids::Key::Bytes(v) => Key::Bytes(v.to_vec()),
    };
    (0..edges.len())
        .map(|i| Row {
            source: key(edges.source, i),
            target: key(edges.target, i),
            weight: edges.weight.map(|w| w[i].to_bits()),
            time: edges.time.map(|t| t[i]),
            types: (edges.types).map(|types| {
                types.map(|names| match key(names, i) {
                    Key::Bytes(name) => name,
                    other => panic!("no type of node is {other:?}"),
                })
            }),
        })
        .collect()
}

pub(crate) fn options_for(table: &Table) -> ParquetOptions {
    ParquetOptions {
        weight: table.weight.as_ref().map(|_| "w".to_owned()),
        time: table.time.as_ref().map(|_| "t".to_owned()),
        time_unit: matches!(table.time, Some((TimeType::Seconds, _))).then_some(TimeUnit::Seconds),
        types: table.types.as_ref().map(|_| ["k", "l"].map(str::to_owned)),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    }
}

/// The rows of every block of `table`, in their order.
pub(crate) fn rows_of_blocks<F: Files>(
    table: &ParquetTable<F>,
) -> Result<(Vec<Row>, Summary), ParquetError> {
    let mut rows = vec![Vec::new(); table.blocks().unwrap()];
    let summary = read_blocks(table, &Memory::unlimited(), |block, edges| {
        rows[block].extend(rows_of_edges(edges));
    })?;
    Ok((rows.concat(), summary))
}

/// Reads `bytes` with `options`, `step` rows at a time, in blocks of pages of `block` bytes: no
/// batch holds more rows than a step.
fn read(
    bytes: Vec<u8>,
    options: &ParquetOptions,
    (step, block): (usize, u64),
) -> Result<(Vec<Row>, Summary), ParquetError> {
    let files = vec![MemorySource::new(bytes)];
    let table = hooks::open_parquet_tuned(
        files,
        options,
        ParquetTuning { step, block },
        &Memory::unlimited(),
    )?;
    assert_eq!(table.block_sizes().batch_rows, widen(step));
    let mut most = 0;
    let whole = read_blocks(&table, &Memory::unlimited(), |_, edges| {
        most = most.max(edges.len());
    });
    assert!(most <= step, "{most} rows in a step of {step}");
    match whole.and_then(|_| rows_of_blocks(&table)) {
        Err(ParquetError::InvalidRows(summary))
            if options.on_invalid == OnInvalid::Skip && summary.rows == 0 =>
        {
            Ok((Vec::new(), *summary))
        }
        found => found,
    }
}

/// The names of the types in the tables.
const TYPES: [&[u8]; 5] = [b"user", b"film", b"actor", "\u{e9}cole".as_bytes(), b"x y"];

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
            TableIds::Uuids(s, d) => {
                let key = |v: Option<u128>| v.map(|v| Key::Bytes(uuid_text(v).into_bytes()));
                key(s[i]).zip(key(d[i]))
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
        let types = table.types.as_ref().map(|types| {
            let names = types.each_ref().map(|names| names[i].clone());
            let [source, target] = names.map(|name| name.filter(|name| TYPES.contains(&&name[..])));
            Some([source?, target?])
        });
        let row = ids.and_then(|(source, target)| {
            Some(Row {
                source,
                target,
                weight: weight.map_or(Some(None), |w| w.map(Some))?,
                time: time.map_or(Some(None), |t| t.map(Some))?,
                types: types.map_or(Some(None), |types| types.map(Some))?,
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
        ("k,l", table.types.is_some()),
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
            TableIds::Uuids(s, d) => {
                fields.push(opt(s[i].map(uuid_text)));
                fields.push(opt(d[i].map(uuid_text)));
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
        for names in table.types.iter().flatten() {
            fields.push(names[i].clone().unwrap_or_default());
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
        types: table.types.as_ref().map(|_| ["k", "l"].map(str::to_owned)),
        ids: match table.ids {
            TableIds::Strings(..) => IdType::String,
            // The type of a text without a row is not that of its column.
            TableIds::Uuids(..) if expected(table).0.is_empty() => IdType::String,
            TableIds::Uuids(..) => IdType::Auto,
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
/// valid for a table of edges, or none is.
fn text_rows(table: &Table) -> Option<(Vec<Row>, Summary)> {
    let source = MemorySource::new(csv(table));
    let reader = match TextReader::open_within(source, &text_options(table), &Memory::unlimited()) {
        Err(TextError::NotATable { .. }) => return None,
        opened => opened.unwrap(),
    };
    let out = match reader.read(|b| rows_of(&b)) {
        Err(TextError::InvalidRows(rows)) if rows.rows == 0 => return None,
        out => out.unwrap(),
    };
    let s = out.summary;
    Some((
        out.batches.concat(),
        Summary {
            rows: s.rows,
            node_rows: 0,
            invalid_rows: s.invalid_rows,
            rounded_weights: s.remarks.rounded_weights,
            truncated_times: s.remarks.truncated_times,
            not_utf8: s.remarks.not_utf8,
            ..Summary::default()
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
        0..4_u8,
        any::<bool>(),
        0..6_u8,
        any::<bool>(),
    )
        .prop_flat_map(|(n, nullable, ids, weight, time, types_given)| {
            let o = nullable;
            let text = || proptest::collection::vec(b'a'..=b'z', 0..6);
            let ids = match ids {
                0 => proptest::collection::vec((optional_i64(o, 40), optional_i64(o, 40)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::Int64(s, d)
                    })
                    .boxed(),
                1 => proptest::collection::vec((optional_u32(o), optional_u32(o)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::UInt32(s, d)
                    })
                    .boxed(),
                2 => proptest::collection::vec((optional_uuid(o), optional_uuid(o)), n)
                    .prop_map(|v| {
                        let (s, d) = v.into_iter().unzip();
                        TableIds::Uuids(s, d)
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
            // One name in 16 is that of no type.
            let name = (0..16_usize).prop_map(|at| {
                let name = TYPES.get(at % 5).copied().filter(|_| at < 15);
                name.unwrap_or(b"a:b").to_vec()
            });
            let types = proptest::collection::vec(optional(name, o), 2 * n);
            (ids, weights, times, types).prop_map(move |(ids, w, t, mut k)| Table {
                ids,
                weight: weight.then_some(w),
                time: (time < 5).then_some((ty, t)),
                types: types_given.then(|| {
                    let l = k.split_off(n);
                    [k, l]
                }),
                optional: nullable,
            })
        })
}

fn optional_i64(nulls: bool, limit: i64) -> impl Strategy<Value = Option<i64>> {
    optional(-limit / 8..limit, nulls)
}

/// Small numbers, and those that are negative where 32 bits are read as signed.
fn optional_u32(nulls: bool) -> impl Strategy<Value = Option<u32>> {
    optional(prop_oneof![0..50_u32, u32::MAX - 9..=u32::MAX], nulls)
}

/// A few, with zeros at either end.
fn optional_uuid(nulls: bool) -> impl Strategy<Value = Option<u128>> {
    optional(
        (0..12_u128).prop_map(|n| n * 0x0123_4567_89AB_CDEF_0123_4500),
        nulls,
    )
}

pub(crate) fn writing() -> impl Strategy<Value = Writing> {
    (
        0..4_u8,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        1..40_usize,
        1..200_usize,
        // The pages of two columns end at other rows where their bytes do.
        prop_oneof![Just(1_usize << 20), 1..300_usize],
    )
        .prop_map(
            |(codec, v2, dictionary, delta, split, rows_per_page, rows_per_group, page_bytes)| {
                Writing {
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
                    page_bytes,
                    ..Writing::default()
                }
            },
        )
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// Any table, written any way the writer allows, reads back as the table holds it,
    /// at any step, cut into blocks of any size, and as the text reader reads the same table as
    /// CSV.
    #[test]
    fn tables_read_back_as_written(
        table in table(),
        writing in writing(),
        tuning in (1..70_usize, 0..2_000_u64),
    ) {
        let bytes = table.write(&writing);
        let (rows, summary) = read(bytes, &options_for(&table), tuning).unwrap();
        let (want, invalid) = expected(&table);
        prop_assert_eq!(&rows, &want);
        prop_assert_eq!(summary.rows, widen(want.len()));
        prop_assert_eq!(summary.invalid_rows, invalid);
        if let Some((text, text_summary)) = text_rows(&table) {
            prop_assert_eq!(rows, text);
            prop_assert_eq!(summary.invalid_rows, text_summary.invalid_rows);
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
            types: None,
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
        for tuning in [(7, 0), (7, 1 << 12), (1 << 15, 4 << 20)] {
            let (rows, summary) =
                read(bytes.clone(), &options, tuning).unwrap_or_else(|e| panic!("{name}: {e}"));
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

fn open(bytes: Vec<u8>) -> Result<ParquetTable<InMemory>, ParquetError> {
    support::parquet::open(bytes, &ParquetOptions::default())
}

fn read_all<F: Files>(table: &ParquetTable<F>) -> Result<u64, ParquetError> {
    Ok(read_blocks(table, &Memory::unlimited(), |_, _| {})?.rows)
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

fn is_invalid(result: Result<impl std::fmt::Debug, ParquetError>) -> bool {
    matches!(result, Err(ParquetError::InvalidInput(_)))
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
    // A page of version 2 with a value in each row, which says that so many are null.
    for nulls in [0, 1] {
        let declared = Crafted {
            nulls: Some(nulls),
            ..file.clone()
        };
        let read = read_all(&open(declared.bytes()).unwrap());
        assert_eq!(is_invalid(read), nulls > 0, "{nulls} nulls");
    }
    let dictionary = Crafted {
        dictionary: Some((vec![0; 16], i32::MAX)),
        ..file.clone()
    };
    assert!(is_invalid(open(dictionary.bytes())));
    // The position after the last of a dictionary: a run of 100 of it, in 2 bits.
    for (code, valid) in [(1, true), (2, false)] {
        let page = vec![2, 0xc8, 1, code];
        let file = Crafted {
            declared_uncompressed: 4,
            declared_compressed: 4,
            page,
            dictionary: Some((vec![0; 16], 2)),
            ..file.clone()
        };
        let read = read_all(&open(file.bytes()).unwrap());
        assert_eq!(is_invalid(read), !valid, "position {code}");
    }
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
}

/// A page header of any size is read, and is not held: a budget far below the statistics in it
/// opens the file. The source of truth is the values that were written. One that has no end stops
/// at that of its column chunk, and the file is refused: fields that no reader knows one after the
/// other, or a length of more bytes than are left. It kills a header that is held whole, and one
/// that may go on past its chunk.
#[test]
fn a_long_page_header_is_not_held() {
    let file = Crafted {
        header_padding: 17 << 20,
        ..Crafted::of(&(0..100).collect::<Vec<i64>>())
    };
    let open = |bytes| {
        let memory = Memory::from(Arc::new(Budget::new(256 << 10)));
        let files = vec![MemorySource::new(bytes)];
        ParquetTable::open(files, &ParquetOptions::default(), &memory)
    };
    let table = open(file.bytes()).unwrap();
    assert_eq!(read_all(&table).unwrap(), 100);
    // Field 16, a true, again and again; and text of 2^63 - 1 bytes.
    let text = [&[8, 32][..], &[0xff; 8], &[0x7f]].concat();
    for no_end in [&[1, 32][..], &text] {
        let mut bytes = file.bytes();
        let columns = 4..bytes.len() - 1_000;
        for bytes in bytes[columns].chunks_mut(no_end.len()) {
            bytes.copy_from_slice(&no_end[..bytes.len()]);
        }
        let error = open(bytes).unwrap_err();
        assert!(matches!(error, ParquetError::InvalidInput(_)), "{error:?}");
        assert!(
            error.to_string().contains("past its column chunk"),
            "{error}"
        );
    }
}

/// The rows that the footer declares are those of its row groups, and both are there: a file
/// that lost a row group gives no graph of the others.
#[test]
fn a_footer_whose_counts_do_not_agree_is_refused() {
    let file = Crafted::of(&(0..100).collect::<Vec<i64>>());
    let of_rows = |footer_rows| Crafted {
        footer_rows,
        ..file.clone()
    };
    let no_group = Crafted {
        groups: 0,
        footer_rows: |_| Some(100),
        ..file.clone()
    };
    let no_list = Crafted {
        group_list: false,
        ..no_group.clone()
    };
    for (file, said) in [
        (
            of_rows(|rows| Some(2 * rows)),
            "the footer declares 200 rows and its row groups have 100",
        ),
        (
            of_rows(|rows| Some(rows - 1)),
            "the footer declares 99 rows and its row groups have 100",
        ),
        (
            of_rows(|_| Some(-1)),
            "the footer has a negative number of rows",
        ),
        (of_rows(|_| None), "the footer has no number of rows"),
        (
            no_group,
            "the footer declares 100 rows and its row groups have 0",
        ),
        (no_list, "the footer has no list of row groups"),
    ] {
        let error = open(file.bytes()).unwrap_err();
        assert!(error.to_string().contains(said), "{error}");
        assert!(matches!(error, ParquetError::InvalidInput(_)), "{error:?}");
    }
}

/// A few bytes may stand for any number of rows, and are read: 2^21 rows of one value in a run,
/// and text that begins as the one before, each value a byte longer, `n²/2` bytes from `n`. A
/// block of them holds what its headers say, and has no more batches than it says.
#[test]
fn a_page_of_few_bytes_and_many_values_is_read() {
    let rows = 1 << 21;
    let reader = open(Crafted::constant(7, rows).bytes()).unwrap();
    assert_eq!(read_all(&reader).unwrap(), 1 << 21);

    let n = 20_000;
    let mut page = delta_run(0, 1, n, 0);
    page.extend(delta_run(1, 0, n, 0));
    page.extend(vec![b'a'; n as usize]);
    let growing = open(Crafted::strings(page, n, 7).bytes()).unwrap();
    let sizes = growing.block_sizes();
    assert!(sizes.memory < 4 << 20);
    let (mut batches, mut row) = (0, 0);
    let read = read_blocks(&growing, &Memory::unlimited(), |_, edges| {
        batches += 1;
        for at in 0..edges.len() {
            row += 1;
            assert!(matches!(edges.source.key(at), ids::Key::Bytes(v) if v.len() == row));
        }
    });
    assert_eq!(read.unwrap().rows, u64::from(n));
    // 200 MB in steps of 1 MiB.
    assert!(batches > 150, "{batches} batches");
    let most = 1 + sizes.batches;
    assert!(batches <= most, "{batches} batches, of {most}");
}

/// Lengths are 32-bit integers whose sums wrap: those that add up to the bytes left only as
/// 64-bit integers whose sum wraps are refused, in a release build as with overflow checks.
#[test]
fn lengths_that_add_up_only_when_their_sum_wraps_are_refused() {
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
        Err(ParquetError::WrongType { .. })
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
    for (encoding, most) in [(0, 3 << 20), (9, 5 << 20)] {
        let file = Crafted {
            encoding: Some(encoding),
            ..file.clone()
        };
        let table = open(file.bytes()).unwrap();
        // Two columns of it.
        let memory = table.block_sizes().memory;
        assert!(((2 << 20)..most).contains(&memory), "{memory}");
        assert_eq!(read_all(&table).unwrap(), 1);
    }
}

/// The opening of a table is refused twice at the most: for the length of a footer, and then for
/// all that the counts of the footers say. So it is for a file of many columns, at the top of its
/// schema or in one of them, or of long names; of a column in many groups, one inside the other; of
/// many row groups, of the two columns that are read and of more, whose footer takes more than the
/// walk over its pages; of many blocks, in one row group and in many; of long page headers; and of
/// a footer that declares more than its bytes hold. So it is for a folder of files, with a table of
/// nodes and without, whose lists the table keeps, with the names of the first; and for long names
/// in every row group. The source of truth is the table, opened in the budget that was named; on
/// one thread, a twentieth less refuses it. It kills an opening that is refused for one of its
/// lists after the other, for one of its files after the other, or before it has read how large its
/// row groups are, and a count without the schema, the names, the chunks, the walk over their pages
/// or the blocks, or with what is not kept: the columns inside others, the headers, and the pages
/// of a size that no codec makes of the bytes of the file.
#[test]
fn a_table_opens_in_the_budget_that_its_second_refusal_names() {
    let table = |rows: i64, more: bool| {
        let ids = |of: i64| (0..rows).map(|row| Some(row * of)).collect::<Vec<_>>();
        let names = |of| {
            let name = |id: Option<i64>| id.map(|id| format!("{id:064}").into_bytes());
            ids(of).into_iter().map(name).collect::<Vec<_>>()
        };
        Table {
            ids: if more {
                TableIds::Strings(names(1), names(7))
            } else {
                TableIds::Int64(ids(1), ids(7))
            },
            weight: more.then(|| vec![Some(0.5); names(1).len()]),
            time: more.then(|| (TimeType::Seconds, ids(1))),
            types: more.then(|| [names(1), names(7)]),
            optional: false,
        }
    };
    let one = Writing {
        rows_per_group: 1,
        ..Writing::default()
    };
    let pages = Writing {
        rows_per_page: 30,
        ..Writing::default()
    };
    let two_blocks = Writing {
        rows_per_group: 150,
        ..pages
    };
    let tuning = |block| ParquetTuning {
        step: 1 << 15,
        block,
    };
    let nested: String = (0..30_000)
        .map(|i| format!("required int32 c{i}; "))
        .collect();
    let one_row: Vec<_> = (0..30_002).map(|i| Values::Int32(vec![i])).collect();
    let ends = "required int32 src; required int32 dst;";
    let nested = columns(
        &format!("message m {{ required group g {{ {nested} }} {ends} }}"),
        &one_row,
    );
    let long_names = wide(1_000, &"c".repeat(1_000));
    let [source, target] = ["s", "t"].map(|name| name.repeat(1_000));
    let long_in_groups = in_groups(
        &format!("message m {{ required int32 {source}; required int32 {target}; }}"),
        &[Values::Int32(vec![1]), Values::Int32(vec![2])],
        2_000,
    );
    let deep = Crafted {
        columns: 3,
        levels: 100_000,
        ..Crafted::of(&[1, 2, 3])
    };
    let headers = Crafted {
        header_padding: 600 << 10,
        ..Crafted::of(&[1, 2, 3])
    };
    let groups = table(20_000, false).write(&one);
    let group = table(10_000, false).write(&one);
    let folder = || vec![group.clone(); 6];
    for (name, files, node_files, block, exact) in [
        ("a schema", vec![wide(30_000, "c")], 0, 4 << 20, true),
        ("a schema of one column", vec![nested], 0, 4 << 20, true),
        (
            "a column in many groups",
            vec![deep.bytes()],
            0,
            4 << 20,
            true,
        ),
        ("long names", vec![long_names.clone()], 0, 4 << 20, true),
        (
            "a folder of long names",
            vec![long_names; 4],
            0,
            4 << 20,
            true,
        ),
        (
            "long names in row groups",
            vec![long_in_groups],
            0,
            4 << 20,
            true,
        ),
        (
            "long page headers",
            vec![headers.bytes(); 4],
            0,
            4 << 20,
            true,
        ),
        ("row groups", vec![groups.clone()], 0, 4 << 20, true),
        (
            "row groups of 2^60 bytes each, as they say",
            vec![declaring(groups, 1 << 60)],
            0,
            4 << 20,
            true,
        ),
        (
            "columns",
            vec![table(10_000, true).write(&one)],
            0,
            4 << 20,
            true,
        ),
        (
            "blocks",
            vec![table(270_000, false).write(&pages)],
            0,
            2_160,
            false,
        ),
        (
            "row groups of two blocks",
            vec![table(270_000, false).write(&two_blocks)],
            0,
            2_160,
            false,
        ),
        ("a folder", folder(), 0, 4 << 20, true),
        ("a folder and its nodes", folder(), 2, 4 << 20, true),
    ] {
        let tuning = tuning(block);
        let files: Vec<_> = files.into_iter().map(MemorySource::new).collect();
        let options = ParquetOptions {
            node_files,
            node_id: (node_files > 0).then(|| "src".to_owned()),
            ..ParquetOptions::default()
        };
        for threads in [1, 4] {
            let opened = |budget| {
                let memory = Memory::from(Arc::new(Budget::new(budget)));
                let open = || hooks::open_parquet_tuned(files.clone(), &options, tuning, &memory);
                match par::with_threads(NonZeroUsize::new(threads).unwrap(), open).unwrap() {
                    Err(ParquetError::Budget(e)) => Some(budget - e.available + e.needed),
                    table => table.map(|_| None).unwrap(),
                }
            };
            let (mut budget, mut tries) = (1, 0);
            while let Some(named) = opened(budget) {
                tries += 1;
                assert!(tries < 3 && budget < named, "{name}, {threads}: {named} B");
                budget = named;
            }
            // A refusal counts 64 KiB for small lists.
            let less = opened((budget - budget / 20).saturating_sub(64 << 10));
            assert!(
                less.is_some() || !exact || threads > 1,
                "{name}: {budget} B"
            );
        }
    }
}

/// A name of a page or more is counted as whole pages, of the size that the system has, as
/// `everygraph_io::Heap` holds it; and a smaller one as a block of glibc, of a multiple of 16 bytes
/// with 8 of its own, 32 at the least. The source of truth is those two rules, for names of 17,000
/// bytes and of 2, and pages of 4, 16 and 64 KiB. It kills a page of one size on every system, and
/// a short name that is counted for its letters.
#[test]
fn a_name_is_counted_for_the_block_that_it_takes() {
    let [long, short] = [16_999, 1].map(|n| MemorySource::new(wide(10, &"c".repeat(n))));
    const fn pages<const PAGE: u64>() -> Rounding {
        Rounding {
            from: 128 << 10,
            page: PAGE,
        }
    }
    let kept = |file: &MemorySource<Vec<u8>>, rounding: fn() -> Rounding| {
        let budget = Budget::unlimited().with_pages(Pages::HEAP.with_rounding(rounding));
        let memory = Memory::from(Arc::new(budget));
        let table = ParquetTable::open(vec![file.clone()], &ParquetOptions::default(), &memory);
        table.unwrap().holds().header
    };
    let bytes = kept(&long, || Rounding::NONE);
    let more = |rounding| kept(&long, rounding) - bytes;
    assert_eq!(more(pages::<{ 4 << 10 }>), 10 * ((20 << 10) - 17_000));
    assert_eq!(more(pages::<{ 16 << 10 }>), 10 * ((32 << 10) - 17_000));
    assert_eq!(more(pages::<{ 64 << 10 }>), 10 * 8);
    let letters = kept(&short, || Rounding::NONE);
    assert_eq!(kept(&short, pages::<{ 4 << 10 }>) - letters, 10 * (32 - 2));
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
    let table = ParquetTable::open(vec![source], &options, &Memory::unlimited()).unwrap();
    swapped.store(true, Ordering::Relaxed);
    let result = read_all(&table);
    assert!(matches!(result, Err(ParquetError::Changed)), "{result:?}");

    // Of two files, the one that changed is named.
    let sources =
        [&rewritten, &file].map(|then| support::Changing::new(file.bytes(), then.bytes()));
    let swapped = Arc::clone(&sources[0].switched);
    let table = ParquetTable::open(Vec::from(sources), &options, &Memory::unlimited()).unwrap();
    swapped.store(true, Ordering::Relaxed);
    match read_all(&table).unwrap_err() {
        ParquetError::InFile { file, cause } => {
            assert_eq!(file, "file 1");
            assert!(matches!(*cause, ParquetError::Changed), "{cause:?}");
        }
        error => panic!("{error:?}"),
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
        types: Some([1, 7].map(|end| {
            let name = |i: usize| Some(TYPES[i * end % TYPES.len()].to_vec());
            (0..300).map(name).collect()
        })),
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
        let table = ParquetTable::open(vec![source], &options, &Memory::unlimited())?;
        read_all(&table)
    };
    assert_eq!(run(FaultPlan::NONE).unwrap(), 300);
    let ops = reader_ops(&bytes, &options);
    assert!(ops > 10);
    for k in 0..ops {
        for short_read in [false, true] {
            match run(FaultPlan {
                short_read,
                ..FaultPlan::at(k)
            }) {
                Err(ParquetError::Read(_)) => {}
                // A block shorter than when the file was opened.
                Err(ParquetError::Changed) if short_read => {}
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
    let shared = vec![Shared(std::sync::Arc::clone(&source))];
    let table = ParquetTable::open(shared, options, &Memory::unlimited()).unwrap();
    read_all(&table).unwrap();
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
        (ids("l", "dst"), "l is a list, which cannot be a source"),
        (
            ids("src", "n"),
            "n is a nested column, which cannot be a target",
        ),
        (ids("w", "dst"), "w is DOUBLE, which cannot be a source"),
        (
            ids("j", "s"),
            "j is BYTE_ARRAY (with a logical type), which cannot be a source",
        ),
        (
            ids("src", "s"),
            "src is INT64 and s is BYTE_ARRAY (string), and identifiers have one type",
        ),
        (
            ParquetOptions {
                weight: name("s"),
                ..ParquetOptions::default()
            },
            "s is BYTE_ARRAY (string), which cannot be a weight",
        ),
        (
            ParquetOptions {
                time: name("b"),
                ..ParquetOptions::default()
            },
            "b is BOOLEAN, which cannot be a time",
        ),
        (
            ParquetOptions {
                time: name("l"),
                ..ParquetOptions::default()
            },
            "l is a list, which cannot be a time",
        ),
    ] {
        let error = support::parquet::open(bytes.clone(), &options).unwrap_err();
        assert_eq!(error.to_string(), said, "{options:?}");
    }
}

/// A column of the first file, asked for by its name or its position or by no one, is in the other
/// files where their own order puts it: the source of truth is the value of each cell, which says its
/// column. It has the same name there, or that name in another case where no other column has it so, and
/// a file without it is refused. A name that is blank, or that two columns of the first file have, does
/// not say the column in another file: it is then at the same position in each, under the same name. It
/// fails when a position is read as that position in every file, which gives the edges of a file with
/// another order the wrong way round, and when the only column of a name is taken for one of the two that
/// the first file has.
#[test]
fn a_column_of_the_first_file_is_the_same_one_in_each_of_the_others() {
    // What is asked for; an empty one is not.
    let options = |asked: [&str; 3]| {
        let [source, target, weight] =
            asked.map(|asked| Some(asked.to_owned()).filter(|asked| !asked.is_empty()));
        ParquetOptions {
            source,
            target,
            weight,
            ..ParquetOptions::default()
        }
    };
    // The columns of the second file by their places in the first one, or why it is refused.
    let other = |position, name: &str, first: &str| {
        Err(format!(
            "column {position} is {name}, and {first} in the first file"
        ))
    };
    let not_there = |name| {
        Err(format!(
            "it has no column named {name}, as the first file has"
        ))
    };
    for (first, second, asked, found) in [
        // The names, in another order; and one that was asked for by its name.
        (
            ["from", "to", "fee", "amount"],
            &["to", "amount", "from", "fee"][..],
            ["1", "2", "4"],
            Ok([2, 0, 1]),
        ),
        (
            ["from", "to", "fee", "amount"],
            &["fee", "amount", "to", "from"],
            ["2", "from", "3"],
            Ok([2, 3, 0]),
        ),
        // Other names at the same positions.
        (
            ["from", "to", "fee", "amount"],
            &["payer", "to", "fee", "amount"],
            ["1", "2", "4"],
            not_there("from"),
        ),
        (
            ["from", "to", "fee", "amount"],
            &["from", "to", "fee"],
            ["1", "2", "4"],
            not_there("amount"),
        ),
        // In another case, and in two cases in the first file.
        (
            ["from", "to", "fee", "W"],
            &["TO", "w", "from"],
            ["", "", "4"],
            Ok([2, 0, 1]),
        ),
        (
            ["from", "to", "w", "W"],
            &["from", "to", "W", "w"],
            ["1", "2", "3"],
            Ok([0, 1, 3]),
        ),
        (
            ["from", "to", "w", "W"],
            &["from", "to", "x", "W"],
            ["1", "2", "3"],
            not_there("w"),
        ),
        (
            ["from", "to", "x", "W"],
            &["from", "to", "w", "w"],
            ["1", "2", "4"],
            Err("it has more than one column named W".to_owned()),
        ),
        // Two columns of one name in the first file, and none has it.
        (
            ["s", "x", "x", "w"],
            &["s", "x", "x", "w"],
            ["1", "2", "4"],
            Ok([0, 1, 3]),
        ),
        (
            ["s", "x", "x", "w"],
            &["w", "x", "x", "s"],
            ["1", "3", "4"],
            Ok([3, 2, 0]),
        ),
        (
            ["s", "x", "x", "w"],
            &["x", "s", "x", "w"],
            ["1", "2", "4"],
            other(2, "s", "x"),
        ),
        (
            ["s", "t", "", " "],
            &["t", "s", "", " "],
            ["1", "2", "3"],
            Ok([1, 0, 2]),
        ),
        (
            ["s", "t", "", ""],
            &["s", "t", "", "w"],
            ["1", "2", "4"],
            other(4, "w", "without a name"),
        ),
        (
            ["s", "t", "x", "x"],
            &["s", "t", "x", ""],
            ["1", "2", "4"],
            other(4, "without a name", "x"),
        ),
        (
            ["s", "t", "", ""],
            &["s", "t", ""],
            ["1", "2", "4"],
            Err("it has 3 columns, so there is no column 4".to_owned()),
        ),
        // The same, where no one asked for them: the only one of the name may be the other.
        (
            ["iban", "account", "account", "w"],
            &["w", "account", "iban"],
            ["", "", "w"],
            Ok([2, 1, 0]),
        ),
        (
            ["iban", "account", "account", "w"],
            &["iban", "account", "x", "w"],
            ["", "", "w"],
            Ok([0, 1, 3]),
        ),
        (
            ["iban", "account", "account", "w"],
            &["iban", "branch", "account", "w"],
            ["", "", "w"],
            other(2, "branch", "account"),
        ),
        (
            ["account", "account", "amount", "w"],
            &["amount", "bank", "account", "w"],
            ["3", "", "w"],
            other(2, "bank", "account"),
        ),
        // Two in the second only: no position tells them apart.
        (
            ["s", "t", "x", "w"],
            &["s", "t", "w", "w"],
            ["1", "2", "4"],
            Err("it has more than one column named w".to_owned()),
        ),
    ] {
        let file = |names: &[&str], start: i64| {
            let values = names.iter().copied().zip(start..);
            MemorySource::new(integers(&values.collect::<Vec<_>>()))
        };
        let said = format!("{first:?}, {second:?}, {asked:?}");
        let files = vec![file(&first, 0), file(second, 100)];
        match ParquetTable::open(files, &options(asked), &Memory::unlimited()) {
            Ok(table) => {
                let (rows, _) = rows_of_blocks(&table).unwrap();
                let [source, target, weight] = found.unwrap_or_else(|e| panic!("{said}: {e}"));
                let last = rows.last().unwrap();
                let read = (
                    &last.source,
                    &last.target,
                    f64::from_bits(last.weight.unwrap()),
                );
                let ends = [source, target].map(|at| Key::Signed(100 + i64::from(at)));
                let there = (&ends[0], &ends[1], f64::from(100 + weight));
                assert_eq!((rows.len(), read), (2, there), "{said}");
            }
            Err(ParquetError::InFile { cause, .. }) => {
                if let ParquetError::NameTwice(twice) = &*cause {
                    assert_eq!((&twice.positions[..], twice.option), (&[3, 4][..], None));
                }
                if let ParquetError::OtherName {
                    position,
                    first: name,
                    others,
                    ..
                } = &*cause
                {
                    let same = (1..).zip(first).filter(|(_, other)| other == name);
                    let same = same.map(|(at, _)| at).filter(|at| at != position);
                    assert_eq!(*others, same.collect::<Vec<usize>>(), "{said}");
                }
                assert_eq!(Err(cause.to_string()), found, "{said}");
            }
            Err(e) => panic!("{said}: {e}"),
        }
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
            (0, 1, None, None),
            IdType::Signed,
        ),
        (
            &paired,
            ParquetOptions::default(),
            (2, 1, None, None),
            IdType::Signed,
        ),
        (
            &bytes,
            ParquetOptions {
                source: name("U"),
                target: Some("12".into()),
                weight: name("u"),
                time: name("d"),
                ..ParquetOptions::default()
            },
            (5, 11, Some(5), Some(7)),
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
            (3, 12, Some(2), Some(8)),
            IdType::String,
        ),
        (
            &bytes,
            ParquetOptions {
                time: name("w"),
                time_unit: Some(TimeUnit::Milliseconds),
                ..ParquetOptions::default()
            },
            (0, 1, None, Some(2)),
            IdType::Signed,
        ),
    ] {
        let reader = support::parquet::open(bytes.clone(), &options)
            .unwrap_or_else(|e| panic!("{options:?}: {e}"));
        let layout = reader.layout();
        let found = (layout.source, layout.target, layout.weight, layout.time);
        assert_eq!((found, layout.all_ids()), (roles, ids), "{options:?}");
    }
}

/// Without a choice the identifiers of a table of nodes are in its column `id`, else `node`, in
/// any case, else in the first; a table with two of that name is refused. Another table of the same
/// nodes has the column of the first one, and not the only one of a name that two have there.
#[test]
fn the_identifiers_of_nodes_are_in_the_column_named_for_them() {
    let edges = columns(
        "message t { required int64 a; required int64 b; }",
        &[Values::Int64(vec![1]), Values::Int64(vec![2])],
    );
    let open = |tables: &[[&str; 3]]| {
        let nodes = tables.iter().map(|names| {
            let fields = names.map(|name| format!("required int64 {name};"));
            empty(&format!("message t {{ {} }}", fields.concat()))
        });
        let files = nodes.chain([edges.clone()]).map(MemorySource::new);
        let options = ParquetOptions {
            node_files: tables.len(),
            ..ParquetOptions::default()
        };
        ParquetTable::open(files.collect::<Vec<_>>(), &options, &Memory::unlimited())
    };
    for (second, said) in [
        (["x", "x", "y"], None),
        (["x", "y", "z"], None),
        (
            ["y", "x", "z"],
            Some("column 1 is y, and x in the first file"),
        ),
    ] {
        let found = open(&[["x", "x", "y"], second]);
        let found = found.map(drop).map_err(|e| match e {
            ParquetError::InFile { cause, .. } => cause.to_string(),
            e => panic!("{e:?}"),
        });
        assert_eq!(found.err().as_deref(), said, "{second:?}");
    }
    for (names, id) in [
        (["kind", "ID", "x"], Ok(1)),
        (["Node", "x", "Id"], Ok(2)),
        (["x", "NODE", "y"], Ok(1)),
        (["x", "nodes", "y"], Ok(0)),
        (["node", "Node", "id"], Ok(2)),
        (["x", "id", "ID"], Err(vec![2, 3])),
        (["x", "x", "y"], Ok(0)),
    ] {
        match (open(&[names]), id) {
            (Ok(table), Ok(id)) => {
                assert_eq!(table.layout().nodes.as_ref().unwrap().id, id, "{names:?}");
            }
            (Err(ParquetError::InFile { cause, .. }), Err(positions)) => {
                let ParquetError::NameTwice(twice) = *cause else {
                    panic!("{names:?}: {cause:?}")
                };
                assert_eq!(
                    (twice.positions, twice.option),
                    (positions, Some("node_id"))
                );
            }
            (found, _) => panic!("{names:?}: {:?}", found.map(drop)),
        }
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
        types: None,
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
        let reader = support::parquet::open(bytes, &options).unwrap();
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

/// The places of the source, the target and the weight of a table of `columns` that `asked` gives,
/// or what is said when there is none, and the name that two have: the same from a text and from
/// Parquet.
fn places(
    columns: &[&str],
    asked: &TextOptions,
) -> Result<Places, (String, Option<Box<NameTwice>>)> {
    let row = ["1"].repeat(columns.len()).join(",");
    let text = format!("{}\n{row}\n", columns.join(","));
    let options = TextOptions {
        header: Header::Present,
        ..asked.clone()
    };
    let text = MemorySource::new(text.into_bytes());
    let of = |layout: &Layout| (layout.source, layout.target, layout.weight);
    let of_text = TextReader::open_within(text, &options, &Memory::unlimited())
        .map(|r| of(r.layout()))
        .map_err(|e| match e {
            TextError::NameTwice(twice) => (twice.to_string(), Some(twice)),
            e => (e.to_string(), None),
        });

    let typed = columns
        .iter()
        .map(|&name| (name, PhysicalType::INT64, None));
    let options = ParquetOptions {
        source: asked.source.clone(),
        target: asked.target.clone(),
        weight: asked.weight.clone(),
        time: asked.time.clone(),
        types: asked.types.clone(),
        node_types: asked.node_types.clone(),
        ..ParquetOptions::default()
    };
    let of_table = support::parquet::open(empty_of(&typed.collect::<Vec<_>>()), &options)
        .map(|r| of(r.layout()))
        .map_err(|e| match e {
            ParquetError::NameTwice(twice) => (twice.to_string(), Some(twice)),
            e => (e.to_string(), None),
        });
    assert_eq!(of_text, of_table, "{columns:?}, {asked:?}");
    of_text
}

/// The places of the source, of the target and of the weight.
type Places = (usize, usize, Option<usize>);

/// The names of the source and of the target, else as [`places`].
fn ends(columns: &[&str], asked: &TextOptions) -> Result<(String, String), String> {
    places(columns, asked)
        .map(|(source, target, _)| (columns[source].into(), columns[target].into()))
        .map_err(|(said, _)| said)
}

/// A name that two columns have, in any case, is none of them: the table is refused with their
/// positions where it is asked for and where the ends are found by it. One that is a column's very
/// name is that column, and a position is always one. A column that has another role is not of those
/// that a name may mean, and columns that no name decides may have one name. The option is the one
/// that takes a position instead; there is none where the position is itself the name of a column.
#[test]
fn a_name_that_two_columns_have_is_refused_with_their_positions() {
    let some = |name: &str| Some(name.to_owned());
    let none = TextOptions::default;
    let weight = |name| TextOptions {
        weight: some(name),
        ..none()
    };
    let source = |name| TextOptions {
        source: some(name),
        ..none()
    };
    let target = |name| TextOptions {
        target: some(name),
        ..none()
    };
    let types = |names: [&str; 2]| TextOptions {
        node_types: Some(names.map(str::to_owned)),
        ..none()
    };
    let types_from = |names: [&str; 2]| TextOptions {
        types: Some(names.map(str::to_owned)),
        ..none()
    };
    let twice = |name: &str, positions: &[usize], option| {
        let twice = NameTwice {
            name: name.to_owned(),
            columns: positions.len(),
            positions: positions.iter().copied().take(3).collect(),
            folders: Vec::new(),
            option,
            names: Vec::new(),
        };
        Err((
            format!("it has more than one column named {name}"),
            Some(Box::new(twice)),
        ))
    };
    for (columns, options, found) in [
        (
            &["from", "to", "w", "w"][..],
            weight("w"),
            twice("w", &[3, 4], Some("weight")),
        ),
        (&["from", "to", "w", "w"], weight("4"), Ok((0, 1, Some(3)))),
        (
            &["a", "b", "Amount", "amount"],
            weight("AMOUNT"),
            twice("AMOUNT", &[3, 4], Some("weight")),
        ),
        (
            &["a", "b", "Amount", "amount"],
            weight("amount"),
            Ok((0, 1, Some(3))),
        ),
        (
            &["w", "a", "w", "b", "w", "w"],
            weight("w"),
            twice("w", &[1, 3, 5, 6], Some("weight")),
        ),
        (
            &["a", "b", "4", "w", "w"],
            weight("w"),
            // The number 4 asks for the column of that name.
            twice("w", &[4, 5], Some("weight")).map_err(|(said, twice)| {
                let names = vec![4];
                let twice = twice.map(|twice| Box::new(NameTwice { names, ..*twice }));
                (said, twice)
            }),
        ),
        (
            &["from", "to", "to", "w"],
            none(),
            twice("to", &[2, 3], Some("target")),
        ),
        (
            &["from", "to", "to", "w"],
            source("from"),
            twice("to", &[2, 3], Some("target")),
        ),
        (&["from", "to", "to", "w"], target("3"), Ok((0, 2, None))),
        (
            &["x", "To", "from", "TO"],
            none(),
            twice("To", &[2, 4], Some("target")),
        ),
        (
            &["from_id", "to_id", "from_id"],
            none(),
            twice("from_id", &[1, 3], Some("source")),
        ),
        (&["x", "from", "to", "to"], weight("3"), Ok((1, 3, Some(2)))),
        (&["from", "to", "from"], source("1"), Ok((0, 1, None))),
        (&["from", "to", "from"], target("3"), Ok((1, 2, None))),
        (&["x", "x", "y"], none(), Ok((0, 1, None))),
        (&["from", "to", "x", "x"], none(), Ok((0, 1, None))),
        (
            &["a:START_ID(A)", "b:START_ID(B)", ":END_ID(C)"],
            none(),
            twice(":START_ID", &[1, 2], Some("source")),
        ),
        (
            &["user", "item", "item"],
            types(["user", "item"]),
            twice("item", &[2, 3], Some("target")),
        ),
        (
            &["from", "to", "kind", "kind"],
            types_from(["kind", "kind"]),
            twice("kind", &[3, 4], Some("source_type")),
        ),
    ] {
        assert_eq!(places(columns, &options), found, "{columns:?}, {options:?}");
    }
}

/// What a name says does not hang on the order of the columns: each order of the same columns,
/// two of which may have one name, gives the same source, target and weight, or each is refused. It
/// fails when the first of two is taken.
#[test]
fn the_order_of_the_columns_never_says_which_of_two_of_one_name_is_read() {
    fn orders(left: &[usize]) -> Vec<Vec<usize>> {
        if left.is_empty() {
            return vec![Vec::new()];
        }
        let of_first = |(at, &first): (usize, &usize)| {
            let rest = [&left[..at], &left[at + 1..]].concat();
            let rest = orders(&rest).into_iter();
            rest.map(move |rest| [vec![first], rest].concat())
                .collect::<Vec<_>>()
        };
        left.iter().enumerate().flat_map(of_first).collect()
    }
    let more = ["from", "to", "To", "w", "W", "x"];
    let (mut read, mut refused) = (0, 0);
    for (at, third) in more.iter().enumerate() {
        for fourth in &more[at..] {
            let columns = ["from", "to", third, fourth];
            for (source, weight) in [
                (None, None),
                (Some("from"), None),
                (None, Some("w")),
                (Some("To"), Some("W")),
            ] {
                let options = TextOptions {
                    source: source.map(str::to_owned),
                    weight: weight.map(str::to_owned),
                    ..TextOptions::default()
                };
                let mut found = orders(&[0, 1, 2, 3]).into_iter().map(|order| {
                    let names = [0, 1, 2, 3].map(|at| columns[order[at]]);
                    let places = places(&names, &options).ok()?;
                    let (source, target, weight) = places;
                    Some((order[source], order[target], weight.map(|at| order[at])))
                });
                let first = found.next().unwrap();
                assert!(
                    found.all(|other| other == first),
                    "{columns:?}, {options:?}"
                );
                *(if first.is_some() {
                    &mut read
                } else {
                    &mut refused
                }) += 1;
            }
        }
    }
    assert!(read > 15 && refused > 15, "{read} {refused}");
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
    let roles: [Role; 2] = [
        |o, name| o.weight = Some(name),
        |o, name| o.time = Some(name),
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
            let (of_table, summary) = read(table.clone(), &options, (1000, 1 << 16)).unwrap();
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
        types: None,
        optional: false,
    };
    let (rows, summary) = read(
        table.write(&Writing::default()),
        &options_for(&table),
        (2, 0),
    )
    .unwrap();
    assert_eq!((rows.len(), summary.invalid_rows), (1, 2));
    let said: Vec<String> = summary.problems.iter().map(ToString::to_string).collect();
    assert_eq!(said, ["src is empty", "dst is empty"]);
}

/// An identifier that is not UTF-8 is kept as its bytes and counted each time a valid row has
/// it, whether its column has a dictionary or not, and also where it is the only such one of the file,
/// as a source or as a target.
#[test]
fn identifiers_that_are_not_utf8_are_counted() {
    let of = |values: [&[u8]; 4]| values.iter().map(|v| Some(v.to_vec())).collect();
    let utf8 = "\u{e9}".as_bytes();
    for (source, target, count) in [
        (
            [b"\xe9a", utf8, b"\xe9a", b"a"],
            [b"b", &b"\xff"[..], b"\xe9a", b""],
            4,
        ),
        ([b"\xe9a", utf8, b"a", b"a"], [b"b", b"b", b"b", b""], 1),
        ([b"a", utf8, b"a", b"a"], [b"b", b"\xff", b"b", b""], 1),
        ([b"a", utf8, b"a", b"\xff"], [b"b", b"b", b"b", b""], 0),
    ] {
        let table = Table {
            ids: TableIds::Strings(of(source), of(target)),
            weight: None,
            time: None,
            types: None,
            optional: false,
        };
        for dictionary in [true, false] {
            let file = table.write(&Writing {
                dictionary,
                ..Writing::default()
            });
            let (rows, summary) = read(file, &options_for(&table), (3, 0)).unwrap();
            let found = (rows.len(), summary.not_utf8);
            assert_eq!(found, (3, count), "{target:?}, {dictionary}");
        }
    }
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
        support::parquet::open(bytes.clone(), &options)
    };
    let read = |weight: &str, time: &str, unit| {
        let reader = open(weight, time, unit).unwrap();
        let (rows, summary) = rows_of_blocks(&reader).unwrap();
        let weights = rows.iter().map(|row| f64::from_bits(row.weight.unwrap()));
        let times = rows.iter().map(|row| row.time.unwrap()).collect();
        let problems: Vec<ProblemKind> = summary.problems.iter().map(|p| p.kind).collect();
        let counts = (summary.rounded_weights, summary.truncated_times);
        let times: (Vec<i64>, _) = (times, reader.layout().times.unwrap());
        (weights.collect::<Vec<f64>>(), times, problems, counts)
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

/// An end that no name and no option says is refused where its name is seldom that of nodes, or where
/// no identifier has its type, with each answer whose types make a graph beside it. The source of
/// truth is `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn an_end_that_only_its_place_says_may_be_none_in_parquet() {
    use everygraph_ingest::text::NoEnd;
    let of_type = |of: Of| {
        let (physical, logical) = of.types();
        move |name| (name, physical, logical.clone())
    };
    let [integers, fractions, dates] = [Of::Integers, Of::Fractions, Of::Dates].map(of_type);
    let texts = of_type(Of::Texts);
    let asked = |source: Option<&str>, weight: Option<&str>| ParquetOptions {
        source: source.map(str::to_owned),
        weight: weight.map(str::to_owned),
        ..ParquetOptions::default()
    };
    let auto = asked(None, None);
    let user = || integers("user");
    let score = || vec![user(), fractions("score"), integers("item")];
    let by_score = asked(None, Some("score"));
    let by_rating = asked(Some("rating"), None);
    let double = NoEnd::Type("DOUBLE".into());
    let date = NoEnd::Type("INT32 (date)".into());
    for (columns, options, expected) in [
        (score(), &auto, Err(("score", double, vec![[0, 2]]))),
        (score(), &by_score, Ok([0, 2])),
        (
            vec![dates("day"), texts("who"), texts("whom")],
            &auto,
            Err(("day", date, vec![[1, 2]])),
        ),
        (
            vec![user(), integers("rating"), integers("item")],
            &auto,
            Err(("rating", NoEnd::Name, vec![[0, 2], [0, 1]])),
        ),
        (
            vec![integers("rating"), user(), integers("item")],
            &by_rating,
            Ok([0, 1]),
        ),
        // No other column, or a pair of names.
        (vec![user(), integers("rating")], &auto, Ok([0, 1])),
        (
            vec![integers("id"), integers("from"), integers("to")],
            &auto,
            Ok([1, 2]),
        ),
    ] {
        match (
            support::parquet::open(empty_of(&columns), options),
            expected,
        ) {
            (Ok(table), Ok(ends)) => {
                assert_eq!([table.layout().source, table.layout().target], ends);
            }
            (Err(ParquetError::Open(open)), Err((column, sign, ends))) => {
                let found: Vec<_> = open.readings.iter().map(|read| read.ends).collect();
                let column = column.to_owned();
                assert_eq!(
                    (open.question, found),
                    (Question::End { column, sign }, ends)
                );
            }
            (Ok(_), expected) => panic!("{columns:?}: read, and not {expected:?}"),
            (Err(e), expected) => panic!("{columns:?}: {e}, and not {expected:?}"),
        }
    }
    // Beside a column without a name each option says what both are.
    let nodes = |with: &[usize], without: &[usize]| {
        vec![Claim::Nodes {
            with: with.to_vec(),
            without: without.to_vec(),
        }]
    };
    for (doubtful, is_end) in [(integers("rating"), true), (fractions("score"), false)] {
        let columns = [integers(""), user(), doubtful, integers("item")];
        match support::parquet::open(empty_of(&columns), &auto) {
            Err(ParquetError::Open(open)) => {
                let found = open.readings.into_iter();
                let found: Vec<_> = found.map(|read| (read.counts_on, read.ends)).collect();
                let mut expected = vec![
                    (nodes(&[], &[0, 2]), [1, 3]),
                    (nodes(&[0], &[]), [0, 1]),
                    (nodes(&[2], &[0]), [1, 2]),
                ];
                // No identifier is a number with a fraction.
                expected.truncate(if is_end { 3 } else { 2 });
                assert_eq!(found, expected, "{columns:?}");
            }
            other => panic!(
                "{columns:?}: {:?}",
                other.map(|table| table.layout().clone())
            ),
        }
    }
    // Where no answer is a graph by its types, the refusal is of the types of the first: those of the
    // columns that may have nodes.
    let columns = [user(), fractions("score"), texts("item")];
    let refused = support::parquet::open(empty_of(&columns), &auto).unwrap_err();
    assert!(matches!(refused, ParquetError::TwoTypes(_)), "{refused}");
}

/// The type of a column, for the files of
/// [`columns_without_a_name_give_the_ends_of_the_file_without_them_or_a_refusal`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Of {
    Integers,
    Texts,
    Fractions,
    Dates,
    Truths,
}

impl Of {
    const ALL: [Self; 5] = [
        Self::Integers,
        Self::Texts,
        Self::Fractions,
        Self::Dates,
        Self::Truths,
    ];

    fn types(self) -> (PhysicalType, Option<LogicalType>) {
        match self {
            Self::Integers => (PhysicalType::INT64, None),
            Self::Texts => (PhysicalType::BYTE_ARRAY, Some(LogicalType::String)),
            Self::Fractions => (PhysicalType::DOUBLE, None),
            Self::Dates => (PhysicalType::INT32, Some(LogicalType::Date)),
            Self::Truths => (PhysicalType::BOOLEAN, None),
        }
    }

    /// Whether an identifier has this type.
    fn is_of_nodes(self) -> bool {
        matches!(self, Self::Integers | Self::Texts)
    }
}

/// A column of such a file.
#[derive(Clone, Debug, PartialEq)]
struct Put {
    /// Its name; `None` for one whose name was taken away, or that was put in without one.
    name: Option<&'static str>,
    of: Of,
    /// The name that pandas gives it, where it has no name of its own; else it has an empty one.
    is_called: bool,
    /// Its place in the file whose columns have a name each, where it is one of the two ends,
    /// whose name was taken away.
    end: Option<usize>,
}

/// The two ends of a file, by their places, and their types of node; the types are empty where the
/// call gives none.
type Ends = [(usize, String); 2];

fn with_types([source, target]: [usize; 2], types: Option<&[String; 2]>) -> Ends {
    let [of_source, of_target] = types.cloned().unwrap_or_default();
    [(source, of_source), (target, of_target)]
}

/// The two ends of a file with these columns, or the refusal. A weight is asked for by its name,
/// where there is one, and the `types` of node are given.
fn ends_of(
    columns: &[Put],
    weight: Option<&str>,
    types: Option<[&str; 2]>,
) -> Result<Ends, ParquetError> {
    let name = |(at, column): (usize, &Put)| match column.name {
        Some(name) => name.to_owned(),
        None if column.is_called => format!("Unnamed: {at}"),
        None => String::new(),
    };
    let names: Vec<String> = columns.iter().enumerate().map(name).collect();
    let mut typed = Vec::with_capacity(columns.len());
    for (name, column) in names.iter().zip(columns) {
        let (physical, logical) = column.of.types();
        typed.push((name.as_str(), physical, logical));
    }
    let options = ParquetOptions {
        weight: weight.map(str::to_owned),
        node_types: types.map(|types| types.map(str::to_owned)),
        ..ParquetOptions::default()
    };
    let table = support::parquet::open(empty_of(&typed), &options)?;
    let layout = table.layout();
    let types = layout.node_types.as_ref().map(|types| &types.names);
    Ok(with_types([layout.source, layout.target], types))
}

/// Any file whose columns have a name each, with one, two or three columns without a name put in
/// at any places, each of any type, under an empty name or the one that pandas gives. The source
/// of truth is the same file without those columns: the ends are its ends, or the file is
/// refused, and then each answer whose condition is true has them, and one is true. No other
/// column is ever an end.
///
/// In one file of three, one of the two ends or both lose their names, and stay the ends. The file
/// then has those ends, or it is refused. No type is a reason to pass such a column over, nor one
/// that was put in: decimals, which pandas writes for integers when one is missing, and dates are
/// of nodes without a name as they are under one, where the file is refused for them.
///
/// One file of three has two types of node, by the names of its columns or by others: the ends may
/// then be of integers and of text, that both are of text is no sign, and each pair of an answer has
/// its types, in the order of its columns.
///
/// No value is read to settle the ends, so the files have no rows.
#[test]
fn columns_without_a_name_give_the_ends_of_the_file_without_them_or_a_refusal() {
    const NAMES: [&str; 6] = ["who", "whom", "note", "amount", "times", "mark"];
    const OF_ENDS: [Of; 4] = [Of::Integers, Of::Texts, Of::Fractions, Of::Dates];
    let mut rng = SplitMix64::new(0x0984_0003);
    let mut below = |bound: usize| usize::try_from(rng.below(bound as u64)).unwrap();
    let (mut read, mut refused, mut of_no_id) = (0, 0, 0);
    for case in 0..20_000 {
        // Two ends of one type that an identifier has, in two files of three: a pair of two
        // types, or of a type that no identifier has, is no graph.
        let ends = match below(3) {
            0 => [OF_ENDS[below(4)], OF_ENDS[below(4)]],
            _ => [[Of::Integers, Of::Texts][below(2)]; 2],
        };
        let mut named = Vec::new();
        for (at, name) in NAMES[..2 + below(4)].iter().enumerate() {
            let of = match at {
                0 | 1 => ends[at],
                _ => Of::ALL[below(Of::ALL.len())],
            };
            named.push(Put {
                name: Some(name),
                of,
                is_called: false,
                end: None,
            });
        }
        let is_weight = |column: &Put| column.name == Some("amount") && column.of == Of::Fractions;
        let weight = (named.iter().any(is_weight) && below(2) == 0).then_some("amount");
        let types = [
            None,
            None,
            None,
            None,
            Some(["reader", "book"]),
            Some([["who", "whom"], ["whom", "who"], ["book", "whom"]][below(3)]),
        ][below(6)];
        let mut columns = named.clone();
        // Where the names have the types in another order than the columns are, the file without
        // them has other nodes.
        let in_order = with_types([0, 1], types.map(|types| types.map(str::to_owned)).as_ref());
        let are_in_order =
            types.is_none() || ends_of(&named, weight, types).is_ok_and(|ends| ends == in_order);
        if are_in_order && below(3) == 0 {
            let lose = [[true, false], [false, true], [true, true]][below(3)];
            for at in (0..2).filter(|&at| lose[at]) {
                (columns[at].name, columns[at].end) = (None, Some(at));
                columns[at].is_called = below(2) == 0;
                of_no_id += usize::from(!columns[at].of.is_of_nodes());
            }
        }
        for _ in 0..=below(3) {
            let put = Put {
                name: None,
                of: Of::ALL[below(Of::ALL.len())],
                is_called: below(2) == 0,
                end: None,
            };
            columns.insert(below(columns.len() + 1), put);
        }
        let has_nodes = |at: usize| columns[at].end.is_some();
        let meant = (0..columns.len()).filter(|&at| has_nodes(at)).count();
        // The file without the columns that were put in: where each column of it is in the file
        // with them, and what it was before.
        let kept: Vec<usize> = (0..columns.len())
            .filter(|&at| columns[at].name.is_some() || has_nodes(at))
            .collect();
        let before = |&at: &usize| {
            let end = columns[at].end.map(|end| &named[end]);
            end.unwrap_or(&columns[at]).clone()
        };
        let without: Vec<Put> = kept.iter().map(before).collect();
        let expected = ends_of(&without, weight, types)
            .map(|ends| ends.map(|(at, of_type)| (kept[at], of_type)));
        let sorted = |mut ends: Ends| {
            ends.sort_unstable();
            ends
        };
        let said = format!("{case}: {columns:?}, weight {weight:?}, types {types:?}");
        match (ends_of(&columns, weight, types), expected) {
            (Ok(ends), Ok(expected)) => {
                read += 1;
                assert!(meant > 0 || ends == expected, "{said}: {ends:?}");
                assert_eq!(sorted(ends), sorted(expected), "{said}");
            }
            (Err(ParquetError::Open(open)), Ok(expected)) => {
                refused += 1;
                let readings = open.readings;
                let given = types.map(|types| types.map(str::to_owned));
                let is_true = |claim: &Claim| match claim {
                    Claim::NamesRows { has_cell: true } => {
                        columns[0].name.is_none() && !has_nodes(0)
                    }
                    Claim::Nodes { with, without } => {
                        with.iter().all(|&at| has_nodes(at))
                            && !without.iter().any(|&at| has_nodes(at))
                    }
                    _ => false,
                };
                let are_true = |reading: &&Reading| reading.counts_on.iter().all(is_true);
                let mut answers = readings.iter().filter(are_true);
                let mut answers = answers.by_ref().map(|reading| {
                    with_types(
                        reading.ends,
                        reading.call.node_types.as_ref().or(given.as_ref()),
                    )
                });
                let first = answers.next();
                assert!(first.is_some() || meant > 0, "{said}: {readings:?}");
                let expected = sorted(expected);
                for ends in first.into_iter().chain(answers) {
                    assert_eq!(sorted(ends), expected, "{said}: {readings:?}");
                }
            }
            // A type has the name of the other end of the file without them, where an end of that name
            // is passed over by a sign.
            (_, Err(ParquetError::CrossedType(_))) => {}
            // The pair of an end without a name may be in no answer, and then the types of the
            // answers may be the refusal.
            (Err(_), Err(_)) => {}
            (Err(e), Ok(_)) => assert!(meant > 0, "{said}: {e}, and without them it is a graph"),
            (Ok(ends), Err(e)) => panic!("{said}: {ends:?}, and without them {e}"),
        }
    }
    // Many files are a graph without those columns, and many ends without a name are of a type
    // that no identifier has.
    assert!(
        read > 2_000 && refused > 5_000 && of_no_id > 500,
        "{read} {refused} {of_no_id}"
    );
}

/// Two columns whose names say a direction are the ends before any column without a name is a
/// question, whatever its type and its place. The source of truth is the list of the pairs in
/// `docs/spec/graph-semantics.md` § 2.2.
#[test]
fn the_names_of_a_direction_decide_before_a_column_without_a_name() {
    let column = |name: Option<&'static str>, of: Of| Put {
        name,
        of,
        is_called: true,
        end: None,
    };
    for of in Of::ALL {
        for (source, target) in [("source", "target"), ("from", "to"), ("payer", "payee")] {
            let named = [
                column(Some(source), Of::Texts),
                column(Some(target), Of::Texts),
                column(Some("amount"), Of::Fractions),
            ];
            for at in 0..2 {
                let mut columns = named.to_vec();
                columns.insert(at, column(None, of));
                let ends = [0, 1 + at].map(|end| end + usize::from(at == 0));
                assert_eq!(
                    ends_of(&columns, None, None).unwrap(),
                    with_types(ends, None),
                    "{of:?} {source} {at}"
                );
            }
        }
    }
}
