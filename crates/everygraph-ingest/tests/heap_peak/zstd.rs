// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The zstd decoder of the text and Parquet readers.

use everygraph_core::{Memory, MemorySource, Pages, widen};
use everygraph_ingest::text::{TextError, TextOptions, TextReader};

use crate::counting::peak_of;
use crate::{alone, counting, ledger, scope};

/// A zstd frame (RFC 8878 § 3.1.1) of the header `header` after its magic number and
/// of `blocks`, each its type (0 raw, 1 RLE, 2 compressed), the size its header
/// declares and its content.
pub(crate) fn zstd_frame(header: &[u8], blocks: &[(u32, usize, &[u8])]) -> Vec<u8> {
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd];
    frame.extend_from_slice(header);
    for (i, &(kind, size, content)) in blocks.iter().enumerate() {
        let last = u32::from(i + 1 == blocks.len());
        let header = last | kind << 1 | u32::try_from(size).unwrap() << 3;
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(content);
    }
    frame
}

/// A zstd frame holding `text` in raw blocks of 128 KiB, with the window descriptor
/// `window` (exponent `window >> 3` above 2^10, mantissa `window & 7`).
pub(crate) fn raw_frame(window: u8, text: &[u8]) -> Vec<u8> {
    let blocks: Vec<_> = text.chunks(128 << 10).map(|b| (0, b.len(), b)).collect();
    zstd_frame(&[0x00, window], &blocks)
}

/// The content of a compressed zstd block of `n` sequences and no literals (RFC 8878
/// § 3.1.1.3): each code in RLE mode, of 0 literals, offset value 1 and a match of 3
/// bytes, so that a sequence takes no bit; its offset is the second or the first
/// repeated one in turn, 4 then 1.
pub(crate) fn matches(n: u32) -> Vec<u8> {
    let mut block = vec![0];
    match n {
        0..128 => block.push(u8::try_from(n).unwrap()),
        128..0x7F00 => block.extend(u16::try_from(n + 0x8000).unwrap().to_be_bytes()),
        _ => {
            block.push(255);
            block.extend(u16::try_from(n - 0x7F00).unwrap().to_le_bytes());
        }
    }
    block.extend([0x54, 0, 0, 0, 1]);
    block
}

/// The content of a compressed zstd block of 128 KiB whose literals declare 131,057
/// bytes in four Huffman streams (RFC 8878 § 3.1.1.3.1) of all ones, in codes of one
/// bit (weights `[0x80, 0x10]`): `ruzstd` 0.9.1 decodes 1,048,460 literals before it
/// refuses their count.
pub(crate) fn huffman_overrun() -> Vec<u8> {
    let (regenerated, compressed) = (131_057_u64, 131_066_u64);
    let header = 2 | 3 << 2 | regenerated << 4 | compressed << 22;
    let mut block = header.to_le_bytes()[..5].to_vec();
    block.extend([0x80, 0x10]);
    let streams = 131_066 - 2 - 6;
    for _ in 0..3 {
        block.extend(u16::try_from(streams / 4).unwrap().to_le_bytes());
    }
    block.resize(block.len() + streams, 0xFF);
    block.push(0);
    block
}

/// The content of a compressed zstd block of 128 KiB of no literals and one sequence,
/// whose table of literal lengths (RFC 8878 § 4.1.1) runs zeros to the block's end:
/// `ruzstd` 0.9.1 lists a count for each before it refuses the table.
pub(crate) fn zero_runs() -> Vec<u8> {
    let mut block = vec![0x00, 0x01, 0x80, 0x10, 0xFE];
    block.resize(128 << 10, 0xFF);
    block
}

/// The content of a compressed zstd block that decodes to 294,916 bytes, more than
/// twice the 128 KiB it may (RFC 8878 § 3.1.1.2.4): 98,303 literals and two sequences
/// of codes 34, 10 and 52 in RLE mode (literals, offset and match lengths), the first
/// of 32,768 literals and a match of 65,539 bytes, the second of 65,535 and 131,074, at
/// offset 1,021. `ruzstd` 0.9.1 refuses the block after it holds its output.
pub(crate) fn overshoot() -> Vec<u8> {
    let literals = 98_303_u32;
    let mut block = (3 << 2 | literals << 4).to_le_bytes()[..3].to_vec();
    block.resize(3 + 98_303, b'x');
    block.extend([2, 0x54, 34, 10, 52]);
    // Each sequence's extra bits, offset's first, are read from the end of the stream,
    // the first sequence's first, down to a final 1.
    let second = u128::from(32_767_u16) | 0xFFFF << 15;
    let bits = second | 1 << 82;
    block.extend(&bits.to_le_bytes()[..11]);
    block
}

/// A zstd frame holding `text` with a window of 128 MiB (`0x88`), the most `ruzstd`
/// accepts.
pub(crate) fn frame_with_a_large_window(text: &[u8]) -> Vec<u8> {
    raw_frame(0x88, text)
}

/// `ruzstd` 0.9.1 reserves a frame's declared window when a decoder is reused for
/// another frame (`DecodeBuffer::reset`), not when a decoder is new: a reader that
/// reused decoders would request up to 128 MiB per frame decoded at once, outside the
/// ledger. The reader makes a decoder per frame; this fails if it reuses
/// one.
#[test]
fn zstd_frames_that_declare_a_large_window_do_not_get_it() {
    let _alone = alone();
    use std::io::Read;

    use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let one = frame_with_a_large_window(b"1 2\n");
        // What ruzstd does, pinned: if this changes, the reasoning above is to be redone.
        let ((), fresh) = peak_of(|| {
            let mut text = Vec::new();
            StreamingDecoder::new(one.as_slice())
                .unwrap()
                .read_to_end(&mut text)
                .unwrap();
            assert_eq!(text, b"1 2\n");
        });
        let ((), reused) = peak_of(|| {
            let mut decoder = FrameDecoder::new();
            decoder.reset(one.as_slice()).unwrap();
            decoder.reset(one.as_slice()).unwrap();
        });
        assert!(fresh < 1 << 20, "a new decoder took {fresh} bytes");
        assert!(
            reused >= 128 << 20,
            "a reused decoder took only {reused} bytes"
        );
        // The reader, on many such frames, which it decodes in parallel groups.
        let frames: Vec<u8> = (0..64)
            .flat_map(|i| frame_with_a_large_window(format!("{i} {}\n", i + 1).as_bytes()))
            .collect();
        let mut rows = 0;
        let ((), reader) = peak_of(|| {
            let text = TextReader::open_within(
                MemorySource::new(frames),
                &TextOptions::default(),
                &Memory::unlimited(),
            )
            .unwrap();
            rows = text.read(|batch| batch.len()).unwrap().summary.rows;
        });
        assert_eq!(rows, 64);
        assert!(reader < 16 << 20, "the reader took {reader} bytes");
    });
}

/// `ruzstd` 0.9.1 takes the size that the literals of a block declare, up to 1 MiB, and
/// room for the sequences it declares, up to 98,047 of 12 bytes, whatever a block may
/// hold (128 KiB, of 3 bytes or more for each sequence): a decoder holds megabytes for a
/// frame of a few bytes that gives no row (the fuzz corpus entry `89775e72…`). The
/// reader walks the blocks of a frame before it makes a decoder for it, and refuses
/// these as damaged: it holds no more for them than for bytes it cannot read, also in
/// a read of many such frames.
#[test]
fn zstd_blocks_that_declare_more_than_they_hold_get_no_decoder() {
    let _alone = alone();
    use std::io::Read;

    use ruzstd::decoding::StreamingDecoder;

    if cfg!(miri) {
        return;
    }
    scope(|| {
        // A header with a dictionary id of 0, four empty raw blocks, then a compressed
        // block whose literals, one byte repeated, declare 805,926 bytes.
        let mut literals = vec![0x28, 0xb5, 0x2f, 0xfd, 0x5b];
        literals.extend_from_slice(&[0; 19]);
        literals.extend_from_slice(&[0x2d, 0, 0, 0x6d, 0xc2, 0xc4, 0, 0]);
        // A window of 128 KiB, then a compressed block of no literals and 98,047
        // sequences.
        let sequences = [
            0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x38, 0x65, 0, 0, 0, 0xff, 0xff, 0xff, 0, 0x11, 0x22,
            0x33, 0x44, 0x55, 0x66, 0x77,
        ];
        // What ruzstd does, pinned: if this changes, the walk's checks are to be thought
        // again.
        let decode = |frame: &[u8]| {
            peak_of(|| {
                let mut text = Vec::new();
                let mut decoder = StreamingDecoder::new(frame).unwrap();
                decoder.read_to_end(&mut text).map(|_| text.len())
            })
        };
        let (decoded, decoder) = decode(&literals);
        assert_eq!(decoded.unwrap(), 805_926);
        assert!(decoder > 1 << 20, "a decoder took only {decoder} bytes");
        let (decoded, decoder) = decode(&sequences);
        assert!(decoded.is_err());
        assert!(decoder > 1 << 20, "a decoder took only {decoder} bytes");
        for frame in [&literals[..], &sequences[..]] {
            let (opened, reader) = peak_of(|| {
                TextReader::open_within(
                    MemorySource::new(frame),
                    &TextOptions::default(),
                    &Memory::unlimited(),
                )
                .map(drop)
            });
            assert!(
                matches!(opened, Err(TextError::Damaged { .. })),
                "{opened:?}"
            );
            // The sample of 64 KiB that the layout is settled from.
            assert!(reader < 72 << 10, "the reader took {reader} bytes");
        }
        // A frame the reader opens, then such frames, which a read would decode on
        // every thread at once.
        let valid = raw_frame(0x88, &b"1 2\n".repeat(600_000));
        for copies in [8, 512] {
            let mut bytes = valid.clone();
            for _ in 0..copies {
                bytes.extend_from_slice(&sequences);
            }
            let reader = TextReader::open_within(
                MemorySource::new(bytes),
                &TextOptions::default(),
                &Memory::unlimited(),
            );
            let reader = reader.unwrap();
            let (read, held) = peak_of(|| reader.read(|batch| batch.len()).map(drop));
            assert!(matches!(read, Err(TextError::Damaged { .. })), "{read:?}");
            assert!(
                held < 4 << 10,
                "{copies} frames: the read took {held} bytes"
            );
        }
    });
}

/// Gives `take` the plain copy of `bytes` made within `limit` bytes, and returns its
/// result and the most it reserved: it holds no more than it reserves, but for the lists
/// of a few entries of the reader and of the thread pool. The reader holds the names of its
/// header there as it does in the budget of a build (`hold_in`).
fn plain_copy(
    name: &str,
    bytes: &[u8],
    limit: Option<u64>,
    mut take: impl FnMut(&[u8]),
) -> (Result<(), TextError>, u64) {
    const UNRESERVED: u64 = 16 << 10;

    let ledger = std::sync::Arc::new(ledger::Ledger::new(limit, Pages::HEAP, None));
    let memory = Memory::from(ledger.clone());
    counting::start();
    let source = MemorySource::new(bytes);
    let copied =
        TextReader::open_within(source, &TextOptions::default(), &memory).and_then(|mut reader| {
            reader.hold_in(&memory)?;
            reader.decompress_into(&memory, false, |piece| {
                take(piece);
                Ok(())
            })
        });
    let phases = counting::untracked_by_phase();
    assert!(
        phases.iter().all(|p| p.1 <= UNRESERVED),
        "{name}: beyond the ledger {phases:?}"
    );
    assert_eq!(ledger.budget().used(), 0, "{name}");
    (copied, ledger.budget().peak())
}

/// A plain copy counts the names of its header, here of 200,000 columns, beside the frames
/// it decodes.
#[test]
fn a_plain_copy_counts_the_names_of_its_header() {
    let _alone = alone();

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let columns = 200_000;
        let names = (0..columns).flat_map(|i| format!(",c{i}").into_bytes());
        let mut text: Vec<u8> = b"source,target".iter().copied().chain(names).collect();
        text.extend(b"\n1,2");
        text.extend(b",3".repeat(columns));
        text.push(b'\n');
        let bytes = raw_frame(0x88, &text);
        let mut rest = &text[..];
        let (result, peak) = plain_copy("a wide header", &bytes, None, |piece| {
            rest = rest.strip_prefix(piece).expect("the text of the frame");
        });
        result.unwrap();
        assert!(
            rest.is_empty() && peak > widen(columns) * 24,
            "{peak} bytes reserved"
        );
    });
}

/// A plain copy of many tiny frames: it counts the lists of its groups, the last one's
/// until the next is made (100,000 empty frames, more than one group in 16 MiB), and a
/// group decodes to 256 MiB and 64 KiB at most, whatever its frames expand to (5,000 of
/// 12 bytes that decode to 64 KiB each).
#[test]
fn a_group_of_tiny_zstd_frames_is_bounded_and_counted() {
    let _alone = alone();

    if cfg!(miri) {
        return;
    }
    let threads = 2;
    counting::scope(threads.try_into().unwrap(), || {
        let rows = raw_frame(0x88, b"1 2\n");
        let mut empty = rows.clone();
        for _ in 0..100_000 {
            empty.extend(zstd_frame(&[0, 0], &[(0, 0, b"")]));
        }
        let mut copied = Vec::new();
        let (result, _) = plain_copy("empty frames", &empty, Some(16 << 20), |piece| {
            copied.extend_from_slice(piece);
        });
        result.unwrap();
        assert_eq!(copied, b"1 2\n");

        let line_ends = zstd_frame(&[0, 0x30], &[(1, 64 << 10, b"\n")]);
        let bytes = [rows, line_ends.repeat(5_000)].concat();
        let mut len = 0;
        let (result, peak) = plain_copy("frames of line ends", &bytes, None, |piece| {
            len += piece.len();
        });
        result.unwrap();
        assert_eq!(len, 4 + (5_000 << 16));
        let decoders = threads as u64 * (4 << 20);
        assert!(peak < (257 << 20) + decoders, "{peak} bytes reserved");
    });
}

/// A plain copy holds what its ledger counts, whatever the frames of its input: a frame
/// of a window of 120 MiB and about 1 KB that decodes to 19 MB, which the `zstd` command
/// decodes too; frames of 1,926 bytes whose decoders would each keep 60 MiB, which are not
/// decoded at once; frames of rows, in groups; frames that decode to more than a group
/// lets them, streamed between those that do not. It gives the text of the frames in any
/// ledger from its least on, and is refused for memory one byte below.
#[test]
fn a_plain_copy_of_zstd_frames_holds_what_its_ledger_counts() {
    let _alone = alone();

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let rows = |from: usize, n: usize| -> Vec<u8> {
            let lines = (from..from + n).flat_map(|i| format!("{i} {}\n", i + 1).into_bytes());
            lines.collect()
        };
        let line_ends = |window, blocks| {
            let frame = zstd_frame(&[0, window], &vec![(1, 128 << 10, &b"\n"[..]); blocks]);
            (frame, vec![b'\n'; blocks << 17])
        };
        let of_rows = |from, n| {
            let text = rows(from, n);
            (raw_frame(0x88, &text), text)
        };
        // Four blocks of 64 KiB in about 60 bytes: more than a frame of a group may
        // decode to, 16 times its size and 64 KiB, in a window of 64 KiB, which may.
        let past_cap = || {
            let block = matches(21_844);
            let mut blocks = vec![(2, block.len(), &block[..]); 5];
            blocks[0] = (0, 4, b"1 2\n");
            let frame = zstd_frame(&[0, 0x30], &blocks);
            let mut text = Vec::new();
            let mut decoder = ruzstd::decoding::StreamingDecoder::new(frame.as_slice()).unwrap();
            std::io::Read::read_to_end(&mut decoder, &mut text).unwrap();
            assert!(text.len() > 16 * frame.len() + (64 << 10));
            (frame, text)
        };
        let cases = [
            (
                "a large window",
                vec![of_rows(0, 3), line_ends(0x87, 145)],
                96 << 20,
            ),
            (
                "many large windows",
                [vec![of_rows(0, 3)], vec![line_ends(0x88, 480); 8]].concat(),
                128 << 20,
            ),
            (
                "groups of rows",
                (0..64).map(|i| of_rows(i * 50_000, 50_000)).collect(),
                u64::MAX,
            ),
            (
                "past the cap of a group",
                (0..32)
                    .flat_map(|i| [of_rows(i * 1_000, 1_000), past_cap()])
                    .collect(),
                u64::MAX,
            ),
        ];
        for (name, frames, most) in cases {
            let bytes: Vec<u8> = frames.iter().flat_map(|f| f.0.clone()).collect();
            let text: Vec<u8> = frames.into_iter().flat_map(|f| f.1).collect();
            let copy = |limit: Option<u64>| {
                let mut at = 0;
                let (copied, peak) = plain_copy(name, &bytes, limit, |piece| {
                    assert!(text[at..].starts_with(piece), "{name}: at byte {at}");
                    at += piece.len();
                });
                assert!(copied.is_err() || at == text.len(), "{name}: {at} bytes");
                (copied, peak)
            };
            let (copied, peak) = copy(None);
            copied.unwrap();
            assert!(peak <= most, "{name}: {peak} bytes reserved");
            // The least ledger that completes.
            let (mut refused, mut enough) = (0, peak);
            while refused + 1 < enough {
                let limit = refused + (enough - refused) / 2;
                match copy(Some(limit)).0 {
                    Ok(()) => enough = limit,
                    Err(TextError::Budget(_)) => refused = limit,
                    Err(e) => panic!("{name}: {e}"),
                }
            }
            #[expect(clippy::print_stderr, reason = "the bytes are the test's report")]
            {
                eprintln!("{name}: peak {peak} B, least {enough} B");
            }
        }
    });
}

/// The text reader holds no more than it reserves for a zstd frame whose Huffman
/// literals run past their count, or whose table runs zeros to the end of its block,
/// alone or after a frame of rows: [`TextReader::open_within`] refuses the frame as
/// damaged with at most 8 KiB beyond its ledger.
///
/// [`TextReader::open_within`]: everygraph_ingest::text::TextReader::open_within
#[test]
fn damaged_zstd_tables_hold_no_more_than_the_text_reader_reserves() {
    let _alone = alone();

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let lead = raw_frame(0x88, b"1 2\n2 3\n");
        for (name, block) in [
            ("Huffman literals", huffman_overrun()),
            ("runs of zeros", zero_runs()),
        ] {
            let frame = zstd_frame(&[0x00, 0x88], &[(2, block.len(), &block)]);
            for (place, bytes) in [
                ("alone", frame.clone()),
                ("after rows", [lead.clone(), frame].concat()),
            ] {
                let ledger = std::sync::Arc::new(ledger::Ledger::new(None, Pages::HEAP, None));
                let memory = Memory::from(ledger.clone());
                counting::start();
                let opened = TextReader::open_within(
                    MemorySource::new(bytes),
                    &TextOptions::default(),
                    &memory,
                );
                let phases = counting::untracked_by_phase();
                assert!(
                    matches!(opened, Err(TextError::Damaged { .. })),
                    "{name}, {place}: {:?}",
                    opened.map(drop)
                );
                assert!(
                    phases.iter().all(|p| p.1 <= 8 << 10),
                    "{name}, {place}: beyond the ledger {phases:?}"
                );
            }
        }
    });
}

/// What `ruzstd` 0.9.1 holds to decode a frame, alone, stays within what both readers
/// reserve for it (`zstd_decoder`), on frames that drive its terms: in a window of
/// 9 MiB, its ring at its largest for valid blocks, with its old ring beside it; in
/// one of 4 MiB, its ring doubled by a block that passes 128 KiB; in one of 128 KiB,
/// its lists of sequences doubled, then the literals of a damaged block; and the tables
/// of a frame of `ruzstd`'s own encoder. The first three come within less than the
/// terms they drive of the bound: without one of them, the bound is below them.
#[test]
fn a_zstd_decoder_holds_no_more_than_its_bound() {
    let _alone = alone();
    use everygraph_ingest::hooks::zstd_decoder;
    use ruzstd::decoding::StreamingDecoder;

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let text: Vec<u8> = (0..1_000_000_u64)
            .flat_map(|i| format!("{i} {}\n", i * 7_919 % 1_000_003).into_bytes())
            .collect();
        let ring = raw_frame(0x69, &text[..73 << 17]);
        let (first, second) = (matches(43_689), matches(43_690));
        let (overshoot, overrun) = (overshoot(), huffman_overrun());
        let mut past = vec![(0, 128 << 10, &text[..128 << 10]); 32];
        past.push((2, overshoot.len(), &overshoot[..]));
        let lists = [
            (0, 15, &b"abcdefghijklmno"[..]),
            (2, first.len(), &first[..]),
            (2, second.len(), &second[..]),
            (2, overrun.len(), &overrun[..]),
        ];
        let encoded = ruzstd::encoding::compress_to_vec(
            &text[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        // The window of a frame that is not one segment (RFC 8878 § 3.1.1.1.2).
        assert_eq!(encoded[4] & 0x20, 0);
        let base = 1_u64 << (10 + (encoded[5] >> 3));
        let window = base + base / 8 * u64::from(encoded[5] & 7);
        // The least term each case drives that the bound less it is below the peak: the
        // old ring less the damaged literals, 5.25 MiB; the ring's growth past the
        // window, 4 MiB; the ring of a window of 128 KiB, 768 KiB.
        for (name, frame, history, within) in [
            ("the ring", ring, 9 << 20, Some(5 << 20)),
            (
                "a block past 128 KiB",
                zstd_frame(&[0x00, 0x60], &past),
                4 << 20,
                Some(2 << 20),
            ),
            (
                "the lists",
                zstd_frame(&[0x00, 0x38], &lists),
                128 << 10,
                Some(768 << 10),
            ),
            ("the tables", encoded, window, None),
        ] {
            let (decoded, peak) = peak_of(|| {
                let mut decoder = StreamingDecoder::new(frame.as_slice()).unwrap();
                std::io::copy(&mut decoder, &mut std::io::sink())
            });
            let bound = zstd_decoder(history, widen(frame.len()));
            #[expect(clippy::print_stderr, reason = "the peaks are the test's report")]
            {
                eprintln!("{name}: {decoded:?}, peak {peak} B, bound {bound} B");
            }
            assert_eq!(decoded.is_ok(), name == "the ring" || name == "the tables");
            assert!(peak <= bound, "{name}: {peak} B above {bound} B");
            if let Some(within) = within {
                assert!(bound - peak < within, "{name}: {peak} B, {bound} B");
            }
        }
    });
}
