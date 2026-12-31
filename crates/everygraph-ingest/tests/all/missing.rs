// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A word for no value at an end of an edge, `NA`: a node among codes of its form, and else a row
//! that cannot be read. The source of truth is `docs/spec/graph-semantics.md` § 2.3.

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
use everygraph_ingest::text::{
    IdType, OnInvalid, ProblemKind, Reading, TextError, TextOptions, TextReader,
};

use crate::parquet::{options_for, rows_of_blocks};
use crate::support::parquet::{Ids as TableIds, Table, Writing};
use crate::text::{assert_same_everywhere, open_question, read};

/// Those of `text`, each row that is not valid for a word for no value.
fn found(text: &str, options: &TextOptions) -> (Vec<u64>, u64) {
    let (_, _, summary) = read(text.as_bytes(), options);
    let lines = summary.problems.iter().map(|p| {
        assert_eq!(p.kind, ProblemKind::NoValue, "{text}: {p}");
        p.line
    });
    let nodes = summary.remarks.missing_as_nodes;
    let first = summary.remarks.first_missing;
    assert_eq!(
        first.is_some_and(|word| text.contains(word.as_str())),
        nodes > 0
    );
    (lines.collect(), nodes)
}

/// A table, the lines of its rows that are not valid for such a word, and the words that are nodes.
const TABLES: [(&str, &[u64], u64); 26] = [
    // Codes of countries, of two letters and of three, of currencies and of shares.
    ("from,to,n\nZA,NA,120\nBW,ZA,33\nNA,ZM,8\n", &[], 2),
    ("from,to\nza,na\nbw,za\n", &[], 1),
    ("from,to\nZAF,NA\nBWA,ZAF\n", &[2], 0),
    ("from,to\nEUR,USD\nUSD,NAN\nGBP,EUR\n", &[], 1),
    ("ticker,held_by\nAAPL,BRK\nNAN,VTI\nMSFT,BRK\n", &[], 1),
    ("ticker,held_by\nF,VTI\nNULL,BRK\nAAPL,BRK\n", &[], 1),
    // As R writes them: text between quotes, and what is missing without.
    (
        "\"from\",\"to\"\n\"anna\",\"bruno\"\n\"carla\",NA\n",
        &[3],
        0,
    ),
    (
        "\"from\",\"to\"\n\"ZA\",\"NA\"\n\"BW\",NA\n\"ZM\",\"BW\"\n",
        &[3],
        1,
    ),
    (
        "\"\",\"from\",\"to\"\n\"1\",\"anna\",\"bruno\"\n\"2\",NA,\"carla\"\n",
        &[3],
        0,
    ),
    // Among numbers, and among names.
    ("from,to\n1,12\n2,NA\n3,1\n", &[3], 0),
    ("from,to\n1,12\n2,NaN\n3,1\n", &[3], 0),
    ("from,to\n0x1f,0xa0\nnull,0x1f\n", &[3], 0),
    ("from,to\nanna,bruno\nNAN,carla\n", &[3], 0),
    ("from,to\nanna,bruno\nnone,carla\n", &[3], 0),
    ("from,to\nanna,bob\nnull,eve\n", &[3], 0),
    ("from,to\nA1,B2\nNA,A1\n", &[3], 0),
    ("from,to\nA,B\nB,NA\n", &[3], 0),
    ("from,to\nanna,bruno\n?,carla\n\\N,anna\n", &[3, 4], 0),
    ("from,to\nZA,BW\n-,ZA\n", &[3], 0),
    ("anna bruno\nNA carla\ndario elena\n", &[2], 0),
    // Names that only look like one.
    ("from,to\nNa,Cl\nK,Cl\n", &[], 0),
    ("from,to\nNan,Rosa\nAnn,Nan\n", &[], 0),
    ("from,to\nnadia,nano\nnana,nadia\n", &[], 0),
    // Only in one end: the other says nothing of it.
    ("from,to\nZA,anna\nNA,bruno\n", &[], 1),
    ("from,to\nZA,anna\nBW,NA\n", &[3], 0),
    ("from,to\nZA,1\nNA,NA\n", &[3], 0),
];

/// Each word is a node or its row is not valid by the other values of its column. The first lines
/// say it for the whole text: a word far below them is treated as one in them, and counted.
#[test]
fn a_word_for_no_value_is_a_node_only_among_codes_of_its_form() {
    let auto = TextOptions::default();
    for (text, lines, times) in TABLES {
        assert_eq!(found(text, &auto), (lines.to_vec(), times), "{text}");
        assert_same_everywhere(text.as_bytes(), &auto);

        // As text that is asked for each is a node, with nothing to say.
        let ids = TextOptions {
            ids: IdType::String,
            ..auto.clone()
        };
        assert_eq!(found(text, &ids), (Vec::new(), 0), "{text}");

        // The rows with such a word below 300 of the others, which have none.
        let has_word = |line: &&str| {
            let mut cells = line.split([',', ' ']).map(|cell| cell.trim_matches('"'));
            cells.any(|cell| {
                [
                    "NA", "na", "NAN", "NaN", "NULL", "null", "none", "?", "\\N", "-",
                ]
                .contains(&cell)
            })
        };
        let (words, others): (Vec<&str>, Vec<&str>) = text.lines().partition(|line| has_word(line));
        let head = usize::from(text.contains("from") || text.contains("ticker"));
        if words.is_empty() || others.len() == head {
            continue;
        }
        let (head, others) = others.split_at(head);
        let body = [others.repeat(300), words].concat();
        let late = [head, &body[..]].concat().join("\n");
        let (problems, nodes) = found(&late, &auto);
        assert_eq!((problems.len(), nodes), (lines.len(), times), "{late}");
    }
}

/// A column of such words alone is no column of codes, and a text whose rows are all without a value
/// is refused also where these are left out: no graph is made of none of the rows.
#[test]
fn no_graph_is_made_of_no_row() {
    for text in [
        "from,to\n1,NA\n2,NA\n3,NA\n",
        "from,to\nanna,NA\nbruno,NA\n",
        "from,to\n?,anna\n-,bruno\n",
        "from,to\nNA,NA\n",
    ] {
        for on_invalid in [OnInvalid::Refuse, OnInvalid::Skip] {
            let options = TextOptions {
                on_invalid,
                ..TextOptions::default()
            };
            let source = MemorySource::new(text.as_bytes());
            let reader = TextReader::open_within(source, &options, &Memory::unlimited()).unwrap();
            let Err(TextError::InvalidRows(summary)) = reader.read(|batch| batch.len()) else {
                panic!("{text} is read");
            };
            let rows = text.lines().count() as u64 - 1;
            assert_eq!((summary.rows, summary.invalid_rows), (0, rows), "{text}");
            let of_none = |kind| kind == ProblemKind::NoValue;
            assert!(summary.problems.iter().all(|p| of_none(p.kind)), "{text}");
        }
    }
}

/// Where a column has such words alone, the call of the table that has them as nodes asks for text:
/// the rows of each table that a refusal offers are read.
#[test]
fn each_table_with_a_column_of_words_for_no_value_has_rows() {
    for (text, tables) in [
        ("17\tnan\t\n23\tNA\t\n", 1),
        ("r0,NA,16,6\nr1,NA,13,10\nr2,?,27,30\n", 2),
        ("anna - bruno\ncarla - dora\n", 2),
        ("user,friend,city\nanna,NA,Rome\ncarla,NA,Oslo\n", 2),
    ] {
        let auto = TextOptions::default();
        let open = open_question(text, &auto);
        assert_eq!(open.readings.len(), tables, "{text}");
        let of_words = |reading: &&Reading| reading.call.ids == Some(IdType::String);
        assert_eq!(open.readings.iter().filter(of_words).count(), 1, "{text}");
        for reading in open.readings {
            let (_, rows, summary) = read(text.as_bytes(), &reading.call.on(&auto));
            assert_eq!(
                (rows.is_empty(), summary.invalid_rows),
                (false, 0),
                "{text}"
            );
        }
    }
}

/// `missing` makes a cell with that value an empty one, in every column: an end without a value, or
/// a column that has none.
#[test]
fn a_cell_with_the_missing_value_is_an_empty_one() {
    let options = |missing: &str| TextOptions {
        missing: Some(missing.to_owned()),
        weight: Some("w".to_owned()),
        ..TextOptions::default()
    };
    for (text, missing) in [
        ("from,to,w\nZA,NA,1\nBW,ZA,2\nNA,ZM,8\n", "NA"),
        (
            "from,to,w\n\"ZA\",\"no data\",1\nBW,ZA,2\n\"no data\",ZM,8\n",
            "no data",
        ),
        ("from,to,w\n7,999,1\n8,7,2\n999,8,8\n", "999"),
    ] {
        let (_, rows, summary) = read(text.as_bytes(), &options(missing));
        let problems: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
        let empty = [(2, ProblemKind::Empty), (4, ProblemKind::Empty)];
        assert_eq!((rows.len(), &problems[..]), (1, &empty[..]), "{text}");
        assert_eq!(summary.remarks.missing_as_nodes, 0);
        assert_same_everywhere(text.as_bytes(), &options(missing));
    }
    // It is the whole value of a cell, and no part of one; and as it is without the quotes.
    let (_, rows, summary) = read(b"from,to,w\nZA,NAM,1\nNA,ZAF,2\n", &options("N"));
    assert_eq!((rows.len(), summary.remarks.missing_cells), (2, Some(0)));
    let quoted = b"from,to,w\nZA,\"a \"\"b\"\"\",1\nNA,ZAF,2\n";
    let (_, rows, summary) = read(quoted, &options("a \"b\""));
    assert_eq!((rows.len(), summary.remarks.missing_cells), (1, Some(1)));
}

/// The rule is one for the ends, the types, the weight and the time, and the cells are counted, each
/// once, in the columns that are read: not in `note`, nor in a row that has not its cells.
#[test]
fn the_missing_value_is_empty_in_each_column_that_is_read() {
    let head = "source_type,source,target_type,target,note,w,t\n";
    let row = "user,anna,film,b7,\"NA\",1.5,2024-01-01\n";
    let mut text = [head, &row.repeat(3)].concat();
    for value in ["user", "anna", "film", "b7", "1.5", "2024-01-01"] {
        text += &row.replacen(value, "NA", 1);
    }
    text += "NA,NA,film,b7,\"two\nlines\",1.5,2024-01-01\n";
    text += "NA,NA,film\n";
    let options = |missing: Option<&str>| TextOptions {
        missing: missing.map(str::to_owned),
        weight: Some("w".to_owned()),
        time: Some("t".to_owned()),
        ..TextOptions::default()
    };
    let na = options(Some("NA"));
    let (_, rows, summary) = read(text.as_bytes(), &na);
    let columns = summary.problems.iter().filter(|p| p.column.is_some());
    let columns: Vec<_> = columns.map(|p| p.column.as_deref().unwrap()).collect();
    let source = "source";
    assert_eq!(
        columns,
        [
            "source_type",
            source,
            "target_type",
            "target",
            "w",
            "t",
            source
        ]
    );
    let counted = (
        rows.len(),
        summary.invalid_rows,
        summary.remarks.missing_cells,
    );
    assert_eq!(counted, (3, 8, Some(8)));
    assert_same_everywhere(text.as_bytes(), &na);
    // As the same text with empty cells.
    let (_, empty, _) = read(text.replace("NA", "").as_bytes(), &options(None));
    assert_eq!(empty, rows);
    // Another letter is none of its cells; and nothing is counted where nothing was asked.
    for (missing, cells) in [(Some("Na"), Some(0)), (None, None)] {
        let (_, _, summary) = read(text.as_bytes(), &options(missing));
        assert_eq!(summary.remarks.missing_cells, cells);
    }
}

/// The text columns of Parquet, of the ends, of the types and of a table of nodes, have the same
/// rule, however their pages are written; a column of numbers has nulls for it.
#[test]
fn the_missing_value_is_empty_in_the_text_columns_of_parquet() {
    let names = |names: [&str; 6]| names.map(|name| Some(name.as_bytes().to_vec())).to_vec();
    let ends = [
        names(["anna", "NA", "carla", "NA", "NAN", "eva"]),
        names(["b1", "b2", "NA", "NA", "b5", "b6"]),
    ];
    let types = [
        names(["user"; 6]),
        names(["film", "x", "x", "x", "film", "NA"]),
    ];
    let of = |ids, types| Table {
        ids,
        weight: None,
        time: None,
        types,
        optional: false,
    };
    let [source, target] = ends.clone();
    let tables = [
        (
            of(
                TableIds::Strings(source.clone(), target.clone()),
                Some(types),
            ),
            5,
            2,
        ),
        (of(TableIds::Strings(source, target), None), 4, 3),
        (
            of(TableIds::Int64(vec![Some(7); 3], vec![Some(8); 3]), None),
            0,
            3,
        ),
    ];
    for (table, cells, valid) in &tables {
        for optional in [false, true] {
            for (dictionary, delta) in [(true, false), (false, false), (false, true)] {
                let table = Table {
                    optional,
                    ..table.clone()
                };
                let writing = Writing {
                    dictionary,
                    delta,
                    ..Writing::default()
                };
                let options = |missing: &str| ParquetOptions {
                    missing: Some(missing.to_owned()),
                    ..options_for(&table)
                };
                let read = |missing| {
                    let files = vec![MemorySource::new(table.write(&writing))];
                    let table = ParquetTable::open(files, &options(missing), &Memory::unlimited());
                    let (rows, summary) = rows_of_blocks(&table.unwrap()).unwrap();
                    (rows.len(), summary.missing_cells)
                };
                assert_eq!(
                    read(if *cells > 0 { "NA" } else { "7" }),
                    (*valid, Some(*cells))
                );
                assert_eq!(read("na").1, Some(0));
            }
        }
    }
    // The table of nodes: its row is not valid, and no edge is.
    let nodes = tables[1].0.write(&Writing::default());
    let files = vec![MemorySource::new(nodes.clone()), MemorySource::new(nodes)];
    let options = ParquetOptions {
        node_files: 1,
        node_id: Some("src".to_owned()),
        missing: Some("NA".to_owned()),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    let table = ParquetTable::open(files, &options, &Memory::unlimited()).unwrap();
    let (_, summary) = rows_of_blocks(&table).unwrap();
    assert_eq!((summary.node_rows, summary.invalid_nodes), (4, 2));
    assert_eq!(summary.missing_cells, Some(2 + 4));
}
