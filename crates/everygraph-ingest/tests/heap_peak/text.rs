// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text reader: its layout sample, its blocks and its reads.

use everygraph_core::widen;

use crate::counting::peak_of;
use crate::zstd::raw_frame;
use crate::{alone, counting, ledger, scope, support};

/// A read of the whole text parses each piece in batches of at most a piece's rows, and
/// reserves no row for a blank line: a zstd frame of a few hundred bytes decodes to
/// megabytes of line ends (the fuzz find `crash-0e6c4bb9…`, now in the `text` corpus),
/// and a row of 16 bytes for each of them held 55.8 MB. 3 MiB of line ends, plain and in
/// a frame, and 4 MiB of short rows: the read holds less than twice the text, and the
/// decoder.
#[test]
fn a_read_reserves_rows_for_the_lines_that_hold_them_a_batch_at_a_time() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource};
    use everygraph_ingest::text::{TextOptions, TextReader};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let mut blank = b"1 2\n".to_vec();
        blank.resize(3 << 20, b'\n');
        blank.extend_from_slice(b"3 4\n");
        let short = b"1 2\n".repeat(1 << 20);
        for (what, text, compressed) in [
            ("blank lines", blank.clone(), false),
            ("blank lines in a zstd frame", raw_frame(0x88, &blank), true),
            ("short rows", short, false),
        ] {
            let plain = widen(if compressed { blank.len() } else { text.len() });
            let mut rows = 0;
            let ((), held) = peak_of(|| {
                let reader = TextReader::open_within(
                    MemorySource::new(&text[..]),
                    &TextOptions::default(),
                    &Memory::unlimited(),
                );
                rows = reader.unwrap().read(|b| b.len()).unwrap().summary.rows;
            });
            assert!(rows >= 2, "{what}");
            // The decoder of a frame keeps up to its content in a ring that grows by doubling.
            let decoder = if compressed { 8 << 20 } else { 0 };
            assert!(
                held < 2 * plain + decoder,
                "{what}: {held} bytes held for {plain} bytes of text"
            );
        }
    });
}

/// The sample a text's layout is settled from is held within the ledger that
/// `TextReader::open_within` is given: 64 KiB for short lines; for rows of 700 kB, or one
/// row and line ends, two of the longest lines, with the sample before it while it is
/// copied; and for gzip and zstd of the same, what the source is read through: the
/// header of a gzip member with its longest fields, and the window of each zstd frame
/// the sample reaches (a frame of 1 KiB, then one of 8 MiB). A ledger one byte below
/// what the open took refuses it. The open gives back all it took but what the names of
/// a header hold (500,000 columns in one case): that stays reserved until the reader is
/// dropped.
#[test]
fn the_layout_sample_of_a_text_stays_within_its_ledger() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::build::BuildError;
    use everygraph_ingest::text::{TextError, TextOptions, TextReader};
    use flate2::{Compression, GzBuilder};
    use std::io::Write;

    /// The small vectors of the layout found: the positions of its columns.
    const UNRESERVED: u64 = 8 << 10;

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let long = |first: &str| format!("{first}{}\n", "7".repeat(700_000));
        let short: String = (0..40_000).map(|i| format!("{i} {}\n", i + 1)).collect();
        let long = [long("1 2"), long("2 3"), long("3 4")].concat();
        let blank = format!("1 2\n{}", "\n".repeat(3 << 20));
        let gzip = |text: &str| support::gzip(text.as_bytes());
        let zstd = |text: &str| {
            ruzstd::encoding::compress_to_vec(
                text.as_bytes(),
                ruzstd::encoding::CompressionLevel::Fastest,
            )
        };
        let long_header = {
            let longest = |b: u8| vec![b; usize::from(u16::MAX)];
            let mut encoder = GzBuilder::new()
                .extra(longest(7))
                .filename(longest(b'n'))
                .comment(longest(b'c'))
                .write(Vec::new(), Compression::fast());
            encoder.write_all(long.as_bytes()).unwrap();
            encoder.finish().unwrap()
        };
        // A header of 500,000 names, the edge from the first column to the last, and two
        // rows of as many fields: the reader keeps the names of the two columns used.
        let header = format!("from,{}to\n", "a,".repeat(499_998));
        let line = |field: &str| format!("{}{field}\n", format!("{field},").repeat(499_999));
        let wide = [header, line("7"), line("7")].concat();
        // The header has no name that says it: the columns of the rows do.
        let words = format!("{}a\n", "a,".repeat(999));
        let line = |field: &str| format!("{}{field}\n", format!("{field},").repeat(999));
        let guessed = [words, line("7").repeat(200)].concat();
        let two_windows = [raw_frame(0x00, b"1 2\n"), raw_frame(0x68, long.as_bytes())].concat();
        let cases = [
            ("a header of many columns", wide.into_bytes(), 0),
            ("a header by its rows", guessed.into_bytes(), 0),
            ("short lines", short.clone().into_bytes(), (64 << 10) + 1),
            ("long lines", long.clone().into_bytes(), (3 << 20) + 2),
            // One row in the sample at its largest, after 3 Mi empty lines: the layout
            // keeps no list of its lines.
            ("a row and line ends", blank.into_bytes(), (3 << 20) + 2),
            ("gzip, short lines", gzip(&short), 0),
            ("gzip, long lines", gzip(&long), 0),
            ("zstd, short lines", zstd(&short), 0),
            ("zstd, long lines", zstd(&long), 0),
            ("zstd, a small window then a large one", two_windows, 0),
            ("gzip, the longest header fields", long_header, 0),
        ];
        for (name, bytes, sample) in cases {
            let open = |limit: Option<u64>| {
                let ledger = std::sync::Arc::new(ledger::Ledger::new(limit, Pages::HEAP, None));
                let memory = Memory::from(ledger.clone());
                counting::start();
                let opened = TextReader::open_within(
                    MemorySource::new(bytes.as_slice()),
                    &TextOptions::default(),
                    &memory,
                );
                let phases = counting::untracked_by_phase();
                // What the names of a header hold, which the reader keeps reserved.
                let names = opened
                    .as_ref()
                    .ok()
                    .and_then(|r| r.layout().header.as_ref());
                let kept = names.map_or(0, |names| {
                    names.capacity() * size_of::<String>()
                        + names.iter().map(String::capacity).sum::<usize>()
                });
                assert_eq!(ledger.budget().used(), widen(kept), "{name}");
                let opened = opened.map(drop);
                assert_eq!(ledger.budget().used(), 0, "{name}");
                (opened, ledger.budget().peak(), phases, kept)
            };
            let (opened, peak, phases, kept) = open(None);
            opened.unwrap();
            assert_eq!(kept > 0, name.starts_with("a header"), "{name}");
            #[expect(clippy::print_stderr, reason = "the bytes are the test's report")]
            {
                eprintln!(
                    "{name}: ledger peak {peak} B, beyond the ledger by phase {phases:?}, kept {kept} B"
                );
            }
            for (phase, beyond) in phases {
                assert!(
                    beyond <= UNRESERVED,
                    "{name}: {beyond} B beyond the ledger in {phase:?}"
                );
            }
            // Beside it are the places of the first rows and of their fields, then the check of these
            // rows: a row, up to twice its line, and the first problems.
            if sample > 0 {
                let row = if name == "long lines" { 1 << 20 } else { 0 };
                let line = row + (12 << 10);
                assert!((sample..sample + line).contains(&peak), "{name}: {peak} B");
            }
            assert!(open(Some(peak)).0.is_ok(), "{name}");
            let refused = open(Some(peak - 1)).0.expect_err("a ledger one byte short");
            assert!(matches!(refused, TextError::Budget(_)), "{name}: {refused}");
            // To a build that opens its input so, a refusal for memory too: not an input
            // that cannot be read.
            assert!(
                matches!(BuildError::from(refused), BuildError::Budget(_)),
                "{name}"
            );
        }
    });
}

/// A block is parsed in the buffers made for it, whatever its lines
/// (`TextReader::read_block_into`): a line of 200,000 fields keeps the fields up to the
/// highest column used, not a place for each (4.8 MB a line), and where that is the last
/// one, the buffers have the places.
#[test]
fn a_line_of_many_fields_is_parsed_in_the_buffers_of_its_block() {
    let _alone = alone();
    use everygraph_core::{Memory, MemorySource, Pages};
    use everygraph_ingest::text::{TextOptions, TextReader};

    if cfg!(miri) {
        return;
    }
    scope(|| {
        let row: Vec<String> = (0..200_000).map(|i| (i % 10).to_string()).collect();
        let row = row.join(" ");
        let text = format!("{row}\n{row}\n{row}\n");
        for target in [None, Some("200000".to_owned())] {
            let options = TextOptions {
                target,
                ..TextOptions::default()
            };
            let reader = TextReader::open_within(
                MemorySource::new(text.as_bytes()),
                &options,
                &Memory::unlimited(),
            )
            .unwrap();
            let mut rows = 0;
            let ((), heap) = peak_of(|| {
                let mut buffers = reader.block_buffers(Pages::HEAP);
                for block in 0..reader.blocks().unwrap().unwrap() {
                    let mut pieces = reader.read_block_into(block, &mut buffers).unwrap();
                    while let Some(batch) = pieces.next() {
                        rows += batch.len();
                    }
                }
            });
            assert_eq!(rows, 3);
            let counted = reader.block_memory();
            assert!(
                (counted..counted + (4 << 10)).contains(&heap),
                "{heap} bytes, {counted} counted"
            );
        }
    });
}
