// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Thrift compact protocol, as Parquet's footer and page headers use it
//! (`thrift-compact-protocol.md` of Apache Thrift). Only reading, from bytes held in
//! memory, and nothing is allocated here: a length that the input declares is checked
//! against the bytes left before anything uses it, and every step consumes at least one
//! byte, so the work is linear in the input.

use everygraph_core::leb128::{self, Leb128Error};

/// Type ids of the compact protocol.
pub(super) mod ty {
    pub(crate) const TRUE: u8 = 1;
    pub(crate) const FALSE: u8 = 2;
    pub(crate) const BYTE: u8 = 3;
    pub(crate) const I16: u8 = 4;
    pub(crate) const I32: u8 = 5;
    pub(crate) const I64: u8 = 6;
    pub(crate) const DOUBLE: u8 = 7;
    pub(crate) const BINARY: u8 = 8;
    pub(crate) const LIST: u8 = 9;
    pub(crate) const SET: u8 = 10;
    pub(crate) const MAP: u8 = 11;
    pub(crate) const STRUCT: u8 = 12;
    pub(crate) const UUID: u8 = 13;
}

/// Structures nested deeper than this are refused: the depth Apache Thrift's own
/// readers allow by default (`DEFAULT_RECURSION_DEPTH`), and a bound on the stack.
const MAX_DEPTH: u32 = 64;

/// The error of a read past the end of the bytes: in a page header read in pieces, more
/// bytes are needed.
pub(super) const END: &str = "the data ends inside a structure";

/// Why bytes are not valid Thrift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Malformed(pub(super) &'static str);

pub(super) type Result<T> = std::result::Result<T, Malformed>;

/// A position in bytes of Thrift.
#[derive(Clone, Debug)]
pub(super) struct Input<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: u32,
}

impl<'a> Input<'a> {
    pub(super) const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            depth: 0,
        }
    }

    /// Bytes consumed.
    pub(super) const fn pos(&self) -> usize {
        self.pos
    }

    pub(super) const fn left(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn byte(&mut self) -> Result<u8> {
        let b = *self.bytes.get(self.pos).ok_or(Malformed(END))?;
        self.pos += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.left() {
            return Err(Malformed(END));
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    /// An unsigned LEB128 varint of at most 64 bits.
    fn varint(&mut self) -> Result<u64> {
        leb128::read(self.bytes, &mut self.pos).map_err(|e| match e {
            Leb128Error::End => Malformed(END),
            Leb128Error::TooLarge => Malformed("a varint does not fit in 64 bits"),
        })
    }

    fn zigzag(&mut self) -> Result<i64> {
        let v = self.varint()?;
        #[expect(clippy::cast_possible_wrap, reason = "zigzag decoding")]
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    fn length(&mut self) -> Result<usize> {
        let n = self.varint()?;
        usize::try_from(n)
            .ok()
            .filter(|&n| n <= self.left())
            .ok_or(Malformed(END))
    }

    /// The fields of a structure, in order: calls `f` with each field's id and type, and
    /// `f` reads the value (or skips it with [`skip`](Self::skip)).
    pub(super) fn fields<E: From<Malformed>>(
        &mut self,
        mut f: impl FnMut(&mut Self, i16, u8) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        self.enter()?;
        let mut last = 0_i16;
        loop {
            let header = self.byte()?;
            let ty = header & 0x0f;
            if ty == 0 {
                break;
            }
            let delta = header >> 4;
            let id = if delta == 0 {
                i16::try_from(self.zigzag()?).map_err(|_| Malformed("a field id is too large"))?
            } else {
                last.checked_add(i16::from(delta))
                    .ok_or(Malformed("a field id is too large"))?
            };
            last = id;
            f(self, id, ty)?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Malformed("structures are nested too deeply"));
        }
        Ok(())
    }

    /// The element type and the length of a list or a set; each element takes at least
    /// a byte, so the length is at most the bytes left.
    pub(super) fn list(&mut self, ty: u8) -> Result<(u8, usize)> {
        expect(ty, ty::LIST).or_else(|_| expect(ty, ty::SET))?;
        let header = self.byte()?;
        let len = match header >> 4 {
            15 => self.length()?,
            n => usize::from(n),
        };
        if len > self.left() {
            return Err(Malformed(END));
        }
        Ok((header & 0x0f, len))
    }

    /// The elements of a list, each read by `f`.
    pub(super) fn elements<E: From<Malformed>>(
        &mut self,
        ty: u8,
        mut f: impl FnMut(&mut Self, u8) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let (elem, len) = self.list(ty)?;
        self.enter()?;
        for _ in 0..len {
            f(self, elem)?;
        }
        self.depth -= 1;
        Ok(())
    }

    pub(super) fn bool(&mut self, ty: u8) -> Result<bool> {
        match ty {
            ty::TRUE => Ok(true),
            ty::FALSE => Ok(false),
            _ => Err(Malformed("a field has an unexpected type")),
        }
    }

    pub(super) fn i32(&mut self, ty: u8) -> Result<i32> {
        expect(ty, ty::I32).or_else(|_| expect(ty, ty::I16))?;
        i32::try_from(self.zigzag()?).map_err(|_| Malformed("an i32 field is out of range"))
    }

    pub(super) fn i64(&mut self, ty: u8) -> Result<i64> {
        expect(ty, ty::I64).or_else(|_| expect(ty, ty::I32))?;
        self.zigzag()
    }

    pub(super) fn binary(&mut self, ty: u8) -> Result<&'a [u8]> {
        expect(ty, ty::BINARY)?;
        let n = self.length()?;
        self.take(n)
    }

    /// Consumes a value of type `ty` without looking at it.
    pub(super) fn skip(&mut self, ty: u8) -> Result<()> {
        match ty {
            ty::TRUE | ty::FALSE => Ok(()),
            ty::BYTE => self.byte().map(drop),
            ty::I16 | ty::I32 | ty::I64 => self.varint().map(drop),
            ty::DOUBLE => self.take(8).map(drop),
            ty::BINARY => self.binary(ty).map(drop),
            ty::UUID => self.take(16).map(drop),
            ty::LIST | ty::SET => self.elements(ty, Input::skip_element),
            ty::MAP => {
                let len = self.length()?;
                if len == 0 {
                    return Ok(());
                }
                let types = self.byte()?;
                self.enter()?;
                for _ in 0..len {
                    self.skip_element(types >> 4)?;
                    self.skip_element(types & 0x0f)?;
                }
                self.depth -= 1;
                Ok(())
            }
            ty::STRUCT => self.fields(|input, _, ty| input.skip(ty)),
            _ => Err(Malformed("a field has an unknown type")),
        }
    }

    /// A value inside a list or a map, where a boolean takes a byte.
    fn skip_element(&mut self, ty: u8) -> Result<()> {
        match ty {
            ty::TRUE | ty::FALSE => self.byte().map(drop),
            _ => self.skip(ty),
        }
    }
}

fn expect(ty: u8, want: u8) -> Result<()> {
    if ty == want {
        Ok(())
    } else {
        Err(Malformed("a field has an unexpected type"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_and_lengths_are_bounded() {
        let mut input = Input::new(&[0xff; 11]);
        assert!(input.varint().is_err());
        let mut input = Input::new(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);
        assert_eq!(input.varint(), Ok(1 << 63));
        // A list of 2^31 elements in 6 bytes, and a binary of 100 bytes in 2.
        let mut input = Input::new(&[0xf5, 0x80, 0x80, 0x80, 0x80, 0x08]);
        assert!(input.list(ty::LIST).is_err());
        let mut input = Input::new(&[100, 1]);
        assert!(input.binary(ty::BINARY).is_err());
    }

    #[test]
    fn nesting_is_bounded() {
        // A structure whose first field is a structure, 100 deep.
        let deep: Vec<u8> = std::iter::repeat_n(0x1c, 100).chain([0; 100]).collect();
        assert!(Input::new(&deep).skip(ty::STRUCT).is_err());
        let shallow: Vec<u8> = std::iter::repeat_n(0x1c, 10).chain([0; 11]).collect();
        let mut input = Input::new(&shallow);
        assert_eq!(input.skip(ty::STRUCT), Ok(()));
        assert_eq!(input.pos(), shallow.len());
    }
}
