// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a read gives: the problems met, the counts, and the errors.

use std::fmt;

use everygraph_core::{InsufficientBudget, MemoryError, ReadError};

use super::{Files, thrift};
#[cfg(doc)]
use super::{ParquetOptions, ParquetTable};
use crate::table;
#[cfg(doc)]
use crate::text::OnInvalid;
use crate::text::{
    CrossedType, NOT_A_TYPE, NameTwice, Open, UnknownColumn, beyond_columns, no_column_left,
    question, same_column, table_of_nodes,
};

/// Why a row is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProblemKind {
    /// The value is null.
    Null,
    /// The identifier has no bytes, as an empty field of a text.
    Empty,
    /// The value names no type of node ([`is_type_name`](crate::ids::is_type_name)).
    NotAType,
    /// The time is too far from 1970 to be held in its unit.
    TimeOutOfRange,
    /// The number does not fit in an `i64`, in a time column without a unit.
    OutsideI64,
}

/// One invalid row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file, by its position among those of the table.
    pub file: usize,
    /// The row, from 0, in the file.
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
            ProblemKind::NotAType => write!(f, "{column} {NOT_A_TYPE}"),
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
    /// Valid rows of edges.
    pub rows: u64,
    /// Valid rows of nodes.
    pub node_rows: u64,
    /// Invalid rows, those of nodes too.
    pub invalid_rows: u64,
    /// Of these, those of nodes.
    pub invalid_nodes: u64,
    /// Weights of the valid rows with more digits than a 64-bit float keeps, given as the nearest
    /// one.
    pub rounded_weights: u64,
    /// Times of the valid rows with a digit beyond a microsecond, or beyond a nanosecond in
    /// the unit of these, given without it.
    pub truncated_times: u64,
    /// Identifiers of the valid rows that are not UTF-8.
    pub not_utf8: u64,
    /// As [`Remarks::missing_cells`](crate::text::Remarks::missing_cells).
    pub missing_cells: Vec<(String, u64)>,
    /// The first [`ParquetOptions::max_problems`] problems, in row order.
    pub problems: Vec<Problem>,
    /// The names of the files that these are in ([`Files::name`]), in their order: of an error,
    /// when the table has several.
    pub files: Vec<(usize, String)>,
}

/// The rows and problems of one block, for [`ParquetTable::summary`].
#[derive(Debug, Default)]
pub struct Tally {
    pub(super) rows: u64,
    pub(super) invalid: u64,
    pub(super) rounded_weights: u64,
    pub(super) truncated_times: u64,
    pub(super) not_utf8: u64,
    /// The cells that have each value for none, in the columns that are read; empty where there is
    /// no such value.
    pub(super) missing_cells: Vec<u64>,
    pub(super) problems: Vec<Problem>,
}

impl Tally {
    /// Valid rows of the block.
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

    fn reject(&mut self, rows: u64) {
        self.rows -= rows;
        self.invalid += rows;
    }

    fn problems(&mut self) -> &mut Vec<Problem> {
        &mut self.problems
    }
}

/// Why a table of Parquet files cannot be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum ParquetError {
    /// The byte source failed.
    Read(ReadError),
    /// The file changed after it was opened.
    Changed,
    /// The file is of another kind: it does not start with the magic of Parquet.
    NotParquet,
    /// The file is not valid Parquet, or declares sizes its bytes do not justify.
    InvalidInput(String),
    /// The file uses a feature this reader does not read.
    Unsupported(String),
    /// The pages of a column are compressed with this codec, which is not read.
    Codec(&'static str),
    /// A column of a type that its role does not take.
    WrongType {
        /// The column.
        column: String,
        /// What it is: `a list`, `DOUBLE`.
        of: String,
        /// The role: `a source`, `a weight`.
        role: &'static str,
    },
    /// Two columns of identifiers are of two types: a source and a target, or one of a table of
    /// nodes and one of the edges. Each is its name and its type.
    TwoTypes([(String, String); 2]),
    /// A column was asked for by a name the schema does not have at its top.
    UnknownColumn(Box<UnknownColumn>),
    /// No column has the name that one that is read has in the first file.
    NotAsFirst(Box<UnknownColumn>),
    /// More than one column has the name of one that is read.
    NameTwice(Box<NameTwice>),
    /// The column at a position has another name than in the first file, where no name tells the
    /// column that is read: it is blank, or two have it.
    OtherName {
        /// The position, from 1.
        position: usize,
        /// The name in this file.
        name: String,
        /// The name in the first file.
        first: String,
        /// The parameter of a read that asks for the column.
        option: &'static str,
        /// The positions, from 1, by which it asks for another column of the first file that has that
        /// name: those of the first three.
        others: Vec<usize>,
    },
    /// A column was asked for by a position the schema does not have.
    BeyondColumns {
        /// The position asked for, from 1.
        position: usize,
        /// Columns at the top of the schema.
        columns: usize,
        /// Whether it is a table of nodes.
        of_nodes: bool,
    },
    /// Fewer than two of so many columns are left for the source and the target: the others
    /// were asked for in another role.
    NoColumnLeft(usize),
    /// More than one table is possible: a column that is an end only by its place may have no nodes.
    Open(Box<Open>),
    /// This column was asked for as the source and as the target: every row would be a
    /// self-loop.
    SameColumn(String),
    /// A type of node has the name of the column of the other end.
    CrossedType(Box<CrossedType>),
    /// The columns of the edges give the types of the nodes, by their names or by their values, and a
    /// table of nodes, which does not say the type of each, is read with them.
    TypesAndNodes,
    /// This column has the identifiers of a table of nodes, `:ID`, and none has the ends of an edge.
    OfNodes(String),
    /// No unit was given for this time column of floating-point numbers.
    FractionOfTime(String),
    /// A unit was given for this column, whose type of times has its own.
    UnitOfDates(String),
    /// The identifiers were asked for in another type than that of their column.
    IdsOfType {
        /// The column.
        column: String,
        /// Its type.
        of: String,
    },
    /// This column is not of the type it has in the first file.
    OtherType {
        /// The column.
        column: String,
        /// Its type.
        of: String,
        /// That of the first file.
        first: String,
    },
    /// The name of a folder is not a value of the role it was asked for in.
    Folder {
        /// The folder, as `day=2024-03-01`.
        folder: String,
        /// `time` or `weight`.
        role: &'static str,
    },
    /// Of the many files of a table, one cannot be read.
    InFile {
        /// Its name ([`Files::name`]).
        file: String,
        /// Why.
        cause: Box<ParquetError>,
    },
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
            Self::NotParquet => f.write_str("it is not a Parquet file"),
            Self::InvalidInput(reason) => write!(f, "it is not a valid Parquet file ({reason})"),
            Self::Unsupported(what) => write!(f, "{what} is not supported"),
            Self::Codec(name) => {
                write!(f, "its pages are compressed with {name}, which is not read")
            }
            Self::WrongType { column, of, role } => {
                write!(f, "{column} is {of}, which cannot be {role}")
            }
            Self::TwoTypes([(a, of_a), (b, of_b)]) => {
                write!(
                    f,
                    "{a} is {of_a} and {b} is {of_b}, and identifiers have one type"
                )
            }
            Self::UnknownColumn(unknown) => unknown.fmt(f),
            Self::NotAsFirst(unknown) => write!(f, "{unknown}, as the first file has"),
            Self::NameTwice(twice) => twice.fmt(f),
            Self::OtherName {
                position,
                name,
                first,
                ..
            } => {
                let [name, first] = [name, first].map(|name| match name.trim() {
                    "" => "without a name",
                    _ => name,
                });
                write!(f, "column {position} is {name}, and {first} in the first file")
            }
            Self::BeyondColumns {
                position, columns, ..
            } => f.write_str(&beyond_columns(*position, *columns)),
            Self::NoColumnLeft(columns) => f.write_str(&no_column_left(*columns)),
            Self::Open(open) => f.write_str(&question(open)),
            Self::SameColumn(name) => f.write_str(&same_column(name)),
            Self::CrossedType(crossed) => crossed.fmt(f),
            Self::TypesAndNodes => f.write_str(
                "its columns give types of node, and a table of nodes does not say the type of each",
            ),
            Self::OfNodes(column) => f.write_str(&table_of_nodes(column)),
            Self::FractionOfTime(column) => {
                write!(f, "{column} has numbers with a fraction, and no unit")
            }
            Self::UnitOfDates(column) => write!(f, "{column} has dates, which take no unit"),
            Self::IdsOfType { column, of } => {
                write!(
                    f,
                    "{column} is {of}, which says how its identifiers are read"
                )
            }
            Self::OtherType { column, of, first } => {
                write!(f, "{column} is {of}, and {first} in the first file")
            }
            Self::Folder { folder, role } => write!(f, "the folder {folder} is not a {role}"),
            Self::InFile { file, cause } => write!(f, "{file}: {cause}"),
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
            Self::InFile { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

impl ParquetError {
    /// The error of file `file` of `files`: which one it is, where there are several and it
    /// says something of the file alone.
    pub(super) fn in_file(self, files: &impl Files, file: usize) -> Self {
        match self {
            Self::Budget(_) | Self::Memory(_) | Self::InvalidRows(_) | Self::InFile { .. } => self,
            cause if files.count() > 1 => Self::InFile {
                file: files.name(file),
                cause: Box::new(cause),
            },
            cause => cause,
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
