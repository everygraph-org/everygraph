// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a read gives: the problems met, the counts, and the errors.

use std::fmt;

use everygraph_core::{InsufficientBudget, MemoryError, ReadError};

use super::thrift;
#[cfg(doc)]
use super::{ParquetOptions, ParquetReader};
use crate::table;
#[cfg(doc)]
use crate::text::OnInvalid;
use crate::text::{beyond_columns, no_column_left, same_column};

/// Why a row is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProblemKind {
    /// The value is null.
    Null,
    /// The identifier has no bytes, as an empty field of a text.
    Empty,
    /// The time is too far from 1970 to be held in its unit.
    TimeOutOfRange,
    /// The number does not fit in an `i64`, in a time column without a unit.
    OutsideI64,
}

/// One invalid row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The row, from 0, in file order.
    pub row: u64,
    /// The name of the column the problem is in.
    pub column: String,
    /// What is wrong.
    pub kind: ProblemKind,
}

impl fmt::Display for Problem {
    /// `weight is null`, without location or full stop.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let column = &self.column;
        match self.kind {
            ProblemKind::Null => write!(f, "{column} is null"),
            ProblemKind::Empty => write!(f, "{column} is empty"),
            ProblemKind::TimeOutOfRange => write!(f, "{column} is too far from 1970"),
            ProblemKind::OutsideI64 => {
                write!(f, "{column} is not between {} and {}", i64::MIN, i64::MAX)
            }
        }
    }
}

/// Counts of a whole read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Valid rows, handed out in batches.
    pub rows: u64,
    /// Invalid rows.
    pub invalid_rows: u64,
    /// Weights of the valid rows that are integers a 64-bit float does not hold, given as
    /// the nearest one.
    pub rounded_weights: u64,
    /// Times of the valid rows with a digit beyond a microsecond, or beyond a nanosecond in
    /// the unit of these, given without it.
    pub truncated_times: u64,
    /// The first [`ParquetOptions::max_problems`] problems, in row order.
    pub problems: Vec<Problem>,
}

/// The rows and problems of one row group ([`ParquetReader::read_row_group`]), for
/// [`ParquetReader::summarize`].
#[derive(Debug)]
pub struct Tally {
    pub(super) rows: u64,
    pub(super) invalid: u64,
    pub(super) rounded_weights: u64,
    pub(super) truncated_times: u64,
    pub(super) problems: Vec<Problem>,
}

impl Tally {
    /// Valid rows of the row group.
    #[must_use]
    pub const fn rows(&self) -> u64 {
        self.rows
    }
}

impl table::Tally for Tally {
    type Problem = Problem;

    fn rows(&self) -> u64 {
        self.rows
    }

    fn problems(&mut self) -> &mut Vec<Problem> {
        &mut self.problems
    }
}

/// The result of [`ParquetReader::read`].
#[derive(Debug)]
pub struct ParquetOutput<T> {
    /// What the function returned for each batch, in file order. The function is not
    /// called on empty batches.
    pub batches: Vec<T>,
    /// Counts.
    pub summary: Summary,
}

/// Why a Parquet file cannot be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum ParquetError {
    /// The byte source failed.
    Read(ReadError),
    /// The file changed after it was opened.
    Changed,
    /// The file is not valid Parquet, or declares sizes its bytes do not justify.
    InvalidInput(String),
    /// The file uses a feature this reader does not read.
    Unsupported(String),
    /// A column was asked for by a name the schema does not have at its top.
    UnknownColumn {
        /// The name asked for.
        name: String,
        /// The names at the top of the schema.
        columns: Vec<String>,
    },
    /// A column was asked for by a position the schema does not have.
    BeyondColumns {
        /// The position asked for, from 1.
        position: usize,
        /// Columns at the top of the schema.
        columns: usize,
    },
    /// Fewer than two of so many columns are left for the source and the target: the others
    /// were asked for in another role.
    NoColumnLeft(usize),
    /// This column was asked for as the source and as the target: every row would be a
    /// self-loop.
    SameColumn(String),
    /// No unit was given for this time column of floating-point numbers.
    FractionOfTime(String),
    /// A unit was given for this column, whose type of times has its own.
    UnitOfDates(String),
    /// The budget cannot hold a step: refused before it allocates.
    Budget(InsufficientBudget),
    /// Memory that fits the budget could not be allocated.
    Memory(MemoryError),
    /// Rows were invalid and [`OnInvalid::Refuse`] was in force.
    InvalidRows(Box<Summary>),
}

impl fmt::Display for ParquetError {
    /// The part of `Cannot read FILE: …` after the colon, without full stop.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(cause) => write!(f, "{cause}"),
            Self::Changed => f.write_str("it changed while it was read"),
            Self::InvalidInput(reason) => write!(f, "it is not a valid Parquet file ({reason})"),
            Self::Unsupported(what) => write!(f, "{what} is not supported"),
            Self::UnknownColumn { name, .. } => write!(f, "it has no column named {name}"),
            Self::BeyondColumns { position, columns } => {
                f.write_str(&beyond_columns(*position, *columns))
            }
            Self::NoColumnLeft(columns) => f.write_str(&no_column_left(*columns)),
            Self::SameColumn(name) => f.write_str(&same_column(name)),
            Self::FractionOfTime(column) => {
                write!(f, "{column} has numbers with a fraction, and no unit")
            }
            Self::UnitOfDates(column) => write!(f, "{column} has dates, which take no unit"),
            Self::Budget(e) => e.fmt(f),
            Self::Memory(e) => e.fmt(f),
            Self::InvalidRows(summary) => match summary.invalid_rows {
                1 => f.write_str("1 row is not valid"),
                n => write!(f, "{n} rows are not valid"),
            },
        }
    }
}

impl std::error::Error for ParquetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(cause) => Some(cause),
            Self::Budget(cause) => Some(cause),
            Self::Memory(cause) => Some(cause),
            _ => None,
        }
    }
}

impl From<ReadError> for ParquetError {
    fn from(cause: ReadError) -> Self {
        Self::Read(cause)
    }
}

impl From<InsufficientBudget> for ParquetError {
    fn from(cause: InsufficientBudget) -> Self {
        Self::Budget(cause)
    }
}

impl From<thrift::Malformed> for ParquetError {
    fn from(e: thrift::Malformed) -> Self {
        Self::InvalidInput(e.0.to_owned())
    }
}

pub(super) fn invalid(reason: &str) -> ParquetError {
    ParquetError::InvalidInput(reason.to_owned())
}

pub(super) fn unsupported(what: &str) -> ParquetError {
    ParquetError::Unsupported(what.to_owned())
}
