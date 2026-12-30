// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A column of a graph file in memory or mapped, read at any row: of the pairs, of the nodes or
//! of a result.

use std::num::NonZeroUsize;

use everygraph_core::{ByteSource, index, le, par, widen};
use everygraph_format::columns::{ColumnLayout, ColumnType, SectionNames};
use everygraph_format::container::{Container, ContainerError};

use super::{BuildError, invalid};
use crate::egmap::names::cut_from;
use crate::egmap::sums::split;

/// Rows of a column that a task reads.
const ROWS: NonZeroUsize = NonZeroUsize::new(1 << 16).expect("not zero");

/// Why a column that the metadata has to name cannot be in a map (`eg-container.md` § 6).
pub(super) const NO_DIGEST: &str =
    "has no digest since it was written again: a map names it by that";

/// How the bytes of a value are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    Unsigned,
    Signed,
    Float,
}

impl Form {
    /// That of a type of numbers.
    pub(super) fn of(ty: ColumnType) -> Option<Self> {
        match ty {
            ColumnType::UInt8 | ColumnType::UInt16 | ColumnType::UInt32 | ColumnType::UInt64 => {
                Some(Self::Unsigned)
            }
            ColumnType::Int8
            | ColumnType::Int16
            | ColumnType::Int32
            | ColumnType::Int64
            | ColumnType::Decimal128 { .. }
            | ColumnType::Decimal256 { .. } => Some(Self::Signed),
            ColumnType::Float32 | ColumnType::Float64 => Some(Self::Float),
            _ => None,
        }
    }
}

/// The values of a column of floats that are not 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Floats {
    /// The least and the largest of their exponents, as [`split`] gives them; 0 without one.
    pub(super) exponents: (u32, u32),
    pub(super) nan: bool,
    pub(super) infinite: bool,
}

/// A column of `rows` rows.
#[derive(Debug)]
pub(super) struct Column<'f> {
    name: String,
    layout: ColumnLayout,
    bytes: &'f [u8],
    /// `None` for a type that is no number.
    form: Option<Form>,
}

impl<'f> Column<'f> {
    /// That of the sections `names`, with a row for each of the `rows` things that `of` names.
    pub(super) fn open<S: ByteSource>(
        file: &'f Container<S>,
        names: &SectionNames,
        (of, rows): (&str, u64),
    ) -> Result<Self, BuildError> {
        let name = names.column.split_once("/arrow/");
        let name = name.map_or(&names.column[..], |name| name.1);
        let bytes = |section: &str| {
            in_memory(file, section)?.ok_or_else(|| invalid(format!("{of} have no column {name}")))
        };
        let layout = ColumnLayout::parse(bytes(&names.layout)?)
            .map_err(|e| invalid(format!("the column {name}: {e}")))?;
        let bytes = bytes(&names.column)?;
        if layout.rows() != rows {
            return Err(invalid(format!(
                "the column {name} has {} rows, and {of} are {rows}",
                layout.rows()
            )));
        }
        if layout.column_len() != widen(bytes.len()) {
            return Err(invalid(format!(
                "the column {name} is of another length than its layout says"
            )));
        }
        let form = Form::of(layout.ty());
        let column = Self {
            name: name.to_owned(),
            layout,
            bytes,
            form,
        };
        // Nothing else compares the two (`eg-columns.md` § 7), and each says which rows have one.
        for (i, batch) in (0..).zip(column.layout.batches()) {
            let rows = column
                .layout
                .batch_rows()
                .min(rows - i * column.layout.batch_rows());
            if batch.null_count > 0
                && column.ones(batch.validity.start, rows) + batch.null_count != rows
            {
                return Err(invalid(format!(
                    "the column {name} is damaged: it says that {} of its rows have no value, and \
                     its bits say another number",
                    batch.null_count
                )));
            }
        }
        Ok(column)
    }

    /// How many of the `len` bits from byte `start` on are set.
    fn ones(&self, start: u64, len: u64) -> u64 {
        let whole = &self.bytes[index(start)..index(start + len / 8)];
        let whole: u64 = whole.iter().map(|byte| u64::from(byte.count_ones())).sum();
        let rest = (len / 8 * 8..len).filter(|&at| self.bit(start, at));
        whole + widen(rest.count())
    }

    /// The column by its name, for a message: what is wrong with it is `what`.
    pub(super) fn wrong(&self, what: &str) -> BuildError {
        invalid(format!("the column {} {what}", self.name))
    }

    pub(super) fn rows(&self) -> usize {
        index(self.layout.rows())
    }

    pub(super) fn ty(&self) -> ColumnType {
        self.layout.ty()
    }

    pub(super) fn form(&self) -> Option<Form> {
        self.form
    }

    /// Whether a row has no value.
    pub(super) fn has_nulls(&self) -> bool {
        self.layout.batches().iter().any(|b| b.null_count > 0)
    }

    /// Whether row `row` has a value.
    pub(super) fn is_valid(&self, row: u64) -> bool {
        let per = self.layout.batch_rows();
        let batch = &self.layout.batches()[index(row / per)];
        batch.null_count == 0 || self.bit(batch.validity.start, row % per)
    }

    /// Bit `at` of the bits that start at byte `start`.
    fn bit(&self, start: u64, at: u64) -> bool {
        self.bytes[index(start + at / 8)] >> (at % 8) & 1 == 1
    }

    /// The bytes of row `row`: 0 without a value, whatever is stored there.
    fn raw(&self, row: u64) -> &'f [u8] {
        let per = self.layout.batch_rows();
        let batch = &self.layout.batches()[index(row / per)];
        let width = index(self.ty().width());
        if batch.null_count > 0 && !self.bit(batch.validity.start, row % per) {
            return &[0; 32][..width];
        }
        let at = index(batch.values.start) + index(row % per) * width;
        &self.bytes[at..][..width]
    }

    /// The number of row `row`, 0 without one, with its sign in the bytes after those of its type.
    pub(super) fn number(&self, row: u64) -> [u8; 32] {
        let raw = self.raw(row);
        let negative = self.form == Some(Form::Signed) && raw.last().is_some_and(|&b| b >= 0x80);
        let mut all = [if negative { 0xFF } else { 0 }; 32];
        all[..raw.len()].copy_from_slice(raw);
        all
    }

    /// The number of row `row` of a column of floats.
    pub(super) fn float(&self, row: u64) -> f64 {
        match self.raw(row) {
            raw if raw.len() == 4 => f32::from_le_bytes(le::array(raw, 0)).into(),
            raw => f64::from_le_bytes(le::array(raw, 0)),
        }
    }

    /// The kind of row `row` of a column of text or booleans, as a number that
    /// [`text`](Self::text) takes; `None` without a value.
    pub(super) fn kind(&self, row: u64) -> Option<u32> {
        if !self.is_valid(row) {
            return None;
        }
        Some(if self.ty() == ColumnType::Bool {
            let per = self.layout.batch_rows();
            let batch = &self.layout.batches()[index(row / per)];
            self.bit(batch.values.start, row % per).into()
        } else {
            let mut code = [0; 4];
            let raw = self.raw(row);
            code[..raw.len()].copy_from_slice(raw);
            u32::from_le_bytes(code)
        })
    }

    /// The text of the kind `kind`; `None`, and nothing of it is read, where it has more than
    /// `most` bytes.
    pub(super) fn text_within(
        &self,
        kind: u32,
        most: usize,
    ) -> Result<Option<&'f str>, BuildError> {
        let text = self.text(kind)?;
        if text.len() > most {
            return Ok(None);
        }
        let text = std::str::from_utf8(text);
        text.map(Some).map_err(|_| self.without_text())
    }

    /// Whether the kind `kind` has another text than the empty one, of which nothing is read.
    pub(super) fn has_text(&self, kind: u32) -> Result<bool, BuildError> {
        Ok(!self.text(kind)?.is_empty())
    }

    /// The text of the kind `kind` as a name of at most `most` bytes ([`cut_from`]).
    pub(super) fn name(&self, kind: u32, most: usize) -> Result<String, BuildError> {
        cut_from(self.text(kind)?, most).ok_or_else(|| self.without_text())
    }

    fn without_text(&self) -> BuildError {
        self.wrong("is damaged: its dictionary has not a text for each code")
    }

    /// The bytes of the text of the kind `kind`.
    fn text(&self, kind: u32) -> Result<&'f [u8], BuildError> {
        if self.ty() == ColumnType::Bool {
            return Ok(if kind == 0 { b"false" } else { b"true" });
        }
        let broken = || self.without_text();
        let dictionary = self.layout.dictionary();
        let dictionary = dictionary.filter(|d| u64::from(kind) < d.values);
        let dictionary = dictionary.ok_or_else(broken)?;
        let at = |i: u64| {
            let at = index(dictionary.offsets.start + 4 * i);
            le::u32_at(self.bytes, at).into()
        };
        let (from, to): (u64, u64) = (at(kind.into()), at(u64::from(kind) + 1));
        let data = &self.bytes[index(dictionary.data.start)..index(dictionary.data.end)];
        let text = usize::try_from(from).ok().zip(usize::try_from(to).ok());
        text.and_then(|(from, to)| data.get(from..to))
            .ok_or_else(broken)
    }

    /// What a pass over a column of floats finds. A null row is 0.
    pub(super) fn floats(&self) -> Floats {
        let none = Floats {
            exponents: (u32::MAX, 0),
            nan: false,
            infinite: false,
        };
        let join = |a: Floats, b: Floats| Floats {
            exponents: (
                a.exponents.0.min(b.exponents.0),
                a.exponents.1.max(b.exponents.1),
            ),
            nan: a.nan || b.nan,
            infinite: a.infinite || b.infinite,
        };
        let parts = par::map_ranges(self.rows(), ROWS, |rows| {
            let each = rows.map(|row| {
                let x = self.float(widen(row));
                let exponent = split(x).1;
                Floats {
                    exponents: if x == 0.0 || !x.is_finite() {
                        none.exponents
                    } else {
                        (exponent, exponent)
                    },
                    nan: x.is_nan(),
                    infinite: x.is_infinite(),
                }
            });
            each.fold(none, join)
        });
        let mut all = parts.into_iter().fold(none, join);
        all.exponents.0 = all.exponents.0.min(all.exponents.1);
        all
    }
}

/// The section `name` of a file in memory, checked; `None` when the file has none.
pub(super) fn in_memory<'f, S: ByteSource>(
    file: &'f Container<S>,
    name: &str,
) -> Result<Option<&'f [u8]>, BuildError> {
    let Some(section) = file.find(name).map_err(ContainerError::from)? else {
        return Ok(None);
    };
    let bytes = section.in_memory().map_err(ContainerError::from)?;
    let missing = || {
        invalid(format!(
            "the section {name} of the graph file is not in memory"
        ))
    };
    bytes.map(Some).ok_or_else(missing)
}
