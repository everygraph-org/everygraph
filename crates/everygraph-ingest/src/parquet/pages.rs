// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pages of a column chunk (`PageHeader` in `parquet.thrift`): their headers are
//! walked once, before any value is decoded, to check every size against the chunk,
//! the codec and the column ([`walk`]); then [`PageStream`] hands the pages, each
//! decompressed into a buffer of exactly its declared size, to `parquet`'s decoders.
//! A header read again to decode its page must fit what the walk found: a file
//! rewritten under the reader is refused, not trusted.

use std::io::Read;
use std::sync::Arc;

use bytes::Bytes;
use everygraph_core::{
    ByteSource, Memory, MemoryKind, MemorySource, Pages, Reservation, index, widen,
};
use flate2::read::MultiGzDecoder;
use parquet::basic::Encoding;
use parquet::column::page::{Page, PageMetadata, PageReader};
use parquet::errors::ParquetError as DecodeError;
use ruzstd::decoding::StreamingDecoder;

use super::check::{self, Checked};
use super::meta::{Chunk, Codec, Leaf, Physical};
use super::thrift::{Input, Malformed};
use super::{ParquetError, invalid, unsupported};
use crate::ids::{self, Buf};
use crate::text::{Frame, check_checksum, walk_frame};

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
/// block) holds at most 128 KiB (RFC 8878 § 3.1.1.2). It is also the most work a page
/// may ask per byte it stores: values, and bytes copied for `DELTA_BYTE_ARRAY`.
pub(super) const MOST_PER_BYTE: u64 = 32 << 10;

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

/// The value encodings a chunk's data pages may use, as `parquet` keeps a decoder per
/// encoding, each holding the last page it decoded (`ColumnValueDecoderImpl`):
/// dictionary indices, `PLAIN`, `DELTA_BINARY_PACKED`, `DELTA_LENGTH_BYTE_ARRAY`,
/// `DELTA_BYTE_ARRAY`, `BYTE_STREAM_SPLIT`.
pub(super) const ENCODINGS: usize = 6;
pub(super) const INDICES: usize = 0;
pub(super) const PLAIN_VALUES: usize = 1;
pub(super) const BINARY_PACKED: usize = 2;
pub(super) const LENGTH_BYTE_ARRAY: usize = 3;
pub(super) const BYTE_ARRAY: usize = 4;
pub(super) const STREAM_SPLIT: usize = 5;

/// The position of `encoding` among [`ENCODINGS`].
const fn by_encoding(encoding: i32) -> Option<usize> {
    Some(match encoding {
        PLAIN_DICTIONARY | RLE_DICTIONARY => INDICES,
        0 => PLAIN_VALUES,
        5 => BINARY_PACKED,
        6 => LENGTH_BYTE_ARRAY,
        7 => BYTE_ARRAY,
        9 => STREAM_SPLIT,
        _ => return None,
    })
}

/// What the walk over a chunk's pages found: the most each step of decoding holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ChunkPlan {
    /// The most bytes read to parse a page header ([`read_header`]).
    pub(super) header: usize,
    /// The largest compressed page, read before it is decompressed (0 when the chunk is
    /// not compressed: its pages are read where they are decoded).
    pub(super) compressed: usize,
    /// The dictionary page, decompressed, and its number of values.
    pub(super) dictionary: usize,
    pub(super) dictionary_values: usize,
    /// Per value encoding ([`ENCODINGS`]): the largest data page, decompressed, and the
    /// most values of a data page; 0 for an encoding the chunk does not use.
    pub(super) pages: [usize; ENCODINGS],
    pub(super) values: [usize; ENCODINGS],
}

impl ChunkPlan {
    /// The largest data page, decompressed.
    pub(super) fn page(&self) -> usize {
        self.pages.into_iter().max().unwrap_or(0)
    }

    /// The most values of a data page.
    pub(super) fn page_values(&self) -> usize {
        self.values.into_iter().max().unwrap_or(0)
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
        0 => true,
        5 => matches!(physical, Int32 | Int64),
        6 => physical == ByteArray,
        7 => matches!(physical, ByteArray | Fixed(_)),
        9 => matches!(physical, Int32 | Int64 | Float | Double | Fixed(_)),
        _ => false,
    }
}

const PLAIN_DICTIONARY: i32 = 2;
const RLE: i32 = 3;
const RLE_DICTIONARY: i32 = 8;

/// Walks the pages of `chunk` of `leaf` and checks, before anything is decoded or
/// allocated from them: each page lies inside the chunk; its declared sizes are ones
/// its codec can produce from its bytes; a dictionary comes first, alone, and holds no
/// more values than its bytes; data pages hold the chunk's values exactly, at most
/// [`MOST_PER_BYTE`] per byte they store, in encodings the column's type allows. `grow`
/// sees each new size of the header buffer.
pub(super) fn walk<S: ByteSource>(
    source: &S,
    chunk: Chunk,
    leaf: Leaf,
    grow: &mut dyn FnMut(usize) -> Result<(), ParquetError>,
) -> Result<ChunkPlan, ParquetError> {
    let mut plan = ChunkPlan::default();
    let mut buf = Vec::new();
    let (mut at, mut left) = (chunk.start, chunk.values);
    let mut data = false;
    while left > 0 {
        if at >= chunk.end {
            return Err(invalid("a column chunk ends before its values"));
        }
        let h = read_header(source, at, chunk.end, &mut buf, grow)?;
        let body = at + widen(h.len);
        if widen(h.compressed) > chunk.end - body {
            return Err(invalid("a page runs past its column chunk"));
        }
        check_sizes(chunk.codec, &h)?;
        plan.header = plan.header.max(buf.len());
        if chunk.codec != Codec::Uncompressed {
            plan.compressed = plan.compressed.max(h.compressed);
        }
        match h.kind {
            Kind::Dictionary => {
                if data || plan.dictionary_values > 0 || plan.dictionary > 0 {
                    return Err(invalid("a dictionary page follows other pages"));
                }
                if h.encoding != 0 && h.encoding != PLAIN_DICTIONARY {
                    return Err(unsupported("a dictionary page not in the plain encoding"));
                }
                let least = leaf
                    .physical
                    .plain_bytes()
                    .ok_or_else(|| invalid("a boolean column has a dictionary"))?;
                let values = h.values as usize;
                if values.checked_mul(least).is_none_or(|b| b > h.uncompressed) {
                    return Err(invalid(
                        "a dictionary declares more values than its bytes hold",
                    ));
                }
                // An empty dictionary still counts as one, for the checks above.
                plan.dictionary = h.uncompressed.max(1);
                plan.dictionary_values = values;
            }
            Kind::Data | Kind::DataV2 => {
                data = true;
                let values = u64::from(h.values);
                if values > left {
                    return Err(invalid(
                        "data pages hold more values than their column chunk",
                    ));
                }
                left -= values;
                if values > MOST_PER_BYTE * widen(h.len + h.compressed) {
                    return Err(invalid(
                        "a data page declares more values than its bytes allow",
                    ));
                }
                if h.kind == Kind::DataV2 && (h.nulls > h.values || h.rows != h.values) {
                    return Err(invalid("a data page's counts of nulls and rows do not fit"));
                }
                if h.kind == Kind::Data && leaf.optional && h.def_encoding != RLE {
                    return Err(unsupported("definition levels not in the RLE encoding"));
                }
                match h.encoding {
                    PLAIN_DICTIONARY | RLE_DICTIONARY if plan.dictionary == 0 => {
                        return Err(invalid("a data page refers to a missing dictionary"));
                    }
                    PLAIN_DICTIONARY | RLE_DICTIONARY => {}
                    e if encoding_fits(e, leaf.physical) => {}
                    e => {
                        return Err(match encoding_of(e) {
                            Some(e) => ParquetError::Unsupported(format!(
                                "the encoding {e} for a column of type {}",
                                leaf.physical.name()
                            )),
                            None => invalid("a data page has an unknown encoding"),
                        });
                    }
                }
                let e = by_encoding(h.encoding).expect("an encoding checked above");
                plan.pages[e] = plan.pages[e].max(h.uncompressed);
                plan.values[e] = plan.values[e].max(h.values as usize);
            }
            Kind::Other => {}
        }
        at = body + widen(h.compressed);
    }
    Ok(plan)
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

fn changed() -> ParquetError {
    invalid("a page header changed while the file was read")
}

/// A position among the pages of a column chunk whose headers [`walk`] checked.
struct Cursor<S> {
    source: Arc<S>,
    end: u64,
    at: u64,
    /// Data values after the position.
    left: u64,
    codec: Codec,
    plan: ChunkPlan,
    /// Room for the most bytes a header needs ([`ChunkPlan::header`]).
    header: Vec<u8>,
}

impl<S: ByteSource> Cursor<S> {
    fn new(source: Arc<S>, chunk: Chunk, plan: &ChunkPlan) -> Self {
        let mut header = Vec::new();
        header.reserve_exact(plan.header);
        Self {
            source,
            end: chunk.end,
            at: chunk.start,
            left: chunk.values,
            codec: chunk.codec,
            plan: *plan,
            header,
        }
    }

    /// The header of the next page that is not skipped, without moving past it. It
    /// must fit what [`walk`] found of the chunk's pages.
    fn peek(&mut self) -> Result<Option<Header>, ParquetError> {
        loop {
            if self.left == 0 {
                return Ok(None);
            }
            if self.at >= self.end {
                return Err(changed());
            }
            let cap = self.header.capacity();
            let h = read_header(
                &*self.source,
                self.at,
                self.end,
                &mut self.header,
                &mut |n| if n > cap { Err(changed()) } else { Ok(()) },
            )?;
            let p = &self.plan;
            let walked = match h.kind {
                Kind::Dictionary => {
                    h.uncompressed <= p.dictionary && h.values as usize == p.dictionary_values
                }
                Kind::Data | Kind::DataV2 => {
                    by_encoding(h.encoding).is_some_and(|e| {
                        h.uncompressed <= p.pages[e] && h.values as usize <= p.values[e]
                    }) && u64::from(h.values) <= self.left
                }
                Kind::Other => true,
            };
            if !walked
                || (self.codec != Codec::Uncompressed && h.compressed > p.compressed)
                || widen(h.len + h.compressed) > self.end - self.at
            {
                return Err(changed());
            }
            check_sizes(self.codec, &h)?;
            if h.kind != Kind::Other {
                return Ok(Some(h));
            }
            self.at += widen(h.len + h.compressed);
        }
    }

    /// Moves past the page of `h`, the one [`peek`](Self::peek) returned.
    fn advance(&mut self, h: &Header) {
        self.at += widen(h.len + h.compressed);
        if h.kind != Kind::Dictionary {
            self.left -= u64::from(h.values);
        }
    }
}

/// The rows of each data page of a column chunk, in order: a flat column has a value or
/// a null per row.
pub(super) struct PageRows<S>(Cursor<S>);

impl<S: ByteSource> PageRows<S> {
    pub(super) fn new(source: Arc<S>, chunk: Chunk, plan: &ChunkPlan) -> Self {
        Self(Cursor::new(source, chunk, plan))
    }

    /// The rows of the next data page that has some, or `None` after the last.
    pub(super) fn next(&mut self) -> Result<Option<u64>, ParquetError> {
        while let Some(h) = self.0.peek()? {
            self.0.advance(&h);
            if h.kind != Kind::Dictionary && h.values > 0 {
                return Ok(Some(u64::from(h.values)));
            }
        }
        Ok(None)
    }
}

/// The pages of one column chunk, as `parquet`'s column reader asks for them. Every
/// header was checked by [`walk`]; every buffer fits the [`ChunkPlan`] it found, which
/// the caller reserved.
pub(super) struct PageStream<S> {
    cursor: Cursor<S>,
    codec: Codec,
    leaf: Leaf,
    pages: Pages,
    compressed: Buf<u8>,
    /// Values in the chunk's dictionary, once its page is read.
    dictionary: u32,
    /// What `parquet` allocates for the current page beyond the plan
    /// ([`PageStream::expansion`]): a step holds the values of one page.
    expanded: Reservation,
    /// The bytes of the bit widths that the decoder of `DELTA_BINARY_PACKED` keeps from
    /// page to page.
    widths: u64,
}

impl<S: ByteSource> PageStream<S> {
    pub(super) fn new(
        source: Arc<S>,
        chunk: Chunk,
        leaf: Leaf,
        plan: &ChunkPlan,
        memory: &Memory,
    ) -> Result<Self, ParquetError> {
        let pages = memory.pages();
        Ok(Self {
            cursor: Cursor::new(source, chunk, plan),
            codec: chunk.codec,
            leaf,
            pages,
            compressed: buffer(pages, plan.compressed)?,
            dictionary: 0,
            expanded: Reservation::empty(memory, "parquet decoded strings", MemoryKind::Anonymous),
            widths: 0,
        })
    }

    /// The next page that is not skipped, decompressed.
    fn load(&mut self) -> Result<Option<(Header, Buf<u8>)>, ParquetError> {
        let Some(h) = self.cursor.peek()? else {
            return Ok(None);
        };
        let body = self.cursor.at + widen(h.len);
        self.cursor.advance(&h);
        let mut out = buffer(self.pages, h.uncompressed)?;
        out.resize(h.uncompressed, 0);
        let codec = self.codec;
        let source = &*self.cursor.source;
        if codec == Codec::Uncompressed {
            source.read_at(body, &mut out)?;
        } else {
            self.compressed.resize(h.compressed, 0);
            source.read_at(body, &mut self.compressed)?;
            let input = &self.compressed[..];
            let (levels, codec) = match h.kind {
                Kind::DataV2 if !h.values_compressed => (h.levels, Codec::Uncompressed),
                Kind::DataV2 => (h.levels, codec),
                _ => (0, codec),
            };
            out[..levels].copy_from_slice(&input[..levels]);
            decompress(codec, &input[levels..], &mut out[levels..])?;
        }
        Ok(Some((h, out)))
    }

    /// The values present in the data page `h` of bytes `page`, checked against its
    /// levels, and where they start.
    fn present(&self, h: &Header, page: &[u8]) -> Result<(u32, usize), ParquetError> {
        let (levels, start) = match h.kind {
            Kind::DataV2 => (&page[h.levels - h.def_levels..h.levels], h.levels),
            _ if self.leaf.optional => {
                let end = rle_end(page)?;
                (&page[4..end], end)
            }
            _ => (&page[..0], 0),
        };
        let present = if self.leaf.optional {
            check::present(levels, h.values)?
        } else {
            h.values
        };
        if h.kind == Kind::DataV2 && present != h.values - h.nulls {
            return Err(invalid("a page's levels do not match its count of nulls"));
        }
        Ok((present, start))
    }

    /// The bytes `parquet` allocates to decode the data page `h`, whose values are
    /// `checked`, beyond the plan: the copies of `DELTA_BYTE_ARRAY` values, and the bit
    /// widths of delta runs, in vectors that grow by doubling. Refuses copies of more
    /// than [`MOST_PER_BYTE`] bytes per byte the page stores.
    fn expansion(&mut self, h: &Header, checked: Checked) -> Result<u64, ParquetError> {
        if checked.copies > MOST_PER_BYTE * widen(h.len + h.compressed) {
            return Err(invalid("a page copies more bytes than its bytes allow"));
        }
        let widths = 2 * checked.miniblocks;
        // The decoder of `DELTA_BINARY_PACKED` keeps its vector; the delta byte arrays
        // decode their lengths when the page is set, with decoders they drop.
        let passing = if by_encoding(h.encoding) == Some(BINARY_PACKED) {
            self.widths = self.widths.max(widths);
            0
        } else {
            widths
        };
        Ok(checked.copies + passing + self.widths)
    }

    /// Walks the chunk's pages as [`PageReader::get_next_page`] does, without decoding
    /// their values, and returns the most bytes of strings a data page holds once
    /// decoded and the most bytes `parquet` allocates for a page beyond the plan
    /// ([`expansion`](Self::expansion)). The caller reserves the buffers of a page; the
    /// lengths of a dictionary's values are reserved in `memory`.
    pub(super) fn measure(mut self, memory: &Memory) -> Result<(u64, u64), ParquetError> {
        let mut lengths: Vec<u32> = Vec::new();
        let mut held = Reservation::empty(memory, "parquet dictionary", MemoryKind::Anonymous);
        let (mut strings, mut expanded) = (0, 0);
        while let Some((h, out)) = self.load()? {
            if h.kind == Kind::Dictionary {
                check::values(h.encoding, self.leaf.physical, &out, h.values)?;
                self.dictionary = h.values;
                if self.leaf.physical == Physical::ByteArray {
                    held.try_grow(widen(h.values as usize * size_of::<u32>()))?;
                    lengths.reserve_exact(h.values as usize);
                    check::plain_strings(&out, h.values, |len| {
                        lengths.push(u32::try_from(len).expect("a page is below 2^31 bytes"));
                        Ok(())
                    })?;
                }
                continue;
            }
            let (present, start) = self.present(&h, &out)?;
            let values = &out[start..];
            let bytes = if by_encoding(h.encoding) == Some(INDICES) {
                check::indices(values, present, self.dictionary)?;
                match self.leaf.physical {
                    Physical::ByteArray => check::indexed_bytes(values, present, &lengths)?,
                    Physical::Fixed(n) => u64::from(present) * widen(n),
                    _ => 0,
                }
            } else {
                let checked = check::values(h.encoding, self.leaf.physical, values, present)?;
                expanded = expanded.max(self.expansion(&h, checked)?);
                checked.bytes
            };
            strings = strings.max(bytes);
        }
        Ok((strings, expanded))
    }

    fn page(&mut self) -> Result<Option<Page>, ParquetError> {
        let Some((h, out)) = self.load()? else {
            return Ok(None);
        };
        let page = match h.kind {
            Kind::Dictionary => {
                check::values(h.encoding, self.leaf.physical, &out, h.values)?;
                self.dictionary = h.values;
                Page::DictionaryPage {
                    buf: Bytes::from_owner(out),
                    num_values: h.values,
                    encoding: encoding(h.encoding)?,
                    is_sorted: false,
                }
            }
            Kind::Data | Kind::DataV2 => {
                let (present, start) = self.present(&h, &out)?;
                let values = &out[start..];
                if by_encoding(h.encoding) == Some(INDICES) {
                    check::indices(values, present, self.dictionary)?;
                    self.expanded.try_resize(self.widths)?;
                } else {
                    let checked = check::values(h.encoding, self.leaf.physical, values, present)?;
                    let expanded = self.expansion(&h, checked)?;
                    self.expanded.try_resize(expanded)?;
                }
                let buf = Bytes::from_owner(out);
                if h.kind == Kind::Data {
                    Page::DataPage {
                        buf,
                        num_values: h.values,
                        encoding: encoding(h.encoding)?,
                        def_level_encoding: Encoding::RLE,
                        rep_level_encoding: Encoding::RLE,
                        statistics: None,
                    }
                } else {
                    Page::DataPageV2 {
                        buf,
                        num_values: h.values,
                        encoding: encoding(h.encoding)?,
                        num_nulls: h.nulls,
                        num_rows: h.rows,
                        def_levels_byte_len: u32::try_from(h.def_levels).expect("from a u32"),
                        rep_levels_byte_len: u32::try_from(h.levels - h.def_levels)
                            .expect("from a u32"),
                        is_compressed: false,
                        statistics: None,
                    }
                }
            }
            Kind::Other => unreachable!("skipped by the cursor"),
        };
        Ok(Some(page))
    }
}

/// The encoding of `code` (`Encoding` in `parquet.thrift`).
fn encoding_of(code: i32) -> Option<Encoding> {
    Some(match code {
        0 => Encoding::PLAIN,
        2 => Encoding::PLAIN_DICTIONARY,
        3 => Encoding::RLE,
        5 => Encoding::DELTA_BINARY_PACKED,
        6 => Encoding::DELTA_LENGTH_BYTE_ARRAY,
        7 => Encoding::DELTA_BYTE_ARRAY,
        8 => Encoding::RLE_DICTIONARY,
        9 => Encoding::BYTE_STREAM_SPLIT,
        _ => return None,
    })
}

fn encoding(code: i32) -> Result<Encoding, ParquetError> {
    encoding_of(code).ok_or_else(|| invalid("a page has an unknown encoding"))
}

fn buffer(pages: Pages, len: usize) -> Result<Buf<u8>, ParquetError> {
    ids::buf(pages, len).map_err(|e| {
        ParquetError::Memory(everygraph_core::MemoryError::AllocationFailed {
            purpose: "parquet pages",
            bytes: e.bytes,
        })
    })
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
                let end = match walk_frame(&source, at, u64::MAX).map_err(|_| damaged("zstd"))? {
                    Frame::Skippable(end) => {
                        at = end;
                        continue;
                    }
                    Frame::Data(end, _) => end,
                    Frame::Larger => unreachable!("no frame is larger than u64::MAX"),
                };
                let frame = &input[index(at)..index(end)];
                let room = out.len() - filled;
                let mut decoder =
                    StreamingDecoder::new(within(frame, room)).map_err(|_| damaged("zstd"))?;
                if decoder.decoder.content_size() > widen(room) {
                    return Err(wrong());
                }
                filled += fill(&mut decoder, &mut out[filled..], || damaged("zstd"))?;
                check_checksum(&decoder.decoder).map_err(|_| damaged("zstd"))?;
                at = end;
            }
            if filled != out.len() {
                return Err(wrong());
            }
        }
    }
    Ok(())
}

/// The zstd frame `frame` with a window of at most `room` bytes, rounded up to a window
/// a frame header can state: a valid frame decodes to `room` bytes or fewer and no match
/// reaches before its start, so a larger window changes nothing it decodes to, and only
/// lets the decoder hold more of a damaged one (libzstd's one-shot decoder keeps no
/// history beyond its output either). A frame of one segment states its content size as
/// its window: the caller checks it.
fn within(frame: &[u8], room: usize) -> impl Read + '_ {
    let mut head = [0; 6];
    head.copy_from_slice(&frame[..6]);
    if head[4] & 0x20 == 0 {
        head[5] = head[5].min(window(room));
    }
    std::io::Cursor::new(head).chain(&frame[6..])
}

/// The smallest window descriptor of `bytes` or more (RFC 8878 § 3.1.1.1.2): a power of
/// two from 2^10 in its high five bits, and eighths of it in its low three. Descriptors
/// order as the windows they state.
fn window(bytes: usize) -> u8 {
    let bytes = bytes.max(1 << 10);
    let exponent = bytes.ilog2() - 10;
    let eighths = (bytes - (1 << (exponent + 10))).div_ceil(1 << (exponent + 7));
    // Eight eighths make the next exponent.
    u8::try_from((exponent << 3) as usize + eighths).expect("pages are below 2 GiB")
}

/// The bytes the window descriptor `descriptor` states.
fn window_bytes(descriptor: u8) -> u64 {
    let base = 1_u64 << (10 + (descriptor >> 3));
    base + base / 8 * u64::from(descriptor & 7)
}

/// What a zstd decoder holds for a page of at most `page` bytes and `compressed`
/// compressed bytes: one of the window [`within`] leaves.
pub(super) fn zstd_decoder(page: usize, compressed: usize) -> u64 {
    crate::text::zstd_decoder(window_bytes(window(page)), widen(compressed))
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

impl<S: ByteSource + Send + Sync> Iterator for PageStream<S> {
    type Item = Result<Page, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.get_next_page().transpose()
    }
}

impl<S: ByteSource + Send + Sync> PageReader for PageStream<S> {
    fn get_next_page(&mut self) -> Result<Option<Page>, DecodeError> {
        self.page().map_err(|e| DecodeError::External(Box::new(e)))
    }

    fn peek_next_page(&mut self) -> Result<Option<PageMetadata>, DecodeError> {
        let h = self
            .cursor
            .peek()
            .map_err(|e| DecodeError::External(Box::new(e)))?;
        Ok(h.map(|h| {
            let dictionary = h.kind == Kind::Dictionary;
            PageMetadata {
                num_rows: (!dictionary).then_some(h.values as usize),
                num_levels: (!dictionary).then_some(h.values as usize),
                is_dict: dictionary,
            }
        }))
    }

    fn skip_next_page(&mut self) -> Result<(), DecodeError> {
        if let Some(h) = self
            .cursor
            .peek()
            .map_err(|e| DecodeError::External(Box::new(e)))?
        {
            self.cursor.advance(&h);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codecs_bound_what_a_page_declares() {
        assert_eq!(most_from(Codec::Uncompressed, 10), 10);
        assert_eq!(most_from(Codec::Snappy, 3), 64);
        assert_eq!(most_from(Codec::Gzip, 2), 2064);
        assert_eq!(most_from(Codec::Zstd, 4), 128 << 10);
    }

    /// A page's window is the smallest a frame header states that holds the page, and
    /// 1 KiB, the least a header states (RFC 8878 § 3.1.1.1.2).
    #[test]
    fn a_page_has_the_least_window_that_holds_it() {
        assert_eq!(window(0), 0);
        assert_eq!(window(1 << 10), 0);
        assert_eq!(window_bytes(window(1025)), 1152);
        assert_eq!(window(256 << 10), 0x40);
        assert_eq!(window_bytes(0x88), 128 << 20);
        for bytes in (1..30).flat_map(|k| [(1 << k) / 7 * 9, (1 << k) + 1, 3 << k]) {
            let w = window(bytes);
            assert!(window_bytes(w) >= widen(bytes), "{bytes}");
            assert!(w == 0 || window_bytes(w - 1) < widen(bytes), "{bytes}");
        }
    }

    /// ruzstd refuses a window above 128 MiB, so a larger page reserves no more window.
    #[test]
    fn a_zstd_window_stops_at_128_mib() {
        assert_eq!(
            zstd_decoder(512 << 20, 1 << 20),
            zstd_decoder(128 << 20, 1 << 20)
        );
        assert!(zstd_decoder(64 << 20, 1 << 20) < zstd_decoder(128 << 20, 1 << 20));
    }
}
