// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The frames of zstd sources (RFC 8878), for the text and Parquet readers: their headers
//! walked, so that what a frame holds and decodes to is bounded before a decoder of it is
//! made, then decoded by `ruzstd`.

use std::io::{self, Read};
use std::ops::Range;

use everygraph_core::{ByteSource, InsufficientBudget, ReadError, index, widen};
use ruzstd::decoding::{BlockDecodingStrategy, DEFAULT_MAX_WINDOW_SIZE, FrameDecoder};

const MAGIC: u32 = 0xFD2F_B528;

/// The most bytes a zstd block may decode to (RFC 8878 § 3.1.1.2.4, `Block_Maximum_Size`
/// for a window of 128 KiB or more).
const MAX_BLOCK: u64 = 128 << 10;

/// The largest window that is decoded, as the `zstd` command does by default.
pub(crate) const MAX_WINDOW: u64 = DEFAULT_MAX_WINDOW_SIZE;

/// Whether `magic` starts a zstd frame, of data or skippable.
pub(crate) fn is_frame(magic: u32) -> bool {
    magic == MAGIC || is_skippable(magic)
}

/// Skippable frames have magic numbers `0x184D2A50..=0x184D2A5F`.
fn is_skippable(magic: u32) -> bool {
    magic & 0xFFFF_FFF0 == 0x184D_2A50
}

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
pub(crate) fn decoder_bytes(history: u64, compressed: u64) -> u64 {
    const TABLES: u64 = 32 << 10;
    let doubled = (history.min(MAX_WINDOW) + MAX_BLOCK + 3).next_power_of_two();
    let (ring, old_ring) = (doubled + 2 * MAX_BLOCK + 1, doubled / 2 + 2 * MAX_BLOCK + 1);
    let lists = 2 * MAX_BLOCK + 2 * MAX_BLOCK + 2 * (MAX_BLOCK / 3 * 12);
    let damaged_literals =
        (3 * (8 * MAX_BLOCK).min(compressed.saturating_mul(8))).saturating_sub(2 * MAX_BLOCK);
    ring + lists + TABLES + old_ring.max(damaged_literals)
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

/// A block that declares, or decodes to, more than the `most` bytes a block of its frame
/// may.
fn larger(most: u64) -> FrameError {
    FrameError::Damaged(format!("a zstd block of more than {most} bytes"))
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
        return Err(larger(MAX_BLOCK));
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

/// A frame of a zstd source.
pub(crate) enum Frame {
    /// A frame that holds no data, up to this offset.
    Skippable(u64),
    Data(DataFrame),
    /// A frame of data larger than the budget given.
    Larger,
}

/// A frame of data whose headers were read.
#[derive(Clone, Debug)]
pub(crate) struct DataFrame {
    /// Its first block to the frame's end.
    pub(crate) blocks: Range<u64>,
    /// The bytes before that its matches may reach: the content's size, in a frame that
    /// is one segment.
    pub(crate) window: u64,
    /// The most bytes it decodes to: a raw or RLE block its size, a compressed one
    /// [`MAX_BLOCK`].
    pub(crate) decoded: u64,
    /// Whether the checksum of its content follows its blocks.
    checksum: bool,
}

impl DataFrame {
    /// Reads the header of the frame at `at` (RFC 8878 § 3.1.1.1), after its magic
    /// number; its blocks are not read yet.
    fn header(source: &impl ByteSource, at: u64) -> Result<Self, FrameError> {
        let [descriptor] = read_bytes::<1>(source, at + 4)?;
        let single_segment = (descriptor >> 5) & 1 == 1;
        let mut at = at + 5;
        let mut window = 0;
        if !single_segment {
            let [byte] = read_bytes::<1>(source, at)?;
            let base = 1_u64 << (10 + (byte >> 3));
            window = base + base / 8 * u64::from(byte & 7);
            at += 1;
        }
        let dictionary = [0, 1, 2, 4][usize::from(descriptor & 3)];
        let (id, _) = block_bytes::<4>(source, at, at + dictionary)?;
        if id != [0; 4] {
            return Err(FrameError::Damaged(
                "a zstd frame needs a dictionary to be decoded".to_owned(),
            ));
        }
        at += dictionary;
        let (content, len) = match descriptor >> 6 {
            0 if !single_segment => (0, 0),
            0 => (u64::from(read_bytes::<1>(source, at)?[0]), 1),
            1 => (
                256 + u64::from(u16::from_le_bytes(read_bytes(source, at)?)),
                2,
            ),
            2 => (u64::from(u32::from_le_bytes(read_bytes(source, at)?)), 4),
            _ => (u64::from_le_bytes(read_bytes(source, at)?), 8),
        };
        at += len;
        Ok(Self {
            blocks: at..at,
            window: if single_segment { content } else { window },
            decoded: 0,
            checksum: (descriptor >> 2) & 1 == 1,
        })
    }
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
    let ends_inside = || FrameError::Damaged("the data ends inside a frame".to_owned());
    let magic = u32::from_le_bytes(read_bytes::<4>(source, at)?);
    if is_skippable(magic) {
        let size = u32::from_le_bytes(read_bytes::<4>(source, at + 4)?);
        let end = at + 8 + u64::from(size);
        if end > source.len() {
            return Err(ends_inside());
        }
        return Ok(Frame::Skippable(end));
    }
    if magic != MAGIC {
        return Err(FrameError::Damaged(
            "bytes that are not a zstd frame follow a frame".to_owned(),
        ));
    }
    let mut frame = DataFrame::header(source, at)?;
    let mut pos = frame.blocks.start;
    loop {
        let [b0, b1, b2] = read_bytes::<3>(source, pos)?;
        let block = u32::from_le_bytes([b0, b1, b2, 0]);
        let size = u64::from(block >> 3);
        let kind = (block >> 1) & 3;
        if size > MAX_BLOCK {
            return Err(larger(MAX_BLOCK));
        }
        pos += 3 + if kind == 1 { 1 } else { size };
        frame.decoded += match kind {
            0 | 1 => size,
            2 => {
                sections(source, pos - size..pos)?;
                MAX_BLOCK
            }
            _ => {
                return Err(FrameError::Damaged(
                    "a zstd block of reserved type".to_owned(),
                ));
            }
        };
        if pos - at > budget {
            return Ok(Frame::Larger);
        }
        if block & 1 == 1 {
            break;
        }
    }
    if frame.checksum {
        pos += 4;
    }
    if pos - at > budget {
        return Ok(Frame::Larger);
    }
    if pos > source.len() {
        return Err(ends_inside());
    }
    frame.blocks.end = pos;
    Ok(Frame::Data(frame))
}

/// The content of a frame, decoded from its blocks one at a time: a block that decodes
/// to more than the format allows is refused before any of it is given, and a checksum
/// is compared at the end.
pub(crate) struct FrameReader<R> {
    /// The rest of the frame's blocks.
    blocks: R,
    decoder: FrameDecoder,
    /// The bytes of history the decoder keeps for the next block's matches.
    history: usize,
    /// Whether the last block is decoded.
    ended: bool,
    /// Whether a checksum follows it that is not compared yet.
    checksum: bool,
}

impl<R: Read> FrameReader<R> {
    /// The content of `frame`, whose blocks `blocks` reads, with at most `history` bytes
    /// of its window kept: the caller expects no longer content, and no match reaches
    /// before its start.
    pub(crate) fn new(blocks: R, frame: &DataFrame, history: u64) -> Result<Self, FrameError> {
        let history = history.min(frame.window).min(frame.decoded);
        // The header of a frame that is one segment states any window, as its size.
        let mut header = [0; 13];
        header[..4].copy_from_slice(&MAGIC.to_le_bytes());
        header[4] = 3 << 6 | 1 << 5;
        header[5..].copy_from_slice(&history.to_le_bytes());
        let mut decoder = FrameDecoder::new();
        decoder.init(&header[..]).map_err(io::Error::other)?;
        Ok(Self {
            blocks,
            decoder,
            history: index(history),
            ended: false,
            checksum: frame.checksum,
        })
    }

    /// Decodes the next block. ruzstd is told that each block is the last, so that it
    /// says how much it holds (`FrameDecoder::can_collect`): `ruzstd` 0.9.1 checks the
    /// size of a block after each sequence, not after the literals that follow the last.
    fn block(&mut self) -> Result<(), FrameError> {
        let mut header = [0; 3];
        self.blocks.read_exact(&mut header)?;
        self.ended = header[0] & 1 == 1;
        header[0] |= 1;
        let held = self.decoder.can_collect();
        self.decoder
            .decode_blocks(
                (&header[..]).chain(&mut self.blocks),
                BlockDecodingStrategy::UptoBlocks(1),
            )
            .map_err(io::Error::other)?;
        let decoded = widen(self.decoder.can_collect() - held);
        let most = MAX_BLOCK.min(widen(self.history));
        if decoded > most {
            return Err(larger(most));
        }
        Ok(())
    }

    /// Compares the checksum of the content, all of it read, with the one stored.
    fn compare(&mut self) -> Result<(), FrameError> {
        let mut stored = [0; 4];
        self.blocks.read_exact(&mut stored)?;
        if self.decoder.get_calculated_checksum() != Some(u32::from_le_bytes(stored)) {
            return Err(FrameError::Damaged("checksum mismatch".to_owned()));
        }
        Ok(())
    }
}

impl<R: Read> Read for FrameReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            let kept = if self.ended { 0 } else { self.history };
            let ready = self.decoder.can_collect().saturating_sub(kept);
            if ready > 0 {
                let n = out.len().min(ready);
                return self.decoder.read(&mut out[..n]);
            }
            if !self.ended {
                self.block()?;
            } else if std::mem::take(&mut self.checksum) {
                self.compare()?;
            } else {
                return Ok(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::MemorySource;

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

    /// ruzstd refuses a window above 128 MiB, so more history reserves no more.
    #[test]
    fn a_window_stops_at_128_mib() {
        let bound = |mib: u64| decoder_bytes(mib << 20, 1 << 20);
        assert_eq!(bound(512), bound(128));
        assert!(bound(64) < bound(128));
    }

    fn decode(bytes: &[u8]) -> Result<Vec<u8>, FrameError> {
        let Frame::Data(frame) = walk_frame(&MemorySource::new(bytes), 0, u64::MAX)? else {
            unreachable!("a frame of data")
        };
        let blocks = &bytes[index(frame.blocks.start)..index(frame.blocks.end)];
        let mut content = Vec::new();
        FrameReader::new(blocks, &frame, u64::MAX)?.read_to_end(&mut content)?;
        Ok(content)
    }

    /// A frame that names a dictionary is refused, and one whose dictionary is 0, which
    /// names none (RFC 8878 § 3.1.1.1.3), is read.
    #[test]
    fn a_frame_that_needs_a_dictionary_is_refused() {
        let frame = |dictionary: u8| {
            let mut frame = MAGIC.to_le_bytes().to_vec();
            // An id of one byte, a window of 1 KiB, and one raw block of a byte.
            frame.extend([1, 0, dictionary, 1 | 1 << 3, 0, 0, b'x']);
            frame
        };
        assert_eq!(decode(&frame(0)).unwrap(), b"x");
        assert!(decode(&frame(7)).is_err());
    }

    /// A block may decode to 128 KiB or to the window, the smaller, and no more (RFC 8878
    /// § 3.1.1.2.4), also when it is the literals after its last sequence that pass it,
    /// which `ruzstd` 0.9.1 decodes.
    #[test]
    fn a_block_that_decodes_to_more_than_its_most_is_refused() {
        const MATCH: u32 = 65_539;
        // Four raw bytes, then a block of one sequence, a match of `MATCH` bytes at offset
        // 4 (codes 0, 0 and 52 in RLE mode), and `literals` after it.
        let frame = |window: u8, literals: u32| {
            let mut block = (3 << 2 | literals << 4).to_le_bytes()[..3].to_vec();
            block.resize(block.len() + index(literals.into()), b'x');
            block.extend([1, 0x54, 0, 0, 52, 0, 0, 1]);
            let header = 1 | 2 << 1 | u32::try_from(block.len()).unwrap() << 3;
            let mut frame = MAGIC.to_le_bytes().to_vec();
            // No checksum; the raw block.
            frame.extend([0, window, 4 << 3, 0, 0]);
            frame.extend(b"1 2\n");
            frame.extend(&header.to_le_bytes()[..3]);
            frame.extend(block);
            frame
        };
        // Window descriptors of 1 MiB and 96 KiB.
        for (window, most) in [(0x50, 128 << 10), (0x34, 96 << 10)] {
            let content = decode(&frame(window, most - MATCH)).unwrap();
            assert_eq!(content.len(), 4 + index(most.into()));
            let (repeated, literals) = content.split_at(4 + index(MATCH.into()));
            assert!(
                repeated
                    .iter()
                    .eq(b"1 2\n".iter().cycle().take(repeated.len()))
            );
            assert!(literals.iter().all(|&b| b == b'x'));

            let past = frame(window, most - MATCH + 1);
            let refused = decode(&past).unwrap_err().to_string();
            assert!(
                refused.contains(&format!("more than {most} bytes")),
                "{refused}"
            );
            let mut content = Vec::new();
            ruzstd::decoding::StreamingDecoder::new(&past[..])
                .unwrap()
                .read_to_end(&mut content)
                .unwrap();
            assert_eq!(content.len(), 4 + index(most.into()) + 1);
        }
    }
}
