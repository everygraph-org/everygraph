// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a Parquet reader is asked for ([`ParquetOptions`]) and what it settles
//! ([`ParquetLayout`]).

#[cfg(doc)]
use super::ParquetReader;
#[cfg(doc)]
use crate::text::Batch;
use crate::text::{IdType, OnInvalid, TimeUnit, Times};

/// Options of [`ParquetReader::open`]. The default reads the source and target columns
/// the text reader would pick by name, else the first two that have one, and refuses invalid
/// rows.
#[derive(Clone, Debug)]
pub struct ParquetOptions {
    /// The source column: its name, or its position from 1. Default: of the columns without
    /// another role, the one named `from`, `source` or `src` if they have the pair
    /// `from`/`to`, `source`/`target` or `src`/`dst`, else the first that has a name; or the
    /// other of the two when this one is the target that was asked for.
    pub source: Option<String>,
    /// The target column. Default: `to`, `target` or `dst` as for the source, else the
    /// second that has a name.
    pub target: Option<String>,
    /// A weight column, read as a 64-bit float.
    pub weight: Option<String>,
    /// A time column.
    pub time: Option<String>,
    /// An edge-type column, kept as bytes.
    pub kind: Option<String>,
    /// Other columns to keep, as bytes, in this order.
    pub extra: Vec<String>,
    /// The unit of a time column that holds plain numbers. Without it integers are kept as
    /// they are, and a column of floating-point numbers is refused.
    pub time_unit: Option<TimeUnit>,
    /// What to do with invalid rows.
    pub on_invalid: OnInvalid,
    /// How many problems to keep for the report; all are counted.
    pub max_problems: usize,
}

impl Default for ParquetOptions {
    fn default() -> Self {
        Self {
            source: None,
            target: None,
            weight: None,
            time: None,
            kind: None,
            extra: Vec::new(),
            time_unit: None,
            on_invalid: OnInvalid::Refuse,
            max_problems: 10,
        }
    }
}

/// What [`ParquetReader::open`] settled. Positions index [`ParquetLayout::columns`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParquetLayout {
    /// The names of the columns at the top of the schema.
    pub columns: Vec<String>,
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
    /// [`IdType::Integer`], [`IdType::Signed`] or [`IdType::String`], from the type of
    /// the id columns.
    pub ids: IdType,
    /// Rows of the file, as its row groups declare them.
    pub rows: u64,
    /// Row groups of the file.
    pub row_groups: usize,
}
