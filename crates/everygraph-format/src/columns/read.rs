// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading a column section against its layout (`docs/spec/eg-columns.md` § 7).

use std::ops::Range;

use everygraph_core::ByteSource;
use everygraph_core::le::array;

use super::arrow::{Frame, Framing};
use super::{BatchLayout, ColumnError, ColumnLayout, ColumnType};
use crate::container::layout::small;

/// Bytes compared at a time.
const CHUNK: usize = 1 << 16;

/// A column section checked against its layout: its Arrow framing is exactly the one
/// the layout implies, so the values lie where [`ColumnLayout::batches`] says, for
/// Everygraph and for any Arrow reader alike.
///
/// Opening reads every byte of the section that is not a buffer (the schema, each
/// batch's metadata page, the padding, the footer): about 4 KiB per batch. The values
/// are then read through [`source`](Self::source), zero-copy when the source is in
/// memory or mapped.
#[derive(Debug)]
pub struct ColumnReader<'a, S> {
    layout: &'a ColumnLayout,
    source: S,
}

impl<'a, S: ByteSource> ColumnReader<'a, S> {
    /// Checks `source`, the column section, against `layout`.
    ///
    /// # Errors
    ///
    /// [`ColumnError::Invalid`] when the section's length or any byte outside its
    /// buffers differs from what the layout implies; [`ColumnError::Read`] when the
    /// source fails.
    pub fn open(layout: &'a ColumnLayout, source: S) -> Result<Self, ColumnError> {
        if source.len() != layout.column_len() {
            return Err(ColumnError::Invalid(
                "the column's length is not the one its layout implies",
            ));
        }
        let shape = layout.shape();
        let (mut plan, head) = Framing::new(shape.clone());
        expect(&source, 0, &head)?;
        if shape.dictionary.is_some() {
            check_frame(&source, &plan.dictionary())?;
        }
        for (i, batch) in (0..).zip(layout.batches()) {
            check_frame(&source, &plan.batch(shape.batch_len(i), batch.null_count))?;
        }
        expect(&source, plan.position(), &plan.tail())?;
        Ok(Self { layout, source })
    }

    /// The layout.
    #[must_use]
    pub(crate) fn layout(&self) -> &'a ColumnLayout {
        self.layout
    }

    /// The column section.
    #[must_use]
    pub fn source(&self) -> &S {
        &self.source
    }

    /// The string of dictionary code `code`, read into `buf`. A `buf` too small for it
    /// is replaced, not grown, so that the old block and the new are not held at once.
    ///
    /// # Errors
    ///
    /// [`ColumnError::Input`] for a column that is not dictionary-encoded;
    /// [`ColumnError::Invalid`] for a code past the dictionary, offsets out of order or
    /// past the strings, or bytes that are not UTF-8; [`ColumnError::Read`].
    pub fn dictionary_entry<'b>(
        &self,
        code: u64,
        buf: &'b mut Vec<u8>,
    ) -> Result<&'b str, ColumnError> {
        let range = self.dictionary_range(code)?;
        let len = usize::try_from(range.end - range.start).unwrap_or(0);
        if buf.capacity() < len {
            *buf = Vec::new();
            buf.reserve_exact(len);
        }
        buf.clear();
        buf.resize(len, 0);
        self.source.read_at(range.start, buf)?;
        std::str::from_utf8(buf).map_err(|_| NOT_UTF8)
    }

    /// The bytes of the column section that hold the string of dictionary code `code`.
    ///
    /// # Errors
    ///
    /// As [`dictionary_entry`](Self::dictionary_entry), but for the UTF-8 check.
    pub(crate) fn dictionary_range(&self, code: u64) -> Result<Range<u64>, ColumnError> {
        let d = self
            .layout
            .dictionary()
            .ok_or(ColumnError::Input("not a dictionary-encoded column"))?;
        if code >= d.values {
            return Err(ColumnError::Invalid("a code past the dictionary"));
        }
        let mut pair = [0u8; 8];
        self.source.read_at(d.offsets.start + 4 * code, &mut pair)?;
        let start = i32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]);
        let end = i32::from_le_bytes([pair[4], pair[5], pair[6], pair[7]]);
        let (Ok(start), Ok(end)) = (u64::try_from(start), u64::try_from(end)) else {
            return Err(ColumnError::Invalid("a negative dictionary offset"));
        };
        if start > end || end > d.data.end - d.data.start {
            return Err(ColumnError::Invalid(
                "dictionary offsets out of order or past the strings",
            ));
        }
        Ok(d.data.start + start..d.data.start + end)
    }
}

/// The error of a dictionary string that is not UTF-8.
pub(crate) const NOT_UTF8: ColumnError =
    ColumnError::Invalid("a dictionary string that is not UTF-8");

fn check_frame<S: ByteSource>(source: &S, frame: &Frame) -> Result<(), ColumnError> {
    expect(source, frame.at, &frame.metadata)?;
    let mut at = frame.at + frame.metadata.len() as u64;
    for b in frame.buffers.iter().filter(|b| !b.is_empty()) {
        zeros(source, at, b.start)?;
        at = b.end;
    }
    zeros(source, at, frame.end)
}

fn expect<S: ByteSource>(source: &S, mut at: u64, bytes: &[u8]) -> Result<(), ColumnError> {
    let mut got = vec![0; CHUNK.min(bytes.len())];
    for piece in bytes.chunks(CHUNK) {
        let got = &mut got[..piece.len()];
        source.read_at(at, got)?;
        if got != piece {
            return Err(ColumnError::Invalid(
                "the Arrow framing is not the one the layout implies",
            ));
        }
        at += piece.len() as u64;
    }
    Ok(())
}

fn zeros<S: ByteSource>(source: &S, mut at: u64, end: u64) -> Result<(), ColumnError> {
    let mut buf = vec![0u8; CHUNK.min(usize::try_from(end - at).unwrap_or(CHUNK))];
    while at < end {
        let n = buf.len().min(usize::try_from(end - at).unwrap_or(CHUNK));
        source.read_at(at, &mut buf[..n])?;
        if buf[..n].iter().any(|&b| b != 0) {
            return Err(ColumnError::Invalid(
                "padding in a column section is not zero",
            ));
        }
        at += n as u64;
    }
    Ok(())
}

/// A type of fixed width that the values of a column of [`Fixed::TYPE`] are read as.
pub trait Fixed: Copy {
    /// The column type whose values are of this type.
    const TYPE: ColumnType;
    /// The value of its little-endian bytes.
    fn from_le(bytes: &[u8]) -> Self;
}

macro_rules! fixed {
    ($($t:ty => $ty:ident),* $(,)?) => {
        $(impl Fixed for $t {
            const TYPE: ColumnType = ColumnType::$ty;
            fn from_le(bytes: &[u8]) -> Self {
                <$t>::from_le_bytes(array(bytes, 0))
            }
        })*
    };
}

fixed!(u32 => UInt32, u64 => UInt64, i64 => Int64, f32 => Float32, f64 => Float64);

impl<S: ByteSource> ColumnReader<'_, S> {
    /// Reads rows `first..first + out.len()` into `out`. A null row reads as zero, the
    /// value it stores (§ 3.3). A time reads as the `i64` that it is.
    ///
    /// # Errors
    ///
    /// [`ColumnError::Input`] when `T` is not the column's type or the rows pass its
    /// last; [`ColumnError::Read`].
    pub fn read<T: Fixed>(&self, first: u64, out: &mut [T]) -> Result<(), ColumnError> {
        let time =
            T::TYPE == ColumnType::Int64 && matches!(self.layout.ty(), ColumnType::Timestamp(_));
        if T::TYPE != self.layout.ty() && !time {
            return Err(ColumnError::Input(
                "values of another type than the column's",
            ));
        }
        let width = self.layout.ty().width();
        let mut buf = vec![0u8; CHUNK.min(out.len() * small(width))];
        let per = CHUNK / small(width);
        self.each(first, out.len(), |batch, at, done, rows| {
            for (k, piece) in out[done..done + rows].chunks_mut(per).enumerate() {
                let bytes = &mut buf[..piece.len() * small(width)];
                let row = at + (k * per) as u64;
                self.source
                    .read_at(batch.values.start + row * width, bytes)?;
                for (v, b) in piece.iter_mut().zip(bytes.chunks_exact(small(width))) {
                    *v = T::from_le(b);
                }
            }
            Ok(())
        })
    }

    /// Reads whether rows `first..first + out.len()` hold a value (are not null).
    ///
    /// # Errors
    ///
    /// [`ColumnError::Input`] when the rows pass the column's last;
    /// [`ColumnError::Read`].
    pub fn read_valid(&self, first: u64, out: &mut [bool]) -> Result<(), ColumnError> {
        self.each(first, out.len(), |batch, at, done, rows| {
            let out = &mut out[done..done + rows];
            if batch.null_count == 0 {
                out.fill(true);
                return Ok(());
            }
            self.bits(batch.validity.start, at, out)
        })
    }

    /// Reads rows `first..first + out.len()` of a `bool` column. A null row reads as
    /// `false`.
    ///
    /// # Errors
    ///
    /// [`ColumnError::Input`] for a column of another type or rows past its last;
    /// [`ColumnError::Read`].
    pub fn read_bools(&self, first: u64, out: &mut [bool]) -> Result<(), ColumnError> {
        if self.layout.ty() != ColumnType::Bool {
            return Err(ColumnError::Input(
                "values of another type than the column's",
            ));
        }
        self.each(first, out.len(), |batch, at, done, rows| {
            self.bits(batch.values.start, at, &mut out[done..done + rows])
        })
    }

    /// Bits `at..at + out.len()` of the bitmap that starts at `start`.
    fn bits(&self, start: u64, at: u64, out: &mut [bool]) -> Result<(), ColumnError> {
        let mut buf = vec![0u8; CHUNK];
        // A piece that starts inside a byte spans one byte more than its bits.
        let per = (CHUNK as u64 - 1) * 8;
        for (k, piece) in out.chunks_mut(small(per)).enumerate() {
            let bit = at + k as u64 * per;
            let (byte, shift) = (bit / 8, bit % 8);
            let bytes = &mut buf[..small((shift + piece.len() as u64).div_ceil(8))];
            self.source.read_at(start + byte, bytes)?;
            for (i, v) in (shift..).zip(piece.iter_mut()) {
                *v = bytes[small(i / 8)] >> (i % 8) & 1 == 1;
            }
        }
        Ok(())
    }

    /// Calls `f(batch, first row in it, rows done, rows)` for each batch that holds
    /// some of rows `first..first + len`, in order.
    fn each(
        &self,
        first: u64,
        len: usize,
        mut f: impl FnMut(&BatchLayout, u64, usize, usize) -> Result<(), ColumnError>,
    ) -> Result<(), ColumnError> {
        let end = first
            .checked_add(len as u64)
            .filter(|&end| end <= self.layout.rows())
            .ok_or(ColumnError::Input("rows past the column's last"))?;
        let per = self.layout.batch_rows();
        let mut row = first;
        let mut done = 0;
        while row < end {
            let batch = &self.layout.batches()[small(row / per)];
            let at = row % per;
            let rows = small((per - at).min(end - row));
            f(batch, at, done, rows)?;
            done += rows;
            row += rows as u64;
        }
        Ok(())
    }
}
