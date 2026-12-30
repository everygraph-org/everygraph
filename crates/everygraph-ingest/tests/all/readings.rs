// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that a text may be: the call of each gives it, and the graph that was written is read
//! or is one of them.

use std::fmt::Write as _;

use everygraph_core::{Memory, MemorySource, widen};
use everygraph_ingest::hooks::{TEXT_TUNING, each_reading_is_read};
use everygraph_ingest::text::{
    Call, Edit, Failed, FirstLine, Header, OnInvalid, Open, Question, Reading, Tables, TextError,
    TextOptions, TextReader,
};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::strategies::config;
use proptest::prelude::*;
use proptest::sample::select;

use crate::text::read_with;

const PEOPLE: [&str; 16] = [
    "anna",
    "bruno",
    "carla",
    "dario",
    "elena",
    "franco",
    "de luca",
    "Anna Rossi",
    "Rossi, Anna",
    "O'Neil",
    "caf\u{e9}",
    "\u{1f600}",
    "TP53",
    "u1",
    "u2",
    "u7",
];

const NAMES: [&str; 32] = [
    "who",
    "whom",
    "V1",
    "V2",
    "a",
    "b",
    "from",
    "to",
    "source",
    "target",
    "weight",
    "time",
    "id",
    "score",
    "rating",
    "date",
    "user",
    "item",
    "note",
    "year",
    "Person 1",
    "node1",
    "node2",
    "count",
    "source_type",
    "target_type",
    "",
    "",
    "Unnamed: 0",
    "2024",
    "edge",
    "Label",
];

/// The kinds of column, of which [`cell`] gives a value.
const KINDS: usize = 27;

/// The cell of the row `at` of a column of this `kind`, by the random number `n`.
fn cell(kind: usize, n: u64, at: usize) -> String {
    let below = |bound: u64| n % bound;
    let other = |bound: u64| (n >> 32) % bound;
    let person = |n: u64| PEOPLE[narrow(n % 16)];
    let of = |all: &[&str]| all[narrow(n % widen(all.len()))].to_owned();
    match kind {
        0..=2 => person(n).to_owned(),
        3..=5 => (5 + below(30)).to_string(),
        6 => at.to_string(),
        7 => (at + 1).to_string(),
        8 => format!("{}.{}", below(9), other(100)),
        9 => format!("2026-0{}-1{}", 1 + below(9), other(9)),
        10 => String::new(),
        11 => "->".to_owned(),
        12 => of(&["->", "<-", "--", "=>", "\u{2192}"]),
        13 => format!(
            "{} {} {}",
            person(n),
            ["->", "--", ">", "\u{2013}"][narrow((n >> 16) % 4)],
            person(n >> 32)
        ),
        14 => format!("{}->{}", below(9), other(9)),
        15 => format!("{};{}", below(9), other(9)),
        16 => format!("[{}, {}]", below(9), other(9)),
        17 => of(&["", "", "x", "y1"]),
        18 => format!("{},{}", below(99), other(100)),
        19 => format!("0{}", below(999)),
        20 => format!("{}%", below(100)),
        21 => format!("1{}:{}0", below(9), other(6)),
        22 => of(&["NA", "nan", "-", "?", "5"]),
        23 => format!("{}:", below(9)),
        24 => format!("r{at}"),
        25 => format!("{{'weight': {}}}", below(9)),
        _ => format!("<{}e-{}", below(9), other(30)),
    }
}

/// `cell` between the `mark` of a table, with quotes where it needs them.
fn between(cell: &str, mark: &str, is_quoted: bool) -> String {
    // Between blanks nothing is there without its quotes.
    let is_part = match cell.is_empty() {
        true => mark.trim().is_empty() && mark != "\t",
        false => cell.contains(mark),
    };
    match is_quoted || is_part {
        true => format!("\"{}\"", cell.replace('"', "\"\"")),
        false => cell.to_owned(),
    }
}

fn line(cells: &[String], mark: &str, is_quoted: bool) -> String {
    let cells: Vec<_> = (cells.iter())
        .map(|cell| between(cell, mark, is_quoted))
        .collect();
    cells.join(mark) + "\n"
}

/// The options that a caller may give for a table with these `names`.
fn options(names: Vec<&'static str>) -> impl Strategy<Value = TextOptions> {
    let columns = names.len();
    let column = (0..columns, any::<bool>()).prop_map(move |(at, by_name)| {
        let name = Some(names[at]).filter(|name| by_name && !name.is_empty());
        name.map_or_else(|| (at + 1).to_string(), str::to_owned)
    });
    (0..40_usize, column.clone(), column, any::<bool>()).prop_map(|(which, one, two, skips)| {
        let mut options = TextOptions::default();
        match which {
            0 => options.source = Some(one),
            1 => options.target = Some(one),
            2 | 3 => (options.source, options.target) = (Some(one), Some(two)),
            4 => options.weight = Some(one),
            5 => options.header = Header::Present,
            6 => options.header = Header::Absent,
            7 => options.node_types = Some(["reader".into(), "book".into()]),
            8 => options.skip_lines = 1,
            _ => {}
        }
        if skips {
            options.on_invalid = OnInvalid::Skip;
        }
        options
    })
}

/// Lines and cells of every kind, as programs and people write them and as they do not, with the
/// options of a call.
fn any_text() -> impl Strategy<Value = (String, TextOptions)> {
    let column = (select(&NAMES[..]), 0..2 * KINDS);
    let above = select(
        &[
            "",
            "",
            "",
            "",
            "",
            "",
            "# a comment\n",
            "\n",
            "% bip\n",
            "title;;\n",
            "Payments, December 2026\n",
            "one two three\n",
        ][..],
    );
    let mark = select(&[",", ",", "\t", ";", "|", " ", "  ", ", ", ":"][..]);
    let rows = select(&[1_usize, 2, 3, 4, 5, 8, 12, 101, 110][..]);
    // The names of all columns, those of all but the first or the last, or none.
    let header = 0..6_usize;
    let flaws = (0..8_u8, 0..8_u8, 0..8_u8, 0..12_u8);
    let table = proptest::collection::vec(column, 1..6);
    (table, above, mark, rows, header, flaws, any::<u64>()).prop_flat_map(
        |(table, above, mark, rows, header, flaws, seed)| {
            let names: Vec<_> = table.iter().map(|(name, _)| *name).collect();
            let columns = table.len();
            let (quotes, trailing, uneven, late) = flaws;
            let is_quoted = quotes == 0;
            let mut text = above.to_owned();
            let of_header = match header {
                0 => 0..0,
                1 => 0..columns - 1,
                2 => 1..columns,
                _ => 0..columns,
            };
            if !of_header.is_empty() {
                let names: Vec<_> = names[of_header].iter().map(|n| (*n).to_owned()).collect();
                text += &line(&names, mark, is_quoted);
            }
            for at in 0..rows {
                let of = |column: usize| SplitMix64::new(seed ^ widen(at * 8 + column)).next_u64();
                let mut cells: Vec<_> = (table.iter().enumerate())
                    .map(|(column, &(_, kind))| {
                        // One half of the columns have nodes.
                        let kind = if kind < KINDS { kind } else { kind % 6 };
                        cell(kind, of(column), at)
                    })
                    .collect();
                if late == 0 {
                    cells[columns - 1] = ["", "late"][usize::from(at + 1 == rows)].to_owned();
                }
                match (uneven, of(7) % 5) {
                    (0, 0) => cells.push("extra".to_owned()),
                    (0, 1) => drop(cells.pop()),
                    _ => {}
                }
                text += &line(&cells, mark, is_quoted);
                if trailing == 0 {
                    text.truncate(text.len() - 1);
                    text += mark.trim_end();
                    text.push('\n');
                }
            }
            (Just(text), options(names))
        },
    )
}

proptest! {
    #![proptest_config(config(3000))]
    /// Each table that a refusal or a note has for a text: its call, on the same bytes, gives
    /// this table, and leaves nothing open.
    #[test]
    fn the_call_of_each_reading_gives_it_with_nothing_open((text, options) in any_text()) {
        let source = MemorySource::new(text.as_bytes());
        let read = each_reading_is_read(&source, &options, &Memory::unlimited());
        prop_assert!(read.is_ok(), "{read:?}\n{options:?}\n{text}");
    }
}

/// A table as a program or a person writes it, and its edges.
#[derive(Debug)]
struct Written {
    text: String,
    edges: Vec<[String; 2]>,
    /// The arrow between the two nodes of an edge.
    arrow: &'static str,
    /// Whether only some of the cells with an arrow are between quotes, or a name has a mark in it and
    /// no quotes: no one change of the arrows makes two columns.
    is_mixed: bool,
}

/// A table that is right: a header or none, with a title above or not; the numbers or the names of
/// the rows in the first column; the two nodes with an arrow between them or not; and what is known
/// of each edge after them, in columns that have names or not.
fn written(rng: &mut SplitMix64) -> Written {
    let mark = *one(rng, &[",", ",", "\t", ";", "|", " "]);
    // People, numbers, and what a program calls its nodes.
    let nodes = *one(rng, &[0_usize, 3, 24]);
    let has_header = !rng.chance(250);
    let rows = 2 + narrow(rng.below(9));
    let arrow = if rng.chance(200) {
        *one(rng, &["->", "=>", "<-", "\u{2192}"])
    } else {
        ""
    };
    let is_in_cell = !arrow.is_empty() && rng.chance(500);
    let ends = one(
        rng,
        &[
            ["who", "whom"],
            ["source", "target"],
            ["member", "club"],
            ["", ""],
        ],
    );
    // What each row has after the ends.
    let after: Vec<_> = (0..rng.below(4))
        .map(|_| {
            let kind = *one(rng, &[0_usize, 3, 8, 9, 17]);
            (*one(rng, &["score", "note", "year", ""]), kind)
        })
        .collect();
    let index = if has_header { rng.below(8) } else { 9 };

    let mut names: Vec<String> = Vec::new();
    names.extend((index < 2).then(String::new));
    match (arrow.is_empty(), is_in_cell) {
        (true, _) => names.extend(ends.map(str::to_owned)),
        (false, true) => names.push("edge".to_owned()),
        (false, false) => names.extend([ends[0], "", ends[1]].map(str::to_owned)),
    }
    names.extend(after.iter().map(|(name, _)| (*name).to_owned()));
    if names.iter().all(String::is_empty) {
        *names.last_mut().expect("an end") = "whom".to_owned();
    }
    let mut text = String::new();
    if has_header && index != 2 && index != 3 && rng.chance(100) {
        // A spreadsheet gives the title the cells of the table.
        let alone = "Payments\n".to_owned();
        let padded = format!("Payments{}\n", mark.repeat(names.len() - 1));
        // Two words are the names of two columns, where nothing else says the ends.
        let words = ["Our friends\n", "Payments\n"][usize::from(names.len() == 2 && mark == " ")];
        text += one(rng, &[alone, padded, words.to_owned()]);
    }
    if has_header {
        text += &line(&names, mark, false);
    }
    let (mut edges, mut in_quotes) = (Vec::new(), 0);
    for at in 0..rows {
        let mut node = || match nodes {
            0 => (*one(rng, &PEOPLE[..PEOPLE.len() - 4])).to_owned(),
            3 => rng.below(40).to_string(),
            _ => format!("u{}", rng.below(90)),
        };
        let [source, target] = [node(), node()];
        let mut cells = Vec::new();
        match index {
            0 | 2 => cells.push(at.to_string()),
            1 | 3 => cells.push(format!("r{at}")),
            _ => {}
        }
        match (arrow.is_empty(), is_in_cell) {
            (true, _) => cells.extend([source.clone(), target.clone()]),
            (false, true) => {
                let both = format!("{source} {arrow} {target}");
                in_quotes += usize::from(both.contains(mark));
                cells.push(both);
            }
            (false, false) => cells.extend([source.clone(), arrow.to_owned(), target.clone()]),
        }
        cells.extend(
            after
                .iter()
                .map(|(_, kind)| cell(*kind, rng.next_u64(), at)),
        );
        text += &line(&cells, mark, false);
        edges.push([source, target]);
    }
    // A mark in a name of a text of one column, which nothing between columns puts in quotes.
    let has_marks = text.contains(", ");
    Written {
        text,
        edges,
        arrow,
        is_mixed: in_quotes > 0 && in_quotes < rows || names.len() == 1 && has_marks,
    }
}

fn one<'a, T>(rng: &mut SplitMix64, all: &'a [T]) -> &'a T {
    &all[narrow(rng.below(widen(all.len())))]
}

/// The edges of `text` with `options`, where it is read.
fn edges_of(text: &str, options: &TextOptions) -> Option<Vec<[String; 2]>> {
    let (_, rows, _) = read_with(text.as_bytes(), options, TEXT_TUNING).ok()?;
    let whole = |end: String| end.strip_prefix('#').map(str::to_owned).unwrap_or(end);
    let edges = rows.into_iter().map(|row| [whole(row.0), whole(row.1)]);
    Some(edges.collect())
}

/// How the graph that was `written` is found: read, or read by the call of a note or of a refusal.
/// `None` where neither says it.
fn found(written: &Written) -> Option<&'static str> {
    let Written {
        text, edges, arrow, ..
    } = written;
    let auto = TextOptions::default();
    let source = MemorySource::new(text.as_bytes());
    let gives = |text: &str, call: &Call| edges_of(text, &call.on(&auto)).as_ref() == Some(edges);
    // Or what the note of the first line asks for then.
    let gives = |text: &str, call: &Call| {
        let is_guess = |header: bool| {
            let source = MemorySource::new(text.as_bytes());
            let memory = Memory::unlimited();
            let then = TextReader::open_within(source, &call.on(&auto), &memory);
            then.is_ok_and(|then| {
                let layout = then.layout();
                layout.first_line == FirstLine::Guessed && layout.header.is_some() == header
            })
        };
        let with = |header| Call {
            header: Some(header),
            ..call.clone()
        };
        let is_other = |header: bool| is_guess(!header) && gives(text, &with(header));
        gives(text, call) || is_other(true) || is_other(false)
    };
    let others = |failed| {
        TextReader::others(&source, &auto, &Memory::unlimited(), failed).unwrap_or_default()
    };
    // The change that a person makes by the words of the way.
    let edited = |edit: &Edit| {
        let one = |mark: &u8| char::from(*mark).to_string();
        let (arrow, mark) = match edit {
            Edit::InPlaceOfArrow(mark) => (*arrow, one(mark)),
            Edit::CutCells { arrow, mark } => (&**arrow, format!("\"{}\"", one(mark))),
            Edit::TakeOff(..) => return text.clone(),
        };
        text.replace(arrow, &mark)
    };
    let gives_one = |tables: &Tables| {
        let is_read = |reading: &Reading| gives(text, &reading.call);
        let is_changed = |(edit, call): &(Edit, Call)| gives(&edited(edit), call);
        tables.readings.iter().any(is_read) || tables.edits.iter().any(is_changed)
    };
    let by_ways = |tables: &Tables, way| match gives_one(tables) {
        true => Some(way),
        false if written.is_mixed => Some("the cells of two nodes are cut by hand"),
        false => (tables.more > 0).then_some("one of more tables"),
    };
    match TextReader::open_within(source.clone(), &auto, &Memory::unlimited()) {
        Ok(reader) => {
            if edges_of(text, &auto).as_ref() == Some(edges) {
                return Some("read");
            }
            let layout = reader.layout();
            let guess = Call {
                header: Some(layout.header.is_none()),
                ..Call::default()
            };
            if layout.first_line == FirstLine::Guessed && gives(text, &guess) {
                return Some("the note of the first line");
            }
            let other = layout.other.as_deref();
            if other.is_some_and(|other| gives(text, &other.call)) {
                return Some("the note of the other table");
            }
            // Rows that are not valid are refused: any other graph is one made in silence.
            let is_refused = edges_of(text, &auto).is_none();
            let mut later = [Failed::Rows, Failed::EveryRow]
                .into_iter()
                .filter(|_| is_refused);
            later.find_map(|failed| by_ways(&others(failed), "a way of the refusal of its rows"))
        }
        Err(TextError::Open(open)) => {
            let Open {
                question,
                readings,
                edits,
                more,
                ..
            } = *open;
            let tables = Tables {
                readings,
                more,
                edits,
            };
            match question {
                Question::TooMany(_) => Some("too many tables for a way each"),
                _ => by_ways(&tables, "a way of a question"),
            }
        }
        Err(_) => by_ways(&others(Failed::First), "a way of a refusal"),
    }
}

/// The graph that a program or a person wrote is read, or a note or a refusal has the call that
/// reads it. No other graph is made in silence.
#[test]
fn the_graph_that_was_written_is_read_or_one_of_the_ways_gives_it() {
    let mut rng = SplitMix64::new(1216);
    let mut ways = std::collections::BTreeMap::<&str, usize>::new();
    let mut lost = String::new();
    for n in 0..10_000 {
        let table = written(&mut rng);
        match found(&table) {
            Some(way) => *ways.entry(way).or_default() += 1,
            None => {
                let options = TextOptions::default();
                let source = MemorySource::new(table.text.as_bytes());
                let said = TextReader::open_within(source, &options, &Memory::unlimited());
                let said = said.map(|reader| {
                    let layout = reader.layout();
                    (layout.source, layout.target, layout.first_line)
                });
                let said = said.map_err(|error| error.to_string());
                writeln!(lost, "{n}: {said:?}\n{:?}", table.text).unwrap();
            }
        }
    }
    assert!(lost.is_empty(), "{ways:?}\n{lost}");
    // Each kind of answer is there: the tables test them all.
    assert!(ways.len() >= 6, "{ways:?}");
}

fn narrow(small: u64) -> usize {
    usize::try_from(small).expect("below a length")
}
