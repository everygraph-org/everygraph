// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A result as Arrow (`docs/api-sketch.md` § 3.4): value columns that borrow the
//! engine's arrays without a copy, and identifier columns made from the dictionary only
//! as the table is handed over, one batch at a time. Exported through the Arrow C
//! stream interface (`__arrow_c_stream__`), with the result's metadata under the key
//! `everygraph` of the schema.

use std::ffi::CString;
use std::io;
use std::ops::Index;
use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::ffi_stream::FFI_ArrowArrayStream;
use arrow_array::types::{
    ArrowTimestampType, Float64Type, Int64Type, TimestampMicrosecondType, TimestampMillisecondType,
    TimestampNanosecondType, TimestampSecondType, UInt32Type,
};
use arrow_array::{
    Array, ArrayRef, ArrowPrimitiveType, BooleanArray, PrimitiveArray, RecordBatch,
    RecordBatchReader, UInt32Array,
};
use arrow_buffer::{BooleanBuffer, Buffer, NullBuffer, ScalarBuffer, ToByteSlice};
use arrow_schema::ffi::FFI_ArrowSchema;
use arrow_schema::{ArrowError, DataType, Field, Schema, SchemaRef};
use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, Reservation};
use everygraph_format::columns::TimeUnit;
use everygraph_host::disks::may_fill;
use everygraph_host::message;
use everygraph_host::table::{
    Cells, Nodes, Read, WriteError, most_bytes, of_type, write_rows, written_from,
};
use everygraph_host::text::printable;
use everygraph_ingest::ids::DictionaryError;
use everygraph_io::table::{Format, TableError, TimeForm};
use everygraph_kernels::result::Validity;
use pyo3::exceptions::{PyRuntimeWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyCapsule, PyList, PyTuple};

use crate::error::{self, Fail, Failure};
use crate::graph::Shared;

/// Rows per batch of the stream: the identifiers of one batch are made at a time.
const BATCH_ROWS: usize = 1 << 20;

/// A segment of a shared array, as the bytes of an Arrow buffer.
struct Segment<T>(Arc<NodeArray<T>>, usize);

impl<T: arrow_buffer::ArrowNativeType> AsRef<[u8]> for Segment<T> {
    fn as_ref(&self) -> &[u8] {
        self.0
            .segments()
            .nth(self.1)
            .unwrap_or_default()
            .to_byte_slice()
    }
}

/// An array owned with the reservation that holds it.
struct Held<T> {
    values: Vec<T>,
    _held: Reservation,
}

impl<T: arrow_buffer::ArrowNativeType> AsRef<[u8]> for Held<T> {
    fn as_ref(&self) -> &[u8] {
        self.values.to_byte_slice()
    }
}

fn primitive<A: ArrowPrimitiveType>(owner: impl AsRef<[u8]> + Send + 'static) -> ArrayRef {
    let buffer = Buffer::from(bytes::Bytes::from_owner(owner));
    let len = buffer.len() / size_of::<A::Native>();
    Arc::new(PrimitiveArray::<A>::new(
        ScalarBuffer::new(buffer, 0, len),
        None,
    ))
}

/// The chunks of a column that lends `values` to Arrow, one per segment, without a copy.
pub(crate) fn lend<A>(values: NodeArray<A::Native>) -> Vec<ArrayRef>
where
    A: ArrowPrimitiveType,
    A::Native: Send + Sync,
{
    if values.is_empty() {
        return vec![Arc::new(PrimitiveArray::<A>::from_iter_values([]))];
    }
    let values = Arc::new(values);
    (0..values.segments().count())
        .map(|i| primitive::<A>(Segment(Arc::clone(&values), i)))
        .collect()
}

/// The bitmap of each segment of `lens` rows that `f` says, held under `memory` for
/// `purpose`.
fn bitmaps(
    lens: impl Iterator<Item = usize>,
    purpose: &'static str,
    memory: &Memory,
    f: impl Fn(usize) -> bool,
) -> Result<Vec<BooleanBuffer>, MemoryError> {
    let mut first = 0;
    lens.map(|len| {
        let held = memory.reserve(purpose, MemoryKind::Anonymous, len.div_ceil(8) as u64)?;
        let mut values = vec![0_u8; len.div_ceil(8)];
        for i in (0..len).filter(|&i| f(first + i)) {
            values[i / 8] |= 1 << (i % 8);
        }
        let owned = Buffer::from(bytes::Bytes::from_owner(Held {
            values,
            _held: held,
        }));
        first += len;
        Ok(BooleanBuffer::new(owned, 0, len))
    })
    .collect()
}

/// The nulls of each segment of `lens` rows, of `valid` when given: each bitmap held
/// under `memory`.
fn nulls(
    lens: impl Iterator<Item = usize>,
    valid: Option<&Validity>,
    memory: &Memory,
) -> Result<Vec<Option<NullBuffer>>, MemoryError> {
    let Some(valid) = valid else {
        return Ok(lens.map(|_| None).collect());
    };
    Ok(bitmaps(lens, "null bitmap", memory, |i| valid.get(i))?
        .into_iter()
        .map(|bits| Some(NullBuffer::new(bits)).filter(|n| n.null_count() > 0))
        .collect())
}

/// [`lend`] of `values`, with the nulls of `valid`, when given: each chunk's bitmap is
/// held under `memory`.
///
/// # Errors
///
/// A bitmap that does not fit the budget.
pub(crate) fn lend_valid<A>(
    values: NodeArray<A::Native>,
    valid: Option<&Validity>,
    memory: &Memory,
) -> Result<Vec<ArrayRef>, MemoryError>
where
    A: ArrowPrimitiveType,
    A::Native: Send + Sync,
{
    let nulls = nulls(values.segments().map(<[_]>::len), valid, memory)?;
    if nulls.iter().all(Option::is_none) {
        return Ok(lend::<A>(values));
    }
    Ok(lend::<A>(values)
        .into_iter()
        .zip(nulls)
        .map(|(chunk, nulls)| {
            let values = chunk
                .as_any()
                .downcast_ref::<PrimitiveArray<A>>()
                .map(|a| a.values().clone());
            match (values, nulls) {
                (Some(v), Some(n)) => Arc::new(PrimitiveArray::<A>::new(v, Some(n))) as ArrayRef,
                _ => chunk,
            }
        })
        .collect())
}

/// The chunks of a column of times in `unit`, as [`lend_valid`] gives their counts.
pub(crate) fn times(counts: Vec<ArrayRef>, unit: TimeUnit) -> Vec<ArrayRef> {
    fn of<T: ArrowTimestampType>(counts: &PrimitiveArray<Int64Type>) -> ArrayRef {
        Arc::new(counts.reinterpret_cast::<T>().with_timezone("UTC"))
    }
    let time = |chunk: ArrayRef| {
        let counts = chunk.as_primitive::<Int64Type>();
        match unit {
            TimeUnit::Second => of::<TimestampSecondType>(counts),
            TimeUnit::Millisecond => of::<TimestampMillisecondType>(counts),
            TimeUnit::Microsecond => of::<TimestampMicrosecondType>(counts),
            TimeUnit::Nanosecond => of::<TimestampNanosecondType>(counts),
        }
    };
    counts.into_iter().map(time).collect()
}

/// The chunks of a column of `values`, one per segment, with the nulls of `valid`: Arrow
/// packs a `bool` in a bit, so the values are copied, into bitmaps held under `memory`.
///
/// # Errors
///
/// A bitmap that does not fit the budget.
pub(crate) fn lend_bool(
    values: &NodeArray<bool>,
    valid: Option<&Validity>,
    memory: &Memory,
) -> Result<Vec<ArrayRef>, MemoryError> {
    let lens = || values.segments().map(<[_]>::len);
    let bits = bitmaps(lens(), "bool column", memory, |i| values[i])?;
    let nulls = nulls(lens(), valid, memory)?;
    if bits.is_empty() {
        return Ok(vec![Arc::new(BooleanArray::from(Vec::<bool>::new()))]);
    }
    Ok(bits
        .into_iter()
        .zip(nulls)
        .map(|(b, n)| Arc::new(BooleanArray::new(b, n)) as ArrayRef)
        .collect())
}

/// Which nodes an identifier column names, by their dense ids.
#[derive(Clone)]
pub(crate) enum Ids {
    /// Every node, in graph order.
    All,
    /// These nodes, as many as the table has rows; [`NULL`] is null. Those of a result are its
    /// own array, held in its budget.
    Some(Arc<dyn Index<usize, Output = u32> + Send + Sync>),
}

impl Ids {
    /// The dense id of row `i`.
    fn id(&self, i: usize) -> u32 {
        match self {
            Self::All => row(i),
            Self::Some(ids) => ids[i],
        }
    }
}

/// A column of a table: values, or the nodes named by dense ids; and whether a row of it
/// may have none.
#[derive(Clone)]
pub(crate) enum Column {
    Values(Vec<ArrayRef>, bool),
    Ids(Ids, bool),
    /// The types of those nodes, by their names, in a graph that has types.
    Types(Ids, bool),
}

impl Column {
    /// The rows `rows`, in that order; a row [`NULL`] is null.
    fn take(&self, rows: &[u32]) -> Result<Self, ArrowError> {
        let may = |nullable: &bool| *nullable || rows.contains(&NULL);
        match self {
            Self::Values(chunks, nullable) => {
                // The chunks, and after them one null: the source of a null row. Rows are
                // picked from where they are, so no column is ever joined or copied.
                let null = arrow_array::new_null_array(chunks[0].data_type(), 1);
                let mut starts = Vec::with_capacity(chunks.len());
                let mut at = 0;
                for c in chunks {
                    starts.push(at);
                    at += c.len();
                }
                let picks: Vec<(usize, usize)> = rows
                    .iter()
                    .map(|&r| {
                        if r == NULL {
                            return (chunks.len(), 0);
                        }
                        let r = r as usize;
                        let chunk = starts.partition_point(|&s| s <= r) - 1;
                        (chunk, r - starts[chunk])
                    })
                    .collect();
                let mut refs: Vec<&dyn Array> = chunks.iter().map(AsRef::as_ref).collect();
                refs.push(null.as_ref());
                let taken = arrow_select::interleave::interleave(&refs, &picks)?;
                Ok(Self::Values(vec![taken], may(nullable)))
            }
            Self::Ids(ids, nullable) | Self::Types(ids, nullable) => {
                let taken: Vec<u32> = match ids {
                    Ids::All => rows.to_vec(),
                    Ids::Some(ids) => rows
                        .iter()
                        .map(|&r| if r == NULL { NULL } else { ids[r as usize] })
                        .collect(),
                };
                let (ids, nullable) = (Ids::Some(Arc::new(taken)), may(nullable));
                Ok(match self {
                    Self::Types(..) => Self::Types(ids, nullable),
                    _ => Self::Ids(ids, nullable),
                })
            }
        }
    }
}

/// A result table.
#[pyclass(frozen, module = "everygraph._native")]
#[derive(Clone)]
pub(crate) struct Table {
    graph: Arc<Shared>,
    names: Vec<String>,
    columns: Vec<Column>,
    rows: usize,
    /// What a person sees first of it, as [`First::name`] calls it, and the column that says it;
    /// `None`: it has no column to say.
    first: Option<(&'static str, String)>,
}

/// The null of an identifier column.
pub(crate) const NULL: u32 = u32::MAX;

impl Table {
    /// `rows` rows of `columns`, of the nodes of `graph`, a person seeing `first` first. In a
    /// graph with types of node, the type of its nodes comes before each column of them.
    pub(crate) fn new(
        graph: Arc<Shared>,
        rows: usize,
        columns: Vec<(String, Column)>,
        first: Option<(&'static str, String)>,
    ) -> Self {
        let with_types = columns.into_iter().flat_map(|(name, column)| {
            let types = match &column {
                Column::Ids(ids, nullable) if graph.has_types() => {
                    Some((of_type(&name), Column::Types(ids.clone(), *nullable)))
                }
                _ => None,
            };
            types.into_iter().chain([(name, column)])
        });
        let (names, columns) = with_types.unzip();
        Self {
            graph,
            names,
            columns,
            rows,
            first,
        }
    }

    /// One row per node: `node`, then `columns`.
    pub(crate) fn per_node(
        graph: Arc<Shared>,
        mut columns: Vec<(String, Column)>,
        first: Option<(&'static str, String)>,
    ) -> Self {
        let rows = graph.nodes();
        columns.insert(0, ("node".to_owned(), Column::Ids(Ids::All, false)));
        Self::new(graph, rows, columns, first)
    }

    fn data_type(&self, column: &Column) -> DataType {
        match column {
            Column::Values(chunks, _) => chunks
                .first()
                .map_or(DataType::Null, |c| c.data_type().clone()),
            Column::Ids(..) => self.graph.id_type(),
            Column::Types(..) => DataType::Utf8,
        }
    }

    fn schema(&self, meta: Option<String>) -> SchemaRef {
        let fields: Vec<Field> = self
            .names
            .iter()
            .zip(&self.columns)
            .map(|(name, column)| {
                let (Column::Values(_, nullable)
                | Column::Ids(_, nullable)
                | Column::Types(_, nullable)) = column;
                Field::new(name, self.data_type(column), *nullable)
            })
            .collect();
        let metadata = meta
            .map(|m| [("everygraph".to_owned(), m)].into())
            .unwrap_or_default();
        Arc::new(Schema::new_with_metadata(fields, metadata))
    }

    /// The rows `start..end` of `column`, as one array.
    fn slice(&self, column: &Column, start: usize, end: usize) -> Result<ArrayRef, ArrowError> {
        match column {
            Column::Values(chunks, _) if start == end => Ok(chunks[0].slice(0, 0)),
            Column::Values(chunks, _) => {
                let mut parts = Vec::new();
                let mut at = 0;
                for chunk in chunks {
                    let (a, b) = (at, at + chunk.len());
                    if b > start && a < end {
                        let from = start.max(a);
                        parts.push(chunk.slice(from - a, end.min(b) - from));
                    }
                    at = b;
                }
                match parts.as_slice() {
                    [one] => Ok(Arc::clone(one)),
                    _ => {
                        let refs: Vec<&dyn Array> = parts.iter().map(AsRef::as_ref).collect();
                        arrow_select::concat::concat(&refs)
                    }
                }
            }
            Column::Ids(ids, _) => self.graph.keys((start..end).map(|i| ids.id(i))),
            Column::Types(ids, _) => self.graph.types((start..end).map(|i| ids.id(i))),
        }
    }

    fn batch(
        &self,
        schema: &SchemaRef,
        start: usize,
        end: usize,
    ) -> Result<RecordBatch, ArrowError> {
        let columns = self
            .columns
            .iter()
            .map(|c| self.slice(c, start, end))
            .collect::<Result<_, _>>()?;
        RecordBatch::try_new(Arc::clone(schema), columns)
    }

    /// The error of a [`batch`](Self::batch), whose identifiers may be what failed.
    fn unread(&self, py: Python<'_>, e: ArrowError) -> PyErr {
        match e {
            ArrowError::ExternalError(e) => match e.downcast::<DictionaryError>() {
                Ok(e) => self.graph.unread(*e).into_err(py),
                Err(e) => arrow_err(ArrowError::ExternalError(e)),
            },
            e => arrow_err(e),
        }
    }

    /// The rows `rows` of every column, in that order; a row [`NULL`] is a row of nulls.
    pub(crate) fn take(&self, rows: &[u32]) -> PyResult<Self> {
        let columns = self
            .columns
            .iter()
            .map(|column| column.take(rows))
            .collect::<Result<_, ArrowError>>()
            .map_err(arrow_err)?;
        Ok(Self {
            graph: Arc::clone(&self.graph),
            names: self.names.clone(),
            columns,
            rows: rows.len(),
            first: self.first.clone(),
        })
    }

    fn values(&self, name: &str) -> PyResult<&[ArrayRef]> {
        match self
            .names
            .iter()
            .position(|n| n == name)
            .map(|i| &self.columns[i])
        {
            Some(Column::Values(chunks, _)) => Ok(chunks),
            Some(Column::Ids(..)) => {
                Err(PyValueError::new_err(format!("{name} holds identifiers")))
            }
            Some(Column::Types(..)) => Err(PyValueError::new_err(format!(
                "{name} holds the names of types of node"
            ))),
            None => {
                let columns = self.names.join(", ");
                // A table of a directed graph has these.
                let of_direction = ["in_degree", "out_degree"].contains(&name);
                Err(PyValueError::new_err(match of_direction {
                    true if !self.graph.file().directed() => format!(
                        "this graph is undirected, so there is no {name}: its columns are \
                         {columns}. Read it again with directed=True"
                    ),
                    _ => format!("this table has no column {name}: its columns are {columns}"),
                }))
            }
        }
    }
}

/// The values of `chunks` by row, each read where it is.
fn cells(chunks: &[ArrayRef]) -> PyResult<Cells<'_>> {
    use arrow_array::types::{Float32Type, UInt64Type};
    fn numbers<A: ArrowPrimitiveType>(chunks: &[ArrayRef]) -> Read<'_, A::Native> {
        rows_of(chunks, |chunk| {
            let array = chunk.as_primitive::<A>();
            move |i| array.is_valid(i).then(|| array.value(i))
        })
    }
    let ty = chunks.first().map_or(&DataType::Null, |c| c.data_type());
    Ok(match ty {
        DataType::UInt32 => Cells::U32(numbers::<UInt32Type>(chunks)),
        DataType::UInt64 => Cells::U64(numbers::<UInt64Type>(chunks)),
        DataType::Int64 => Cells::I64(numbers::<Int64Type>(chunks)),
        &DataType::Timestamp(unit, _) => {
            let read = rows_of(chunks, |chunk| {
                let array = counts(chunk);
                move |i| array.is_valid(i).then(|| array.value(i))
            });
            let rows = chunks.iter().map(arrow_array::Array::len).sum();
            Cells::Time(TimeForm::of(unit, (0..rows).filter_map(&read)), read)
        }
        DataType::Float32 => Cells::F32(numbers::<Float32Type>(chunks)),
        DataType::Float64 => Cells::F64(numbers::<Float64Type>(chunks)),
        DataType::Boolean => Cells::Bool(rows_of(chunks, |chunk| {
            let array = chunk.as_boolean();
            move |i| array.is_valid(i).then(|| array.value(i))
        })),
        t => {
            return Err(PyValueError::new_err(format!(
                "no result has a column of {t}"
            )));
        }
    })
}

/// The times of `array`, a column of timestamps, as the counts of their unit.
fn counts(array: &ArrayRef) -> PrimitiveArray<Int64Type> {
    let data = array.to_data().into_builder().data_type(DataType::Int64);
    PrimitiveArray::from(data.build().expect("a timestamp is a 64-bit integer"))
}

/// The value of row `i` of `chunks`, as `value` gives it of a row of one of them.
fn rows_of<'a, T, F: Fn(usize) -> Option<T> + Send + Sync + 'a>(
    chunks: &'a [ArrayRef],
    value: impl Fn(&'a ArrayRef) -> F,
) -> Read<'a, T> {
    let mut at = 0;
    let (starts, each): (Vec<usize>, Vec<F>) = (chunks.iter())
        .map(|chunk| {
            let start = at;
            at += chunk.len();
            (start, value(chunk))
        })
        .unzip();
    Box::new(move |i| {
        let chunk = starts.partition_point(|&s| s <= i) - 1;
        each[chunk](i - starts[chunk])
    })
}

/// The values of `chunks` as `f64`, in whose order they are ranked.
#[expect(
    clippy::cast_precision_loss,
    reason = "an order of counts, exact below 2^53"
)]
fn values(chunks: &[ArrayRef]) -> PyResult<Read<'_, f64>> {
    Ok(match cells(chunks)? {
        Cells::F64(read) => read,
        Cells::F32(read) => Box::new(move |i| read(i).map(f64::from)),
        Cells::U32(read) => Box::new(move |i| read(i).map(f64::from)),
        Cells::U64(read) => Box::new(move |i| read(i).map(|v| v as f64)),
        Cells::I64(read) | Cells::Time(_, read) => Box::new(move |i| read(i).map(|v| v as f64)),
        Cells::Node(_) | Cells::Bool(_) => {
            return Err(PyValueError::new_err("cannot order a column of this type"));
        }
    })
}

/// Whether the node of a row is of a type.
type IsOfType<'t> = Box<dyn Fn(usize) -> bool + Sync + 't>;

impl Table {
    /// Refuses the table, a result of `operation`, as data where it has a column of nodes, and the
    /// graph a name that none holds.
    fn leaves(&self, py: Python<'_>, operation: &str) -> PyResult<()> {
        let of_nodes = |column| matches!(column, &Column::Ids(..));
        if !self.columns.iter().any(of_nodes) {
            return Ok(());
        }
        let refused = py.detach(|| self.graph.names_not_utf8(operation));
        match refused.map_err(|e| e.into_err(py))? {
            Some(message) => Err(error::document(&message).into_err(py)),
            None => Ok(()),
        }
    }

    /// Whether the `node` of a row is of the type `asked` for; any row where none is.
    fn of_type(&self, py: Python<'_>, asked: Option<&str>) -> PyResult<IsOfType<'_>> {
        let Some(asked) = asked else {
            return Ok(Box::new(|_| true));
        };
        let node = self.names.iter().position(|name| name == "node");
        let ids = node.and_then(|at| match &self.columns[at] {
            Column::Ids(ids, _) => Some(ids),
            _ => None,
        });
        let nodes = self.graph.of_type(asked, ids.is_some());
        let nodes = nodes.map_err(|refused| refused.into_err(py))?;
        Ok(match ids {
            Some(Ids::Some(ids)) => Box::new(move |row| nodes.contains(&ids[row])),
            _ => Box::new(move |row| nodes.contains(&self::row(row))),
        })
    }
}

#[pymethods]
impl Table {
    /// Rows.
    #[getter]
    fn num_rows(&self) -> usize {
        self.rows
    }

    /// Column names, in order.
    #[getter]
    fn columns(&self) -> Vec<String> {
        self.names.clone()
    }

    /// What a person sees first of it, `(end, column)`: an end `highest`, `lowest`, `groups` or
    /// `order`.
    #[getter]
    fn first(&self) -> Option<(&'static str, String)> {
        self.first.clone()
    }

    /// The first `n` rows.
    fn head(&self, n: usize) -> PyResult<Self> {
        let rows: Vec<u32> = (0..self.rows.min(n)).map(row).collect();
        self.take(&rows)
    }

    /// The `n` rows with the largest value of `by`, or the smallest with `lowest`, in
    /// that order, ties in table order, rows whose value is null left out, with a column
    /// `rank` from 1, in place of the one that the table has. With `node_type` they are of
    /// the rows whose `node` is of that type.
    fn top(
        &self,
        py: Python<'_>,
        n: usize,
        by: &str,
        lowest: bool,
        node_type: Option<&str>,
    ) -> PyResult<Self> {
        let is_of_type = self.of_type(py, node_type)?;
        let value = values(self.values(by)?)?;
        let sign = if lowest { -1.0 } else { 1.0 };
        let value = |i| {
            let number = || value(i).map(|x| sign * x);
            is_of_type(i).then(number).flatten()
        };
        let memory = self.graph.memory();
        let ranked = py
            .detach(|| everygraph_kernels::result::top(self.rows, n, value, memory))
            .map_err(|refused| error::budget(&refused, self.graph.budget_bytes()).into_err(py))?;
        let picked: Vec<u32> = ranked
            .rows
            .iter()
            .map(|&r| u32::try_from(r).unwrap_or(NULL))
            .collect();
        let mut table = self.take(&picked)?;
        let ranks: Vec<u32> = (1..=picked.len()).map(row).collect();
        let ranks = Column::Values(vec![Arc::new(UInt32Array::from(ranks))], false);
        if let Some(i) = table.names.iter().position(|name| name == "rank") {
            table.columns[i] = ranks;
        } else {
            table.names.push("rank".into());
            table.columns.push(ranks);
        }
        Ok(table)
    }

    /// One row per value of `column` (unsigned integers) with its number of rows, as
    /// `nodes`: largest first, equal sizes by value.
    fn sizes(&self, py: Python<'_>, column: &str) -> PyResult<Self> {
        let chunks = self.values(column)?;
        let values: Vec<&UInt32Array> = chunks
            .iter()
            .map(|c| c.as_any().downcast_ref::<UInt32Array>())
            .collect::<Option<_>>()
            .ok_or_else(|| PyValueError::new_err(format!("{column} is not uint32")))?;
        let numbers = || values.iter().flat_map(|a| a.iter().flatten());
        let memory = self.graph.memory();
        let (numbers, nodes) = py
            .detach(|| everygraph_kernels::result::sizes(numbers, memory))
            .map_err(|e| {
                error::kernel("sizes", self.graph.path(), e, self.graph.budget_bytes()).into_err(py)
            })?;
        let rows = numbers.len();
        let columns = vec![
            (
                column.to_owned(),
                Column::Values(lend::<UInt32Type>(numbers), false),
            ),
            (
                "nodes".to_owned(),
                Column::Values(lend::<UInt32Type>(nodes), false),
            ),
        ];
        Ok(Self::new(
            Arc::clone(&self.graph),
            rows,
            columns,
            Some(("highest", "nodes".to_owned())),
        ))
    }

    /// Writes every row to `path`, in the format of its ending, as `--out` writes a result;
    /// with `overwrite` in place of a file there. `call` is the call as Python wrote it. The file
    /// says how the result of its `operation` was cut short, if it was (JSON).
    #[pyo3(signature = (path, overwrite, call, operation, truncated))]
    fn write(
        &self,
        py: Python<'_>,
        path: PathBuf,
        overwrite: bool,
        call: String,
        operation: &str,
        truncated: Option<&str>,
    ) -> PyResult<()> {
        let truncated = truncated.and_then(|cut| serde_json::from_str(cut).ok());
        let meta = everygraph_host::table::meta(operation, truncated);
        let call = message::Call(call);
        let refused = |message| error::document(&message).into_err(py);
        let format = Format::of(&path).ok_or_else(|| refused(message::no_format(&path)))?;
        let over = (self.graph.path())
            .and_then(|graph| message::over_input(graph, &path, &call.with("path=\"FILE\"")));
        if let Some(message) = over {
            return Err(refused(message));
        }
        let failed = |e: io::Error| error::unwritten("write()", &path, e);
        everygraph_io::can_create(&path).map_err(|e| failed(e).into_err(py))?;
        if path.exists() && !overwrite {
            return Err(refused(message::result_exists(
                &path.display().to_string(),
                &call,
            )));
        }
        self.leaves(py, operation)?;
        let budget = self.graph.budget_bytes();
        let mut raised = None;
        let written = py.detach(|| -> Result<u64, Fail> {
            let memory = self.graph.memory();
            let ids = |e| Fail::from(self.graph.unread(e));
            let nodes = Nodes::new(self.graph.file().dictionary(memory).map_err(ids)?);
            let columns = (self.names.iter().zip(&self.columns))
                // A column of nodes has their types with it.
                .filter(|(_, column)| !matches!(column, Column::Types(..)))
                .map(|(name, column)| {
                    let (nullable, cells) = match column {
                        Column::Values(chunks, nullable) => (*nullable, cells(chunks)?),
                        Column::Ids(ids, nullable) | Column::Types(ids, nullable) => {
                            let read: Read<'_, u32> = match ids {
                                Ids::All => Box::new(|i| u32::try_from(i).ok()),
                                Ids::Some(ids) => {
                                    Box::new(|i| Some(ids[i]).filter(|&id| id != NULL))
                                }
                            };
                            (*nullable, Cells::Node(read))
                        }
                    };
                    Ok((name.as_str(), nullable, cells))
                })
                .collect::<PyResult<Vec<_>>>()
                .map_err(|e| Fail::from(internal(&e)))?;
            let rows = (&columns[..], self.rows);
            let most = most_bytes(format, &nodes, rows).map_err(ids)?;
            // The table is there: that its disk may fill is said, and it is written.
            if let Some(low) = may_fill("write()", &path, most, true) {
                let (_, text) = crate::text::warning(&low);
                if let Err(e) = Python::attach(|py| warn(py, text)) {
                    raised = Some(e);
                    return Err(internal(&"stopped").into());
                }
            }
            #[expect(
                clippy::redundant_closure_for_method_calls,
                reason = "the method alone is not general over the lifetime of the attachment"
            )]
            let signal = |_| match Python::attach(|py| py.check_signals()) {
                Ok(()) => true,
                Err(e) => {
                    raised = Some(e);
                    false
                }
            };
            let holds = written_from(format, &nodes, rows).map_err(ids)?;
            let written = self.graph.with_table(&holds, |budget| {
                let memory = Memory::from(Arc::clone(budget));
                write_rows((&path, format, &meta), &nodes, &memory, rows, signal)
            })?;
            written.map_err(|e| match e {
                WriteError::Table(TableError::Io(e)) => failed(e),
                WriteError::Table(TableError::Memory(e)) => error::budget(&e, budget).into(),
                WriteError::Ids(e) => ids(e),
                // What stopped it is raised in its place.
                WriteError::Stopped => internal(&"stopped").into(),
            })
        });
        match raised {
            Some(raised) => Err(raised),
            None => written.map(|_| ()).map_err(|e| e.into_err(py)),
        }
    }

    /// The rows `start..stop` as tuples of Python values: for display, a few at a time.
    fn rows<'py>(
        &self,
        py: Python<'py>,
        start: usize,
        stop: usize,
    ) -> PyResult<Bound<'py, PyList>> {
        let stop = stop.min(self.rows);
        let start = start.min(stop);
        let schema = self.schema(None);
        let batch = self
            .batch(&schema, start, stop)
            .map_err(|e| self.unread(py, e))?;
        let values = |(column, c): (&Column, &ArrayRef)| match cells(std::slice::from_ref(c)) {
            // A time as text, alike in every row.
            Ok(Cells::Time(form, read)) => (0..c.len())
                .map(|i| {
                    let text = read(i).map(|time| form.text(time).to_string());
                    Ok(text.into_pyobject(py)?.unbind())
                })
                .collect(),
            // A name moves no cursor of the terminal, and is that of one node.
            _ if let Some(names) = c.as_string_opt::<i32>() => {
                let names: Vec<Option<String>> = match column {
                    Column::Ids(ids, _) => (self.graph.shown((start..stop).map(|i| ids.id(i))))
                        .map_err(|e| self.graph.unread(e).into_err(py))?,
                    _ => names.iter().map(|name| name.map(str::to_owned)).collect(),
                };
                let names = names.iter().map(|name| name.as_deref().map(printable));
                names
                    .map(|name| Ok(name.into_pyobject(py)?.unbind()))
                    .collect()
            }
            _ => (0..c.len()).map(|i| scalar(py, c.as_ref(), i)).collect(),
        };
        let columns: Vec<Vec<Py<PyAny>>> = (self.columns.iter().zip(batch.columns()))
            .map(values)
            .collect::<PyResult<_>>()?;
        let rows = (0..stop - start).map(|i| {
            PyTuple::new(py, columns.iter().map(|c| c[i].clone_ref(py))).map(Bound::unbind)
        });
        PyList::new(py, rows.collect::<PyResult<Vec<_>>>()?)
    }

    /// The Arrow schema, with `meta` (JSON) under the key `everygraph`.
    #[pyo3(signature = (meta=None))]
    fn schema_capsule<'py>(
        &self,
        py: Python<'py>,
        meta: Option<String>,
    ) -> PyResult<Bound<'py, PyCapsule>> {
        let schema = FFI_ArrowSchema::try_from(self.schema(meta).as_ref()).map_err(arrow_err)?;
        PyCapsule::new_with_value(py, schema, c"arrow_schema")
    }

    /// The Arrow C stream of the table, a result of `operation`, in batches, with `meta` (JSON) under
    /// the key `everygraph` of its schema.
    #[pyo3(signature = (operation, meta=None))]
    fn stream_capsule<'py>(
        &self,
        py: Python<'py>,
        operation: &str,
        meta: Option<String>,
    ) -> PyResult<Bound<'py, PyCapsule>> {
        self.leaves(py, operation)?;
        let schema = self.schema(meta);
        let reader = Batches {
            table: self.clone(),
            schema,
            at: 0,
        };
        let stream = FFI_ArrowArrayStream::new(Box::new(reader));
        PyCapsule::new_with_value(py, stream, c"arrow_array_stream")
    }
}

/// A row number: below 2^32, as a table has one row per node at most.
fn row(r: usize) -> u32 {
    u32::try_from(r).unwrap_or(u32::MAX)
}

/// Warns with `text` at the line that called the method of this table.
fn warn(py: Python<'_>, text: String) -> PyResult<()> {
    let text = CString::new(text)?;
    PyErr::warn(py, &py.get_type::<PyRuntimeWarning>(), &text, 2)
}

/// A failure that no input should reach.
fn internal(e: &dyn std::fmt::Display) -> Failure {
    Failure::new("EverygraphError").text("message", e)
}

fn arrow_err(e: ArrowError) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// One value of `array`, as a Python object.
fn scalar(py: Python<'_>, array: &dyn Array, i: usize) -> PyResult<Py<PyAny>> {
    use arrow_array::types::{Float32Type, UInt64Type};
    if array.is_null(i) {
        return Ok(py.None());
    }
    let any = match array.data_type() {
        DataType::Float64 => array
            .as_primitive::<Float64Type>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::Float32 => array
            .as_primitive::<Float32Type>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::UInt32 => array
            .as_primitive::<UInt32Type>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::UInt64 => array
            .as_primitive::<UInt64Type>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::Int64 => array
            .as_primitive::<Int64Type>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::Boolean => array
            .as_boolean()
            .value(i)
            .into_pyobject(py)?
            .to_owned()
            .into_any(),
        DataType::Utf8 => array
            .as_string::<i32>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::Binary => array
            .as_binary::<i32>()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        DataType::FixedSizeBinary(_) => array
            .as_fixed_size_binary()
            .value(i)
            .into_pyobject(py)?
            .into_any(),
        other => {
            return Err(PyValueError::new_err(format!(
                "cannot show a value of {other}"
            )));
        }
    };
    Ok(any.unbind())
}

/// The stream of a table's batches.
struct Batches {
    table: Table,
    schema: SchemaRef,
    at: usize,
}

impl Iterator for Batches {
    type Item = Result<RecordBatch, ArrowError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.at >= self.table.rows {
            return None;
        }
        let end = (self.at + BATCH_ROWS).min(self.table.rows);
        let batch = self.table.batch(&self.schema, self.at, end);
        self.at = end;
        Some(batch)
    }
}

impl RecordBatchReader for Batches {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }
}

#[cfg(test)]
mod tests {
    use arrow_array::types::{Float32Type, UInt64Type};
    use everygraph_core::Budget;

    use super::*;

    fn memory() -> (Arc<Budget>, Memory) {
        let budget = Arc::new(Budget::new(1 << 20));
        (Arc::clone(&budget), Memory::from(budget))
    }

    /// Rows `0..len` in segments of four, the last one shorter: no segment holds a
    /// multiple of 8 rows but the full ones, and the nulls cross every boundary.
    fn array<T: Send + Sync + Copy>(
        memory: &Memory,
        len: usize,
        f: impl Fn(usize) -> T + Send + Sync,
    ) -> NodeArray<T> {
        NodeArray::try_from_fn_segmented(memory, "values", len, 2, f).unwrap()
    }

    /// Each row of `chunks`, `None` for a null.
    fn rows<T>(chunks: &[ArrayRef], value: impl Fn(&dyn Array, usize) -> T) -> Vec<Option<T>> {
        chunks
            .iter()
            .flat_map(|c| (0..c.len()).map(move |i| (c, i)))
            .map(|(c, i)| (!c.is_null(i)).then(|| value(c.as_ref(), i)))
            .collect()
    }

    #[test]
    fn every_type_crosses_with_its_values_and_nulls() {
        let (budget, memory) = memory();
        for len in [0, 1, 7, 8, 13, 33] {
            let valid = Validity::from_fn(&memory, len, |i| i % 3 != 1).unwrap();
            let want = |i: usize| (i % 3 != 1).then_some(i);
            let bools =
                lend_bool(&array(&memory, len, |i| i % 5 < 2), Some(&valid), &memory).unwrap();
            let got = rows(&bools, |a, i| a.as_boolean().value(i));
            let expected: Vec<_> = (0..len).map(|i| want(i).map(|i| i % 5 < 2)).collect();
            assert_eq!(got, expected, "bool, {len} rows");
            let all = lend_bool(&array(&memory, len, |i| i % 2 == 0), None, &memory).unwrap();
            let got = rows(&all, |a, i| a.as_boolean().value(i));
            assert_eq!(got, (0..len).map(|i| Some(i % 2 == 0)).collect::<Vec<_>>());
            let ints = lend_valid::<Int64Type>(
                array(&memory, len, |i| -i64::try_from(i).unwrap()),
                Some(&valid),
                &memory,
            )
            .unwrap();
            let got = rows(&ints, |a, i| a.as_primitive::<Int64Type>().value(i));
            assert_eq!(
                got,
                (0..len)
                    .map(|i| want(i).map(|i| -i64::try_from(i).unwrap()))
                    .collect::<Vec<_>>()
            );
            let wide = lend_valid::<UInt64Type>(
                array(&memory, len, |i| i as u64 * 3),
                Some(&valid),
                &memory,
            )
            .unwrap();
            let got = rows(&wide, |a, i| a.as_primitive::<UInt64Type>().value(i));
            assert_eq!(
                got,
                (0..len)
                    .map(|i| want(i).map(|i| i as u64 * 3))
                    .collect::<Vec<_>>()
            );
            #[expect(clippy::cast_precision_loss, reason = "small rows")]
            let reals = lend_valid::<Float32Type>(
                array(&memory, len, |i| i as f32 / 2.0),
                Some(&valid),
                &memory,
            )
            .unwrap();
            #[expect(clippy::cast_precision_loss, reason = "small rows")]
            let expected: Vec<_> = (0..len).map(|i| want(i).map(|i| i as f32 / 2.0)).collect();
            assert_eq!(
                rows(&reals, |a, i| a.as_primitive::<Float32Type>().value(i)),
                expected
            );
        }
        assert_eq!(
            budget.used(),
            0,
            "the bitmaps are released with their arrays"
        );
    }

    #[test]
    fn take_picks_rows_across_chunks_with_null_rows() {
        let (_, memory) = memory();
        let len = 13;
        let valid = Validity::from_fn(&memory, len, |i| i != 4).unwrap();
        let column = Column::Values(
            lend_bool(&array(&memory, len, |i| i % 2 == 1), Some(&valid), &memory).unwrap(),
            true,
        );
        let picks = [12, NULL, 4, 3, 0, 12];
        let Column::Values(taken, true) = column.take(&picks).unwrap() else {
            panic!("values stay values");
        };
        let got = rows(&taken, |a, i| a.as_boolean().value(i));
        assert_eq!(
            got,
            [
                Some(false),
                None,
                None,
                Some(true),
                Some(false),
                Some(false)
            ]
        );
        let Column::Ids(Ids::Some(ids), true) = Column::Ids(Ids::All, false).take(&picks).unwrap()
        else {
            panic!("identifiers stay identifiers");
        };
        let taken: Vec<u32> = (0..picks.len()).map(|i| ids[i]).collect();
        assert_eq!(taken, picks);
    }
}
