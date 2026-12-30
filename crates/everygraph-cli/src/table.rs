// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A result table — of the domain nodes, the `node` column, then one value per node; of
//! groups, a row for each — in its three forms (`docs/api-sketch.md` § 5.3): aligned for a terminal,
//! tab-separated when piped, and the rows of the result document; and written whole to
//! a file with `--out`. Columns of nodes (`bfs`'s `parent`) show the nodes' identifiers.
//!
//! Rows are turned into text a batch at a time, under a reservation of the budget, so
//! a table of any length is printed or written in the memory of one batch.

use std::fmt;
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;

use everygraph_core::{ByteSource, InsufficientBudget, Memory, MemoryKind, NodeArray, Reservation};
use everygraph_engine::run::{Column, Table, Validity};
use everygraph_host::message;
use everygraph_host::table::{BATCH, IdForm, Ids, Nodes, WriteError, time_form, write_rows};
use everygraph_host::text::separated;
use everygraph_ingest::ids::DictionaryError;
use everygraph_io::table::{Format, TableError, TimeForm, Type};
use everygraph_kernels::operation::{Call, Shape};
use everygraph_kernels::result::{
    ColumnSpec, Domain, EdgeNames, First, Ranked, ResultColumnType, is_valid,
};
use serde_json::Value;

use crate::failure::{self, Failure};
use crate::machine::Limits;
use crate::output::Pipe;
use crate::progress::Lines;
use crate::render::{Style, WIDTH, count};

/// Bytes reserved per row of a batch, beside the text of its identifiers. A batch holds
/// for each row its number (4 bytes) and a holder of each of its identifiers (16 or 24
/// bytes); written to a file (`write_rows`), also a copy of each column (an `Option` of at
/// most 16 bytes). The rest is room for the cells of the one row being
/// printed, its values as text.
const ROW_BYTES: u64 = 256;
/// Rows shown on a terminal without `--top` (§ 5.3).
pub(crate) const SHOWN: usize = 10;
/// Characters that a shortened identifier keeps, its ellipsis among them.
const SHORTEST: usize = 11;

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
    /// These rows, in graph order.
    First(Range<usize>),
    /// These rows, in this order, with the budget they hold.
    Chosen(Ranked),
}

impl Rows {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::First(rows) => rows.len(),
            Self::Chosen(r) => r.rows.len(),
        }
    }

    /// Row `i` of this order.
    fn row(&self, i: usize) -> u32 {
        match self {
            Self::First(rows) => u32::try_from(rows.start + i),
            Self::Chosen(r) => u32::try_from(r.rows[i]),
        }
        .expect("a node number")
    }

    /// Rows `range` of this order.
    fn ids(&self, range: Range<usize>) -> Vec<u32> {
        range.map(|i| self.row(i)).collect()
    }
}

/// The rows of one result to show: a node each, with its identifier, or a group each
/// ([`Table::groups`]).
pub(crate) struct Shown<'r> {
    pub(crate) table: &'r Table,
    pub(crate) rows: Rows,
    /// The rows that they are the first of: all, or those of one type of node.
    pub(crate) among: Range<usize>,
    /// What ranks them; `None` in the order of the table, with no rank.
    pub(crate) order: Option<First>,
    /// What the graph calls the weight of its edges, and the type of their times.
    pub(crate) names: &'r EdgeNames,
    /// How the times of each column are written, where it has any.
    pub(crate) times: Vec<Option<TimeForm>>,
    /// The limits of the call, for the refusal of a batch that does not fit.
    pub(crate) limits: Limits,
}

/// How the times that `rows` of `table` show are written, for each column that `names` says to have
/// some.
pub(crate) fn times(table: &Table, rows: &Rows, names: &EdgeNames) -> Vec<Option<TimeForm>> {
    let of = table.columns().map(|(spec, column, valid)| {
        let rows = (0..rows.len()).map(|i| rows.row(i) as usize);
        let value = |i| integer(valid, column, i).and_then(|v| i64::try_from(v).ok());
        Some(time_form(names.unit(spec)?, rows.map(value)))
    });
    of.collect()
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

/// The names of the columns that the column `name` of nodes is ([`Nodes::columns`]).
fn names_of<S: ByteSource>(nodes: &Nodes<'_, S>, name: &str) -> impl Iterator<Item = String> {
    nodes.columns(name, false).into_iter().map(|(name, _)| name)
}

impl Shown<'_> {
    /// Whether each row is of a node.
    fn by_node(&self) -> bool {
        self.table.schema().domain == Domain::Nodes
    }

    /// The column names, as the result document lists them.
    pub(crate) fn names<S: ByteSource>(&self, nodes: &Nodes<'_, S>) -> Vec<String> {
        let mut names = Vec::new();
        if self.by_node() {
            names.extend(names_of(nodes, "node"));
        }
        for (spec, column, _) in self.table.columns() {
            match column {
                Column::Node(_) => names.extend(names_of(nodes, spec.name)),
                _ => names.push(self.names.name(self.table.schema(), spec).to_owned()),
            }
        }
        if self.order.is_some() {
            names.push("rank".to_owned());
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
        let text = text_of_row(&nodes.form().map_err(corrupt)?, ids);
        memory
            .reserve(
                "a batch of rows",
                MemoryKind::Anonymous,
                printing_bytes(self.rows.len(), text, aligned),
            )
            .map_err(|e| past_rows(self.limits, &e))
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

    /// Value `i` of the column `k` that is `true` or `false`, or a time as text: neither is a
    /// number.
    fn word(
        &self,
        k: usize,
        (valid, column): (Option<&Validity>, &Column),
        i: usize,
    ) -> Option<Word> {
        if let Column::Bool(values) = column {
            return is_valid(valid, i).then(|| Word::Bool(slice(values)[i]));
        }
        let form = self.times[k]?;
        let time = i64::try_from(integer(valid, column, i)?).ok()?;
        Some(Word::Time(form.text(time).to_string()))
    }

    /// The text of value `i` of the column `k`, which is not of nodes; `None` for a null.
    fn cell(&self, k: usize, i: usize, human: Option<&[usize]>) -> Option<String> {
        let (_, column, valid) = self.table.columns().nth(k)?;
        if let Some(word) = self.word(k, (valid, column), i) {
            return Some(word.to_string());
        }
        match (human, column) {
            (Some(decimals), Column::F32(_) | Column::F64(_)) => {
                number(valid, column, i).map(|x| separated(&format!("{x:.d$}", d = decimals[k])))
            }
            (Some(_), _) => match integer(valid, column, i) {
                Some(v) => Some(u64::try_from(v).map_or_else(|_| v.to_string(), count)),
                None => number(valid, column, i).map(|x| x.to_string()),
            },
            (None, Column::F64(v)) if is_valid(valid, i) => Some(slice(v)[i].to_string()),
            (None, Column::F32(v)) if is_valid(valid, i) => Some(slice(v)[i].to_string()),
            (None, _) => integer(valid, column, i)
                .map(|v| v.to_string())
                .or_else(|| number(valid, column, i).map(|x| x.to_string())),
        }
    }

    /// The text of row `j` of `batch`: identifiers, values (`human` for a terminal,
    /// plain otherwise, N-2), and the rank.
    fn cells(&self, batch: &Batch, j: usize, human: Option<&[usize]>) -> Vec<String> {
        let id = batch.ids[j] as usize;
        let mut row: Vec<String> = batch.nodes.iter().flat_map(|ids| ids.text(j)).collect();
        let none = if human.is_some() { "-" } else { "" };
        for (k, ids) in batch.columns.iter().enumerate() {
            if let Some(ids) = ids {
                let shown = |text: String| {
                    if text.is_empty() {
                        none.to_owned()
                    } else {
                        text
                    }
                };
                row.extend(ids.text(j).map(shown));
                continue;
            }
            row.push(self.cell(k, id, human).unwrap_or_else(|| none.to_owned()));
        }
        if self.order.is_some() {
            let rank = batch.first + j as u64;
            row.push(if human.is_some() {
                count(rank)
            } else {
                rank.to_string()
            });
        }
        row
    }

    /// The value of an answer that is one value, on a line of `out`.
    pub(crate) fn value(&self, out: &mut impl Write) -> Result<(), Failure> {
        let value = self.cell(0, 0, None).unwrap_or_default();
        Pipe::new(out).send(|out| writeln!(out, "{value}"))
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
                    let nodes = batch.nodes.iter();
                    let mut row: Vec<Value> = nodes.flat_map(|ids| ids.json(j)).collect();
                    for (k, (_, c, s)) in self.table.columns().enumerate() {
                        if let Some(ids) = &batch.columns[k] {
                            row.extend(ids.json(j));
                            continue;
                        }
                        if let Some(word) = self.word(k, (s, c), id) {
                            row.push(match word {
                                Word::Bool(value) => value.into(),
                                Word::Time(text) => text.into(),
                            });
                            continue;
                        }
                        row.push(match integer(s, c, id) {
                            Some(v) => i64::try_from(v)
                                .map(Value::from)
                                .or_else(|_| u64::try_from(v).map(Value::from))
                                .unwrap_or(Value::Null),
                            None => number(s, c, id)
                                .and_then(serde_json::Number::from_f64)
                                .map_or(Value::Null, Value::Number),
                        });
                    }
                    if self.order.is_some() {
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
        let header = self.names(nodes).join("\t");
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
    /// significant digits of the smallest), within 80 columns ([`fitting`](Self::fitting)).
    /// The rows are read twice, a batch at a time: for the width of each column, then to be
    /// written to `out`. Returns the names of the columns that had no room.
    pub(crate) fn aligned<S: ByteSource>(
        &self,
        nodes: &Nodes<'_, S>,
        memory: &Memory,
        (style, head): (Style, &str),
        out: &mut impl Write,
        corrupt: &dyn Fn(DictionaryError) -> Failure,
    ) -> Result<Vec<String>, Failure> {
        let _held = self.reserve(nodes, memory, true, corrupt)?;
        let decimals: Vec<usize> = self
            .table
            .columns()
            .map(|(_, c, v)| decimals(v, c, &self.rows))
            .collect();
        let names = self.names(nodes);
        // What names the row: the type of its node, where the graph has types, and its identifier.
        let (of_row, words) = self.leading(nodes);
        let mut widths: Vec<usize> = names.iter().map(String::len).collect();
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
        let (picked, hidden) = self.fitting(&names, &mut widths, (of_row, &words));
        let line = |cells: &[String]| Line(cells, &picked, &widths, of_row).to_string();
        let mut out = Pipe::new(out);
        let header = style.dim(&line(&names));
        out.send(|out| writeln!(out, "{head}{header}"))?;
        self.each_batch(
            nodes,
            |batch| {
                for j in 0..batch.ids.len() {
                    let mut row = self.cells(batch, j, Some(&decimals));
                    for &k in words.iter().flatten() {
                        row[k] = shorten(&row[k], widths[k], style);
                    }
                    out.send(|out| writeln!(out, "{}", line(&row)))?;
                }
                Ok(())
            },
            corrupt,
        )?;
        out.send(Write::flush)?;
        Ok(hidden)
    }

    /// The first columns, that say what a row is of: how many there are, and which of them have the
    /// types of nodes and which their identifiers. A row of another table than one of the nodes is of those that its
    /// first columns name, or of the group that the first one numbers.
    fn leading<S: ByteSource>(&self, nodes: &Nodes<'_, S>) -> (usize, [Vec<usize>; 2]) {
        let is_node = |(_, column, _): &(_, &Column, _)| matches!(column, Column::Node(_));
        let named = match self.by_node() {
            true => 1,
            false => self.table.columns().take_while(is_node).count(),
        };
        if !nodes.dictionary().has_types() {
            return (named.max(1), [Vec::new(), (0..named).collect()]);
        }
        let types = (0..named).map(|k| 2 * k).collect();
        let ids = (0..named).map(|k| 2 * k + 1).collect();
        ((2 * named).max(1), [types, ids])
    }

    /// Which of the columns `names`, `widths` wide, the terminal form shows, and in which
    /// order, with the names of the others: what a row is of ([`leading`](Self::leading)), the
    /// column that ranks the rows, the others up to the first that does not fit 80 columns, and the rank. The
    /// identifiers of nodes and the names of their types are shortened as far as the columns shown
    /// need, the identifiers first, to no fewer than [`SHORTEST`] characters each (W-4).
    fn fitting(
        &self,
        names: &[String],
        widths: &mut [usize],
        (of_row, words): (usize, &[Vec<usize>; 2]),
    ) -> (Vec<usize>, Vec<String>) {
        let first = self.order.map(First::column);
        let schema = self.table.schema();
        let first = first.and_then(|first| schema.columns.iter().find(|c| c.name == first));
        let first = first.map(|spec| self.names.name(schema, spec));
        let ranks = (of_row..names.len()).find(|&k| Some(names[k].as_str()) == first);
        let rank = self.order.map(|_| names.len() - 1);
        let whole = widths.to_vec();
        for &k in words.iter().flatten() {
            widths[k] = widths[k].min(SHORTEST);
        }
        let mut picked: Vec<usize> = (0..of_row).chain(ranks).collect();
        let fixed = picked.iter().copied().chain(rank);
        let mut total = fixed.map(|k| 3 + widths[k]).sum::<usize>() - 3;
        let mut others = (of_row..names.len()).filter(|&k| Some(k) != ranks && Some(k) != rank);
        let mut hidden = Vec::new();
        for k in others.by_ref() {
            total += 3 + widths[k];
            if total > WIDTH {
                total -= 3 + widths[k];
                hidden.push(names[k].clone());
                break;
            }
            picked.push(k);
        }
        hidden.extend(others.map(|k| names[k].clone()));
        picked.extend(rank);
        // The types share what is left, then the identifiers.
        let mut left = WIDTH.saturating_sub(total);
        for alike in words {
            for (i, &k) in alike.iter().enumerate() {
                let more = (whole[k] - widths[k]).min(left / (alike.len() - i));
                widths[k] += more;
                left -= more;
            }
        }
        (picked, hidden)
    }
}

/// A value that is no number.
enum Word {
    Bool(bool),
    Time(String),
}

impl fmt::Display for Word {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(value) => value.fmt(f),
            Self::Time(text) => text.fmt(f),
        }
    }
}

/// The cells of a row of the terminal form in the order of the columns shown, padded to the
/// widths of these: the first ones, as many as its number says, on the left, the others on the
/// right.
struct Line<'a>(&'a [String], &'a [usize], &'a [usize], usize);

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(row, picked, widths, left) = *self;
        for (i, &k) in picked.iter().enumerate() {
            let between = if i == 0 { "" } else { "   " };
            let (cell, w) = (&row[k], widths[k]);
            if i < left {
                write!(f, "{between}{cell:<w$}")?;
            } else {
                write!(f, "{between}{cell:>w$}")?;
            }
        }
        Ok(())
    }
}

/// The most bytes of text of `columns` columns of nodes in a row: of each the identifier, and in
/// a graph with types the name of one.
fn text_of_row(ids: &IdForm, columns: usize) -> usize {
    columns * ids.columns("node", false).len() * ids.longest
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

/// Bytes the rows of the result of `call` on a graph of `rows` nodes, of this `shape`,
/// hold while `shown` of them are printed, `aligned` for a terminal or not, or written to
/// `out`: a batch of those, with its identifiers' text ([`printing_bytes`]); for `out`, a
/// bound of its file's writer (`write_rows`), as the call declares its columns; and where
/// rows are `printed`, the table of the groups, which has at most a group for each node
/// ([`Table::groups`]), or with `ranked` the order of every row that `Table::top` sorts,
/// where each is a node. A name of no format is refused before the plan.
pub(crate) fn rows_bytes(
    ids: &IdForm,
    call: &Call,
    (rows, shape): (usize, Shape),
    (shown, printed, ranked, aligned): (usize, bool, bool, bool),
    out: Option<&Path>,
) -> u64 {
    let longest = ids.longest;
    let schema = call.result(shape);
    let own = schema.columns.iter().flat_map(|c| ids.columns_of(c));
    let columns = ids.columns("node", false).into_iter().chain(own);
    let columns: Vec<Type> = columns.map(|(_, ty)| ty).collect();
    let of_nodes = |c: &&ColumnSpec| c.ty == ResultColumnType::Node;
    let named = 1 + schema.columns.iter().filter(of_nodes).count();
    let writer = out.and_then(Format::of).map_or(0, |format| {
        format.bound(&columns, rows as u64, BATCH, longest)
    });
    let order = match schema.first {
        _ if !printed => 0,
        First::Groups(columns) => columns.iter().map(|c| c.ty.bytes()).sum(),
        _ if ranked => size_of::<u64>() as u64,
        _ => 0,
    };
    printing_bytes(shown, text_of_row(ids, named), aligned) + writer + rows as u64 * order
}

/// The bytes that `out` takes with the result of `call` on a graph of `rows` nodes and
/// `edges` edges, of this `shape`, as its format estimates them before any value is known
/// (`Format::file_bytes`): an integer has no more digits than the number of edges.
pub(crate) fn file_bytes(
    out: &Path,
    ids: &IdForm,
    call: &Call,
    (rows, edges, shape): (u64, u64, Shape),
) -> u64 {
    let identifier = ids.average;
    let digits = |n: u64| u64::from(n.max(1).ilog10()) + 1;
    let schema = call.result(shape);
    // The name of a type counts as an identifier, and as no less than the longest name.
    let characters = |ty: ResultColumnType, of: usize| match (ty, of) {
        (ResultColumnType::Node, 1) => identifier,
        (ResultColumnType::Node, _) => identifier.max(ids.type_name()),
        _ => digits(rows.max(edges)),
    };
    let of_nodes = (ResultColumnType::Node, ids.columns("node", false));
    let own = (schema.columns.iter()).map(|c| (c.ty, ids.columns_of(c)));
    let columns: Vec<_> = std::iter::once(of_nodes)
        .chain(own)
        .flat_map(|(ty, columns)| {
            let characters = characters(ty, columns.len());
            (columns.into_iter()).map(move |(name, of)| (name, of, characters))
        })
        .collect();
    let bytes = |format: Format| format.file_bytes(&columns, rows, BATCH as u64);
    Format::of(out).map_or(0, bytes)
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

/// The refusal of a batch of rows within `limits`: the plan of the call counts it.
fn past_rows(limits: Limits, e: &InsufficientBudget) -> Failure {
    failure::overrun("Printing the rows", limits, e, false).on_existing_file()
}

/// Writes the whole result `table` of `operation`, whose edges have these `names`, to `path`, held in `memory`,
/// within `limits`, with `meta`, what it says of itself; `lines` hears of the rows as they are
/// written. Returns the bytes written.
///
/// # Errors
///
/// `UsageError` for an extension that names no format; `IoError`; `InsufficientBudget`;
/// `CorruptFile` when an identifier cannot be read.
pub(crate) fn write_result<S: ByteSource>(
    (operation, path): (&str, &Path),
    nodes: &Nodes<'_, S>,
    (memory, limits): (&Memory, Limits),
    (table, names, meta): (&Table, &EdgeNames, &str),
    lines: &Lines,
    corrupt: &dyn Fn(DictionaryError) -> Failure,
) -> Result<u64, Failure> {
    let refused = |e: &InsufficientBudget| past_rows(limits, e);
    let columns = everygraph_host::table::of_result(table, names);
    let file = (path, format_of(path)?, meta);
    let written = write_rows(file, nodes, memory, (&columns, table.rows()), |rows| {
        lines.advance(rows);
        true
    });
    written.map_err(|e| match e {
        WriteError::Ids(e) => corrupt(e),
        WriteError::Table(e) => not_written(operation, path, &refused)(e),
        WriteError::Stopped => failure::internal("The writing was stopped."),
    })
}

/// The failure of `step` to write a table to `path`; `refused` reports a refusal of its memory.
pub(crate) fn not_written(
    step: &str,
    path: &Path,
    refused: &dyn Fn(&InsufficientBudget) -> Failure,
) -> impl Fn(TableError) -> Failure {
    move |e| match e {
        TableError::Memory(e) => refused(&e),
        TableError::Io(e) => failure::unwritten(step, path, &e),
    }
}

/// The format of `path`'s extension.
///
/// # Errors
///
/// A usage error for an extension that names none.
pub(crate) fn format_of(path: &Path) -> Result<Format, Failure> {
    Format::of(path).ok_or_else(|| {
        let message = message::no_format(path);
        Failure::of_class(message).about(path)
    })
}

/// Writes `value` to `out` with a tab, a newline, a carriage return and a backslash
/// written `\t`, `\n`, `\r` and `\\`, as PostgreSQL's text `COPY` does
/// (`docs/api-sketch.md` § 5.3). A value that a reader of tables would change, which starts or
/// ends with a blank or starts with a quote, is in quotes.
fn escape(value: &str, out: &mut impl Write) -> io::Result<()> {
    let quoted = value.starts_with([' ', '"']) || value.ends_with(' ');
    if quoted {
        out.write_all(b"\"")?;
    }
    let bytes = value.as_bytes();
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        let escaped: &[u8] = match b {
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\\' => b"\\\\",
            b'"' if quoted => b"\"\"",
            _ => continue,
        };
        out.write_all(&bytes[start..i])?;
        out.write_all(escaped)?;
        start = i + 1;
    }
    out.write_all(&bytes[start..])?;
    if quoted {
        out.write_all(b"\"")?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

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
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(0..3)), 7);
        // Repeated values print alike, and a negative zero apart from zero.
        let values = [1.0, 1.0004, 1.0, -0.0, 0.0];
        let v = NodeArray::try_from_fn(&memory, "t", 5, |i| values[i]).unwrap();
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(0..5)), 4);
        // Unsorted, the two values that print alike at three decimals are apart.
        let values = [1.0001, 2.0, 1.0002];
        let v = NodeArray::try_from_fn(&memory, "t", 3, |i| values[i]).unwrap();
        assert_eq!(decimals(None, &Column::F64(v), &Rows::First(0..3)), 4);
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
            let graph = crate::graph::tests::opened(&path);
            let nodes = Nodes::new(graph.dictionary(&opened).unwrap());
            let ids = nodes.form().unwrap();
            // The groups are made where rows are printed: a file alone takes the same for
            // `components` as for the one column of `kcore`.
            let bytes = |operation, printed| {
                let call = everygraph_engine::call(operation, []).unwrap();
                let shown = (n as usize, printed, false, false);
                let out = Some(Path::new("c.csv"));
                rows_bytes(&ids, &call, (n as usize, Shape::default()), shown, out)
            };
            assert_eq!(bytes("components", false), bytes("kcore", false));
            let groups = 2 * u64::from(n) * 4;
            assert_eq!(bytes("components", true), bytes("kcore", true) + groups);
            let calls = [
                everygraph_engine::call("pagerank", []).unwrap(),
                everygraph_engine::call("bfs", [("source", Arg::Node(0))]).unwrap(),
            ];
            for call in &calls {
                let schema = call.result(Shape::default());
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
                    for order in [None, Some(schema.first)] {
                        let what = format!("{name} {:?} {form} by {order:?}", call.name());
                        let counted = rows_bytes(
                            &ids,
                            call,
                            (n as usize, Shape::default()),
                            (n as usize, true, order.is_some(), aligned),
                            None,
                        );
                        let budget = std::sync::Arc::new(Budget::new(counted));
                        let memory = Memory::from(std::sync::Arc::clone(&budget));
                        let rows = match order {
                            Some(first) => Rows::Chosen(
                                table
                                    .top(first, &(0..table.rows()), n as usize, &memory)
                                    .unwrap(),
                            ),
                            None => Rows::First(0..n as usize),
                        };
                        let shown = Shown {
                            table: &table,
                            among: 0..table.rows(),
                            rows,
                            order,
                            names: &EdgeNames::default(),
                            times: vec![None; table.columns().len()],
                            limits: (counted, None),
                        };
                        let measure = untracked::Measure::start();
                        let out = &mut io::sink();
                        match form {
                            "aligned" => (shown)
                                .aligned(&nodes, &memory, (style, ""), out, &corrupt)
                                .map(|_| ()),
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
