// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a read gives: the rows ([`Batch`]), the problems met, the summary, and the
//! errors.

use std::fmt;
use std::ops::Range;

use everygraph_core::{InsufficientBudget, ReadError};

use super::header::CrossedType;
use super::missing::Word;
use super::names::{NameTwice, UnknownColumn};
use super::parse::EXCERPT;
use super::{
    Comments, Compression, Format, Ids, Layout, NoEnd, OnInvalid, Open, Question, Reading, Strings,
    TimeFormat, Unclear, digits,
};
#[cfg(doc)]
use super::{IdType, TextOptions, TextReader};
use crate::ids::is_type_name;
use crate::table::{Edges, Passed};

/// Rows parsed from one part of the input, column by column; all columns have the
/// same length.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    /// Source ids.
    pub source: Ids,
    /// Target ids.
    pub target: Ids,
    /// Weights, if a weight column was chosen.
    pub weight: Option<Vec<f64>>,
    /// Times, if a time column was chosen: in the unit that [`Times`](super::Times) says.
    pub time: Option<Vec<i64>>,
    /// The types of node of the source and of the target, if columns give them.
    pub types: Option<[Strings; 2]>,
    /// The extra columns, in the order of [`Layout::extra`].
    pub extra: Vec<Strings>,
}

impl Batch {
    /// Number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.source.len()
    }

    /// Whether there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What a build reads of the rows.
    #[must_use]
    pub(crate) fn edges(&self) -> Edges<'_> {
        Edges {
            source: self.source.keys(),
            target: self.target.keys(),
            weight: self.weight.as_deref(),
            time: self.time.as_deref(),
            types: self
                .types
                .as_ref()
                .map(|types| types.each_ref().map(Strings::keys)),
            passed: Passed {
                rows: self.len(),
                text: 0,
            },
        }
    }
}

/// Why a line is not a valid row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProblemKind {
    /// The number of fields differs from the header's.
    FieldsNotHeader {
        /// Fields on the line.
        found: usize,
        /// Fields in the header.
        header: usize,
    },
    /// The number of fields differs from the first row's, in a text without a header: each
    /// line may be a node and its neighbours.
    FieldsNotFirst {
        /// Fields on the line.
        found: usize,
        /// Fields in the first row.
        first: usize,
    },
    /// The field is empty.
    Empty,
    /// The field stands for no value, `NA` or `null`, and the column has no codes of its form
    /// ([`Layout::codes`](super::Layout::codes)): it may be a node all the same.
    NoValue,
    /// The field cannot name a type of node ([`is_type_name`]).
    NotAType,
    /// The field is not a decimal integer.
    NotAnInteger,
    /// The field is a negative integer, in a column whose first lines gave
    /// [`IdType::Integer`].
    Negative,
    /// The field is a decimal integer that starts with a zero (`00100`, `-01`, not `0` or
    /// `-0`), in a column of integers: `100` is another identifier.
    LeadingZero,
    /// The field has a value, in a column without a name that had none in the first lines
    /// ([`Layout::empty`]): that column may be an end of an edge.
    NoName,
    /// The field is not a hexadecimal integer.
    NotHex,
    /// The integer does not fit in 64 bits.
    TooLarge,
    /// The integer does not fit in an `i64` ([`IdType::Signed`]).
    OutsideI64,
    /// The field is not a number.
    NotANumber,
    /// The field is a number of two values, `1.500`: no number of the first rows says whether
    /// its mark is of the decimals ([`Numbers`](super::Numbers)).
    Unclear,
    /// The identifier is an integer from 2^53 that a program wrote as a decimal: its last digits
    /// are lost ([`IdsRead::decimal`](super::IdsRead)).
    LostDigits,
    /// The field is no time of its column: no number, no ISO 8601 date or time, or none of the
    /// format that the caller gave.
    NotATime,
    /// The field is a number with a fraction, and no unit was given
    /// ([`Times::Numbers`](super::Times::Numbers)).
    FractionOfTime,
    /// The field is a date, in a column whose first times are numbers.
    DateAmongNumbers,
    /// The field is a number, in a column whose first times are dates.
    NumberAmongDates,
    /// The time is a whole number that does not fit in an `i64`, and no unit was given.
    TimeOutsideI64,
    /// The time is too far from 1970 to be held in its unit.
    TimeOutOfRange,
    /// A quoted field does not end on its line.
    UnclosedQuote,
    /// Something other than the delimiter follows a closing quote.
    TextAfterQuote,
    /// The line is longer than the limit.
    LineTooLong {
        /// The limit, in bytes.
        limit: usize,
    },
}

/// One invalid row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Line number, from 1, counting every line.
    pub line: u64,
    /// What is wrong.
    pub kind: ProblemKind,
    /// The column the problem is in, named as [`Layout::column_name`] does.
    pub column: Option<String>,
    /// Byte range of the offending field in the line, for carets.
    pub span: Option<Range<usize>>,
    /// The first 160 bytes of the line, without its line ending.
    pub excerpt: Vec<u8>,
    /// Whether the problem is of the weight or of the time, and the line is a row without that
    /// column.
    pub row_without: bool,
}

impl fmt::Display for Problem {
    /// The sentence of `docs/ux-contract.md` § 6.1, without location or full stop:
    /// `5 fields where the header has 7`, `value is not a number`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let column = self.column.as_deref().unwrap_or("the field");
        let fields = |n: usize| {
            if n == 1 {
                "1 field".to_owned()
            } else {
                format!("{n} fields")
            }
        };
        match self.kind {
            ProblemKind::FieldsNotHeader { found, header } => {
                write!(f, "{} where the header has {header}", fields(found))
            }
            ProblemKind::FieldsNotFirst { found, first } => {
                write!(f, "{} where the first row has {first}", fields(found))
            }
            ProblemKind::Empty => write!(f, "{column} is empty"),
            ProblemKind::NoValue => {
                let value = self.span.clone().and_then(|span| self.excerpt.get(span));
                let value = String::from_utf8_lossy(value.unwrap_or(b"a word"));
                write!(f, "{column} is {value}, which stands for no value")
            }
            ProblemKind::NotAType => write!(f, "{column} {NOT_A_TYPE}"),
            ProblemKind::NotAnInteger => write!(f, "{column} is not an integer"),
            ProblemKind::Negative => {
                write!(f, "{column} is negative, in a column of unsigned integers")
            }
            ProblemKind::LeadingZero => {
                let id = self.span.clone().and_then(|span| self.excerpt.get(span));
                f.write_str(&leading_zero(id))
            }
            ProblemKind::NoName => write!(
                f,
                "{column} has a value, and it has no name and is empty in the first lines"
            ),
            ProblemKind::NotHex => write!(f, "{column} is not a hexadecimal integer"),
            ProblemKind::TooLarge => write!(f, "{column} is larger than {}", u64::MAX),
            ProblemKind::OutsideI64 | ProblemKind::TimeOutsideI64 => {
                write!(f, "{column} is not between {} and {}", i64::MIN, i64::MAX)
            }
            ProblemKind::NotANumber => write!(f, "{column} is not a number"),
            ProblemKind::Unclear => {
                let value = self.span.clone().and_then(|span| self.excerpt.get(span));
                match value.and_then(Unclear::of) {
                    Some(unclear) => f.write_str(&two_readings(column, &unclear)),
                    None => write!(f, "{column} is one of two numbers"),
                }
            }
            ProblemKind::LostDigits => f.write_str(&lost_digits(column)),
            ProblemKind::NotATime => write!(f, "{column} is not a time"),
            ProblemKind::FractionOfTime => write!(f, "{column} has a fraction, and no unit"),
            ProblemKind::DateAmongNumbers => {
                write!(f, "{column} is a date, in a column of numbers")
            }
            ProblemKind::NumberAmongDates => {
                write!(f, "{column} is a number, in a column of dates")
            }
            ProblemKind::TimeOutOfRange => write!(f, "{column} is too far from 1970"),
            ProblemKind::UnclosedQuote => write!(f, "a quote is not closed"),
            ProblemKind::TextAfterQuote => write!(f, "text follows a closing quote"),
            ProblemKind::LineTooLong { limit } => {
                write!(f, "the line is longer than {} bytes", digits(limit))
            }
        }
    }
}

/// What is said of a number of `column` that may be two.
fn two_readings(column: &str, unclear: &Unclear) -> String {
    let Unclear { value, read_as } = unclear;
    let [(_, comma), (_, point)] = read_as;
    format!("{column} has {value}, which is {comma} or {point}")
}

/// What is said of the integers of `column` that a program wrote as decimals, from 2^53.
pub(crate) fn lost_digits(column: &str) -> String {
    format!("{column} has integers written as decimals, whose last digits are lost from 2^53")
}

/// What is said of a column at `position`, from 1, asked for in a table of `columns`.
pub(crate) fn beyond_columns(position: usize, columns: usize) -> String {
    let s = if columns == 1 { "" } else { "s" };
    format!("it has {columns} column{s}, so there is no column {position}")
}

/// What is said of a question that a file leaves open.
pub(crate) fn question(open: &Open) -> String {
    match &open.question {
        Question::Separator(marks) => {
            let marks: Vec<_> = marks.iter().filter_map(|mark| mark.name()).collect();
            match marks.split_last() {
                Some((last, others)) if !others.is_empty() => {
                    format!("{} or {last} may separate its columns", others.join(" "))
                }
                _ => format!("{} may separate its columns", marks.join(" ")),
            }
        }
        Question::Title {
            named,
            columns,
            line,
        } if named >= columns => {
            format!("its first line may be a title, and line {line} the names of its columns")
        }
        Question::Title {
            named,
            columns,
            line,
        } => format!(
            "its first line names {named} of {columns} columns, and line {line} all of them"
        ),
        Question::Short { names } => format!(
            "its first line names {names} columns, and each row has {} fields",
            names + 1
        ),
        Question::NoName => "a column without a name may be an end of each edge, or not".to_owned(),
        Question::TooMany(columns) => {
            format!(
                "more than {} of its columns may have the nodes of an edge, or not",
                columns - 1
            )
        }
        Question::End { column, sign } => match sign {
            NoEnd::Blank | NoEnd::Name => {
                format!("{column} may have the nodes of an edge, or not")
            }
            NoEnd::Value(value) => {
                format!("{column} has {value}, which may be a node of an edge, or not")
            }
            NoEnd::Arrow { text, is_mixed, .. } => {
                let ways = if *is_mixed {
                    ", and others point the other way"
                } else {
                    ""
                };
                format!("{column} has {text}, which may be between the two nodes of an edge{ways}")
            }
            NoEnd::Type(of) => format!("{column} is {of}, which cannot be an end of an edge"),
        },
    }
}

/// What is said of a table of `columns` that has fewer than two for its ends.
pub(crate) fn no_column_left(columns: usize) -> String {
    format!("it has {columns} columns, and fewer than two are left for the source and the target")
}

/// What is said of a column asked for as the source and as the target.
pub(crate) fn same_column(name: &str) -> String {
    format!("{name} is asked for as the source and as the target")
}

/// What is said of a value that is to name a type of node, and cannot.
pub(crate) const NOT_A_TYPE: &str =
    "is no name of a type of node: a name has no `:`, no `,` and no blank at its ends";

/// Whether `value`, of a column of types, names a type of node.
pub(crate) fn type_of_node(value: &[u8]) -> Result<(), ProblemKind> {
    let named = str::from_utf8(value).is_ok_and(|name| is_type_name(name) && name.trim() == name);
    match value {
        [] => Err(ProblemKind::Empty),
        _ if named => Ok(()),
        _ => Err(ProblemKind::NotAType),
    }
}

/// What is said of a table whose `column` has the identifiers of nodes.
pub(crate) fn table_of_nodes(column: &str) -> String {
    format!("it is a table of nodes, as its column {column} says")
}

/// What is said of `id`, an identifier whose digits start with a zero, when it is known
/// and not longer than an excerpt.
pub(super) fn leading_zero(id: Option<&[u8]>) -> String {
    let Some(id) = id.filter(|id| id.len() <= EXCERPT) else {
        return "an identifier starts with a zero".to_owned();
    };
    let id = String::from_utf8_lossy(id);
    let (sign, digits) = id.strip_prefix('-').map_or(("", &*id), |rest| ("-", rest));
    let integer = match digits.trim_start_matches('0') {
        "" => "0".to_owned(),
        digits => format!("{sign}{digits}"),
    };
    format!("{id} starts with a zero: as an integer it would be {integer}")
}

/// The rows refused for an identifier that starts with a zero in a column of integers
/// ([`ProblemKind::LeadingZero`]), and those identifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeadingZeros {
    /// The rows.
    pub rows: u64,
    /// The identifiers, one or two in each of these rows.
    pub identifiers: u64,
}

impl std::ops::AddAssign for LeadingZeros {
    fn add_assign(&mut self, other: Self) {
        self.rows += other.rows;
        self.identifiers += other.identifiers;
    }
}

/// The invalid rows that are valid but for one thing, by what that is: an option reads it otherwise, or
/// leaves it out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButFor {
    /// Their identifiers, which text takes.
    pub text: u64,
    /// The same, which signed integers take.
    pub signed: u64,
    /// Their weight.
    pub weight: u64,
    /// Their time.
    pub time: u64,
    /// The types of their nodes.
    pub types: u64,
}

impl std::ops::AddAssign for ButFor {
    fn add_assign(&mut self, other: Self) {
        self.text += other.text;
        self.signed += other.signed;
        self.weight += other.weight;
        self.time += other.time;
        self.types += other.types;
    }
}

/// What a read must say of the rows that it took: what it gave otherwise than it is
/// written, or cannot show in every form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remarks {
    /// Lines at the head of the text passed over as comments.
    pub comments: u64,
    /// Lines that [draw a rule](Layout::rules), passed over.
    pub rules: u64,
    /// The first of those, from 1.
    pub first_rule: Option<u64>,
    /// Identifiers read as the integers without the zeros that they start with, each time
    /// one is in a row: the caller asked for a type of integers.
    pub leading_zeros: u64,
    /// Identifiers that are not UTF-8, each time one is in a row.
    pub not_utf8: u64,
    /// The line of the first of those, from 1.
    pub not_utf8_line: Option<u64>,
    /// Weights with more digits than a 64-bit float keeps, given as the nearest one.
    pub rounded_weights: u64,
    /// Times with a digit beyond a microsecond, or beyond a nanosecond in the unit of
    /// these, given without it.
    pub truncated_times: u64,
    /// Words for no value, `NA`, read as nodes since the other values of their column are codes of
    /// that form, each time one is in a row.
    pub missing_as_nodes: u64,
    /// The first of those.
    pub first_missing: Option<Word>,
    /// Each value for none that the caller gave ([`Missing`](super::Missing)), and the cells that
    /// have it: in the columns that are read, and in every row, valid or not.
    pub missing_cells: Vec<(String, u64)>,
    /// Whether some identifier, a hexadecimal one or a UUID, had an uppercase letter: these are
    /// kept in lowercase, so that one address in two cases is one node.
    pub lowered: bool,
}

impl Remarks {
    /// Adds those of the valid rows of a part, whose first line is line `line`.
    pub(super) fn add(&mut self, part: Self, line: u64) {
        self.comments += part.comments;
        self.rules += part.rules;
        self.first_rule = self.first_rule.or(part.first_rule.map(|at| at + line));
        self.leading_zeros += part.leading_zeros;
        self.not_utf8 += part.not_utf8;
        let first = part.not_utf8_line.map(|at| at + line);
        self.not_utf8_line = self.not_utf8_line.or(first);
        self.rounded_weights += part.rounded_weights;
        self.truncated_times += part.truncated_times;
        self.missing_as_nodes += part.missing_as_nodes;
        self.first_missing = self.first_missing.or(part.first_missing);
        self.lowered |= part.lowered;
    }
}

/// Counts of a whole read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Every line, including the header, comments and empty lines.
    pub lines: u64,
    /// Valid rows, handed out in batches.
    pub rows: u64,
    /// Invalid rows.
    pub invalid_rows: u64,
    /// Of the invalid rows, those refused for an identifier that starts with a zero.
    pub leading_zeros: LeadingZeros,
    /// The same of those that are valid but for one thing.
    pub but_for: ButFor,
    /// What there is to say of the valid rows.
    pub remarks: Remarks,
    /// The first [`TextOptions::max_problems`] problems, in line order.
    pub problems: Vec<Problem>,
}

impl Summary {
    /// It, unless a row is not valid and `on_invalid` refuses that, or none is valid: a graph of none
    /// of the rows of a file is no graph of it.
    pub(super) fn checked(self, on_invalid: OnInvalid) -> Result<Self, TextError> {
        let refuses = on_invalid == OnInvalid::Refuse || self.rows == 0;
        match refuses && self.invalid_rows > 0 {
            true => Err(TextError::InvalidRows(Box::new(self))),
            false => Ok(self),
        }
    }
}

/// The result of [`TextReader::read`].
#[derive(Debug)]
pub struct TextOutput<T> {
    /// What the function returned for each batch, in input order. The function is not
    /// called on empty batches.
    pub batches: Vec<T>,
    /// Counts.
    pub summary: Summary,
}

/// Why an input cannot be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum TextError {
    /// The byte source failed.
    Read(ReadError),
    /// The compressed stream is damaged or truncated.
    Damaged {
        /// Its compression.
        compression: Compression,
        /// What the decoder said.
        reason: String,
    },
    /// The first bytes, decompressed, are those of a file that is no edge list.
    Format(Format, Compression),
    /// There is no header and no row: no byte, or nothing after the comments, which may be
    /// what was meant as rows.
    Empty(Comments),
    /// The first line after the head is longer than all that is looked at, so that it says
    /// neither the columns nor how many there are.
    FirstLineTooLong {
        /// The line, from 1.
        line: u64,
        /// The bytes that are looked at.
        limit: usize,
    },
    /// Fewer than 1 in 10 of the first rows, of 10 at the least, are valid
    /// ([`Summary::rows`] and [`Summary::invalid_rows`] are of these alone): it is no table
    /// of edges, or the columns asked for are not what they were asked as.
    NotATable {
        /// What is wrong with them.
        first: Box<Summary>,
        /// How they were read.
        layout: Box<Layout>,
    },
    /// No unit was given for a time column that holds a number with a fraction.
    FractionOfTime {
        /// The column.
        column: String,
        /// The line of the first of them, from 1.
        line: u64,
        /// What is there.
        value: String,
        /// How the text is read.
        layout: Box<Layout>,
    },
    /// A unit was given for a time column of dates.
    UnitOfDates {
        /// The column.
        column: String,
    },
    /// The dates of the time column are not ISO 8601, and no format was given.
    OtherDates {
        /// The column.
        column: String,
        /// The line of the first of them, from 1.
        line: u64,
        /// What is there.
        value: String,
        /// The formats that read the first rows, and that date in each, in microseconds since
        /// 1970-01-01T00:00:00Z.
        formats: Vec<(TimeFormat, i64)>,
        /// How the text is read.
        layout: Box<Layout>,
    },
    /// The first numbers of the weight have a mark, and none says whether it is of the decimals
    /// or of the thousands.
    UnclearNumbers {
        /// The column.
        column: String,
        /// The line of the first of them, from 1.
        line: u64,
        /// The number, and what it may be.
        number: Box<Unclear>,
        /// How the text is read.
        layout: Box<Layout>,
    },
    /// The identifiers of a column are integers that a program wrote as decimals, and one is so
    /// large that its last digits are lost.
    LostDigits {
        /// The column.
        column: String,
        /// The line of the first of them, from 1.
        line: u64,
        /// What is there.
        value: String,
    },
    /// A column was asked for by a name the header does not have.
    UnknownColumn(Box<UnknownColumn>),
    /// More than one column has the name of one that is read.
    NameTwice(Box<NameTwice>),
    /// A column was asked for by name, and the input has no header.
    NoHeader {
        /// The name asked for.
        name: String,
    },
    /// A column was asked for by a position the text does not have, or there is no second
    /// column for the target.
    BeyondColumns {
        /// The position, from 1.
        position: usize,
        /// The columns that there are.
        columns: usize,
    },
    /// The text may be more than one table.
    Open(Box<Open>),
    /// What may separate the columns is inside brackets, as Python prints a pair: `(1, 2)`.
    InBrackets {
        /// The first such line of the text, from 1.
        line: u64,
        /// The start of it.
        row: String,
        /// The table where blanks separate them: `anna bruno (a, b), x`.
        readings: Vec<Reading>,
    },
    /// Fewer than two of so many columns are left for the source and the target: the others
    /// were asked for in another role.
    NoColumnLeft(usize),
    /// One column was asked for as the source and as the target: every row would be a
    /// self-loop.
    SameColumn(String),
    /// A type of node has the name of the column of the other end.
    CrossedType(Box<CrossedType>),
    /// This column has the identifiers of a table of nodes, `:ID`, and none has the ends of an edge.
    OfNodes(String),
    /// Rows were invalid and [`OnInvalid::Refuse`] was in force.
    InvalidRows(Box<Summary>),
    /// The budget does not hold the sample the layout is settled from
    /// ([`TextReader::open_within`]), the build's (`Sample::within`), or what the source
    /// is decompressed through.
    Budget(InsufficientBudget),
}

impl fmt::Display for TextError {
    /// The part of `Cannot read FILE: …` after the colon, without full stop.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(cause) => write!(f, "{cause}"),
            Self::Damaged {
                compression,
                reason,
            } => write!(f, "the {compression} data is damaged ({reason})"),
            Self::Format(format, _) => write!(f, "{format}"),
            Self::Empty(_) => f.write_str("it is empty: there is no header and no row to read"),
            Self::FirstLineTooLong { line, limit } => {
                write!(
                    f,
                    "line {line}, its first, is longer than {} bytes",
                    digits(*limit)
                )
            }
            Self::NotATable { first, .. } => write!(
                f,
                "it does not look like a table of edges: {} of its first {} lines are not valid \
                 rows",
                first.invalid_rows,
                first.rows + first.invalid_rows
            ),
            Self::FractionOfTime { column, .. } => {
                write!(f, "{column} has numbers with a fraction, and no unit")
            }
            Self::UnitOfDates { column } => {
                write!(f, "{column} has dates, which take no unit")
            }
            Self::OtherDates { column, value, .. } => {
                write!(f, "{column} has {value}, which is no date of ISO 8601")
            }
            Self::UnclearNumbers { column, number, .. } => {
                f.write_str(&two_readings(column, number))
            }
            Self::LostDigits { column, .. } => f.write_str(&lost_digits(column)),
            Self::UnknownColumn(unknown) => unknown.fmt(f),
            Self::NameTwice(twice) => twice.fmt(f),
            Self::NoHeader { name } => {
                write!(f, "it has no header, so there is no column named {name}")
            }
            Self::BeyondColumns { position, columns } => {
                f.write_str(&beyond_columns(*position, *columns))
            }
            Self::Open(open) => f.write_str(&question(open)),
            Self::InBrackets { .. } => {
                f.write_str("what separates its columns is inside brackets or quotes")
            }
            Self::NoColumnLeft(columns) => f.write_str(&no_column_left(*columns)),
            Self::SameColumn(name) => f.write_str(&same_column(name)),
            Self::CrossedType(crossed) => crossed.fmt(f),
            Self::OfNodes(column) => f.write_str(&table_of_nodes(column)),
            Self::InvalidRows(summary) => match summary.invalid_rows {
                1 => f.write_str("1 line is not a valid row"),
                n => write!(f, "{n} lines are not valid rows"),
            },
            Self::Budget(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TextError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(cause) => Some(cause),
            _ => None,
        }
    }
}

impl From<ReadError> for TextError {
    fn from(cause: ReadError) -> Self {
        Self::Read(cause)
    }
}
