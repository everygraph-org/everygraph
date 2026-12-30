// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The section table, the second-level tables and their chunked arrays (§ 5.1, § 5.2,
//! § 5.4): how an array is found and typed. What the arrays of a map are is in
//! [`arrays`](super::arrays).

use std::ops::{Range, RangeInclusive};

use flate2::Crc;

use everygraph_core::{le, usize_of};

use super::pmtiles::Span;
use super::wide::Wide;
use super::write::MapInfo;
use super::{
    EgmapError, MAX_DECODED_BYTES, MIN_CHUNK_BYTES, VERSION, check_version, invalid, malformed,
};

const MAGIC: &[u8; 8] = b"EGMAPTBL";
pub(super) const TABLE_HEADER: usize = 48;
/// Where the table has the checksum of the head.
const CHECKSUM: Range<usize> = 44..48;
pub(super) const ENTRY: usize = 64;
pub(super) const NAME: usize = 32;
/// The families whose arrays are listed in a second-level table (§ 5.4).
pub(super) const FAMILIES: [&str; 4] = ["attributes", "layers", "measures", "time"];
/// The most entries of a second-level table, which is one chunk.
pub(crate) const TABLE_ENTRIES: u32 = 16_384;

/// The bytes that a chunk decodes to, but the last, which may hold fewer (§ 5.1).
pub(super) const CHUNK_BYTES: RangeInclusive<usize> = MIN_CHUNK_BYTES..=MAX_DECODED_BYTES;

/// The type of the values of an array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Element {
    /// `u8`.
    U8 = 1,
    /// `u16`, little-endian, as every wider one.
    U16 = 2,
    /// `u32`.
    U32 = 3,
    /// `u64`.
    U64 = 4,
    /// IEEE 754 binary32; finite, and never −0.0.
    F32 = 5,
    /// `i32`.
    I32 = 6,
    /// `i64`.
    I64 = 7,
    /// IEEE 754 binary64; finite, and never −0.0.
    F64 = 8,
    /// Entries of a second-level table (§ 5.4), which the reader and the writer keep to
    /// themselves.
    Table = 9,
    /// A decimal's integer of at most 38 digits, in two's complement.
    I128 = 10,
    /// A decimal's integer of at most 76 digits, in two's complement of 32 bytes.
    I256 = 11,
}

impl Element {
    /// Bytes per value.
    #[must_use]
    pub const fn width(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 | Self::F32 | Self::I32 => 4,
            Self::U64 | Self::I64 | Self::F64 => 8,
            Self::I128 => 16,
            Self::I256 => 32,
            Self::Table => ENTRY,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::U8,
            2 => Self::U16,
            3 => Self::U32,
            4 => Self::U64,
            5 => Self::F32,
            6 => Self::I32,
            7 => Self::I64,
            8 => Self::F64,
            9 => Self::Table,
            10 => Self::I128,
            11 => Self::I256,
            _ => return None,
        })
    }

    pub(crate) const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// The type of the sum of a region's values of this type in a layer (§ 5.6).
    pub(crate) const fn sum(self) -> Self {
        match self {
            Self::F32 | Self::F64 => Self::F64,
            Self::I128 | Self::I256 => Self::I256,
            _ => Self::I128,
        }
    }

    /// The integer that `bytes` start with, for an integer or decimal type.
    pub(crate) fn integer(self, bytes: &[u8]) -> Wide {
        let bytes = &bytes[..self.width()];
        match self {
            Self::U8 | Self::U16 | Self::U32 | Self::U64 => Wide::unsigned(bytes),
            _ => Wide::signed(bytes),
        }
    }

    /// The number that `bytes` start with, when this is a type of floats.
    pub(crate) fn float(self, bytes: &[u8]) -> Option<f64> {
        match self {
            Self::F32 => Some(f32::from_le_bytes(le::array(bytes, 0)).into()),
            Self::F64 => Some(f64::from_le_bytes(le::array(bytes, 0))),
            _ => None,
        }
    }

    /// Whether the value in `a` is above that in `b`.
    pub(crate) fn above(self, a: &[u8], b: &[u8]) -> bool {
        match (self.float(a), self.float(b)) {
            (Some(a), Some(b)) => a > b,
            _ => self.integer(a).above(self.integer(b)),
        }
    }

    /// Why `bytes`, whole values of this type, hold one that § 1 forbids, if one does: a
    /// float that is not finite or is −0.0, or a decimal of too many digits.
    pub(crate) fn refuses(self, bytes: &[u8]) -> Option<&'static str> {
        let mut values = bytes.chunks_exact(self.width());
        let bad = match self {
            Self::F32 => values.any(|c| {
                let v = f32::from_le_bytes(le::array(c, 0));
                !v.is_finite() || v.to_bits() == (-0.0_f32).to_bits()
            }),
            Self::F64 => values.any(|c| {
                let v = f64::from_le_bytes(le::array(c, 0));
                !v.is_finite() || v.to_bits() == (-0.0_f64).to_bits()
            }),
            Self::I128 | Self::I256 => {
                let limit = Wide::ten_to(if self == Self::I128 { 38 } else { 76 });
                values.any(|c| !Wide::signed(c).within(limit))
            }
            _ => false,
        };
        bad.then_some(match self {
            Self::F32 | Self::F64 => "a float that is a NaN, an infinity or −0.0",
            _ => "a decimal of more digits than its type holds",
        })
    }
}

/// Values given to [`MapWriter::write_values`](super::MapWriter::write_values).
#[derive(Clone, Copy, Debug)]
pub enum Values<'a> {
    /// `u8` values.
    U8(&'a [u8]),
    /// `u16` values.
    U16(&'a [u16]),
    /// `u32` values.
    U32(&'a [u32]),
    /// `u64` values.
    U64(&'a [u64]),
    /// `f32` values.
    F32(&'a [f32]),
    /// `i32` values.
    I32(&'a [i32]),
    /// `i64` values.
    I64(&'a [i64]),
    /// `f64` values.
    F64(&'a [f64]),
    /// Decimals of 16 bytes.
    I128(&'a [i128]),
    /// Decimals of 32 bytes, each little-endian in two's complement.
    I256(&'a [[u8; 32]]),
    /// The little-endian bytes of whole values of a type.
    Raw(Element, &'a [u8]),
}

/// Runs `$body` with `$v` bound to the slice of `$values`, whatever its type, and `$raw` with
/// `$bytes` bound to their bytes where that is what they are.
macro_rules! each {
    ($values:expr, $v:ident => $body:expr, $bytes:ident => $raw:expr) => {
        match $values {
            Values::Raw(_, $bytes) => $raw,
            Values::U8($v) => $body,
            Values::U16($v) => $body,
            Values::U32($v) => $body,
            Values::U64($v) => $body,
            Values::F32($v) => $body,
            Values::I32($v) => $body,
            Values::I64($v) => $body,
            Values::F64($v) => $body,
            Values::I128($v) => $body,
            Values::I256($v) => $body,
        }
    };
}

/// Puts the little-endian bytes of a value in `out`, which is as long.
trait Bytes: Copy {
    fn put(self, out: &mut [u8]);
}

macro_rules! bytes {
    ($($t:ty: $element:ident),*) => {$(
        impl Bytes for $t {
            fn put(self, out: &mut [u8]) {
                out.copy_from_slice(&self.to_le_bytes());
            }
        }

        impl<'a> From<&'a [$t]> for Values<'a> {
            fn from(values: &'a [$t]) -> Self {
                Self::$element(values)
            }
        }
    )*};
}

bytes!(u8: U8, u16: U16, u32: U32, u64: U64, f32: F32, i32: I32, i64: I64, f64: F64, i128: I128);

impl Bytes for [u8; 32] {
    fn put(self, out: &mut [u8]) {
        out.copy_from_slice(&self);
    }
}

impl Values<'_> {
    /// Their element type.
    #[must_use]
    pub const fn element(&self) -> Element {
        match self {
            Self::U8(_) => Element::U8,
            Self::U16(_) => Element::U16,
            Self::U32(_) => Element::U32,
            Self::U64(_) => Element::U64,
            Self::F32(_) => Element::F32,
            Self::I32(_) => Element::I32,
            Self::I64(_) => Element::I64,
            Self::F64(_) => Element::F64,
            Self::I128(_) => Element::I128,
            Self::I256(_) => Element::I256,
            Self::Raw(element, _) => *element,
        }
    }

    /// How many there are.
    pub(super) const fn len(&self) -> usize {
        each!(self, v => v.len(), bytes => bytes.len() / self.element().width())
    }

    /// Puts the little-endian bytes of values `range` in `out`, which is as long.
    pub(super) fn put(&self, range: Range<usize>, out: &mut [u8]) -> Result<(), EgmapError> {
        let width = self.element().width();
        each!(
            self,
            v => {
                let cells = out.chunks_exact_mut(width);
                v[range].iter().zip(cells).for_each(|(x, cell)| x.put(cell));
            },
            bytes => out.copy_from_slice(&bytes[range.start * width..range.end * width])
        );
        self.element().refuses(out).map_or(Ok(()), |what| {
            Err(invalid(format!("an array holds {what}")))
        })
    }
}

/// One array of the section table or of a second-level table (§ 5.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Its name.
    pub name: String,
    /// The type of its values.
    pub element: Element,
    /// Values per chunk; the last chunk may hold fewer.
    pub chunk: u32,
    /// Values in all.
    pub count: u64,
    /// Where it starts in the file.
    pub offset: u64,
    /// Its length in bytes: the chunks, then the chunk index.
    pub len: u64,
}

impl Section {
    /// The number of chunks.
    #[must_use]
    pub fn chunks(&self) -> u64 {
        self.count.div_ceil(u64::from(self.chunk))
    }

    /// The values held by chunk `i`.
    #[must_use]
    pub(crate) fn values_of(&self, i: u64) -> Range<u64> {
        let start = i.saturating_mul(u64::from(self.chunk)).min(self.count);
        start..start.saturating_add(u64::from(self.chunk)).min(self.count)
    }

    /// Where the chunk index starts, relative to the section.
    pub(super) fn index_start(&self) -> Option<u64> {
        self.chunks()
            .checked_add(1)?
            .checked_mul(8)
            .and_then(|i| self.len.checked_sub(i))
    }

    /// Its bytes in the file.
    pub(super) fn span(&self) -> Span {
        Span {
            offset: self.offset,
            len: self.len,
        }
    }

    /// The span of the chunk whose index entries are `start` and `end`, relative to the
    /// section.
    pub(super) fn chunk_span(&self, start: u64, end: u64) -> Result<Range<u64>, EgmapError> {
        let index = self.index_start().unwrap_or(0);
        if start >= end || end > index {
            return Err(malformed(format!(
                "section {}: the chunk index does not increase within the section",
                self.name
            )));
        }
        Ok(start..end)
    }

    /// The decoded length chunk `i` must have.
    pub(super) fn chunk_bytes(&self, i: u64) -> usize {
        let r = self.values_of(i);
        usize::try_from(r.end - r.start).unwrap_or(usize::MAX) * self.element.width()
    }
}

/// Whether `name` may name a section: 1 to 32 bytes of `a`–`z`, `0`–`9`, `.`, `_`, `-`.
pub(super) fn valid_name(name: &str) -> bool {
    (1..=NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// The family whose second-level table lists the array `name`, if one does (§ 5.4).
pub(super) fn family(name: &str) -> Option<&'static str> {
    let (first, _) = name.split_once('.')?;
    FAMILIES.into_iter().find(|&f| f == first)
}

/// The bytes of the entries of `sections`, which are in name order.
pub(super) fn encode_entries<'a>(sections: impl IntoIterator<Item = &'a Section>) -> Vec<u8> {
    let mut out = Vec::new();
    for s in sections {
        let mut name = [0_u8; NAME];
        name[..s.name.len()].copy_from_slice(s.name.as_bytes());
        out.extend_from_slice(&name);
        out.extend_from_slice(&[s.element as u8, 0, 0, 0]);
        out.extend_from_slice(&s.chunk.to_le_bytes());
        for v in [s.count, s.offset, s.len] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// The section table, before its [`seal`].
pub(super) fn encode_table(info: &MapInfo, sections: &[Section]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    for v in VERSION {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(
        &u32::try_from(sections.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for v in [info.nodes, info.regions, info.edges] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&info.summary.to_le_bytes());
    out.extend_from_slice(&[0; CHECKSUM.end - CHECKSUM.start]);
    out.extend_from_slice(&encode_entries(sections));
    out
}

/// The checksum of `head`, which ends with the section table that is `at` this place in it:
/// the CRC-32 of gzip, with the bytes of the checksum itself as zeros (§ 5.1).
fn checksum(head: &[u8], at: usize) -> u32 {
    let mut crc = Crc::new();
    crc.update(&head[..at + CHECKSUM.start]);
    crc.update(&[0; CHECKSUM.end - CHECKSUM.start]);
    crc.update(&head[at + CHECKSUM.end..]);
    crc.sum()
}

/// Writes the checksum into `head`, which ends with the section table `at` this place in it.
pub(super) fn seal(head: &mut [u8], at: usize) {
    let sum = checksum(head, at).to_le_bytes();
    head[at..][CHECKSUM].copy_from_slice(&sum);
}

/// Refuses a map of another version (§ 8), then one whose header, root directory or section
/// table is not as it was written: before any other rule, which another version may not have,
/// and which a damaged map may break or not. The table is `at` this place in `head`; a file
/// without one is no map of any version, which the other checks say.
pub(super) fn check_head(head: &[u8], at: usize) -> Result<(), EgmapError> {
    let table = head.get(at..).unwrap_or_default();
    if table.len() < 12 || &table[..8] != MAGIC {
        return Ok(());
    }
    check_version([le::u16_at(table, 8), le::u16_at(table, 10)])?;
    let len = table_len(table)?;
    if checksum(&head[..at + len], at) != le::u32_at(table, CHECKSUM.start) {
        return Err(malformed(
            "the checksum of the header, the root directory and the section table is wrong",
        ));
    }
    Ok(())
}

/// The byte length of the section table that starts `head`, all of which `head` holds.
pub(super) fn table_len(head: &[u8]) -> Result<usize, EgmapError> {
    if !head.starts_with(MAGIC) {
        return Err(EgmapError::Foreign(
            "a PMTiles archive without a map section table",
        ));
    }
    let entries = head.get(12..16).map(|n| usize_of(le::u32_at(n, 0)));
    entries
        .and_then(|n| n.checked_mul(ENTRY)?.checked_add(TABLE_HEADER))
        .filter(|&len| len <= head.len())
        .ok_or_else(|| malformed("the section table does not end within the first 16 KiB"))
}

/// The arrays of a table: those of known element types, and the name and the bytes of
/// each one skipped for an element type that this version does not know (§ 5.1).
#[derive(Debug, Default)]
pub(super) struct Listed {
    pub sections: Vec<Section>,
    pub skipped: Vec<(String, Span)>,
}

/// Parses the section table, given exactly its bytes, and checks it against a file of
/// `file_len` bytes (§ 5.1).
pub(super) fn parse_table(bytes: &[u8], file_len: u64) -> Result<(MapInfo, Listed), EgmapError> {
    let info = MapInfo {
        nodes: le::u64_at(bytes, 16),
        regions: le::u64_at(bytes, 24),
        edges: le::u64_at(bytes, 32),
        summary: le::u32_at(bytes, 40),
    };
    if info.regions == 0 {
        return Err(malformed("the section table counts no region"));
    }
    if let Some(what) = info.too_many() {
        return Err(malformed(what));
    }
    Ok((info, parse_entries(&bytes[TABLE_HEADER..], file_len, None)?))
}

/// Parses the entries of the section table, or of the second-level table of `within`:
/// names that increase, arrays inside the file, and each family in its own table (§ 5.4).
pub(super) fn parse_entries(
    bytes: &[u8],
    file_len: u64,
    within: Option<&str>,
) -> Result<Listed, EgmapError> {
    let mut listed = Listed::default();
    let mut last = "";
    for e in bytes.chunks_exact(ENTRY) {
        let raw = &e[..NAME];
        let used = raw.iter().position(|&b| b == 0).unwrap_or(NAME);
        let name = std::str::from_utf8(&raw[..used])
            .ok()
            .filter(|n| valid_name(n) && raw[used..].iter().all(|&b| b == 0))
            .ok_or_else(|| malformed("a section name is not valid"))?;
        if last >= name {
            return Err(malformed("section names are not in increasing order"));
        }
        last = name;
        let span = Span {
            offset: le::u64_at(e, 48),
            len: le::u64_at(e, 56),
        };
        let bad = |what: &str| Err(malformed(format!("section {name}: {what}")));
        if e[33..36] != [0; 3] {
            return bad("its reserved bytes are not zero");
        }
        let end = span.offset.checked_add(span.len);
        if end.is_none_or(|end| end > file_len) {
            return bad("it lies outside the file");
        }
        let element = Element::from_code(e[32]);
        let table = element == Some(Element::Table);
        if family(name) != within
            || (within.is_some() && table)
            || (within.is_none() && FAMILIES.contains(&name) && !table)
        {
            return bad("the arrays of a family are in its second-level table");
        }
        let Some(element) = element.filter(|_| !table || FAMILIES.contains(&name)) else {
            listed.skipped.push((name.to_owned(), span));
            continue;
        };
        let s = Section {
            name: name.to_owned(),
            element,
            chunk: le::u32_at(e, 36),
            count: le::u64_at(e, 40),
            offset: span.offset,
            len: span.len,
        };
        let chunk_bytes = usize_of(s.chunk).checked_mul(element.width());
        if chunk_bytes.is_none_or(|b| !CHUNK_BYTES.contains(&b)) {
            return bad("a chunk does not decode to 1 KiB to 1 MiB");
        }
        if s.index_start().is_none() {
            return bad("it is shorter than its chunk index");
        }
        listed.sections.push(s);
    }
    Ok(listed)
}

pub(super) fn index_bytes(offsets: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    for o in offsets {
        out.extend_from_slice(&o.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table that ends with its version says it, and one that ends before is no table.
    #[test]
    fn the_version_is_read_as_soon_as_it_is_there() {
        let table = [&MAGIC[..], &u16::MAX.to_le_bytes(), &[0; 2]].concat();
        let found = check_head(&table, 0);
        assert!(matches!(found, Err(EgmapError::OtherVersion(_))));
        assert!(check_head(&table[..11], 0).is_ok());
    }
}
