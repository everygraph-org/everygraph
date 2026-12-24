// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compressed sources as byte streams: gzip on one core, zstd frames in parallel.

use std::alloc::Allocator;
use std::io::{self, Read};
use std::ops::Range;

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, ReadError, Reservation, index, par,
};
use flate2::read::MultiGzDecoder;
use ruzstd::decoding::{DEFAULT_MAX_WINDOW_SIZE, StreamingDecoder};

use super::{Compression, ONE, TextError, read_into, widen};

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
const ZSTD_MAGIC: u32 = 0xFD2F_B528;
/// Skippable frames have magic numbers `0x184D2A50..=0x184D2A5F`.
const SKIPPABLE_MASK: u32 = 0xFFFF_FFF0;
const SKIPPABLE_MAGIC: u32 = 0x184D_2A50;

/// The most bytes a zstd block may decode to (RFC 8878 § 3.1.1.2.4, `Block_Maximum_Size`
/// for a window of 128 KiB or more).
const MAX_BLOCK: u64 = 128 << 10;

/// Bytes read at a time, from the source and into a plain copy.
pub(super) const READ_BLOCK: usize = 1 << 20;

/// What a [`reader`] reserves.
pub(super) const DECOMPRESSION: &str = "decompression";

/// What a gzip decoder holds: its window and its read buffer of 32 KiB each, its state
/// (`flate2` 1.1 over `zlib-rs`: 78 kB counted, `tests/heap_peak/`), and the header of
/// the member it reads. `flate2` keeps the extra field (up to 65,535 B) in a list of its
/// length, and the name and the comment (up to 65,535 B each) in lists that double, the
/// last one beside its old list while it grows; a member's header is dropped before the
/// next one is read.
const GZIP_DECODER: u64 = (96 << 10) + (64 << 10) * 3 + (32 << 10);

/// What `ruzstd` 0.9.1 holds to decode a zstd frame of at most `compressed` bytes whose
/// window keeps `history` bytes, at most its 128 MiB (it refuses a larger window before
/// it holds any of it), also for a damaged frame that [`walk_frame`] lets through:
/// - its ring of history: the window, then a block's output, which passes 128 KiB by at
///   most one sequence before ruzstd refuses the block: that one's literals (128 KiB at
///   most, [`walk_frame`] checks) and a match of up to 131,074 bytes. The ring grows to
///   the power of two that holds all but 256 KiB of these, then 256 KiB and a byte more;
/// - a block and its literals, 128 KiB each, and its sequences, 12 bytes each and at
///   most a third of 128 KiB a block ([`walk_frame`] checks), in lists that double;
/// - its tables: four FSE tables of 512 entries of 8 bytes and 2 KiB of counts
///   ([`walk_frame`] refuses a description of more counts), and a Huffman table of
///   2^11 entries of 2 bytes, under 30 KB;
/// - and, as these grow one at a time, the larger of: the old ring beside the new one,
///   of the power of two below and 256 KiB more; and the literals of a damaged block,
///   which ruzstd decodes until the bits of their Huffman streams run out (a literal a
///   bit at most: under 1 MiB, and under 8 a compressed byte) into a list that doubles,
///   before it refuses their count and the frame. The old list of sequences, under
///   512 KiB, is less.
pub(crate) fn zstd_decoder(history: u64, compressed: u64) -> u64 {
    const TABLES: u64 = 32 << 10;
    let doubled = (history.min(DEFAULT_MAX_WINDOW_SIZE) + MAX_BLOCK + 3).next_power_of_two();
    let (ring, old_ring) = (doubled + 2 * MAX_BLOCK + 1, doubled / 2 + 2 * MAX_BLOCK + 1);
    let lists = 2 * MAX_BLOCK + 2 * MAX_BLOCK + 2 * (MAX_BLOCK / 3 * 12);
    let damaged_literals =
        (3 * (8 * MAX_BLOCK).min(compressed.saturating_mul(8))).saturating_sub(2 * MAX_BLOCK);
    ring + lists + TABLES + old_ring.max(damaged_literals)
}

/// The compression of `source`, from its first four bytes.
pub(super) fn detect(source: &impl ByteSource) -> Result<Compression, ReadError> {
    let mut head = [0_u8; 4];
    let n = usize::try_from(source.len().min(4)).unwrap_or(4);
    source.read_at(0, &mut head[..n])?;
    let magic = u32::from_le_bytes(head);
    Ok(if n >= 2 && head[..2] == GZIP_MAGIC {
        Compression::Gzip
    } else if n == 4 && (magic == ZSTD_MAGIC || magic & SKIPPABLE_MASK == SKIPPABLE_MAGIC) {
        Compression::Zstd
    } else {
        Compression::None
    })
}

/// The decompressed bytes of `source`, read through buffers reserved in `memory`: zstd
/// frames of up to `group` compressed bytes are decoded in parallel at a time, fewer
/// where `memory` does not hold them; with 0, each frame is streamed.
pub(super) fn reader<'a, S: ByteSource + Sync>(
    source: &'a S,
    compression: Compression,
    group: u64,
    memory: &Memory,
) -> Result<Box<dyn Read + 'a>, TextError> {
    let raw = SourceReader::new(source, 0..source.len());
    let reserve = |decoder: u64| {
        let bytes = block_of(source.len()) + decoder;
        memory
            .reserve(DECOMPRESSION, MemoryKind::Anonymous, bytes)
            .map_err(TextError::Budget)
    };
    Ok(match compression {
        Compression::None => Box::new(Reserved(raw, reserve(0)?)),
        Compression::Gzip => {
            let held = reserve(GZIP_DECODER)?;
            Box::new(Reserved(MultiGzDecoder::new(raw), held))
        }
        Compression::Zstd => Box::new(ZstdReader {
            source,
            next: 0,
            group,
            ready: Vec::new().into_iter(),
            content: None,
            held: Reservation::empty(memory, DECOMPRESSION, MemoryKind::Anonymous),
        }),
    })
}

/// What a [`SourceReader`] of `len` bytes holds.
fn block_of(len: u64) -> u64 {
    len.min(widen(READ_BLOCK))
}

/// A reader and what it holds.
struct Reserved<R>(
    R,
    #[expect(dead_code, reason = "held until the reader is dropped")] Reservation,
);

impl<R: Read> Read for Reserved<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}

/// Reads from `reader` until `buf` holds `len` bytes or the stream ends, into the room
/// `buf` has.
pub(super) fn fill<A: Allocator>(
    reader: &mut dyn Read,
    buf: &mut Vec<u8, A>,
    len: usize,
    compression: Compression,
) -> Result<(), TextError> {
    let mut at = buf.len();
    buf.resize(len, 0);
    while at < len {
        match read_some(reader, &mut buf[at..], compression) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(e) => {
                buf.truncate(at);
                return Err(e);
            }
        }
    }
    buf.truncate(at);
    Ok(())
}

/// Appends everything `reader` yields, up to its limit, to `buf`, which doubles as it
/// fills but takes no more room than the limit asks: `read_to_end` doubles a buffer that
/// is exactly full to look for the end.
pub(super) fn read_all<R: Read>(
    reader: &mut io::Take<R>,
    buf: &mut Vec<u8>,
    compression: Compression,
) -> Result<(), TextError> {
    let most = buf.len() + index(reader.limit());
    loop {
        let len = most.min((2 * buf.len()).max(1 << 10));
        buf.reserve_exact(len - buf.len());
        fill(reader, buf, len, compression)?;
        if buf.len() < len || len == most {
            return Ok(());
        }
    }
}

/// Reads at least one byte into `buf` unless the stream has ended; returns how many.
pub(super) fn read_some(
    reader: &mut dyn Read,
    buf: &mut [u8],
    compression: Compression,
) -> Result<usize, TextError> {
    loop {
        match reader.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other.map_err(|e| error(e, compression)),
        }
    }
}

/// Reads and drops `n` bytes.
pub(super) fn skip(
    reader: &mut dyn Read,
    n: u64,
    compression: Compression,
) -> Result<(), TextError> {
    io::copy(&mut reader.take(n), &mut io::sink())
        .map(|_| ())
        .map_err(|e| error(e, compression))
}

/// What stopped a [`reader`]: a read of the source, the budget or a damaged stream.
fn error(e: io::Error, compression: Compression) -> TextError {
    match FrameError::from(e) {
        FrameError::Read(e) => TextError::Read(e),
        FrameError::Budget(e) => TextError::Budget(e),
        FrameError::Damaged(reason) => TextError::Damaged {
            compression,
            reason,
        },
    }
}

/// `std::io::Read` over a range of a [`ByteSource`].
struct SourceReader<'a, S> {
    source: &'a S,
    next: u64,
    end: u64,
    buf: Vec<u8>,
    at: usize,
}

impl<'a, S: ByteSource> SourceReader<'a, S> {
    const fn new(source: &'a S, range: Range<u64>) -> Self {
        Self {
            source,
            next: range.start,
            end: range.end,
            buf: Vec::new(),
            at: 0,
        }
    }
}

impl<S: ByteSource> Read for SourceReader<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.buf.len() {
            let to = self.end.min(self.next + widen(READ_BLOCK));
            if to == self.next {
                return Ok(0);
            }
            read_into(self.source, self.next, to, &mut self.buf).map_err(io::Error::other)?;
            self.next = to;
            self.at = 0;
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Decodes the frames of a zstd source in order.
struct ZstdReader<'a, S: ByteSource> {
    source: &'a S,
    /// Offset of the first frame after those of `ready`.
    next: u64,
    /// Compressed bytes decoded in parallel at once; 0 streams every frame.
    group: u64,
    /// The frames of the group not read yet, each with its content; without, it is
    /// streamed.
    ready: std::vec::IntoIter<(Range<u64>, Option<Vec<u8>>)>,
    /// The frame that is read.
    content: Option<Box<dyn Read + 'a>>,
    /// What the group holds, and the decoder of a frame of it that is streamed.
    held: Reservation,
}

impl<S: ByteSource + Sync> Read for ZstdReader<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(content) = &mut self.content {
                let n = content.read(out)?;
                if n > 0 {
                    return Ok(n);
                }
            }
            // Dropped before what `held` covers changes.
            self.content = None;
            match self.ready.next() {
                Some((_, Some(content))) => {
                    self.content = Some(Box::new(io::Cursor::new(content)));
                }
                Some((frame, None)) => {
                    self.content = Some(Box::new(FrameStream::new(self.source, frame)?));
                }
                None if self.next < self.source.len() => self.refill()?,
                None => return Ok(0),
            }
        }
    }
}

/// What a group holds for each of its frames beside the frame's content: an entry in
/// each list of [`ZstdReader::refill`], of which two double as they grow.
const FRAME_ENTRY: u64 = widen(
    3 * size_of::<(Range<u64>, u64)>()
        + size_of::<Result<Option<Vec<u8>>, FrameError>>()
        + 3 * size_of::<(Range<u64>, Option<Vec<u8>>)>(),
);

impl<S: ByteSource + Sync> ZstdReader<'_, S> {
    /// Decodes the next group of frames into `ready`. A frame joins the group when its
    /// decoder keeps no more than [`expansion_cap`], the contents stay within that of a
    /// whole group, and `held` takes it beside the ones before: what a group holds is
    /// bounded by its compressed size and by the budget, whatever its frames declare. A
    /// first frame that does not join is streamed.
    fn refill(&mut self) -> Result<(), FrameError> {
        // The list of the last group, which `held` covers.
        self.ready = Vec::new().into_iter();
        self.held.shrink(self.held.bytes());
        let threads = par::sum_over_threads(|| Some(1)).unwrap_or(1);
        let mut frames = Vec::new();
        let (mut budget, mut contents, mut decoder) = (self.group, 0, 0);
        while self.next < self.source.len() {
            let start = self.next;
            let most = if frames.is_empty() { u64::MAX } else { budget };
            let (end, decoded) = match walk_frame(self.source, start, most)? {
                Frame::Skippable(end) => {
                    self.next = end;
                    continue;
                }
                Frame::Data(end, decoded) => (end, decoded),
                Frame::Larger => break,
            };
            // As the `zstd` command does by default, and before a decoder is reserved.
            if decoded.window > DEFAULT_MAX_WINDOW_SIZE {
                return Err(FrameError::Damaged(
                    "a zstd frame declares a window of more than 128 MiB".to_owned(),
                ));
            }
            let compressed = end - start;
            let cap = expansion_cap(compressed);
            let room = decoded.most.min(cap);
            let its_decoder =
                block_of(compressed) + zstd_decoder(decoded.window.min(decoded.most), compressed);
            let with = (contents + room + FRAME_ENTRY, decoder.max(its_decoder));
            let workers = threads.min(widen(frames.len()) + 1);
            let joins = compressed <= budget
                && decoded.window.min(decoded.valid) <= cap
                && with.0 <= expansion_cap(self.group)
                && self.held.try_resize(with.0 + workers * with.1).is_ok();
            if !joins && frames.is_empty() {
                self.held.try_resize(its_decoder)?;
                self.ready = vec![(start..end, None)].into_iter();
                self.next = end;
                return Ok(());
            }
            if !joins {
                break;
            }
            frames.push((start..end, room));
            budget -= compressed;
            (contents, decoder) = with;
            self.next = end;
        }
        let decoded = par::map_ranges(frames.len(), ONE, |range| {
            let (frame, room) = &frames[range.start];
            decode_frame(self.source, frame.clone(), *room)
        });
        let ready: Result<Vec<_>, FrameError> = frames
            .into_iter()
            .zip(decoded)
            .map(|((frame, _), content)| Ok((frame, content?)))
            .collect();
        self.ready = ready?.into_iter();
        self.held.try_resize(contents + decoder)?;
        Ok(())
    }
}

/// The content of one zstd frame, whose checksum is compared at its end.
struct FrameStream<'a, S: ByteSource>(
    StreamingDecoder<SourceReader<'a, S>, ruzstd::decoding::FrameDecoder>,
);

impl<'a, S: ByteSource> FrameStream<'a, S> {
    fn new(source: &'a S, frame: Range<u64>) -> Result<Self, FrameError> {
        StreamingDecoder::new(SourceReader::new(source, frame))
            .map(Self)
            .map_err(|e| io::Error::other(e).into())
    }
}

impl<S: ByteSource> Read for FrameStream<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(out)?;
        if n == 0 {
            check_checksum(&self.0.decoder)?;
        }
        Ok(n)
    }
}

/// Why the frames of a zstd source cannot be decoded.
#[derive(Debug)]
pub(crate) enum FrameError {
    Read(ReadError),
    Budget(InsufficientBudget),
    Damaged(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => write!(f, "{e}"),
            Self::Budget(e) => write!(f, "{e}"),
            Self::Damaged(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<ReadError> for FrameError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<InsufficientBudget> for FrameError {
    fn from(e: InsufficientBudget) -> Self {
        Self::Budget(e)
    }
}

impl From<FrameError> for io::Error {
    fn from(e: FrameError) -> Self {
        Self::other(e)
    }
}

/// The error of a decoder: a [`FrameError`] carried through it, a failed read of the
/// source, or else damaged data.
impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        let reason = e.to_string();
        let Some(inner) = e.into_inner() else {
            return Self::Damaged(reason);
        };
        match inner.downcast::<Self>() {
            Ok(e) => *e,
            Err(inner) => match inner.downcast::<ReadError>() {
                Ok(e) => Self::Read(*e),
                Err(inner) if from_a_read(&*inner) => Self::Read(ReadError::Backend(inner)),
                Err(_) => Self::Damaged(reason),
            },
        }
    }
}

/// Whether `e`, an error of ruzstd, comes from a read of the source that failed
/// ([`SourceReader`]).
fn from_a_read(e: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(e), |e| e.source()).any(|e| {
        e.downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .and_then(|inner| inner.downcast_ref::<ReadError>())
            .is_some()
    })
}

pub(crate) fn check_checksum(decoder: &ruzstd::decoding::FrameDecoder) -> Result<(), FrameError> {
    match (
        decoder.get_checksum_from_data(),
        decoder.get_calculated_checksum(),
    ) {
        (Some(stored), Some(computed)) if stored != computed => {
            Err(FrameError::Damaged("checksum mismatch".to_owned()))
        }
        _ => Ok(()),
    }
}

/// Most bytes a frame of `compressed` bytes may decode to in a parallel group, and the
/// frames of a group of `compressed` bytes together. Text compresses about 3–10× (an
/// estimate); a frame that expands more is streamed instead.
const fn expansion_cap(compressed: u64) -> u64 {
    16 * compressed + (64 << 10)
}

/// The content of the frame at `range`, or `None` if it exceeds `room`.
fn decode_frame(
    source: &impl ByteSource,
    range: Range<u64>,
    room: u64,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut out = Vec::with_capacity(index(room + 1));
    FrameStream::new(source, range)?
        .take(room + 1)
        .read_to_end(&mut out)?;
    Ok((widen(out.len()) <= room).then_some(out))
}

fn read_bytes<const N: usize>(source: &impl ByteSource, at: u64) -> Result<[u8; N], FrameError> {
    let mut bytes = [0_u8; N];
    if at
        .checked_add(widen(N))
        .is_none_or(|end| end > source.len())
    {
        return Err(FrameError::Damaged(
            "the data ends inside a frame".to_owned(),
        ));
    }
    source.read_at(at, &mut bytes)?;
    Ok(bytes)
}

/// The first `N` bytes at `at` of a block that ends at `end`, and how many of them are
/// in the block; the bytes past its end are zeros.
fn block_bytes<const N: usize>(
    source: &impl ByteSource,
    at: u64,
    end: u64,
) -> Result<([u8; N], usize), FrameError> {
    let n = usize::try_from(end.saturating_sub(at)).map_or(N, |n| n.min(N));
    let mut bytes = [0_u8; N];
    if n > 0 {
        if at + widen(n) > source.len() {
            return Err(FrameError::Damaged(
                "the data ends inside a frame".to_owned(),
            ));
        }
        source.read_at(at, &mut bytes[..n])?;
    }
    Ok((bytes, n))
}

/// A block that declares more than [`MAX_BLOCK`] bytes, in its size or in its literals
/// and sequences.
fn larger() -> FrameError {
    FrameError::Damaged("a zstd block declares more than 128 KiB".to_owned())
}

/// Checks the headers of the compressed block `block`: one whose literals (RFC 8878
/// § 3.1.1.3.1.1) and sequences (§ 3.1.1.3.2.1) pass [`MAX_BLOCK`] is [`larger`]; one
/// whose headers pass its end, or one of whose table descriptions is damaged
/// ([`fse_description`]), is damaged.
fn sections(source: &impl ByteSource, block: Range<u64>) -> Result<(), FrameError> {
    let short = || FrameError::Damaged("a zstd block ends inside its headers".to_owned());
    let (head, _) = block_bytes::<5>(source, block.start, block.end)?;
    let kind = head[0] & 3;
    // Header bytes, and the width in bits of the size the literals decode to, which
    // starts at bit 4 (bit 3 in a header of one byte); a compressed size as wide follows.
    let (len, bits) = match (kind, (head[0] >> 2) & 3) {
        (0 | 1, 0 | 2) => (1, 5),
        (0 | 1, 1) => (2, 12),
        (0 | 1, _) => (3, 20),
        (_, 0 | 1) => (3, 10),
        (_, 2) => (4, 14),
        _ => (5, 18),
    };
    let mut header = [0_u8; 8];
    header[..len].copy_from_slice(&head[..len]);
    let header = u64::from_le_bytes(header);
    let literals = (header >> if len == 1 { 3 } else { 4 }) & ((1 << bits) - 1);
    let content = match kind {
        0 => literals,
        1 => 1,
        _ => header >> (4 + bits),
    };
    let start = block.start + widen(len);
    let at = start + content;
    let (count, n) = block_bytes::<4>(source, at, block.end)?;
    let (sequences, width) = match count {
        _ if n == 0 => return Err(short()),
        [b0 @ 0..128, ..] => (u64::from(b0), 1),
        [b0 @ 128..255, b1, ..] if n >= 2 => ((u64::from(b0 - 128) << 8) + u64::from(b1), 2),
        [255, b1, b2, _] if n >= 3 => (u64::from(u16::from_le_bytes([b1, b2])) + 0x7F00, 3),
        _ => return Err(short()),
    };
    // Each sequence copies a match of 3 bytes or more (RFC 8878 § 3.1.1.3.2.1.1).
    if literals + 3 * sequences > MAX_BLOCK {
        return Err(larger());
    }
    if kind == 2 {
        // The weights of a Huffman table, under 128 bytes of FSE (RFC 8878 § 4.2.1.2).
        let ([weights], _) = block_bytes::<1>(source, start, at.min(block.end))?;
        if weights < 128 {
            let end = (start + 1 + u64::from(weights)).min(at).min(block.end);
            let (bytes, n) = block_bytes::<127>(source, start + 1, end)?;
            fse_description(&bytes[..n], 256, 6)?;
        }
    }
    if sequences > 0 {
        if n <= width {
            return Err(short());
        }
        // The tables of literal lengths, offsets and match lengths, in this order:
        // their symbols and largest accuracy, and their modes, of which 1 is a byte and
        // 2 a description (RFC 8878 § 3.1.1.3.2.1).
        let mut at = at + widen(width) + 1;
        for (shift, symbols, max_log) in [(6, 36, 9), (4, 32, 8), (2, 53, 9)] {
            match (count[width] >> shift) & 3 {
                1 => at += 1,
                2 => {
                    let (bytes, n) = block_bytes::<128>(source, at, block.end)?;
                    at += fse_description(&bytes[..n], symbols, max_log)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The bytes the FSE table description at the start of `bytes` takes (RFC 8878
/// § 4.1.1), read as `ruzstd` 0.9.1 reads it. One of more than `symbols` counts, of an
/// accuracy above `max_log`, or that runs past `bytes` is damaged, as libzstd's
/// `FSE_readNCount` finds it: refused here, before ruzstd's list of counts grows with
/// each run of zeros it reads. A table of a block's sequences has at most 53 counts,
/// in under 90 bytes, so 128 bytes hold any description it does not refuse; a Huffman
/// table's is under 128 bytes.
fn fse_description(bytes: &[u8], symbols: u64, max_log: u32) -> Result<u64, FrameError> {
    let damaged = || FrameError::Damaged("a zstd table description is damaged".to_owned());
    let mut bit = 0;
    // The next `n` bits, the first one lowest.
    let read = |bit: &mut usize, n: u32| -> Result<u32, FrameError> {
        let mut value = 0;
        for i in 0..n {
            let byte = bytes.get(*bit / 8).ok_or_else(damaged)?;
            value |= u32::from((byte >> (*bit % 8)) & 1) << i;
            *bit += 1;
        }
        Ok(value)
    };
    let log = 5 + read(&mut bit, 4)?;
    if log > max_log {
        return Err(damaged());
    }
    let (total, mut sum, mut count) = (1_u32 << log, 0, 0);
    while sum < total {
        let most = total - sum + 1;
        let width = u32::BITS - most.leading_zeros();
        let raw = read(&mut bit, width)?;
        let (low, mask) = ((1 << width) - 1 - most, (1 << (width - 1)) - 1);
        let value = if raw & mask < low {
            bit -= 1;
            raw & mask
        } else if raw > mask {
            raw - low
        } else {
            raw
        };
        count += 1;
        match value {
            // A count of 0, then runs of up to three more.
            1 => loop {
                let run = read(&mut bit, 2)?;
                count += u64::from(run);
                if run < 3 || count > symbols {
                    break;
                }
            },
            0 => sum += 1,
            _ => sum += value - 1,
        }
        if count > symbols {
            return Err(damaged());
        }
    }
    Ok(widen(bit.div_ceil(8)))
}

/// Where a frame ends.
pub(crate) enum Frame {
    /// A frame that holds no data.
    Skippable(u64),
    /// A frame of data, and what it decodes to.
    Data(u64, Decoded),
    /// A frame of data larger than the budget given.
    Larger,
}

/// What a frame of data decodes to, at most.
#[derive(Clone, Copy)]
pub(crate) struct Decoded {
    /// The window its header declares (RFC 8878 § 3.1.1.1.2): the content of a frame that
    /// is one segment.
    window: u64,
    /// The bytes of its blocks: of a raw or RLE one its size, of a compressed one
    /// [`MAX_BLOCK`] if it is valid.
    valid: u64,
    /// With twice [`MAX_BLOCK`] for a compressed block: `ruzstd` 0.9.1 checks a block's
    /// size after each sequence, not after the literals that follow the last one.
    most: u64,
}

/// Walks the headers of the frame at `at` (RFC 8878 § 3.1) to find its end and what it
/// decodes to, reading a few bytes per block, and refuses a block that declares more
/// than [`MAX_BLOCK`] bytes, in its size or in its literals and sequences, or whose
/// tables are damaged ([`sections`]); gives up with [`Frame::Larger`] past `budget`
/// bytes.
pub(crate) fn walk_frame(
    source: &impl ByteSource,
    at: u64,
    budget: u64,
) -> Result<Frame, FrameError> {
    let magic = u32::from_le_bytes(read_bytes::<4>(source, at)?);
    if magic & SKIPPABLE_MASK == SKIPPABLE_MAGIC {
        let size = u32::from_le_bytes(read_bytes::<4>(source, at + 4)?);
        let end = at + 8 + u64::from(size);
        if end > source.len() {
            return Err(FrameError::Damaged(
                "the data ends inside a frame".to_owned(),
            ));
        }
        return Ok(Frame::Skippable(end));
    }
    if magic != ZSTD_MAGIC {
        return Err(FrameError::Damaged(
            "bytes that are not a zstd frame follow a frame".to_owned(),
        ));
    }
    let [descriptor] = read_bytes::<1>(source, at + 4)?;
    let single_segment = (descriptor >> 5) & 1 == 1;
    let mut pos = at + 5;
    let mut window = 0;
    if !single_segment {
        let [byte] = read_bytes::<1>(source, pos)?;
        let base = 1_u64 << (10 + (byte >> 3));
        window = base + base / 8 * u64::from(byte & 7);
        pos += 1;
    }
    pos += [0, 1, 2, 4][usize::from(descriptor & 3)];
    let (content, len) = match descriptor >> 6 {
        0 if !single_segment => (0, 0),
        0 => (u64::from(read_bytes::<1>(source, pos)?[0]), 1),
        1 => {
            let size = u16::from_le_bytes(read_bytes::<2>(source, pos)?);
            (256 + u64::from(size), 2)
        }
        2 => (u32::from_le_bytes(read_bytes::<4>(source, pos)?).into(), 4),
        _ => (u64::from_le_bytes(read_bytes::<8>(source, pos)?), 8),
    };
    pos += len;
    let mut decoded = Decoded {
        window: if single_segment { content } else { window },
        valid: 0,
        most: 0,
    };
    loop {
        let [b0, b1, b2] = read_bytes::<3>(source, pos)?;
        let block = u32::from_le_bytes([b0, b1, b2, 0]);
        let size = u64::from(block >> 3);
        let kind = (block >> 1) & 3;
        if size > MAX_BLOCK {
            return Err(larger());
        }
        if kind == 2 {
            sections(source, pos + 3..pos + 3 + size)?;
            decoded.valid += MAX_BLOCK;
            decoded.most += 2 * MAX_BLOCK;
        } else {
            decoded.valid += size;
            decoded.most += size;
        }
        pos += 3 + match kind {
            1 => 1,
            3 => {
                return Err(FrameError::Damaged(
                    "a zstd block of reserved type".to_owned(),
                ));
            }
            _ => size,
        };
        if pos - at > budget {
            return Ok(Frame::Larger);
        }
        if block & 1 == 1 {
            break;
        }
    }
    if (descriptor >> 2) & 1 == 1 {
        pos += 4;
    }
    if pos - at > budget {
        return Ok(Frame::Larger);
    }
    if pos > source.len() {
        return Err(FrameError::Damaged(
            "the data ends inside a frame".to_owned(),
        ));
    }
    Ok(Frame::Data(pos, decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A description of the table of literal lengths at its limits, 36 counts at an
    /// accuracy of 9 (RFC 8878 § 3.1.1.3.2.2), is read to its end, and refused with one
    /// count or one bit of accuracy less allowed.
    #[test]
    fn a_table_description_at_its_limits_is_read_to_its_end() {
        // Counts of 14 for 35 symbols and 22 for the last, written as libzstd's
        // `FSE_writeNCount` writes them.
        let mut bytes = vec![0xf4, 0xe0, 0xc1];
        bytes.extend([0xc3; 18]);
        bytes.extend([
            0xe3, 0xf1, 0x78, 0x3c, 0x1e, 0x8f, 0xc7, 0xe3, 0x79, 0x9e, 0xe7, 0x79, 0x1f,
        ]);
        assert_eq!(fse_description(&bytes, 36, 9).unwrap(), widen(bytes.len()));
        assert!(fse_description(&bytes, 35, 9).is_err());
        assert!(fse_description(&bytes, 36, 8).is_err());
    }
}
