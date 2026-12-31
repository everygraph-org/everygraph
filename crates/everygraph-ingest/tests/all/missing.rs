// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A word for no value at an end of an edge, `NA`: a node among codes of its form, and else a row
//! that cannot be read. The source of truth is `docs/spec/graph-semantics.md` § 2.3.

use everygraph_core::{ByteSource, Memory, MemorySource};
use everygraph_ingest::parquet::{self, Files, ParquetError, ParquetOptions, ParquetTable};
use everygraph_ingest::text::{
    IdType, Missing, OnInvalid, ProblemKind, Reading, TextError, TextOptions, TextReader, TimeUnit,
};

use proptest::prelude::*;

use crate::parquet::{
    Row, csv, options_for, rows_of, rows_of_blocks, table, text_options, writing,
};
use crate::support::parquet::{Ids as TableIds, Table, Values, Writing, columns};
use crate::text::{assert_same_everywhere, open_question, read};

/// Values for none, each with its cells.
fn cells(cells: &[(&str, u64)]) -> Vec<(String, u64)> {
    (cells.iter())
        .map(|&(value, cells)| (value.to_owned(), cells))
        .collect()
}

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
        missing: Missing::from_iter([missing]),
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
    assert_eq!(
        (rows.len(), summary.remarks.missing_cells),
        (2, cells(&[("N", 0)]))
    );
    let quoted = b"from,to,w\nZA,\"a \"\"b\"\"\",1\nNA,ZAF,2\n";
    let (_, rows, summary) = read(quoted, &options("a \"b\""));
    assert_eq!(
        (rows.len(), summary.remarks.missing_cells),
        (1, cells(&[("a \"b\"", 1)]))
    );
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
    let options = |missing: &[&str]| TextOptions {
        missing: missing.iter().copied().collect(),
        weight: Some("w".to_owned()),
        time: Some("t".to_owned()),
        ..TextOptions::default()
    };
    let na = options(&["NA"]);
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
    assert_eq!(counted, (3, 8, cells(&[("NA", 8)])));
    assert_same_everywhere(text.as_bytes(), &na);
    // As the same text with empty cells.
    let (_, empty, empty_summary) = read(text.replace("NA", "").as_bytes(), &options(&[]));
    assert_eq!(empty, rows);
    // Each value has its count, in one order whatever the one that they are given in: another letter
    // is none of its cells. Nothing is counted where nothing was asked.
    text += &row.replacen("anna", "none", 1);
    let (_, _, summary) = read(text.as_bytes(), &options(&["none", "Na", "NA", "none"]));
    let counted = cells(&[("NA", 8), ("Na", 0), ("none", 1)]);
    assert_eq!(summary.remarks.missing_cells, counted);
    assert!(empty_summary.remarks.missing_cells.is_empty());
}

/// A cell that has `missing` in Parquet is an empty one, whatever the type of its column and however
/// its pages are written: of the ends, of the types and of a table of nodes.
#[test]
fn the_missing_value_is_empty_in_each_column_of_parquet() {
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
    let texts = TableIds::Strings(source, target);
    let numbers = TableIds::Int64([1, 7, 3].map(Some).to_vec(), [7, 7, 8].map(Some).to_vec());
    let uuids = TableIds::Uuids(
        [1, 0xab, 3].map(Some).to_vec(),
        [2, 5, 0xab].map(Some).to_vec(),
    );
    // The text of a UUID in capitals is that UUID.
    let uuid = "00000000-0000-0000-0000-0000000000AB";
    let tables = [
        (of(texts.clone(), Some(types)), "NA", 5, 2),
        (of(texts, None), "NA", 4, 3),
        (of(numbers, None), "7", 3, 1),
        (of(uuids, None), uuid, 2, 1),
    ];
    for (table, missing, times, valid) in &tables {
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
                let options = ParquetOptions {
                    missing: Missing::from_iter([missing, "na"]),
                    ..options_for(&table)
                };
                let files = vec![MemorySource::new(table.write(&writing))];
                let table = ParquetTable::open(files, &options, &Memory::unlimited()).unwrap();
                let (rows, summary) = rows_of_blocks(&table).unwrap();
                assert_eq!(
                    (rows.len(), summary.missing_cells),
                    (*valid, cells(&[(missing, *times), ("na", 0)]))
                );
            }
        }
    }
    // The table of nodes: its row is not valid, and no edge is.
    let nodes = tables[1].0.write(&Writing::default());
    let files = vec![MemorySource::new(nodes.clone()), MemorySource::new(nodes)];
    let options = ParquetOptions {
        node_files: 1,
        node_id: Some("src".to_owned()),
        missing: Missing::from_iter(["NA"]),
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    let table = ParquetTable::open(files, &options, &Memory::unlimited()).unwrap();
    let (_, summary) = rows_of_blocks(&table).unwrap();
    assert_eq!((summary.node_rows, summary.invalid_nodes), (4, 2));
    assert_eq!(summary.missing_cells, cells(&[("NA", 2 + 4)]));
}

/// The valid rows of the text of `reader`, the number of the others, and its cells without a value.
fn rows_of_text(
    reader: &TextReader<impl ByteSource + Sync>,
) -> (Vec<Row>, u64, Vec<(String, u64)>) {
    let (rows, summary) = match reader.read(|batch| rows_of(&batch)) {
        Ok(out) => (out.batches.concat(), out.summary),
        Err(TextError::InvalidRows(summary)) => (Vec::new(), *summary),
        Err(e) => panic!("{e}"),
    };
    (rows, summary.invalid_rows, summary.remarks.missing_cells)
}

/// The Julian day of 1970-01-01, from which an `INT96` counts.
const EPOCH: u32 = 2_440_588;

/// A column of a weight or of a time in Parquet: its type, its values, those that a text has for
/// them, and the values for none, each with its cells.
type Typed<'a> = (&'a str, Values, [&'a str; 4], &'a [(&'a str, u64)]);

/// One table as a text and with columns of numbers and of times in Parquet is one graph: a value
/// for none is compared as a value of the type of its column, and one that the type cannot have is
/// in none of its cells.
#[test]
fn a_text_and_typed_columns_of_parquet_are_one_graph() {
    let days = ["2024-01-01", "9999-12-31", "1899-12-30", "2024-01-02"];
    let is_day = &[("1899-12-30", 1), ("9999-12-31", 1), ("NA", 0)][..];
    let weights: [Typed<'_>; 5] = [
        (
            "int64",
            Values::Int64(vec![5, 999, -999, 7]),
            ["5", "999", "-999", "7"],
            &[("-999", 1), ("999", 1), ("9999-12-31", 0), ("NA", 0)],
        ),
        (
            "int32 (INTEGER(32,false))",
            Values::Int32(vec![5, -1, 0, 7]),
            ["5", "4294967295", "0", "7"],
            &[("-1", 0), ("4294967295", 1)],
        ),
        (
            "int32",
            Values::Int32(vec![5, -1, 0, 7]),
            ["5", "-1", "0", "7"],
            &[("-1", 1), ("4294967295", 0)],
        ),
        (
            "float",
            Values::Float(vec![0.1, 999.0, f32::NAN, -0.5]),
            ["0.1", "999", "NaN", "-0.5"],
            &[("0.1", 1), ("999", 1), ("NA", 0), ("NaN", 1)],
        ),
        (
            "double",
            Values::Double(vec![0.1, 999.0, f64::NAN, -0.5]),
            ["0.1", "999", "NaN", "-0.5"],
            &[("-0.5", 1), ("0.10000001", 0), ("999", 1), ("NaN", 1)],
        ),
    ];
    let [first, last, zero, second] = [19_723, 2_932_896, -25_569, 19_724_i32];
    let of_days = [first, last, zero, second];
    let times: [Typed<'_>; 7] = [
        (
            "int32 (DATE)",
            Values::Int32(of_days.to_vec()),
            days,
            is_day,
        ),
        (
            "int64 (TIMESTAMP(MILLIS,true))",
            Values::Int64(of_days.map(|day| i64::from(day) * 86_400_000).to_vec()),
            days,
            is_day,
        ),
        (
            "int64 (TIMESTAMP(MICROS,true))",
            Values::Int64(vec![1, -1, 86_399_999_999, 2]),
            [
                "1970-01-01T00:00:00.000001",
                "1969-12-31T23:59:59.999999",
                "1970-01-01T23:59:59.999999",
                "1970-01-01T00:00:00.000002",
            ],
            &[
                ("1969-12-31T23:59:59.999999", 1),
                ("1970-01-01", 0),
                ("1970-01-01T00:00:00.0000010005", 0),
                ("1970-01-01T23:59:59.999999", 1),
            ],
        ),
        (
            "int96",
            Values::Int96(vec![
                [0, 0, EPOCH],
                [1000, 0, EPOCH - 1],
                [0, 0, EPOCH + 1],
                [0, 0, EPOCH + 2],
            ]),
            [
                "1970-01-01",
                "1969-12-31T00:00:00.000001",
                "1970-01-02",
                "1970-01-03",
            ],
            &[
                ("1969-12-31T00:00:00.000001", 1),
                ("1970-01-02", 1),
                ("1970-01-03T00:00:00.000000001", 0),
            ],
        ),
        (
            "int64",
            Values::Int64(vec![5, 0, -1, 7]),
            ["5", "0", "-1", "7"],
            &[("-1", 1), ("0", 1), ("007", 0)],
        ),
        (
            "int64 (INTEGER(64,false))",
            Values::Int64(vec![5, 0, 8, 7]),
            ["5", "0", "8", "7"],
            &[("0", 1), ("8", 1)],
        ),
        (
            "double",
            Values::Double(vec![5.5, 0.0, 999.0, 7.0]),
            ["5.5", "0", "999", "7"],
            &[("0", 1), ("999", 1)],
        ),
    ];
    let weights = weights.into_iter().map(|column| ("w", column));
    let times = times.into_iter().map(|column| ("t", column));
    for (role, (of_type, values, texts, given)) in weights.chain(times) {
        let (physical, logical) = of_type.split_once(' ').unwrap_or((of_type, ""));
        let schema = format!(
            "message t {{ required int64 src; required int64 dst; required {physical} {role} {logical}; }}"
        );
        let ends = [vec![10, 11, 12, 13], vec![11, 12, 13, 10]];
        let bytes = columns(
            &schema,
            &[
                Values::Int64(ends[0].clone()),
                Values::Int64(ends[1].clone()),
                values,
            ],
        );
        let mut text = format!("src,dst,{role}\n");
        for (row, cell) in texts.into_iter().enumerate() {
            text += &format!("{},{},{cell}\n", ends[0][row], ends[1][row]);
        }
        let asked = |is: bool| is.then(|| role.to_owned());
        let missing: Missing = given.iter().map(|(value, _)| *value).collect();
        let time_unit = (role == "t" && of_type == "double").then_some(TimeUnit::Microseconds);
        let of_text = TextOptions {
            weight: asked(role == "w"),
            time: asked(role == "t"),
            time_unit,
            missing: missing.clone(),
            ids: IdType::Signed,
            on_invalid: OnInvalid::Skip,
            ..TextOptions::default()
        };
        let of_table = ParquetOptions {
            weight: asked(role == "w"),
            time: asked(role == "t"),
            time_unit,
            missing,
            on_invalid: OnInvalid::Skip,
            ..ParquetOptions::default()
        };
        let source = MemorySource::new(text.as_bytes());
        let reader = TextReader::open_within(source, &of_text, &Memory::unlimited()).unwrap();
        let (rows, invalid, cells_of_text) = rows_of_text(&reader);
        let table = ParquetTable::open(
            vec![MemorySource::new(bytes)],
            &of_table,
            &Memory::unlimited(),
        );
        let (typed, counts) = rows_of_blocks(&table.unwrap()).unwrap();
        assert_eq!(typed, rows, "{role} {of_type}");
        let counted = cells(given);
        assert_eq!(counts.missing_cells, counted, "{role} {of_type}");
        assert_eq!(cells_of_text, counted, "{role} {of_type}");
        let found: u64 = given.iter().map(|(_, cells)| cells).sum();
        assert_eq!(
            [counts.invalid_rows, invalid],
            [found; 2],
            "{role} {of_type}"
        );
        let is_empty =
            |p: &parquet::Problem| p.column == role && p.kind == parquet::ProblemKind::Empty;
        assert!(counts.problems.iter().all(is_empty), "{role} {of_type}");
    }
}

/// A time is compared to its last digit, as pandas has the last one of its nanoseconds, and is no
/// value of a column whose unit does not have that digit.
#[test]
fn a_missing_time_is_the_whole_of_it() {
    const HOUR: i64 = 3_600_000_000_000;
    let nanos = Values::Int64(vec![i64::MAX, i64::MAX - 1, i64::MIN]);
    // 2024-01-01, at midnight and an hour later.
    let millis = Values::Int64(vec![1_704_067_200_000, 1_704_070_800_000, 0]);
    // Two 32-bit words of nanoseconds, then a day.
    let [hour, high] = [HOUR % (1 << 32), HOUR >> 32].map(|word| u32::try_from(word).unwrap());
    let int96 = Values::Int96(vec![
        [hour, high, 2_440_588],
        [hour, 0, 2_440_588],
        [hour, high, 2_440_589],
    ]);
    let cases: [(_, _, &[_]); 3] = [
        (
            "int64 t (TIMESTAMP(NANOS,true))",
            nanos,
            &[
                ("1677-09-21 00:12:43.145224192", 1),
                ("2262-04-11 23:47:16.854775", 0),
                ("2262-04-11 23:47:16.854775807", 1),
                ("9999-12-31", 0),
            ],
        ),
        (
            "int64 t (TIMESTAMP(MILLIS,true))",
            millis,
            &[
                ("1970-01-01", 1),
                ("2024-01-01T00:00:00.0005", 0),
                ("2024-01-01T01:00:00", 1),
            ],
        ),
        (
            "int96 t",
            int96,
            &[("1970-01-01 01:00:00", 1), ("1970-01-02 01:00:00", 1)],
        ),
    ];
    for (column, values, given) in cases {
        let bytes = columns(
            &format!("message t {{ required int64 a; required int64 b; required {column}; }}"),
            &[
                Values::Int64(vec![1, 2, 3]),
                Values::Int64(vec![2, 3, 1]),
                values,
            ],
        );
        let options = ParquetOptions {
            time: Some("t".to_owned()),
            missing: given.iter().map(|(value, _)| *value).collect(),
            on_invalid: OnInvalid::Skip,
            ..ParquetOptions::default()
        };
        let files = vec![MemorySource::new(bytes)];
        let table = ParquetTable::open(files, &options, &Memory::unlimited()).unwrap();
        let (rows, summary) = rows_of_blocks(&table).unwrap();
        assert_eq!((rows.len(), summary.missing_cells), (1, cells(given)));
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(128))]

    /// Any table, written any way the writer allows, without some of its values, is what the text
    /// reader gives of the same table as CSV without them.
    #[test]
    fn a_table_without_some_of_its_values_is_that_of_its_text(
        table in table(),
        writing in writing(),
        rows in proptest::collection::vec(0..1_000_usize, 1..4),
    ) {
        // A time is a date in one and a number in the other.
        let table = Table { time: None, ..table };
        let text = csv(&table);
        let text = String::from_utf8_lossy(&text);
        let cells: Vec<&str> = text.lines().skip(1).flat_map(|line| line.split(',')).collect();
        let cells = rows.iter().filter_map(|row| cells.get(row % cells.len().max(1)));
        let missing: Missing = cells.filter(|cell| !cell.is_empty()).copied().collect();
        let of_text = TextOptions { missing: missing.clone(), ..text_options(&table) };
        let of_table = ParquetOptions { missing, ..options_for(&table) };
        let source = MemorySource::new(csv(&table));
        let reader = TextReader::open_within(source, &of_text, &Memory::unlimited());
        let files = vec![MemorySource::new(table.write(&writing))];
        let read = ParquetTable::open(files, &of_table, &Memory::unlimited()).unwrap();
        let counts = |found: Result<(Vec<Row>, parquet::Summary), ParquetError>| match found {
            Ok((rows, summary)) => (rows, summary),
            Err(ParquetError::InvalidRows(summary)) => (Vec::new(), *summary),
            Err(e) => panic!("{e}"),
        };
        let (rows, summary) = counts(rows_of_blocks(&read));
        // A text whose first rows have no value for one of its columns is no table of edges.
        if let Ok(reader) = reader {
            let (of_text, invalid, cells) = rows_of_text(&reader);
            prop_assert_eq!(rows, of_text);
            prop_assert_eq!(summary.invalid_rows, invalid);
            prop_assert_eq!(summary.missing_cells, cells);
        }
    }
}

/// Files of edges in folders whose names give a column.
struct InFolders<'a>(Vec<(&'a str, &'a str)>, Vec<u8>);

impl Files for InFolders<'_> {
    type Source<'a>
        = MemorySource<Vec<u8>>
    where
        Self: 'a;

    fn count(&self) -> usize {
        self.0.len()
    }

    fn open(&self, _: usize) -> Result<Self::Source<'_>, ParquetError> {
        Ok(MemorySource::new(self.1.clone()))
    }

    fn folders(&self, file: usize) -> Vec<(String, String)> {
        let (name, value) = self.0[file];
        vec![(name.to_owned(), value.to_owned())]
    }
}

/// The name of a folder is the cell of each row of its files, and one of them says what the others
/// are: also where the first has a value for none, as Hive writes it.
#[test]
fn the_name_of_a_folder_may_be_a_missing_value() {
    let of_hive = "__HIVE_DEFAULT_PARTITION__";
    let edges = columns(
        "message t { required int64 a; required int64 b; }",
        &[Values::Int64(vec![1, 2]), Values::Int64(vec![2, 3])],
    );
    let open = |role: &str, values: [&'static str; 3], missing: &[&str]| {
        let files = InFolders(values.map(|value| ("in", value)).to_vec(), edges.clone());
        let options = ParquetOptions {
            weight: (role == "w").then(|| "in".to_owned()),
            time: (role == "t").then(|| "in".to_owned()),
            missing: missing.iter().copied().collect(),
            on_invalid: OnInvalid::Skip,
            ..ParquetOptions::default()
        };
        ParquetTable::open(files, &options, &Memory::unlimited())
    };
    for (role, values) in [
        ("t", [of_hive, "2024-01-01", "2024-01-02"]),
        ("t", ["2024-01-01", of_hive, "2024-01-02"]),
        ("t", [of_hive, "5", "6"]),
        ("w", [of_hive, "1.5", "2"]),
        ("w", ["1.5", "2", of_hive]),
    ] {
        let table = open(role, values, &[of_hive]).unwrap();
        let (rows, summary) = rows_of_blocks(&table).unwrap();
        assert_eq!((rows.len(), summary.invalid_rows), (4, 2), "{values:?}");
        assert_eq!(summary.missing_cells, cells(&[(of_hive, 2)]));
        let is_empty =
            |p: &parquet::Problem| p.to_string() == "in is empty" && values[p.file] == of_hive;
        assert!(summary.problems.iter().all(is_empty), "{values:?}");
        // Without it, it is no value of the column.
        assert!(open(role, values, &[]).is_err(), "{values:?}");
    }
    // A number that stands for none is no weight and no time.
    let table = open("w", ["1.5", "999", "2"], &["999"]).unwrap();
    assert_eq!(rows_of_blocks(&table).unwrap().0.len(), 4);
}
