// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The input of a build ([`EdgeTable`]): a table with an edge in each row, read in blocks, and
//! each block in batches of columns ([`Edges`]).
//!
//! Text ([`TextReader`]) and Parquet ([`ParquetTable`]) give their rows through it, and a
//! caller can give columns that it holds in memory. Integers go in as integers, text as bytes
//! with where each value ends, and a column that names its values by their positions in a
//! dictionary as these positions ([`Keys::Coded`]). The build knows nothing else of its input, so
//! the same rows with the same [`Columns`] give the same graph, whatever holds them.

use std::ops::Range;

use everygraph_core::{InsufficientBudget, Memory};

use crate::build::BuildError;
use crate::ids::{KeyKind, Keys};
use crate::text::{
    IdType, Layout, OnInvalid, ReaderBytes, Remarks, Times, column_name, grow_within,
};
#[cfg(doc)]
use crate::{parquet::ParquetTable, text::TextReader};

/// A column that is read: its position from 0, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// Its position in the table, from 0.
    pub position: usize,
    /// Its name in the header, or its position from 1.
    pub name: String,
}

/// The columns of a table that a build reads, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Columns {
    /// The types of the identifiers of the source and of the target, never [`IdType::Auto`]:
    /// one type, but where they are [nodes of two types](Self::node_types).
    pub ids: [IdType; 2],
    /// The kinds that the dictionary keeps them as, where the table says it: one, as their type.
    pub kinds: [Option<KeyKind>; 2],
    /// The types of node of the source and of the target, where they are two.
    pub node_types: Option<[String; 2]>,
    /// The columns that give the types of node of the source and of the target of each row.
    pub types: Option<[Column; 2]>,
    /// The source.
    pub source: Column,
    /// The target.
    pub target: Column,
    /// The weight.
    pub weight: Option<Column>,
    /// The time.
    pub time: Option<Column>,
    /// The identifiers of the table of nodes that is read with the edges.
    pub node: Option<Column>,
    /// How the time column is read, when there is one.
    pub times: Option<Times>,
    /// Whether the names are those of a header.
    pub header: bool,
    /// The separator, the lines passed over and the decimal mark, where the caller said them.
    pub form: Option<String>,
    /// Whether lines at the head of the table were passed over as comments.
    pub comments: bool,
    /// Whether the zeros at the start of an integer are dropped.
    pub drops_zeros: bool,
    /// What is done with rows that cannot be read.
    pub on_invalid: OnInvalid,
}

impl From<&Layout> for Columns {
    fn from(layout: &Layout) -> Self {
        let column = |position| Column {
            position,
            name: layout.column_name(position),
        };
        Self {
            ids: layout.ids.each_ref().map(|ids| ids.read),
            kinds: [0, 1].map(|end| layout.keeps_text(end).then_some(KeyKind::Bytes)),
            node_types: layout.node_types.as_ref().map(|types| types.names.clone()),
            types: layout.types.map(|types| types.map(column)),
            source: column(layout.source),
            target: column(layout.target),
            weight: layout.weight.map(column),
            time: layout.time.map(column),
            node: layout.nodes.as_ref().map(|nodes| Column {
                position: nodes.id,
                name: column_name(Some(&nodes.columns), nodes.id),
            }),
            times: layout.times,
            header: layout.header.is_some(),
            form: layout.form.clone(),
            comments: layout.comments.lines > 0,
            drops_zeros: layout.reads_zeros(),
            on_invalid: layout.on_invalid,
        }
    }
}

/// The edges of consecutive rows, a column each, all of one length.
#[derive(Clone, Copy, Debug)]
pub struct Edges<'a> {
    /// The source identifiers.
    pub source: Keys<'a>,
    /// The target identifiers.
    pub target: Keys<'a>,
    /// The weights, when the table has them.
    pub weight: Option<&'a [f64]>,
    /// The times, when the table has them, in the unit that [`Times`] says.
    pub time: Option<&'a [i64]>,
    /// The names of the types of node of the source and of the target, when the table has columns
    /// of them: each a [name](crate::ids::is_type_name).
    pub types: Option<[Keys<'a>; 2]>,
    /// What reading them went over.
    pub passed: Passed,
}

/// What the read of a batch went over: more than its valid rows say, and a few bytes of a file may
/// give any amount of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Passed {
    /// Rows, also those that are not valid. A text gives the valid ones alone: the bytes of a
    /// block bound the others.
    pub rows: usize,
    /// Bytes of text made for them, which the input does not have as they are.
    pub text: usize,
}

impl<'a> Edges<'a> {
    /// Those of `rows`, of the same read.
    pub(crate) fn of(&self, rows: Range<usize>) -> Self {
        Self {
            source: self.source.of(rows.clone()),
            target: self.target.of(rows.clone()),
            weight: self.weight.map(|weights: &'a [f64]| &weights[rows.clone()]),
            time: self.time.map(|times: &'a [i64]| &times[rows.clone()]),
            types: self
                .types
                .map(|types| types.map(|names| names.of(rows.clone()))),
            passed: self.passed,
        }
    }

    /// The identifiers of the source and of the target.
    pub(crate) fn ends(&self) -> [Keys<'a>; 2] {
        [self.source, self.target]
    }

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

/// The most that reading one block holds, in bytes and in batches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSizes {
    /// What a refusal and a report call this memory, as "text blocks in flight".
    pub name: &'static str,
    /// The bytes of the memory a block is read in.
    pub memory: u64,
    /// Of these, the bytes that come from the budget's pages, in one buffer.
    pub pages: u64,
    /// The values of the dictionaries of its two identifiers ([`Keys::Coded`]): the build looks
    /// each of them up once, and keeps what it found beside the block.
    pub coded: u64,
    /// Rows of a batch.
    pub batch_rows: u64,
    /// Batches of a block beyond one for each [`batch_rows`](Self::batch_rows) of its valid
    /// rows.
    pub batches: u64,
    /// The bytes of the counts of its tally.
    pub tally: u64,
    /// The bytes of the problems of its tally.
    pub problems: u64,
    /// The bytes of the problems of the table that are kept ([`Tallies`]).
    pub kept: u64,
}

impl BlockSizes {
    /// The bytes of what a build keeps of the values that it looked up in a block.
    pub(crate) fn looked_up(&self) -> u64 {
        self.coded.saturating_mul(8)
    }

    /// The most batches that `rows` valid rows in `blocks` blocks are read in.
    pub(crate) fn most_batches(&self, rows: u64, blocks: u64) -> u64 {
        rows.div_ceil(self.batch_rows.max(1)) + blocks.saturating_mul(self.batches)
    }
}

/// The most rows of a block that a plan samples, and the most that it goes over: so a plan does
/// not wait for valid ones.
pub(crate) const SAMPLED_ROWS: usize = 1 << 20;

/// What a read of a block says of its rows beside their number.
#[derive(Clone, Copy, Debug)]
pub enum Say {
    /// Its problems, and its remarks: of the rows whose source and target fit these kinds, of
    /// every row without them.
    All(Option<[KeyKind; 2]>),
    /// Nothing: a read before it said it. It holds no problem.
    Nothing,
}

impl Say {
    /// Of the `most` problems that a table keeps, those that the read keeps.
    pub(crate) fn problems(self, most: usize) -> usize {
        match self {
            Self::All(_) => most,
            Self::Nothing => 0,
        }
    }

    /// Whether the read remarks on its rows.
    pub(crate) fn remarks(self) -> bool {
        matches!(self, Self::All(_))
    }

    /// The kinds whose rows alone are remarked on.
    pub(crate) fn only(self) -> Option<[KeyKind; 2]> {
        match self {
            Self::All(only) => only,
            Self::Nothing => None,
        }
    }
}

/// What one block of a table counted.
pub trait Tally: Send {
    /// What is said of an invalid row.
    type Problem: Send;

    /// Its valid rows.
    fn rows(&self) -> u64;

    /// Counts `rows` of its valid rows as invalid: their identifier is of another kind.
    fn reject(&mut self, rows: u64);

    /// What is said of its invalid rows, in their order.
    fn problems(&mut self) -> &mut Vec<Self::Problem>;
}

/// The tallies of every block of a table, recorded in any order and more than once, for
/// [`EdgeTable::summarize`]: each block's counts, and of their problems only the first of the
/// table, as many as are kept.
#[derive(Debug)]
pub struct Tallies<T: Tally> {
    blocks: Vec<Option<T>>,
    /// The first problems by block, then in their order.
    first: Vec<(usize, T::Problem)>,
    most: usize,
}

impl<T: Tally> Tallies<T> {
    /// Those of `blocks` blocks, none recorded yet, which keep `most` problems.
    #[must_use]
    pub fn new(blocks: usize, most: usize) -> Self {
        Self {
            blocks: (0..blocks).map(|_| None).collect(),
            first: Vec::new(),
            most,
        }
    }

    /// Records the tally of block `block`; whether it is the first of that block. A
    /// later one, of the same rows, replaces it and its problems are not kept again.
    pub fn record(&mut self, block: usize, mut tally: T) -> bool {
        let mut problems = std::mem::take(tally.problems());
        let first = self.blocks[block].replace(tally).is_none();
        let at = self.first.partition_point(|&(b, _)| b < block);
        if first && at < self.most && !problems.is_empty() {
            // The problems past the most kept are dropped before the rest are added, so
            // that the list never holds more than the most.
            problems.truncate(self.most - at);
            self.first.truncate(self.most - problems.len());
            grow_within(&mut self.first, problems.len(), self.most);
            let kept = problems.into_iter().map(|p| (block, p));
            self.first.splice(at..at, kept);
        }
        first
    }

    /// The tally of every block recorded, in block order, with the problems kept.
    pub fn into_tallies(self) -> impl Iterator<Item = T> {
        let mut blocks = self.blocks;
        let mut first = self.first;
        // Each block's problems, from the last block, in as many slots as there are.
        while let Some(&(block, _)) = first.last() {
            let start = first.partition_point(|&(b, _)| b < block);
            let problems = first.drain(start..).map(|(_, p)| p);
            if let Some(tally) = &mut blocks[block] {
                *tally.problems() = problems.collect();
            }
        }
        blocks.into_iter().flatten()
    }
}

/// The counts of a whole table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Valid rows, of edges.
    pub rows: u64,
    /// Valid rows of the table of nodes.
    pub node_rows: u64,
    /// Invalid rows of both, which are left out.
    pub invalid_rows: u64,
    /// Of these, those of the table of nodes.
    pub invalid_nodes: u64,
    /// What there is to say of the valid rows.
    pub remarks: Remarks,
}

/// A table of edges, as a build reads it: its blocks in parallel, and more than once. Every
/// read of a block gives the same rows.
pub trait EdgeTable: Sync {
    /// The memory a block is read in, kept from block to block.
    type Buffers: Send;
    /// What a block counted.
    type Tally: Tally;

    /// The columns it reads.
    fn columns(&self) -> Columns;

    /// Number of blocks.
    ///
    /// # Errors
    ///
    /// [`BuildError::Compressed`] for a table that has no blocks yet.
    fn blocks(&self) -> Result<usize, BuildError>;

    /// How many of the blocks, the first ones, are of a table of nodes: an identifier a row,
    /// given as its source and as its target. Each is a node of the graph, also when no edge
    /// has it.
    fn node_blocks(&self) -> usize {
        0
    }

    /// The rows of edges that it declares, where it does: it has no more that are valid.
    fn rows(&self) -> Option<u64> {
        None
    }

    /// The position of the first row of block `block`: that of a row increases along the
    /// table, and is below 2^63.
    fn first_row(&self, block: usize) -> u64;

    /// What reading any of its blocks holds at the most.
    fn block_sizes(&self) -> BlockSizes;

    /// What it holds for as long as it lives, which the plan of its build counts in every stage.
    fn holds(&self) -> ReaderBytes;

    /// Reserves that in `memory`, the budget of its build, in place of the budget that has it, but
    /// for the scratch, which the build reserves.
    ///
    /// # Errors
    ///
    /// `memory` does not hold it.
    fn hold_in(&self, memory: &Memory) -> Result<(), InsufficientBudget>;

    /// No fewer than its distinct identifiers.
    fn ids_at_most(&self) -> u64;

    /// The tallies of `blocks` blocks, none recorded yet.
    fn tallies(&self, blocks: usize) -> Tallies<Self::Tally>;

    /// Rows of its table of nodes, as it declares them.
    fn node_rows(&self) -> u64 {
        0
    }

    /// What the first `rows` rows of block `block`, of edges, valid or not ([`Passed::rows`]),
    /// are of all the edges: the part and the whole, in a measure that the rows follow. A text
    /// gives the bytes of the whole block: none has more than `SAMPLED_ROWS`.
    fn share(&self, block: usize, rows: u64) -> (u64, u64);

    /// The bytes that a build reads for its dictionary: those of the input, and of the plain copy
    /// of a compressed one.
    fn input_bytes(&self) -> u64;

    /// About as many of them as block `block` has.
    fn bytes_of(&self, block: usize) -> u64;

    /// What makes it ready to be read, and the least that this holds beside
    /// [`holds`](Self::holds), before a block is read.
    fn opening(&self) -> (&'static str, u64);

    /// The memory for a block. The caller has reserved [`BlockSizes::memory`] for it in
    /// `memory`, where what a block takes beyond that is reserved as it is read.
    fn buffers(&self, memory: &Memory) -> Self::Buffers;

    /// Reads block `block` in `buffers`, and calls `each` with the valid rows of each batch,
    /// in their order; the tally has what `say` asks for. A batch without a valid row is given
    /// too where a block has any number of them, so that `each` can end the read there. In a
    /// block, a column that is coded has one dictionary. The rows with an identifier that does
    /// not fit its kind are given too.
    ///
    /// # Errors
    ///
    /// The block could not be read ([`BuildError::InputChanged`] where it is shorter than it
    /// was), or `each` failed, which ends the read.
    fn read_block<E: From<BuildError>>(
        &self,
        block: usize,
        buffers: &mut Self::Buffers,
        say: Say,
        each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Self::Tally, E>;

    /// The counts of the table from the `tallies` of all its blocks, in their order.
    ///
    /// # Errors
    ///
    /// Rows are invalid, under [`OnInvalid::Refuse`].
    fn summarize(&self, tallies: impl Iterator<Item = Self::Tally>) -> Result<Counts, BuildError>;
}
