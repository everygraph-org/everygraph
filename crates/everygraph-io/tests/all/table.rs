// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Result tables in every format: every column type, nulls, values that are not
//! finite, text to escape, and rows spread over batches. Parquet and Arrow files are
//! read back with arrow-rs; a failed write reaches the caller as the file's own error;
//! a batch the budget has no room for is refused before any of it is written; what a
//! table reserves stays within the bound a plan counts.

#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::sync::Arc;

use arrow_array::{
    Array, ArrayRef, BooleanArray, Float32Array, Float64Array, Int64Array, RecordBatch,
    StringArray, UInt32Array, UInt64Array,
};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use crate::scratch::{Scratch, scratch};
use everygraph_core::{Budget, Memory};
use everygraph_io::table::{Format, TableError, TableWriter, Type, Values};

const COLUMNS: [(&str, Type); 7] = [
    ("name", Type::Text(true)),
    ("n", Type::I64(true)),
    ("u", Type::U64(true)),
    ("k", Type::U32(true)),
    ("x", Type::F64(true)),
    ("y", Type::F32(false)),
    ("b", Type::Bool(true)),
];

/// The table, written in two batches, as the file's text.
fn written(format: Format) -> String {
    fs::read_to_string(write(format).join("t")).unwrap()
}

/// The table, written in two batches to the file `t` of the directory returned.
fn write(format: Format) -> Scratch {
    let dir = scratch(&format!("{format:?}"));
    let path = dir.join("t");
    let mut table = TableWriter::create(
        File::create(&path).unwrap(),
        format,
        &COLUMNS,
        &[],
        &Memory::unlimited(),
    )
    .unwrap();
    table
        .write(&[
            Values::Text(&[Some("a,b".to_owned()), None]),
            Values::I64(&[Some(-1), None]),
            Values::U64(&[Some(1), Some(2)]),
            Values::U32(&[Some(7), None]),
            Values::F64(&[Some(1.5), Some(f64::NAN)]),
            Values::F32(&[Some(f32::INFINITY), Some(0.25)]),
            Values::Bool(&[Some(true), None]),
        ])
        .unwrap();
    table
        .write(&[
            Values::Text(&[Some("a b\u{1}".to_owned())]),
            Values::I64(&[Some(3)]),
            Values::U64(&[None]),
            Values::U32(&[Some(9)]),
            Values::F64(&[None]),
            Values::F32(&[Some(-0.5)]),
            Values::Bool(&[Some(false)]),
        ])
        .unwrap();
    let invalid = |e| matches!(e, TableError::Io(e) if e.kind() == io::ErrorKind::InvalidInput);
    let error = table.write(&[Values::U64(&[Some(1)])]).unwrap_err();
    assert!(invalid(error), "too few columns");
    let ragged = [
        Values::Text(&[None]),
        Values::I64(&[None]),
        Values::U64(&[None, None]),
        Values::U32(&[Some(1)]),
        Values::F64(&[Some(1.0)]),
        Values::F32(&[Some(1.0)]),
        Values::Bool(&[None]),
    ];
    assert!(
        invalid(table.write(&ragged).unwrap_err()),
        "columns of different lengths"
    );
    table.finish().unwrap();
    dir
}

#[test]
fn csv_has_a_header_and_empty_nulls() {
    assert_eq!(
        written(Format::Csv),
        "name,n,u,k,x,y,b\n\"a,b\",-1,1,7,1.5,inf,true\n,,2,,NaN,0.25,\na b\u{1},3,,9,,-0.5,false\n"
    );
}

#[test]
fn json_has_null_for_nulls_and_for_values_that_are_not_finite() {
    assert_eq!(
        written(Format::Json),
        concat!(
            "[\n",
            r#"{"name":"a,b","n":-1,"u":1,"k":7,"x":1.5,"y":null,"b":true},"#,
            "\n",
            r#"{"name":null,"n":null,"u":2,"k":null,"x":null,"y":0.25,"b":null},"#,
            "\n",
            r#"{"name":"a b\u0001","n":3,"u":null,"k":9,"x":null,"y":-0.5,"b":false}"#,
            "\n]\n",
        )
    );
}

/// Parquet and Arrow IPC files hold the rows of both batches with their types and nulls,
/// as arrow-rs reads them back.
#[test]
fn parquet_and_arrow_files_hold_every_row_with_its_type_and_nulls() {
    let expected: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from(vec![Some("a,b"), None, Some("a b\u{1}")])),
        Arc::new(Int64Array::from(vec![Some(-1), None, Some(3)])),
        Arc::new(UInt64Array::from(vec![Some(1), Some(2), None])),
        Arc::new(UInt32Array::from(vec![Some(7), None, Some(9)])),
        Arc::new(Float64Array::from(vec![Some(1.5), Some(f64::NAN), None])),
        Arc::new(Float32Array::from(vec![f32::INFINITY, 0.25, -0.5])),
        Arc::new(BooleanArray::from(vec![Some(true), None, Some(false)])),
    ];
    for format in [Format::Parquet, Format::Arrow] {
        let dir = write(format);
        let file = File::open(dir.join("t")).unwrap();
        let batches: Vec<RecordBatch> = match format {
            Format::Parquet => ParquetRecordBatchReaderBuilder::try_new(file)
                .unwrap()
                .build()
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap(),
            _ => arrow_ipc::reader::FileReader::try_new(file, None)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap(),
        };
        let schema = batches[0].schema();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert_eq!(names, COLUMNS.map(|(name, _)| name), "{format:?}");
        let nullable: Vec<bool> = schema.fields().iter().map(|f| f.is_nullable()).collect();
        assert_eq!(
            nullable,
            [true, true, true, true, true, false, true],
            "{format:?}"
        );
        let mut row = 0;
        for batch in &batches {
            for (got, want) in batch.columns().iter().zip(&expected) {
                let want = want.slice(row, batch.num_rows());
                assert_eq!(got.to_data(), want.to_data(), "{format:?}, from row {row}");
            }
            row += batch.num_rows();
        }
        assert_eq!(row, 3, "{format:?}");
    }
}

/// A file opened for reading only: whichever step writes first fails with the system's
/// error, not a wrapped one, in every format.
#[test]
fn a_failed_write_reaches_the_caller_with_the_system_s_error() {
    for format in [Format::Parquet, Format::Arrow, Format::Csv, Format::Json] {
        let dir = scratch(&format!("read-only-{format:?}"));
        let path = dir.join("t");
        File::create(&path).unwrap();
        let read_only = File::open(&path).unwrap();
        let system = (&read_only).write_all(b"x").unwrap_err();
        let io = |e| match e {
            TableError::Io(e) => e,
            TableError::Memory(e) => panic!("{format:?}: {e}"),
        };
        let error = TableWriter::create(read_only, format, &COLUMNS, &[], &Memory::unlimited())
            .map_err(io)
            .and_then(|mut table| {
                table
                    .write(&[
                        Values::Text(&[None]),
                        Values::I64(&[None]),
                        Values::U64(&[Some(1)]),
                        Values::U32(&[Some(1)]),
                        Values::F64(&[Some(1.0)]),
                        Values::F32(&[Some(1.0)]),
                        Values::Bool(&[None]),
                    ])
                    .map_err(io)?;
                table.finish()
            })
            .unwrap_err();
        let os = system.raw_os_error();
        assert!(
            os.is_some() && error.raw_os_error() == os,
            "{format:?}: {error:?}"
        );
    }
}

/// A table whose file's buffer does not fit in the budget is refused. A batch whose
/// Arrow columns and their encoding do not fit is refused with the budget's error, and
/// nothing of it is reserved or written: the table stays whole with the batches before
/// it. Text formats copy no column, and take any batch.
#[test]
fn a_batch_the_budget_cannot_hold_is_refused_before_it_is_written() {
    let values: Vec<_> = (0..1 << 16).map(|i| Some(f64::from(i))).collect();
    for format in [Format::Parquet, Format::Arrow, Format::Csv] {
        let dir = scratch(&format!("refused-{format:?}"));
        let path = dir.join("t");
        let small = Memory::from(Arc::new(Budget::new(1 << 19)));
        let file = File::create(&path).unwrap();
        match TableWriter::create(file, format, &[("x", Type::F64(false))], &[], &small) {
            Err(TableError::Memory(refused)) => assert_eq!(refused.purpose, "a table's file"),
            other => panic!("{format:?}: {other:?}"),
        }
        let budget = Arc::new(Budget::new(2 << 20));
        let memory = Memory::from(Arc::clone(&budget));
        let mut table = TableWriter::create(
            File::create(&path).unwrap(),
            format,
            &[("x", Type::F64(false))],
            &[],
            &memory,
        )
        .unwrap();
        table.write(&[Values::F64(&values[..4])]).unwrap();
        let used = budget.used();
        let refused = table.write(&[Values::F64(&values)]);
        assert_eq!(budget.used(), used, "{format:?}");
        match (format, refused) {
            (Format::Csv, Ok(())) => {}
            (_, Err(TableError::Memory(refused))) => {
                assert_eq!(refused.purpose, "a batch of the table", "{format:?}");
                assert!(refused.needed > 1 << 20, "{format:?}: {refused}");
            }
            (_, other) => panic!("{format:?}: {other:?}"),
        }
        table.finish().unwrap();
        let rows = match format {
            Format::Parquet => ParquetRecordBatchReaderBuilder::try_new(File::open(&path).unwrap())
                .unwrap()
                .build()
                .unwrap()
                .map(|b| b.unwrap().num_rows())
                .sum(),
            Format::Arrow => {
                arrow_ipc::reader::FileReader::try_new(File::open(&path).unwrap(), None)
                    .unwrap()
                    .map(|b| b.unwrap().num_rows())
                    .sum()
            }
            _ => fs::read_to_string(&path).unwrap().lines().count() - 1,
        };
        let expected = if format == Format::Csv {
            4 + (1 << 16)
        } else {
            4
        };
        assert_eq!(rows, expected, "{format:?}");
    }
}

/// What the ledger holds at its peak while a table is written, its file's buffer, a
/// batch and what is kept of each batch until the end, is within [`Format::bound`],
/// which a plan counts: 70 batches of 1,000 rows and one of 17, of every type of column,
/// text of 300 bytes, in every format.
#[test]
fn a_table_holds_no_more_than_its_bound() {
    let (batch, longest) = (1000_u32, 300);
    let rows = 70 * batch + 17;
    let types: Vec<Type> = COLUMNS.iter().map(|&(_, ty)| ty).collect();
    for format in [Format::Parquet, Format::Arrow, Format::Csv, Format::Json] {
        let dir = scratch(&format!("bound-{format:?}"));
        let path = dir.join("t");
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let file = File::create(&path).unwrap();
        let mut table = TableWriter::create(file, format, &COLUMNS, &[], &memory).unwrap();
        for start in (0..rows).step_by(batch as usize) {
            let range = start..rows.min(start + batch);
            let text: Vec<Option<String>> = range
                .clone()
                .map(|i| Some(format!("{i:0>longest$}")))
                .collect();
            let signed: Vec<Option<i64>> = range.clone().map(|i| Some(i64::from(i))).collect();
            let unsigned: Vec<Option<u64>> = range.clone().map(|i| Some(u64::from(i))).collect();
            let ids: Vec<_> = range.clone().map(Some).collect();
            let reals: Vec<_> = range.clone().map(|i| Some(f64::from(i))).collect();
            let flags: Vec<_> = range.clone().map(|i| Some(i % 2 == 0)).collect();
            let small: Vec<_> = range.map(|i| Some(i as f32)).collect();
            table
                .write(&[
                    Values::Text(&text),
                    Values::I64(&signed),
                    Values::U64(&unsigned),
                    Values::U32(&ids),
                    Values::F64(&reals),
                    Values::F32(&small),
                    Values::Bool(&flags),
                ])
                .unwrap();
        }
        table.finish().unwrap();
        let bound = format.bound(&types, u64::from(rows), batch as usize, longest);
        let peak = budget.peak();
        assert!(peak <= bound, "{format:?}: {peak} held, bound {bound}");
    }
}

/// The most that a plan says of the file of a table ([`Format::file_bytes`]) holds the file that is
/// written, and is at most half as large again, and the least is no more than that file: of 100,000
/// rows of distinct values, scores that sum to 1 among them, and of three rows. Of values as short
/// as they can be, a digit each and nulls, the least is all of the file but its start and its end,
/// in every format but Parquet. It fails when the least counts more characters of a value than one,
/// a null as a value, or a byte for a bit; or when it leaves out a column.
#[test]
fn the_room_of_a_table_holds_its_file() {
    let batch = 1_u32 << 14;
    for rows in [3_u32, 100_000] {
        let columns = [
            ("node", Type::Text(false), 13),
            ("k", Type::U32(false), 5),
            ("n", Type::U64(false), 5),
            ("x", Type::F64(false), 0),
            ("y", Type::F32(false), 0),
        ];
        for format in [Format::Parquet, Format::Arrow, Format::Csv, Format::Json] {
            let dir = scratch(&format!("room-{format:?}-{rows}"));
            let path = dir.join("t");
            let names = columns.map(|(name, ty, _)| (name, ty));
            let file = File::create(&path).unwrap();
            let mut table =
                TableWriter::create(file, format, &names, &[], &Memory::unlimited()).unwrap();
            for start in (0..rows).step_by(batch as usize) {
                let range = start..rows.min(start + batch);
                let text: Vec<_> = range
                    .clone()
                    .map(|i| Some(format!("node-{i:08}")))
                    .collect();
                let wide: Vec<_> = range.clone().map(|i| Some(u64::from(i))).collect();
                let ids: Vec<_> = range.clone().map(Some).collect();
                let score = |i: u32| f64::from(i).sqrt().fract() / f64::from(rows);
                let reals: Vec<_> = range.clone().map(|i| Some(score(i))).collect();
                let small: Vec<_> = range.map(|i| Some(i as f32 / 7.0)).collect();
                table
                    .write(&[
                        Values::Text(&text),
                        Values::U32(&ids),
                        Values::U64(&wide),
                        Values::F64(&reals),
                        Values::F32(&small),
                    ])
                    .unwrap();
            }
            let written = table.finish().unwrap();
            let (least, room) = format.file_bytes(&columns, u64::from(rows), u64::from(batch));
            let said = format!("{format:?}: {written} bytes, {least:?} and room for {room}");
            assert!(least.get() <= written && written <= room, "{said}");
            let most = written * 3 / 2 + 8192;
            assert!(room <= most, "{said}");
        }
    }
    // As short as they can be: a digit in each column, which the least counts whole; and nulls,
    // `true` and texts without a character, which are longer than it counts in some format.
    const ROWS: usize = 80_000;
    let (digits, small) = (vec![Some(7); ROWS], vec![Some(7); ROWS]);
    let (none, flags) = (vec![None; ROWS], vec![Some(true); ROWS]);
    let texts = vec![Some(String::new()); ROWS];
    let short = [
        ("k", Type::U32(false), 1),
        ("n", Type::U64(false), 1),
        ("none", Type::U64(true), 1),
        ("flag", Type::Bool(false), 0),
        ("text", Type::Text(false), 0),
    ];
    let values = [
        Values::U32(&small),
        Values::U64(&digits),
        Values::U64(&none),
        Values::Bool(&flags),
        Values::Text(&texts),
    ];
    for format in [Format::Parquet, Format::Arrow, Format::Csv, Format::Json] {
        for some in [2, short.len()] {
            let (columns, values) = (&short[..some], &values[..some]);
            let dir = scratch(&format!("room-short-{format:?}-{some}"));
            let names: Vec<_> = columns.iter().map(|&(name, ty, _)| (name, ty)).collect();
            let file = File::create(dir.join("t")).unwrap();
            let mut table =
                TableWriter::create(file, format, &names, &[], &Memory::unlimited()).unwrap();
            table.write(values).unwrap();
            let written = table.finish().unwrap();
            let least = format.file_bytes(columns, ROWS as u64, ROWS as u64).0.get();
            let said = format!("{format:?}, {some} columns: {written} bytes, least {least}");
            assert!(least <= written, "{said}");
            let whole = some == 2 && format != Format::Parquet;
            assert!(!whole || written <= least + 4096, "{said}");
        }
    }
}
