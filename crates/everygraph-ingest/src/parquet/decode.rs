// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A column chunk's values, step by step: `parquet`'s column reader over a
//! [`PageStream`], into buffers made once per row group.

use std::sync::Arc;

use everygraph_core::{ByteSource, Memory, widen};
use parquet::column::reader::ColumnReaderImpl;
use parquet::data_type::{
    ByteArray, ByteArrayType, DataType, DoubleType, FixedLenByteArray, FixedLenByteArrayType,
    FloatType, Int32Type, Int64Type, Int96, Int96Type,
};
use parquet::errors::ParquetError as DecodeError;
use parquet::schema::types::{ColumnDescriptor, ColumnPath, Type};

use super::cells::{id, push_id};
use super::meta::{Chunk, Leaf, Logical, Physical};
use super::pages::{ChunkPlan, PageRows, PageStream, STREAM_SPLIT};
use super::{ParquetError, invalid};
use crate::text::Ids;

/// The bytes the buffers of a column of `leaf` hold, read `step` rows at a time, beside
/// its pages, whose chunk `plan` describes: the values and levels of a step, the header
/// of a page for each of its two cursors, and for a fixed-length column in
/// `BYTE_STREAM_SPLIT` the bytes of a step's values, which `parquet` gathers in a
/// buffer of its own.
pub(super) fn column_bytes(leaf: Leaf, step: usize, plan: &ChunkPlan) -> u64 {
    let gathered = match leaf.physical {
        Physical::Fixed(n) if plan.values[STREAM_SPLIT] > 0 => widen(n),
        _ => 0,
    };
    let levels = if leaf.optional { 2 } else { 0 };
    let row = widen(value_bytes(leaf.physical) + levels).saturating_add(gathered);
    widen(step)
        .saturating_mul(row)
        .saturating_add(2 * widen(plan.header))
}

/// One value of a row.
#[derive(Clone, Copy, Debug)]
pub(super) enum Cell<'a> {
    Int(i64),
    Unsigned(u64),
    Float(f32),
    Double(f64),
    Int96(&'a Int96),
    Bytes(&'a [u8]),
}

impl<'a> Cell<'a> {
    /// The bytes of a value of a column of bytes.
    pub(super) fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }
}

/// The bytes a decoded value of `physical` type takes in `parquet`'s buffers.
pub(super) const fn value_bytes(physical: Physical) -> usize {
    match physical {
        Physical::Boolean => 1,
        Physical::Int32 | Physical::Float => 4,
        Physical::Int64 | Physical::Double => 8,
        Physical::Int96 => size_of::<Int96>(),
        Physical::ByteArray => size_of::<ByteArray>(),
        Physical::Fixed(_) => size_of::<FixedLenByteArray>(),
    }
}

struct Typed<T: DataType> {
    reader: ColumnReaderImpl<T>,
    values: Vec<T::T>,
}

impl<T: DataType> Typed<T> {
    fn new<S: ByteSource + Send + Sync + 'static>(
        descriptor: Arc<ColumnDescriptor>,
        pages: PageStream<S>,
        step: usize,
    ) -> Self {
        Self {
            reader: ColumnReaderImpl::new(descriptor, Box::new(pages)),
            values: Vec::with_capacity(step),
        }
    }

    fn read(&mut self, rows: usize, levels: Option<&mut Vec<i16>>) -> Result<usize, DecodeError> {
        self.values.clear();
        let (records, _, _) = self
            .reader
            .read_records(rows, levels, None, &mut self.values)?;
        Ok(records)
    }
}

enum Values {
    I32(Typed<Int32Type>),
    I64(Typed<Int64Type>),
    I96(Typed<Int96Type>),
    F32(Typed<FloatType>),
    F64(Typed<DoubleType>),
    Bytes(Typed<ByteArrayType>),
    Fixed(Typed<FixedLenByteArrayType>),
}

/// A column of a row group being read.
pub(super) struct ChunkReader<S> {
    values: Values,
    /// Where its pages end: a step stops at a page's end, so that the values of a step,
    /// which may refer to their page's bytes, hold at most one page.
    pages: PageRows<S>,
    /// Rows left in the current page.
    page_rows: u64,
    /// Definition levels of an optional column: 1 for a value, 0 for a null.
    levels: Option<Vec<i16>>,
    unsigned: bool,
}

impl<S: ByteSource + Send + Sync + 'static> ChunkReader<S> {
    /// The column of `leaf` whose chunk is `chunk`, read `step` rows at a time. Its
    /// buffers hold [`ColumnReader::bytes`].
    pub(super) fn new(
        source: Arc<S>,
        chunk: Chunk,
        leaf: Leaf,
        plan: &ChunkPlan,
        memory: &Memory,
        step: usize,
    ) -> Result<Self, ParquetError> {
        let rows = PageRows::new(Arc::clone(&source), chunk, plan);
        let stream = PageStream::new(source, chunk, leaf, plan, memory)?;
        let physical = match leaf.physical {
            Physical::Boolean => parquet::basic::Type::BOOLEAN,
            Physical::Int32 => parquet::basic::Type::INT32,
            Physical::Int64 => parquet::basic::Type::INT64,
            Physical::Int96 => parquet::basic::Type::INT96,
            Physical::Float => parquet::basic::Type::FLOAT,
            Physical::Double => parquet::basic::Type::DOUBLE,
            Physical::ByteArray => parquet::basic::Type::BYTE_ARRAY,
            Physical::Fixed(_) => parquet::basic::Type::FIXED_LEN_BYTE_ARRAY,
        };
        let length = match leaf.physical {
            Physical::Fixed(n) => {
                i32::try_from(n).map_err(|_| invalid("a fixed length is too large"))?
            }
            _ => -1,
        };
        let repetition = if leaf.optional {
            parquet::basic::Repetition::OPTIONAL
        } else {
            parquet::basic::Repetition::REQUIRED
        };
        let primitive = Type::primitive_type_builder("column", physical)
            .with_repetition(repetition)
            .with_length(length)
            .build()
            .map_err(|e| ParquetError::InvalidInput(e.to_string()))?;
        let descriptor = Arc::new(ColumnDescriptor::new(
            Arc::new(primitive),
            i16::from(leaf.optional),
            0,
            ColumnPath::new(Vec::new()),
        ));
        let values = match leaf.physical {
            Physical::Int32 => Values::I32(Typed::new(descriptor, stream, step)),
            Physical::Int64 => Values::I64(Typed::new(descriptor, stream, step)),
            Physical::Int96 => Values::I96(Typed::new(descriptor, stream, step)),
            Physical::Float => Values::F32(Typed::new(descriptor, stream, step)),
            Physical::Double => Values::F64(Typed::new(descriptor, stream, step)),
            Physical::ByteArray => Values::Bytes(Typed::new(descriptor, stream, step)),
            Physical::Fixed(_) => Values::Fixed(Typed::new(descriptor, stream, step)),
            Physical::Boolean => unreachable!("no role reads booleans"),
        };
        Ok(Self {
            values,
            pages: rows,
            page_rows: 0,
            levels: leaf.optional.then(|| Vec::with_capacity(step)),
            unsigned: leaf.logical == Logical::Unsigned,
        })
    }

    /// The rows left in the current page, from the next page when it is done.
    pub(super) fn page_rows(&mut self) -> Result<u64, ParquetError> {
        if self.page_rows == 0 {
            self.page_rows = self
                .pages
                .next()?
                .ok_or_else(|| invalid("a column chunk holds fewer values than its row group"))?;
        }
        Ok(self.page_rows)
    }

    /// Decodes the next `rows` rows, at most [`page_rows`](Self::page_rows).
    pub(super) fn read(&mut self, rows: usize) -> Result<(), ParquetError> {
        self.page_rows -= widen(rows);
        if let Some(levels) = self.levels.as_mut() {
            levels.clear();
        }
        let levels = self.levels.as_mut();
        let read = match &mut self.values {
            Values::I32(t) => t.read(rows, levels),
            Values::I64(t) => t.read(rows, levels),
            Values::I96(t) => t.read(rows, levels),
            Values::F32(t) => t.read(rows, levels),
            Values::F64(t) => t.read(rows, levels),
            Values::Bytes(t) => t.read(rows, levels),
            Values::Fixed(t) => t.read(rows, levels),
        }
        .map_err(from_decoder)?;
        if read != rows {
            return Err(invalid(
                "a column chunk holds fewer values than its row group",
            ));
        }
        if let Some(levels) = &self.levels {
            let present = levels.iter().filter(|&&l| l == 1).count();
            if levels.len() != rows || present != self.values() {
                return Err(invalid("a column's levels do not match its values"));
            }
        }
        Ok(())
    }

    /// The strings of the step and their bytes, for a column of bytes; `(0, 0)` for
    /// another.
    pub(super) fn string_room(&self) -> (usize, usize) {
        match &self.values {
            Values::Bytes(t) => (
                t.values.len(),
                t.values.iter().map(|v| v.data().len()).sum(),
            ),
            Values::Fixed(t) => (
                t.values.len(),
                t.values.iter().map(|v| v.data().len()).sum(),
            ),
            _ => (0, 0),
        }
    }

    /// Calls `f` on each value of the step, in order, until it gives `None`, which is then
    /// returned.
    pub(super) fn each(&self, mut f: impl FnMut(Cell<'_>) -> Option<()>) -> Option<()> {
        // A loop for each type, so that what `f` does of a cell is chosen once.
        match &self.values {
            Values::I32(t) if self.unsigned => {
                (t.values.iter()).try_for_each(|v| f(Cell::Unsigned(u64::from(v.cast_unsigned()))))
            }
            Values::I32(t) => (t.values.iter()).try_for_each(|&v| f(Cell::Int(i64::from(v)))),
            Values::I64(t) if self.unsigned => {
                (t.values.iter()).try_for_each(|v| f(Cell::Unsigned(v.cast_unsigned())))
            }
            Values::I64(t) => t.values.iter().try_for_each(|&v| f(Cell::Int(v))),
            Values::I96(t) => t.values.iter().try_for_each(|v| f(Cell::Int96(v))),
            Values::F32(t) => t.values.iter().try_for_each(|&v| f(Cell::Float(v))),
            Values::F64(t) => t.values.iter().try_for_each(|&v| f(Cell::Double(v))),
            Values::Bytes(t) => (t.values.iter()).try_for_each(|v| f(Cell::Bytes(v.data()))),
            Values::Fixed(t) => (t.values.iter()).try_for_each(|v| f(Cell::Bytes(v.data()))),
        }
    }

    /// Appends the values of the step to `ids`; `None` when one is no identifier.
    pub(super) fn ids(&self, ids: &mut Ids) -> Option<()> {
        match (&self.values, ids) {
            (Values::I64(t), Ids::Signed(ids)) => ids.extend_from_slice(&t.values),
            (Values::I64(t), Ids::Integer(ids)) => {
                ids.extend(t.values.iter().map(|v| v.cast_unsigned()));
            }
            (Values::I32(t), Ids::Signed(ids)) => {
                ids.extend(t.values.iter().map(|&v| i64::from(v)));
            }
            (Values::I32(t), Ids::Integer(ids)) => {
                ids.extend(t.values.iter().map(|v| u64::from(v.cast_unsigned())));
            }
            (_, ids) => self.each(|cell| {
                push_id(ids, id(Some(cell)).ok()?);
                Some(())
            })?,
        }
        Some(())
    }

    /// The values of the step: its rows without a null.
    pub(super) fn values(&self) -> usize {
        match &self.values {
            Values::I32(t) => t.values.len(),
            Values::I64(t) => t.values.len(),
            Values::I96(t) => t.values.len(),
            Values::F32(t) => t.values.len(),
            Values::F64(t) => t.values.len(),
            Values::Bytes(t) => t.values.len(),
            Values::Fixed(t) => t.values.len(),
        }
    }

    /// Whether row `row` of the step is null.
    pub(super) fn is_null(&self, row: usize) -> bool {
        self.levels.as_ref().is_some_and(|l| l[row] == 0)
    }

    /// Value `i` of the step (nulls are not counted).
    pub(super) fn cell(&self, i: usize) -> Cell<'_> {
        match &self.values {
            Values::I32(t) if self.unsigned => {
                Cell::Unsigned(u64::from(t.values[i].cast_unsigned()))
            }
            Values::I32(t) => Cell::Int(i64::from(t.values[i])),
            Values::I64(t) if self.unsigned => Cell::Unsigned(t.values[i].cast_unsigned()),
            Values::I64(t) => Cell::Int(t.values[i]),
            Values::I96(t) => Cell::Int96(&t.values[i]),
            Values::F32(t) => Cell::Float(t.values[i]),
            Values::F64(t) => Cell::Double(t.values[i]),
            Values::Bytes(t) => Cell::Bytes(t.values[i].data()),
            Values::Fixed(t) => Cell::Bytes(t.values[i].data()),
        }
    }
}

/// An error of `parquet`'s decoders: the reader's own error when a [`PageStream`] gave
/// it, else damaged input.
fn from_decoder(e: DecodeError) -> ParquetError {
    match e {
        DecodeError::External(inner) => match inner.downcast::<ParquetError>() {
            Ok(own) => *own,
            Err(other) => ParquetError::InvalidInput(other.to_string()),
        },
        other => ParquetError::InvalidInput(other.to_string()),
    }
}
