// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compressed sources as byte streams: gzip on one core, zstd frames in parallel.

use std::alloc::Allocator;
use std::io::{self, Read};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{ByteSource, Memory, MemoryKind, ReadError, Reservation, index, par};
use flate2::read::MultiGzDecoder;

use super::{Compression, ONE, TextError, read_into, widen};
use crate::zstd::{
    self, DataFrame, Frame, FrameError, FrameReader, MAX_WINDOW, decoder_bytes, walk_frame,
};

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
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

/// The compression of `source`, from its first four bytes.
pub(super) fn detect(source: &impl ByteSource) -> Result<Compression, ReadError> {
    let mut head = [0_u8; 4];
    let n = usize::try_from(source.len().min(4)).unwrap_or(4);
    source.read_at(0, &mut head[..n])?;
    let magic = u32::from_le_bytes(head);
    Ok(if n >= 2 && head[..2] == GZIP_MAGIC {
        Compression::Gzip
    } else if n == 4 && zstd::is_frame(magic) {
        Compression::Zstd
    } else {
        Compression::None
    })
}

/// A source that counts the bytes read of it.
pub(super) struct Counted<'a, S> {
    source: &'a S,
    read: AtomicU64,
}

impl<'a, S> Counted<'a, S> {
    pub(super) const fn new(source: &'a S) -> Self {
        let read = AtomicU64::new(0);
        Self { source, read }
    }

    /// The bytes read since this was asked last.
    pub(super) fn taken(&self) -> u64 {
        self.read.swap(0, Ordering::Relaxed)
    }
}

impl<S: ByteSource> ByteSource for Counted<'_, S> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.read.fetch_add(widen(buf.len()), Ordering::Relaxed);
        self.source.read_at(offset, buf)
    }
}

/// The decompressed bytes of a source, and what reading them holds.
pub(super) trait Decompressed: Read {
    /// Bytes reserved now for the source's block and its decoder.
    fn held(&self) -> u64;
}

/// The decompressed bytes of `source`, read through buffers reserved in `memory`: zstd
/// frames of up to `group` compressed bytes are decoded in parallel at a time, fewer
/// where `memory` does not hold them; with 0, each frame is streamed.
pub(super) fn reader<'a, S: ByteSource + Sync>(
    source: &'a S,
    compression: Compression,
    group: u64,
    memory: &Memory,
) -> Result<Box<dyn Decompressed + 'a>, TextError> {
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
            threads: par::sum_over_threads(|| Some(1)).unwrap_or(1),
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
struct Reserved<R>(R, Reservation);

impl<R: Read> Decompressed for Reserved<R> {
    fn held(&self) -> u64 {
        self.1.bytes()
    }
}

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
    /// The threads that decode them, counted once: each count calls them all.
    threads: u64,
    /// The frames of the group not read yet, each with its content; without, it is
    /// streamed.
    ready: std::vec::IntoIter<(DataFrame, Option<Vec<u8>>)>,
    /// The frame that is read.
    content: Option<Box<dyn Read + 'a>>,
    /// What the group holds, and the decoder of a frame of it that is streamed.
    held: Reservation,
}

impl<S: ByteSource + Sync> Decompressed for ZstdReader<'_, S> {
    fn held(&self) -> u64 {
        self.held.bytes()
    }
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
                    self.content = Some(Box::new(content_of(self.source, &frame)?));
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
    3 * size_of::<(DataFrame, u64)>()
        + size_of::<Result<Option<Vec<u8>>, FrameError>>()
        + 3 * size_of::<(DataFrame, Option<Vec<u8>>)>(),
);

impl<S: ByteSource + Sync> ZstdReader<'_, S> {
    /// Decodes the next group of frames into `ready`. A frame joins the group when its
    /// decoder keeps no more than [`expansion_cap`], the contents stay within that of a
    /// whole group, and the budget holds it beside the ones before:
    /// what a group holds is bounded by its compressed size and by the budget, whatever its
    /// frames declare. A first frame that does not join is streamed.
    fn refill(&mut self) -> Result<(), FrameError> {
        // The list of the last group, which `held` covers.
        self.ready = Vec::new().into_iter();
        self.held.shrink(self.held.bytes());
        let mut frames = Vec::new();
        let (mut budget, mut contents, mut decoder) = (self.group, 0, 0);
        while self.next < self.source.len() {
            let start = self.next;
            let most = if frames.is_empty() { u64::MAX } else { budget };
            let frame = match walk_frame(self.source, start, most)? {
                Frame::Skippable(end) => {
                    self.next = end;
                    continue;
                }
                Frame::Data(frame) => frame,
                Frame::Larger => break,
            };
            // As the `zstd` command does by default, and before a decoder is reserved.
            if frame.window > MAX_WINDOW {
                return Err(FrameError::Damaged(
                    "a zstd frame declares a window of more than 128 MiB".to_owned(),
                ));
            }
            let end = frame.blocks.end;
            let compressed = end - start;
            let history = frame.window.min(frame.decoded);
            let cap = expansion_cap(compressed);
            let room = frame.decoded.min(cap);
            let its_decoder = block_of(compressed) + decoder_bytes(history, compressed);
            let with = (contents + room + FRAME_ENTRY, decoder.max(its_decoder));
            let workers = self.threads.min(widen(frames.len()) + 1);
            let holds = with.0 + workers * with.1;
            let joins = compressed <= budget
                && history <= cap
                && with.0 <= expansion_cap(self.group)
                && self.held.try_resize(holds).is_ok();
            if !joins && frames.is_empty() {
                self.held.try_resize(its_decoder)?;
                self.ready = vec![(frame, None)].into_iter();
                self.next = end;
                return Ok(());
            }
            if !joins {
                break;
            }
            frames.push((frame, room));
            budget -= compressed;
            (contents, decoder) = with;
            self.next = end;
        }
        let decoded = par::map_ranges(frames.len(), ONE, |range| {
            let (frame, room) = &frames[range.start];
            decode_frame(self.source, frame, *room)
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

/// Most bytes a frame of `compressed` bytes may decode to in a parallel group, and the
/// frames of a group of `compressed` bytes together. Text compresses about 3–10× (an
/// estimate); a frame that expands more is streamed instead.
const fn expansion_cap(compressed: u64) -> u64 {
    16 * compressed + (64 << 10)
}

/// The content of `frame` of `source`.
fn content_of<'a, S: ByteSource>(
    source: &'a S,
    frame: &DataFrame,
) -> Result<FrameReader<SourceReader<'a, S>>, FrameError> {
    let blocks = SourceReader::new(source, frame.blocks.clone());
    FrameReader::new(blocks, frame, u64::MAX)
}

/// The content of `frame` of `source`, or `None` if it exceeds `room`.
fn decode_frame(
    source: &impl ByteSource,
    frame: &DataFrame,
    room: u64,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut out = Vec::with_capacity(index(room + 1));
    content_of(source, frame)?
        .take(room + 1)
        .read_to_end(&mut out)?;
    Ok((widen(out.len()) <= room).then_some(out))
}
