// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a text reader is asked for ([`TextOptions`]) and what it settles ([`Layout`]).

use std::fmt;

#[cfg(doc)]
use super::{Batch, TextReader};

/// How fields are separated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delimiter {
    /// Detect it from the first lines: tab, comma, semicolon or `|` if one of them
    /// appears the same number of times on every line looked at, else whitespace.
    #[default]
    Auto,
    /// Runs of spaces and tabs, without quoting (SNAP and most edge lists).
    Whitespace,
    /// One byte, with RFC 4180 quoting unless it is a tab.
    Byte(u8),
}

/// Whether the first line that is not a comment names the columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Header {
    /// A header if a column is asked for by name; otherwise if the first line has a
    /// field named `from`, `to`, `source`, `target`, `src`, `dst`, `weight` or `time`
    /// (in any case), or if no field of it holds a digit while every following line
    /// looked at has one.
    #[default]
    Auto,
    /// The first line is a header.
    Present,
    /// There is no header.
    Absent,
}

/// A column, by position or by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnSelector {
    /// Position, from 0.
    Index(usize),
    /// Name in the header. An exact match wins; otherwise the match ignores ASCII case.
    Name(String),
}

impl From<usize> for ColumnSelector {
    fn from(index: usize) -> Self {
        Self::Index(index)
    }
}

impl From<&str> for ColumnSelector {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}

/// How the source and target fields are read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdType {
    /// From the sources and targets of the first lines: [`IdType::Integer`] if each
    /// is a decimal integer below 2^64, else [`IdType::Signed`] if each is a decimal
    /// integer that fits in an `i64`, else [`IdType::String`]. Two columns of decimal
    /// integers are text too ([`Layout::ids_note`]): one with an integer that starts
    /// with a zero (`00100`; not `0` or `-0`), which is another identifier than `100`,
    /// and one that mixes negative integers with integers above `i64::MAX`, which no
    /// 64-bit integer type holds.
    #[default]
    Auto,
    /// Decimal integers below 2^64. A larger value is an invalid row, never wrapped, and
    /// so is one that starts with a zero, never read as the integer without it.
    Integer,
    /// Decimal integers from `i64::MIN` to `i64::MAX`, a negative one with a leading
    /// `-`. A value outside is an invalid row, and so is one whose digits start with a
    /// zero, but `0` and `-0`.
    Signed,
    /// Hexadecimal integers below 2^64, with or without a `0x` prefix. Wider
    /// hexadecimal keys (addresses, hashes) are read as [`IdType::String`]; the id
    /// dictionary recognizes and packs them.
    Hex,
    /// The bytes of the field, unquoted. Must not be empty.
    String,
}

/// The unit of a time column written as a number since 1970-01-01T00:00:00Z.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeUnit {
    /// Seconds, possibly with a fraction.
    #[default]
    Seconds,
    /// Milliseconds, possibly with a fraction.
    Milliseconds,
    /// Microseconds.
    Microseconds,
}

/// What to do with a row that cannot be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnInvalid {
    /// Read the whole input, then refuse it if any row was invalid
    /// (`docs/ux-contract.md` M-6).
    #[default]
    Refuse,
    /// Leave invalid rows out, and count them.
    Skip,
}

/// How the bytes of the source are compressed, recognized by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// Plain text.
    None,
    /// gzip. Inflated on one core, which is the bottleneck of a gzip read (module docs).
    Gzip,
    /// Zstandard.
    Zstd,
}

impl fmt::Display for Compression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "plain text",
            Self::Gzip => "gzip",
            Self::Zstd => "zstd",
        })
    }
}

/// Options of [`TextReader::open_within`]. The default detects everything and refuses
/// invalid rows.
#[derive(Clone, Debug)]
pub struct TextOptions {
    /// How fields are separated.
    pub delimiter: Delimiter,
    /// Whether there is a header line.
    pub header: Header,
    /// Bytes that start a comment line (after leading blanks). Default `#` and `%`.
    pub comments: Vec<u8>,
    /// The source column. Default: the column named `from` or `source` if the header
    /// has the pair `from`/`to` or `source`/`target`, else the first.
    pub source: Option<ColumnSelector>,
    /// The target column. Default: `to` or `target` as for the source, else the second.
    pub target: Option<ColumnSelector>,
    /// A weight column, read as a 64-bit float.
    pub weight: Option<ColumnSelector>,
    /// A time column: a number in [`TextOptions::time_unit`] since the epoch, or ISO
    /// 8601 (`2024-03-02`, `2024-03-02T11:04:35Z`, `2024-03-02 11:04:35.25+01:00`).
    pub time: Option<ColumnSelector>,
    /// An edge-type column, kept as bytes.
    pub kind: Option<ColumnSelector>,
    /// Other columns to keep, as bytes, in this order.
    pub extra: Vec<ColumnSelector>,
    /// How ids are read.
    pub ids: IdType,
    /// The unit of numeric times.
    pub time_unit: TimeUnit,
    /// What to do with invalid rows.
    pub on_invalid: OnInvalid,
    /// How many problems to keep for the report; all are counted.
    pub max_problems: usize,
}

impl Default for TextOptions {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Auto,
            header: Header::Auto,
            comments: vec![b'#', b'%'],
            source: None,
            target: None,
            weight: None,
            time: None,
            kind: None,
            extra: Vec::new(),
            ids: IdType::Auto,
            time_unit: TimeUnit::Seconds,
            on_invalid: OnInvalid::Refuse,
            max_problems: 10,
        }
    }
}

/// What [`TextReader::open_within`] settled. Delimiter and id type are never `Auto` here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Compression of the source.
    pub compression: Compression,
    /// [`Delimiter::Whitespace`] or [`Delimiter::Byte`].
    pub delimiter: Delimiter,
    /// The names in the header, if there is one.
    pub header: Option<Vec<String>>,
    /// Position of the source column.
    pub source: usize,
    /// Position of the target column.
    pub target: usize,
    /// Position of the weight column.
    pub weight: Option<usize>,
    /// Position of the time column.
    pub time: Option<usize>,
    /// Position of the edge-type column.
    pub kind: Option<usize>,
    /// Positions of the extra columns, in the order of [`Batch::extra`].
    pub extra: Vec<usize>,
    /// [`IdType::Integer`], [`IdType::Signed`], [`IdType::Hex`] or [`IdType::String`].
    pub ids: IdType,
    /// Why [`IdType::Auto`] chose [`IdType::String`] for a column of decimal integers.
    /// The dictionary then keeps every key as text, so that none is an invalid row.
    pub(super) ids_note: Option<String>,
    /// In a file of two kinds of node, the column of the source or the target that has
    /// digits only: every row has only digits there, and not in the other.
    pub(super) digits: Option<usize>,
}

impl Layout {
    /// Why the identifiers are read as they are, when the summary must say it.
    #[must_use]
    pub fn ids_note(&self) -> Option<&str> {
        self.ids_note.as_deref()
    }

    /// The name of a column in messages: its header name, else `column N` (from 1).
    #[must_use]
    pub fn column_name(&self, index: usize) -> String {
        match self.header.as_ref().and_then(|names| names.get(index)) {
            Some(name) => name.clone(),
            None => format!("column {}", index + 1),
        }
    }
}
