// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A result as Arrow (`docs/api-sketch.md` § 3.4): value columns that borrow the
//! engine's arrays without a copy, and identifier columns made from the dictionary only
//! as the table is handed over, one batch at a time. Exported through the Arrow C
//! stream interface (`__arrow_c_stream__`), with the result's metadata under the key
//! `everygraph` of the schema.

use std::cmp::Reverse;
use std::sync::Arc;

use arrow_array::ffi_stream::FFI_ArrowArrayStream;
use arrow_array::types::{Float64Type, UInt32Type};
use arrow_array::{
    Array, ArrayRef, ArrowPrimitiveType, BooleanArray, PrimitiveArray, RecordBatch,
    RecordBatchReader, UInt32Array,
};
use arrow_buffer::{BooleanBuffer, Buffer, NullBuffer, ScalarBuffer, ToByteSlice};
use arrow_schema::ffi::FFI_ArrowSchema;
use arrow_schema::{ArrowError, DataType, Field, Schema, SchemaRef};
use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, Reservation};
use everygraph_ingest::ids::DictionaryError;
use everygraph_kernels::result::Validity;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyCapsule, PyList, PyTuple};

use crate::error;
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
#[derive(Clone, Debug)]
pub(crate) enum Ids {
    /// Every node, in graph order.
    All,
    /// These nodes; [`NULL`] is null.
    Some(Arc<Vec<u32>>),
}

/// A column of a table: values, or the nodes named by dense ids.
#[derive(Clone)]
pub(crate) enum Column {
    Values(Vec<ArrayRef>),
    Ids(Ids),
}

impl Column {
    /// The rows `rows`, in that order; a row [`NULL`] is null.
    fn take(&self, rows: &[u32]) -> Result<Self, ArrowError> {
        match self {
            Self::Values(chunks) => {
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
                Ok(Self::Values(vec![arrow_select::interleave::interleave(
                    &refs, &picks,
                )?]))
            }
            Self::Ids(Ids::All) => Ok(Self::Ids(Ids::Some(Arc::new(rows.to_vec())))),
            Self::Ids(Ids::Some(ids)) => Ok(Self::Ids(Ids::Some(Arc::new(
                rows.iter()
                    .map(|&r| if r == NULL { NULL } else { ids[r as usize] })
                    .collect(),
            )))),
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
}

/// The null of an identifier column.
pub(crate) const NULL: u32 = u32::MAX;

impl Table {
    /// `rows` rows of `columns`, of the nodes of `graph`.
    pub(crate) fn new(graph: Arc<Shared>, rows: usize, columns: Vec<(&str, Column)>) -> Self {
        let (names, columns) = columns.into_iter().map(|(n, c)| (n.into(), c)).unzip();
        Self {
            graph,
            names,
            columns,
            rows,
        }
    }

    /// One row per node: `node`, then `columns`.
    pub(crate) fn per_node(graph: Arc<Shared>, mut columns: Vec<(&str, Column)>) -> Self {
        let rows = graph.nodes();
        columns.insert(0, ("node", Column::Ids(Ids::All)));
        Self::new(graph, rows, columns)
    }

    fn data_type(&self, column: &Column) -> DataType {
        match column {
            Column::Values(chunks) => chunks
                .first()
                .map_or(DataType::Null, |c| c.data_type().clone()),
            Column::Ids(_) => self.graph.id_type(),
        }
    }

    fn schema(&self, meta: Option<String>) -> SchemaRef {
        let fields: Vec<Field> = self
            .names
            .iter()
            .zip(&self.columns)
            .map(|(name, column)| {
                let nullable = matches!(column, Column::Ids(Ids::Some(_)))
                    || matches!(column, Column::Values(c) if c.iter().any(|a| a.null_count() > 0));
                Field::new(name, self.data_type(column), nullable)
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
            Column::Values(chunks) if start == end => Ok(chunks[0].slice(0, 0)),
            Column::Values(chunks) => {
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
            Column::Ids(Ids::All) => self
                .graph
                .keys((start..end).map(|i| u32::try_from(i).unwrap_or(NULL))),
            Column::Ids(Ids::Some(ids)) => self.graph.keys(ids[start..end].iter().copied()),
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
        })
    }

    fn values(&self, name: &str) -> PyResult<&[ArrayRef]> {
        match self
            .names
            .iter()
            .position(|n| n == name)
            .map(|i| &self.columns[i])
        {
            Some(Column::Values(chunks)) => Ok(chunks),
            Some(Column::Ids(_)) => Err(PyValueError::new_err(format!("{name} holds identifiers"))),
            None => Err(PyValueError::new_err(format!(
                "this table has no column {name}: its columns are {}",
                self.names.join(", ")
            ))),
        }
    }
}

/// The value of row `i` of `chunks` as `f64` (exact below 2^53), `None` for a null.
type Value<'a> = Box<dyn Fn(usize) -> Option<f64> + Send + Sync + 'a>;

/// The values of `chunks`, row by row: each chunk read where it is.
fn values(chunks: &[ArrayRef]) -> PyResult<impl Fn(usize) -> Option<f64> + Send + Sync + '_> {
    use arrow_array::cast::AsArray;
    use arrow_array::types::{Float32Type, Int64Type, UInt64Type};
    fn read<A: ArrowPrimitiveType>(
        array: &PrimitiveArray<A>,
        to: impl Fn(A::Native) -> f64 + Send + Sync + 'static,
    ) -> Value<'_> {
        Box::new(move |i| array.is_valid(i).then(|| to(array.value(i))))
    }
    let mut starts = Vec::with_capacity(chunks.len());
    let mut each: Vec<Value<'_>> = Vec::with_capacity(chunks.len());
    let mut at = 0;
    for chunk in chunks {
        starts.push(at);
        at += chunk.len();
        each.push(match chunk.data_type() {
            DataType::Float64 => read(chunk.as_primitive::<Float64Type>(), |v| v),
            DataType::Float32 => read(chunk.as_primitive::<Float32Type>(), f64::from),
            DataType::UInt32 => read(chunk.as_primitive::<UInt32Type>(), f64::from),
            #[expect(
                clippy::cast_precision_loss,
                reason = "an order of counts, exact below 2^53"
            )]
            DataType::UInt64 => read(chunk.as_primitive::<UInt64Type>(), |v| v as f64),
            #[expect(
                clippy::cast_precision_loss,
                reason = "an order of counts, exact below 2^53"
            )]
            DataType::Int64 => read(chunk.as_primitive::<Int64Type>(), |v| v as f64),
            t => {
                return Err(PyValueError::new_err(format!(
                    "cannot order a column of {t}"
                )));
            }
        });
    }
    Ok(move |i: usize| {
        let chunk = starts.partition_point(|&s| s <= i) - 1;
        each[chunk](i - starts[chunk])
    })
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

    /// The first `n` rows.
    fn head(&self, n: usize) -> PyResult<Self> {
        let rows: Vec<u32> = (0..self.rows.min(n)).map(row).collect();
        self.take(&rows)
    }

    /// The `n` rows with the largest value of `by`, largest first, ties in table order,
    /// rows whose value is null left out, with a column `rank` from 1.
    fn top(&self, py: Python<'_>, n: usize, by: &str) -> PyResult<Self> {
        let value = values(self.values(by)?)?;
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
        table.names.push("rank".into());
        table
            .columns
            .push(Column::Values(vec![Arc::new(UInt32Array::from(ranks))]));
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
        // Components and cores are numbered densely from 0: one count per number.
        let largest = values.iter().filter_map(|v| v.iter().flatten().max()).max();
        let len = largest.map_or(0, |m| m as usize + 1);
        let _held = self
            .graph
            .memory()
            .reserve("sizes", MemoryKind::Anonymous, len as u64 * 12)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let mut counts = vec![0_u32; len];
        py.detach(|| {
            for v in values.iter().flat_map(|a| a.iter().flatten()) {
                counts[v as usize] += 1;
            }
        });
        let mut numbers: Vec<u32> = (0..len)
            .map(row)
            .filter(|&v| counts[v as usize] > 0)
            .collect();
        numbers.sort_by_key(|&v| (Reverse(counts[v as usize]), v));
        let sizes: Vec<u32> = numbers.iter().map(|&v| counts[v as usize]).collect();
        Ok(Self {
            graph: Arc::clone(&self.graph),
            names: vec![column.into(), "nodes".into()],
            rows: numbers.len(),
            columns: vec![
                Column::Values(vec![Arc::new(UInt32Array::from(numbers))]),
                Column::Values(vec![Arc::new(UInt32Array::from(sizes))]),
            ],
        })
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
        let columns: Vec<Vec<Py<PyAny>>> = batch
            .columns()
            .iter()
            .map(|c| (0..c.len()).map(|i| scalar(py, c.as_ref(), i)).collect())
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

    /// The Arrow C stream of the table, in batches, with `meta` (JSON) under the key
    /// `everygraph` of its schema.
    #[pyo3(signature = (meta=None))]
    fn stream_capsule<'py>(
        &self,
        py: Python<'py>,
        meta: Option<String>,
    ) -> PyResult<Bound<'py, PyCapsule>> {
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

fn arrow_err(e: ArrowError) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// One value of `array`, as a Python object.
fn scalar(py: Python<'_>, array: &dyn Array, i: usize) -> PyResult<Py<PyAny>> {
    use arrow_array::cast::AsArray;
    use arrow_array::types::{Float32Type, Int64Type, UInt64Type};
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
    use arrow_array::cast::AsArray;
    use arrow_array::types::{Float32Type, Int64Type, UInt64Type};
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
        );
        let picks = [12, NULL, 4, 3, 0, 12];
        let Column::Values(taken) = column.take(&picks).unwrap() else {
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
        let Column::Ids(Ids::Some(ids)) = Column::Ids(Ids::All).take(&picks).unwrap() else {
            panic!("identifiers stay identifiers");
        };
        assert_eq!(*ids, picks);
    }
}
