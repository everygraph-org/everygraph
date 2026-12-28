// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pages of a column chunk (`PageHeader` in `parquet.thrift`). A [`Walk`] goes over their
//! headers once, when the table is opened, and checks every size against the chunk, the codec
//! and the column, before any value is decoded; what the largest of them take is the [`Room`]
//! of the column. A [`Cursor`] then reads the pages of a block, each decompressed into a buffer
//! of that room. A header that is read again must pass the same checks and fit that room: a
//! file rewritten under the reader is refused, not trusted.

use std::io::Read;

use everygraph_core::{ByteSource, MemorySource, index, widen};
use flate2::read::MultiGzDecoder;

use super::meta::{Chunk, Codec, Leaf, Physical};
use super::thrift::{Input, Malformed};
use super::values::{self, Hybrid};
use super::{ParquetError, invalid, unsupported};
use crate::zstd::{Frame, FrameReader, decoder_bytes, walk_frame};

/// The encodings of values and of levels (`Encoding` in `parquet.thrift`).
pub(super) const PLAIN: i32 = 0;
const PLAIN_DICTIONARY: i32 = 2;
const RLE: i32 = 3;
pub(super) const DELTA_BINARY_PACKED: i32 = 5;
pub(super) const DELTA_LENGTH_BYTE_ARRAY: i32 = 6;
pub(super) const DELTA_BYTE_ARRAY: i32 = 7;
const RLE_DICTIONARY: i32 = 8;
pub(super) const BYTE_STREAM_SPLIT: i32 = 9;

/// Whether `encoding` is that of the positions of the values in the dictionary.
pub(super) const fn indexed(encoding: i32) -> bool {
    matches!(encoding, PLAIN_DICTIONARY | RLE_DICTIONARY)
}

/// The name of the encoding `code`, one that this reader does not read for some type.
const fn encoding_name(code: i32) -> Option<&'static str> {
    Some(match code {
        PLAIN => "PLAIN",
        PLAIN_DICTIONARY => "PLAIN_DICTIONARY",
        RLE => "RLE",
        4 => "BIT_PACKED",
        DELTA_BINARY_PACKED => "DELTA_BINARY_PACKED",
        DELTA_LENGTH_BYTE_ARRAY => "DELTA_LENGTH_BYTE_ARRAY",
        DELTA_BYTE_ARRAY => "DELTA_BYTE_ARRAY",
        RLE_DICTIONARY => "RLE_DICTIONARY",
        BYTE_STREAM_SPLIT => "BYTE_STREAM_SPLIT",
        _ => return None,
    })
}

/// The kinds of page (`PageType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Data,
    DataV2,
    Dictionary,
    /// An index page or a kind added after this reader: skipped, as the format asks.
    Other,
}

/// What a page header says.
#[derive(Clone, Copy, Debug)]
struct Header {
    kind: Kind,
    /// Bytes of the header itself.
    len: usize,
    uncompressed: usize,
    compressed: usize,
    values: u32,
    encoding: i32,
    /// Data pages v1: the encoding of the definition levels.
    def_encoding: i32,
    /// Data pages v2: nulls, rows, and the bytes of the levels before the values.
    nulls: u32,
    rows: u32,
    levels: usize,
    def_levels: usize,
    /// Data pages v2: whether the values are compressed.
    values_compressed: bool,
}

impl Header {
    /// The header at the start of `bytes`, or `None` if `bytes` end inside it.
    fn parse(bytes: &[u8]) -> Result<Option<Self>, ParquetError> {
        let mut input = Input::new(bytes);
        let mut h = Header {
            kind: Kind::Other,
            len: 0,
            uncompressed: 0,
            compressed: 0,
            values: 0,
            encoding: 0,
            def_encoding: 3,
            nulls: 0,
            rows: 0,
            levels: 0,
            def_levels: 0,
            values_compressed: true,
        };
        let (mut kind, mut uncompressed, mut compressed) = (None, None, None);
        let mut body = false;
        let parsed = input.fields(|input, id, t| {
            match id {
                1 => kind = Some(input.i32(t)?),
                2 => uncompressed = Some(input.i32(t)?),
                3 => compressed = Some(input.i32(t)?),
                5 => {
                    body = true;
                    input.fields(|input, id, t| {
                        match id {
                            1 => h.values = count(input.i32(t)?)?,
                            2 => h.encoding = input.i32(t)?,
                            3 => h.def_encoding = input.i32(t)?,
                            _ => input.skip(t)?,
                        }
                        Ok::<_, Malformed>(())
                    })?;
                }
                7 => {
                    body = true;
                    input.fields(|input, id, t| {
                        match id {
                            1 => h.values = count(input.i32(t)?)?,
                            2 => h.encoding = input.i32(t)?,
                            _ => input.skip(t)?,
                        }
                        Ok::<_, Malformed>(())
                    })?;
                }
                8 => {
                    body = true;
                    let (mut def, mut rep) = (0, 0);
                    input.fields(|input, id, t| {
                        match id {
                            1 => h.values = count(input.i32(t)?)?,
                            2 => h.nulls = count(input.i32(t)?)?,
                            3 => h.rows = count(input.i32(t)?)?,
                            4 => h.encoding = input.i32(t)?,
                            5 => def = count(input.i32(t)?)?,
                            6 => rep = count(input.i32(t)?)?,
                            7 => h.values_compressed = input.bool(t)?,
                            _ => input.skip(t)?,
                        }
                        Ok::<_, Malformed>(())
                    })?;
                    h.def_levels = def as usize;
                    h.levels = (def as usize)
                        .checked_add(rep as usize)
                        .ok_or(Malformed("a page's levels are larger than the page"))?;
                }
                _ => input.skip(t)?,
            }
            Ok::<_, Malformed>(())
        });
        match parsed {
            Err(Malformed(m)) if m == super::thrift::END => return Ok(None),
            other => other?,
        }
        let size = |v: Option<i32>| {
            v.and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| invalid("a page header lacks a valid size"))
        };
        h.len = input.pos();
        h.uncompressed = size(uncompressed)?;
        h.compressed = size(compressed)?;
        h.kind = match kind {
            Some(0) => Kind::Data,
            Some(2) => Kind::Dictionary,
            Some(3) => Kind::DataV2,
            Some(_) => Kind::Other,
            None => return Err(invalid("a page header has no page type")),
        };
        if h.kind != Kind::Other && !body {
            return Err(invalid("a page header lacks the header of its kind"));
        }
        Ok(Some(h))
    }
}

fn count(v: i32) -> Result<u32, Malformed> {
    u32::try_from(v).map_err(|_| Malformed("a page header holds a negative count"))
}

/// The most bytes a zstd block makes per byte it stores: a block of 4 bytes (an RLE
/// block) holds at most 128 KiB (RFC 8878 § 3.1.1.2).
const MOST_PER_BYTE: u64 = 32 << 10;

/// The longest page header read, as Arrow C++ bounds it (`kDefaultMaxPageHeaderSize`).
const MAX_HEADER: u64 = 16 << 20;

/// The most a page of `compressed` bytes can decompress to with `codec`. Snappy's
/// densest element is a 3-byte copy of 64 bytes; DEFLATE's densest code expands 1032
/// times (zlib's technical details, "Maximum compression factor"); zstd
/// [`MOST_PER_BYTE`].
fn most_from(codec: Codec, compressed: usize) -> u64 {
    let c = widen(compressed);
    match codec {
        Codec::Uncompressed => c,
        Codec::Snappy => (c * 64).div_ceil(3),
        Codec::Gzip => c.saturating_mul(1032),
        Codec::Zstd => c.saturating_mul(MOST_PER_BYTE),
    }
}

/// What the pages of a column take at the most, whatever chunk they are of: a page that needs
/// more is of a file that changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Room {
    /// The bytes read to parse a page header ([`read_header`]).
    header: usize,
    /// A compressed page, read before it is decompressed (0 when no page is compressed: they
    /// are read where they are decoded).
    pub(super) compressed: usize,
    /// A dictionary page, decompressed, and its values.
    pub(super) dictionary: usize,
    pub(super) entries: usize,
    /// A data page, decompressed.
    pub(super) page: usize,
    /// The encodings of the data pages, a bit each ([`Room::uses`]).
    encodings: u16,
    /// The codecs of the pages, a bit each.
    codecs: u8,
}

impl Room {
    /// The room of the pages of both.
    pub(super) fn both(self, other: Self) -> Self {
        Self {
            header: self.header.max(other.header),
            compressed: self.compressed.max(other.compressed),
            dictionary: self.dictionary.max(other.dictionary),
            entries: self.entries.max(other.entries),
            page: self.page.max(other.page),
            encodings: self.encodings | other.encodings,
            codecs: self.codecs | other.codecs,
        }
    }

    /// Whether a data page is in the encoding `encoding`.
    pub(super) const fn uses(self, encoding: i32) -> bool {
        self.encodings >> encoding & 1 == 1
    }

    /// The bytes of a page and of what decompresses it.
    pub(super) fn bytes(self) -> u64 {
        let page = widen(self.page.max(self.dictionary));
        let codecs = [Codec::Snappy, Codec::Gzip, Codec::Zstd].map(|codec| {
            if self.codecs & bit(codec) == 0 {
                return 0;
            }
            match codec {
                Codec::Uncompressed | Codec::Snappy => 0,
                // zlib-rs's state and window, and the buffer of `flate2`'s reader.
                Codec::Gzip => 256 << 10,
                Codec::Zstd => decoder_bytes(page, widen(self.compressed)),
            }
        });
        let decompressor = codecs.into_iter().max().unwrap_or(0);
        [self.header, self.compressed, self.page, self.dictionary]
            .into_iter()
            .fold(decompressor, |sum, bytes| sum.saturating_add(widen(bytes)))
    }
}

const fn bit(codec: Codec) -> u8 {
    match codec {
        Codec::Uncompressed => 0,
        Codec::Snappy => 1,
        Codec::Gzip => 2,
        Codec::Zstd => 4,
    }
}

/// Reads the header at `at`, not past `end` nor longer than [`MAX_HEADER`], into
/// `buf`: a few bytes first, then twice as many until it fits. `grow` is told of each
/// new capacity of `buf` before it grows.
fn read_header<S: ByteSource>(
    source: &S,
    at: u64,
    end: u64,
    buf: &mut Vec<u8>,
    grow: &mut dyn FnMut(usize) -> Result<(), ParquetError>,
) -> Result<Header, ParquetError> {
    let left = (end - at).min(MAX_HEADER);
    let mut want = 64.min(left);
    loop {
        let n = usize::try_from(want).map_err(|_| invalid("a page header is too large"))?;
        if n > buf.capacity() {
            grow(n)?;
            buf.reserve_exact(n - buf.len());
        }
        buf.resize(n, 0);
        source.read_at(at, buf)?;
        if let Some(header) = Header::parse(buf)? {
            return Ok(header);
        }
        if want == left && left == MAX_HEADER {
            return Err(invalid("a page header is longer than 16 MiB"));
        }
        if want == left {
            return Err(invalid("a page header runs past its column chunk"));
        }
        want = (want * 2).min(left);
    }
}

/// Encodings of values that a column of `physical` type may use, apart from the
/// dictionary ones.
fn encoding_fits(encoding: i32, physical: Physical) -> bool {
    use Physical::{ByteArray, Double, Fixed, Float, Int32, Int64};
    match encoding {
        PLAIN => true,
        DELTA_BINARY_PACKED => matches!(physical, Int32 | Int64),
        DELTA_LENGTH_BYTE_ARRAY => physical == ByteArray,
        DELTA_BYTE_ARRAY => matches!(physical, ByteArray | Fixed(_)),
        BYTE_STREAM_SPLIT => matches!(physical, Int32 | Int64 | Float | Double | Fixed(_)),
        _ => false,
    }
}

/// Checks the page of `h`, whose bytes start at `body`, in `chunk` of `leaf`, before anything is
/// decoded or allocated from it: it lies inside the chunk; its declared sizes are ones that its
/// codec can produce from its bytes; a dictionary holds no more values than its bytes; a data
/// page holds at most the `left` values of the chunk, in an encoding that the column's type
/// allows, or with a dictionary, where the chunk `has` one.
fn check(
    h: &Header,
    body: u64,
    (chunk, leaf): (Chunk, Leaf),
    left: u64,
    has: bool,
) -> Result<(), ParquetError> {
    if widen(h.compressed) > chunk.end - body {
        return Err(invalid("a page runs past its column chunk"));
    }
    check_sizes(chunk.codec, h)?;
    match h.kind {
        Kind::Other => {}
        Kind::Dictionary => {
            if h.encoding != PLAIN && h.encoding != PLAIN_DICTIONARY {
                return Err(unsupported("a dictionary page not in the plain encoding"));
            }
            let least = (leaf.physical.plain_bytes())
                .ok_or_else(|| invalid("a boolean column has a dictionary"))?;
            let bytes = (h.values as usize).checked_mul(least);
            if bytes.is_none_or(|bytes| bytes > h.uncompressed) {
                return Err(invalid(
                    "a dictionary declares more values than its bytes hold",
                ));
            }
        }
        Kind::Data | Kind::DataV2 => {
            let values = u64::from(h.values);
            if values > left {
                return Err(invalid(
                    "data pages hold more values than their column chunk",
                ));
            }
            if h.kind == Kind::DataV2 && (h.nulls > h.values || h.rows != h.values) {
                return Err(invalid("a data page's counts of nulls and rows do not fit"));
            }
            if h.kind == Kind::Data && leaf.optional && h.def_encoding != RLE {
                return Err(unsupported("definition levels not in the RLE encoding"));
            }
            if indexed(h.encoding) {
                if !has {
                    return Err(invalid("a data page refers to a missing dictionary"));
                }
            } else if !encoding_fits(h.encoding, leaf.physical) {
                return Err(match encoding_name(h.encoding) {
                    Some(name) => ParquetError::Unsupported(format!(
                        "the encoding {name} for a column of type {}",
                        leaf.physical.name()
                    )),
                    None => invalid("a data page has an unknown encoding"),
                });
            }
        }
    }
    Ok(())
}

/// A data page that a [`Walk`] went past.
#[derive(Clone, Copy, Debug)]
pub(super) struct Walked {
    /// Its rows: a flat column has a value or a null in each.
    pub(super) rows: u64,
    /// Its bytes, decompressed.
    pub(super) bytes: u64,
    /// The pieces that its values may be decoded in beyond one for each step of rows.
    pub(super) pieces: u64,
}

/// The values that a column chunk writes out, and their bytes: each value of its dictionary, and
/// those of the pages that do without it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Named {
    pub(super) values: u64,
    pub(super) bytes: u64,
}

impl Named {
    /// These and `values` more, of `bytes` bytes.
    pub(super) const fn and(self, values: u64, bytes: u64) -> Self {
        Self {
            values: self.values.saturating_add(values),
            bytes: self.bytes.saturating_add(bytes),
        }
    }
}

/// A walk over the headers of the pages of a column chunk, which checks each of them.
#[derive(Debug)]
pub(super) struct Walk {
    chunk: Chunk,
    leaf: Leaf,
    /// Where the next page is, and the values from it on.
    at: u64,
    left: u64,
    /// Where the dictionary is, if it was met.
    dictionary: Option<u64>,
    /// Whether a data page was met.
    data: bool,
    header: Vec<u8>,
    room: Room,
    /// The most that a data page met costs a block that starts inside it.
    page: u64,
    /// The values of the dictionary and of the pages that do without, and their bytes.
    named: Named,
}

impl Walk {
    pub(super) fn new(chunk: Chunk, leaf: Leaf) -> Self {
        Self {
            chunk,
            leaf,
            at: chunk.start,
            left: chunk.values,
            dictionary: None,
            data: false,
            header: Vec::new(),
            room: Room::default(),
            page: 0,
            named: Named::default(),
        }
    }

    /// The room of the pages met.
    pub(super) const fn room(&self) -> Room {
        self.room
    }

    /// The most that a block which starts inside a page does again: it decompresses the
    /// dictionary and the page, and goes past the values before it.
    pub(super) fn again(&self) -> u64 {
        widen(self.room.dictionary) + self.page
    }

    /// What the pages met name.
    pub(super) const fn named(&self) -> Named {
        self.named
    }

    /// The next page as the start of a block, `skip` of whose rows are before the block.
    pub(super) fn start(&self) -> Start {
        Start {
            at: self.at,
            left: self.left,
            end: self.chunk.end,
            dictionary: self.dictionary,
            codec: self.chunk.codec,
            leaf: self.leaf,
            skip: 0,
        }
    }

    /// The dictionary page of the chunk, once it was met.
    pub(super) const fn dictionary(&self) -> Option<u64> {
        self.dictionary
    }

    /// Goes past the next data page, and those that hold no values before it; `None` after the
    /// last. `grow` is told of each new size of the buffer of a header.
    pub(super) fn next<S: ByteSource>(
        &mut self,
        source: &S,
        grow: &mut dyn FnMut(usize) -> Result<(), ParquetError>,
    ) -> Result<Option<Walked>, ParquetError> {
        while self.left > 0 {
            if self.at >= self.chunk.end {
                return Err(invalid("a column chunk ends before its values"));
            }
            let h = read_header(source, self.at, self.chunk.end, &mut self.header, grow)?;
            let body = self.at + widen(h.len);
            let has = self.dictionary.is_some();
            check(&h, body, (self.chunk, self.leaf), self.left, has)?;
            let page = self.at;
            self.at = body + widen(h.compressed);
            self.room.header = self.room.header.max(self.header.len());
            if h.kind == Kind::Other {
                continue;
            }
            self.room.codecs |= bit(self.chunk.codec);
            if self.chunk.codec != Codec::Uncompressed {
                self.room.compressed = self.room.compressed.max(h.compressed);
            }
            if h.kind == Kind::Dictionary {
                if self.data || has {
                    return Err(invalid("a dictionary page follows other pages"));
                }
                self.dictionary = Some(page);
                self.room.dictionary = h.uncompressed;
                self.room.entries = h.values as usize;
                self.named = self.named.and(h.values.into(), widen(h.uncompressed));
                continue;
            }
            self.data = true;
            self.room.encodings |= 1 << h.encoding;
            self.room.page = self.room.page.max(h.uncompressed);
            let (rows, bytes) = (u64::from(h.values), widen(h.uncompressed));
            self.left -= rows;
            // The positions in a dictionary are passed run by run, other values one by one.
            let passed = if indexed(h.encoding) {
                0
            } else {
                self.named = self.named.and(rows, bytes);
                rows
            };
            self.page = self.page.max(bytes + passed);
            if rows > 0 {
                return Ok(Some(Walked {
                    rows,
                    bytes,
                    pieces: 1 + super::column::pieces(h.encoding, rows, bytes),
                }));
            }
        }
        Ok(None)
    }
}

/// Where a block starts in a column chunk: at a page.
#[derive(Clone, Copy, Debug)]
pub(super) struct Start {
    /// The page, and the values of the chunk from it on.
    at: u64,
    left: u64,
    /// The end of the chunk.
    end: u64,
    /// The dictionary page of the chunk.
    pub(super) dictionary: Option<u64>,
    codec: Codec,
    /// The type of the column in this file.
    pub(super) leaf: Leaf,
    /// The rows of the page that come before the block.
    skip: u64,
}

impl Start {
    /// The same page, where the block starts `skip` rows later.
    pub(super) const fn after(self, skip: u64) -> Self {
        Self { skip, ..self }
    }

    /// The rows of the page that come before the block.
    pub(super) const fn skip(&self) -> u64 {
        self.skip
    }
}

/// A position among the pages of a column chunk, all of which a [`Walk`] checked.
#[derive(Debug)]
pub(super) struct Cursor {
    start: Start,
    room: Room,
    header: Vec<u8>,
    compressed: Vec<u8>,
}

/// A page decompressed.
#[derive(Clone, Copy, Debug)]
pub(super) struct PageOf {
    /// Its rows, with those that are null.
    pub(super) rows: u32,
    /// The rows that have a value.
    pub(super) present: u32,
    /// Where its definition levels are, and where its values start.
    pub(super) levels: (usize, usize),
    pub(super) values: usize,
    pub(super) encoding: i32,
}

impl Cursor {
    /// A cursor whose pages fit `room`, in a column of `leaf`, at no page yet.
    pub(super) fn new(leaf: Leaf, room: Room) -> Self {
        Self {
            start: Start {
                at: 0,
                left: 0,
                end: 0,
                dictionary: None,
                codec: Codec::Uncompressed,
                leaf,
                skip: 0,
            },
            room,
            header: Vec::new(),
            compressed: Vec::new(),
        }
    }

    /// Goes to `start`.
    pub(super) fn go_to(&mut self, start: Start) -> Result<(), ParquetError> {
        self.start = start;
        super::column::reserve(&mut self.header, self.room.header)?;
        super::column::reserve(&mut self.compressed, self.room.compressed)
    }

    /// The header of the page at `at`, which passes the checks that a [`Walk`] made and fits
    /// the room it found.
    fn read<S: ByteSource>(&mut self, source: &S, at: u64) -> Result<Header, ParquetError> {
        let Start { end, left, .. } = self.start;
        if at >= end {
            return Err(ParquetError::Changed);
        }
        let most = self.room.header;
        let changed = |e| match e {
            ParquetError::InvalidInput(_) | ParquetError::Unsupported(_) => ParquetError::Changed,
            e => e,
        };
        let mut grow = |n: usize| (n <= most).then_some(()).ok_or(ParquetError::Changed);
        let h = read_header(source, at, end, &mut self.header, &mut grow).map_err(changed)?;
        let chunk = Chunk {
            start: 0,
            end,
            codec: self.start.codec,
            values: left,
        };
        let has = self.start.dictionary.is_some();
        let body = at + widen(h.len);
        check(&h, body, (chunk, self.start.leaf), left, has).map_err(changed)?;
        let room = self.room;
        let fits = match h.kind {
            Kind::Other => true,
            Kind::Dictionary => {
                h.uncompressed <= room.dictionary && h.values as usize <= room.entries
            }
            Kind::Data | Kind::DataV2 => h.uncompressed <= room.page && room.uses(h.encoding),
        };
        let compressed = self.start.codec != Codec::Uncompressed && h.kind != Kind::Other;
        if !fits || compressed && h.compressed > room.compressed {
            return Err(ParquetError::Changed);
        }
        Ok(h)
    }

    /// Decompresses the page of `h`, whose bytes are at `body`, into `out`.
    fn load<S: ByteSource>(
        &mut self,
        source: &S,
        h: &Header,
        body: u64,
        out: &mut Vec<u8>,
    ) -> Result<(), ParquetError> {
        out.resize(h.uncompressed, 0);
        let codec = self.start.codec;
        if codec == Codec::Uncompressed {
            return Ok(source.read_at(body, out)?);
        }
        self.compressed.resize(h.compressed, 0);
        source.read_at(body, &mut self.compressed)?;
        let (levels, codec) = match h.kind {
            Kind::DataV2 if !h.values_compressed => (h.levels, Codec::Uncompressed),
            Kind::DataV2 => (h.levels, codec),
            _ => (0, codec),
        };
        let input = &self.compressed[..];
        out[..levels].copy_from_slice(&input[..levels]);
        decompress(codec, &input[levels..], &mut out[levels..])
    }

    /// Reads the dictionary page of the chunk into `out`, and gives its number of values.
    pub(super) fn dictionary<S: ByteSource>(
        &mut self,
        source: &S,
        out: &mut Vec<u8>,
    ) -> Result<usize, ParquetError> {
        let at = self.start.dictionary.ok_or(ParquetError::Changed)?;
        let h = self.read(source, at)?;
        if h.kind != Kind::Dictionary {
            return Err(ParquetError::Changed);
        }
        self.load(source, &h, at + widen(h.len), out)?;
        Ok(h.values as usize)
    }

    /// Reads the next data page into `out`, and says where its parts are.
    pub(super) fn next<S: ByteSource>(
        &mut self,
        source: &S,
        out: &mut Vec<u8>,
    ) -> Result<PageOf, ParquetError> {
        loop {
            if self.start.left == 0 {
                return Err(ParquetError::Changed);
            }
            let h = self.read(source, self.start.at)?;
            let body = self.start.at + widen(h.len);
            self.start.at = body + widen(h.compressed);
            if matches!(h.kind, Kind::Other | Kind::Dictionary) || h.values == 0 {
                continue;
            }
            self.start.left -= u64::from(h.values);
            self.load(source, &h, body, out)?;
            let (levels, values) = match h.kind {
                Kind::DataV2 => ((h.levels - h.def_levels, h.levels), h.levels),
                _ if self.start.leaf.optional => {
                    let end = rle_end(out)?;
                    ((4, end), end)
                }
                _ => ((0, 0), 0),
            };
            let present = if self.start.leaf.optional {
                values::present(out, Hybrid::new(levels.0..levels.1, 1), h.values)?
            } else {
                h.values
            };
            if h.kind == Kind::DataV2 && present != h.values - h.nulls {
                return Err(invalid("a page's levels do not match its count of nulls"));
            }
            return Ok(PageOf {
                rows: h.values,
                present,
                levels,
                values,
                encoding: h.encoding,
            });
        }
    }
}

/// A page's declared sizes against its codec: for a data page v2, the levels are never
/// compressed and come first.
fn check_sizes(codec: Codec, h: &Header) -> Result<(), ParquetError> {
    let (compressed, uncompressed, codec) = if h.kind == Kind::DataV2 {
        if h.levels > h.compressed || h.levels > h.uncompressed {
            return Err(invalid("a page's levels are larger than the page"));
        }
        let codec = if h.values_compressed {
            codec
        } else {
            Codec::Uncompressed
        };
        (h.compressed - h.levels, h.uncompressed - h.levels, codec)
    } else {
        (h.compressed, h.uncompressed, codec)
    };
    let most = most_from(codec, compressed);
    if widen(uncompressed) > most || (codec == Codec::Uncompressed && uncompressed != compressed) {
        return Err(ParquetError::InvalidInput(format!(
            "a page of {compressed} bytes declares {uncompressed} bytes of data"
        )));
    }
    Ok(())
}

/// The end of the definition levels at the start of a data page v1: a 4-byte length,
/// then that many bytes.
fn rle_end(page: &[u8]) -> Result<usize, ParquetError> {
    let len = page
        .get(..4)
        .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")) as usize)
        .ok_or_else(|| invalid("a data page ends inside its levels"))?;
    4_usize
        .checked_add(len)
        .filter(|&end| end <= page.len())
        .ok_or_else(|| invalid("a data page's levels run past the page"))
}

/// Decompresses `input` into `out`, which must come out exactly full.
fn decompress(codec: Codec, input: &[u8], out: &mut [u8]) -> Result<(), ParquetError> {
    let damaged = |what: &str| ParquetError::InvalidInput(format!("a {what} page is damaged"));
    let wrong = || invalid("a page decompresses to another size than it declares");
    match codec {
        Codec::Uncompressed => out.copy_from_slice(input),
        Codec::Snappy => {
            if snap::raw::decompress_len(input).map_err(|_| damaged("Snappy"))? != out.len() {
                return Err(wrong());
            }
            let n = snap::raw::Decoder::new()
                .decompress(input, out)
                .map_err(|_| damaged("Snappy"))?;
            if n != out.len() {
                return Err(wrong());
            }
        }
        Codec::Gzip => full(&mut MultiGzDecoder::new(input), out, || damaged("gzip"))?,
        Codec::Zstd => {
            let source = MemorySource::new(input);
            let (mut at, mut filled) = (0_u64, 0_usize);
            while at < source.len() {
                let frame = match walk_frame(&source, at, u64::MAX).map_err(|_| damaged("zstd"))? {
                    Frame::Skippable(end) => {
                        at = end;
                        continue;
                    }
                    Frame::Data(frame) => frame,
                    Frame::Larger => unreachable!("no frame is larger than u64::MAX"),
                };
                let blocks = &input[index(frame.blocks.start)..index(frame.blocks.end)];
                let out = &mut out[filled..];
                let mut content = FrameReader::new(blocks, &frame, widen(out.len()))
                    .map_err(|_| damaged("zstd"))?;
                filled += fill(&mut content, out, || damaged("zstd"))?;
                at = frame.blocks.end;
            }
            if filled != out.len() {
                return Err(wrong());
            }
        }
    }
    Ok(())
}

/// Reads all of `reader` into `out`, which it must fill exactly.
fn full(
    reader: &mut dyn Read,
    out: &mut [u8],
    damaged: impl Fn() -> ParquetError,
) -> Result<(), ParquetError> {
    if fill(reader, out, &damaged)? != out.len() {
        return Err(invalid(
            "a page decompresses to another size than it declares",
        ));
    }
    Ok(())
}

/// Reads `reader` into `out` up to its end, and returns the bytes read; refuses more
/// bytes than `out` holds.
fn fill(
    reader: &mut dyn Read,
    out: &mut [u8],
    damaged: impl Fn() -> ParquetError,
) -> Result<usize, ParquetError> {
    let mut n = 0;
    loop {
        if n == out.len() {
            let mut more = [0_u8];
            return match reader.read(&mut more) {
                Ok(0) => Ok(n),
                Ok(_) => Err(invalid(
                    "a page decompresses to another size than it declares",
                )),
                Err(_) => Err(damaged()),
            };
        }
        match reader.read(&mut out[n..]) {
            Ok(0) => return Ok(n),
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(damaged()),
        }
    }
}
