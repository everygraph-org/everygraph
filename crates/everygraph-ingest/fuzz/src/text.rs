// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text reader on untrusted bytes: it must never panic, and a frame's
//! declared size must not become an allocation. Run with `-malloc_limit_mb=64`
//! (`tools/fuzz.sh` does), so that one allocation of a zstd frame's 128 MiB window fails
//! the run.
//!
//! The first byte picks the mode, its remainder by 3:
//! - 0: the rest is the input, plain or compressed as its magic says;
//! - 1: the rest is wrapped in a gzip member;
//! - 2: the rest is cut into up to four zstd frames of raw blocks, each declaring the
//!   window that the next byte encodes (`0x88` is 128 MiB, the largest the decoder
//!   accepts).
//!
//! What is left of it picks the options, a bit each: rows that start with `#`, a weight and
//! a time column, identifiers that are integers, invalid rows left out, integers in
//! hexadecimal, an extra column; and the form that the next byte says: lines to pass over, the
//! separator, whether there is a header, the decimal mark, the format of the times, columns with
//! the types of the ends, and a value that stands for none.
//!
//! Where the text may be more than one table, each is read by the call that its refusal or its note
//! has for it, and leaves nothing open.
//!
//! The rows, the refusals and their lines are the same when every row is left to the general
//! parser, and none is read 8 bytes at a time.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource, Pages};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_ingest::hooks::{each_reading_is_read, without_fast_rows};
use everygraph_ingest::text::{
    Batch, Decimal, Delimiter, Header, IdType, Ids, OnInvalid, Summary, TextError, TextOptions,
    TextReader, TimeFormat, TimeUnit,
};

/// The budget the reader is opened within, below which no allocation passes the 64 MiB
/// that a run refuses.
const LEDGER: u64 = 64 << 20;

/// The most that is read of what an input decodes to, in bytes and in lines that are not
/// empty: a legal input of 8 KB may decode to 268 MB, and a run has 10 seconds. The bytes
/// fill the window of 32 MiB that the reader parses at a time.
const DECODED: usize = 34 << 20;
const LINES: usize = 1 << 20;

pub const TARGET: Target = Target {
    name: "text",
    run,
    // Work: lines read, over one pass or two. A zstd block of 4 bytes (an RLE block) may
    // decode to 128 KiB, a line per byte (RFC 8878 § 3.1.1.2), and DEFLATE expands less.
    // Heap: what decompresses the input is counted by the ledger: a valid frame of 1 KB
    // may need 50 MB of it (corpus entry bd7466d2…: a window of 120 MiB and 19 MB of line
    // ends), and one that needs more than `LEDGER` is refused. Beside it, `read` holds the
    // text of a window of 32 MiB while it doubles (`TUNING` in `text/tuning.rs`), then the
    // rows of a piece of 4 MiB or a chunk of plain text.
    work: Linear {
        per_byte: 1 << 16,
        fixed: 1 << 16,
    },
    heap: Linear {
        per_byte: 0,
        fixed: 64 << 20,
    },
    file: None,
};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// zstd frames (RFC 8878 § 3.1.1): magic, a frame header with a window descriptor and
/// no content size, then raw blocks of at most 255 bytes, the last one marked.
fn zstd(bytes: &[u8]) -> Vec<u8> {
    let Some((&shape, rest)) = bytes.split_first() else {
        return Vec::new();
    };
    let frames = usize::from(shape % 4) + 1;
    let mut out = Vec::new();
    for (i, piece) in rest.chunks(rest.len().div_ceil(frames).max(1)).enumerate() {
        let Some((&window, content)) = piece.split_first() else {
            continue;
        };
        out.extend_from_slice(&[0x28, 0xb5, 0x2f, 0xfd, 0x00, window]);
        let blocks: Vec<&[u8]> = content.chunks(255).collect();
        for (j, block) in blocks.iter().enumerate() {
            let last = u32::from(j + 1 == blocks.len());
            let header = last | (block.len() as u32) << 3;
            out.extend_from_slice(&header.to_le_bytes()[..3]);
            out.extend_from_slice(block);
        }
        if blocks.is_empty() {
            out.extend_from_slice(&[1, 0, 0]);
        }
        // A skippable frame between some frames, as `pzstd` writes.
        if i % 2 == 1 {
            out.extend_from_slice(&[0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0]);
        }
    }
    out
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    let bit = |k: u32| ((mode / 3) >> k) & 1 == 1;
    let (form, rest) = match rest.split_first() {
        Some((&form, rest)) if bit(6) => (form, rest),
        _ => (0, rest),
    };
    let input = match mode % 3 {
        0 => rest.to_vec(),
        1 => gzip(rest),
        _ => zstd(rest),
    };
    let options = TextOptions {
        skip_lines: u64::from(form % 3),
        delimiter: [
            Delimiter::Auto,
            Delimiter::Whitespace,
            Delimiter::Byte(b';'),
        ][usize::from(form / 3 % 3)],
        header: [Header::Auto, Header::Present, Header::Absent][usize::from(form / 9 % 3)],
        decimal: [None, Some(Decimal::Comma), Some(Decimal::Point)][usize::from(form / 27 % 3)],
        time_format: (form >= 81)
            .then(|| TimeFormat::new("%d/%m/%Y").expect("a day, a month and a year")),
        comments: !bit(0),
        types: (form >= 162).then(|| ["1", "3"].map(str::to_owned)),
        missing: ["-", "NA"].into_iter().filter(|_| form >= 243).collect(),
        weight: bit(1).then(|| "3".to_owned()),
        time: bit(1).then(|| "4".to_owned()),
        time_unit: (bit(1) && bit(2)).then_some(TimeUnit::Milliseconds),
        ids: match (bit(2), bit(4)) {
            (true, true) => IdType::Hex,
            (true, false) => IdType::Integer,
            (false, _) => IdType::Auto,
        },
        extra: if bit(5) {
            vec!["3".to_owned()]
        } else {
            Vec::new()
        },
        on_invalid: if bit(3) {
            OnInvalid::Skip
        } else {
            OnInvalid::Refuse
        },
        ..TextOptions::default()
    };
    let ledger = Arc::new(Budget::new(LEDGER));
    read(input, &options, &Memory::from(Arc::clone(&ledger)), seen);
    seen.counted(ledger.peak());
}

/// A plain copy that failed, or that passed [`DECODED`] or [`LINES`].
struct Stopped;

impl From<TextError> for Stopped {
    fn from(_: TextError) -> Self {
        Self
    }
}

/// Reads `input` with `options` in every way the reader offers, within `memory`.
fn read(input: Vec<u8>, options: &TextOptions, memory: &Memory, seen: &mut Outcome) {
    let readings = each_reading_is_read(&MemorySource::new(&input[..]), options, memory);
    seen.see(&readings.expect("a call gives its table"));
    let source = MemorySource::new(input);
    let Ok(reader) = TextReader::open_within(source, options, memory) else {
        return;
    };
    // The plain copy that a build makes of a compressed input.
    let (mut copied, mut lines, mut ends) = (0, 0, 0);
    let mut last = b'\n';
    let copy = reader.decompress_into(memory, false, |piece, _| {
        copied += piece.len();
        for line in piece.split(|&b| b == b'\n') {
            lines += usize::from(!line.is_empty());
            ends += 1;
        }
        ends -= 1;
        last = *piece.last().expect("a piece is not empty");
        if copied > DECODED || lines > LINES {
            return Err(Stopped);
        }
        Ok(())
    });
    seen.see(&(copy.is_ok(), copied));
    if copied > DECODED || lines > LINES {
        return;
    }
    let first = pass(&reader, seen);
    // The lines of the copy, the last one with or without its end.
    let of_copy = ends + u64::from(last != b'\n');
    let of_pass = match &first {
        Ok((summary, _)) => Some(summary.lines),
        Err(TextError::InvalidRows(summary)) => Some(summary.lines),
        Err(_) => None,
    };
    if let (Ok(()), Some(of_pass)) = (&copy, of_pass) {
        assert_eq!(of_pass, of_copy, "lines read, and lines of the plain copy");
    }
    seen.see(&first);
    // Plain text block by block, piece by piece, as a build reads it: the same counts.
    if let Ok(Some(blocks)) = reader.blocks() {
        let mut buffers = reader.block_buffers(Pages::HEAP);
        let tallies: Option<Vec<_>> = (0..blocks)
            .map(|b| {
                reader
                    .read_block_into(b, &mut buffers)
                    .ok()
                    .map(|p| p.tally())
            })
            .collect();
        let by_blocks = tallies.map(|t| reader.summarize(t));
        if let (Some(Ok(by_blocks)), Ok(first)) = (by_blocks, &first) {
            assert_eq!(by_blocks, first.0);
        }
    }
    // A second pass gives the same, whichever parser reads the rows: a `ByteSource` is
    // re-readable.
    if copied <= DECODED / 8 {
        let general = pass(&without_fast_rows(reader), seen);
        assert_eq!(format!("{first:?}"), format!("{general:?}"));
    }
}

/// The counts of a read, and the digest of its rows.
fn pass(
    reader: &TextReader<MemorySource<Vec<u8>>>,
    seen: &mut Outcome,
) -> Result<(Summary, u64), TextError> {
    let read = reader.read(digest)?;
    seen.work(usize::try_from(read.summary.lines).unwrap_or(usize::MAX));
    // As of one batch of all the rows: the two parsers do not cut the pieces alike.
    let rows = (read.batches.iter()).fold(0_u64, |all, &(rows, shift)| {
        all.wrapping_mul(shift).wrapping_add(rows)
    });
    Ok((read.summary, rows))
}

/// The digest of the rows of `batch`, a polynomial of their hashes, and what the digest of
/// the rows before them is multiplied by.
fn digest(batch: Batch) -> (u64, u64) {
    const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;
    let id = |ids: &Ids, row: usize, h: &mut DefaultHasher| match ids {
        Ids::Integer(ids) => ids[row].hash(h),
        Ids::Signed(ids) => ids[row].hash(h),
        Ids::String(ids) => ids.get(row).hash(h),
    };
    (0..batch.len()).fold((0, 1), |(rows, shift), row| {
        let mut h = DefaultHasher::new();
        id(&batch.source, row, &mut h);
        id(&batch.target, row, &mut h);
        batch.weight.as_ref().map(|w| w[row].to_bits()).hash(&mut h);
        batch.time.as_ref().map(|t| t[row]).hash(&mut h);
        for column in batch.types.iter().flatten().chain(&batch.extra) {
            column.get(row).hash(&mut h);
        }
        let rows = rows.wrapping_mul(FACTOR).wrapping_add(h.finish());
        (rows, shift.wrapping_mul(FACTOR))
    })
}
