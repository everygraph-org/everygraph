// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A quoted cell that holds line breaks is one cell, wherever a block of the text ends.

use std::num::NonZeroUsize;

use everygraph_core::{Memory, MemorySource, Pages, par};
use everygraph_ingest::hooks::{TextTuning, open_tuned};
use everygraph_ingest::text::{
    Delimiter, Format, Header, IdType, OnInvalid, ProblemKind, TextError, TextOptions, TextReader,
    fields,
};
use proptest::prelude::*;

use crate::text::{assert_same_everywhere, read, read_with, tunings};

fn table(separator: u8) -> TextOptions {
    TextOptions {
        delimiter: Delimiter::Byte(separator),
        header: Header::Absent,
        ids: IdType::String,
        extra: vec!["3".to_owned()],
        ..TextOptions::default()
    }
}

/// `cell` as a program that writes tables does it.
fn quoted(cell: &str) -> String {
    format!("\"{}\"", cell.replace('"', "\"\""))
}

/// The words of a cell, some of which look like the end of a cell or like a row.
fn note() -> impl Strategy<Value = String> {
    let words = prop::sample::select(vec![
        "a", "\n", "\r\n", "\"", ",", ";", "x,y,z\n", "\n\"", "\",\"", " ", "\r", "\"\n",
    ]);
    prop::collection::vec(words, 0..7).prop_map(|words| words.concat())
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(96))]

    /// A table with line breaks in its cells gives the rows of the table, at every place where
    /// a block may end; a tab in such a cell is the one thing that a table of tabs may not have.
    /// Without the search for a sure start, a block that starts inside a cell reads its lines
    /// as rows.
    #[test]
    fn a_table_with_line_breaks_in_its_cells_gives_its_rows(
        rows in prop::collection::vec((note(), 0..99_u32, note(), prop::bool::ANY), 1..12),
        separator in prop::sample::select(vec![b',', b';', b'\t']),
        end in prop::sample::select(vec!["\n", "\r\n"]),
        last_end in prop::bool::ANY,
    ) {
        let at = char::from(separator);
        let mut text = String::new();
        for (source, target, note, all) in &rows {
            let target = if *all { quoted(&target.to_string()) } else { target.to_string() };
            // A name is never empty.
            let source = quoted(&format!("n{source}"));
            text.push_str(&format!("{source}{at}{target}{at} {}{end}", quoted(note)));
        }
        if !last_end {
            text.truncate(text.len() - end.len());
        }
        let (_, found, summary) = read(text.as_bytes(), &table(separator));
        prop_assert_eq!(summary.invalid_rows, 0, "{:?}", summary.problems);
        let found: Vec<_> = found.into_iter().map(|r| (r.0, r.1, r.5[0].clone())).collect();
        let wanted: Vec<_> = (rows.into_iter())
            .map(|(source, target, note, _)| {
                (format!("n{source}"), target.to_string(), note.into_bytes())
            })
            .collect();
        prop_assert_eq!(found, wanted);
        prop_assert_eq!(summary.lines, text.lines().count() as u64);
        assert_same_everywhere(text.as_bytes(), &table(separator));
    }

    /// Quotes in any place, closed or not, and records longer than the longest: the same rows
    /// and the same invalid ones wherever a block ends.
    #[test]
    fn quotes_in_any_place_are_read_alike_wherever_a_block_ends(
        parts in prop::collection::vec(prop::sample::select(vec![
            "\"", "\"", "\"", "\"\"", ",", ",", "\n", "\n", "\r\n", "\r", " ", "\t", "a", "bc",
            "\"\n", ",\"\n", "\n\",\"\n", "a,b,c\n", "\"a\",\"b\",\"c\"\n",
            "-----------------------------------", "-,-,-,-,-,-,-,-,-,-\n",
        ]), 1..60),
        separator in prop::sample::select(vec![b',', b'\t']),
    ) {
        assert_same_everywhere(parts.concat().as_bytes(), &table(separator));
    }
}

/// Of a text whose every quote may open a cell and may close one, the blocks are read in any
/// order, more of them than the starts that are kept, and by many threads.
#[test]
fn a_text_that_says_only_at_its_start_what_its_quotes_are_is_read_in_any_order() {
    let rows = 90;
    let text = "a,b,\"\nc,d,\n\"\n".repeat(rows);
    let tuning = TextTuning {
        max_line: 40,
        ..tunings()[1]
    };
    let options = TextOptions {
        on_invalid: OnInvalid::Skip,
        ..table(b',')
    };
    let open = || open_tuned(MemorySource::new(text.as_bytes()), &options, tuning).unwrap();
    let reader = open();
    let blocks = reader.blocks().unwrap().unwrap();
    assert!(blocks > 2 * 256, "{blocks}");
    let mut buffers = reader.block_buffers(Pages::HEAP);
    let mut found = vec![0; blocks];
    for k in 0..blocks {
        // Far ones after near ones, and those before them again.
        let block = k * 389 % blocks;
        let mut pieces = reader.read_block_into(block, &mut buffers).unwrap();
        while let Some(batch) = pieces.next() {
            found[block] += batch.len();
        }
        assert_eq!(pieces.tally().rows(), found[block] as u64);
    }
    assert_eq!(found.iter().sum::<usize>(), rows);
    for threads in [1, 3, 8] {
        let threads = NonZeroUsize::new(threads).unwrap();
        let read = par::with_threads(threads, || open().read(|batch| batch.len()).unwrap());
        let read = read.unwrap();
        assert_eq!((read.summary.rows, read.summary.invalid_rows), (90, 0));
    }
}

/// A quote that nobody closes costs its own line, named where the quote is; a cell closed
/// before it does not hide that.
#[test]
fn a_quote_that_is_not_closed_costs_its_line() {
    let (_, found, summary) = read(b"a,b,\"c\nd\",\"e\nf,g,h\ni,j,k\n", &table(b','));
    let found: Vec<_> = found.into_iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(
        found,
        [("f", "g"), ("i", "j")].map(|(s, t)| (s.into(), t.into()))
    );
    let problem = &summary.problems[0];
    assert_eq!(
        (problem.line, problem.kind),
        (2, ProblemKind::UnclosedQuote)
    );
    assert_eq!(
        (problem.excerpt.as_slice(), &problem.span),
        (&b"d\",\"e"[..], &Some(3..5))
    );
    assert_eq!(summary.invalid_rows, 1);
}

/// A cell ends within the longest record or is none, also where that record ends at its closing
/// quote.
#[test]
fn a_cell_longer_than_the_longest_record_is_none() {
    for (len, after) in (60..90).flat_map(|len| [(len, ""), (len, "x")]) {
        let text = format!("a,b,\"{}\n\"{after}\nc,d,e\n", "-".repeat(len));
        let (_, found, summary) = read_with(
            text.as_bytes(),
            &TextOptions {
                on_invalid: OnInvalid::Skip,
                ..table(b',')
            },
            tunings()[7],
        )
        .unwrap();
        // The longest record has 80 bytes.
        let is_cell = after.is_empty() && "a,b,\"\n\"".len() + len <= 80;
        assert_eq!(found.len(), 1 + usize::from(is_cell), "{text}");
        if !is_cell && len < 70 {
            assert_eq!(
                summary.problems[0].kind,
                ProblemKind::UnclosedQuote,
                "{text}"
            );
        }
        assert_same_everywhere(text.as_bytes(), &table(b','));
    }
}

/// A `\r` in a quoted cell ends no line, also in a text that has no other; one between two
/// cells does, and is refused.
#[test]
fn a_carriage_return_in_a_cell_ends_no_line() {
    for text in ["a,b,\"\r\"", "a,b,\"x\r\ry\"\r", "\"a\"\"\r\",b,c"] {
        let (_, found, summary) = read(text.as_bytes(), &table(b','));
        assert_eq!((found.len(), summary.invalid_rows), (1, 0), "{text:?}");
        assert_same_everywhere(text.as_bytes(), &table(b','));
    }
    for text in ["a,b,c\rd,e,f", "\"a\",\"b\",\"c\"\r\"d\",\"e\",\"f\"\r"] {
        let source = MemorySource::new(text.as_bytes());
        let error = open_tuned(source, &table(b','), tunings()[7]).unwrap_err();
        assert!(
            matches!(error, TextError::Format(Format::CarriageReturns, _)),
            "{text:?}: {error:?}"
        );
    }
}

/// What is looked at for the layout holds a header and a row by each separator that the text
/// may have: a first record that one of them ends at its first line, and another a long way
/// after it, is read whole.
#[test]
fn a_long_first_record_is_whole_by_every_separator() {
    let note = "line\n".repeat(20_000);
    let text = format!("x|1;\"{note}\";z\ny|2;\"b\";c\n");
    let options = TextOptions {
        header: Header::Absent,
        ..TextOptions::default()
    };
    let source = MemorySource::new(text.as_bytes());
    let reader = TextReader::open_within(source, &options, &Memory::unlimited()).unwrap();
    let layout = reader.layout();
    assert_eq!(
        (layout.delimiter, layout.columns),
        (Delimiter::Byte(b';'), 3)
    );
    let read = reader.read(|batch| batch.len()).unwrap();
    assert_eq!((read.summary.rows, read.summary.invalid_rows), (2, 0));
}

/// A title that starts with a quote takes no line of a table of tabs with it, when a later
/// title ends with one.
#[test]
fn a_title_that_starts_with_a_quote_is_no_cell_of_two_lines() {
    let text = b"x\t\"Heroes\t1\ny\tLow\t2\nz\tLodger\"\t3\n";
    let (_, found, summary) = read(text, &table(b'\t'));
    let found: Vec<_> = found.into_iter().map(|r| r.1).collect();
    assert_eq!(found, ["\"Heroes", "Low", "Lodger\""]);
    assert_eq!(summary.invalid_rows, 0);
    // The fields of one line are split by the same rule.
    let mut found = Vec::new();
    fields(b"a\t\"b\nc\"\td", b'\t', |field| {
        found.push(field.into_owned());
    })
    .unwrap();
    assert_eq!(found, [&b"a"[..], b"b\nc", b"d"]);
}
