// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Parquet reader on untrusted bytes: it must never panic, never hold
//! more than its budget, and a size the file declares must not become an allocation
//! (`docs/research/sota-testing.md`, challenge 10).
//!
//! The first byte picks the mode:
//! - even: the rest is the file;
//! - odd: the rest describes a valid file, which is then damaged. Its first bytes choose
//!   the writer's options and the table (module `table`); the bytes after them are
//!   pairs (position, value) written over the file.

use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_ingest::parquet::{ParquetOptions, ParquetReader};
use everygraph_ingest::text::{Batch, OnInvalid};
use parquet::basic::{Compression, Encoding, GzipLevel};
use parquet::column::writer::ColumnWriter;
use parquet::data_type::ByteArray;
use parquet::file::properties::{WriterProperties, WriterVersion};
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::ColumnPath;

/// The reader's budget: a fixed part for the buffers of a step (32,768 rows of a few
/// columns) and of the page cursors, and a part per input byte for the pages, which a
/// codec expands (zstd up to 32,768 times, but a page past the budget is refused before
/// it is allocated).
const BUDGET: Linear = Linear {
    per_byte: 4096,
    fixed: 24 << 20,
};

/// Rows read per input byte at most: a run-length encoding makes many rows of a few
/// bytes, and the reader's work is linear in the rows the file declares. The reader
/// bounds them at 32,768 per byte of a page (module docs of `everygraph_ingest::parquet`);
/// the target bounds them tighter, so that an input runs in milliseconds: a file that
/// declares more is opened, not read.
const ROWS_PER_BYTE: u64 = 1 << 10;

pub const TARGET: Target = Target {
    name: "parquet",
    run,
    // Work: rows read, over three reads.
    work: Linear {
        per_byte: 3 * ROWS_PER_BYTE,
        fixed: 1 << 16,
    },
    // Heap: the budget, and what the harness and the parallel facade hold beside it.
    heap: Linear {
        per_byte: BUDGET.per_byte,
        fixed: BUDGET.fixed + (8 << 20),
    },
    file: None,
};

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    let (file, options) = if mode % 2 == 0 {
        let options = ParquetOptions {
            on_invalid: OnInvalid::Skip,
            ..ParquetOptions::default()
        };
        (rest.to_vec(), options)
    } else {
        damaged(rest)
    };
    let budget = BUDGET.per_byte * (bytes.len() as u64 + 1) + BUDGET.fixed;
    let memory = Memory::from(Arc::new(Budget::new(budget)));
    let reader = match ParquetReader::open(MemorySource::new(file), &options, &memory) {
        Ok(reader) => reader,
        Err(e) => return seen.see(&e.to_string()),
    };
    let rows = reader.layout().rows;
    seen.see(reader.layout());
    if rows > ROWS_PER_BYTE * bytes.len() as u64 {
        return;
    }
    // A second read gives the same rows; so does a read row group by row group.
    let first = reader.read(&memory, Batch::len).map(|o| o.summary);
    let second = reader.read(&memory, Batch::len).map(|o| o.summary);
    seen.work(usize::try_from(rows.saturating_mul(3)).unwrap_or(usize::MAX));
    seen.see(&first);
    assert_eq!(first.as_ref().ok(), second.as_ref().ok());
    let groups: Result<Vec<_>, _> = (0..reader.layout().row_groups)
        .map(|g| reader.read_row_group(g, &memory, &mut |_| {}))
        .collect();
    if let (Ok(first), Ok(groups)) = (&first, groups) {
        assert_eq!(reader.summarize(groups).ok().as_ref(), Some(first));
    }
}

/// A file written from the first bytes of `bytes` and damaged by the rest, with the
/// options that read its columns.
fn damaged(bytes: &[u8]) -> (Vec<u8>, ParquetOptions) {
    let byte = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let shape = byte(0);
    let rows = usize::from(byte(1)) * 4;
    let strings = shape & 1 == 1;
    let optional = shape & 2 == 2;
    let compression = match (shape >> 2) % 3 {
        0 => Compression::UNCOMPRESSED,
        1 => Compression::SNAPPY,
        _ => Compression::GZIP(GzipLevel::default()),
    };
    let rep = if optional { "optional" } else { "required" };
    let id = if strings { "binary" } else { "int64" };
    let schema = format!(
        "message t {{ {rep} {id} src; {rep} {id} dst; {rep} double w; {rep} binary k (STRING); }}"
    );
    let mut props = WriterProperties::builder()
        .set_compression(compression)
        .set_writer_version(if shape & 16 == 16 {
            WriterVersion::PARQUET_2_0
        } else {
            WriterVersion::PARQUET_1_0
        })
        .set_dictionary_enabled(shape & 32 == 32)
        .set_data_page_row_count_limit(usize::from(byte(2) % 64) + 1)
        .set_write_batch_size(usize::from(byte(2) % 64) + 1)
        .set_max_row_group_row_count(Some(usize::from(byte(3)) + 1));
    if shape & 64 == 64 {
        let path = |name: &str| ColumnPath::new(vec![name.to_owned()]);
        let ids = if strings {
            Encoding::DELTA_BYTE_ARRAY
        } else {
            Encoding::DELTA_BINARY_PACKED
        };
        props = props
            .set_column_encoding(path("src"), ids)
            .set_column_encoding(path("w"), Encoding::BYTE_STREAM_SPLIT)
            .set_column_encoding(path("k"), Encoding::DELTA_LENGTH_BYTE_ARRAY);
    }
    let value = |i: usize, k: usize| u64::from(byte(4 + (i * 4 + k) % 64));
    let present = |i: usize| !optional || value(i, 3) % 7 != 0;
    let levels: Vec<i16> = (0..rows).map(|i| i16::from(present(i))).collect();
    let mut writer = SerializedFileWriter::new(
        Vec::new(),
        Arc::new(parse_message_type(&schema).expect("a valid schema")),
        Arc::new(props.build()),
    )
    .expect("a writer");
    let mut group = writer.next_row_group().expect("a row group");
    let mut column = 0;
    while let Some(mut col) = group.next_column().expect("a column") {
        let kept = (0..rows).filter(|&i| present(i));
        let levels = optional.then_some(&levels[..]);
        match col.untyped() {
            ColumnWriter::Int64ColumnWriter(w) => {
                let v: Vec<i64> = kept.map(|i| value(i, column) as i64 - 8).collect();
                w.write_batch(&v, levels, None).expect("written");
            }
            ColumnWriter::DoubleColumnWriter(w) => {
                let v: Vec<f64> = kept.map(|i| value(i, column) as f64 / 3.0).collect();
                w.write_batch(&v, levels, None).expect("written");
            }
            ColumnWriter::ByteArrayColumnWriter(w) => {
                let v: Vec<ByteArray> = kept
                    .map(|i| ByteArray::from(vec![b'a'; (value(i, column) % 9) as usize]))
                    .collect();
                w.write_batch(&v, levels, None).expect("written");
            }
            _ => unreachable!("the schema's types"),
        }
        col.close().expect("closed");
        column += 1;
    }
    group.close().expect("closed");
    let mut file = writer.into_inner().expect("a file");
    for &[low, high, value] in bytes.get(68..).unwrap_or_default().as_chunks::<3>().0 {
        let at = usize::from(u16::from_le_bytes([low, high]));
        if !file.is_empty() {
            let len = file.len();
            file[at % len] = value;
        }
    }
    let options = ParquetOptions {
        weight: Some("w".to_owned()),
        kind: Some("k".to_owned()),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    (file, options)
}
