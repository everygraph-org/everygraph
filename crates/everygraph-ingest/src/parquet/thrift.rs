// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Thrift compact protocol, as Parquet's footer and page headers use it
//! (`thrift-compact-protocol.md` of Apache Thrift). Only reading, from [`Bytes`], and nothing
//! is allocated here: a length that the input declares is checked against the bytes left
//! before anything uses it, and every step consumes at least one byte, so the work is
//! linear in the input.

use everygraph_core::{leb128, widen};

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

/// The error of a read past the end of the bytes.
const END: Malformed = Malformed("the data ends inside a structure");

/// Why bytes are not valid Thrift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Malformed(pub(super) &'static str);

pub(super) type Result<T, E = Malformed> = std::result::Result<T, E>;

/// Bytes that are read in their order.
pub(super) trait Bytes {
    type Error: From<Malformed>;

    fn left(&self) -> u64;

    /// The next byte.
    fn byte(&mut self) -> Result<u8, Self::Error>;

    /// Goes past `n` bytes.
    fn pass(&mut self, n: u64) -> Result<(), Self::Error>;
}

/// Those that are held in memory.
impl Bytes for &[u8] {
    type Error = Malformed;

    fn left(&self) -> u64 {
        widen(self.len())
    }

    fn byte(&mut self) -> Result<u8> {
        self.split_off_first().copied().ok_or(END)
    }

    fn pass(&mut self, n: u64) -> Result<()> {
        let n = usize::try_from(n).map_err(|_| END)?;
        self.split_off(..n).map(drop).ok_or(END)
    }
}

/// Thrift read from bytes.
#[derive(Clone, Debug)]
pub(super) struct Input<B> {
    bytes: B,
    depth: u32,
}

impl<'a> Input<&'a [u8]> {
    pub(super) fn binary(&mut self, ty: u8) -> Result<&'a [u8]> {
        expect(ty, ty::BINARY)?;
        let n = self.length()?;
        self.bytes.split_off(..n).ok_or(END)
    }
}

impl<B: Bytes> Input<B> {
    pub(super) const fn new(bytes: B) -> Self {
        Self { bytes, depth: 0 }
    }

    /// The bytes that were not read.
    pub(super) const fn rest(&self) -> &B {
        &self.bytes
    }

    /// An unsigned LEB128 varint of at most 64 bits.
    fn varint(&mut self) -> Result<u64, B::Error> {
        let mut bytes = [0; leb128::MAX_BYTES];
        for byte in &mut bytes {
            *byte = self.bytes.byte()?;
            if *byte < 0x80 {
                break;
            }
        }
        let read = leb128::read(&bytes, &mut 0);
        Ok(read.map_err(|_| Malformed("a varint does not fit in 64 bits"))?)
    }

    fn zigzag(&mut self) -> Result<i64, B::Error> {
        let v = self.varint()?;
        #[expect(clippy::cast_possible_wrap, reason = "zigzag decoding")]
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    fn length(&mut self) -> Result<usize, B::Error> {
        let n = self.varint()?;
        let n = usize::try_from(n).ok();
        Ok(n.filter(|&n| widen(n) <= self.bytes.left()).ok_or(END)?)
    }

    /// The fields of a structure, in order: calls `f` with each field's id and type, and
    /// `f` reads the value (or skips it with [`skip`](Self::skip)).
    pub(super) fn fields<E: From<B::Error>>(
        &mut self,
        mut f: impl FnMut(&mut Self, i16, u8) -> Result<(), E>,
    ) -> Result<(), E> {
        self.enter()?;
        let mut last = 0_i16;
        loop {
            let header = self.bytes.byte()?;
            let ty = header & 0x0f;
            if ty == 0 {
                break;
            }
            let delta = header >> 4;
            let id = if delta == 0 {
                i16::try_from(self.zigzag()?).ok()
            } else {
                last.checked_add(i16::from(delta))
            };
            let id = id.ok_or_else(|| B::Error::from(Malformed("a field id is too large")))?;
            last = id;
            f(self, id, ty)?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn enter(&mut self) -> Result<(), B::Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Malformed("structures are nested too deeply").into());
        }
        Ok(())
    }

    /// The element type and the length of a list or a set; each element takes at least
    /// a byte, so the length is at most the bytes left.
    pub(super) fn list(&mut self, ty: u8) -> Result<(u8, usize), B::Error> {
        expect(ty, ty::LIST).or_else(|_| expect(ty, ty::SET))?;
        let header = self.bytes.byte()?;
        let len = match header >> 4 {
            15 => self.length()?,
            n => usize::from(n),
        };
        if widen(len) > self.bytes.left() {
            return Err(END.into());
        }
        Ok((header & 0x0f, len))
    }

    /// The elements of a list, each read by `f`.
    pub(super) fn elements<E: From<B::Error>>(
        &mut self,
        ty: u8,
        mut f: impl FnMut(&mut Self, u8) -> Result<(), E>,
    ) -> Result<(), E> {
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

    pub(super) fn i32(&mut self, ty: u8) -> Result<i32, B::Error> {
        expect(ty, ty::I32).or_else(|_| expect(ty, ty::I16))?;
        let value = i32::try_from(self.zigzag()?);
        Ok(value.map_err(|_| Malformed("an i32 field is out of range"))?)
    }

    pub(super) fn i64(&mut self, ty: u8) -> Result<i64, B::Error> {
        expect(ty, ty::I64).or_else(|_| expect(ty, ty::I32))?;
        self.zigzag()
    }

    /// Consumes a value of type `ty` without looking at it.
    pub(super) fn skip(&mut self, ty: u8) -> Result<(), B::Error> {
        match ty {
            ty::TRUE | ty::FALSE => Ok(()),
            ty::BYTE => self.bytes.pass(1),
            ty::I16 | ty::I32 | ty::I64 => self.varint().map(drop),
            ty::DOUBLE => self.bytes.pass(8),
            ty::BINARY => {
                let n = self.varint()?;
                self.bytes.pass(n)
            }
            ty::UUID => self.bytes.pass(16),
            ty::LIST | ty::SET => self.elements(ty, Input::skip_element),
            ty::MAP => {
                let len = self.length()?;
                if len == 0 {
                    return Ok(());
                }
                let types = self.bytes.byte()?;
                self.enter()?;
                for _ in 0..len {
                    self.skip_element(types >> 4)?;
                    self.skip_element(types & 0x0f)?;
                }
                self.depth -= 1;
                Ok(())
            }
            ty::STRUCT => self.fields(|input, _, ty| input.skip(ty)),
            _ => Err(Malformed("a field has an unknown type").into()),
        }
    }

    /// A value inside a list or a map, where a boolean takes a byte.
    fn skip_element(&mut self, ty: u8) -> Result<(), B::Error> {
        match ty {
            ty::TRUE | ty::FALSE => self.bytes.pass(1),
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
        let mut input = Input::new(&[0xff; 11][..]);
        assert!(input.varint().is_err());
        let mut input =
            Input::new(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01][..]);
        assert_eq!(input.varint(), Ok(1 << 63));
        // A list of 2^31 elements in 6 bytes, and a binary of 100 bytes in 2.
        let mut input = Input::new(&[0xf5, 0x80, 0x80, 0x80, 0x80, 0x08][..]);
        assert!(input.list(ty::LIST).is_err());
        let mut input = Input::new(&[100, 1][..]);
        assert!(input.binary(ty::BINARY).is_err());
    }

    #[test]
    fn nesting_is_bounded() {
        // A structure whose first field is a structure, 100 deep.
        let deep: Vec<u8> = std::iter::repeat_n(0x1c, 100).chain([0; 100]).collect();
        assert!(Input::new(&deep[..]).skip(ty::STRUCT).is_err());
        let shallow: Vec<u8> = std::iter::repeat_n(0x1c, 10).chain([0; 11]).collect();
        let mut input = Input::new(&shallow[..]);
        assert_eq!(input.skip(ty::STRUCT), Ok(()));
        assert_eq!(input.rest().left(), 0);
    }
}
