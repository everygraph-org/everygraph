// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a table of Parquet files is asked for ([`ParquetOptions`]) and what it settles
//! ([`ParquetLayout`]).

#[cfg(doc)]
use super::ParquetTable;
use crate::text::{IdType, OnInvalid, TimeUnit, Times};

/// Options of [`ParquetTable::open`]. The default reads the source and target columns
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
    /// The unit of a time column that holds plain numbers. Without it integers are kept as
    /// they are, and a column of floating-point numbers is refused.
    pub time_unit: Option<TimeUnit>,
    /// How many of the files, the first ones, are a table of nodes: each of their rows is an
    /// identifier, and a node of the graph also when no edge has it.
    pub node_files: usize,
    /// The column of the table of nodes that has their identifiers. Default: `id`, else
    /// `node`, else its first.
    pub node_id: Option<String>,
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
            time_unit: None,
            node_files: 0,
            node_id: None,
            on_invalid: OnInvalid::Refuse,
            max_problems: 10,
        }
    }
}

/// What [`ParquetTable::open`] settled. Positions index [`ParquetLayout::columns`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParquetLayout {
    /// The names of the columns: those at the top of the schema of the first file of edges,
    /// then those that the names of its folders give.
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
    /// [`IdType::Integer`], [`IdType::Signed`] or [`IdType::String`], from the type of
    /// the id columns.
    pub ids: IdType,
    /// Rows of the files of edges, as they declare them.
    pub rows: u64,
    /// The table of nodes, when there is one.
    pub nodes: Option<NodesLayout>,
}

/// What [`ParquetTable::open`] settled of a table of nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodesLayout {
    /// The names of its columns, as [`ParquetLayout::columns`].
    pub columns: Vec<String>,
    /// Position of the column of the identifiers.
    pub id: usize,
    /// Rows of its files.
    pub rows: u64,
}
