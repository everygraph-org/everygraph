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
//! `null` in JSON, which has no such numbers; a time is Arrow's and Parquet's timestamp in UTC,
//! and ISO 8601 text in CSV and JSON ([`TimeForm`]).

mod time;

use std::fmt::{self, Write as _};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use arrow_array::builder::StringBuilder;
use arrow_array::{
    ArrayRef, BooleanArray, Float32Array, Float64Array, Int64Array, RecordBatch,
    TimestampMicrosecondArray, TimestampMillisecondArray, TimestampNanosecondArray,
    TimestampSecondArray, UInt32Array, UInt64Array,
};
use arrow_schema::{ArrowError, DataType, Field, Schema};
use everygraph_core::{InsufficientBudget, Memory, MemoryKind, Reservation, Sure, widen};
use parquet::arrow::ArrowWriter;
use parquet::errors::ParquetError;
use parquet::file::metadata::KeyValue;

use crate::AppendSink;
use crate::sink::APPEND_BUFFER;
pub use time::{TimeForm, TimeUnit};

/// The rows after which `parquet` closes a page, and its bytes: also those of a dictionary.
const PAGE_ROWS: u64 = 20_000;
const PAGE_BYTES: u64 = 1 << 20;
/// The time zone of every column of times.
const UTC: &str = "UTC";

/// The fewest bytes that a file takes, and about the most.
pub type FileSize = (Sure<u64>, u64);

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
        let (batch, longest) = (widen(batch), widen(longest));
        let columns = columns
            .iter()
            .map(|&c| (c, batch, batch.saturating_mul(longest), longest));
        let (held, kept) = self.batch_bytes(columns);
        widen(APPEND_BUFFER) + held + rows.div_ceil(batch.max(1)) * kept
    }

    /// The bytes that the file of a table of `rows` rows, written in batches of `batch`,
    /// takes, for a plan to compare with the room on its disk: `columns` gives each column's
    /// name, its type and the characters of a value as text, 0 for a real. No value is known yet:
    /// - the fewest bytes, of values as short as they can be. In Parquet none: values that repeat
    ///   take next to nothing;
    /// - about the most. Parquet writes the distinct values of a row group and an index of 14 bits
    ///   into them, or fewer of both where values repeat; a real takes at most 26 characters down
    ///   to 1e-7 (17 digits after the zeros), and a smaller one, written without an exponent, more.
    #[must_use]
    pub fn file_bytes(
        self,
        columns: &[(impl AsRef<str>, Type, u64)],
        rows: u64,
        batch: u64,
    ) -> FileSize {
        let batches = rows.div_ceil(batch.max(1));
        let of = |(name, ty, text): &(_, Type, u64)| {
            let (name, text) = (widen(AsRef::<str>::as_ref(name).len()), *text);
            let ((fixed, nullable), of_text) = (ty.width(), matches!(ty, Type::Text(_)));
            let width = fixed + if of_text { text } else { 0 };
            let characters = match *ty {
                Type::Text(_) | Type::I64(_) | Type::U64(_) | Type::U32(_) => text,
                Type::Time(form, _) => form.characters(),
                Type::F64(_) => 26,
                Type::F32(_) => 17,
                Type::Bool(_) => 5,
            };
            match self {
                // The metadata of a batch, for each column, stays below 1 KiB.
                Self::Parquet => [0, rows * (width + 2) + 1024 * batches],
                Self::Arrow => {
                    let bits = matches!(ty, Type::Bool(_));
                    let least = if bits { rows / 8 } else { rows * fixed };
                    [least, rows * width + rows.div_ceil(8) + 1024 * batches]
                }
                // A null has no character, and any other value one or more.
                Self::Csv => [u64::from(!nullable), characters]
                    .map(|characters| rows * (characters + 1) + name + 1),
                // `"name":`, the quotes of a text, and the comma or a brace.
                Self::Json => [1, characters + 2].map(|value| rows * (name + 3 + value + 1)),
            }
        };
        let [least, most] = columns
            .iter()
            .map(of)
            .fold([0; 2], |[least, most], of| [least + of[0], most + of[1]]);
        // The braces and the line of a row in JSON; the start and the end of a file.
        let of_rows = if self == Self::Json { 3 * rows } else { 0 };
        (Sure::counted(least + of_rows), most + of_rows + 4096)
    }

    /// Bounds of the bytes a writer holds while it writes a batch of `columns`, each
    /// with its type, rows, bytes of text and longest text value, and of the bytes it
    /// keeps of the batch until the end. Arrow IPC holds the arrays and their message,
    /// which grows in a vector of at most twice its size, beside its old block where a
    /// system resizes a block by a copy; it keeps the place of the message (24 bytes in
    /// a vector that doubles), counted with each column. Parquet holds the arrays, the
    /// encoders of all the columns, and beside them what the one that is encoded takes
    /// ([`Type::encoder`]); it keeps the metadata of the row group, for each column 512 bytes
    /// and 192 bytes a page (measured with parquet 58: 0.8 to 1.2 KiB for a column of 3 to 6
    /// pages, 1.7 KiB for 7).
    fn batch_bytes(self, columns: impl Iterator<Item = (Type, u64, u64, u64)>) -> (u64, u64) {
        let (mut held, mut kept, mut encoding) = (0, 0, 0);
        for (ty, rows, text, longest) in columns {
            let array = ty.array_bytes(rows, text);
            match self {
                Self::Parquet => {
                    let pages = rows.div_ceil(PAGE_ROWS) + array.div_ceil(PAGE_BYTES) + 1;
                    let (encoder, beside) = ty.encoder(rows, text, longest);
                    held += array + encoder + 1024 * pages;
                    encoding = encoding.max(beside);
                    kept += 512 + 192 * pages;
                }
                Self::Arrow => {
                    held += 4 * array;
                    kept += 48;
                }
                Self::Csv | Self::Json => {}
            }
        }
        (held + encoding, kept)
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
    F64(bool),
    /// IEEE 754 binary32.
    F32(bool),
    /// `true` or `false`.
    Bool(bool),
    /// Times in UTC.
    Time(TimeForm, bool),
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
    /// Unsigned 32-bit integers.
    U32(&'a [Option<u32>]),
    /// binary64.
    F64(&'a [Option<f64>]),
    /// binary32.
    F32(&'a [Option<f32>]),
    /// `true` or `false`.
    Bool(&'a [Option<bool>]),
    /// Times.
    Time(TimeForm, &'a [Option<i64>]),
}

impl Values<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Text(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::U32(v) => v.len(),
            Self::F64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::Bool(v) => v.len(),
            Self::Time(_, v) => v.len(),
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
            Self::U32(v) => Arc::new(v.iter().copied().collect::<UInt32Array>()),
            Self::F64(v) => Arc::new(v.iter().copied().collect::<Float64Array>()),
            Self::F32(v) => Arc::new(v.iter().copied().collect::<Float32Array>()),
            Self::Bool(v) => Arc::new(v.iter().copied().collect::<BooleanArray>()),
            Self::Time(form, v) => {
                macro_rules! times {
                    ($array:ty) => {
                        Arc::new(v.iter().copied().collect::<$array>().with_timezone(UTC))
                    };
                }
                match form.unit() {
                    TimeUnit::Second => times!(TimestampSecondArray),
                    TimeUnit::Millisecond => times!(TimestampMillisecondArray),
                    TimeUnit::Microsecond => times!(TimestampMicrosecondArray),
                    TimeUnit::Nanosecond => times!(TimestampNanosecondArray),
                }
            }
        }
    }

    /// Value `i` as CSV (`json` false) or JSON text.
    fn text(&self, i: usize, json: bool, out: &mut String) {
        fn show(value: Option<impl fmt::Display>, json: bool, out: &mut String) {
            let _ = match value {
                Some(value) => write!(out, "{value}"),
                None => out.write_str(if json { "null" } else { "" }),
            };
        }
        match *self {
            Self::Text(v) => match &v[i] {
                Some(text) if json => json_string(text, out),
                Some(text) => csv_field(text, out),
                None => show(None::<&str>, json, out),
            },
            Self::I64(v) => show(v[i], json, out),
            Self::U64(v) => show(v[i], json, out),
            Self::U32(v) => show(v[i], json, out),
            // JSON has no number that is not finite.
            Self::F64(v) => show(v[i].filter(|x| !json || x.is_finite()), json, out),
            Self::F32(v) => show(v[i].filter(|x| !json || x.is_finite()), json, out),
            Self::Bool(v) => show(v[i], json, out),
            Self::Time(form, v) => {
                let quote = if json && v[i].is_some() { "\"" } else { "" };
                out.push_str(quote);
                show(v[i].map(|time| form.text(time)), json, out);
                out.push_str(quote);
            }
        }
    }
}

impl Type {
    /// The bytes of a value in a file of fixed widths, of a text those of its length, and whether
    /// the column may hold nulls.
    const fn width(self) -> (u64, bool) {
        match self {
            Self::I64(nullable)
            | Self::U64(nullable)
            | Self::F64(nullable)
            | Self::Time(_, nullable) => (8, nullable),
            Self::Text(nullable) | Self::U32(nullable) | Self::F32(nullable) => (4, nullable),
            Self::Bool(nullable) => (1, nullable),
        }
    }

    /// Bytes of the Arrow array of `rows` values with `text` bytes of text in all:
    /// arrow-rs sizes each buffer to a multiple of 64 bytes, and builds a validity from the
    /// nulls.
    fn array_bytes(self, rows: u64, text: u64) -> u64 {
        let buffer = |bytes: u64| bytes.next_multiple_of(64);
        let valid = buffer(rows.div_ceil(8));
        match self {
            Self::Text(_) => buffer(4 * (rows + 1)) + buffer(text) + valid,
            Self::I64(_) | Self::U64(_) | Self::F64(_) | Self::Time(..) => buffer(8 * rows) + valid,
            Self::U32(_) | Self::F32(_) => buffer(4 * rows) + valid,
            Self::Bool(_) => 2 * valid,
        }
    }

    /// Bounds of what the encoder of a Parquet column holds, as `parquet` 58 writes a row
    /// group of `rows` values of this type, with `text` bytes of text in all, the longest of
    /// `longest` bytes: from its first value to the end of the row group, and beside that
    /// while its values are encoded, one column after another.
    ///
    /// It keeps a dictionary of the distinct values, here every value, until that has the
    /// bytes of a page: a hash table of 9 bytes a slot, which starts at 8,192 slots and
    /// doubles past 7/8 of them; the values, of 4 or 8 bytes, or for text their page and a
    /// range of 16 bytes each; the keys of the rows of a page, of 8 bytes; and the pages of
    /// keys, as wide as the dictionary needs. The rows after a full dictionary are in pages of
    /// their values. Each vector doubles as it grows, and keeps its room.
    ///
    /// Beside it are the positions of the values that are not null, of 8 bytes a row, and the
    /// levels, of 2 bytes, of a column that can hold a null; and the old block of what grows,
    /// the largest of them: the hash table, always (the first one has none, and its place is
    /// for the small buffers), or a page of text, where the system copies a block to resize it.
    fn encoder(self, rows: u64, text: u64, longest: u64) -> (u64, u64) {
        // The rows that a page has at the most: it is looked at every 1,024.
        const ROWS: u64 = PAGE_ROWS + 1024;
        // The bytes of a value in a page, at the most, and in the vector of the dictionary.
        let (width, nullable) = self.width();
        let (width, slot) = match self {
            Self::Text(_) => (width + longest, 16),
            _ => (width, width),
        };
        let levels = rows * if nullable { 10 } else { 8 };
        if let Self::Bool(_) = self {
            // Bits have no dictionary: their pages, the buffer that fills one, and beside them
            // a copy of the values that are not null, of a byte each.
            return (2 * rows.div_ceil(8), levels + rows);
        }
        let is_text = matches!(self, Self::Text(_));
        let plain = if is_text {
            4 * rows + text
        } else {
            width * rows
        };
        let page = plain.min(PAGE_BYTES + 1024 * width);
        let distinct = if is_text { rows } else { page / width };
        let table = 9 * (distinct * 8 / 7).next_power_of_two().max(8192);
        let values = slot * distinct.next_power_of_two();
        let keys = 8 * rows.min(ROWS).next_power_of_two();
        let key_bits = u64::from(u64::BITS - distinct.leading_zeros()) + 1;
        // The dictionary of the others makes its page at the end, in the place of the arrays.
        let text_page = if is_text { page } else { 0 };
        let dictionary = table + values + keys + 2 * text_page + rows * key_bits / 8;
        let growing = dictionary + text_page.max(table / 2);
        let (mut held, mut filled) = (dictionary, 0);
        if plain >= PAGE_BYTES {
            // A full dictionary is written: its page and those of its keys, those of the
            // values after it, and in place of the last the buffer that fills it, which
            // is copied to it in the end.
            let rest = plain - PAGE_BYTES;
            filled = rest.min(ROWS * width).min(page);
            let pages = page.max(2 * text_page) + distinct * key_bits / 8 + rest;
            held = held.max(pages + filled);
        }
        (held, levels + filled.max(growing.saturating_sub(held)))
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
/// readers take off, `everygraph_ingest::text` among them; it is empty, which is a null; or it has
/// neither a letter nor a digit, as the line that a table draws under its names.
fn csv_field(text: &str, out: &mut String) {
    let blank = [' ', '\t'];
    if text.contains([',', '"', '\n', '\r'])
        || text.starts_with(blank)
        || text.ends_with(blank)
        || !text.contains(char::is_alphanumeric)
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
    columns: Vec<(String, Type)>,
    schema: Arc<Schema>,
    /// The file's buffer, and what the writer keeps of each batch.
    held: Reservation,
}

impl std::fmt::Debug for TableWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableWriter")
            .field("columns", &self.columns)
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
    /// reserved in `memory`. A file of Parquet or of Arrow has what is `said` of it, a value by
    /// its key, in the metadata of its schema, and Parquet beside it, for a reader that knows no
    /// Arrow. CSV and JSON have none.
    ///
    /// # Errors
    ///
    /// [`TableError::Memory`] when the budget has no room for the file's buffer; writing
    /// to the file failed, or a live `MmapSource` of this process maps it
    /// ([`io::ErrorKind::ResourceBusy`]).
    pub fn create(
        file: File,
        format: Format,
        columns: &[(impl AsRef<str>, Type)],
        said: &[(&str, &str)],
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
            .map(|(name, ty)| {
                let (data, nullable) = match *ty {
                    Type::Text(nullable) => (DataType::Utf8, nullable),
                    Type::I64(nullable) => (DataType::Int64, nullable),
                    Type::U64(nullable) => (DataType::UInt64, nullable),
                    Type::U32(nullable) => (DataType::UInt32, nullable),
                    Type::F64(nullable) => (DataType::Float64, nullable),
                    Type::F32(nullable) => (DataType::Float32, nullable),
                    Type::Bool(nullable) => (DataType::Boolean, nullable),
                    Type::Time(form, nullable) => {
                        (DataType::Timestamp(form.unit(), Some(UTC.into())), nullable)
                    }
                };
                Field::new(name.as_ref(), data, nullable)
            })
            .collect();
        let said = || {
            said.iter()
                .map(|&(key, value)| (key.to_owned(), value.to_owned()))
        };
        let schema = Arc::new(Schema::new(fields).with_metadata(said().collect()));
        let columns: Vec<_> = (columns.iter())
            .map(|(name, ty)| (name.as_ref().to_owned(), *ty))
            .collect();
        let mut out = AppendSink::from_file(file)?;
        let sink = match format {
            Format::Parquet => {
                let writer = ArrowWriter::try_new(out, Arc::clone(&schema), None);
                let mut writer = writer.map_err(from_parquet)?;
                for (key, value) in said() {
                    writer.append_key_value_metadata(KeyValue::new(key, value));
                }
                Sink::Parquet(writer)
            }
            Format::Arrow => Sink::Arrow(
                arrow_ipc::writer::FileWriter::try_new(out, &schema).map_err(from_arrow)?,
            ),
            Format::Csv | Format::Json => {
                let json = format == Format::Json;
                if json {
                    out.write_all(b"[")?;
                } else {
                    let mut header = String::new();
                    for (i, (name, _)) in columns.iter().enumerate() {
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
            columns,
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
        if columns.len() != self.columns.len() || columns.iter().any(|c| c.len() != rows) {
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
        let (holds, kept) = format.batch_bytes(self.columns.iter().zip(columns).map(|(of, c)| {
            let (text, longest) = c.text_size();
            (of.1, widen(rows), widen(text), widen(longest))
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
            Sink::Parquet(w) => {
                let encoded = w.write(&batch(&self.schema, columns)?);
                // The arrays are dropped: the pages of the row group take their place.
                Ok(encoded.and_then(|()| w.flush()).map_err(from_parquet)?)
            }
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
                        for (k, ((name, _), values)) in self.columns.iter().zip(columns).enumerate()
                        {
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
        ids: Vec<Option<u32>>,
        few: Vec<Option<u32>>,
        reals: Vec<Option<f64>>,
        small: Vec<Option<f32>>,
        flags: Vec<Option<bool>>,
    }

    fn types() -> [Type; 9] {
        [
            Type::Text(true),
            Type::I64(true),
            Type::U64(true),
            Type::U32(true),
            Type::U32(false),
            Type::F64(false),
            Type::F32(false),
            Type::Bool(false),
            Type::Time(times(), true),
        ]
    }

    fn times() -> TimeForm {
        TimeForm::of(TimeUnit::Microsecond, [])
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
                ids: (0..rows).map(|i| Some(value(i))).collect(),
                few: (0..rows).map(|i| (i % 5 != 0).then(|| value(i))).collect(),
                reals: (0..rows)
                    .map(|i| Some(f64::from(value(i)) * 0.37))
                    .collect(),
                small: (0..rows).map(|i| Some((value(i) % 1000) as f32)).collect(),
                flags: (0..rows).map(|i| Some(value(i) % 3 == 0)).collect(),
            }
        }

        /// One of each type, [`types`].
        fn all(&self) -> [Values<'_>; 9] {
            [
                Values::Text(&self.text),
                Values::I64(&self.signed),
                Values::U64(&self.unsigned),
                Values::U32(&self.few),
                Values::U32(&self.ids),
                Values::F64(&self.reals),
                Values::F32(&self.small),
                Values::Bool(&self.flags),
                Values::Time(times(), &self.signed),
            ]
        }
    }

    /// The bytes that a batch reserves for its arrays are those of arrow-rs: for each type,
    /// distinct and repeated values, short and URL-like text.
    #[test]
    fn a_batch_reserves_its_arrays() {
        for (rows, spread, url) in [0_u32, 1, 100, 1 << 14, 20_001]
            .into_iter()
            .flat_map(|r| [(r, 1, false), (r, 64, false), (r, 1, true)])
        {
            let columns = Columns::new(0, rows, spread, url);
            for (k, values) in columns.all().into_iter().enumerate() {
                let case = format!("column {k}, {rows} rows, spread {spread}, url {url}");
                let array = values.array();
                let ours = types()[k].array_bytes(rows.into(), widen(values.text_size().0));
                // Each of its at most three buffers is rounded up to 64 bytes, and
                // arrow-rs drops the validity of a column without a null.
                let arrow = array.get_buffer_memory_size() as u64;
                let most = arrow + u64::from(rows).div_ceil(8) + 3 * 64;
                assert!(arrow <= ours && ours <= most, "{case}: {ours} for {arrow}");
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
        for text in ["", " a", "a\t", "a b", "#a", "--"] {
            csv_field(text, &mut out);
            out.push(',');
        }
        assert_eq!(out, "\"\",\" a\",\"a\t\",a b,#a,\"--\",");
        out.clear();
        json_string("a\"\n\u{1}", &mut out);
        assert_eq!(out, r#""a\"\n\u0001""#);
        out.clear();
        Values::F64(&[Some(f64::NAN)]).text(0, true, &mut out);
        Values::U32(&[Some(7), None]).text(1, true, &mut out);
        Values::U32(&[Some(7), None]).text(0, false, &mut out);
        assert_eq!(out, "nullnull7");
        out.clear();
        let days = [Some(0), None];
        for (row, json) in [(0, true), (1, true), (0, false), (1, false)] {
            Values::Time(times(), &days).text(row, json, &mut out);
            out.push(' ');
        }
        assert_eq!(out, "\"1970-01-01\" null 1970-01-01  ");
    }
}
