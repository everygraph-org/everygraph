// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a table of Parquet files is asked for ([`ParquetOptions`]).

#[cfg(doc)]
use super::ParquetTable;
use crate::text::{IdType, Missing, OnInvalid, TimeUnit};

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
    /// The type of the identifiers. Their columns say it: another one is refused.
    pub ids: IdType,
    /// The types of node of the source and of the target, where they are two: then the same
    /// identifier in the two columns is two nodes.
    pub node_types: Option<[String; 2]>,
    /// The columns that give the type of node of the source and of the target of each row, each of
    /// text. Default: as in [`TextOptions::types`](crate::text::TextOptions::types).
    pub types: Option<[String; 2]>,
    /// As in [`TextOptions::one_set`](crate::text::TextOptions::one_set).
    pub one_set: bool,
    /// How many of the files, the first ones, are a table of nodes: each of their rows is an
    /// identifier, and a node of the graph also when no edge has it.
    pub node_files: usize,
    /// The column of the table of nodes that has their identifiers. Default: `id`, else
    /// `node`, else its first.
    pub node_id: Option<String>,
    /// The values of a cell that is an empty one, as in
    /// [`TextOptions::missing`](crate::text::TextOptions::missing). A column of numbers or of times
    /// has a value where one of its own is what that text reads as: 999 in one of integers or of
    /// floating-point numbers, `9999-12-31` in one of dates, and `NA` in none of them.
    pub missing: Missing,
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
            ids: IdType::Auto,
            node_types: None,
            types: None,
            one_set: false,
            node_files: 0,
            node_id: None,
            missing: Missing::default(),
            on_invalid: OnInvalid::Refuse,
            max_problems: 10,
        }
    }
}
