// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Edge tables in Parquet files, an edge a row, and tables of nodes: one file, or the many of a
//! dataset, read as one table through [`Files`], block by block ([`EdgeTable`]).
//!
//! A Parquet file declares sizes that a reader must not trust, so everything here checks before
//! it allocates:
//!
//! - **The footer** must lie inside the file. Its Thrift is read by a decoder that
//!   checks each declared length against the bytes left and allocates nothing; what is
//!   kept of it (the columns at the top of the schema, the chunks of the columns read)
//!   is reserved in the ledger before each vector grows. Every column chunk must lie
//!   between the magic at the start and the footer.
//! - **The pages** of every chunk read are walked at [`ParquetTable::open`], before any
//!   value is decoded: each page lies inside its chunk; it declares no more bytes than
//!   its codec can make of its compressed bytes (a page of `n` uncompressed bytes holds
//!   exactly `n`, Snappy at most `64n / 3`, gzip `1032n`, zstd `32768n`); a dictionary
//!   comes first and holds no more values than its bytes can; the data pages hold the
//!   chunk's values exactly, in encodings the column's type allows.
//! - **The blocks** of the table are cut in the same walk: a row group, or a part of a large
//!   one that starts where a page of a column does (`TUNING`), so that the threads share the
//!   rows of one large group. A page of another column that a block starts inside is read by
//!   both of its blocks: a block is long enough that this is a small part of the work.
//! - **Reading** a block takes the largest page, dictionary and step of rows that the walk saw
//!   of each column, which the headers give ([`BlockSizes::memory`]): the caller reserves that
//!   before, and nothing more is needed. A page is decompressed into a buffer of exactly its
//!   declared size, and refused if it makes more or fewer bytes; its header, read again, must
//!   pass the checks of the walk. Its values are then decoded a step at a time (modules
//!   `column` and `values`).
//!
//! **Work.** The column chunks read may not overlap, so a read is linear in the rows of the
//! table and in the bytes of its values. Neither has a bound from the bytes of the file: a
//! column of one value has a page of some 50 bytes for its 2^31 rows, and is a valid file. The
//! rows are known once the table is open, before any of them is read: the plan of a build counts
//! them ([`ParquetTable::sample`]), and the build asks at each batch whether to stop. What a
//! block that starts inside a page does again is a small part of its work: the values before it
//! are passed run by run, or counted in the size of the block.
//!
//! # Columns
//!
//! Only columns at the top of the schema, neither nested nor repeated, are read. Ids are
//! integers (`INT32`, `INT64`, signed or unsigned) or bytes (`BYTE_ARRAY`,
//! `FIXED_LEN_BYTE_ARRAY`). A weight is any integer or floating-point column, read as a 64-bit
//! float; those with more digits than it keeps are counted ([`Summary::rounded_weights`]). A
//! time is a `TIMESTAMP`, a `DATE`, an `INT96` timestamp (truncated to microseconds, and
//! counted then: [`Summary::truncated_times`]), an integer in a unit of its own, or a number in
//! [`ParquetOptions::time_unit`], one with a fraction read as the text of it. A null in a
//! column read makes its row invalid, and so does an empty identifier. The other columns are
//! not read.
//!
//! The files of a table have the columns that are read by one name, each of one type. A weight
//! and a time may also be the name of a folder of each file ([`Files::folders`]).
//!
//! Pages may be uncompressed or compressed with Snappy, gzip or zstd; LZ4, Brotli and
//! LZO are refused, as are encrypted files and column chunks in other files.

mod cells;
mod column;
#[cfg(feature = "native")]
#[allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "it lists folders and opens files; wasm32 builds leave out its feature"
)]
mod dataset;
mod meta;
mod open;
mod options;
mod output;
mod pages;
mod select;
mod thrift;
mod values;

use std::sync::{Mutex, PoisonError};

use everygraph_core::{ByteSource, InsufficientBudget, Memory, MemoryKind, Reservation, widen};

use crate::build::{BuildError, Progress, Sample};
use crate::table::{self, BlockSizes, Counts, EdgeTable, Edges, Passed, Say, Tallies};
use crate::text::{
    IdType, Layout, Missing, OnInvalid, ReaderBytes, Remarks, TimeUnit, Times, add_cells,
    grow_within, problems_bytes, type_of_node,
};
use cells::{Absent, is_rounded, time, weight};
use column::Column;
#[cfg(feature = "native")]
pub use dataset::{Dataset, FindError, Place};
use meta::{Leaf, MAGIC, Unit};
pub use options::ParquetOptions;
pub use output::{ParquetError, Problem, ProblemKind, Summary, Tally};
use output::{invalid, unsupported};
use pages::{Named, Room, Start};

/// The sizes that tests shrink to reach every boundary with small files (`crate::hooks`).
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// The most rows of a batch.
    pub step: usize,
    /// The bytes of the pages of a block at the least, decompressed, and a byte a value: the
    /// last block of a row group may have fewer.
    pub block: u64,
}

/// The sizes of a product build: with two identifiers of 8 bytes, a step takes 512 KiB. A block
/// is as long as one of a text: longer ones save no work, and leave the threads less to share.
pub(crate) const TUNING: Tuning = Tuning {
    step: 1 << 15,
    block: 4 << 20,
};

/// What a table reserves for what it keeps.
const TABLE: &str = "Parquet table";

/// A block has this many times the work that its neighbour does again: a page of each column, and
/// its dictionary. So a quarter of a read at most is done twice, however large the pages are, and
/// a row group is shared by as many threads as that allows.
const AGAIN: u64 = 4;

/// The files of a table, which are opened as they are read: a table may have more of them than
/// a process may hold open.
pub trait Files: Sync {
    /// An open file.
    type Source<'a>: ByteSource + Sync
    where
        Self: 'a;

    /// Number of files.
    fn count(&self) -> usize;

    /// Opens file `file`.
    ///
    /// # Errors
    ///
    /// It cannot be opened, or it is known to have changed ([`ParquetError::Changed`]).
    fn open(&self, file: usize) -> Result<Self::Source<'_>, ParquetError>;

    /// The columns that the names of the folders of file `file` give, in the style of Hive:
    /// `day` and `2024-03-01` for `day=2024-03-01/`.
    fn folders(&self, file: usize) -> Vec<(String, String)> {
        let _ = file;
        Vec::new()
    }

    /// What an error calls file `file`.
    fn name(&self, file: usize) -> String {
        format!("file {}", file + 1)
    }

    /// The bytes that the list of the files holds.
    fn holds(&self) -> u64 {
        0
    }
}

/// Files that are open already.
impl<S: ByteSource + Sync> Files for Vec<S> {
    type Source<'a>
        = &'a S
    where
        S: 'a;

    fn count(&self) -> usize {
        self.len()
    }

    fn open(&self, file: usize) -> Result<&S, ParquetError> {
        Ok(&self[file])
    }
}

/// How an identifier is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Unsigned,
    Signed,
    Bytes,
}

impl Role {
    const fn ids(self) -> IdType {
        match self {
            Self::Unsigned => IdType::Integer,
            Self::Signed => IdType::Signed,
            Self::Bytes => IdType::String,
        }
    }
}

/// How a time column is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Time {
    Timestamp(Unit),
    Date,
    Int96,
    Numbers,
    Since1970(TimeUnit),
}

/// Where a weight or a time comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value<T, F> {
    /// The column of this position, among those of a file or those that are read.
    Column(usize, T),
    /// The name of a folder of the file: one value for all its rows.
    Folder(F),
}

impl<T, F> Value<T, F> {
    /// The same, with `slot` of its position.
    fn at(self, slot: impl FnOnce(usize) -> usize) -> Self {
        match self {
            Self::Column(at, how) => Self::Column(slot(at), how),
            folder => folder,
        }
    }
}

/// What each column of a batch reads: a slot (a position among the columns that are read), and
/// how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    /// How the identifiers of the source and of the target are read.
    roles: [Role; 2],
    source: usize,
    /// That of the source in a table of nodes.
    target: usize,
    weight: Option<Value<(), ()>>,
    time: Option<Value<Time, Times>>,
    /// The types of node of the source and of the target.
    types: Option<[usize; 2]>,
}

/// Whether `path`, whose bytes are `source`, is a Parquet file: its name ends in
/// `.parquet`, or its bytes start and end with the magic `PAR1`. Its bytes are not
/// lines: a text reader must not take it.
#[must_use]
pub fn is_parquet<S: ByteSource>(path: &std::path::Path, source: &S) -> bool {
    let named = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("parquet"));
    let magic = |at: u64| {
        let mut bytes = [0_u8; 4];
        source.read_at(at, &mut bytes).is_ok() && bytes == *MAGIC
    };
    let len = source.len();
    named || (len >= 8 && magic(0) && magic(len - 4))
}

/// A file of a table.
#[derive(Debug)]
struct File {
    /// Its length when it was opened first.
    len: u64,
    /// The rows and the blocks of the files before it.
    first_row: u64,
    first_block: usize,
    blocks: Vec<Block>,
    /// Where each block starts in each column that it reads, block after block.
    starts: Vec<Start>,
    /// The weight and the time that the names of its folders give, and whether each has more digits
    /// than are kept; or, where the value of one stands for none, its place in
    /// [`ParquetOptions::missing`].
    weight: Result<(f64, bool), usize>,
    time: Result<(i64, bool), usize>,
}

/// Consecutive rows of a row group.
#[derive(Clone, Copy, Debug)]
struct Block {
    /// The rows of its file before it.
    first_row: u64,
    rows: u64,
}

/// A column that is read, of all the files of a part.
#[derive(Clone, Debug)]
struct Slot {
    name: String,
    leaf: Leaf,
    room: Room,
    /// The values that stand for none ([`ParquetOptions::missing`]) and that its cells may have,
    /// each with its place in these.
    absent: Vec<(usize, Absent)>,
}

impl Slot {
    /// The bytes that it holds.
    fn bytes(&self) -> u64 {
        let absent = self.absent.capacity() * size_of::<(usize, Absent)>();
        widen(self.name.len() + size_of::<Self>() + absent)
    }

    /// The place among `missing` of the value for none that `cell` is.
    fn missing(&self, missing: &Missing, cell: column::Cell<'_>) -> Option<usize> {
        let is = |&&(place, absent): &&(usize, Absent)| absent.is(&missing.values()[place], cell);
        self.absent.iter().find(is).map(|&(place, _)| place)
    }
}

/// The files of a table that are of edges, or those of nodes.
#[derive(Clone, Debug)]
struct Part {
    plan: Plan,
    slots: Vec<Slot>,
}

impl Part {
    /// The bytes that a block of it is read in, `step` rows at a time.
    fn memory(&self, step: usize) -> u64 {
        let columns = (self.slots.iter()).map(|slot| Column::bytes(slot.leaf, slot.room, step));
        // The weights, the times, and whether each row is valid.
        let values =
            8 * (u64::from(self.plan.weight.is_some()) + u64::from(self.plan.time.is_some()));
        columns.fold(widen(step) * (values + 1), u64::saturating_add)
    }

    /// The values of the dictionaries of its identifiers, at the most.
    fn coded(&self) -> u64 {
        let ends = [self.plan.source, self.plan.target];
        ends.map(|slot| widen(self.slots[slot].room.entries))
            .iter()
            .sum()
    }
}

/// A table of Parquet files, ready to be read, once or several times.
#[derive(Debug)]
pub struct ParquetTable<F> {
    files: F,
    layout: Layout,
    /// Rows of the files of edges, as they declare them.
    rows: u64,
    /// What is kept of each file.
    kept: Vec<File>,
    edges: Part,
    nodes: Option<Part>,
    /// The blocks of all the files: those of the table of nodes first, `node_blocks` of them.
    blocks: usize,
    node_blocks: usize,
    /// The most batches of a block.
    batches: u64,
    /// The most rows of a block.
    most_rows: u64,
    /// What the row group that names the most identifiers does.
    named: [Named; 2],
    /// What the names of its columns take.
    names: u64,
    /// The ledger's count of what is kept, in the budget that the table was opened in, where each
    /// file has its own, or in that of its build.
    held: Mutex<Vec<Reservation>>,
    /// The most that opening it takes beside what is kept.
    opening: u64,
    /// [`ParquetOptions::missing`].
    missing: Missing,
    on_invalid: OnInvalid,
    max_problems: usize,
    step: usize,
}

impl<F: Files> ParquetTable<F> {
    /// What [`open`](Self::open) settled of the edges: the names of its header are those at the
    /// top of the schema of the first file, then those that the names of its folders give. It is
    /// that of a text of the same rows, without what only a text has.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Its [layout](Self::layout) as the message of a refusal keeps it, with the names of its ends
    /// and the first ones; what else it holds is given back.
    #[must_use]
    pub fn into_layout(mut self) -> Layout {
        *self.layout.of_refusal()
    }

    /// The files.
    #[must_use]
    pub const fn files(&self) -> &F {
        &self.files
    }

    /// What a build of the table is planned on: a sample of its rows, read within `memory`
    /// ([`Sample::within`]); or, where that takes more than `most` bytes for a large page or a
    /// large dictionary, what the headers of its pages say. `most` is what `memory` has for a
    /// sample in any budget: so the plan is the same in every one, and the budget that it names in
    /// one is right in the others. `progress` is asked whether to stop.
    ///
    /// # Errors
    ///
    /// As [`Sample::within`].
    ///
    /// # Panics
    ///
    /// Never: Parquet has its blocks from the start.
    pub fn sample(
        &self,
        most: u64,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<Sample, BuildError> {
        let first = (self.node_blocks < self.blocks).then(|| self.block(self.node_blocks));
        if first.is_some_and(|(_, first)| Sample::bytes_within(self, first.rows, memory) > most) {
            let named = [0, 1].map(|end| {
                let Named { values, bytes, .. } = self.named[end];
                // Of integers the plan counts 8 bytes, whatever their column takes.
                match self.layout.ids[end].read {
                    IdType::String => (values, bytes),
                    _ => (values, values.saturating_mul(8)),
                }
            });
            return Ok(Sample::declared(self, self.rows, named));
        }
        let sample = Sample::within(self, memory, progress)?;
        let mut sample = sample.expect("no Parquet file has to be decompressed first");
        // The files declare them.
        sample.rows = self.rows;
        Ok(sample)
    }

    /// Of the weight and the time, the columns that the names of the folders give.
    pub fn read_of_folders(&self) -> impl Iterator<Item = String> {
        let Plan { weight, time, .. } = self.edges.plan;
        let weight = matches!(weight, Some(Value::Folder(()))).then_some(self.layout.weight);
        let time = matches!(time, Some(Value::Folder(_))).then_some(self.layout.time);
        let columns = [weight, time].into_iter().flatten().flatten();
        columns.map(|at| self.layout.column_name(at))
    }

    /// Gives back to its budget what the table [holds](EdgeTable::holds), which stays counted in
    /// one without a limit until its build [holds it](EdgeTable::hold_in).
    #[expect(
        clippy::missing_panics_doc,
        reason = "a budget without a limit refuses nothing"
    )]
    pub fn release(&mut self) {
        self.hold_in(&Memory::unlimited())
            .expect("a budget without a limit");
    }

    /// The part that block `block` is of.
    fn part(&self, block: usize) -> &Part {
        match &self.nodes {
            Some(nodes) if block < self.node_blocks => nodes,
            _ => &self.edges,
        }
    }

    /// Block `block`, and its file.
    fn block(&self, block: usize) -> (usize, Block) {
        // The files after it that have no block start where it ends.
        let file = (self.kept).partition_point(|file| file.first_block <= block) - 1;
        let of = &self.kept[file];
        (file, of.blocks[block - of.first_block])
    }

    /// The counts of the table from the tallies of all its blocks, in their order.
    ///
    /// # Errors
    ///
    /// [`ParquetError::InvalidRows`] under [`OnInvalid::Refuse`] if any row is invalid, and always
    /// if every edge is.
    pub fn summary(
        &self,
        tallies: impl IntoIterator<Item = Tally>,
    ) -> Result<Summary, ParquetError> {
        let mut summary = Summary {
            missing_cells: self.missing.uncounted(),
            ..Summary::default()
        };
        for (block, tally) in tallies.into_iter().enumerate() {
            if block < self.node_blocks {
                summary.node_rows += tally.rows;
                summary.invalid_nodes += tally.invalid;
            } else {
                summary.rows += tally.rows;
            }
            summary.invalid_rows += tally.invalid;
            summary.rounded_weights += tally.rounded_weights;
            summary.truncated_times += tally.truncated_times;
            summary.not_utf8 += tally.not_utf8;
            add_cells(&mut summary.missing_cells, &tally.missing_cells);
            let room = self.max_problems - summary.problems.len();
            let more = tally.problems.len().min(room);
            grow_within(&mut summary.problems, more, self.max_problems);
            summary
                .problems
                .extend(tally.problems.into_iter().take(room));
        }
        let has_no_edge = summary.rows == 0 && summary.invalid_rows > summary.invalid_nodes;
        if has_no_edge || summary.invalid_rows > 0 && self.on_invalid == OnInvalid::Refuse {
            if self.kept.len() > 1 {
                let mut files: Vec<usize> = summary.problems.iter().map(|p| p.file).collect();
                files.dedup();
                let named = files.into_iter().map(|file| (file, self.files.name(file)));
                summary.files = named.collect();
            }
            return Err(ParquetError::InvalidRows(Box::new(summary)));
        }
        Ok(summary)
    }

    /// Reads block `block` in `buffers`, and gives the valid rows of each batch to `each`, also
    /// where there are none.
    fn read<E: From<BuildError>>(
        &self,
        block: usize,
        buffers: &mut Buffers,
        say: Say,
        mut each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Tally, E> {
        let of_nodes = block < self.node_blocks;
        let part = self.part(block);
        let (file, Block { first_row, rows }) = self.block(block);
        let kept = &self.kept[file];
        let failed = |e: ParquetError| {
            let of_file = |e: ParquetError| e.in_file(&self.files, file);
            E::from(match BuildError::from(e).of_block() {
                BuildError::Parquet(e) => of_file(e).into(),
                BuildError::InputChanged => match of_file(ParquetError::Changed) {
                    ParquetError::Changed => BuildError::InputChanged,
                    e => e.into(),
                },
                e => e,
            })
        };
        buffers.of(part, of_nodes, self.step).map_err(failed)?;
        let source = self.files.open(file).map_err(failed)?;
        if source.len() != kept.len {
            return Err(failed(ParquetError::Changed));
        }
        let slots = part.slots.len();
        let starts = &kept.starts[(block - kept.first_block) * slots..][..slots];
        for (column, &start) in buffers.columns.iter_mut().zip(starts) {
            column.go_to(&source, start).map_err(failed)?;
        }
        let mut tally = Tally {
            missing_cells: vec![0; self.missing.values().len()],
            ..Tally::default()
        };
        let mut left = rows;
        while left > 0 {
            // The columns whose values are given end their steps together, whatever their pages
            // do: so a batch ends where a step does, or a page.
            let mut n = usize::try_from(left).map_or(self.step, |left| left.min(self.step));
            let mut text = 0;
            let ready = buffers.columns.iter().map(Column::ready);
            n = ready.filter(|&ready| ready > 0).fold(n, usize::min);
            for column in &mut buffers.columns {
                if column.ready() == 0 {
                    column.fill(&source, n).map_err(failed)?;
                    text += column.made();
                }
                n = n.min(column.ready());
            }
            let first = first_row + rows - left;
            let kept_rows = self.rows(part, buffers, (n, file, first), say, &mut tally);
            tally.rows += widen(kept_rows);
            let read = |slot: usize| {
                let column = &buffers.columns[slot];
                (column, column.dictionary())
            };
            let [source, target] = [part.plan.source, part.plan.target].map(read);
            let types = part.plan.types.map(|types| types.map(read));
            each(Edges {
                source: source.0.keys(kept_rows, source.1.as_ref()),
                target: target.0.keys(kept_rows, target.1.as_ref()),
                types: types.as_ref().map(|types| {
                    [&types[0], &types[1]].map(|names| names.0.keys(kept_rows, names.1.as_ref()))
                }),
                weight: part.plan.weight.map(|_| &buffers.weight[..]),
                time: part.plan.time.map(|_| &buffers.time[..]),
                passed: Passed { rows: n, text },
            })?;
            buffers.columns.iter_mut().for_each(|column| column.give(n));
            left -= widen(n);
        }
        Ok(tally)
    }

    /// Makes those of the next rows of `columns`, of `part`, that have a value for none not `valid`, a
    /// name of a folder of `file` too, and adds their cells that have it to `tally`.
    fn without_missing(
        &self,
        (part, columns): (&Part, &[Column]),
        file: &File,
        valid: &mut [bool],
        tally: &mut Tally,
    ) {
        for (slot, column) in part.slots.iter().zip(columns) {
            if slot.absent.is_empty() {
                continue;
            }
            for (row, valid) in valid.iter_mut().enumerate() {
                let cell = column.cell(row);
                if let Some(place) = cell.and_then(|cell| slot.missing(&self.missing, cell)) {
                    *valid = false;
                    tally.missing_cells[place] += 1;
                }
            }
        }
        // One folder may give both.
        let is_one = self.layout.weight == self.layout.time;
        let time = file.time.err().filter(|_| !is_one);
        for place in file.weight.err().into_iter().chain(time) {
            valid.fill(false);
            tally.missing_cells[place] += widen(valid.len());
        }
    }

    /// Puts the valid rows of the next `n` first among them, from row `first` of file `file`
    /// on, with their weights and times in `buffers`; counts the others, with what `say` asks
    /// for; and returns the number of the valid ones.
    fn rows(
        &self,
        part: &Part,
        buffers: &mut Buffers,
        (n, file, first): (usize, usize, u64),
        say: Say,
        tally: &mut Tally,
    ) -> usize {
        let plan = part.plan;
        let Buffers {
            columns,
            weight: weights,
            time: times,
            valid,
            ..
        } = buffers;
        valid.clear();
        valid.resize(n, true);
        let slots = &part.slots;
        self.without_missing((part, columns), &self.kept[file], valid, tally);
        for slot in [plan.source, plan.target] {
            let column = &columns[slot];
            if column.has_null(n) || column.has_empty(n) {
                let ids = valid.iter_mut().enumerate();
                ids.for_each(|(row, valid)| *valid &= filled(column.cell(row)).is_ok());
            }
        }
        for slot in plan.types.into_iter().flatten() {
            let (column, types) = (&columns[slot], valid.iter_mut().enumerate());
            types.for_each(|(row, valid)| {
                *valid &= filled(column.cell(row)).and_then(named).is_ok();
            });
        }
        // The columns of identifiers, of which nodes have one.
        let ids = &[plan.source, plan.target][usize::from(plan.source == plan.target)..];
        // Whether a weight is rounded, a time cut, and an identifier is not UTF-8.
        let mut remarks = [false; 3];
        weights.clear();
        match plan.weight {
            None => {}
            Some(Value::Folder(())) => {
                let (w, rounded) = self.kept[file].weight.unwrap_or_default();
                remarks[0] = rounded;
                weights.resize(n, w);
            }
            Some(Value::Column(slot, ())) => {
                let mut row = 0;
                columns[slot].each(n, |cell| {
                    valid[row] &= cell.is_some();
                    row += 1;
                    remarks[0] |= say.remarks() && cell.is_some_and(is_rounded);
                    weights.push(cell.map_or(0.0, weight));
                });
            }
        }
        times.clear();
        match plan.time {
            None => {}
            Some(Value::Folder(_)) => {
                let (t, truncated) = self.kept[file].time.unwrap_or_default();
                remarks[1] = truncated;
                times.resize(n, t);
            }
            Some(Value::Column(slot, how)) => {
                let mut row = 0;
                columns[slot].each(n, |cell| {
                    let read = (cell.ok_or(ProblemKind::Null)).and_then(|cell| time(cell, how));
                    valid[row] &= read.is_ok();
                    row += 1;
                    let (t, truncated) = read.unwrap_or_default();
                    remarks[1] |= truncated;
                    times.push(t);
                });
            }
        }
        if let Say::All(_) = say {
            remarks[2] = ids.iter().any(|&slot| !columns[slot].is_utf8(n));
        }
        if remarks.contains(&true)
            && let Say::All(only) = say
        {
            let fits = |row: usize| {
                only.is_none_or(|kinds| {
                    let mut ends = [plan.source, plan.target].into_iter().enumerate();
                    ends.all(|(end, slot)| match columns[slot].cell(row) {
                        Some(cell) => {
                            kinds[end].accepts(self.layout.ids[end].read.column(), cell.key())
                        }
                        None => false,
                    })
                })
            };
            for row in (0..n).filter(|&row| valid[row] && fits(row)) {
                // Of a value that a folder has, each row is the same.
                tally.rounded_weights += u64::from(match plan.weight {
                    Some(Value::Column(slot, ())) => {
                        columns[slot].cell(row).is_some_and(is_rounded)
                    }
                    _ => remarks[0],
                });
                tally.truncated_times += u64::from(match plan.time {
                    Some(Value::Column(slot, how)) => {
                        let read = columns[slot].cell(row).map(|cell| time(cell, how));
                        matches!(read, Some(Ok((_, true))))
                    }
                    _ => remarks[1],
                });
                let not_utf8 = ids.iter().filter(|&&slot| {
                    let cell = columns[slot].cell(row);
                    matches!(cell, Some(column::Cell::Bytes(id)) if std::str::from_utf8(id).is_err())
                });
                tally.not_utf8 += widen(not_utf8.count());
            }
        }
        if !valid.contains(&false) {
            return n;
        }
        let invalid = valid.iter().filter(|&&valid| !valid).count();
        tally.invalid += widen(invalid);
        let most = say.problems(self.max_problems);
        for row in (0..n).filter(|&row| !valid[row]) {
            if tally.problems.len() == most {
                break;
            }
            let read = |slot: usize| {
                let cell = filled(columns[slot].cell(row))?;
                match slots[slot].missing(&self.missing, cell) {
                    Some(_) => Err(ProblemKind::Empty),
                    None => Ok(cell),
                }
            };
            let of = |slot: usize, problem: Option<ProblemKind>| {
                problem.map(|kind| (slots[slot].name.clone(), kind))
            };
            let of_folder =
                |at: Option<usize>| at.map(|at| (self.layout.column_name(at), ProblemKind::Empty));
            let weight = || match plan.weight? {
                Value::Column(slot, ()) => of(slot, read(slot).err()),
                Value::Folder(()) if self.kept[file].weight.is_err() => {
                    of_folder(self.layout.weight)
                }
                Value::Folder(()) => None,
            };
            let time = || match plan.time? {
                Value::Column(slot, how) => {
                    of(slot, read(slot).and_then(|cell| time(cell, how)).err())
                }
                Value::Folder(_) if self.kept[file].time.is_err() => of_folder(self.layout.time),
                Value::Folder(_) => None,
            };
            let problem = of(plan.source, read(plan.source).err())
                .or_else(|| of(plan.target, read(plan.target).err()))
                .or_else(|| {
                    let mut types = plan.types.into_iter().flatten();
                    types.find_map(|slot| of(slot, read(slot).and_then(named).err()))
                })
                .or_else(weight)
                .or_else(time);
            if let Some((column, kind)) = problem {
                grow_within(&mut tally.problems, 1, most);
                tally.problems.push(Problem {
                    file,
                    row: first + widen(row),
                    column,
                    kind,
                });
            }
        }
        let mut kept: Vec<usize> = ids.to_vec();
        kept.extend(plan.types.into_iter().flatten());
        kept.sort_unstable();
        kept.dedup();
        for slot in kept {
            columns[slot].keep(valid);
        }
        let kept = n - invalid;
        if plan.weight.is_some() {
            column::keep(weights, valid);
        }
        if plan.time.is_some() {
            column::keep(times, valid);
        }
        weights.truncate(kept);
        times.truncate(kept);
        kept
    }
}

/// The value of `cell`, where it has one.
#[inline]
fn filled(cell: Option<column::Cell<'_>>) -> Result<column::Cell<'_>, ProblemKind> {
    match cell.ok_or(ProblemKind::Null)? {
        column::Cell::Bytes([]) => Err(ProblemKind::Empty),
        cell => Ok(cell),
    }
}

/// `cell`, a value of a column of types, where it names one.
fn named(cell: column::Cell<'_>) -> Result<column::Cell<'_>, ProblemKind> {
    match cell {
        column::Cell::Bytes(name) if type_of_node(name).is_ok() => Ok(cell),
        _ => Err(ProblemKind::NotAType),
    }
}

/// What a block is read in, kept from block to block.
#[derive(Debug, Default)]
pub struct Buffers {
    /// The columns of the part that the last block was of: of nodes, or of edges.
    columns: Vec<Column>,
    of_nodes: bool,
    weight: Vec<f64>,
    time: Vec<i64>,
    valid: Vec<bool>,
}

impl Buffers {
    /// Makes them those of `part`, `step` rows at a time.
    fn of(&mut self, part: &Part, of_nodes: bool, step: usize) -> Result<(), ParquetError> {
        if self.columns.is_empty() || self.of_nodes != of_nodes {
            // What the last part was read in is given back before this one takes any.
            *self = Self::default();
            self.of_nodes = of_nodes;
            let columns = part
                .slots
                .iter()
                .map(|slot| Column::new(slot.leaf, slot.room, step));
            self.columns = columns.collect();
            if part.plan.weight.is_some() {
                column::reserve(&mut self.weight, step)?;
            }
            if part.plan.time.is_some() {
                column::reserve(&mut self.time, step)?;
            }
            column::reserve(&mut self.valid, step)?;
        }
        Ok(())
    }
}

impl<F: Files> EdgeTable for ParquetTable<F> {
    type Buffers = Buffers;
    type Tally = Tally;

    fn columns(&self) -> table::Columns {
        (&self.layout).into()
    }

    fn blocks(&self) -> Result<usize, BuildError> {
        Ok(self.blocks)
    }

    fn node_blocks(&self) -> usize {
        self.node_blocks
    }

    fn first_row(&self, block: usize) -> u64 {
        let (file, block) = self.block(block);
        self.kept[file].first_row + block.first_row
    }

    fn block_sizes(&self) -> BlockSizes {
        let parts = || self.nodes.iter().chain([&self.edges]);
        let name = (parts().flat_map(|part| &part.slots)).map(|slot| slot.name.len());
        let name = name.chain(self.read_of_folders().map(|name| name.len()));
        let name = name.max().unwrap_or(0);
        let problems = |rows| problems_bytes::<Problem>(rows, self.max_problems, name);
        BlockSizes {
            name: "Parquet pages in flight",
            memory: parts()
                .map(|part| part.memory(self.step))
                .max()
                .unwrap_or(0),
            pages: 0,
            coded: parts().map(Part::coded).max().unwrap_or(0),
            batch_rows: widen(self.step),
            batches: self.batches,
            tally: widen(
                size_of::<Option<Tally>>() + self.missing.values().len() * size_of::<u64>(),
            ),
            problems: problems(self.most_rows),
            kept: problems(self.rows.saturating_add(self.node_rows())),
        }
    }

    fn holds(&self) -> ReaderBytes {
        ReaderBytes {
            header: self.kept_bytes(),
            ..ReaderBytes::default()
        }
    }

    fn hold_in(&self, memory: &Memory) -> Result<(), InsufficientBudget> {
        let all = memory.reserve(TABLE, MemoryKind::Anonymous, self.kept_bytes())?;
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.clear();
        held.push(all);
        Ok(())
    }

    /// The footer of a file and the walk over its pages, its files one after the other.
    fn opening(&self) -> (&'static str, u64) {
        (meta::FOOTER, self.opening)
    }

    fn ids_at_most(&self) -> u64 {
        self.rows.saturating_mul(2).saturating_add(self.node_rows())
    }

    fn rows(&self) -> Option<u64> {
        Some(self.rows)
    }

    fn node_rows(&self) -> u64 {
        self.layout.nodes.as_ref().map_or(0, |nodes| nodes.rows)
    }

    fn share(&self, _: usize, rows: u64) -> (u64, u64) {
        (rows, self.rows)
    }

    fn input_bytes(&self) -> u64 {
        self.kept.iter().map(|file| file.len).sum()
    }

    /// The part of its file that its rows are.
    fn bytes_of(&self, block: usize) -> u64 {
        let (file, block) = self.block(block);
        let file = &self.kept[file];
        let rows = file
            .blocks
            .last()
            .map_or(1, |last| last.first_row + last.rows);
        let bytes = u128::from(file.len) * u128::from(block.rows) / u128::from(rows.max(1));
        u64::try_from(bytes).unwrap_or(u64::MAX)
    }

    fn tallies(&self, blocks: usize) -> Tallies<Tally> {
        Tallies::new(blocks, self.max_problems)
    }

    fn buffers(&self, _: &Memory) -> Buffers {
        Buffers::default()
    }

    fn read_block<E: From<BuildError>>(
        &self,
        block: usize,
        buffers: &mut Buffers,
        say: Say,
        each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Tally, E> {
        self.read(block, buffers, say, each)
    }

    fn summarize(&self, tallies: impl Iterator<Item = Tally>) -> Result<Counts, BuildError> {
        let summary = self.summary(tallies)?;
        Ok(Counts {
            rows: summary.rows,
            node_rows: summary.node_rows,
            invalid_rows: summary.invalid_rows,
            invalid_nodes: summary.invalid_nodes,
            remarks: Remarks {
                rounded_weights: summary.rounded_weights,
                truncated_times: summary.truncated_times,
                not_utf8: summary.not_utf8,
                missing_cells: summary.missing_cells,
                ..Remarks::default()
            },
        })
    }
}
