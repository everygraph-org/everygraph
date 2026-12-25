// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a read gives: the rows ([`Batch`]), the problems met, the summary, and the
//! errors.

use std::fmt;
use std::ops::Range;

use everygraph_core::{InsufficientBudget, ReadError};

use super::parse::EXCERPT;
use super::{Compression, Ids, Strings};
#[cfg(doc)]
use super::{IdType, Layout, OnInvalid, TextOptions, TextReader};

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
    /// Times in microseconds since 1970-01-01T00:00:00Z, if a time column was chosen.
    pub time: Option<Vec<i64>>,
    /// Edge types, if a type column was chosen.
    pub kind: Option<Strings>,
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
    /// Fewer fields than the highest column asked for needs (no header).
    TooFewFields {
        /// Fields on the line.
        found: usize,
        /// Fields needed.
        needed: usize,
    },
    /// The field is empty.
    Empty,
    /// The field is not a decimal integer.
    NotAnInteger,
    /// The field is a negative integer, in a column whose first lines gave
    /// [`IdType::Integer`].
    Negative,
    /// The field is a decimal integer that starts with a zero (`00100`, `-01`, not `0` or
    /// `-0`), in a column of integers: `100` is another identifier.
    LeadingZero,
    /// In a file of two kinds of node, the field has digits only and those of its column
    /// in the first lines do not, or the other way round: it may name a node of the other
    /// kind.
    OtherKind,
    /// The field is not a hexadecimal integer.
    NotHex,
    /// The integer does not fit in 64 bits.
    TooLarge,
    /// The integer does not fit in an `i64` ([`IdType::Signed`]).
    OutsideI64,
    /// The field is not a number.
    NotANumber,
    /// The field is neither a number nor an ISO 8601 date or time.
    NotATime,
    /// The time is too far from 1970 to be held in microseconds.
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
            ProblemKind::TooFewFields { found, needed } => {
                write!(f, "{} where {needed} are needed", fields(found))
            }
            ProblemKind::Empty => write!(f, "{column} is empty"),
            ProblemKind::NotAnInteger => write!(f, "{column} is not an integer"),
            ProblemKind::Negative => write!(
                f,
                "{column} is negative, in a column read as unsigned integers from its first lines"
            ),
            ProblemKind::LeadingZero => {
                let id = self.span.clone().and_then(|span| self.excerpt.get(span));
                f.write_str(&leading_zero(id))
            }
            ProblemKind::OtherKind => write!(
                f,
                "{column} is not written as in the first lines, which tell the two kinds of node \
                 apart"
            ),
            ProblemKind::NotHex => write!(f, "{column} is not a hexadecimal integer"),
            ProblemKind::TooLarge => write!(f, "{column} is larger than {}", u64::MAX),
            ProblemKind::OutsideI64 => {
                write!(f, "{column} is not between {} and {}", i64::MIN, i64::MAX)
            }
            ProblemKind::NotANumber => write!(f, "{column} is not a number"),
            ProblemKind::NotATime => write!(f, "{column} is not a time"),
            ProblemKind::TimeOutOfRange => write!(f, "{column} is too far from 1970"),
            ProblemKind::UnclosedQuote => write!(f, "a quote is not closed"),
            ProblemKind::TextAfterQuote => write!(f, "text follows a closing quote"),
            ProblemKind::LineTooLong { limit } => {
                write!(f, "the line is longer than {limit} bytes")
            }
        }
    }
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
    /// The first [`TextOptions::max_problems`] problems, in line order.
    pub problems: Vec<Problem>,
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
    /// A Matrix Market file, whose line of sizes would be read as an edge.
    MatrixMarket,
    /// The first line declares two kinds of node (KONECT's `% bip`), which both count from
    /// 1, and no prefix on the identifiers of one column tells them apart in the first
    /// lines: they would be read as one.
    TwoKinds,
    /// A column was asked for by a name the header does not have.
    UnknownColumn {
        /// The name asked for.
        name: String,
        /// The names in the header.
        header: Vec<String>,
    },
    /// A column was asked for by name, and the input has no header.
    NoHeader {
        /// The name asked for.
        name: String,
    },
    /// A column was asked for by a position the header does not have.
    BeyondHeader {
        /// The position asked for, from 0.
        index: usize,
        /// Columns in the header.
        header: usize,
    },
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
            Self::MatrixMarket => f.write_str("it is a Matrix Market file, which is not read yet"),
            Self::TwoKinds => f.write_str("its first line, % bip, declares two kinds of node"),
            Self::UnknownColumn { name, .. } => write!(f, "it has no column named {name}"),
            Self::NoHeader { name } => {
                write!(f, "it has no header, so there is no column named {name}")
            }
            Self::BeyondHeader { index, header } => write!(
                f,
                "column {} was asked for and the header has {header}",
                index + 1
            ),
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
