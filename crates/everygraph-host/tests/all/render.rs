// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The one renderer of the command line and Python (`docs/ux-contract.md` H-0): every
//! kind of event, on both surfaces and in each rendering, keeps the rules of the
//! renderings (S-6 – S-9, W-1), and the two surfaces say the same error with the same
//! facts, each in its own form (M-1 – M-3). The words of the engine's refusals come from
//! the data of their documents.

use std::num::NonZeroUsize;
use std::path::Path;
#[cfg(unix)]
use std::process::Command;
use std::sync::Once;

use everygraph_core::{FileBytes, Memory, SystemMemory, reserve};
use everygraph_engine::planner::{
    self, Before, Change, Fixed, Origin, Refusal, Request, StillNeeds, WayNote,
};
use everygraph_host::build::{Asked, AskedRun, prepare};
use everygraph_host::message::{self, Call, Counted, LastLine, Shortfall, Way};
use everygraph_host::reading::Reading as Said;
use everygraph_host::render::{Event, Input, MadeReport, NodeTable, Surface, left_out, render};
#[cfg(unix)]
use everygraph_host::text::command;
use everygraph_host::text::{Style, parse_size, shell_word, typed};
use everygraph_ingest::build::{BuildError, Duplicates, SelfLoops};
use everygraph_ingest::ids::{DictionaryError, InvalidKeys};
use everygraph_ingest::parquet::{self, ParquetError};
use everygraph_ingest::text::{
    Call as TableCall, Claim, ColumnNames, Comments, Compression, CrossedType, Decimal, Delimiter,
    Edit, FirstLine, Header, IdType, Layout, LeadingZeros, NameTwice, NoEnd, OnInvalid, Open,
    Problem, ProblemKind, Question, Reading, Summary, TextError, TextOptions, TimeFormat, TimeUnit,
    Times, Top, Unclear, UnknownColumn,
};
use everygraph_io::{PeakKind, ProcessPeak};
use serde_json::{Value, json};

const STYLES: [Style; 4] = [
    // colour
    Style {
        unicode: true,
        colour: true,
        terminal: true,
        piped: false,
    },
    Style::PLAIN,
    // ascii
    Style {
        unicode: false,
        colour: false,
        terminal: true,
        piped: false,
    },
    // piped
    Style {
        unicode: false,
        colour: false,
        terminal: false,
        piped: true,
    },
];

/// A step of `pagerank` that needs more than its budget has.
fn shortfall(machine: Option<u64>, scratch_in_memory: bool) -> Shortfall<'static> {
    Shortfall {
        subject: "pagerank",
        step: "per-node state",
        needs: 6_559_385_449,
        available: 1_000_000,
        budget: 6_000_000_000,
        machine,
        scratch_in_memory,
        when: Some("checkpoint"),
    }
}

/// The messages of the catalogue, each as a document.
fn messages() -> Vec<message::Message> {
    let other = |is_as_written| message::OtherName {
        name: "a\\\\nb".to_owned(),
        is_as_written,
    };
    let call = Call("g.pagerank()".to_owned());
    let mut out = Vec::new();
    for machine in [61_000_000_000, 1_000_000_000] {
        out.push(message::budget(&shortfall(Some(machine), false), &call));
    }
    out.push(message::process(&shortfall(Some(61_000_000_000), false)));
    for surface in [Surface::Command, Surface::Python] {
        let in_memory = shortfall(Some(61_000_000_000), true);
        out.push(message::overrun(surface, &in_memory, None, None, &call));
        out.push(message::not_given(
            surface,
            ("pagerank", "pagerank"),
            ("scores", 1_200_000_000),
            8_000_000_000,
        ));
    }
    out.extend([
        message::budget_above_machine(
            "--memory 80GB",
            80_000_000_000,
            61_000_000_000,
            16_000_000_000,
            8_000_000_000,
        ),
        message::budget_above_machine(
            "EVERYGRAPH_MEMORY=80GB",
            80_000_000_000,
            61_000_000_000,
            16_000_000_000,
            8_000_000_000,
        ),
        message::output_exists("transfers.eg", true, &call),
        message::output_exists("out.csv", false, &Call::default()),
        message::over_input(
            Path::new("Cargo.toml"),
            Path::new("./Cargo.toml"),
            "eg.read(out=\"FILE\")",
        )
        .unwrap(),
        message::corrupt("g.eg", "the table of contents is cut short", Some("toc")),
        message::unknown_node("zz", "g.eg", Some((2, 3))),
        message::unknown_in_file(("zz", None), ("seeds.txt", 3), "g.eg", (2, 4)),
        message::unknown_in_file(
            ("a\nb", Some(&other(true))),
            ("seeds.txt", 3),
            "g.eg",
            (1, 4),
        ),
        message::unknown_in_file(("a\\nb", Some(&other(false))), ("s.txt", 3), "g.eg", (2, 4)),
        message::two_names_in_file("a\nb", &other(true), ("seeds.txt", 3), "g.eg"),
        message::two_names_in_file("a\\nb", &other(false), ("seeds.txt", 3), "g.eg"),
        message::no_files(Path::new(".")),
        message::no_files(Path::new("day=*/*.parquet")),
        message::nodes_of_text(Path::new("people.csv")),
        message::busy(),
        message::internal("Cannot start the threads: no memory."),
    ]);
    for surface in [Surface::Command, Surface::Python] {
        let reason = "there is no direction to use";
        let ways = vec![Way::new(
            "leave out --strong",
            "g.components()",
            "the components",
        )];
        out.push(message::unsupported(
            surface,
            "components",
            "g.eg",
            reason,
            ways,
        ));
    }
    let asked = asked();
    out.extend(refused_inputs().iter().chain(&refused_parquet()).map(|e| {
        message::invalid_input(e, &asked, u64::MAX).unwrap_or_else(|| panic!("{e} is of the input"))
    }));
    out
}

/// A read that asks for a weight and a time, and says how it runs. Its file is there: the ways
/// of a refusal look at it.
fn asked() -> Asked {
    static FILE: Once = Once::new();
    FILE.call_once(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("render");
        std::fs::create_dir_all(dir.join("my data")).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        // Each test is a process: a file that comes under its name whole.
        let whole = format!("{}.csv", std::process::id());
        std::fs::write(&whole, "a,b,when,minutes\n1,2,3,4\n").unwrap();
        std::fs::rename(whole, "my data/calls.csv").unwrap();
    });
    Asked {
        path: "my data/calls.csv".into(),
        text: TextOptions {
            weight: Some("minutes".to_owned()),
            time: Some("3".to_owned()),
            time_unit: Some(TimeUnit::Milliseconds),
            ..TextOptions::default()
        },
        run: AskedRun {
            threads: NonZeroUsize::new(2),
            memory: Some("\"8GB\"".to_owned()),
            temp_dir: Some("tmp".into()),
            overwrite: true,
        },
        ..Asked::default()
    }
}

/// How the file of [`asked`] is read.
fn layout() -> Box<Layout> {
    let memory = Memory::unlimited();
    let prepared = prepare(&asked(), &memory).unwrap();
    Box::new(prepared.reader.layout().clone())
}

/// The rows of a read of which `invalid` are not valid, in a problem of each of `kinds`.
fn rows(invalid: u64, kinds: &[ProblemKind], zeros: LeadingZeros) -> Box<Summary> {
    let problems = (kinds.iter().zip(48_211_907..)).map(|(&kind, line)| Problem {
        line,
        kind,
        column: Some("minutes\u{1b}[31m".to_owned()),
        span: None,
        excerpt: [&b"\x1b[2J,"[..], &b"0x4f3a91bc".repeat(20)].concat(),
        row_without: true,
    });
    Box::new(Summary {
        lines: 1_830_402_119,
        rows: 1_000_000,
        invalid_rows: invalid,
        leading_zeros: zeros,
        problems: problems.collect(),
        ..Summary::default()
    })
}

/// The refusal of the column `name`, which none of 100 is.
fn unknown(name: &str) -> Box<UnknownColumn> {
    Box::new(UnknownColumn {
        name: name.to_owned(),
        first: (0..20).map(|i| format!("column\u{7}{i}")).collect(),
        columns: 100,
        is_several: false,
    })
}

/// The refusal of a name that so many `columns` have.
fn name_twice(columns: usize, option: Option<&'static str>) -> Box<NameTwice> {
    Box::new(NameTwice {
        name: "when".to_owned(),
        columns,
        positions: [3, 4, 9][..columns.min(3)].to_vec(),
        folders: Vec::new(),
        option,
    })
}

/// Each way in which an input in Parquet is refused, of one file and of many.
fn refused_parquet() -> Vec<BuildError> {
    let named = |i| format!("day=2026-01-0{i}/it's \u{1b}[31m.parquet");
    let rows = |invalid| {
        let kinds = [
            parquet::ProblemKind::Null,
            parquet::ProblemKind::Empty,
            parquet::ProblemKind::TimeOutOfRange,
            parquet::ProblemKind::OutsideI64,
        ];
        let problems = kinds
            .into_iter()
            .zip(0..)
            .map(|(kind, i)| parquet::Problem {
                file: i / 2,
                row: 48_211_907,
                column: "when\u{1b}[31m".to_owned(),
                kind,
            });
        ParquetError::InvalidRows(Box::new(parquet::Summary {
            rows: 1_830_402_119,
            invalid_rows: invalid,
            problems: problems
                .take(usize::try_from(invalid).unwrap_or(4))
                .collect(),
            files: vec![(0, named(1))],
            ..parquet::Summary::default()
        }))
    };
    let [column, of] = ["when".to_owned(), "DOUBLE".to_owned()];
    let wrong = |role| ParquetError::WrongType {
        column: column.clone(),
        of: "a list".to_owned(),
        role,
    };
    let errors = || {
        [
            ParquetError::Changed,
            ParquetError::NotParquet,
            ParquetError::InvalidInput("a page is cut short".to_owned()),
            ParquetError::Unsupported("encryption".to_owned()),
            ParquetError::Codec("LZ4_RAW"),
            wrong("a source"),
            wrong("a weight"),
            wrong("a time"),
            ParquetError::TwoTypes([(column.clone(), of.clone()), (of.clone(), column.clone())]),
            ParquetError::UnknownColumn(unknown(&column)),
            ParquetError::NotAsFirst(unknown(&column)),
            ParquetError::OtherName {
                position: 5,
                name: String::new(),
                first: column.clone(),
            },
            ParquetError::BeyondColumns {
                position: 7,
                columns: 3,
                of_nodes: false,
            },
            ParquetError::BeyondColumns {
                position: 5,
                columns: 1,
                of_nodes: true,
            },
            ParquetError::NoColumnLeft(2),
            ParquetError::OfNodes(column.clone()),
            ParquetError::TypesAndNodes,
            ParquetError::SameColumn(column.clone()),
            ParquetError::CrossedType(Box::new(CrossedType {
                column: column.clone(),
                role: Some("source"),
                of_source: false,
                right: None,
                ends: [0, 1],
                names: ColumnNames::default(),
            })),
            ParquetError::FractionOfTime(column.clone()),
            ParquetError::UnitOfDates(column.clone()),
            ParquetError::IdsOfType {
                column: column.clone(),
                of: of.clone(),
            },
            ParquetError::OtherType {
                column: column.clone(),
                of: of.clone(),
                first: "INT64".to_owned(),
            },
            ParquetError::Folder {
                folder: "day=__HIVE_DEFAULT_PARTITION__".to_owned(),
                role: "time",
            },
            rows(1),
            rows(1_204),
        ]
    };
    let of_many = errors().map(|cause| ParquetError::InFile {
        file: named(2),
        cause: Box::new(cause),
    });
    (errors().into_iter().chain(of_many))
        .map(BuildError::Parquet)
        .collect()
}

/// Each way in which an input is refused.
fn refused_inputs() -> Vec<BuildError> {
    use everygraph_ingest::text::Format::*;
    use everygraph_ingest::text::ProblemKind as Kind;
    let kinds = [
        Kind::FieldsNotHeader {
            found: 5,
            header: 7,
        },
        Kind::FieldsNotFirst { found: 2, first: 4 },
        Kind::NotAnInteger,
        Kind::Negative,
        Kind::NotANumber,
        Kind::NotATime,
        Kind::FractionOfTime,
        Kind::NoValue,
        Kind::TimeOutOfRange,
        Kind::LineTooLong { limit: 1 << 20 },
    ];
    let zeros = |rows| LeadingZeros {
        rows,
        identifiers: rows + 1,
    };
    let formats = [
        Graph,
        Map,
        Zip,
        SevenZip,
        Tar,
        Bzip2,
        Xz,
        Excel,
        Sqlite,
        Arrow,
        Utf16,
        Gml,
        GraphMl,
        Gexf,
        Json,
        Dimacs,
        MatrixMarket,
        CarriageReturns,
        Binary,
    ];
    let name = "when".to_owned();
    let comments = |may_be_rows| Comments {
        lines: 1_204,
        first: Some("#ai,#ml".repeat(20)),
        may_be_rows,
    };
    let mut texts: Vec<TextError> = kinds
        .iter()
        .flat_map(|&kind| {
            let kind = [kind];
            [
                TextError::InvalidRows(rows(1, &kind, LeadingZeros::default())),
                TextError::NotATable {
                    first: rows(97, &kind, LeadingZeros::default()),
                    layout: layout(),
                },
            ]
        })
        .collect();
    texts.push(TextError::InvalidRows(rows(1_204, &kinds[2..], zeros(3))));
    texts.push(TextError::InvalidRows(rows(
        1,
        &[Kind::LeadingZero],
        zeros(1),
    )));
    texts.extend(formats.map(|format| TextError::Format(format, Compression::None)));
    texts.extend(
        open(&name)
            .into_iter()
            .map(|open| TextError::Open(Box::new(open))),
    );
    texts.extend([
        TextError::Damaged {
            compression: Compression::Gzip,
            reason: "a block is cut short".to_owned(),
        },
        TextError::Empty(Comments::default()),
        TextError::Empty(comments(false)),
        TextError::Empty(comments(true)),
        TextError::FirstLineTooLong {
            line: 5,
            limit: 1 << 20,
        },
        TextError::FractionOfTime {
            column: name.clone(),
            line: 2,
            value: "1764547200.123".to_owned(),
            layout: layout(),
        },
        TextError::UnitOfDates {
            column: name.clone(),
        },
        TextError::OtherDates {
            column: name.clone(),
            line: 2,
            value: "03/04/2026".to_owned(),
            formats: vec![(TimeFormat::new("%d/%m/%Y").unwrap(), 0)],
            layout: layout(),
        },
        TextError::UnclearNumbers {
            column: name.clone(),
            line: 2,
            number: Box::new(Unclear::of(b"1.500").unwrap()),
            layout: layout(),
        },
        TextError::LostDigits {
            column: "it's \u{1b}[31m".to_owned(),
            line: 2,
            value: "9007199254740992.0".to_owned(),
        },
        TextError::InBrackets {
            line: 1,
            row: "(1, \u{1b}[31m2)".repeat(20),
            readings: Vec::new(),
        },
        TextError::UnknownColumn(unknown(&name)),
        TextError::NameTwice(name_twice(2, Some("source"))),
        TextError::NameTwice(name_twice(1_204, None)),
        TextError::NoHeader { name: name.clone() },
        TextError::BeyondColumns {
            position: 7,
            columns: 3,
        },
        TextError::BeyondColumns {
            position: 2,
            columns: 1,
        },
        TextError::NoColumnLeft(2),
        TextError::NoColumnLeft(3),
        TextError::OfNodes(name.clone()),
        TextError::SameColumn(name.clone()),
        TextError::CrossedType(Box::new(CrossedType {
            column: name.clone(),
            role: Some("target"),
            of_source: true,
            right: None,
            ends: [0, 1],
            names: ColumnNames::default(),
        })),
        TextError::CrossedType(Box::new(CrossedType {
            column: name.clone(),
            role: None,
            of_source: false,
            right: Some(["film", "user"].map(str::to_owned)),
            ends: [0, 1],
            names: ColumnNames::of(["film", "user"].into_iter(), [0, 1]),
        })),
    ]);
    let mut out: Vec<BuildError> = texts.into_iter().map(BuildError::Text).collect();
    out.extend([
        BuildError::InputChanged,
        BuildError::InvalidKeys(InvalidKeys {
            count: 3,
            too_long: 0,
            first: Vec::new(),
        }),
        BuildError::InvalidKeys(InvalidKeys {
            count: 3,
            too_long: 2,
            first: Vec::new(),
        }),
        BuildError::ColumnClash("edges".to_owned()),
        BuildError::ColumnClash(name),
        BuildError::TypeColumn("node_type".to_owned()),
        BuildError::LongList {
            items: 2_147_483_647,
            most: 1 << 28,
        },
        BuildError::Dictionary(DictionaryError::TooManyNodes { count: 1 << 32 }),
    ]);
    out
}

const NAMES: [&str; 4] = ["who", "when", "it's", "rating"];

/// Each question that a file may leave open, about columns called `name`.
fn open(name: &str) -> Vec<Open> {
    let column = || name.to_owned();
    let end = |sign| Question::End {
        column: column(),
        sign,
    };
    let arrow = |is_mixed| NoEnd::Arrow {
        text: "->".to_owned(),
        is_mixed,
        in_cell: is_mixed,
    };
    let questions = [
        Question::Separator(vec![Delimiter::Byte(b','), Delimiter::Byte(b';')]),
        Question::Separator(vec![Delimiter::Byte(b':'), Delimiter::Whitespace]),
        Question::Title {
            named: 1,
            columns: 4,
            line: 2,
        },
        Question::Short { names: 3 },
        Question::NoName,
        Question::TooMany(12),
        end(NoEnd::Name),
        end(NoEnd::Value("it's \u{1b}[31m0.5".to_owned())),
        end(NoEnd::Type("DOUBLE".to_owned())),
        end(arrow(false)),
        end(arrow(true)),
    ];
    let nodes = |with: &[usize], without: &[usize]| Claim::Nodes {
        with: with.to_vec(),
        without: without.to_vec(),
    };
    let claims = [
        vec![Claim::NamesRows { has_cell: false }, nodes(&[3], &[1, 2])],
        vec![Claim::NamesRows { has_cell: true }],
        vec![Claim::LastHasNoName],
        vec![Claim::TitleOrNoName, nodes(&[], &[1])],
        vec![Claim::Columns(vec![column(); 40], 40)],
        vec![Claim::StartsAt(12)],
        vec![Claim::TitleAbove(2)],
        vec![Claim::TitleAbove(4), Claim::IsHeader(4)],
        vec![Claim::IsEdge(2)],
        Vec::new(),
    ];
    let call = TableCall {
        skip_lines: Some(12),
        delimiter: Some(Delimiter::Byte(b';')),
        header: Some(false),
        comments: Some(false),
        ends: [Some(column()), Some("3".to_owned())],
        weight: None,
        time: None,
        types: Some(["1".to_owned(), "2".to_owned()]),
        node_types: Some([column(), "it's".to_owned()]),
        ids: Some(IdType::String),
        skip_invalid: true,
        directed: Some(true),
    };
    let readings: Vec<Reading> = (claims.into_iter().enumerate())
        .map(|(at, counts_on)| Reading {
            call: call.clone(),
            ends: [0, 2],
            counts_on,
            leaves_out: [None, Some([4, 1]), Some([98, 2])][at % 3],
            asks_form: at % 2 == 1,
        })
        .collect();
    let edits = [
        Edit::InPlaceOfArrow(b','),
        Edit::InPlaceOfArrow(b' '),
        Edit::CutCells {
            arrow: " \u{2192} ".to_owned(),
            mark: b'\t',
        },
        Edit::TakeOff(b':', 1),
    ];
    let open = |(at, question)| Open {
        question,
        readings: readings.clone(),
        more: at,
        edits: edits.clone().map(|edit| (edit, call.clone())).to_vec(),
        names: ColumnNames::default(),
        top: Some(Top {
            line: 3,
            is_header: true,
            known: FirstLine::Guessed,
        }),
    };
    let alone = |question| Open {
        question,
        readings: Vec::new(),
        more: 0,
        edits: Vec::new(),
        names: ColumnNames::of(NAMES.into_iter(), 0..4),
        top: None,
    };
    let all = questions.clone().into_iter().enumerate().map(open);
    all.chain(questions.map(alone)).collect()
}

/// The columns `line` takes on a terminal: its characters, less its colour instructions.
fn visible(line: &str) -> usize {
    let mut n = 0;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            chars.by_ref().find(|&c| c == 'm');
        } else {
            n += 1;
        }
    }
    n
}

/// The reading of a table with a header that the record `kept` of its graph has.
fn reading<const N: usize>(kept: [(&str, &str); N]) -> Said {
    let kept = kept.into_iter().chain([("header", "true")]);
    let parameters = kept.map(|(key, value)| (key.to_owned(), value.to_owned()));
    Said::recorded(&parameters.collect()).unwrap()
}

/// A table that is said with every line there is.
fn input() -> Input {
    Input {
        name: "transfers.csv".to_owned(),
        files: Some(366),
        node_table: Some(NodeTable {
            name: "wallets.parquet".to_owned(),
            rows: 41_652_230,
            column: "address".to_owned(),
            ignored: vec!["country".to_owned()],
        }),
        bytes: 38_200_000_000,
        rows: (1_830_402_118, false),
        ids: "text".to_owned(),
        nodes: Some("one set: user 1 and film 1 are the same node".to_owned()),
        types_to_name: Some(["user", "film"].map(str::to_owned)),
        reading: reading([
            (
                "read.header",
                "from, to, gas, nonce, and more columns than a line of a terminal has",
            ),
            ("read.header_from", "guess"),
            ("read.directed_from", "default"),
        ]),
        numbers: Some(vec![
            "1.234,56 is 1234.56".to_owned(),
            "CHF is left out".to_owned(),
        ]),
        duplicates: "kept as events",
        self_loops: Some("dropped"),
        columns: vec![("from".to_owned(), "source"), ("to".to_owned(), "target")],
        times: Some(Times::Numbers),
        ignored: vec!["gas".to_owned(), "nonce".to_owned()],
        to_choose: false,
        comments: Comments {
            lines: 4,
            first: Some(
                "# Directed graph (each unordered pair of nodes is saved once): …".to_owned(),
            ),
            may_be_rows: true,
        },
    }
}

#[test]
fn every_rendering_keeps_its_rules() {
    let input = input();
    let plan = json!({
        "operation": "pagerank",
        "graph": {"path": "/data/g.eg", "bytes": 9_300_000_000_u64, "nodes": 41_652_230, "edges": 1_468_365_182},
        "machine": {"cores": 16, "memory_bytes": 61_000_000_000_u64, "memory_free_bytes": 16_000_000_000_u64},
        "budget": {"memory_bytes": 20_000_000_000_u64, "memory_from": "argument", "above_free": true},
        "regime": {"name": "mapped", "reason": "the edges do not fit beside the state"},
        "estimate": {"peak_memory_bytes": {"value": 5_900_000_000_u64}, "scratch_bytes": {"value": 0},
                     "output_bytes": {"value": 330_000_000}},
        "scratch": {"free_bytes": 1_400_000_000_000_u64},
        "output": {"path": "/data/g.eg", "kind": "result"},
    });
    let stopped = json!({
        "reason": "interrupt", "during": "building", "fraction": 0.61,
        "kept": ["reading", "identifiers"],
        "scratch": {"path": ".everygraph-7c1e", "bytes": 31_000_000_000_u64},
        "partial": null, "discard": [".everygraph-7c1e"],
    });
    let made = MadeReport {
        name: "transfers.eg".to_owned(),
        facts: vec!["9.3 GB".to_owned()],
        seconds: 3_700.0,
        dropped: vec!["4,201 self-loops".to_owned()],
        left_out: left_out(&["amount", "a\u{1b}[2J long name", "when"], 3, 8),
        notes: vec![
            "names: 12 are not UTF-8, the first at line 48; to convert: iconv -f CP1252 -t UTF-8 \
             transfers.csv > NEW"
                .to_owned(),
        ],
        merged: 3,
        file: Some("transfers.eg".to_owned()),
        kept_in: Some("payments.eg".to_owned()),
        read_again: Some("everygraph ingest transfers.csv --undirected".to_owned()),
    };
    let documents: Vec<_> = messages().iter().map(message::Message::document).collect();
    let mut events = vec![
        Event::Input(&input),
        Event::Plan {
            document: &plan,
            long: true,
        },
        Event::Phase {
            name: "identifiers",
            detail: "212,418,907 identifiers",
            seconds: Some(38.0),
        },
        Event::Phase {
            name: "reading",
            detail: "1,830,402,118 rows",
            seconds: None,
        },
        Event::Stopped {
            stopped: &stopped,
            written: "nothing: there is no transfers.eg yet",
        },
        Event::Made(&made),
    ];
    let left = LastLine::Written;
    events.extend(documents.iter().map(|document| Event::Error {
        document,
        left: &left,
    }));
    for surface in [Surface::Command, Surface::Python] {
        for style in STYLES {
            let text = render(&events, surface, style, 80);
            for line in text.lines() {
                // A call, options and a command of another program are copied whole: they are not
                // broken.
                let copied = ["eg.read(", "duckdb -c ", "--source ", "source="];
                let call = copied.iter().any(|part| line.contains(part));
                assert!(call || visible(line) <= 80, "{surface:?} {style:?}: {line}");
            }
            if !style.colour {
                assert!(!text.contains('\u{1b}'), "{style:?}");
            }
            if !style.unicode && surface == Surface::Command {
                assert!(text.is_ascii(), "{style:?}: {text}");
            }
        }
    }
}

/// An error says the same facts on both surfaces: every way forward with its note, the
/// command line's form on the command line and the Python call in Python, and the same
/// last line.
#[test]
fn both_surfaces_say_each_error_with_the_same_ways() {
    for message in messages() {
        let document = message.document();
        for left in [
            LastLine::Written,
            LastLine::Changed,
            LastLine::Kept("Kept reading.".to_owned()),
        ] {
            let event = Event::Error {
                document: &document,
                left: &left,
            };
            // Wide enough that no note is broken.
            let command = render(&[event], Surface::Command, Style::PLAIN, 1_000);
            let python = render(&[event], Surface::Python, Style::PLAIN, 1_000);
            assert_eq!(command.lines().last(), python.lines().last());
            for way in &message.ways {
                assert!(
                    command.contains(&format!("    {}", way.command)),
                    "{command}"
                );
                let form = if way.python.is_empty() {
                    &way.command
                } else {
                    &way.python
                };
                assert!(
                    python.contains(&format!("    {form}")) || way.python.is_empty(),
                    "{python}"
                );
                assert!(command.contains(&way.note) && python.contains(&way.note));
            }
            assert!(command.starts_with(&format!("✗ {}", message.headline)));
            assert!(python.starts_with(&message.headline[..message.headline.find(' ').unwrap()]));
        }
    }
}

/// An input that is refused is refused with a way forward, whatever is wrong with it. A
/// call among the ways gives each argument once, and those of the refused call again; and
/// nothing that the file holds reaches the terminal as an instruction.
#[test]
fn a_refused_input_has_a_way_forward_that_can_be_typed() {
    let mut asked = asked();
    asked.text.node_types = Some(["user", "film"].map(str::to_owned));
    let (call, given) = (
        "eg.read(\"my data/calls.csv\", ",
        "weight=\"minutes\", time=3, ",
    );
    let end = ", threads=2, memory=\"8GB\", temp_dir=\"tmp\", overwrite=True)";
    for e in refused_inputs() {
        let message = message::invalid_input(&e, &asked, u64::MAX).unwrap();
        assert!(!message.ways.is_empty(), "{e}");
        let texts = (message.why.iter()).chain([&message.headline]);
        for text in texts.chain(message.ways.iter().map(|way| &way.command)) {
            assert!(!text.contains(char::is_control), "{text:?}");
        }
        for way in &message.ways {
            if way.command.starts_with("--") && !way.command.ends_with(" MARK") {
                assert!(way.python.starts_with(call), "{way:?}");
                assert_eq!(way.python.matches(given).count(), 1, "{way:?}");
                assert!(way.python.ends_with(end), "{way:?}");
                assert_eq!(way.python.matches("time_unit").count(), 1, "{way:?}");
            }
        }
    }
    for not_of_the_input in [
        BuildError::Stopped,
        BuildError::Budget(everygraph_core::InsufficientBudget::new("rows", 2, 1)),
        BuildError::Text(TextError::Budget(everygraph_core::InsufficientBudget::new(
            "rows", 2, 1,
        ))),
    ] {
        assert!(message::invalid_input(&not_of_the_input, &asked, u64::MAX).is_none());
    }
}

/// A name that two columns have is refused as `design/preview/own-data.md` D14 shows it, and each
/// way, on both surfaces, is the call that reads the column at that position. Where no position tells
/// them apart, the way is to name them.
#[test]
fn a_name_of_two_columns_is_refused_with_the_call_for_each() {
    let ways = |option, asked: &Asked| {
        let error = BuildError::Text(TextError::NameTwice(name_twice(2, option)));
        let message = message::invalid_input(&error, asked, u64::MAX).unwrap();
        (plain(&message, Surface::Command, 80), message.ways)
    };
    let two = Asked {
        path: "two.csv".into(),
        text: TextOptions {
            weight: Some("x".to_owned()),
            types: Some(["kind", "kind"].map(str::to_owned)),
            ..TextOptions::default()
        },
        ..Asked::default()
    };
    let (text, _) = ways(Some("source"), &two);
    assert!(
        text.contains(
            "Cannot read two.csv: it has more than one column named when.\n\n  \
             Columns 3 and 4 have that name.\n\n  Ways forward:\n    \
             --source 3              the first of them\n    \
             --source 4              the second\n"
        ),
        "{text}"
    );
    let types = "source_type=\"kind\", target_type=\"kind\"";
    for (option, call) in [
        ("node_id", format!("node_id=4, weight=\"x\", {types}")),
        ("source", format!("source=4, weight=\"x\", {types}")),
        ("target", format!("target=4, weight=\"x\", {types}")),
        ("weight", format!("weight=4, {types}")),
        ("time", format!("weight=\"x\", time=4, {types}")),
        (
            "source_type",
            "weight=\"x\", source_type=4, target_type=\"kind\"".to_owned(),
        ),
        (
            "target_type",
            "weight=\"x\", source_type=\"kind\", target_type=4".to_owned(),
        ),
    ] {
        let (_, ways) = ways(Some(option), &two);
        assert_eq!(ways[1].python, format!("eg.read(\"two.csv\", {call})"));
        assert_eq!(ways[1].command, format!("--{} 4", option.replace('_', "-")));
    }
    let (_, ways) = ways(None, &two);
    let commands: Vec<&str> = ways.iter().map(|way| way.command.as_str()).collect();
    assert_eq!(commands, ["give each of them a name of its own"]);
    // The name of a folder is one of them, as it is on the path.
    let of_folders = |columns, folders: &[&str]| {
        let twice = NameTwice {
            folders: folders.iter().map(|&folder| folder.to_owned()).collect(),
            ..*name_twice(columns, Some("weight"))
        };
        let error = BuildError::Text(TextError::NameTwice(Box::new(twice)));
        let message = message::invalid_input(&error, &two, u64::MAX).unwrap();
        let notes = message.ways.into_iter().map(|way| way.note);
        (message.why[0].clone(), notes.collect::<Vec<_>>())
    };
    for (columns, folders, why, notes) in [
        (
            2,
            &["w=2"][..],
            "Column 3 and the folder w=2 have that name.",
            &["the column of the file", "the folder w=2"][..],
        ),
        (
            2,
            &["w=1", "w=2"],
            "The folder w=1 and the folder w=2 have that name.",
            &["the folder w=1", "the folder w=2"],
        ),
        (
            3,
            &["w=2"],
            "Columns 3, 4 and the folder w=2 have that name.",
            &["the first of them", "the second", "the folder w=2"],
        ),
        (
            5,
            &[],
            "Columns 3, 4, 9 and 2 more have that name.",
            &["the first of them", "the second", "the third"],
        ),
    ] {
        assert_eq!(
            of_folders(columns, folders),
            (
                why.to_owned(),
                notes.iter().map(|&note| note.to_owned()).collect()
            )
        );
    }
}

/// Each option that is not the default, once as the command takes it and once as Python does:
/// a name is quoted where it needs it, and `03` is a name in Python, which has no such number.
#[test]
fn the_options_of_a_read_are_written_as_each_surface_takes_them() {
    let asked = Asked {
        path: "a.csv".into(),
        nodes: Some("my nodes".into()),
        node_id: Some("2".to_owned()),
        out: Some("b c.eg".into()),
        text: TextOptions {
            source: Some("the \"from\"".to_owned()),
            target: Some("03".to_owned()),
            weight: Some("4".to_owned()),
            time: Some("-when".to_owned()),
            time_unit: Some(TimeUnit::Nanoseconds),
            time_format: TimeFormat::new("%d/%m/%Y %H:%M"),
            header: Header::Absent,
            skip_lines: 3,
            delimiter: Delimiter::Byte(b'\t'),
            decimal: Some(Decimal::Comma),
            ids: IdType::Signed,
            one_set: true,
            comments: false,
            on_invalid: OnInvalid::Skip,
            ..TextOptions::default()
        },
        directed: Some(false),
        self_loops: SelfLoops::Keep,
        duplicates: Duplicates::Sum,
        run: AskedRun::default(),
    };
    assert_eq!(
        asked.command(),
        format!(
            "everygraph ingest a.csv --nodes {} --node-id 2 --source {} \
             --target 03 --weight 4 --time=-when --header no --skip-lines 3 --separator tab \
             --decimal {} --time-unit ns --time-format {} --undirected --self-loops keep \
             --duplicates sum --ids int64 --no-types --no-comments --skip-invalid --out {}",
            shell_word("my nodes"),
            shell_word("the \"from\""),
            shell_word(","),
            shell_word("%d/%m/%Y %H:%M"),
            shell_word("b c.eg")
        )
    );
    // The program gets each word as it is, whatever quotes the shell of the system takes off.
    let words = everygraph_fixtures::command::words(&asked.command());
    for word in ["my nodes", "the \"from\"", ",", "%d/%m/%Y %H:%M", "b c.eg"] {
        assert!(words.iter().any(|found| found == word), "{word}: {words:?}");
    }
    assert_eq!(
        asked.python(),
        "eg.read(\"a.csv\", nodes=\"my nodes\", node_id=2, source=\"the \\\"from\\\"\", \
         target=\"03\", weight=4, time=\"-when\", header=False, skip_lines=3, separator=\"tab\", \
         decimal=\",\", time_unit=\"ns\", time_format=\"%d/%m/%Y %H:%M\", directed=False, self_loops=\"keep\", duplicates=\"sum\", ids=\"int64\", \
         types=False, comments=False, skip_invalid=True, out=\"b c.eg\")"
    );
    let plain = Asked {
        path: "a.csv".into(),
        ..Asked::default()
    };
    assert_eq!(plain.command(), "everygraph ingest a.csv");
}

#[test]
fn a_time_is_said_in_the_unit_that_it_was_read_in() {
    for (unit, said) in [
        (TimeUnit::Seconds, "seconds"),
        (TimeUnit::Milliseconds, "milliseconds"),
        (TimeUnit::Microseconds, "microseconds"),
        (TimeUnit::Nanoseconds, "nanoseconds"),
    ] {
        let mut input = input();
        input.columns.push(("when".to_owned(), "time"));
        input.times = Some(Times::Since1970(unit));
        let text = render(&[Event::Input(&input)], Surface::Command, Style::PLAIN, 80);
        assert!(text.contains(&format!("when → time ({said})")), "{text}");
    }
}

/// The words that a shell reads in `line`: `bash` where a control character is in it, which
/// is written as `$'\u{2026}'`, else any `sh`. The programs that it names are not run.
#[cfg(unix)]
fn words(line: &str) -> Vec<String> {
    let shell = if line.contains("$'") { "bash" } else { "sh" };
    let script = format!("everygraph() {{ printf '%s\\0' \"$@\"; }}\n{line}");
    let out = Command::new(shell).args(["-c", &script]).output().unwrap();
    assert!(out.status.success(), "{line}: {out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    text.split_terminator('\0').map(str::to_owned).collect()
}

/// A command that a text suggests can be pasted: a shell reads in it the file as it is
/// named, one word that is no option, and the values that were asked for.
#[cfg(unix)]
#[test]
fn a_suggested_command_is_read_by_a_shell_as_it_was_meant() {
    use everygraph_ingest::text::Format;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shell");
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    let call = Call::default();
    let below = shortfall(Some(61_000_000_000), true);
    let counted = Counted {
        bytes: 1,
        by_wrong_statistics: true,
    };
    for file in [
        "web.eg",
        "my web.eg",
        "it's \"a\" $(date) `x`; *.eg",
        "back\\slash",
        "-web.eg",
        "~",
        "\u{4e2d}\u{e9}.eg",
        "two\nlines \u{1b}[31m'a'\\.eg",
        "\u{9b}7",
    ] {
        let named = match file.starts_with('-') {
            true => format!("./{file}"),
            false => file.to_owned(),
        };
        let one = |ways: &[Way]| ways.last().unwrap().command.clone();
        let made = MadeReport {
            file: Some(file.to_owned()),
            ..MadeReport::default()
        };
        let made = render(&[Event::Made(&made)], Surface::Command, Style::PLAIN, 80);
        let (_, next) = made.split_once("next: ").unwrap();
        let overrun = message::overrun(Surface::Command, &below, Some(counted), Some(file), &call);
        let read = Asked {
            path: file.into(),
            out: Some(file.into()),
            text: TextOptions {
                weight: Some(file.to_owned()),
                ..TextOptions::default()
            },
            ..Asked::default()
        };
        let asked = match file.starts_with('-') {
            true => vec![format!("--weight={file}"), format!("--out={file}")],
            false => ["--weight", file, "--out", file]
                .map(str::to_owned)
                .to_vec(),
        };
        for (line, before, after) in [
            (
                message::corrupt(file, "x", None).ways[0].command.clone(),
                "verify",
                vec![],
            ),
            (one(&overrun.ways), "verify", vec!["--deep".to_owned()]),
            (next.trim_end().to_owned(), "info", vec![]),
            (command("compact", file, &[]), "compact", vec![]),
            (read.command(), "ingest", asked),
        ] {
            assert!(!line.contains(char::is_control), "{line:?}");
            let meant = [vec![before.to_owned(), named.clone()], after].concat();
            assert_eq!(words(&line), meant, "{line}");
        }

        // The commands that convert a file do convert it.
        std::fs::write(file, "1 2\r").unwrap();
        let mac = TextError::Format(Format::CarriageReturns, Compression::None);
        let message = message::invalid_input(&BuildError::Text(mac), &read, u64::MAX).unwrap();
        words(&one(&message.ways));
        assert_eq!(std::fs::read("NEW").unwrap(), b"1 2\n", "{message:?}");
        std::fs::write(file, b"\xff\xfe1\0 \x002\0").unwrap();
        let utf16 = TextError::Format(Format::Utf16, Compression::None);
        let message = message::invalid_input(&BuildError::Text(utf16), &read, u64::MAX).unwrap();
        words(&one(&message.ways));
        assert_eq!(std::fs::read("NEW").unwrap(), b"1 2", "{message:?}");
    }
}

#[test]
fn a_way_forward_adds_its_argument_to_the_call() {
    let call = "eg.read(\"a, (b)\\\"=\", time_unit=\"s\", time=[1, 2], out=\"x.eg\")";
    assert_eq!(
        Call(call.to_owned()).with("time=3"),
        "eg.read(\"a, (b)\\\"=\", time_unit=\"s\", time=3, out=\"x.eg\")"
    );
    assert_eq!(
        Call("g.pagerank()".to_owned()).with("memory=\"6GB\""),
        "g.pagerank(memory=\"6GB\")"
    );
    assert_eq!(
        Call("eg.read('e.csv')".to_owned()).with("ids=\"string\""),
        "eg.read('e.csv', ids=\"string\")"
    );
    assert_eq!(Call::default().with("overwrite=True"), "");
}

/// The worked `OutputExists` document of `docs/ux-contract.md` (exit status 1), for a
/// call with no other argument (the example's `…`).
#[test]
fn an_output_in_the_way_says_what_the_contract_says() {
    let call = Call("eg.read(\"transfers.parquet\")".to_owned());
    let document = message::output_exists("transfers.eg", true, &call).document();
    assert_eq!(
        document,
        json!({
            "schema": 1,
            "error": "OutputExists",
            "message": "transfers.eg exists and holds another graph.",
            "path": "transfers.eg",
            "holds": "other graph",
            "ways_forward": [
                {
                    "command": "--out FILE",
                    "python": "eg.read(\"transfers.parquet\", out=\"FILE\")",
                    "note": "write the graph under another name"
                },
                {
                    "command": "--overwrite",
                    "python": "eg.read(\"transfers.parquet\", overwrite=True)",
                    "note": "replace the other graph"
                }
            ],
            "changed": false
        })
    );
}

/// The text of `message` on `surface`, plain, at `width`, ending `Nothing was changed.`
fn plain(message: &message::Message, surface: Surface, width: usize) -> String {
    let document = message.document();
    let event = Event::Error {
        document: &document,
        left: &LastLine::Changed,
    };
    render(&[event], surface, Style::PLAIN, width)
}

/// A note too long for its line breaks at a clause and goes on under itself, on both
/// surfaces, at the two widths of the golden files (W-1); where a clause is longer than
/// the room, it breaks between words.
#[test]
fn a_long_way_forward_breaks_at_a_clause_under_its_note() {
    let message = message::Message::new("InsufficientBudget", "Not enough memory for this step.")
        .ways(vec![
            Way::new("--memory 62MB", "g.pagerank(memory=\"62MB\")", "the smallest budget that works (1 thread)"),
            Way::new(
                "--precision low",
                "g.pagerank(precision=\"low\")",
                "32-bit state: about half the memory, slightly less exact",
            ),
            Way::new(
                "--threads 1",
                "g.pagerank(threads=1)",
                "the least it needs on 1 thread is 26.8 MB; the per-node state needs more, by the input",
            ),
        ]);
    let ways =
        |text: &str| text[text.find("  Ways").unwrap()..text.find("\nNothing").unwrap()].to_owned();
    assert_eq!(
        ways(&plain(&message, Surface::Command, 80)),
        "  Ways forward:
    --memory 62MB           the smallest budget that works (1 thread)
    --precision low         32-bit state: about half the memory,
                            slightly less exact
    --threads 1             the least it needs on 1 thread is 26.8 MB;
                            the per-node state needs more, by the input
"
    );
    assert_eq!(
        ways(&plain(&message, Surface::Python, 80)),
        "  Ways forward:
    g.pagerank(memory=\"62MB\")         the smallest budget that works (1 thread)
    g.pagerank(precision=\"low\")       32-bit state: about half the memory,
                                      slightly less exact
    g.pagerank(threads=1)             the least it needs on 1 thread is 26.8 MB;
                                      the per-node state needs more,
                                      by the input
"
    );
    // A long call that leaves the note's first clause no room: the note starts the next
    // line at its column and goes on under itself, not one word a line. A call past the
    // column that leaves the clause room keeps the note beside it.
    let read = message::Message::new("InsufficientBudget", "Not enough memory for this step.")
        .ways(vec![
            Way::new(
                "--memory 2.5GB --threads 1",
                "eg.read(\"transfers.csv\", out=\"t.eg\", memory=\"2.5GB\", threads=1)",
                "the smallest budget that works for this graph (1 thread)",
            ),
            Way::new(
                "--threads 1",
                "eg.read(\"transfers-2024-full.csv\", out=\"transfers-2024-full.eg\", threads=1)",
                "the least it needs on 1 thread is 1.2 GB",
            ),
            Way::new(
                "--memory 2GB",
                "eg.read(\"transfers-2024.csv\", memory=\"2GB\")",
                "what is free now",
            ),
        ]);
    assert_eq!(
        ways(&plain(&read, Surface::Python, 80)),
        "  Ways forward:
    eg.read(\"transfers.csv\", out=\"t.eg\", memory=\"2.5GB\", threads=1)
                                      the smallest budget that works for this
                                      graph (1 thread)
    eg.read(\"transfers-2024-full.csv\", out=\"transfers-2024-full.eg\", threads=1)
                                      the least it needs on 1 thread is 1.2 GB
    eg.read(\"transfers-2024.csv\", memory=\"2GB\")  what is free now
"
    );
    assert_eq!(
        ways(&plain(&message, Surface::Command, 60)),
        "  Ways forward:
    --memory 62MB           the smallest budget that works
                            (1 thread)
    --precision low         32-bit state: about half the
                            memory, slightly less exact
    --threads 1             the least it needs on 1 thread
                            is 26.8 MB; the per-node state
                            needs more, by the input
"
    );
}

/// A `plan` line too long for its reason breaks at its clause and goes on under the
/// value; at a width that holds it, it is one line.
#[test]
fn a_long_plan_line_breaks_at_its_clause() {
    let plan = json!({
        "operation": "ingest",
        "machine": {"cores": 16, "memory_bytes": 61_000_000_000_u64, "memory_free_bytes": 16_000_000_000_u64},
        "budget": {"memory_bytes": 150_000_000_u64, "memory_from": "argument"},
        "regime": {"name": "streamed", "reason": "the graph is 0.2× the memory budget, and the rest of the build leaves 23.9 MB of it"},
        "estimate": {"peak_memory_bytes": {"value": 150_000_000}, "scratch_bytes": {"value": 17_000_000},
                     "output_bytes": {"value": 24_000_000}},
        "output": {"path": "com-youtube.eg", "kind": "graph"},
    });
    let event = Event::Plan {
        document: &plan,
        long: true,
    };
    let plan_lines = |width: usize| {
        let text = render(&[event], Surface::Command, Style::PLAIN, width);
        let at = text.find("  plan").unwrap();
        text[at..text.find("  needs").unwrap()].to_owned()
    };
    assert_eq!(
        plan_lines(80),
        "  plan      build on disk — the graph is 0.2× the memory budget,
            and the rest of the build leaves 23.9 MB of it
"
    );
    assert_eq!(
        plan_lines(60),
        "  plan      build on disk — the graph is 0.2× the memory
            budget, and the rest of the build leaves 23.9 MB
            of it
"
    );
    assert_eq!(
        plan_lines(120),
        "  plan      build on disk — the graph is 0.2× the memory budget, and the rest of the build leaves 23.9 MB of it
"
    );
    // A build's regime in the words of § 3.2, with its reason (P-6) worded from the
    // engine's code and ratio: on disk and in memory.
    for (name, because, ratio, line) in [
        (
            "in_memory",
            "build_fits",
            0.3,
            "build in memory — the graph fits the memory budget (0.3×)",
        ),
        (
            "on_disk",
            "ratio",
            4.6,
            "build on disk — the graph is 4.6× the memory budget",
        ),
    ] {
        let mut engine = plan.clone();
        engine["regime"] = json!({"name": name, "ratio": ratio, "because": {"code": because}});
        let worded = everygraph_host::document::worded(
            engine,
            message::PythonCall::Written("eg.read(\"transfers.parquet\")"),
        );
        let event = Event::Plan {
            document: &worded,
            long: true,
        };
        let text = render(&[event], Surface::Command, Style::PLAIN, 80);
        assert!(text.contains(&format!("\n  plan      {line}\n")), "{text}");
    }
}

/// Where the system reports no memory figure, the plan says what its default budget is: of a
/// run the smallest that fits, and of an ingest what it is found to need as it reads (P-11).
#[test]
fn a_default_budget_without_a_memory_figure_says_what_it_is() {
    for (operation, note) in [
        ("ingest", "what it is found to need"),
        ("pagerank", "the smallest that fits"),
    ] {
        let plan = json!({
            "operation": operation,
            "machine": {"cores": 16},
            "budget": {"memory_bytes": 29_700_000_u64, "memory_from": "default"},
        });
        let event = Event::Plan {
            document: &plan,
            long: true,
        };
        let text = render(&[event], Surface::Command, Style::PLAIN, 80);
        let said = format!(
            "\n  budget    29.7 MB memory (default)
            {note}: the system reports no memory figure\n"
        );
        assert!(text.contains(&said), "{text}");
    }
}

/// A budget that does not open a graph is refused for all that its opening takes. For a run,
/// which is planned once the graph is open, its ways say what the run needs as the refusal of the
/// run tells it, and no budget is called the smallest; so are the nodes of a call. A command that
/// runs no operation has nothing more to plan, and its budget is the smallest. A default of 0 says
/// why (P-11). A machine without that memory is told the one it needs (P-16).
#[test]
fn a_budget_that_does_not_open_a_graph_is_refused_for_its_whole_opening() {
    let mib = 1_u64 << 20;
    let holds = |before: Option<Before>| Fixed {
        operation: if before.is_some() { "pagerank" } else { "info" },
        holds: vec![
            ("adjacency index", 1_700_000),
            ("degree statistics", 4_400),
            ("identifiers", 154_000),
        ],
        files: FileBytes::NONE,
        before,
    };
    let refused = |before, budget, limit: u64| {
        let machine = SystemMemory::new(64 << 30, 60 << 30, Some(limit), Some(limit));
        let refusal = holds(before).refusal(budget, &Request::default(), Some(machine));
        let refusal = refusal.unwrap();
        let engine = serde_json::from_str(&refusal.to_json()).unwrap();
        let document = message::refusal(&engine, message::PythonCall::Written(""));
        let refused = message::Refused {
            document: &document,
            operation: refusal.operation,
            graph: "g.eg",
        };
        let message = message::refused(Surface::Command, &refused);
        (plain(&message, Surface::Command, 80), document)
    };
    let argument = (17_000_000, Origin::Argument);
    let opening = |ahead: Option<Refusal>| Some(Before::Opening(ahead.map(Box::new)));
    let (text, document) = refused(opening(None), argument, 1 << 30);
    assert_eq!(
        text,
        "✗ Not enough memory for this step.

  pagerank needs at least 20.7 MB to open the graph: 1.7 MB for the adjacency
  index, 154 kB for the identifiers, 18.9 MB for the memory outside the ledger
  and 4.4 kB for the rest. The budget is 17.0 MB.

  Ways forward:
    --memory 21MB           opens the graph; the run may need more

Nothing was changed.
"
    );
    assert_eq!(document["cause"]["named"], "opening");
    assert!(document["smallest_budget_bytes"].is_null());

    // What the run needs, in the words of its own refusal: here that of the same work with more
    // to hold, and one that counts what it needs.
    let mut run = holds(None);
    run.holds.push(("ranks", 40_000_000));
    let run = run.refusal(argument, &Request::default(), None).unwrap();
    let (text, document) = refused(opening(Some(run.clone())), argument, 1 << 30);
    assert!(
        text.contains("pagerank needs at least 20.7 MB to open"),
        "{text}"
    );
    let ways = "
  Ways forward:
    --memory 61MB           opens the graph; the run needs about this
";
    assert!(text.contains(ways), "{text}");
    assert!(document["smallest_budget_bytes"].is_null());
    let way = |bytes, note| planner::Way {
        change: Change::Budget {
            memory: Some(bytes),
            threads: None,
        },
        note,
        then: StillNeeds::Nothing,
        needs_bytes: Some(bytes),
    };
    let counts = Refusal {
        ways_forward: vec![
            way(90_000_000, WayNote::Enough(None)),
            way(19_000_000, WayNote::AtLeast(None)),
            way(70_000_000, WayNote::ForAll(8)),
        ],
        ..run
    };
    // A budget that would not open the graph is none for the run.
    let (text, _) = refused(opening(Some(counts)), argument, 1 << 30);
    let ways = "
  Ways forward:
    --memory 90MB           opens the graph; about enough for the run
    --memory 21MB           opens the graph; the run may need more

";
    assert!(text.contains(ways), "{text}");

    let (text, document) = refused(Some(Before::Nodes), argument, 1 << 30);
    assert!(
        text.contains(
            "pagerank needs at least 20.7 MB for the nodes that it was given: 1.7 MB for"
        ),
        "{text}"
    );
    assert!(
        text.contains("--memory 21MB           holds the nodes; the run may need more\n"),
        "{text}"
    );
    assert_eq!(document["cause"]["named"], "nodes");

    let (text, document) = refused(Some(Before::Input), argument, 1 << 30);
    assert!(
        text.contains("pagerank needs at least 20.7 MB to open its input: 1.7 MB for"),
        "{text}"
    );
    assert!(
        text.contains("--memory 21MB           at least this; opening the input may need more\n"),
        "{text}"
    );
    assert_eq!(document["cause"]["named"], "input");

    let (text, document) = refused(None, (0, Origin::Default), 21 * mib);
    assert_eq!(
        text,
        "✗ Not enough memory for this step.

  info needs 20.7 MB on 1 thread: 1.7 MB for the adjacency index, 154 kB for the
  identifiers, 18.9 MB for the memory outside the ledger and 4.4 kB for the
  rest. The default budget is 0 B: the 22 MB free now is less than the process's
  reserve.

  Ways forward:
    --memory 21MB           the smallest budget that works

Nothing was changed.
"
    );
    assert_eq!(document["smallest_budget_bytes"], holds(None).smallest());

    let (text, _) = refused(opening(None), argument, 19 * mib);
    assert!(
        text.contains("\n    a machine with at least 21 MB of memory"),
        "{text}"
    );
}

/// What the other graphs and calls of a Python process hold is said where that leaves a call its
/// budget, and only there: the call can wait for one to end, or take a budget that has room for
/// them too, which is the smallest that works beside them. It kills a refusal that names what the
/// call needs alone, which they would refuse again. A machine without that much is offered no
/// budget, and one that no call would fit is told as such.
#[test]
fn a_call_that_others_leave_too_little_is_told_what_they_hold() {
    let work = Fixed {
        operation: "ingest",
        holds: vec![("input", 65_500)],
        files: FileBytes::NONE,
        before: None,
    };
    let refused = |asked: u64, limit: u64| {
        let request = Request {
            elsewhere: 133_000_000,
            room: Some(17_000_000),
            ..Request::default()
        };
        let machine = SystemMemory::new(limit, limit, None, None);
        let refusal = work.refusal((asked, Origin::Argument), &request, Some(machine));
        let refusal = refusal.unwrap();
        let asked = message::PythonCall::Written("eg.read(\"e.csv\")");
        let document = message::refused_document(&refusal, asked);
        let words = message::Refused {
            document: &document,
            operation: "read",
            graph: "g.eg",
        };
        let message = message::refused(Surface::Python, &words);
        (plain(&message, Surface::Python, 80), document)
    };
    let (text, document) = refused(90_000_000, 1 << 30);
    assert_eq!(
        text,
        "read() needs 18.9 MB on 1 thread: 65.5 kB for the input and 18.9 MB for the
memory outside the ledger; 17.0 MB are left for it.
Other graphs and calls of this process hold 133 MB of its budget of 150 MB.

  Ways forward:
    run it again when another call has ended, or with fewer graphs open
    eg.read(\"e.csv\", memory=\"160MB\")  the smallest budget that works

Nothing was changed.
"
    );
    let smallest = work.smallest() + 133_000_000;
    assert_eq!(document["smallest_budget_bytes"], smallest);
    assert_eq!(document["ways_forward"][1]["needs_bytes"], smallest);
    assert_eq!(document["needs_bytes"], work.smallest());
    assert_eq!(
        document["cause"]["elsewhere"],
        json!({"held_bytes": 133_000_000, "process_budget_bytes": 150_000_000})
    );
    assert!(document["why"].as_str().unwrap().contains(
        " 17.0 MB are left for it. Other graphs and calls of this process hold 133 MB of"
    ));

    let (text, _) = refused(90_000_000, smallest - 1);
    assert!(text.contains("fewer graphs open\n\nNothing"), "{text}");
    let (text, _) = refused(90_000_000, 18_000_000);
    assert!(
        text.contains("Ways forward:\n    a machine with at least 19 MB"),
        "{text}"
    );
    // Its own budget is less than what they leave.
    let (text, document) = refused(16_000_000, 1 << 30);
    assert!(text.contains("the budget is 16.0 MB.\n"), "{text}");
    assert_eq!(document["smallest_budget_bytes"], work.smallest());
    assert!(document["cause"].get("elsewhere").is_none(), "{document}");
}

/// P-16: the budget and the memory of the machine never read alike, nor with the smaller
/// first, however near the two are.
#[test]
fn the_two_figures_of_a_budget_above_the_machine_differ() {
    for (asked, has, words) in [
        (
            80_000_000_000,
            61_000_000_000,
            "80.0 GB; this machine has 61 GB",
        ),
        (
            61_040_000_000,
            61_000_000_000,
            "61.04 GB; this machine has 61.00 GB",
        ),
        (
            60_900_000_000,
            60_600_000_000,
            "60.9 GB; this machine has 60.6 GB",
        ),
        (
            400_003_072,
            399_998_976,
            "400.003 MB; this machine has 399.999 MB",
        ),
    ] {
        let refused = message::budget_above_machine("--memory X", asked, has, has, has);
        let text = plain(&refused, Surface::Command, 80);
        let words = format!("--memory X asks for {words} of memory in");
        assert!(text.contains(&words), "{text}");
    }
}

/// P-16 for a budget from `EVERYGRAPH_MEMORY` names the variable as it was set, and its
/// ways change the variable, on both surfaces.
#[test]
fn a_budget_above_the_machine_names_the_variable() {
    let variable = message::budget_above_machine(
        "EVERYGRAPH_MEMORY=80GB",
        80_000_000_000,
        61_000_000_000,
        16_000_000_000,
        8_000_000_000,
    );
    assert_eq!(
        plain(&variable, Surface::Command, 80),
        "✗ The memory budget is more than this machine has.

  EVERYGRAPH_MEMORY=80GB asks for 80.0 GB; this machine has 61 GB of memory in
  all.

  Ways forward:
    EVERYGRAPH_MEMORY=16GB  what is free now
    leave out EVERYGRAPH_MEMORY  the default: 8.0 GB now

Nothing was changed.
"
    );
    let ways: Vec<[&str; 2]> = variable
        .ways
        .iter()
        .map(|w| [w.command.as_str(), w.python.as_str()])
        .collect();
    assert_eq!(
        ways,
        [
            ["EVERYGRAPH_MEMORY=16GB"; 2],
            ["leave out EVERYGRAPH_MEMORY"; 2]
        ]
    );
}

/// The note of a process above its budget says that the rest of its peak, beyond what
/// the run held, are pages of the graph file: it is said only when the pages of the file
/// that the process holds are no less than that rest. Not when other memory made the peak
/// (an interpreter's 44.4 MB over a file of 15.2 MB), when the file's pages cannot be
/// counted, when the peak is within the budget (the pages are then not read), or of a
/// peak that is not of resident pages.
#[test]
fn the_memory_note_is_said_only_when_the_graph_file_holds_the_rest() {
    const MB: u64 = 1_000_000;
    let note = |(kind, peak, pages, held, budget): (_, u64, Option<u64>, u64, u64)| {
        let peak = ProcessPeak { kind, bytes: peak };
        message::memory_note(peak, || pages, (held, budget), "g.eg")
    };
    let resident = PeakKind::Resident;
    assert_eq!(
        note((resident, 30 * MB, Some(10 * MB), 20 * MB, 24 * MB)).as_deref(),
        Some(
            "the process peaked at 30.0 MB resident: the run held 20.0 MB, within its 24.0 MB \
             budget; the rest are pages of g.eg that the system can drop"
        )
    );
    let unsaid = [
        // One byte of the rest is not of the file; the peak less the file is within the
        // budget, but the rest is what the run did not hold.
        (resident, 30 * MB, Some(10 * MB - 1), 20 * MB, 24 * MB),
        (resident, 44_400_000, Some(15_200_000), 650_000, 32 * MB),
        (resident, 30 * MB, None, 20 * MB, 24 * MB),
        (PeakKind::Commit, 30 * MB, Some(10 * MB), 20 * MB, 24 * MB),
    ];
    for case in unsaid {
        assert_eq!(note(case), None, "{case:?}");
    }
    let within = ProcessPeak {
        kind: resident,
        bytes: 24 * MB,
    };
    let unread = || panic!("the pages of the file are read only past the budget");
    assert_eq!(
        message::memory_note(within, unread, (20 * MB, 24 * MB), "g.eg"),
        None
    );
}

/// A reservation past its plan, refused during the run, is the refusal at a checkpoint
/// of P-22: what the run held and asked for against what its plan counted, at least that
/// much as a budget, and `verify --deep`. A plan without a bound counted nothing to
/// compare: its refusal says the figure alone and does not blame the statistics.
#[test]
fn a_run_that_passes_its_plan_says_by_how_much() {
    let counted = Counted {
        bytes: 271_000_000,
        by_wrong_statistics: true,
    };
    let refused = |subject| Shortfall {
        subject,
        step: "kcore",
        needs: 19_200,
        available: 1_300,
        budget: 300_000_000,
        machine: Some(61_000_000_000),
        scratch_in_memory: false,
        when: None,
    };
    let command = message::overrun(
        Surface::Command,
        &refused("kcore"),
        Some(counted),
        Some("web.eg"),
        &Call::default(),
    );
    assert_eq!(
        plain(&command, Surface::Command, 80),
        "✗ Not enough memory to go on.

  kcore needs at least 300 MB, more than its plan counted (271 MB): the graph's
  statistics do not match its data. The budget is 300 MB.

  Ways forward:
    --memory 310MB          at least this; the whole run may need more
    everygraph verify web.eg --deep  checks the statistics against the data

Nothing was changed.
"
    );
    let document = command.document();
    assert_eq!(
        [
            &document["when"],
            &document["step"],
            &document["needs_bytes"],
            &document["smallest_budget_bytes"]
        ],
        [
            &json!("checkpoint"),
            &json!("kcore"),
            &json!(300_017_900),
            &Value::Null
        ]
    );
    let python = message::overrun(
        Surface::Python,
        &refused("kcore()"),
        Some(counted),
        None,
        &Call("g.kcore()".to_owned()),
    );
    assert_eq!(
        python.headline,
        "kcore() needs at least 300 MB, more than its plan counted (271 MB): the graph's \
         statistics do not match its data; the budget is 300 MB."
    );
    assert_eq!(python.ways.len(), 1);
    assert_eq!(python.ways[0].python, "g.kcore(memory=\"310MB\")");
    // Where the statistics are right it does not blame them.
    let ours = message::overrun(
        Surface::Command,
        &refused("kcore"),
        Some(Counted {
            by_wrong_statistics: false,
            ..counted
        }),
        Some("web.eg"),
        &Call::default(),
    );
    assert_eq!(
        ours.why,
        ["kcore needs at least 300 MB, more than its plan counted (271 MB). The budget is 300 MB."]
    );
    let ways: Vec<_> = ours.ways.iter().map(|way| way.command.as_str()).collect();
    let report = "report it at https://github.com/everygraph-org/everygraph/issues";
    assert_eq!(ways, ["--memory 310MB", report]);
    let unbounded = message::overrun(
        Surface::Command,
        &refused("kcore"),
        None,
        Some("web.eg"),
        &Call::default(),
    );
    assert_eq!(
        unbounded.why,
        ["kcore needs at least 300.02 MB. The budget is 300.00 MB."]
    );
    assert_eq!(unbounded.ways.len(), 1);
    // What the system does not give within the budget is said as such.
    let not_given = |surface, subject| {
        let asked = ("scores", 1_200_000_000);
        message::not_given(surface, (subject, "pagerank"), asked, 8_000_000_000)
    };
    assert_eq!(
        plain(
            &not_given(Surface::Command, "pagerank"),
            Surface::Command,
            80
        ),
        "✗ Not enough memory to go on.

  pagerank asked for 1.2 GB for scores, within its budget of 8.0 GB, and the
  system did not give it.

  Ways forward:
    free some memory, or give a smaller budget

Nothing was changed.
"
    );
    assert_eq!(
        not_given(Surface::Python, "pagerank()").headline,
        "pagerank() asked for 1.2 GB for scores, within its budget of 8.0 GB, and the system \
         did not give it."
    );
    // What a run still writes to scratch held in memory would pass any budget it names
    // (P-18).
    let in_memory = Shortfall {
        scratch_in_memory: true,
        ..refused("ingest")
    };
    let read = Call("eg.read(\"e.csv\")".to_owned());
    let in_memory = message::overrun(Surface::Command, &in_memory, None, None, &read);
    let ways: Vec<_> = (in_memory.ways.iter())
        .map(|way| (way.command.as_str(), way.python.as_str()))
        .collect();
    assert_eq!(
        ways,
        [("--temp-dir DIR", "eg.read(\"e.csv\", temp_dir=\"DIR\")")]
    );
    assert_eq!(
        in_memory.why,
        [
            "ingest keeps its scratch in memory, and at this point it needs at least 300.02 MB. \
             What the rest of the input adds is not known. The budget is 300.00 MB."
        ]
    );
}

/// No way forward offers a budget above the machine, which would be a usage error
/// (P-16): on machines from 1 MB to 1 GB, a step that the budget cannot hold and a budget
/// above the machine each offer `--memory` only within the machine. A machine with less
/// than 100 MB is offered a budget it has, at least the reserve of the process and one
/// thread, and is told the machine the budget needs only when it has less than that. A
/// container of 19 MiB is offered `--memory 19MB`, not `--memory 100MB`.
///
/// And the way `what is free now` is never false: its budget is what is free, rounded
/// down to the nearest budget that can be typed, never more than is free; with less free
/// than the reserve of the process and one thread the way is the least offered, and says
/// so.
#[test]
fn no_way_forward_offers_a_budget_above_the_machine() {
    let call = Call("eg.open(\"g.eg\")".to_owned());
    let offered = |text: &str| {
        let (_, ways) = text.split_once("Ways forward:")?;
        let way = ways.lines().find_map(|l| {
            let command = l.trim_start().strip_prefix("--memory ");
            command.or_else(|| Some(l.split_once("memory=")?.1))
        })?;
        let (budget, note) = way.split_once(' ')?;
        Some((
            parse_size(budget.trim_matches(['"', ')']))?,
            note.trim().to_owned(),
        ))
    };
    let least = reserve(1, FileBytes::NONE, 0);
    // The least budget offered on a small machine, as it is typed.
    let small = |bound: u64| parse_size(&typed(bound.max(least))).unwrap();
    let (mut ways, mut free_now) = ([0, 0], [0, 0]);
    for machine in (0..40).map(|i| (1_000_000_u64 << (i / 4)) + 77_777 * i) {
        for free in [0, machine / 3, machine - machine / 9, machine] {
            let refused = Shortfall {
                subject: "info",
                step: "adjacency index",
                needs: 20_800,
                available: 0,
                budget: free / 2,
                machine: Some(machine),
                scratch_in_memory: false,
                when: None,
            };
            let message = message::budget(&refused, &call);
            let text = plain(&message, Surface::Python, 80);
            let small_here = small(free / 2 + refused.needs);
            match offered(&text) {
                Some((budget, note)) => {
                    assert!(
                        budget <= machine && budget >= small_here,
                        "{machine}: {text}"
                    );
                    assert_eq!(note, "at least this; the whole run may need more");
                    ways[0] += 1;
                }
                // Only a machine that does not have that budget.
                None => {
                    assert!(text.contains("a machine with at least "), "{text}");
                    assert!(machine < small_here, "{machine}: {text}");
                    ways[1] += 1;
                }
            }
            let above = message::budget_above_machine("--memory 2GB", 2 << 30, machine, free, 0);
            let text = plain(&above, Surface::Command, 80);
            match offered(&text) {
                Some((budget, note)) if note == "what is free now" => {
                    // The next budget that can be typed is more than is free.
                    let next = parse_size(&typed(budget + 1)).unwrap();
                    assert!(
                        least <= budget && budget <= free && free < next,
                        "{free} free of {machine}: {text}"
                    );
                    free_now[0] += 1;
                }
                // Less is free than any budget that works holds: a lower bound, within the
                // machine.
                Some((budget, note)) => {
                    assert_eq!(note, "at least this; the whole run may need more");
                    assert!(free < small(0), "{free} free of {machine}: {text}");
                    assert!(
                        small(0) <= budget && budget <= machine,
                        "{free} free of {machine}: {text}"
                    );
                    free_now[1] += 1;
                }
                None => {
                    assert!(text.contains("a machine with at least "), "{text}");
                    assert!(machine < small(0), "{machine}: {text}");
                    ways[1] += 1;
                }
            }
        }
    }
    assert!(ways[0] > 0 && ways[1] > 0, "{ways:?}");
    // Two bounds as typed: below 100 MB the least offered, above it the bound rounded up
    // to two significant digits (P-14).
    for (spent, typed) in [(50_000_000, "100MB"), (150_000_000, "160MB")] {
        let refused = Shortfall {
            subject: "info",
            step: "adjacency index",
            needs: 20_800,
            available: 0,
            budget: spent,
            machine: Some(1_000_000_000),
            scratch_in_memory: false,
            when: None,
        };
        let message = message::budget(&refused, &call);
        assert_eq!(message.ways[0].command, format!("--memory {typed}"));
    }
    assert!(free_now[0] > 0 && free_now[1] > 0, "{free_now:?}");
    // A container of 8 GiB with 8.15 GB free: what is free, rounded down, never up to
    // 8.2 GB, more than is free.
    let gib = 1_u64 << 30;
    let above = message::budget_above_machine("--memory 80GB", 80 * gib, 8 * gib, 8_150_000_000, 0);
    let text = plain(&above, Surface::Command, 80);
    assert!(
        text.contains("\n    --memory 8.1GB          what is free now\n"),
        "{text}"
    );
    // A container of 19 MiB with 18 MiB free: 19 MB is not free.
    let mib = 1 << 20;
    let above = message::budget_above_machine("--memory 30MB", 30_000_000, 19 * mib, 18 * mib, 0);
    assert_eq!(
        plain(&above, Surface::Command, 80),
        "✗ The memory budget is more than this machine has.

  --memory 30MB asks for 30.0 MB; this machine has 20 MB of memory in all.

  Ways forward:
    --memory 19MB           at least this; the whole run may need more
    leave out --memory      the default: 0 B now

Nothing was changed.
"
    );
}

/// An operation is long exactly when its counted work reaches `B_PLAN` (§ 1, P-3), on
/// both surfaces through this one function: the bytes of text a build reads, a
/// compressed input at the model's plain size, and the bytes of edges the phases of an
/// operation on a graph read, a phase with no bound on its passes counting one pass. A
/// read that its graph file serves counts none. Swept just below, at and above the
/// threshold, and with sums that would overflow.
#[test]
fn an_operation_is_long_from_its_counted_work() {
    use everygraph_host::build::MODEL_COMPRESSION_RATIO;
    use everygraph_host::render::{B_PLAN, long};

    for work in [0, 1, B_PLAN - 1, B_PLAN, B_PLAN + 1, u64::MAX] {
        let plain = json!({"input": {"bytes": work, "compression": "none"}});
        assert_eq!(long(&plain), work >= B_PLAN, "{plain}");
        let packed = work / MODEL_COMPRESSION_RATIO;
        let gzip = json!({"input": {"bytes": packed, "compression": "gzip"}});
        assert_eq!(
            long(&gzip),
            packed.saturating_mul(MODEL_COMPRESSION_RATIO) >= B_PLAN,
            "{gzip}"
        );
        // Two phases that read half each, and two with no bound that read the working
        // bytes once each.
        let half = work / 2;
        let read = json!({"value": half});
        let bounded = json!({"regime": {"working_bytes": 1},
                             "phases": [{"bytes_read": read}, {"bytes_read": {"value": work - half}}]});
        assert_eq!(long(&bounded), work >= B_PLAN, "{bounded}");
        let open = json!({"regime": {"working_bytes": half}, "phases": [{}, {}]});
        assert_eq!(long(&open), half.saturating_mul(2) >= B_PLAN, "{open}");
    }
    // A phase served by a kept result reads nothing.
    let kept =
        json!({"regime": {"working_bytes": B_PLAN}, "phases": [{"bytes_read": {"value": 0}}]});
    assert!(!long(&kept));
    // A read that its graph file serves reads no text: every phase is kept. A read that
    // continues a stopped one reads its input.
    let phases = |kept: [bool; 2]| {
        json!({"input": {"bytes": B_PLAN, "compression": "none"},
               "phases": [{"name": "reading", "kept": kept[0]}, {"name": "building", "kept": kept[1]}]})
    };
    assert!(!long(&phases([true, true])));
    assert!(long(&phases([true, false])) && long(&phases([false, false])));
}

/// The words of a refusal come from its document's `cause` alone: each change, note and
/// what follows it reads as the engine wrote it before it wrote none (its
/// `planner/document.rs` and `planner/build.rs` at 307b21b6, the source of these
/// strings), for a build's Python call and for an operation's.
#[test]
fn the_words_of_a_refusal_come_from_its_cause() {
    let way = |change: serde_json::Value, note: serde_json::Value, then: Option<&str>| {
        let mut w = json!({"change": change, "note": note});
        if let Some(t) = then {
            w["then"] = json!({"kind": t, "holder": null});
        }
        w
    };
    let budget = |memory: Option<u64>, threads: Option<u64>| {
        let mut c = json!({"kind": "budget"});
        if let Some(m) = memory {
            c["memory_bytes"] = json!(m);
        }
        if let Some(t) = threads {
            c["threads"] = json!(t);
        }
        c
    };
    let ways = vec![
        way(
            budget(Some(1_234_000_000), Some(1)),
            json!({"kind": "least", "threads": 1}),
            Some("in_adjacency"),
        ),
        way(
            budget(Some(2_500_000_000), Some(1)),
            json!({"kind": "smallest", "counted": true, "threads": 1}),
            None,
        ),
        way(
            json!({"kind": "machine", "memory_bytes": 70_000_000_000_u64}),
            json!({"kind": "none"}),
            None,
        ),
        way(
            json!({"kind": "default"}),
            json!({"kind": "default", "bytes": 8_000_000_000_u64}),
            None,
        ),
        way(
            budget(Some(3_000_000_000), None),
            json!({"kind": "least_for_all", "threads": 16}),
            None,
        ),
        way(
            budget(Some(2_600_000), None),
            json!({"kind": "at_least", "then": "the largest lists"}),
            None,
        ),
        way(
            budget(Some(64), None),
            json!({"kind": "for_all", "threads": 16}),
            None,
        ),
        way(
            budget(Some(1_200_000_001), None),
            json!({"kind": "least"}),
            Some("unbounded"),
        ),
        way(
            budget(Some(5_598_053_768), None),
            json!({"kind": "least", "threads": 16}),
            Some("per_node"),
        ),
        way(
            budget(Some(100_000_001), None),
            json!({"kind": "free"}),
            None,
        ),
        way(
            json!({"kind": "scratch_on_disk"}),
            json!({"kind": "none"}),
            None,
        ),
    ];
    let engine = json!({
        "schema": 1, "error": "InsufficientBudget", "step": "ingest",
        "needs_bytes": 2_500_000_000_u64, "budget_bytes": 2_000_000_000_u64,
        "smallest_budget_bytes": null, "when": "checkpoint",
        "arithmetic": {"count": 0, "unit": "nodes", "bytes_each": 0},
        "machine_memory_bytes": 61_000_000_000_u64,
        "cause": {"code": "budget", "threads": 16, "named": "out_adjacency",
                  "on_disk": false, "beyond_machine": false, "ways": ways},
        "changed": false,
    });
    let doc = message::refusal(&engine, message::PythonCall::Written("eg.read(\"e.txt\")"));
    assert_eq!(doc["message"], "Not enough memory to go on.");
    assert_eq!(
        doc["why"],
        "ingest needs at least 2.5 GB for its out-adjacency, now counted exactly. The \
         in-adjacency is counted once that is written. The budget is 2.0 GB."
    );
    // Once its identifiers are read, what is not known yet is what its way may be refused at: the
    // largest lists, or the next type of node, while nothing is known to be enough.
    let mut identified = engine.clone();
    identified["cause"]["named"] = "identifiers".into();
    for (enough, then) in [
        (
            json!(5_000_000_000_u64),
            "The size of the largest lists is known only after them.",
        ),
        (
            Value::Null,
            "Those of the next type of node are read after them.",
        ),
    ] {
        identified["cause"]["at_most_bytes"] = enough;
        let document = message::refusal(
            &identified,
            message::PythonCall::Written("eg.read(\"e.txt\")"),
        );
        let needs = "needs at least 2.5 GB, now its identifiers are read";
        assert_eq!(
            document["why"],
            format!("ingest {needs}. {then} The budget is 2.0 GB.")
        );
        let refused = message::Refused {
            document: &document,
            operation: "read",
            graph: "e.txt",
        };
        let python = message::refused(Surface::Python, &refused);
        assert_eq!(
            python.headline,
            format!("read() cannot go on: it {needs}; the budget is 2.0 GB.")
        );
        assert_eq!(python.why, [then]);
    }
    // A refusal at a checkpoint that names the parts of what it needs counted nothing:
    // a read admitted again once its plain copy is written. Its words are those of a
    // refusal before any work.
    let mut sampled = engine.clone();
    sampled["cause"] = json!({
        "code": "budget", "threads": 1, "on_disk": false, "beyond_machine": false, "ways": [],
        "parts": {"holders": [{"name": "identifier dictionary", "bytes": 2_300_000_000_u64}]},
    });
    let again = message::refusal(
        &sampled,
        message::PythonCall::Written("eg.read(\"e.txt.gz\")"),
    );
    assert_eq!(again["when"], "checkpoint");
    assert_eq!(again["message"], "Not enough memory for this step.");
    assert_eq!(
        again["why"],
        "ingest needs 2.5 GB on 1 thread: 2.3 GB for the identifier dictionary and 200 MB \
         for the rest. The budget is 2.0 GB."
    );
    // Of a plan made on the plain copy, the refusal first says what the copy shows, then
    // P-13's sentence, on both surfaces: its bytes or its rows where the first plan guessed
    // fewer, and else that it is of the copy. Figures that read alike are not compared.
    for (bytes, rows, command, python) in [
        (
            1_200_000_000_u64,
            30_000_000,
            "The plain copy of e.txt.gz holds 1.2 GB, more than the 400 MB its plan guessed. ingest",
            "the plain copy of e.txt.gz holds 1.2 GB, more than the 400 MB its plan guessed, so it",
        ),
        (
            400_000_001,
            60_000_000,
            "The plain copy of e.txt.gz holds 400 MB in ~60.0 M rows, more than the ~26.7 M its \
             plan guessed. ingest",
            "the plain copy of e.txt.gz holds 400 MB in ~60.0 M rows, more than the ~26.7 M its \
             plan guessed, so it",
        ),
        (
            390_000_000,
            26_666_670,
            "On the plain copy of e.txt.gz, which holds 390 MB, ingest",
            "on the plain copy of e.txt.gz, which holds 390 MB, it",
        ),
    ] {
        sampled["cause"]["copy"] = json!({
            "input": "e.txt.gz", "bytes": bytes, "guessed_bytes": 400_000_000_u64,
            "rows": rows, "guessed_rows": 26_666_666_u64,
        });
        let copied = message::refusal(
            &sampled,
            message::PythonCall::Written("eg.read(\"e.txt.gz\")"),
        );
        assert_eq!(copied["message"], "Not enough memory to go on.");
        let needs = "needs 2.5 GB on 1 thread: 2.3 GB for the identifier dictionary and 200 MB \
                     for the rest";
        assert_eq!(
            copied["why"],
            format!("{command} {needs}. The budget is 2.0 GB.")
        );
        let refused = message::Refused {
            document: &copied,
            operation: "read",
            graph: "e.txt.gz",
        };
        assert_eq!(
            message::refused(Surface::Python, &refused).headline,
            format!("read() cannot go on: {python} {needs}; the budget is 2.0 GB.")
        );
    }
    let got: Vec<[&str; 3]> = doc["ways_forward"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            let text = |k: &str| w[k].as_str().unwrap();
            [text("command"), text("python"), text("note")]
        })
        .collect();
    let at_least = "a machine with at least 70 GB of memory";
    assert_eq!(
        got,
        [
            [
                "--memory 1.3GB --threads 1",
                "eg.read(\"e.txt\", memory=\"1.3GB\", threads=1)",
                "the least it needs (1 thread); the in-adjacency is counted once the \
                 out-adjacency is written",
            ],
            [
                "--memory 2.5GB --threads 1",
                "eg.read(\"e.txt\", memory=\"2.5GB\", threads=1)",
                "the smallest budget that works for this graph (1 thread)",
            ],
            [at_least, at_least, ""],
            [
                "leave out --memory",
                "leave out memory=",
                "the default: 8.0 GB now"
            ],
            [
                "--memory 3GB",
                "eg.read(\"e.txt\", memory=\"3GB\")",
                "the least for all 16 threads",
            ],
            [
                "--memory 2.6MB",
                "eg.read(\"e.txt\", memory=\"2.6MB\")",
                "at least this; it may be refused again at the largest lists",
            ],
            [
                "--memory 64B",
                "eg.read(\"e.txt\", memory=\"64B\")",
                "the budget for all 16 threads",
            ],
            [
                "--memory 1.3GB",
                "eg.read(\"e.txt\", memory=\"1.3GB\")",
                "the least it needs; the rest need more, by the graph",
            ],
            [
                "--memory 5.6GB",
                "eg.read(\"e.txt\", memory=\"5.6GB\")",
                "the least it needs (16 threads); the per-node state needs more, by the input",
            ],
            [
                "--memory 110MB",
                "eg.read(\"e.txt\", memory=\"110MB\")",
                "what is free now"
            ],
            [
                "--temp-dir DIR",
                "eg.read(\"e.txt\", temp_dir=\"DIR\")",
                "scratch on a disk, not in memory",
            ],
        ]
    );
    // An operation's lighter value and the call its entry offers in place of one it
    // cannot run: written from the entry, as the call was asked.
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let lighter = json!({
        "schema": 1, "error": "InsufficientBudget", "step": "pagerank",
        "needs_bytes": 2000, "budget_bytes": 1000, "smallest_budget_bytes": 2000,
        "arithmetic": {"count": 10, "unit": "nodes", "bytes_each": 200},
        "cause": {"code": "budget", "threads": 1,
                  "parts": {"holders": [{"name": "ranks", "bytes": 1600, "count": 10,
                                         "each_bytes": 160}]},
                  "on_disk": true, "beyond_machine": false,
                  "ways": [way(json!({"kind": "lighter", "parameter": "precision", "value": "low"}),
                               json!({"kind": "gives", "words": "half"}), None)]},
        "changed": false,
    });
    let doc = message::refusal(&lighter, message::PythonCall::Call(&pagerank));
    assert_eq!(
        doc["why"],
        "pagerank needs 2.0 kB on 1 thread: 1.6 kB for the ranks (10 × 160 bytes) and 400 B \
         for the rest. The budget is 1.0 kB. The edges stay on disk either way."
    );
    assert_eq!(
        (
            &doc["ways_forward"][0]["command"],
            &doc["ways_forward"][0]["python"]
        ),
        (
            &json!("--precision low"),
            &json!("g.pagerank(precision=\"low\")")
        )
    );
    let strong = everygraph_engine::call(
        "components",
        [("strong", everygraph_kernels::operation::Value::Bool(true))],
    )
    .unwrap();
    let instead = json!({
        "schema": 1, "error": "Unsupported", "operation": "components",
        "cause": {"code": "cannot", "cannot": "no_regime",
                  "ways": [way(json!({"kind": "parameters", "parameters": {"strong": false}}),
                               json!({"kind": "gives", "words": "weak components"}), None)]},
        "changed": false,
    });
    let doc = message::refusal(&instead, message::PythonCall::Call(&strong));
    assert_eq!(
        (&doc["message"], &doc["reason"]),
        (
            &json!("components cannot be done on this graph."),
            &json!("the operation does not run in this regime")
        )
    );
    assert_eq!(
        (
            &doc["ways_forward"][0]["command"],
            &doc["ways_forward"][0]["python"]
        ),
        (&json!("leave out --strong"), &json!("g.components()"))
    );
    // P-15: when no budget on this machine is enough, the sentence says so, as the
    // contract's refusal of 2.6 B nodes (§ 3.5), naming the machine's memory as the
    // machine reports it, with two significant digits (§ 2.6): 61 GB, not 61.0 GB.
    let beyond = json!({
        "schema": 1, "error": "InsufficientBudget", "step": "pagerank",
        "needs_bytes": 83_700_000_000_u64, "budget_bytes": 8_000_000_000_u64,
        "smallest_budget_bytes": 83_700_000_000_u64,
        "arithmetic": {"count": 2_600_000_000_u64, "unit": "nodes", "bytes_each": 32},
        "machine_memory_bytes": 61_000_000_000_u64,
        "cause": {"code": "budget", "threads": 16,
                  "parts": {"state_bytes": 83_200_000_000_u64, "with": null},
                  "on_disk": true, "beyond_machine": true, "ways": []},
        "changed": false,
    });
    let doc = message::refusal(&beyond, message::PythonCall::Call(&pagerank));
    assert_eq!(
        doc["why"],
        "pagerank needs 83.7 GB on 16 threads: 83.2 GB for per-node state (2,600,000,000 \
         nodes × 32 bytes), and 500 MB for buffers and the graph's indexes. The budget is \
         8.0 GB, and this machine has 61 GB of memory in all, so no budget on it is \
         enough. The edges stay on disk either way."
    );
    let refused = message::Refused {
        document: &doc,
        operation: "pagerank",
        graph: "web.eg",
    };
    let python = message::refused(Surface::Python, &refused);
    assert_eq!(
        python.why,
        [
            "This machine has 61 GB of memory in all, so no budget on it is enough. The edges \
          stay on disk either way."
        ]
    );
    let above = json!({
        "schema": 1, "error": "UsageError", "step": "pagerank",
        "machine_memory_bytes": 61_000_000_000_u64,
        "cause": {"code": "above_machine", "asked_bytes": 80_000_000_000_u64, "ways": []},
        "changed": false,
    });
    let doc = message::refusal(&above, message::PythonCall::Call(&pagerank));
    assert_eq!(
        doc["why"],
        "The budget asks for 80.0 GB; this machine has 61 GB of memory in all."
    );
    // P-13 names the parts of what it needs and the rest; parts that are all of it leave
    // no rest, and one part alone is not joined: a build's stage of two holders and its
    // reserve, and a stage of one holder.
    let named = |needs: u64, holders: serde_json::Value| {
        let engine = json!({
            "schema": 1, "error": "InsufficientBudget", "step": "ingest",
            "needs_bytes": needs, "budget_bytes": 1_000_000_000_u64,
            "smallest_budget_bytes": needs,
            "cause": {"code": "budget", "threads": 1, "parts": {"holders": holders},
                      "on_disk": false, "beyond_machine": false, "ways": []},
            "changed": false,
        });
        let doc = message::refusal(&engine, message::PythonCall::Written("eg.read(\"e.txt\")"));
        doc["why"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        named(
            2_500_000_000,
            json!([{"name": "identifier dictionary", "bytes": 2_000_000_000_u64},
                   {"name": "key buffers", "bytes": 300_000_000},
                   {"name": "memory outside the ledger", "bytes": 200_000_000}])
        ),
        "ingest needs 2.5 GB on 1 thread: 2.0 GB for the identifier dictionary, 300 MB for \
         the key buffers and 200 MB for the memory outside the ledger. The budget is 1.0 GB."
    );
    assert_eq!(
        named(
            2_500_000_000,
            json!([{"name": "identifier dictionary", "bytes": 2_500_000_000_u64}])
        ),
        "ingest needs 2.5 GB on 1 thread: 2.5 GB for the identifier dictionary. The budget \
         is 1.0 GB."
    );
}

/// The sizes in the words of a refusal are the host's `size`, as every size the product
/// prints: a tie rounds half up (17,250,000 B is 17.3 MB), and a size that rounds to 100
/// of a unit drops its decimal (99,960,000 B is 100 MB). The engine's own copy, deleted
/// with its words, wrote 17.2 MB and 100.0 MB. The size each behind a count, and two
/// sizes at a count that round alike, keep their own rules.
#[test]
fn the_sizes_of_a_refusal_round_as_every_size_the_product_prints() {
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    let engine = json!({
        "schema": 1, "error": "InsufficientBudget", "step": "pagerank",
        "needs_bytes": 99_960_000, "budget_bytes": 17_250_000,
        "smallest_budget_bytes": 99_960_000,
        "arithmetic": {"count": 0, "unit": "nodes", "bytes_each": 0},
        "cause": {"code": "budget", "threads": 4,
                  "parts": {"holders": [{"name": "ranks", "bytes": 17_250_000}]},
                  "on_disk": true, "beyond_machine": false,
                  "ways": [{"change": {"kind": "default"},
                            "note": {"kind": "default", "bytes": 99_960_000}}]},
        "changed": false,
    });
    let doc = message::refusal(&engine, message::PythonCall::Call(&pagerank));
    assert_eq!(
        doc["why"],
        "pagerank needs 100 MB on 4 threads: 17.3 MB for the ranks and 82.7 MB for the rest. \
         The budget is 17.3 MB. The edges stay on disk either way."
    );
    assert_eq!(doc["ways_forward"][0]["note"], "the default: 100 MB now");
    // The size of each item behind a count is in bytes below 1 kB, one of them singular
    // (`docs/ux-contract.md` § 2.6), and a size from 1 kB on.
    for (each, words) in [(1, "1 byte"), (999, "999 bytes"), (1000, "1.0 kB")] {
        let mut counted = engine.clone();
        counted["cause"]["parts"]["holders"][0]["count"] = json!(16);
        counted["cause"]["parts"]["holders"][0]["each_bytes"] = json!(each);
        let doc = message::refusal(&counted, message::PythonCall::Call(&pagerank));
        let why = doc["why"].as_str().unwrap();
        assert!(
            why.contains(&format!("17.3 MB for the ranks (16 × {words}) and")),
            "{why}"
        );
    }
    // At a count, the two sizes take as many more decimals as they need to read apart
    // (`docs/ux-contract.md` § 3.5), and none when they read apart already.
    for (needs, budget, said) in [
        (2_540_000_000_u64, 2_500_000_000_u64, ("2.54 GB", "2.50 GB")),
        (1500, 1499, ("1.500 kB", "1.499 kB")),
        (
            5_000_000_001,
            5_000_000_000,
            ("5.000000001 GB", "5.000000000 GB"),
        ),
        (2_500_000_000, 2_000_000_000, ("2.5 GB", "2.0 GB")),
        (999, 998, ("999 B", "998 B")),
    ] {
        let exact = json!({
            "schema": 1, "error": "InsufficientBudget", "step": "ingest",
            "needs_bytes": needs, "budget_bytes": budget, "smallest_budget_bytes": needs,
            "when": "checkpoint",
            "cause": {"code": "budget", "threads": 1, "named": "exact", "on_disk": false,
                      "beyond_machine": false, "ways": []},
            "changed": false,
        });
        let doc = message::refusal(&exact, message::PythonCall::Written("eg.read(\"e.txt\")"));
        assert_eq!(
            doc["why"],
            format!(
                "ingest needs {}, now counted exactly. The budget is {}.",
                said.0, said.1
            )
        );
    }
}

/// Every reason the engine has for an operation that cannot run, as the closed schema of
/// `docs/ux-contract.md` § 6.1 lists them, has words, but the entry's own (`declared`).
#[test]
fn every_reason_an_operation_cannot_run_for_has_words() {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ux-contract.md");
    let contract = std::fs::read_to_string(contract).unwrap();
    let (_, codes) = contract.split_once("\"cannot\": {").unwrap();
    let (codes, _) = codes.split_once('}').unwrap();
    let (_, codes) = codes.split_once('[').unwrap();
    let codes: Vec<&str> = (codes.split('"').skip(1).step_by(2)).collect();
    assert!(codes.contains(&"declared") && codes.contains(&"negative_weights"));
    for code in codes.into_iter().filter(|&c| c != "declared") {
        assert!(!message::because(code).is_empty(), "{code}");
    }
}

/// A weight column that the graph does not have: the operation, the column asked, those
/// that can be one, nearest first, and the way forward, on both surfaces.
#[test]
fn a_weight_column_that_is_not_there_is_named_with_those_that_are() {
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    for (columns, says) in [
        (&[][..], "The graph has no column that can be a weight."),
        (
            &["amount"],
            "The graph has no column amunt that can be a weight; it has amount.",
        ),
        (
            &["amount", "fee"],
            "The graph has no column amunt that can be a weight; it has amount and fee.",
        ),
        (
            &["amount", "b", "c", "d", "e", "f", "g"],
            "The graph has no column amunt that can be a weight; it has amount, b, c, d, e and \
             2 more.",
        ),
    ] {
        let ways: Vec<Value> = (columns.iter().take(1))
            .map(|c| {
                json!({
                    "change": {"kind": "parameters", "parameters": {"weight": c}},
                    "note": {"kind": "none"}, "then": null,
                })
            })
            .collect();
        let engine = json!({
            "schema": 1, "error": "Unsupported", "operation": "pagerank", "column": "amunt",
            "cause": {
                "code": "cannot", "cannot": "no_property", "columns": columns, "ways": ways,
            },
            "changed": false,
        });
        let document = message::refusal(&engine, message::PythonCall::Call(&pagerank));
        for way in document["ways_forward"].as_array().unwrap() {
            assert_eq!(way["command"], "--weight amount");
            assert_eq!(way["python"], "g.pagerank(weight=\"amount\")");
        }
        for (surface, named) in [
            (Surface::Command, "pagerank"),
            (Surface::Python, "pagerank()"),
        ] {
            let refused = message::Refused {
                document: &document,
                operation: "pagerank",
                graph: "roads.eg",
            };
            let message = message::refused(surface, &refused);
            let headline = format!("{named} cannot be done on roads.eg.");
            assert_eq!(
                (message.headline, message.why),
                (headline, vec![says.into()])
            );
        }
    }
}

/// A column with values that a weight may not have (§ 6.1): one sentence that names the
/// column and what it holds, on both surfaces.
#[test]
fn a_column_that_cannot_weigh_is_named_with_what_it_holds() {
    let pagerank = everygraph_engine::call("pagerank", []).unwrap();
    for (code, holds) in [
        ("negative_weights", "negative values"),
        ("nan_weights", "NaN values"),
        ("infinite_weights", "infinite values"),
        ("weights_too_large", "a total too large to sum"),
        ("weights_too_small", "a total too small to sum"),
        ("weights_too_far_apart", "values too far apart"),
    ] {
        let engine = json!({
            "schema": 1, "error": "InvalidInput", "operation": "pagerank",
            "column": "length",
            "cause": {"code": "cannot", "cannot": code, "ways": []},
            "changed": false,
        });
        let document = message::refusal(&engine, message::PythonCall::Call(&pagerank));
        let said = format!("Cannot use length as a weight: it has {holds}.");
        assert_eq!(document["message"], said);
        assert_eq!(document["reason"], format!("it has {holds}"));
        for surface in [Surface::Command, Surface::Python] {
            let refused = message::Refused {
                document: &document,
                operation: "pagerank",
                graph: "roads.eg",
            };
            let message = message::refused(surface, &refused);
            assert_eq!((message.headline, message.why), (said.clone(), vec![]));
        }
    }
}
