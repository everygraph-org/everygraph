// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a text reader is asked for ([`TextOptions`]) and what it settles ([`Layout`]).

use std::fmt;
use std::iter::repeat;

use everygraph_format::columns::MAX_NAME_BYTES;

#[cfg(doc)]
use super::{Batch, Remarks, TextReader};
use crate::ids::IdColumnType;

/// How fields are separated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delimiter {
    /// Detect it from the first lines: the first of tab, comma, semicolon and `|` that
    /// gives the first line two fields or more, and more than half of the lines as many;
    /// else whitespace. Where whitespace leaves the first line one field, more than half of
    /// the lines need only two fields or more, as those of a list of neighbours have.
    #[default]
    Auto,
    /// Runs of spaces and tabs (SNAP and most edge lists).
    Whitespace,
    /// One byte.
    Byte(u8),
}

/// Whether the first line after the comments names the columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Header {
    /// A header if the line has a field named `from`, `to`, `source`, `target`, `src`,
    /// `dst`, `weight` or `time` (in any case); if a column is asked for by name and the
    /// line is not a row of numbers; or if no field of it holds a digit while every
    /// following line looked at has one. The only line of a text is a header only when it
    /// holds one of these names, or one that is asked for.
    #[default]
    Auto,
    /// The first line is a header.
    Present,
    /// There is no header.
    Absent,
}

/// The column that `asked` names among `columns` columns: the one with that name in the
/// header, `names`, exactly or else in any case; or, for a number that is no name, the
/// column at that position, from 1.
///
/// # Errors
///
/// The position, when there are fewer columns; `None` when `asked` is neither.
pub(crate) fn column_at<'n>(
    asked: &str,
    names: impl Iterator<Item = &'n str> + Clone,
    columns: usize,
) -> Result<usize, Option<usize>> {
    let named = |same: fn(&str, &str) -> bool| names.clone().position(|name| same(name, asked));
    if let Some(at) = named(|a, b| a == b).or_else(|| named(str::eq_ignore_ascii_case)) {
        return Ok(at);
    }
    match position(asked) {
        Some(position) if position <= columns => Ok(position - 1),
        beyond => Err(beyond),
    }
}

/// The position from 1 that `asked` is, if it is one.
pub(super) fn position(asked: &str) -> Option<usize> {
    let digits = asked.bytes().all(|b| b.is_ascii_digit());
    asked.parse().ok().filter(|&p| digits && p > 0)
}

/// The names, in any case, of a source and a target column that say a direction.
const DIRECTIONS: [(&str, &str); 3] = [("from", "to"), ("source", "target"), ("src", "dst")];

/// Where the source and the target columns are, `asked` being those asked for: at a pair of
/// [`DIRECTIONS`] among `names`, the one that holds a column asked for before another, else
/// the first two that have a name. A column that was not asked for is never the one that was:
/// it is then the other of the pair. Nor is it one that `has_other_role`, or one that a header
/// leaves without a name, as pandas does with the index that it writes first. An end for which
/// no column is left is past the last column, and the opening is refused.
pub(crate) fn source_and_target<'n>(
    asked: [Option<usize>; 2],
    has_other_role: impl Fn(usize) -> bool,
    names: impl Iterator<Item = &'n str> + Clone,
) -> [usize; 2] {
    let is_asked = |at: &usize| asked.contains(&Some(*at));
    let free = |at: &usize| is_asked(at) || !has_other_role(*at);
    let named = |name: &str| names.clone().position(|n| n.eq_ignore_ascii_case(name));
    let mut pairs = DIRECTIONS
        .into_iter()
        .filter_map(|(s, t)| Some([named(s)?, named(t)?]))
        .filter(|pair| pair.iter().all(free));
    let [source, target] = (pairs.clone().find(|pair| pair.iter().any(is_asked)))
        .or_else(|| pairs.next())
        .unwrap_or_else(|| {
            let nameless = names.clone().map(has_no_name).chain(repeat(false));
            let mut columns = (0..)
                .zip(nameless)
                .filter(|(at, nameless)| is_asked(at) || !nameless && free(at));
            std::array::from_fn(|_| columns.next().expect("the columns are without end").0)
        });
    let or = |asked: Option<usize>, own, other, taken| {
        asked.unwrap_or(if taken == Some(own) { other } else { own })
    };
    [
        or(asked[0], source, target, asked[1]),
        or(asked[1], target, source, asked[0]),
    ]
}

/// Whether a header's `name` names nothing.
fn has_no_name(name: &str) -> bool {
    name.trim().is_empty()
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
    /// Decimal integers below 2^64 (`uint64`). A larger value is an invalid row, never
    /// wrapped. One that starts with a zero is read as the integer without it, and counted
    /// ([`Remarks::leading_zeros`]), when the caller asked for this type; it is an invalid
    /// row when the first lines gave it.
    Integer,
    /// Decimal integers from `i64::MIN` to `i64::MAX` (`int64`), a negative one with a
    /// leading `-`. A value outside is an invalid row; one whose digits start with a zero,
    /// but `0` and `-0`, is as for [`IdType::Integer`].
    Signed,
    /// Hexadecimal integers below 2^64, with or without a `0x` prefix. Wider
    /// hexadecimal keys (addresses, hashes) are read as [`IdType::String`]; the id
    /// dictionary recognizes and packs them.
    Hex,
    /// The bytes of the field, unquoted. Must not be empty.
    String,
}

impl IdType {
    /// The types that a caller can ask for, by the names that both surfaces give them.
    const NAMED: [(&'static str, Self); 4] = [
        ("auto", Self::Auto),
        ("uint64", Self::Integer),
        ("int64", Self::Signed),
        ("string", Self::String),
    ];

    /// The type that a caller asks for as `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        (Self::NAMED.into_iter().find(|&(n, _)| n == name)).map(|(_, ids)| ids)
    }

    /// Its name, as a caller asks for it.
    #[must_use]
    pub fn name(self) -> &'static str {
        (Self::NAMED.into_iter().find(|&(_, ids)| ids == self)).map_or("hex", |(name, _)| name)
    }

    /// The type of a column of these identifiers, for their dictionary.
    pub(crate) const fn column(self) -> IdColumnType {
        match self {
            Self::String => IdColumnType::Utf8,
            Self::Signed => IdColumnType::Int { bits: 64 },
            _ => IdColumnType::UInt { bits: 64 },
        }
    }
}

/// The unit of a time written as a number since 1970-01-01T00:00:00Z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    /// Seconds, possibly with a fraction.
    Seconds,
    /// Milliseconds, possibly with a fraction.
    Milliseconds,
    /// Microseconds.
    Microseconds,
    /// Nanoseconds, which are kept as such.
    Nanoseconds,
}

impl TimeUnit {
    const NAMED: [(&'static str, Self); 4] = [
        ("s", Self::Seconds),
        ("ms", Self::Milliseconds),
        ("us", Self::Microseconds),
        ("ns", Self::Nanoseconds),
    ];

    /// The unit that a caller asks for as `name`: `s`, `ms`, `us` or `ns`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        (Self::NAMED.into_iter().find(|&(n, _)| n == name)).map(|(_, unit)| unit)
    }

    /// Its name, as a caller asks for it.
    ///
    /// # Panics
    ///
    /// Never: each unit has a name.
    #[must_use]
    pub fn name(self) -> &'static str {
        let named = Self::NAMED.into_iter().find(|&(_, unit)| unit == self);
        named.expect("a name for each unit").0
    }

    /// What makes a number of this unit the time that is kept, microseconds or, of
    /// nanoseconds, themselves: a factor, and the decimal places that count.
    pub(crate) const fn scale(self) -> (i64, usize) {
        match self {
            Self::Seconds => (1_000_000, 6),
            Self::Milliseconds => (1_000, 3),
            Self::Microseconds | Self::Nanoseconds => (1, 0),
        }
    }
}

/// How the values of a time column are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Times {
    /// Whole numbers, kept as they are written, in a unit of their own (a block number, an
    /// epoch count): no unit was given.
    Numbers,
    /// Numbers of the unit that was given, made nanoseconds since 1970-01-01T00:00:00Z when
    /// it is that, and else microseconds.
    Since1970(TimeUnit),
    /// Dates and times, made microseconds since 1970-01-01T00:00:00Z: ISO 8601 in a text
    /// (`2024-03-02`, `2024-03-02T11:04:35Z`, `2024-03-02 11:04:35.25+01:00`), a type of
    /// dates or times in a table.
    Dates,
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
    /// Whether the lines at the head of the text that start with `#` or `%`, after any
    /// blanks, are comments. Without it they are rows, as they are everywhere else.
    pub comments: bool,
    /// The source column: its name in the header, or its position from 1. Default: of the
    /// columns without another role, the one named `from`, `source` or `src` if they have the
    /// pair `from`/`to`, `source`/`target` or `src`/`dst`, else the first that a header does
    /// not leave without a name; or the other of the two when this one is the target that was
    /// asked for.
    pub source: Option<String>,
    /// The target column. Default: `to`, `target` or `dst` as for the source, else the
    /// second that a header does not leave without a name.
    pub target: Option<String>,
    /// A weight column, read as a 64-bit float.
    pub weight: Option<String>,
    /// A time column, read as [`Layout::times`] says.
    pub time: Option<String>,
    /// An edge-type column, kept as bytes.
    pub kind: Option<String>,
    /// Other columns to keep, as bytes, in this order.
    pub extra: Vec<String>,
    /// How ids are read.
    pub ids: IdType,
    /// The unit of a time column of numbers. Without it whole numbers are kept as they are
    /// written, and one with a fraction is refused.
    pub time_unit: Option<TimeUnit>,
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
            comments: true,
            source: None,
            target: None,
            weight: None,
            time: None,
            kind: None,
            extra: Vec::new(),
            ids: IdType::Auto,
            time_unit: None,
            on_invalid: OnInvalid::Refuse,
            max_problems: 10,
        }
    }
}

/// The lines at the head of a text that were passed over as comments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comments {
    /// How many.
    pub lines: u64,
    /// The first of them, up to 160 bytes.
    pub first: Option<String>,
    /// Whether one of them may be a row: it has as many fields as the first row, and no
    /// blank after its `#` or `%`.
    pub may_be_rows: bool,
}

/// The direction of a graph that a comment at the head of its file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Direction {
    /// Directed, or undirected.
    pub directed: bool,
    /// The words that say it: `# Directed graph`, `# Undirected graph`, `% asym`, `% sym`.
    pub comment: &'static str,
}

/// What [`TextReader::open_within`] settled, or `ParquetTable::open`, whose columns have the names
/// of a header. The id type is never `Auto` here, and the delimiter only of what is no text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Compression of the source.
    pub compression: Compression,
    /// [`Delimiter::Whitespace`] or [`Delimiter::Byte`].
    pub delimiter: Delimiter,
    /// The comments before the header or the first row.
    pub comments: Comments,
    /// What they say of the graph's direction.
    pub direction: Option<Direction>,
    /// The names in the header, if there is one.
    pub header: Option<Vec<String>>,
    /// The fields that every row has: those of the header, else of the first row.
    pub columns: usize,
    /// Position of the source column.
    pub source: usize,
    /// Position of the target column.
    pub target: usize,
    /// Position of the weight column.
    pub weight: Option<usize>,
    /// Position of the time column.
    pub time: Option<usize>,
    /// How the time column is read, when there is one.
    pub times: Option<Times>,
    /// Position of the edge-type column.
    pub kind: Option<usize>,
    /// Positions of the extra columns, in the order of [`Batch::extra`].
    pub extra: Vec<usize>,
    /// [`IdType::Integer`], [`IdType::Signed`], [`IdType::Hex`] or [`IdType::String`].
    pub ids: IdType,
    /// Whether the caller asked for that type, and not [`IdType::Auto`].
    pub ids_asked: bool,
    /// Why [`IdType::Auto`] chose [`IdType::String`] for columns of decimal integers.
    /// The dictionary then keeps every key as text, so that none is an invalid row.
    pub(crate) ids_note: Option<String>,
    /// Whether the source and the target may be nodes of two types that were read as one
    /// set, and the user should know: the names of the two columns say no direction, and
    /// the identifiers are integers or text, which two types may share. Two types never
    /// share an address or a UUID by chance.
    pub one_set: bool,
    /// In a file of two kinds of node, the column of the source or the target that has
    /// digits only: every row has only digits there, and not in the other.
    pub(crate) digits: Option<usize>,
    /// What is done with rows that cannot be read.
    pub on_invalid: OnInvalid,
    /// The table of nodes that is read with the edges.
    pub nodes: Option<NodesLayout>,
}

/// The table of nodes that is read with the edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodesLayout {
    /// The names of its columns, in the order of its columns.
    pub columns: Vec<String>,
    /// Position of the column of the identifiers.
    pub id: usize,
    /// Rows of its files.
    pub rows: u64,
}

impl Layout {
    /// Why the identifiers are read as they are, when the summary must say it.
    #[must_use]
    pub fn ids_note(&self) -> Option<&str> {
        self.ids_note.as_deref()
    }

    /// Whether identifiers that start with a zero are read as the integers without it.
    pub(crate) fn reads_zeros(&self) -> bool {
        self.ids_asked && matches!(self.ids, IdType::Integer | IdType::Signed)
    }

    /// Whether the source and target columns are named like a direction (`from`/`to`,
    /// `source`/`target`, `src`/`dst`, in any case).
    #[must_use]
    pub fn names_direction(&self) -> bool {
        let name = |at: usize| self.header.as_ref()?.get(at);
        let same = |at, word: &str| name(at).is_some_and(|n| n.eq_ignore_ascii_case(word));
        DIRECTIONS
            .iter()
            .any(|(s, t)| same(self.source, s) && same(self.target, t))
    }

    /// Whether the header leaves the column at `index` without a name.
    #[must_use]
    pub fn is_nameless(&self, index: usize) -> bool {
        let name = self.header.as_ref().and_then(|names| names.get(index));
        name.is_some_and(|name| has_no_name(name))
    }

    /// The name of a column in messages and in the graph: its header name, else
    /// `column N` (from 1), as where that is longer than the name of a column of a graph.
    #[must_use]
    pub fn column_name(&self, index: usize) -> String {
        column_name(self.header.as_deref(), index)
    }
}

/// [`Layout::column_name`] of a text with the names `header`.
pub(crate) fn column_name(header: Option<&[String]>, index: usize) -> String {
    match header.and_then(|names| names.get(index)) {
        Some(name) if !has_no_name(name) && name.len() <= MAX_NAME_BYTES => name.clone(),
        _ => format!("column {}", index + 1),
    }
}
