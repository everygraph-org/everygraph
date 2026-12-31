// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a text reader is asked for ([`TextOptions`]) and what it settles ([`Layout`]).

use std::fmt;

use everygraph_format::columns::MAX_NAME_BYTES;

use super::header::say_direction;
use super::integer_of;
use super::layout::{Call, Reading, RowNames};
use super::missing::{Codes, Missing};
use super::names::{NameTwice, only};
use super::number::{Decimal, Numbers};
use super::time_format::TimeFormat;
#[cfg(doc)]
use super::{Batch, Remarks, TextReader};
use crate::ids::IdColumnType;

/// How fields are separated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delimiter {
    /// Detect it from the first lines: the one of tab, comma, semicolon and `|` that gives more
    /// than half of the lines two fields or more, else whitespace. Of two of them the lines prove
    /// which it is (module `layout`), or the text is refused.
    #[default]
    Auto,
    /// Runs of spaces and tabs (SNAP and most edge lists).
    Whitespace,
    /// One byte.
    Byte(u8),
}

impl Delimiter {
    /// The separator that a caller asks for as `name`: one character that is no letter, digit
    /// or quote, or `tab` or `space`, which a shell makes hard to type.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match (name, name.as_bytes()) {
            ("tab" | "\\t", _) => Some(Self::Byte(b'\t')),
            ("space" | " ", _) => Some(Self::Whitespace),
            (_, &[b]) if b == b'\t' || b.is_ascii_punctuation() && b != b'"' => Some(Self::Byte(b)),
            _ => None,
        }
    }

    /// Its name, as a caller asks for it; `None` when it was not settled.
    #[must_use]
    pub fn name(self) -> Option<String> {
        match self {
            Self::Auto => None,
            Self::Whitespace => Some("space".to_owned()),
            Self::Byte(b'\t') => Some("tab".to_owned()),
            Self::Byte(b) => Some(char::from(b).to_string()),
        }
    }
}

/// How it is known whether the first line of a text is a header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirstLine {
    /// The caller said it, or what is read has one form.
    #[default]
    Asked,
    /// Its words, or the figures of the rows, say it.
    Sure,
    /// Nothing says it: it was taken for one of the two.
    Guessed,
}

impl FirstLine {
    /// Its name, in a document and in the record of a graph.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Asked => "caller",
            Self::Sure => "words",
            Self::Guessed => "guess",
        }
    }
}

/// Whether the first line after the comments names the columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Header {
    /// As the first lines say (module `layout` has the table of cases), and where they do not,
    /// a header but where blanks separate the fields: [`Layout::first_line`].
    #[default]
    Auto,
    /// The first line is a header.
    Present,
    /// There is no header.
    Absent,
}

/// Why what is asked for is no column of a table.
#[derive(Debug)]
pub(crate) enum NoColumn {
    /// It is no name of one, and no position.
    Unknown,
    /// It is this position, from 1, and there are fewer.
    Beyond(usize),
    /// More than one has the name.
    Twice(Box<NameTwice>),
}

impl From<Box<NameTwice>> for NoColumn {
    fn from(twice: Box<NameTwice>) -> Self {
        Self::Twice(twice)
    }
}

/// The column that the parameter `option` asks for with `asked`, among `columns` columns: the one
/// with that name in the header, `names`, exactly or else in any case; or, for a number that is no
/// name, the column at that position, from 1.
///
/// # Errors
///
/// [`NoColumn`], also where two have that name.
pub(crate) fn column_at<'n>(
    (option, asked): (&'static str, &str),
    names: impl Iterator<Item = &'n str> + Clone,
    columns: usize,
) -> Result<usize, NoColumn> {
    if let Some(at) = column_named((asked, Some(option)), names)? {
        return Ok(at);
    }
    match position(asked) {
        Some(position) if position <= columns => Ok(position - 1),
        Some(position) => Err(NoColumn::Beyond(position)),
        None => Err(NoColumn::Unknown),
    }
}

/// The column whose name in the header, `names`, is `name`, exactly or else in any case, as `option`
/// asks for it; `None` without one.
///
/// # Errors
///
/// [`NameTwice`] where two have that name.
pub(crate) fn column_named<'n>(
    (name, option): (&str, Option<&'static str>),
    names: impl Iterator<Item = &'n str> + Clone,
) -> Result<Option<usize>, Box<NameTwice>> {
    let named = |same: fn(&str, &str) -> bool| {
        let found = names.clone().enumerate();
        let found = found.filter(move |(_, other)| same(other, name));
        only(found.map(|(at, _)| at), (name, option), names.clone())
    };
    match named(|a, b| a == b)? {
        None => named(str::eq_ignore_ascii_case),
        exact => Ok(exact),
    }
}

/// The position from 1 that `asked` is, if it is one.
pub(super) fn position(asked: &str) -> Option<usize> {
    let digits = asked.bytes().all(|b| b.is_ascii_digit());
    asked.parse().ok().filter(|&p| digits && p > 0)
}

/// Whether a header's `name` names nothing: it is empty, or `Unnamed: 0`, `Unnamed: 0.1`, as
/// pandas calls a column whose name is a blank cell in a table that it read.
pub(crate) fn has_no_name(name: &str) -> bool {
    let name = name.trim();
    let of_pandas = name.strip_prefix("Unnamed: ").is_some_and(|place| {
        !place.is_empty() && place.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    });
    name.is_empty() || of_pandas
}

/// How the source and target fields are read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdType {
    /// From the sources and targets of the first lines: [`IdType::Integer`] if each
    /// is a decimal integer below 2^64, else [`IdType::Signed`] if each is a decimal
    /// integer that fits in an `i64`, else [`IdType::String`]. Two columns of decimal
    /// integers are text too ([`IdsRead::note`]): one with an integer that starts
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
    /// Dates and times in the form that the caller gave, made as [`Times::Dates`].
    As(TimeFormat),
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextOptions {
    /// How fields are separated.
    pub delimiter: Delimiter,
    /// The lines at the start of the text that are passed over, whatever they are: a title
    /// above the table.
    pub skip_lines: u64,
    /// Whether there is a header line.
    pub header: Header,
    /// Whether the lines at the head of the text that start with `#` or `%`, after any
    /// blanks, are comments. Without it they are rows, as they are everywhere else.
    pub comments: bool,
    /// The source column: its name in the header, or its position from 1. Default: of the
    /// columns without another role, the first of a pair whose names say a direction (`from`
    /// and `to`, `payer` and `payee`; module `header` has the list), else the first that a
    /// header does not leave without a name; or the other of the two when this one is the
    /// target that was asked for.
    pub source: Option<String>,
    /// The target column. Default: the second of the pair as for the source, else the second
    /// that a header does not leave without a name.
    pub target: Option<String>,
    /// A weight column, read as a 64-bit float.
    pub weight: Option<String>,
    /// A time column, read as [`Layout::times`] says.
    pub time: Option<String>,
    /// The columns that give the type of node of the source and of the target of each row. Default:
    /// `source_type` and `target_type`, each before the column `source` or `target`, whatever
    /// that column is called; but where [`node_types`](Self::node_types) says the types.
    pub types: Option<[String; 2]>,
    /// Other columns to keep, as bytes, in this order.
    pub extra: Vec<String>,
    /// How ids are read.
    pub ids: IdType,
    /// The values of this text for a cell that has none, as `NA`: such a cell is an empty one.
    pub missing: Missing,
    /// The types of node of the source and of the target, where they are two
    /// ([`Layout::node_types`]); the names of the types where the file declares them.
    pub node_types: Option<[String; 2]>,
    /// Whether the two ends are one set of nodes, whatever the columns before them, their names
    /// or a line at the head say of types; neither [`types`](Self::types) nor
    /// [`node_types`](Self::node_types) is then given.
    pub one_set: bool,
    /// The unit of a time column of numbers. Without it whole numbers are kept as they are
    /// written, and one with a fraction is refused.
    pub time_unit: Option<TimeUnit>,
    /// The form of a time column of dates that is not ISO 8601.
    pub time_format: Option<TimeFormat>,
    /// The mark before the decimals of the weight, where its numbers do not say it.
    pub decimal: Option<Decimal>,
    /// What to do with invalid rows.
    pub on_invalid: OnInvalid,
    /// How many problems to keep for the report; all are counted.
    pub max_problems: usize,
}

impl TextOptions {
    /// Whether the columns of the types are looked for by their names.
    pub(crate) fn finds_types(&self) -> bool {
        self.types.is_none() && self.node_types.is_none() && !self.one_set
    }

    /// The separator, the lines passed over, the decimal mark, the values for none and the text that
    /// the caller asks for: with others, the same text is another table with the same columns.
    pub(crate) fn form(&self) -> Option<String> {
        let separator = match self.delimiter {
            Delimiter::Auto => None,
            Delimiter::Whitespace => Some("separator blanks".to_owned()),
            Delimiter::Byte(byte) => Some(format!("separator {}", byte.escape_ascii())),
        };
        let skipped = (self.skip_lines > 0).then(|| format!("skip {}", self.skip_lines));
        let decimal = self.decimal.map(|mark| format!("decimal {mark:?}"));
        let missing = self.missing.form();
        // Text that is asked for has no word for a missing value.
        let ids = (self.ids == IdType::String).then(|| "text".to_owned());
        let said: Vec<String> = [separator, skipped, decimal, missing, ids]
            .into_iter()
            .flatten()
            .collect();
        (!said.is_empty()).then(|| said.join(", "))
    }
}

impl Default for TextOptions {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Auto,
            skip_lines: 0,
            header: Header::Auto,
            comments: true,
            source: None,
            target: None,
            weight: None,
            time: None,
            types: None,
            extra: Vec::new(),
            ids: IdType::Auto,
            missing: Missing::default(),
            node_types: None,
            one_set: false,
            time_unit: None,
            time_format: None,
            decimal: None,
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
    /// The lines passed over because the caller said so.
    pub skipped: u64,
    /// What the caller said of the form of the text (`TextOptions::form`).
    pub(crate) form: Option<String>,
    /// The comments before the header or the first row.
    pub comments: Comments,
    /// What they say of the graph's direction.
    pub direction: Option<Direction>,
    /// The names in the header, if there is one.
    pub header: Option<Vec<String>>,
    /// How it is known whether the first line is one.
    pub first_line: FirstLine,
    /// The start of the first row of a text without a header, its fields with `, ` between them.
    pub first_row: Option<String>,
    /// The first line, from 1, that only draws a rule, `----- -----`, where one of the first 100 does,
    /// and how many are above the names of the columns: no such line is a row then, wherever it is.
    pub rules: Option<(u64, u64)>,
    /// The fields that every row has: those of the header, else of the first row.
    pub columns: usize,
    /// Position of the source column.
    pub source: usize,
    /// Position of the target column.
    pub target: usize,
    /// Position of the weight column.
    pub weight: Option<usize>,
    /// How the numbers of the weight column are written, when a text has one.
    pub numbers: Option<Numbers>,
    /// Position of the time column.
    pub time: Option<usize>,
    /// How the time column is read, when there is one.
    pub times: Option<Times>,
    /// Positions of the columns that give the type of node of the source and of the target of each
    /// row.
    pub types: Option<[usize; 2]>,
    /// Positions of the extra columns, in the order of [`Batch::extra`].
    pub extra: Vec<usize>,
    /// Columns without a name that no first row has a value in, and that are passed over for that:
    /// a row with a value in one is invalid ([`ProblemKind::NoName`](super::ProblemKind::NoName)).
    pub empty: Vec<usize>,
    /// How the first column names the rows, where it has no name and is passed over for that.
    pub row_names: Option<RowNames>,
    /// The table that the text may be too, though seldom, and nothing in it tells which: its first
    /// line has one name fewer than each row has fields, and the first column was taken for the
    /// [numbers of the rows](RowNames::Numbers), but the last one may lack its name.
    pub other: Option<Box<Reading>>,
    /// Where nothing says what the first line is ([`FirstLine::Guessed`]), the call that takes it for
    /// the other, with the same ends; `None` where that gives no graph.
    pub if_first: Option<Box<Call>>,
    /// The first column but the ends whose every value has an arrow in it, `anna -> bruno`, and the
    /// arrow: the edges may be there.
    pub arrow: Option<(usize, String)>,
    /// How the identifiers of the source and of the target are read: in one way, but where
    /// they are nodes of [two types](Self::node_types).
    pub ids: [IdsRead; 2],
    /// Whether the caller asked for their type, and not for [`IdType::Auto`].
    pub ids_asked: bool,
    /// The form of the identifiers of the source and of the target, where it is so narrow that a
    /// word for no value, `NA`, is one of them.
    pub codes: [Option<Codes>; 2],
    /// The types of node of the source and of the target, where they are two: then the same
    /// identifier in the two columns is two nodes.
    pub node_types: Option<NodeTypes>,
    /// Whether the source and the target may be nodes of two types that were read as one
    /// set, and the user should know: nobody asked for that, the names of the two columns say no
    /// direction, and the identifiers are integers or text, which two types may share. Two types
    /// never share an address or a UUID by chance.
    pub may_be_two_types: bool,
    /// What is done with rows that cannot be read.
    pub on_invalid: OnInvalid,
    /// The table of nodes that is read with the edges.
    pub nodes: Option<NodesLayout>,
}

/// How the identifiers of a column are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdsRead {
    /// [`IdType::Integer`], [`IdType::Signed`], [`IdType::Hex`] or [`IdType::String`].
    pub read: IdType,
    /// Why [`IdType::Auto`] chose [`IdType::String`] for a column of decimal integers, or of
    /// lists of them.
    /// The dictionary then keeps every key as text, so that none is an invalid row.
    pub(crate) note: Option<String>,
    /// The first integer that a program wrote as a decimal, `10.0`, when every value of the
    /// column is one, or of the other column where the two name the same nodes: each is then
    /// read as the integer. pandas writes a column of integers so when a value of it is
    /// missing.
    pub decimal: Option<String>,
}

impl From<IdType> for IdsRead {
    fn from(read: IdType) -> Self {
        Self {
            read,
            note: None,
            decimal: None,
        }
    }
}

impl IdsRead {
    /// Why the identifiers are text, when each is a decimal integer.
    #[must_use]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// What the summary must say of how the identifiers are read: [`note`](Self::note),
    /// and what one written as a decimal is.
    #[must_use]
    pub fn said(&self) -> Option<String> {
        let decimal = self.decimal.as_ref().map(|id| {
            let integer = integer_of(id).unwrap_or(id);
            format!("{id} is read as {integer}")
        });
        let said: Vec<String> = self.note.clone().into_iter().chain(decimal).collect();
        (!said.is_empty()).then(|| said.join("; "))
    }
}

/// The types of node of the two ends of the edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeTypes {
    /// Their names, of the source and of the target.
    pub names: [String; 2],
    /// Who says that they are two.
    pub from: TypesFrom,
}

/// Who says that the nodes of the two ends are of two types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypesFrom {
    /// The caller, with their names.
    Caller,
    /// The first line of the file, `% bip`.
    Comment,
    /// The names of the two columns, `:START_ID(User)` and `:END_ID(Film)`.
    Header,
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
    /// The type of a column of all the identifiers: text, where those of the two ends are of two
    /// types.
    #[must_use]
    pub fn all_ids(&self) -> IdType {
        let [source, target] = &self.ids;
        if source.read == target.read {
            source.read
        } else {
            IdType::String
        }
    }

    /// What must be said of how the identifiers are read ([`IdsRead::said`]), of each type of
    /// node where they are two.
    #[must_use]
    pub fn ids_said(&self) -> Option<String> {
        let Some(types) = &self.node_types else {
            return self.ids[0].said();
        };
        let ends = types.names.iter().zip(&self.ids);
        let said = ends.filter_map(|(name, ids)| Some(format!("{name}: {}", ids.said()?)));
        let said: Vec<_> = said.collect();
        (!said.is_empty()).then(|| said.join("; "))
    }

    /// Whether the text identifiers of an end, the source (0) or the target (1), are kept as
    /// they are written, also addresses and UUIDs: the caller asked for text, or they are
    /// decimal integers.
    #[must_use]
    pub fn keeps_text(&self, end: usize) -> bool {
        let ids = &self.ids[end];
        ids.note.is_some() || (self.ids_asked && ids.read == IdType::String)
    }

    /// Whether identifiers that start with a zero are read as the integers without it.
    pub(crate) fn reads_zeros(&self) -> bool {
        // The type that a caller asks for is of both ends.
        self.ids_asked && matches!(self.ids[0].read, IdType::Integer | IdType::Signed)
    }

    /// Whether the names of the source and the target column say a direction (`from` and `to`,
    /// `payer` and `payee`; module `header` has the list).
    #[must_use]
    pub fn names_direction(&self) -> bool {
        let name = |at: usize| self.header.as_ref()?.get(at);
        let names = name(self.source).zip(name(self.target));
        names.is_some_and(|(source, target)| say_direction(source, target))
    }

    /// Whether the edges are directed, as a comment or the names of the two columns say.
    #[must_use]
    pub fn is_directed(&self) -> bool {
        (self.direction).map_or_else(|| self.names_direction(), |says| says.directed)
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
        Some(name) if !name.trim().is_empty() && name.len() <= MAX_NAME_BYTES => name.clone(),
        _ => format!("column {}", index + 1),
    }
}
