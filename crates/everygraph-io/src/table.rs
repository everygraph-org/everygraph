// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables written to files, in the format their extension names (`--out`,
//! `docs/api-sketch.md` § 5.2): Parquet and Arrow IPC through `arrow-rs`, CSV and
//! JSON by hand. A table is written in batches of rows, so that its size in memory is
//! one batch, whatever the number of rows; a Parquet file takes each batch as a row
//! group. What the writer holds is reserved in the memory budget: its file's buffer and
//! what it keeps of each batch, until the end, and a bound of a batch, before its
//! columns are copied, until it is written. The file is written through an
//! [`AppendSink`], so its bytes not yet on the drive count as memory (the module
//! `written` of this crate).
//!
//! The values of each format: integers and floating-point values as they are; a null
//! is Arrow's and Parquet's null, an empty CSV field, a JSON `null`; a floating-point
//! value that is not finite is written as Rust prints it in CSV (`NaN`, `inf`) and as
//! `null` in JSON, which has no such numbers.

use std::fmt::{self, Write as _};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use arrow_array::builder::StringBuilder;
use arrow_array::{
    ArrayRef, Float32Array, Float64Array, Int64Array, RecordBatch, UInt32Array, UInt64Array,
};
use arrow_schema::{ArrowError, DataType, Field, Schema};
use everygraph_core::{InsufficientBudget, Memory, MemoryKind, Reservation, widen};
use parquet::arrow::ArrowWriter;
use parquet::errors::ParquetError;

use crate::AppendSink;
use crate::sink::APPEND_BUFFER;

/// A file format of tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Apache Parquet: `.parquet`.
    Parquet,
    /// The Arrow IPC file format: `.arrow`, `.feather`, `.ipc`.
    Arrow,
    /// Comma-separated values with a header row (RFC 4180): `.csv`.
    Csv,
    /// One JSON array of objects, one per row: `.json`.
    Json,
}

impl Format {
    /// A bound of the bytes a [`TableWriter`] of `columns` holds while it writes `rows`
    /// rows in batches of at most `batch` rows whose text values take at most `longest`
    /// bytes each, for a plan to count: its file's buffer, a batch, and what it keeps of
    /// each batch until the end.
    #[must_use]
    pub fn bound(self, columns: &[Type], rows: u64, batch: usize, longest: usize) -> u64 {
        let columns = columns
            .iter()
            .map(|&c| (c, batch, batch * longest, longest));
        let (held, kept) = self.batch_bytes(columns);
        widen(APPEND_BUFFER) + held + rows.div_ceil(widen(batch.max(1))) * kept
    }

    /// The bytes that the file of a table of `rows` rows, written in batches of `batch`,
    /// takes, for a plan to compare with the room on its disk: `columns` gives each column's
    /// name, its type and the characters of a value as text, 0 for a real. It is an upper
    /// estimate, made before any value is known: Parquet writes the distinct values of a row
    /// group and an index of 14 bits into them, or fewer of both where values repeat; a real
    /// takes at most 26 characters down to 1e-7 (17 digits after the zeros), and a smaller
    /// one, written without an exponent, more.
    #[must_use]
    pub fn file_bytes(self, columns: &[(&str, Type, u64)], rows: u64, batch: u64) -> u64 {
        let batches = rows.div_ceil(batch.max(1));
        let of = |&(name, ty, text): &(&str, Type, u64)| {
            let name = widen(name.len());
            let (width, characters) = match ty {
                Type::Text(_) => (4 + text, text),
                Type::I64(_) | Type::U64(_) => (8, text),
                Type::U32(_) => (4, text),
                Type::F64 => (8, 26),
                Type::F32 => (4, 17),
            };
            match self {
                // The metadata of a batch, for each column, stays below 1 KiB.
                Self::Parquet => rows * (width + 2) + 1024 * batches,
                Self::Arrow => rows * width + rows.div_ceil(8) + 1024 * batches,
                Self::Csv => rows * (characters + 1) + name + 1,
                // `"name":`, the quotes of a text, and the comma or a brace.
                Self::Json => rows * (name + 3 + characters + 2 + 1),
            }
        };
        let columns: u64 = columns.iter().map(of).sum();
        // The start and the end of a file, and in JSON the braces and the line of a row.
        columns + 4096 + if self == Self::Json { 3 * rows } else { 0 }
    }

    /// Bounds of the bytes a writer holds while it writes a batch of `columns`, each
    /// with its type, rows, bytes of text and longest text value, and of the bytes it
    /// keeps of the batch until the end. Arrow IPC holds the arrays and their message,
    /// which grows in a vector of at most twice its size, beside its old block where a
    /// system resizes a block by a copy; it keeps the place of the message (24 bytes in
    /// a vector that doubles), counted with each column. Parquet holds
    /// the arrays and [`Type::parquet_bytes`]; it keeps the metadata of the row group, for
    /// each column 512 bytes and 192 bytes a page (measured with parquet 58: 0.8 to 1.2
    /// KiB for a column of 3 to 6 pages, 1.7 KiB for 7).
    fn batch_bytes(self, columns: impl Iterator<Item = (Type, usize, usize, usize)>) -> (u64, u64) {
        columns
            .map(|(ty, rows, text, longest)| {
                let array = ty.array_bytes(rows, text);
                let pages = widen(rows.div_ceil(20_000)) + array.div_ceil(1 << 20) + 1;
                match self {
                    Self::Parquet => (
                        array + ty.parquet_bytes(rows, array, longest),
                        512 + 192 * pages,
                    ),
                    Self::Arrow => (4 * array, 48),
                    Self::Csv | Self::Json => (0, 0),
                }
            })
            .fold((0, 0), |(h, k), (held, kept)| (h + held, k + kept))
    }

    /// The extensions, as a message lists them.
    pub const EXTENSIONS: &'static str = ".parquet, .arrow, .csv or .json";

    /// The format that the extension of `path` names, in any case.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "parquet" => Some(Self::Parquet),
            "arrow" | "feather" | "ipc" => Some(Self::Arrow),
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// The type of a column, and whether it may hold nulls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// UTF-8 text.
    Text(bool),
    /// Signed 64-bit integers.
    I64(bool),
    /// Unsigned 64-bit integers.
    U64(bool),
    /// Unsigned 32-bit integers.
    U32(bool),
    /// IEEE 754 binary64.
    F64,
    /// IEEE 754 binary32.
    F32,
}

/// The values of one column in one batch; `None` is a null.
#[derive(Clone, Copy, Debug)]
pub enum Values<'a> {
    /// Text.
    Text(&'a [Option<String>]),
    /// Signed integers.
    I64(&'a [Option<i64>]),
    /// Unsigned integers.
    U64(&'a [Option<u64>]),
    /// Unsigned 32-bit integers, with which rows hold a value (`None`: every row).
    U32(&'a [u32], Option<&'a [bool]>),
    /// binary64.
    F64(&'a [f64]),
    /// binary32.
    F32(&'a [f32]),
}

impl Values<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Text(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::U32(v, _) => v.len(),
            Self::F64(v) => v.len(),
            Self::F32(v) => v.len(),
        }
    }

    /// Its type, as the table's columns name it.
    const fn ty(&self) -> Type {
        match *self {
            Self::Text(_) => Type::Text(true),
            Self::I64(_) => Type::I64(true),
            Self::U64(_) => Type::U64(true),
            Self::U32(_, valid) => Type::U32(valid.is_some()),
            Self::F64(_) => Type::F64,
            Self::F32(_) => Type::F32,
        }
    }

    /// The bytes of its text, and of its longest text value.
    fn text_size(&self) -> (usize, usize) {
        match *self {
            Self::Text(v) => (
                text_bytes(v),
                v.iter().flatten().map(String::len).max().unwrap_or(0),
            ),
            _ => (0, 0),
        }
    }

    fn array(&self) -> ArrayRef {
        match *self {
            Self::Text(v) => {
                let mut text = StringBuilder::with_capacity(v.len(), text_bytes(v));
                text.extend(v.iter().map(Option::as_deref));
                Arc::new(text.finish())
            }
            Self::I64(v) => Arc::new(v.iter().copied().collect::<Int64Array>()),
            Self::U64(v) => Arc::new(v.iter().copied().collect::<UInt64Array>()),
            Self::U32(v, None) => Arc::new(UInt32Array::from_iter_values(v.iter().copied())),
            Self::U32(v, Some(valid)) => Arc::new(
                v.iter()
                    .zip(valid)
                    .map(|(&x, &ok)| ok.then_some(x))
                    .collect::<UInt32Array>(),
            ),
            Self::F64(v) => Arc::new(Float64Array::from_iter_values(v.iter().copied())),
            Self::F32(v) => Arc::new(Float32Array::from_iter_values(v.iter().copied())),
        }
    }

    /// Value `i` as CSV (`json` false) or JSON text.
    fn text(&self, i: usize, json: bool, out: &mut String) {
        let null = if json { "null" } else { "" };
        let _ = match *self {
            Self::Text(v) => {
                match &v[i] {
                    None => out.push_str(null),
                    Some(t) if json => json_string(t, out),
                    Some(t) => csv_field(t, out),
                }
                Ok(())
            }
            Self::I64(v) => match v[i] {
                Some(x) => write!(out, "{x}"),
                None => {
                    out.push_str(null);
                    Ok(())
                }
            },
            Self::U64(v) => match v[i] {
                Some(x) => write!(out, "{x}"),
                None => {
                    out.push_str(null);
                    Ok(())
                }
            },
            Self::U32(_, Some(valid)) if !valid[i] => {
                out.push_str(null);
                Ok(())
            }
            Self::U32(v, _) => write!(out, "{}", v[i]),
            Self::F64(v) if json && !v[i].is_finite() => {
                out.push_str("null");
                Ok(())
            }
            Self::F64(v) => write!(out, "{}", v[i]),
            Self::F32(v) if json && !v[i].is_finite() => {
                out.push_str("null");
                Ok(())
            }
            Self::F32(v) => write!(out, "{}", v[i]),
        };
    }
}

impl Type {
    /// Bytes of the Arrow array of `rows` values with `text` bytes of text in all:
    /// arrow-rs sizes each buffer to a multiple of 64 bytes, and builds a validity for
    /// the values of 64 bits from their nulls.
    fn array_bytes(self, rows: usize, text: usize) -> u64 {
        let buffer = |bytes: usize| widen(bytes.next_multiple_of(64));
        let valid = buffer(rows.div_ceil(8));
        match self {
            Self::Text(_) => buffer(4 * (rows + 1)) + buffer(text) + valid,
            Self::I64(_) | Self::U64(_) => buffer(8 * rows) + valid,
            Self::U32(nullable) => buffer(4 * rows) + if nullable { valid } else { 0 },
            Self::F64 => buffer(8 * rows),
            Self::F32 => buffer(4 * rows),
        }
    }

    /// A bound of the bytes a Parquet writer holds beside the array while it writes
    /// `rows` values of this type, whose array takes `array` bytes, the longest text
    /// value `longest` bytes, as one row group, as `parquet` 58 does: its pages (at most
    /// the array) and the page it makes (at most a page of 1 MiB and the 1,024 values
    /// after which the size is checked); a dictionary of at most `rows` values, every
    /// value distinct: its hash table (9 bytes a slot, at least 8,192 slots and twice
    /// the values), its values (their width; a range of 16 bytes for text), the keys of
    /// a page (8 bytes, at most 21,024), each grown by doubling and held beside its old
    /// block while it moves, and for text its bytes, closed at the size of a page. The
    /// buffers of a fixed size fit in the copy counted for the first hash table, which is
    /// never copied. The unit test below checks the bound against what `parquet` reports, the heap
    /// test against the heap.
    fn parquet_bytes(self, rows: usize, array: u64, longest: usize) -> u64 {
        let (width, slot) = match self {
            Self::Text(_) => (4 + longest, 16),
            Self::I64(_) | Self::U64(_) | Self::F64 => (8, 8),
            Self::U32(_) | Self::F32 => (4, 4),
        };
        let page = array.min(widen((1 << 20) + 1024 * width));
        let grown = |bytes: usize| widen(bytes) * 3 / 2;
        let slots = (2 * rows.next_power_of_two()).max(8192);
        let dictionary = grown(9 * slots)
            + grown(slot * rows.next_power_of_two())
            + grown(8 * rows.min(21_024).next_power_of_two())
            + if matches!(self, Self::Text(_)) {
                3 * page
            } else {
                0
            };
        array + page + dictionary
    }
}

fn text_bytes(text: &[Option<String>]) -> usize {
    text.iter().flatten().map(String::len).sum()
}

fn json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A text as a field of CSV, quoted when a reader would not give it back as it is without:
/// it holds a delimiter, a quote or a line end; it starts or ends with a blank, which many
/// readers take off, `everygraph_ingest::text` among them; or it is empty, which is a null.
fn csv_field(text: &str, out: &mut String) {
    let blank = [' ', '\t'];
    if text.contains([',', '"', '\n', '\r'])
        || text.starts_with(blank)
        || text.ends_with(blank)
        || text.is_empty()
    {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

/// Why a batch was not written.
#[derive(Debug)]
pub enum TableError {
    /// The memory budget has no room for the batch: nothing of it was written.
    Memory(InsufficientBudget),
    /// The batch does not match the table ([`io::ErrorKind::InvalidInput`]), or writing
    /// to the file failed.
    Io(io::Error),
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(refused) => refused.fmt(f),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for TableError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Memory(refused) => Some(refused),
            Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for TableError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

enum Sink {
    Parquet(ArrowWriter<AppendSink>),
    Arrow(arrow_ipc::writer::FileWriter<AppendSink>),
    Text {
        out: AppendSink,
        json: bool,
        rows: u64,
    },
}

/// A table being written to a file.
pub struct TableWriter {
    sink: Sink,
    names: Vec<String>,
    schema: Arc<Schema>,
    /// The file's buffer, and what the writer keeps of each batch.
    held: Reservation,
}

impl std::fmt::Debug for TableWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableWriter")
            .field("names", &self.names)
            .finish_non_exhaustive()
    }
}

fn batch(schema: &Arc<Schema>, columns: &[Values<'_>]) -> io::Result<RecordBatch> {
    let arrays: Vec<ArrayRef> = columns.iter().map(Values::array).collect();
    RecordBatch::try_new(Arc::clone(schema), arrays).map_err(from_arrow)
}

fn other(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(e)
}

fn from_parquet(e: ParquetError) -> io::Error {
    match e {
        ParquetError::External(e) => match e.downcast::<io::Error>() {
            Ok(e) => *e,
            Err(e) => io::Error::other(e),
        },
        e => other(e),
    }
}

fn from_arrow(e: ArrowError) -> io::Error {
    match e {
        ArrowError::IoError(_, e) => e,
        e => other(e),
    }
}

impl TableWriter {
    /// Creates the table `file` in `format`, with the columns `columns`; what it holds is
    /// reserved in `memory`.
    ///
    /// # Errors
    ///
    /// [`TableError::Memory`] when the budget has no room for the file's buffer; writing
    /// to the file failed, or a live `MmapSource` of this process maps it
    /// ([`io::ErrorKind::ResourceBusy`]).
    pub fn create(
        file: File,
        format: Format,
        columns: &[(&str, Type)],
        memory: &Memory,
    ) -> Result<Self, TableError> {
        let held = memory
            .reserve(
                "a table's file",
                MemoryKind::Anonymous,
                widen(APPEND_BUFFER),
            )
            .map_err(TableError::Memory)?;
        let fields: Vec<Field> = columns
            .iter()
            .map(|&(name, ty)| {
                let (data, nullable) = match ty {
                    Type::Text(nullable) => (DataType::Utf8, nullable),
                    Type::I64(nullable) => (DataType::Int64, nullable),
                    Type::U64(nullable) => (DataType::UInt64, nullable),
                    Type::U32(nullable) => (DataType::UInt32, nullable),
                    Type::F64 => (DataType::Float64, false),
                    Type::F32 => (DataType::Float32, false),
                };
                Field::new(name, data, nullable)
            })
            .collect();
        let schema = Arc::new(Schema::new(fields));
        let names: Vec<String> = columns.iter().map(|(n, _)| (*n).to_owned()).collect();
        let mut out = AppendSink::from_file(file)?;
        let sink = match format {
            Format::Parquet => Sink::Parquet(
                ArrowWriter::try_new(out, Arc::clone(&schema), None).map_err(from_parquet)?,
            ),
            Format::Arrow => Sink::Arrow(
                arrow_ipc::writer::FileWriter::try_new(out, &schema).map_err(from_arrow)?,
            ),
            Format::Csv | Format::Json => {
                let json = format == Format::Json;
                if json {
                    out.write_all(b"[")?;
                } else {
                    let mut header = String::new();
                    for (i, name) in names.iter().enumerate() {
                        if i > 0 {
                            header.push(',');
                        }
                        csv_field(name, &mut header);
                    }
                    header.push('\n');
                    out.write_all(header.as_bytes())?;
                }
                Sink::Text { out, json, rows: 0 }
            }
        };
        Ok(Self {
            sink,
            names,
            schema,
            held,
        })
    }

    /// Appends one batch: one slice per column, all of the same length, in the order of
    /// [`create`](Self::create). A bound of its copy as Arrow columns and of their
    /// encoding is reserved in the table's memory before it is written.
    ///
    /// # Errors
    ///
    /// [`TableError::Memory`] when the budget has no room for it;
    /// [`io::ErrorKind::InvalidInput`] for columns that do not match the table's;
    /// writing to the file failed.
    pub fn write(&mut self, columns: &[Values<'_>]) -> Result<(), TableError> {
        let rows = columns.first().map_or(0, Values::len);
        if columns.len() != self.names.len() || columns.iter().any(|c| c.len() != rows) {
            return Err(TableError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a batch whose columns are not those of the table",
            )));
        }
        let format = match self.sink {
            Sink::Parquet(_) => Format::Parquet,
            Sink::Arrow(_) => Format::Arrow,
            Sink::Text { .. } => Format::Csv,
        };
        let (holds, kept) = format.batch_bytes(columns.iter().map(|c| {
            let (text, longest) = c.text_size();
            (c.ty(), rows, text, longest)
        }));
        self.held.try_grow(kept).map_err(TableError::Memory)?;
        let _batch = self
            .held
            .memory()
            .reserve("a batch of the table", MemoryKind::Anonymous, holds)
            .map_err(|e| {
                self.held.shrink(kept);
                TableError::Memory(e)
            })?;
        match &mut self.sink {
            Sink::Parquet(w) => Ok(w
                .write(&batch(&self.schema, columns)?)
                .and_then(|()| w.flush())
                .map_err(from_parquet)?),
            Sink::Arrow(w) => Ok(w
                .write(&batch(&self.schema, columns)?)
                .map_err(from_arrow)?),
            Sink::Text {
                out,
                json,
                rows: written,
            } => {
                let mut line = String::new();
                for i in 0..rows {
                    line.clear();
                    if *json {
                        line.push_str(if *written == 0 { "\n{" } else { ",\n{" });
                        for (k, (name, values)) in self.names.iter().zip(columns).enumerate() {
                            if k > 0 {
                                line.push(',');
                            }
                            json_string(name, &mut line);
                            line.push(':');
                            values.text(i, true, &mut line);
                        }
                        line.push('}');
                    } else {
                        for (k, values) in columns.iter().enumerate() {
                            if k > 0 {
                                line.push(',');
                            }
                            values.text(i, false, &mut line);
                        }
                        line.push('\n');
                    }
                    out.write_all(line.as_bytes())?;
                    *written += 1;
                }
                Ok(())
            }
        }
    }

    /// Writes the end of the table and makes it durable; returns its bytes.
    ///
    /// # Errors
    ///
    /// Writing or syncing the file failed.
    pub fn finish(mut self) -> io::Result<u64> {
        match &mut self.sink {
            Sink::Parquet(w) => {
                w.finish().map_err(from_parquet)?;
                w.inner_mut().sync()
            }
            Sink::Arrow(w) => {
                w.finish().map_err(from_arrow)?;
                w.get_mut().sync()
            }
            Sink::Text { out, json, .. } => {
                if *json {
                    out.write_all(b"\n]\n")?;
                }
                out.sync()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Columns of every type, `rows` rows from row `first`: values distinct or repeated
    /// (`spread`), text of 8-character or URL-like identifiers.
    struct Columns {
        text: Vec<Option<String>>,
        signed: Vec<Option<i64>>,
        unsigned: Vec<Option<u64>>,
        ids: Vec<u32>,
        valid: Vec<bool>,
        reals: Vec<f64>,
        small: Vec<f32>,
    }

    impl Columns {
        fn new(first: u32, rows: u32, spread: u32, url: bool) -> Self {
            let value = |i: u32| (first + i) / spread;
            Self {
                text: (0..rows)
                    .map(|i| {
                        (i % 7 != 0).then(|| match url {
                            true => format!("https://example.org/u/{}", value(i)),
                            false => format!("{:08}", value(i)),
                        })
                    })
                    .collect(),
                signed: (0..rows).map(|i| Some(i64::from(value(i)))).collect(),
                unsigned: (0..rows)
                    .map(|i| (i % 3 != 0).then_some(u64::from(value(i))))
                    .collect(),
                ids: (0..rows).map(value).collect(),
                valid: (0..rows).map(|i| i % 5 != 0).collect(),
                reals: (0..rows).map(|i| f64::from(value(i)) * 0.37).collect(),
                small: (0..rows).map(|i| (value(i) % 1000) as f32).collect(),
            }
        }

        fn all(&self) -> [Values<'_>; 7] {
            [
                Values::Text(&self.text),
                Values::I64(&self.signed),
                Values::U64(&self.unsigned),
                Values::U32(&self.ids, Some(&self.valid)),
                Values::U32(&self.ids, None),
                Values::F64(&self.reals),
                Values::F32(&self.small),
            ]
        }
    }

    /// The bytes a batch reserves are those of arrow-rs's arrays, and bound what
    /// `parquet` reports it holds when it encodes them as a row group: for each type,
    /// distinct and repeated values, short and URL-like text, row counts on both sides of
    /// a power of two.
    #[test]
    fn a_batch_reserves_its_arrays_and_their_parquet_encoding() {
        let counts = [
            0_u32,
            1,
            100,
            1 << 14,
            16_385,
            20_001,
            38_884,
            40_000,
            1 << 16,
        ];
        for (rows, spread, url) in counts
            .into_iter()
            .flat_map(|r| [(r, 1, false), (r, 64, false), (r, 1, true)])
        {
            let columns = Columns::new(0, rows, spread, url);
            for (k, values) in columns.all().into_iter().enumerate() {
                let case = format!("column {k}, {rows} rows, spread {spread}, url {url}");
                let array = values.array();
                let (text, longest) = values.text_size();
                let ours = values.ty().array_bytes(rows as usize, text);
                // Each of its at most three buffers is rounded up to 64 bytes, and
                // arrow-rs drops the validity of a column without a null.
                let arrow = array.get_buffer_memory_size() as u64;
                let most = arrow + u64::from(rows).div_ceil(8) + 3 * 64;
                assert!(arrow <= ours && ours <= most, "{case}: {ours} for {arrow}");
                let field = Field::new("c", array.data_type().clone(), true);
                let schema = Arc::new(Schema::new(vec![field]));
                let mut parquet =
                    ArrowWriter::try_new(Vec::new(), Arc::clone(&schema), None).unwrap();
                let batch = RecordBatch::try_new(Arc::clone(&schema), vec![array]);
                parquet.write(&batch.unwrap()).unwrap();
                let held = parquet.memory_size() as u64;
                let bound = values.ty().parquet_bytes(rows as usize, ours, longest);
                assert!(held <= bound, "{case}: {held} held, bound {bound}");
            }
        }
    }

    #[test]
    fn formats_follow_the_extension() {
        assert_eq!(Format::of(Path::new("a/pr.parquet")), Some(Format::Parquet));
        assert_eq!(Format::of(Path::new("pr.Arrow")), Some(Format::Arrow));
        assert_eq!(Format::of(Path::new("pr.csv")), Some(Format::Csv));
        assert_eq!(Format::of(Path::new("pr.json")), Some(Format::Json));
        assert_eq!(Format::of(Path::new("pr.txt")), None);
        assert_eq!(Format::of(Path::new("pr")), None);
    }

    #[test]
    fn text_values_are_escaped() {
        let mut out = String::new();
        csv_field("a,\"b\"", &mut out);
        assert_eq!(out, "\"a,\"\"b\"\"\"");
        out.clear();
        for text in ["", " a", "a\t", "a b", "#a"] {
            csv_field(text, &mut out);
            out.push(',');
        }
        assert_eq!(out, "\"\",\" a\",\"a\t\",a b,#a,");
        out.clear();
        json_string("a\"\n\u{1}", &mut out);
        assert_eq!(out, r#""a\"\n\u0001""#);
        out.clear();
        Values::F64(&[f64::NAN]).text(0, true, &mut out);
        Values::U32(&[7, u32::MAX], Some(&[true, false])).text(1, true, &mut out);
        Values::U32(&[7, u32::MAX], Some(&[true, false])).text(0, false, &mut out);
        assert_eq!(out, "nullnull7");
    }
}
