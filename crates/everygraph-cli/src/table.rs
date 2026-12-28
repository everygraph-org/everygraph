// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A result table — of the domain nodes, the `node` column, then one value per node; of
//! groups, a row for each — in its three forms (`docs/api-sketch.md` § 5.3): aligned for a terminal,
//! tab-separated when piped, and the rows of the result document; and written whole to
//! a file with `--out`. Columns of nodes (`bfs`'s `parent`) show the nodes' identifiers.
//!
//! Rows are turned into text a batch at a time, under a reservation of the budget, so
//! a table of any length is printed or written in the memory of one batch.

use std::cell::OnceCell;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, NodeArray, NodeId, Reservation,
};
use everygraph_engine::run::{Column, Table, Validity};
use everygraph_ingest::ids::{Dictionary, DictionaryError, IdColumnType, KeyKind};
use everygraph_io::table::{Format, TableError, TableWriter, Type, Values};
use everygraph_kernels::operation::{Call, Shape};
use everygraph_kernels::result::{ColumnSpec, Domain, First, Ranked, ResultColumnType, is_valid};
use serde_json::Value;

use crate::failure::{self, Failure};
use crate::machine::Limits;
use crate::output::Pipe;
use crate::progress::Lines;
use crate::render::{Style, WIDTH, count};

/// Rows per batch.
const BATCH: usize = 1 << 14;
/// Bytes reserved per row of a batch, beside the text of its identifiers. A batch holds
/// for each row its number (4 bytes) and a holder of each of its identifiers (16 or 24
/// bytes); written to a file (`write_result`), also a copy of each integer column (an
/// `Option` of 16 bytes) and of each column's validity (1 byte); the other values are
/// read from the result in place. The rest is room for the cells of the one row being
/// printed, its values as text.
const ROW_BYTES: u64 = 256;
/// Rows shown on a terminal without `--top` (§ 5.3).
pub(crate) const SHOWN: usize = 10;
/// The sign bit, which the dictionary flips in a signed key (`KeyKind::Integers`).
const SIGN: u64 = 1 << 63;

/// How identifiers are written: as the integers they are, or as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Unsigned,
    Signed,
    Text,
}

/// A batch of identifiers; `None` where there is no node.
pub(crate) enum Ids {
    Unsigned(Vec<Option<u64>>),
    Signed(Vec<Option<i64>>),
    Text(Vec<Option<String>>),
}

impl Ids {
    pub(crate) fn values(&self) -> Values<'_> {
        match self {
            Self::Unsigned(v) => Values::U64(v),
            Self::Signed(v) => Values::I64(v),
            Self::Text(v) => Values::Text(v),
        }
    }

    /// Identifier `j`, as text; empty for none.
    fn text(&self, j: usize) -> String {
        match self {
            Self::Unsigned(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Signed(v) => v[j].map_or_else(String::new, |x| x.to_string()),
            Self::Text(v) => v[j].clone().unwrap_or_default(),
        }
    }

    /// Identifier `j`, as JSON: a number for integers.
    fn json(&self, j: usize) -> Value {
        match self {
            Self::Unsigned(v) => v[j].map_or(Value::Null, Value::from),
            Self::Signed(v) => v[j].map_or(Value::Null, Value::from),
            Self::Text(v) => v[j].clone().map_or(Value::Null, Value::from),
        }
    }
}

/// The identifiers of a graph's nodes.
pub(crate) struct Nodes<'a, S> {
    dictionary: Dictionary<'a, S>,
    kind: Kind,
    /// The bytes of the longest identifier as text, and of an average one, rounded up;
    /// for integers, held as numbers, 0 and the longest of a sample.
    text: OnceCell<(usize, u64)>,
}

impl<'a, S: ByteSource> Nodes<'a, S> {
    pub(crate) fn new(dictionary: Dictionary<'a, S>) -> Self {
        let kind = match (dictionary.kind(), dictionary.column()) {
            (KeyKind::Integers, IdColumnType::Int { .. }) => Kind::Signed,
            (KeyKind::Integers, _) => Kind::Unsigned,
            _ => Kind::Text,
        };
        Self {
            dictionary,
            kind,
            text: OnceCell::new(),
        }
    }

    pub(crate) fn dictionary(&self) -> &Dictionary<'a, S> {
        &self.dictionary
    }

    /// The file type of a column of identifiers.
    pub(crate) fn file_type(&self, nullable: bool) -> Type {
        match self.kind {
            Kind::Unsigned => Type::U64(nullable),
            Kind::Signed => Type::I64(nullable),
            Kind::Text => Type::Text(nullable),
        }
    }

    /// The bytes the longest identifier takes as text, as [`ids`](Self::ids) holds it;
    /// 0 for integers, held as numbers. Every key is read, once.
    pub(crate) fn longest(&self) -> Result<usize, DictionaryError> {
        Ok(self.sizes()?.0)
    }

    fn sizes(&self) -> Result<(usize, u64), DictionaryError> {
        if let Some(&sizes) = self.text.get() {
            return Ok(sizes);
        }
        let nodes = self.dictionary.len();
        let (mut longest, mut average) = (0, 0);
        if self.kind == Kind::Text {
            let mut total = 0;
            for id in 0..nodes {
                let text = self.text(id)?;
                longest = longest.max(text.capacity());
                total += text.len() as u64;
            }
            average = total.div_ceil(u64::from(nodes).max(1));
        } else {
            for id in (0..nodes).step_by((nodes as usize).div_ceil(1000).max(1)) {
                average = average.max(self.text(id)?.len() as u64);
            }
        }
        Ok(*self.text.get_or_init(|| (longest, average)))
    }

    /// The identifier of `id`, as text.
    fn text(&self, id: u32) -> Result<String, DictionaryError> {
        Ok(self.dictionary.key(NodeId::new(id))?.to_string())
    }

    /// The identifiers of `ids`, in vectors of the length `ids` says it has.
    pub(crate) fn ids(
        &self,
        ids: impl Iterator<Item = Option<u32>>,
    ) -> Result<Ids, DictionaryError> {
        let mut buf = Vec::new();
        let mut integer = |id: u32| -> Result<u64, DictionaryError> {
            buf.clear();
            self.dictionary.normalized_key(NodeId::new(id), &mut buf)?;
            let bytes: [u8; 8] = buf
                .as_slice()
                .try_into()
                .map_err(|_| DictionaryError::Corrupt("an integer key that is not 8 bytes"))?;
            Ok(u64::from_be_bytes(bytes))
        };
        Ok(match self.kind {
            Kind::Unsigned => Ids::Unsigned(each(ids, &mut integer)?),
            Kind::Signed => Ids::Signed(each(ids, |id| Ok((integer(id)? ^ SIGN).cast_signed()))?),
            Kind::Text => Ids::Text(each(ids, |id| self.text(id))?),
        })
    }

    /// Bytes [`ids`](Self::ids) holds for `rows` rows at most.
    pub(crate) fn ids_bytes(&self, rows: usize) -> Result<u64, DictionaryError> {
        let row = match self.kind {
            Kind::Text => size_of::<Option<String>>() + self.longest()?,
            Kind::Unsigned | Kind::Signed => size_of::<Option<u64>>(),
        };
        Ok(rows as u64 * row as u64)
    }
}

/// `f` of each id of `ids`, `None` where there is none.
fn each<T>(
    ids: impl Iterator<Item = Option<u32>>,
    mut f: impl FnMut(u32) -> Result<T, DictionaryError>,
) -> Result<Vec<Option<T>>, DictionaryError> {
    let mut out = Vec::with_capacity(ids.size_hint().0);
    for id in ids {
        out.push(id.map(&mut f).transpose()?);
    }
    Ok(out)
}

/// The values of a column as a slice: one segment, which `run::run` and `run::stored`
/// make sure of.
fn slice<T>(v: &NodeArray<T>) -> &[T] {
    v.as_slice().expect("a result column of one segment")
}

/// Value `i` of a column of integers or nodes, `None` for a null.
fn integer(valid: Option<&Validity>, column: &Column, i: usize) -> Option<i128> {
    column.integer(i, valid)
}

/// Value `i` of a measure as `f64`, `None` for a null and for a node: the order of
/// `--top`.
fn number(valid: Option<&Validity>, column: &Column, i: usize) -> Option<f64> {
    column.number(i, valid)
}

/// The node of value `i` of a column of node ids, `None` for a null.
fn node(valid: Option<&Validity>, column: &Column, i: usize) -> Option<u32> {
    match column {
        Column::Node(_) => integer(valid, column, i).and_then(|v| u32::try_from(v).ok()),
        _ => None,
    }
}

/// The rows a table shows.
pub(crate) enum Rows {
    /// The first rows, in graph order.
    First(usize),
    /// These rows, in this order, with the budget they hold.
    Chosen(Ranked),
}

impl Rows {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::First(n) => *n,
            Self::Chosen(r) => r.rows.len(),
        }
    }

    /// Row `i` of this order.
    fn row(&self, i: usize) -> u32 {
        match self {
            Self::First(_) => u32::try_from(i),
            Self::Chosen(r) => u32::try_from(r.rows[i]),
        }
        .expect("a node number")
    }

    /// Rows `range` of this order.
    fn ids(&self, range: std::ops::Range<usize>) -> Vec<u32> {
        range.map(|i| self.row(i)).collect()
    }
}

/// The rows of one result to show, and whether they are ranked: a node each, with its
/// identifier, or a group each ([`Table::groups`]).
pub(crate) struct Shown<'r> {
    pub(crate) table: &'r Table,
    pub(crate) rows: Rows,
    pub(crate) ranked: bool,
    /// The limits of the call, for the refusal of a batch that does not fit.
    pub(crate) limits: Limits,
}

/// One batch of rows with their identifiers: of the rows, where each is a node, and of
/// each column of nodes.
struct Batch {
    ids: Vec<u32>,
    nodes: Option<Ids>,
    columns: Vec<Option<Ids>>,
    /// The rank of the first row.
    first: u64,
}

impl Shown<'_> {
    /// Whether each row is of a node.
    fn by_node(&self) -> bool {
        self.table.schema().domain == Domain::Nodes
    }

    /// The column names, as the result document lists them.
    pub(crate) fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.by_node() {
            names.push("node");
        }
        names.extend(self.table.columns().map(|(s, _, _)| s.name));
        if self.ranked {
            names.push("rank");
        }
        names
    }

    /// The budget of the rows: of one batch, and for the `aligned` form also of the
    /// values its decimals are chosen from.
    fn reserve<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        aligned: bool,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<Reservation, Failure> {
        let ids = usize::from(self.by_node())
            + self
                .table
                .columns()
                .filter(|(_, c, _)| matches!(c, Column::Node(_)))
                .count();
        let text = ids * nodes.longest().map_err(corrupt)?;
        memory
            .reserve(
                "a batch of rows",
                MemoryKind::Anonymous,
                printing_bytes(self.rows.len(), text, aligned),
            )
            .map_err(|e| failure::memory("Printing the rows", self.limits, &e).on_existing_file())
    }

    /// Calls `f` on the rows, a batch at a time, under a reservation of `memory`.
    fn batches<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        f: impl FnMut(&Batch) -> Result<(), Failure>,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let _held = self.reserve(nodes, memory, false, corrupt)?;
        self.each_batch(nodes, f, corrupt)
    }

    /// Calls `f` on the rows, a batch at a time, under a reservation the caller holds.
    fn each_batch<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        mut f: impl FnMut(&Batch) -> Result<(), Failure>,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let mut start = 0;
        while start < self.rows.len() {
            let end = (start + BATCH).min(self.rows.len());
            let ids = self.rows.ids(start..end);
            let columns = self
                .table
                .columns()
                .map(|(_, c, v)| match c {
                    Column::Node(_) => nodes
                        .ids(ids.iter().map(|&i| node(v, c, i as usize)))
                        .map(Some),
                    _ => Ok(None),
                })
                .collect::<Result<_, _>>()
                .map_err(corrupt)?;
            let batch = Batch {
                nodes: (self.by_node())
                    .then(|| nodes.ids(ids.iter().copied().map(Some)))
                    .transpose()
                    .map_err(corrupt)?,
                columns,
                ids,
                first: start as u64 + 1,
            };
            f(&batch)?;
            start = end;
        }
        Ok(())
    }

    /// The text of row `j` of `batch`: identifiers, values (`human` for a terminal,
    /// plain otherwise, N-2), and the rank.
    fn cells(&self, batch: &Batch, j: usize, human: Option<&[usize]>) -> Vec<String> {
        let id = batch.ids[j] as usize;
        let mut row: Vec<String> = batch.nodes.iter().map(|ids| ids.text(j)).collect();
        for (k, (_, c, s)) in self.table.columns().enumerate() {
            let none = if human.is_some() { "-" } else { "" };
            let floating = matches!(c, Column::F32(_) | Column::F64(_));
            row.push(
                match (&batch.columns[k], human) {
                    (Some(ids), _) => Some(ids.text(j)).filter(|t| !t.is_empty()),
                    (None, Some(decimals)) if floating => {
                        number(s, c, id).map(|x| format!("{x:.d$}", d = decimals[k]))
                    }
                    (None, Some(_)) => match integer(s, c, id) {
                        Some(v) => Some(u64::try_from(v).map_or_else(|_| v.to_string(), count)),
                        None => number(s, c, id).map(|x| x.to_string()),
                    },
                    (None, None) => match c {
                        Column::F64(v) if is_valid(s, id) => Some(slice(v)[id].to_string()),
                        Column::F32(v) if is_valid(s, id) => Some(slice(v)[id].to_string()),
                        _ => integer(s, c, id)
                            .map(|v| v.to_string())
                            .or_else(|| number(s, c, id).map(|x| x.to_string())),
                    },
                }
                .unwrap_or_else(|| none.to_owned()),
            );
        }
        if self.ranked {
            let rank = batch.first + j as u64;
            row.push(if human.is_some() {
                count(rank)
            } else {
                rank.to_string()
            });
        }
        row
    }

    /// `head`, then the rows as the result document holds them, a JSON array written to
    /// `out` a row at a time: no more than a batch is held while they are written, and
    /// nothing is written before its budget is reserved.
    pub(crate) fn json_rows<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        (head, out): (&str, &mut impl Write),
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let _held = self.reserve(nodes, memory, false, corrupt)?;
        let mut out = Pipe::new(out);
        out.send(|out| write!(out, "{head}["))?;
        let mut first = true;
        self.each_batch(
            nodes,
            |batch| {
                for j in 0..batch.ids.len() {
                    let id = batch.ids[j] as usize;
                    let mut row: Vec<Value> = batch.nodes.iter().map(|ids| ids.json(j)).collect();
                    for (k, (_, c, s)) in self.table.columns().enumerate() {
                        row.push(match (&batch.columns[k], integer(s, c, id)) {
                            (Some(ids), _) => ids.json(j),
                            (None, Some(v)) => i64::try_from(v)
                                .map(Value::from)
                                .or_else(|_| u64::try_from(v).map(Value::from))
                                .unwrap_or(Value::Null),
                            (None, None) => number(s, c, id)
                                .and_then(serde_json::Number::from_f64)
                                .map_or(Value::Null, Value::Number),
                        });
                    }
                    if self.ranked {
                        row.push((batch.first + j as u64).into());
                    }
                    let comma = !std::mem::take(&mut first);
                    out.send(|out| {
                        if comma {
                            out.write_all(b",")?;
                        }
                        serde_json::to_writer(&mut *out, &row).map_err(io::Error::from)
                    })?;
                }
                Ok(())
            },
            corrupt,
        )?;
        out.send(|out| out.write_all(b"]"))
    }

    /// The tab-separated form, written to `out` a row at a time: a header, then every
    /// row shown, plain numbers (N-2).
    pub(crate) fn piped<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        out: &mut impl Write,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let mut out = Pipe::new(out);
        let header = self.names().join("\t");
        out.send(|out| {
            writeln!(out, "{header}")?;
            out.flush()
        })?;
        self.batches(
            nodes,
            memory,
            |batch| {
                if out.closed {
                    return Ok(());
                }
                for j in 0..batch.ids.len() {
                    let cells = self.cells(batch, j, None);
                    out.send(|out| {
                        for (k, cell) in cells.iter().enumerate() {
                            if k > 0 {
                                out.write_all(b"\t")?;
                            }
                            escape(cell, out)?;
                        }
                        out.write_all(b"\n")
                    })?;
                }
                out.send(Write::flush)
            },
            corrupt,
        )
    }

    /// `head`, then the terminal form: aligned with spaces, a dim header, numbers with
    /// separators, as many decimals as tell the values shown apart (at least three
    /// significant digits of the smallest), identifiers shortened in the middle only
    /// past 80 columns (W-4). The rows are read twice, a batch at a time: for the width
    /// of each column, then to be written to `out`.
    pub(crate) fn aligned<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        (style, head): (Style, &str),
        out: &mut impl Write,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<(), Failure> {
        let _held = self.reserve(nodes, memory, true, corrupt)?;
        let decimals: Vec<usize> = self
            .table
            .columns()
            .map(|(_, c, v)| decimals(v, c, &self.rows))
            .collect();
        let header: Vec<String> = self.names().into_iter().map(str::to_owned).collect();
        let mut widths: Vec<usize> = header.iter().map(String::len).collect();
        self.each_batch(
            nodes,
            |batch| {
                for j in 0..batch.ids.len() {
                    let cells = self.cells(batch, j, Some(&decimals));
                    for (width, cell) in widths.iter_mut().zip(&cells) {
                        *width = (*width).max(cell.chars().count());
                    }
                }
                Ok(())
            },
            corrupt,
        )?;
        let total: usize = widths.iter().sum::<usize>() + 3 * (widths.len() - 1);
        let room = (self.by_node() && total > WIDTH)
            .then(|| widths[0].saturating_sub(total - WIDTH).max(11));
        if let Some(room) = room {
            widths[0] = widths[0].min(room);
        }
        let mut out = Pipe::new(out);
        let header = style.dim(&Line(&header, &widths).to_string());
        out.send(|out| writeln!(out, "{head}{header}"))?;
        self.each_batch(
            nodes,
            |batch| {
                for j in 0..batch.ids.len() {
                    let mut row = self.cells(batch, j, Some(&decimals));
                    if let Some(room) = room {
                        row[0] = shorten(&row[0], room, style);
                    }
                    out.send(|out| writeln!(out, "{}", Line(&row, &widths)))?;
                }
                Ok(())
            },
            corrupt,
        )?;
        out.send(Write::flush)
    }
}

/// A row of the terminal form, its cells padded to their columns' widths: the first on
/// the left, the others on the right.
struct Line<'a>(&'a [String], &'a [usize]);

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(row, widths) = *self;
        write!(f, "{:<w$}", row[0], w = widths[0])?;
        for (cell, w) in row.iter().zip(widths).skip(1) {
            write!(f, "   {cell:>w$}")?;
        }
        Ok(())
    }
}

/// Bytes the rows hold while they are printed, `rows` of them shown, whose identifiers
/// take `text` bytes of text a row: a batch of at most [`BATCH`] rows, [`ROW_BYTES`] and
/// the identifiers' text a row, and the identifiers' text once more as the cells of the
/// row being written. The `aligned` form first holds the values of one column of every
/// row shown, 8 bytes a row ([`decimals`]), and frees them before the batches: the
/// larger of the two. The copies of an identifier it shortens ([`shorten`]) are not
/// counted here.
fn printing_bytes(rows: usize, text: usize, aligned: bool) -> u64 {
    let text = text as u64;
    let batch = rows.min(BATCH) as u64 * (ROW_BYTES + text) + text;
    if aligned {
        batch.max(rows as u64 * size_of::<f64>() as u64)
    } else {
        batch
    }
}

/// The file type of a result column `spec`; `None` for one a file cannot take yet.
fn file_type<S: ByteSource>(spec: &ColumnSpec, nodes: &Nodes<'_, S>) -> Option<Type> {
    match (spec.ty, spec.nullable) {
        (ResultColumnType::Node, nullable) => Some(nodes.file_type(nullable)),
        (ResultColumnType::U32, nullable) => Some(Type::U32(nullable)),
        (ResultColumnType::U64, nullable) => Some(Type::U64(nullable)),
        (ResultColumnType::I64, nullable) => Some(Type::I64(nullable)),
        (ResultColumnType::F64, false) => Some(Type::F64),
        (ResultColumnType::F32, false) => Some(Type::F32),
        _ => None,
    }
}

/// Bytes the rows of the result of `call` on a graph of `rows` nodes, `directed` or not,
/// hold while `shown` of them are printed, `aligned` for a terminal or not, or written to
/// `out`: a batch of those, with its identifiers' text ([`printing_bytes`]); for `out`, a
/// bound of its file's writer (`write_result`), as the call declares its columns; the
/// table of the groups, which has at most a group for each node ([`Table::groups`]); and
/// with `ranked` the order of every row that `Table::first` sorts, where each is a node. A
/// name of no format is refused before the plan.
///
/// # Errors
///
/// The keys of the identifiers could not be read.
pub(crate) fn rows_bytes<S: ByteSource>(
    nodes: &Nodes<'_, S>,
    call: &Call,
    (rows, directed): (usize, bool),
    (shown, ranked, aligned): (usize, bool, bool),
    out: Option<&Path>,
) -> Result<u64, DictionaryError> {
    let longest = nodes.longest()?;
    let batch = [false, true]
        .into_iter()
        .map(|in_lists| {
            let schema = call.result(Shape { directed, in_lists });
            let columns: Vec<Type> = std::iter::once(nodes.file_type(false))
                .chain(schema.columns.iter().filter_map(|c| file_type(c, nodes)))
                .collect();
            let ids = 1 + schema
                .columns
                .iter()
                .filter(|c| c.ty == ResultColumnType::Node)
                .count();
            let writer = out.and_then(Format::of).map_or(0, |format| {
                format.bound(&columns, rows as u64, BATCH, longest)
            });
            let order = match schema.first {
                First::Groups(columns) => columns.iter().map(|c| c.ty.bytes()).sum(),
                _ if ranked => size_of::<u64>() as u64,
                _ => 0,
            };
            printing_bytes(shown, ids * longest, aligned) + writer + rows as u64 * order
        })
        .max()
        .unwrap_or(0);
    Ok(batch)
}

/// The bytes that `out` takes with the result of `call` on a graph of `rows` nodes and
/// `edges` edges, `directed` or not, as its format estimates them before any value is known
/// (`Format::file_bytes`): an integer has no more digits than the number of edges.
///
/// # Errors
///
/// The keys of the identifiers could not be read.
pub(crate) fn file_bytes<S: ByteSource>(
    out: &Path,
    nodes: &Nodes<'_, S>,
    call: &Call,
    (rows, edges, directed): (u64, u64, bool),
) -> Result<u64, DictionaryError> {
    let identifier = nodes.sizes()?.1;
    let digits = |n: u64| u64::from(n.max(1).ilog10()) + 1;
    let most = [false, true].into_iter().filter_map(|in_lists| {
        let schema = call.result(Shape { directed, in_lists });
        let mut columns = vec![("node", nodes.file_type(false), identifier)];
        columns.extend(schema.columns.iter().filter_map(|c| {
            let characters = match c.ty {
                ResultColumnType::Node => identifier,
                _ => digits(rows.max(edges)),
            };
            Some((c.name, file_type(c, nodes)?, characters))
        }));
        Some(Format::of(out)?.file_bytes(&columns, rows, BATCH as u64))
    });
    Ok(most.max().unwrap_or(0))
}

/// The decimals of a floating-point column among the rows `rows` shows, 0 for another
/// column: three significant digits of the smallest non-zero value, and more while two
/// different values would print alike. Holds the values, 8 bytes a row.
fn decimals(valid: Option<&Validity>, column: &Column, rows: &Rows) -> usize {
    if !matches!(column, Column::F32(_) | Column::F64(_)) {
        return 0;
    }
    let mut values = Vec::with_capacity(rows.len());
    values.extend(
        (0..rows.len())
            .filter_map(|i| number(valid, column, rows.row(i) as usize))
            .filter(|x| x.is_finite()),
    );
    let mut smallest = values
        .iter()
        .filter(|x| **x != 0.0)
        .map(|x| x.abs())
        .fold(f64::INFINITY, f64::min);
    if !smallest.is_finite() {
        return 2;
    }
    let mut digits = 0;
    while smallest < 100.0 && digits < 15 {
        smallest *= 10.0;
        digits += 1;
    }
    // Rounding keeps the order, so values that print alike are neighbours in order.
    values.sort_unstable_by(f64::total_cmp);
    values.dedup_by_key(|x| x.to_bits());
    let alike = |digits: usize| {
        values
            .windows(2)
            .any(|w| format!("{:.digits$}", w[0]) == format!("{:.digits$}", w[1]))
    };
    while digits < 17 && alike(digits) {
        digits += 1;
    }
    digits
}

/// `text` shortened in the middle to `room` columns: its first six and last four
/// characters around `…` (W-4), or as many as fit. Its copies of an identifier, 4 bytes
/// a character of at most 64 KiB of text, are a holder of a fixed size below 1 MiB, in
/// the process's part of the reserve (ADR 0035, decision 1).
fn shorten(text: &str, room: usize, style: Style) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= room {
        return text.to_owned();
    }
    let ellipsis = style.ellipsis();
    let keep = room.saturating_sub(ellipsis.chars().count());
    let tail = keep.min(4);
    let head = keep - tail;
    let head: String = chars[..head].iter().collect();
    let tail: String = chars[chars.len() - tail..].iter().collect();
    format!("{head}{ellipsis}{tail}")
}

/// Writes a table of columns `schema` to `path`, in the format of its extension, as
/// `PATH.partial` renamed into place once durable (ux-contract C-1): `fill` writes its
/// batches, and gets how to report the writer's errors. The writer is held in `memory`;
/// `refused` reports a refusal of it. Returns the bytes written.
///
/// # Errors
///
/// `UsageError` for an extension that names no format; `IoError`; `InsufficientBudget`;
/// what `fill` returns.
pub(crate) fn write(
    path: &Path,
    (memory, refused): (&Memory, &dyn Fn(&InsufficientBudget) -> Failure),
    schema: &[(&str, Type)],
    fill: impl FnOnce(&mut TableWriter, &dyn Fn(TableError) -> Failure) -> Result<(), Failure>,
) -> Result<u64, Failure> {
    let format = format_of(path)?;
    let partial = everygraph_io::partial(path);
    let io = |e: &io::Error| failure::io("write", path, e);
    let failed = |e| match e {
        TableError::Memory(e) => refused(&e),
        TableError::Io(e) => io(&e),
    };
    let file = File::create(&partial).map_err(|e| io(&e))?;
    let mut guard = Partial(Some(partial.clone()));
    let mut writer = TableWriter::create(file, format, schema, memory).map_err(failed)?;
    fill(&mut writer, &failed)?;
    let bytes = writer.finish().map_err(|e| io(&e))?;
    everygraph_io::persist(&partial, path).map_err(|e| io(&e))?;
    guard.0 = None;
    Ok(bytes)
}

/// Writes the whole result (`node`, then its columns, for every node) to `path`, a
/// batch at a time, each held in `memory`, within `limits`; `lines` hears of the rows as
/// they are written.
///
/// # Errors
///
/// As [`write()`]; `CorruptFile` when an identifier cannot be read; `Unsupported` for a
/// `bool` column, which the table writer has no type for.
pub(crate) fn write_result<S: ByteSource>(
    path: &Path,
    nodes: &Nodes<'_, S>,
    (memory, limits): (&Memory, Limits),
    table: &Table,
    lines: &Lines,
    corrupt: &dyn Fn(DictionaryError) -> Failure,
) -> Result<u64, Failure> {
    let mut schema = vec![("node", nodes.file_type(false))];
    for (s, _, _) in table.columns() {
        let ty = file_type(s, nodes).ok_or_else(|| {
            failure::internal(
                "A bool column, or a nullable column of reals, cannot be written to a file \
                 yet.",
            )
        })?;
        schema.push((s.name, ty));
    }
    let shown = Shown {
        table,
        rows: Rows::First(nodes.dictionary().len() as usize),
        ranked: false,
        limits,
    };
    let refused =
        |e: &InsufficientBudget| failure::memory("Printing the rows", limits, e).on_existing_file();
    write(path, (memory, &refused), &schema, |writer, failed| {
        shown.batches(
            nodes,
            memory,
            |batch| {
                let range = batch.ids[0] as usize..batch.ids[0] as usize + batch.ids.len();
                let held: Vec<Held> = table
                    .columns()
                    .map(|(_, c, v)| match c {
                        Column::U64(x) => Held::U64(
                            range
                                .clone()
                                .map(|i| is_valid(v, i).then(|| slice(x)[i]))
                                .collect(),
                        ),
                        Column::I64(x) => Held::I64(
                            range
                                .clone()
                                .map(|i| is_valid(v, i).then(|| slice(x)[i]))
                                .collect(),
                        ),
                        _ => Held::Valid(v.map(|v| range.clone().map(|i| v.get(i)).collect())),
                    })
                    .collect();
                let mut values: Vec<Values<'_>> = batch.nodes.iter().map(Ids::values).collect();
                for (((_, c, _), ids), held) in table.columns().zip(&batch.columns).zip(&held) {
                    values.push(match (c, ids, held) {
                        (_, Some(ids), _) => ids.values(),
                        (_, None, Held::U64(v)) => Values::U64(v),
                        (_, None, Held::I64(v)) => Values::I64(v),
                        (Column::F64(v), None, _) => Values::F64(&slice(v)[range.clone()]),
                        (Column::F32(v), None, _) => Values::F32(&slice(v)[range.clone()]),
                        (Column::U32(v) | Column::Node(v), None, Held::Valid(valid)) => {
                            Values::U32(&slice(v)[range.clone()], valid.as_deref())
                        }
                        _ => unreachable!("every type the schema above takes"),
                    });
                }
                writer.write(&values).map_err(failed)?;
                lines.advance(batch.ids.len() as u64);
                Ok(())
            },
            corrupt,
        )
    })
}

/// What a batch of a column needs beside its values, as the table writer takes them: a
/// 64-bit column's values with their nulls, or which rows hold a value.
enum Held {
    U64(Vec<Option<u64>>),
    I64(Vec<Option<i64>>),
    Valid(Option<Vec<bool>>),
}

/// The format of `path`'s extension.
///
/// # Errors
///
/// A usage error for an extension that names none.
pub(crate) fn format_of(path: &Path) -> Result<Format, Failure> {
    Format::of(path).ok_or_else(|| {
        let ending = path.extension().map_or_else(
            || "has no extension".to_owned(),
            |e| format!("ends in .{}", e.to_string_lossy()),
        );
        Failure::new(
            "UsageError",
            format!(
                "Cannot tell the format of {}: its name {ending}.",
                path.display()
            ),
            failure::USAGE,
        )
        .ways(vec![(
            format!("a name ending in {}", Format::EXTENSIONS),
            String::new(),
        )])
    })
}

/// Removes a `.partial` file unless it was renamed into place.
pub(crate) struct Partial(pub(crate) Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Writes `value` to `out` with a tab, a newline, a carriage return and a backslash
/// written `\t`, `\n`, `\r` and `\\`, as PostgreSQL's text `COPY` does
/// (`docs/api-sketch.md` § 5.3).
fn escape(value: &str, out: &mut impl Write) -> io::Result<()> {
    let bytes = value.as_bytes();
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        let escaped: &[u8] = match b {
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\\' => b"\\\\",
            _ => continue,
        };
        out.write_all(&bytes[start..i])?;
        out.write_all(escaped)?;
        start = i + 1;
    }
    out.write_all(&bytes[start..])
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::OsString;

    use super::*;
    use crate::args::{self, Command};

    /// What a call may allocate beyond its ledger without a defect: the counted
    /// allocator's resolution, [`LARGE_BLOCK`](everygraph_io::LARGE_BLOCK) bytes on each
    /// thread that allocated (the test's, and those an ingest on one thread leaves).
    pub(crate) const RESOLUTION: u64 = 4 * everygraph_io::LARGE_BLOCK as u64;

    /// Identifier `i` of 4,000 bytes: "n", then digits and backslashes, which the
    /// tab-separated form escapes to two bytes each.
    pub(crate) fn long(i: usize) -> String {
        format!("n{i:0>5}{}", "\\".repeat(3_994))
    }

    /// A directory of a test's files, empty at the start and removed when the test ends,
    /// also when it fails.
    pub(crate) struct Scratch(PathBuf);

    impl Scratch {
        /// The directory named after `name` and the process.
        pub(crate) fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("everygraph-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl std::ops::Deref for Scratch {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The graph of a cycle of `n` nodes named `id(0)`, `id(1)`, …, `directed` or not,
    /// ingested on one thread from `dir/name.txt` into `dir/name.eg`; returns its path.
    pub(crate) fn cycle(
        dir: &Path,
        name: &str,
        (n, directed): (usize, bool),
        id: fn(usize) -> String,
    ) -> PathBuf {
        let text: String = (0..n)
            .map(|i| format!("{} {}\n", id(i), id((i + 1) % n)))
            .collect();
        ingested(dir, name, &text, directed)
    }

    /// The graph of the edges of `text`, its loops kept, `directed` or not, ingested on
    /// one thread from `dir/name.txt` into `dir/name.eg`; returns its path.
    pub(crate) fn ingested(dir: &Path, name: &str, text: &str, directed: bool) -> PathBuf {
        let path = dir.join(format!("{name}.txt"));
        std::fs::write(&path, text).unwrap();
        let path = path.display().to_string();
        let direction = if directed {
            "--directed"
        } else {
            "--undirected"
        };
        let loops = ["--self-loops", "keep"];
        let line: Vec<OsString> = ["ingest", &path, direction, "--threads", "1"]
            .into_iter()
            .chain(loops)
            .map(Into::into)
            .collect();
        let Ok(Ok(Command::Ingest(ingest))) = args::parse(&line) else {
            panic!("not an ingest");
        };
        assert_eq!(crate::ingest::main(&ingest), 0);
        dir.join(format!("{name}.eg"))
    }

    #[test]
    fn decimals_tell_the_values_shown_apart() {
        let memory = Memory::unlimited();
        let values = [0.123_456_7, 0.123_456_8, 0.5];
        let v = NodeArray::try_from_fn(&memory, "t", 3, |i| values[i]).unwrap();
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(3)), 7);
        // Repeated values print alike, and a negative zero apart from zero.
        let values = [1.0, 1.0004, 1.0, -0.0, 0.0];
        let v = NodeArray::try_from_fn(&memory, "t", 5, |i| values[i]).unwrap();
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(5)), 4);
        // Unsorted, the two values that print alike at three decimals are apart.
        let values = [1.0001, 2.0, 1.0002];
        let v = NodeArray::try_from_fn(&memory, "t", 3, |i| values[i]).unwrap();
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(3)), 4);
    }

    /// Each form of a result's rows, in a budget of what the plan counts for them
    /// (`rows_bytes`), allocates no more beyond its ledger than the counted allocator's
    /// resolution, in graph order and ranked: identifiers of 4,000 bytes, which the
    /// piped form escapes to twice their text; and 2^20 rows, more on a terminal than a
    /// batch, whose values of a column take more than a batch's reservation.
    #[test]
    fn the_rows_hold_no_more_than_their_plan_counts() {
        use everygraph_core::{Budget, untracked};
        use everygraph_kernels::operation::Value as Arg;
        use everygraph_kernels::result::Output;

        let dir = Scratch::new("table");
        let graphs = [
            ("long", 2_000_u32, long as fn(usize) -> String),
            ("integers", 1 << 20, |i: usize| i.to_string()),
        ];
        let style = Style {
            unicode: true,
            colour: false,
            terminal: true,
            piped: false,
        };
        let corrupt = |e: DictionaryError| failure::internal(&e.to_string());
        let opened = Memory::unlimited();
        for (name, n, id) in graphs {
            let path = cycle(&dir, name, (n as usize, false), id);
            let graph = crate::graph::open(&path, &opened, (u64::MAX, None)).unwrap();
            let nodes = Nodes::new(graph.dictionary(&opened).unwrap());
            let calls = [
                everygraph_engine::call("pagerank", []).unwrap(),
                everygraph_engine::call("bfs", [("source", Arg::Node(0))]).unwrap(),
            ];
            for call in &calls {
                let schema = call.result(Shape {
                    directed: false,
                    in_lists: false,
                });
                let columns = schema
                    .columns
                    .iter()
                    .map(|spec| {
                        let column = match spec.ty {
                            ResultColumnType::Node => Column::Node(
                                NodeArray::try_from_fn(&opened, "t", n as usize, |i| {
                                    (u32::try_from(i).unwrap() * 7 + 1) % n
                                })
                                .unwrap(),
                            ),
                            ResultColumnType::U32 => Column::U32(
                                NodeArray::try_from_fn(&opened, "t", n as usize, |i| {
                                    u32::try_from(i).unwrap()
                                })
                                .unwrap(),
                            ),
                            ResultColumnType::F64 => Column::F64(
                                NodeArray::try_from_fn(&opened, "t", n as usize, |i| {
                                    1.0 / (i + 1) as f64
                                })
                                .unwrap(),
                            ),
                            other => panic!("a column of {other:?}"),
                        };
                        (spec.name, column)
                    })
                    .collect();
                let table = Table::new(schema, Output::columns(columns), n).unwrap();
                for (form, aligned) in [("aligned", true), ("piped", false), ("json", false)] {
                    for ranked in [false, true] {
                        let what = format!("{name} {:?} {form} ranked: {ranked}", call.name());
                        let counted = rows_bytes(
                            &nodes,
                            call,
                            (n as usize, false),
                            (n as usize, ranked, aligned),
                            None,
                        )
                        .unwrap();
                        let budget = std::sync::Arc::new(Budget::new(counted));
                        let memory = Memory::from(std::sync::Arc::clone(&budget));
                        let rows = if ranked {
                            Rows::Chosen(table.first(n as usize, &memory).unwrap())
                        } else {
                            Rows::First(n as usize)
                        };
                        let shown = Shown {
                            table: &table,
                            rows,
                            ranked,
                            limits: (counted, None),
                        };
                        let measure = untracked::Measure::start();
                        let out = &mut io::sink();
                        match form {
                            "aligned" => shown.aligned(&nodes, &memory, (style, ""), out, &corrupt),
                            "piped" => shown.piped(&nodes, &memory, out, &corrupt),
                            _ => shown.json_rows(&nodes, &memory, ("", out), &corrupt),
                        }
                        .unwrap_or_else(|f| panic!("{what}: {}", f.document()));
                        let beyond = measure.peak().unwrap();
                        assert!(
                            beyond <= RESOLUTION,
                            "{what}: {beyond} bytes beyond the ledger"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn identifiers_are_shortened_in_the_middle() {
        let style = Style {
            unicode: true,
            colour: false,
            terminal: true,
            piped: false,
        };
        let id = "0x28c6c06298d514db089934071355e5743bf21d60";
        assert_eq!(shorten(id, 11, style), "0x28c6…1d60");
        assert_eq!(shorten("short", 11, style), "short");
        let ascii = Style {
            unicode: false,
            ..style
        };
        assert_eq!(shorten(id, 11, ascii), "0x28...1d60");
    }
}
