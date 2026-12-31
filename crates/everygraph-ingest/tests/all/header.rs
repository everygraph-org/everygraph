// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is taken for, and the direction that its names say.

use std::fmt::Write as _;

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::text::{
    Call, Claim, Edit, FirstLine, Header, NoEnd, OnInvalid, ProblemKind, Question, Reading,
    TextError, TextOptions, TextReader,
};
use everygraph_oracle::rng::SplitMix64;

use crate::text::{assert_same_everywhere, open_question, read};

/// The table of cases of `docs/spec/graph-semantics.md` § 2.3, in its order.
#[test]
fn the_first_line_is_a_header_or_a_row_by_one_table_of_cases() {
    use FirstLine::{Guessed, Sure};
    let weighted = TextOptions {
        weight: Some("amount".into()),
        ..TextOptions::default()
    };
    let by_place = TextOptions {
        source: Some("2".into()),
        target: Some("3".into()),
        ..TextOptions::default()
    };
    let to_third = TextOptions {
        source: Some("1".into()),
        target: Some("3".into()),
        ..TextOptions::default()
    };
    let auto = TextOptions::default();
    for (text, options, header, how) in [
        // 1. Names that say a role or a direction, and those asked for.
        (
            "sender,receiver\nanna,bruno\nbruno,carla\n",
            &auto,
            true,
            Sure,
        ),
        ("From Account;To Account\na;b\n", &auto, true, Sure),
        ("src_ip src_port dst_ip\na b c\n", &auto, true, Sure),
        ("note,x,Weight\na,b,c\n", &auto, true, Sure),
        ("who,whom,amount\na,b,c\n", &weighted, true, Sure),
        ("payer,payee\n", &auto, true, Sure),
        // `parent` alone, or with another word, is a word.
        ("parent,house\nhouse,garden\n", &auto, false, Guessed),
        // The mark of every row is in the first line too, unless its words are of a header.
        (
            "bruno\t=>\tcarla\nugo\t=>\telsa\ngina\t=>\tdino\n",
            &to_third,
            false,
            Sure,
        ),
        ("from\t=>\tto\nugo\t=>\telsa\n", &auto, true, Sure),
        ("who\t-\twhom\nugo\t=>\telsa\n", &to_third, true, Guessed),
        // 2. Figures, and no word.
        ("1,2\n2,3\n", &auto, false, Sure),
        ("0 1\n2 3\n", &auto, false, Sure),
        ("1,2,NA\n2,3,4\n", &auto, false, Sure),
        // A line of tabs alone is empty: what is under it is the first line.
        ("\t\nwho\twhom\n1\t2\n", &auto, true, Sure),
        ("\t\n1\t2\n2\t3\n", &auto, false, Sure),
        ("\t\nanna\tbruno\ndora\tcarla\n", &auto, true, Guessed),
        // 3. The only line; an end that is a figure.
        ("anna,bruno\n", &auto, false, Guessed),
        ("anna,bruno,12\n", &auto, false, Guessed),
        (
            "anna,2024-01-02,bruno\ncarla,x,dora\n",
            &by_place,
            false,
            Guessed,
        ),
        ("x 1\n2 3\n", &auto, false, Guessed),
        // 4. An end of it is an end again, before a figure in another column is looked at.
        ("anna,bruno\nbruno,carla\n", &auto, false, Guessed),
        ("anna,bruno,home\ndora,anna,7\n", &auto, false, Guessed),
        ("a,b,c\nc,x,y\ny,z,w\n", &auto, true, Guessed),
        ("a,b,c\nc,x,b\n", &by_place, false, Guessed),
        // 5. Words over figures, whatever the ends are.
        ("payment,recipient\n1,2\n2,3\n", &auto, true, Sure),
        ("V1,V2\n1,2\n2,3\n", &auto, true, Sure),
        (
            "who,whom,amount\nanna,bruno,12\nTotal,,12\n",
            &auto,
            true,
            Sure,
        ),
        ("who whom since\nanna bruno 2024-01-02\n", &auto, true, Sure),
        ("id1,id2,amount\nuser1,user2,12\n", &auto, true, Sure),
        // No digit over an end that has one in every row: it may be a row, as `EGFR` over `TP53`.
        ("node,friend\nn1,m1\nn2,m2\n", &auto, true, Guessed),
        ("EGFR,MYC\nTP53,BRCA1\nCDK2,TP53\n", &auto, true, Guessed),
        (
            "node friend\nn1 m1\nde luca r2\nn3 m3\n",
            &TextOptions {
                on_invalid: OnInvalid::Skip,
                ..TextOptions::default()
            },
            true,
            Guessed,
        ),
        // Of the ends, and not of another column.
        ("anna,bruno,home\ncarla,dora,x5\n", &auto, true, Guessed),
        (
            "who;whom;2024;2025\n1;2;5;6\n2;3;1;2\n",
            &auto,
            true,
            Guessed,
        ),
        (
            "who;whom;amount;2024\nanna;bruno;5;6\n",
            &auto,
            true,
            Guessed,
        ),
        // What stands for no value is no word.
        ("anna,bruno,n.d.,5\ncarla,dora,3,6\n", &auto, false, Guessed),
        // 6. A name with a digit over one with a digit.
        ("user1,user2\nuser3,user4\n", &auto, false, Guessed),
        ("user1,user2,5\nuser3,user4,6\n", &auto, false, Guessed),
        // 7. A figure over what may be one.
        ("anna,bruno,12\ncarla,dora,7\n", &auto, false, Guessed),
        (
            "who;whom;2024;2025\nanna;bruno;5;6\n",
            &auto,
            false,
            Guessed,
        ),
        // 6. An end that is empty is of no valid row.
        (
            "Person 1,,mark\nbruno1,elena2,x\n",
            &TextOptions {
                source: Some("1".into()),
                target: Some("2".into()),
                ..TextOptions::default()
            },
            true,
            Guessed,
        ),
        // 8. Words over words: the separator says who wrote it.
        (
            "person,friend\nanna,bruno\ncarla,dora\n",
            &auto,
            true,
            Guessed,
        ),
        ("person\tfriend\nanna\tbruno\n", &auto, true, Guessed),
        ("V1,V2\nanna,bruno\n", &auto, true, Guessed),
        (
            "person friend\nanna bruno\ncarla dora\n",
            &auto,
            false,
            Guessed,
        ),
        // Or it has no value where every row has one, and not where another row has none too.
        (
            "who whom \"\"\nanna bruno 31\ncarla dora 9\n",
            &auto,
            true,
            Guessed,
        ),
        // Or no digit in a column where every row has one: two rows or more, since `home` over `x5`
        // may be two values.
        (
            "member friend room\nanna bruno b12e\ncarla dora 88d1x\n",
            &auto,
            true,
            Guessed,
        ),
        ("anna bruno home\ncarla dora x5\n", &auto, false, Guessed),
        (
            "anna bruno \"\"\ncarla dora 9\nelsa gina \"\"\n",
            &auto,
            false,
            Guessed,
        ),
        // A row that is whole under one that is not is no header: it has a figure, as every row.
        ("anna;bruno;;;7\ncarla;dora;x;y;3\n", &auto, false, Guessed),
        (
            "u8|u2|18||\nu5|u9|18||\nu7|u4|10|y1|y1\n",
            &auto,
            false,
            Guessed,
        ),
    ] {
        let (layout, _, _) = read(text.as_bytes(), options);
        assert_eq!(
            (layout.header.is_some(), layout.first_line),
            (header, how),
            "{text}"
        );
        assert_eq!(layout.first_row.is_none(), header, "{text}");
        assert_same_everywhere(text.as_bytes(), options);
    }
}

/// The caller says it, against every word of the file; the summary has the first row.
#[test]
fn a_header_that_is_asked_for_is_one_and_one_that_is_not_is_none() {
    for (header, rows, first_row) in [
        (Header::Present, 1, None),
        (Header::Absent, 2, Some("from, two lines")),
    ] {
        let options = TextOptions {
            header,
            ..TextOptions::default()
        };
        let (layout, found, _) = read(b"from,\"two lines\"\n1,2\n", &options);
        assert_eq!(layout.first_line, FirstLine::Asked);
        assert_eq!(layout.first_row.as_deref(), first_row);
        assert_eq!(found.len(), rows);
    }
    // A name of two lines is one line of the summary.
    let (layout, ..) = read(b"from,\"to\nwhom\"\n1,2\n", &TextOptions::default());
    assert_eq!(layout.header.unwrap(), ["from", "to whom"]);
}

/// Each pair of names, in any case and any order of the columns, says the direction; other
/// names say none.
#[test]
fn the_names_of_two_columns_say_the_direction() {
    let of = |header: &str| {
        let (layout, ..) = read(
            format!("{header}\n1,2,3\n").as_bytes(),
            &TextOptions::default(),
        );
        (layout.source, layout.target, layout.names_direction())
    };
    for (source, target) in [
        ("from", "to"),
        ("Source", "Target"),
        ("src", "dst"),
        ("sender", "receiver"),
        ("PAYER", "PAYEE"),
        ("buyer", "seller"),
        ("citing", "cited"),
        ("origin", "destination"),
        ("follower", "followed"),
        ("caller", "callee"),
        ("parent", "child"),
        ("from_address", "to_address"),
        ("source id", "Target ID"),
        ("src-ip", "dst-ip"),
        ("from.name", "to.name"),
    ] {
        assert_eq!(
            of(&format!("day,{source},{target}")),
            (1, 2, true),
            "{source}"
        );
        assert_eq!(
            of(&format!("{target},day,{source}")),
            (2, 0, true),
            "{source}"
        );
    }
    for names in [
        "from_address,to_name",
        "fromage,tomage",
        "sender_id,receiver_id",
        "to,tom",
        "person,friend",
    ] {
        assert_eq!(of(&format!("{names},day")), (0, 1, false), "{names}");
    }
    // The one of many that has its other.
    let many: Vec<String> = (0..20).map(|k| format!("from_{k}")).collect();
    let header = format!("{},to_19\n", many.join(","));
    let row = format!("{}\n", ["1"; 21].join(","));
    let (layout, ..) = read((header + &row).as_bytes(), &TextOptions::default());
    assert_eq!((layout.source, layout.target), (19, 20));
    assert!(layout.names_direction());
    // Exact names come first.
    assert_eq!(of("from_id,to_id,src"), (0, 1, true));
    assert_eq!(of("source,from_id,to_id"), (1, 2, true));
}

/// A column asked for is an end of the pair that holds it, however many pairs there are.
#[test]
fn a_column_asked_for_finds_the_other_of_its_pair() {
    let header: Vec<String> = (["from", "to"].iter())
        .flat_map(|end| (0..40).map(move |k| format!("{end}_{k}")))
        .collect();
    let text = format!(
        "{}\n{}\n",
        header.join(","),
        vec!["1"; header.len()].join(",")
    );
    let ends = |source: Option<&str>, target: Option<&str>| {
        let options = TextOptions {
            source: source.map(str::to_owned),
            target: target.map(str::to_owned),
            ..TextOptions::default()
        };
        let (layout, ..) = read(text.as_bytes(), &options);
        (layout.source, layout.target)
    };
    assert_eq!(ends(None, None), (0, 40));
    assert_eq!(ends(Some("from_30"), None), (30, 70));
    assert_eq!(ends(None, Some("to_30")), (30, 70));
    assert_eq!(ends(Some("to_30"), None), (70, 30));
}

/// What a table is by its first line: the source and the target, `None` where it has no header; or,
/// of one that is refused, what each of its tables counts on, with the two ends.
type Read = Result<Option<[usize; 2]>, Vec<(Vec<Claim>, [usize; 2])>>;

/// The first field of each row is its name, and the first line has none for it.
const ROWS: Claim = Claim::NamesRows { has_cell: false };
/// The first column, whose name is blank, numbers or names the rows.
const INDEX: Claim = Claim::NamesRows { has_cell: true };

fn nodes(with: &[usize], without: &[usize]) -> Claim {
    Claim::Nodes {
        with: with.to_vec(),
        without: without.to_vec(),
    }
}

fn read_by_names(text: &str, options: &TextOptions) -> Read {
    let source = MemorySource::new(text.as_bytes());
    match TextReader::open_within(source, options, &Memory::unlimited()) {
        Ok(reader) => {
            let layout = reader.layout();
            let header = layout.header.as_ref();
            Ok(header.map(|_| [layout.source, layout.target]))
        }
        Err(TextError::Open(open)) => Err((open.readings.into_iter())
            .map(|reading| (reading.counts_on, reading.ends))
            .collect()),
        Err(error) => panic!("{text}: {error:?}"),
    }
}

/// Each case is read as is expected; all that are not are in the message.
fn assert_read<'a>(cases: impl IntoIterator<Item = (&'a str, &'a TextOptions, Read)>) {
    let wrong: String = (cases.into_iter())
        .map(|(text, options, expected)| (text, read_by_names(text, options), expected))
        .filter(|(_, found, expected)| found != expected)
        .map(|(text, found, expected)| format!("\n{text}\n  is: {found:?}\n not: {expected:?}\n"))
        .collect();
    assert!(wrong.is_empty(), "{wrong}");
}

/// Where each row has one field more than the first line has names, all the signs together say
/// which column has none: the table is read where one answer is left, and refused with those that
/// are left where there are more. The source of truth is the table of
/// `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn a_column_that_the_names_leave_out_is_the_one_that_all_the_signs_say() {
    use Claim::{LastHasNoName as Last, TitleOrNoName as LastOrTitle};
    let auto = TextOptions::default();
    let rows = || (vec![ROWS], [1, 2]);
    let of = |claim| (vec![claim], [0, 1]);
    let cases = [
        // The rows are numbered, and only the columns after their numbers are alike.
        ("who whom\n1 a b\n2 b c\n", Ok(Some([1, 2]))),
        ("from,to,w\n1,7,5,0.5\n2,5,3,1\n", Ok(Some([1, 2]))),
        // Without names, pandas numbers the columns from 0, as the rows.
        ("0 1\n0 a b\n1 b c\n", Ok(Some([1, 2]))),
        // R puts both the names and the numbers of the rows in quotes. An empty text of its last
        // column is no mark.
        ("\"V1\" \"V2\"\n\"3\" 7 5\n\"8\" 5 3\n", Ok(Some([1, 2]))),
        (
            "\"a\" \"b\" \"note\"\n\"1\" \"x\" \"y\" \"\"\n\"2\" \"y\" \"z\" \"\"\n",
            Ok(Some([1, 2])),
        ),
        // The columns are aligned at their ends.
        ("  V1 V2\n3  7  5\n8  5  3\n", Ok(Some([1, 2]))),
        // A mark ends each row.
        ("a;b\n7;2;\n8;3;\n", Ok(Some([0, 1]))),
        ("a;b;n\n7;2;x;\n7;3;y;\n", Ok(Some([0, 1]))),
        // Numbers of rows whose last column is empty, or edges with a mark after them.
        ("a;b;n\n1;x;y;\n2;y;z;\n", Err(vec![rows(), of(Last)])),
        // Two columns are left for the first, and one has no value: they are edges.
        ("a;b\n1;2;\n2;3;\n", Ok(Some([0, 1]))),
        // A title over edges with a weight.
        (
            "My network\n1 2 5\n2 3 4\n",
            Err(vec![rows(), of(LastOrTitle)]),
        ),
        (
            "who whom\n0 7 5\n1 5 3\n",
            Err(vec![rows(), of(LastOrTitle)]),
        ),
        (
            "My network\nanna bruno 1\nbruno carla 2\n",
            Err(vec![rows(), of(LastOrTitle)]),
        ),
        // One row does not count.
        ("who whom\n1 a b\n", Err(vec![rows(), of(LastOrTitle)])),
        (
            "who whom\nx a b\ny b c\n",
            Err(vec![rows(), of(LastOrTitle)]),
        ),
        // No two rows have one name.
        ("who,whom\nRome,a,b\nRome,b,c\n", Err(vec![of(LastOrTitle)])),
        // A word is a name. The name of the last column is missing: it is a weight, a day, or what
        // no column after a number of a row would be.
        (
            "from,to\n1,anna,5\n2,bruno,7\n",
            Err(vec![rows(), of(Last)]),
        ),
        // Names in quotes are of a program that wrote those of the rows too. But the last name may
        // be missing where the two ends after the first fields are not alike, and these do not
        // count; and where two first fields are the same, which R never writes.
        (
            "\"from\",\"to\"\n\"1\",\"anna\",5\n\"2\",\"bruno\",6\n",
            Ok(Some([1, 2])),
        ),
        (
            "\"from\",\"to\"\n\"anna\",\"bruno\",5\n\"bruno\",\"carla\",6\n",
            Err(vec![rows(), of(Last)]),
        ),
        (
            "\"a\",\"b\"\n\"x\",\"y\",\"n\"\n\"x\",\"z\",\"m\"\n",
            Err(vec![rows(), of(Last)]),
        ),
        ("from to\n1 2 0.5\n2 3 0.7\n", Err(vec![of(Last)])),
        (
            "from,to\na,b,2026-01-05\nb,c,2026-01-06\n",
            Err(vec![of(Last)]),
        ),
        // A row that is as long as the names shows that they leave out none.
        ("from,to\n1,2\n2,3,x\n", Ok(Some([0, 1]))),
        ("7,8\n1,2,3\n2,3,4\n", Ok(None)),
    ];
    assert_read(cases.map(|(text, expected)| (text, &auto, expected)));
    let absent = TextOptions {
        header: Header::Absent,
        ..TextOptions::default()
    };
    let (layout, ..) = read(b"who whom\n1 a b\n2 b c\n", &absent);
    assert_eq!((layout.header, layout.source, layout.target), (None, 0, 1));
    assert_same_everywhere(b"who whom\n1 a b\n2 b c\n", &TextOptions::default());
}

/// Rows that count, under one name fewer than they have fields, have their numbers in the first
/// column, or lack the name of the last. Where neither the program that wrote them nor the text says
/// which, the table is read as the first, and the layout has the other. The source of truth is
/// `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn numbered_rows_under_one_name_fewer_have_the_other_table_beside_them() {
    let other = |text: &str, options: &TextOptions| {
        let (layout, ..) = read(text.as_bytes(), options);
        let table = |table: Box<Reading>| {
            assert_eq!(table.counts_on, [Claim::LastHasNoName], "{text}");
            let Call {
                skip_lines,
                weight,
                directed,
                ..
            } = table.call;
            (skip_lines.unwrap(), table.ends, weight, directed)
        };
        ([layout.source, layout.target], layout.other.map(table))
    };
    let auto = TextOptions::default();
    let edges_and_times = "source,target\n1,2,1217567877\n2,3,1217567878\n";
    for (text, expected) in [
        // Edges and their times, or edges of numbered rows, or what `write.table(quote=FALSE)`
        // of R writes.
        (edges_and_times, Some((1, [0, 1], None, Some(true)))),
        ("who whom\n1 a b\n2 b c\n", Some((1, [0, 1], None, None))),
        (
            "# a\n\nwho whom\n0 a b\n1 b c\n",
            Some((3, [0, 1], None, None)),
        ),
        (
            "from,to,weight\n1,7,5,3\n2,5,3,1\n",
            Some((1, [0, 1], None, Some(true))),
        ),
        // R and pandas leave a sign, and so does a mark that ends each row.
        ("\"who\" \"whom\"\n\"1\" 7 5\n\"2\" 5 3\n", None),
        ("  who whom\n0   7    5\n1   5    3\n", None),
        // The rows do not count.
        ("\"who\" \"whom\"\n\"3\" 7 5\n\"8\" 5 3\n", None),
    ] {
        assert_eq!(other(text, &auto), ([1, 2], expected), "{text}");
        assert_same_everywhere(text.as_bytes(), &auto);
    }
    let weighted = TextOptions {
        weight: Some("weight".to_owned()),
        ..TextOptions::default()
    };
    assert_eq!(
        other("from,to,weight\n1,7,5,3\n2,5,3,1\n", &weighted),
        ([1, 2], Some((1, [0, 1], Some("3".to_owned()), Some(true))))
    );
    // The columns that are asked for by their places are the ends of both.
    let asked = TextOptions {
        source: Some("2".to_owned()),
        target: Some("3".to_owned()),
        ..TextOptions::default()
    };
    assert_eq!(other(edges_and_times, &asked), ([1, 2], None));
    // A date or a number with a fraction is no end, whatever the names say.
    for third in ["3 Jan 2020", "1/2/2020", "EUR 5", "0.5"] {
        for names in ["source,target", "who,whom"] {
            let text = format!("{names}\n1,anna,{third}\n2,bruno,{third}\n");
            let found = read_by_names(&text, &auto).unwrap_err();
            let ends: Vec<_> = found.into_iter().map(|(_, ends)| ends).collect();
            assert_eq!(ends, [[0, 1]], "{text}");
        }
    }
}

/// A first line with one name fewer than each row has fields, and with a name that is blank too,
/// leaves two columns without a name. Each answer to the one goes with each to the other, and the
/// refusal says both. Two names that say a direction, the columns that are asked for, and a blank
/// after both ends leave the answers as they are. The source of truth is
/// `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn a_blank_name_in_a_first_line_that_is_one_name_short_is_a_question_of_its_own() {
    use Claim::LastHasNoName as Last;
    let auto = TextOptions::default();
    let second_of_two = Err(vec![
        (vec![Last, nodes(&[], &[1])], [0, 2]),
        (vec![Last, nodes(&[1], &[])], [0, 1]),
    ]);
    let cases = [
        // A mark ends each row, after a blank cell between the names, or before them.
        (
            "who,,whom\nanna,3,bruno,\nanna,4,carla,\n",
            second_of_two.clone(),
        ),
        (
            "who,Unnamed: 1,whom\nanna,knows,bruno,\nanna,likes,carla,\nbruno,likes,carla,\n",
            second_of_two.clone(),
        ),
        (
            "\twho\twhom\ng1\tanna\tbruno\t\ng1\tbruno\tcarla\t\n",
            Err(vec![
                (vec![Last, INDEX], [1, 2]),
                (vec![Last, nodes(&[0], &[])], [0, 1]),
            ]),
        ),
        // Where the first column has none, or the last, and `who` has the nodes, it is one table.
        (
            ",who,whom\n0,anna,bruno,\n1,bruno,carla,\n",
            Err(vec![
                (vec![nodes(&[1], &[0])], [1, 2]),
                (vec![Last, nodes(&[0], &[])], [0, 1]),
            ]),
        ),
        (
            "who,,whom\nanna,3,bruno,\nbruno,4,carla,\n",
            Err(vec![
                (vec![ROWS, nodes(&[2], &[])], [1, 2]),
                (vec![Last, nodes(&[], &[1])], [0, 2]),
                (vec![Last, nodes(&[1], &[])], [0, 1]),
            ]),
        ),
        // So it is with two blank names, and the table that is one either way is the first.
        (
            ",,mark\n0,anna,bruno,a\n1,bruno,carla,b\n",
            Err(vec![
                (vec![nodes(&[1, 2], &[0])], [1, 2]),
                (vec![ROWS, nodes(&[1], &[2])], [1, 3]),
                (vec![Claim::TitleOrNoName, nodes(&[0], &[1])], [0, 2]),
                (vec![ROWS, nodes(&[2], &[1])], [2, 3]),
            ]),
        ),
        // `write.table()` of R, of a table that has a column without a name.
        (
            "\"who\" \"Unnamed: 1\" \"whom\"\n\"1\" \"anna\" \"knows\" \"bruno\"\n\"2\" \"bruno\" \"likes\" \"carla\"\n",
            Err(vec![
                (vec![ROWS, nodes(&[], &[2])], [1, 3]),
                (vec![ROWS, nodes(&[2], &[])], [1, 2]),
            ]),
        ),
        (
            "\"Unnamed: 0\" \"who\" \"whom\"\n\"1\" 0 \"anna\" \"bruno\"\n\"2\" 1 \"bruno\" \"carla\"\n",
            Err(vec![
                (vec![ROWS, nodes(&[], &[1])], [2, 3]),
                (vec![ROWS, nodes(&[1], &[])], [1, 2]),
            ]),
        ),
        // It has no value, and is passed over by a form of the list.
        ("who,,whom\nanna,,bruno,\nbruno,,carla,\n", Ok(Some([0, 2]))),
        // Two names that say a direction are the ends, by each answer.
        (
            "source,,target\nanna,3,bruno,\nbruno,4,carla,\n",
            Ok(Some([0, 2])),
        ),
        (
            "\"source\" \"Unnamed: 1\" \"target\"\n\"1\" \"anna\" \"knows\" \"bruno\"\n\"2\" \"bruno\" \"likes\" \"carla\"\n",
            Ok(Some([1, 3])),
        ),
        (
            "source,,target\nx,anna,3,bruno\ny,bruno,4,carla\n",
            Err(vec![(vec![ROWS], [1, 3]), (vec![Last], [0, 2])]),
        ),
        // After both ends it changes nothing.
        (
            "who,whom,\nanna,bruno,3,\nanna,carla,4,\n",
            Ok(Some([0, 1])),
        ),
        (
            "who,whom,\nanna,bruno,3,\nbruno,carla,4,\n",
            Err(vec![(vec![ROWS], [1, 2]), (vec![Last], [0, 1])]),
        ),
        (
            "\"who\" \"whom\" \"Unnamed: 2\"\n\"1\" \"anna\" \"bruno\" 3\n\"2\" \"bruno\" \"carla\" 4\n",
            Ok(Some([1, 2])),
        ),
    ];
    assert_read(cases.map(|(text, expected)| (text, &auto, expected)));
    // The columns that are asked for are no question.
    let asked = TextOptions {
        source: Some("who".to_owned()),
        target: Some("whom".to_owned()),
        ..TextOptions::default()
    };
    let text = "who,,whom\nanna,3,bruno,\nanna,4,carla,\n";
    assert_eq!(read_by_names(text, &asked), Ok(Some([0, 2])));
}

/// A cell of the header that is blank, or `Unnamed: 0` as pandas calls it, is passed over only in
/// the forms of a closed list: its column is the first and counts from 0 or 1, or R wrote it, or it
/// has no value. It is an end only where two columns are all that is left. Every other table that
/// has one before an end is refused with each pair, and with every column without a name that the
/// pair counts on. A column that has a name is never passed over. The source of truth is the list
/// of `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn a_column_with_a_blank_name_is_passed_over_only_in_the_forms_of_the_list() {
    let auto = TextOptions::default();
    let ends = |with: &[usize], without: &[usize]| vec![nodes(with, without)];
    let first = Err(vec![(vec![INDEX], [1, 2]), (ends(&[0], &[]), [0, 1])]);
    let second = Err(vec![(ends(&[], &[1]), [0, 2]), (ends(&[1], &[]), [0, 1])]);
    // The first names the rows, and the one after it may have nodes, or none.
    let after_rows = Err(vec![(ends(&[], &[1]), [2, 3]), (ends(&[1], &[]), [1, 2])]);
    // Two columns without a name before the names: each may have nodes, or none.
    let two = |named: Option<[usize; 2]>| {
        let mut all = vec![
            (ends(&[0], &[1]), [0, 2]),
            (ends(&[0, 1], &[]), [0, 1]),
            (ends(&[1], &[0]), [1, 2]),
        ];
        if let Some(named) = named {
            all.swap(0, 1);
            all.insert(0, (ends(&[], &[0, 1]), named));
        }
        Err(all)
    };
    // A third column whose name is seldom that of nodes is in the condition of the option that has it.
    let or_amount = Err(vec![(ends(&[1], &[]), [0, 1]), (ends(&[2], &[1]), [0, 2])]);
    // So is a first one of codes with a point.
    let of_codes = Err(vec![
        (ends(&[0], &[1]), [0, 2]),
        (ends(&[0, 1], &[]), [0, 1]),
        (ends(&[1], &[0]), [1, 2]),
    ]);
    let cases = [
        // The first column counts from 0 or 1.
        ("Unnamed: 0,who,whom\n0,a,b\n1,b,c\n", Ok([1, 2])),
        ("Unnamed: 0,who,whom\n1,7,5\n2,5,3\n", Ok([1, 2])),
        (",user,item\n0,7,a\n1,5,b\n", Ok([1, 2])),
        (",who,whom\n0,a,b\n", Ok([1, 2])),
        // R wrote the first column: an empty name and every value in quotes, no two the same.
        (
            "\"\",\"who\",\"whom\"\n\"x\",\"a\",\"b\"\n\"y\",\"b\",\"c\"\n",
            Ok([1, 2]),
        ),
        (
            "\"\",\"friend\",\"c2\"\n\"elena\",\"gina\",\"2\"\n\"elena\",\"rita\",\"2\"\n",
            first.clone(),
        ),
        // No other first column is passed over: whole numbers that do not count, as those of a
        // table that was sorted or whose rows were chosen; names; codes with a point; dates; what
        // pandas calls `Unnamed: 0` in quotes.
        ("Unnamed: 0,who,whom\n3,a,b\n7,b,c\n", first.clone()),
        (",who,whom\n12,a,b\n7,b,c\n3,c,a\n", first.clone()),
        (",who,whom\n9,7,5\n4,5,3\n", first.clone()),
        (",who,whom\n2,a,b\n3,b,c\n", first.clone()),
        (",who,whom\n3,a,b\n3,b,c\n", first.clone()),
        (",who,whom\nx,a,b\ny,b,c\n", first.clone()),
        (
            "Unnamed: 0,a,b,score\nr1,p,q,0.4\nr2,s,t,0.7\n",
            first.clone(),
        ),
        // A column with a name that may be none is in the condition too.
        (
            "Unnamed: 0,friend,count\nanna,bruno,3\n",
            Err(vec![(ends(&[0], &[]), [0, 1]), (ends(&[2], &[0]), [1, 2])]),
        ),
        (
            "\"Unnamed: 0\",\"who\",\"whom\"\n\"x\",\"a\",\"b\"\n",
            first.clone(),
        ),
        (
            ",icd_b,patients\n250.00,401.9,12\n401.9,272.4,7\n",
            of_codes.clone(),
        ),
        (",who,whom\n2026-01-05,a,b\n2026-01-06,b,c\n", first.clone()),
        (
            // Three columns that may be none: each pair, that of the names first.
            ",icd_a,icd_b\nr,250.00,401.9\ns,401.9,272.4\n",
            Err(vec![
                (ends(&[1, 2], &[0]), [1, 2]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0, 2], &[1]), [0, 2]),
            ]),
        ),
        // An index of two levels, and a blank cell over nodes after one over the names of the rows.
        (
            "Unnamed: 0,Unnamed: 1,who,whom\nA,0,a,b\nA,1,b,c\nB,0,a,c\n",
            two(Some([2, 3])),
        ),
        (
            ",,friend,amount\nr1,a,b,0.5\nr2,b,c,1.5\n",
            Err(vec![
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[1], &[0]), [1, 2]),
                (ends(&[3], &[0, 1]), [2, 3]),
            ]),
        ),
        (
            "Unnamed: 0,Unnamed: 1,patients,ward\n3,250.00,401.9,a\n",
            Err(vec![
                (ends(&[0], &[1, 2]), [0, 3]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[1], &[0, 2]), [1, 3]),
                (ends(&[2], &[0, 1]), [2, 3]),
            ]),
        ),
        (",Unnamed: 0,friend\n3,a,b\n7,b,c\n", two(None)),
        // The first names the rows, and is passed over. The one after it is not the first: it is
        // the question, also where it counts as the first does, in a table that pandas wrote twice.
        (",,who,whom\n0,x,a,b\n1,y,b,c\n", after_rows.clone()),
        (
            "Unnamed: 0.1,Unnamed: 0,who,whom\n0,0,a,b\n1,1,b,c\n",
            after_rows.clone(),
        ),
        (
            ",Unnamed: 0,icd_b,patients\n0,250.00,401.9,12\n",
            Err(vec![
                (ends(&[1], &[2]), [1, 3]),
                (ends(&[1, 2], &[]), [1, 2]),
                (ends(&[2], &[1]), [2, 3]),
            ]),
        ),
        // After a name, no value says what it is: a count, a relation, a node, numbers that count,
        // numbers with a fraction, codes with a point, dates.
        ("who,,whom\nanna,3,bruno\nbruno,4,carla\n", second.clone()),
        ("who,,whom\nanna,knows,bruno\n", second.clone()),
        ("who,Unnamed: 1,whom\nanna,3,bruno\n", second.clone()),
        ("Name,Unnamed: 1,Amount\nanna,bruno,3\n", or_amount.clone()),
        ("Name,,Amount\nanna,bruno,3\n", or_amount.clone()),
        ("Name,,Amount\nanna,bruno,3.5\n", or_amount.clone()),
        ("who,,note\nanna,0,x\nbruno,1,y\n", second.clone()),
        ("who,,whom\na,0.5,b\nb,1.5,c\n", second.clone()),
        ("who,,whom\na,2026-01-05,b\n", second.clone()),
        (
            "Diagnoses,,patients\n250.00,401.9,12\n401.9,272.4,7\n",
            of_codes.clone(),
        ),
        (
            "Diagnoses,Unnamed: 1,patients\n250.00,401.9,12\n401.9,272.4,7\n",
            of_codes.clone(),
        ),
        (
            "Section,Unnamed: 1,Pages\n1.2,3.4,17\n1.3,3.4,18\n",
            of_codes.clone(),
        ),
        // Two of them after a name: the second is an end where the first has no nodes.
        (
            "Name,Unnamed: 1,Unnamed: 2,Friend\nanna,3,bruno,carla\n",
            Err(vec![
                (ends(&[], &[1, 2]), [0, 3]),
                (ends(&[1], &[]), [0, 1]),
                (ends(&[2], &[1]), [0, 2]),
            ]),
        ),
        (
            "Name,Unnamed: 1,Unnamed: 2,Amount\nanna,3,bruno,0.5\n",
            Err(vec![
                (ends(&[1], &[]), [0, 1]),
                (ends(&[2], &[1]), [0, 2]),
                (ends(&[3], &[1, 2]), [0, 3]),
            ]),
        ),
        // One that has no value is passed over, wherever it is.
        ("who,,whom\na,,b\n", Ok([0, 2])),
        (",who,whom\n,a,b\n", Ok([1, 2])),
        // One that has a name is never passed over: codes with a point, and dates, may be nodes, as
        // in a table whose columns all have a name.
        (
            ",icd_a,icd_b,patients,year\n0,250.00,401.9,12,2010\n1,401.9,272.4,7,2011\n",
            Err(vec![
                (ends(&[1, 2], &[]), [1, 2]),
                (ends(&[1], &[2]), [1, 3]),
                (ends(&[2], &[1]), [2, 3]),
                (ends(&[4], &[1, 2]), [3, 4]),
            ]),
        ),
        (
            "icd_a,icd_b,patients,year,\n250.00,401.9,12,2010,\n401.9,272.4,7,2011,\n",
            Err(vec![
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
                (ends(&[3], &[0, 1]), [2, 3]),
            ]),
        ),
        (
            ",user,score,item\n0,5,0.5,a\n1,6,0.7,b\n",
            Err(vec![(ends(&[], &[2]), [1, 3]), (ends(&[2], &[]), [1, 2])]),
        ),
        (
            ",date,store,customer\n0,2026-01-05,rome,anna\n1,2026-01-06,rome,bruno\n",
            Err(vec![(ends(&[], &[1]), [2, 3]), (ends(&[1], &[]), [1, 2])]),
        ),
        // Two columns are all that is left: they are the ends, whatever they hold. Where the first
        // names the rows, one column is left, and nothing says that the first is an end.
        ("Unnamed: 0,friend\nanna,bruno\n", Ok([0, 1])),
        ("Unnamed: 0,friend,\nanna,bruno,\n", Ok([0, 1])),
        ("Unnamed: 0,icd_b\n250.00,401.9\n", Ok([0, 1])),
        (",Unnamed: 0,friend\n0,a,b\n1,b,c\n", Ok([1, 2])),
        (
            "Unnamed: 0,friend\n0,a\n1,b\n",
            Err(vec![(ends(&[0], &[]), [0, 1])]),
        ),
        // A column without a name after both ends is as any column there.
        ("who,whom,\na,b,3\nb,c,4\n", Ok([0, 1])),
        // The names of a pair decide before all of this: the first column is one of a table whose
        // rows were chosen, were put in another order, or have a date each. A name of another
        // form is a name.
        ("from,,to\nanna,3,bruno\n", Ok([0, 2])),
        (",source,target,amount\n3,a,b,0.5\n7,b,c,1.5\n", Ok([1, 2])),
        (
            ",source,target,amount\n2,a,b,0.5\n0,b,c,1.5\n1,c,a,2.5\n",
            Ok([1, 2]),
        ),
        (
            ",source,target,amount\n2026-01-05,a,b,0.5\n2026-01-06,b,c,1.5\n",
            Ok([1, 2]),
        ),
        ("Unnamed: x,who,whom\na,b,c\n", Ok([0, 1])),
    ];
    assert_read(cases.map(|(text, expected)| (text, &auto, expected.map(Some))));
    // Nothing is known of a column after the 128th but its name: it has nodes, unless this is blank.
    let line = |first: &str, last: &str| format!("{first}{}{last}\n", ",".repeat(128));
    let text = [line("name", ",friend"), line("anna", "3,bruno")].concat();
    let by_place = Err(vec![
        (ends(&[], &[128]), [0, 129]),
        (ends(&[128], &[]), [0, 128]),
    ]);
    assert_eq!(read_by_names(&text, &auto), by_place);
    // What the caller asks for is no question, as an end or as a weight.
    let asked = |source: Option<&str>, weight: Option<&str>| TextOptions {
        source: source.map(str::to_owned),
        weight: weight.map(str::to_owned),
        ..TextOptions::default()
    };
    let text = "Unnamed: 0,who,whom\n0,a,b\n1,b,c\n";
    let source = asked(Some("Unnamed: 0"), None);
    assert_eq!(read_by_names(text, &source), Ok(Some([0, 1])));
    let text = "who,,whom\nanna,3,bruno\nbruno,4,carla\n";
    assert_eq!(
        read_by_names(text, &asked(None, Some("2"))),
        Ok(Some([0, 2]))
    );
}

/// A refusal shows four tables and says how many more there are: that of the names is the first, and
/// that of the first two columns is always one. Of too many questions it has no table.
#[test]
fn a_refusal_shows_the_first_of_many_tables_and_counts_the_others() {
    let line = |blanks: usize, last: &str| format!("{}{last}\n", ",".repeat(blanks));
    let row = |blanks: usize| {
        let cells: Vec<String> = (0..blanks + 2).map(|at| (at + 5).to_string()).collect();
        cells.join(",") + "\n"
    };
    for blanks in 1..12 {
        let text = [line(blanks, "who,whom"), row(blanks)].concat();
        let source = MemorySource::new(text.as_bytes());
        let opened = TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited());
        let Err(TextError::Open(open)) = opened else {
            panic!("{text} is of more than one table");
        };
        let ends: Vec<[usize; 2]> = open.readings.iter().map(|reading| reading.ends).collect();
        if blanks > 8 {
            assert_eq!(open.question, Question::TooMany(9), "{text}");
            assert_eq!((ends.len(), open.more), (0, 0), "{text}");
            continue;
        }
        // The names alone, each blank column with the first name, and each two blank ones.
        let all = 1 + blanks + blanks * (blanks - 1) / 2;
        assert_eq!(ends.len(), all.min(4), "{text}");
        assert_eq!(ends.len() + open.more, all, "{text}");
        assert_eq!(ends[0], [blanks, blanks + 1], "{text}");
        assert!(ends.contains(&[0, 1]), "{text}: {ends:?}");
    }
}

/// A column without a name in a table of two types of node: that the two ends are alike is no sign,
/// integers beside text are no question, and each answer has the type that is named after an end at
/// that end. The source of truth is the same section, and the names of the columns.
#[test]
fn the_types_of_node_go_with_the_ends_of_each_answer() {
    type Typed = ([usize; 2], [&'static str; 2]);
    type Case = (&'static str, [&'static str; 2], Result<Typed, Vec<Typed>>);
    let film = |ends| (ends, ["film", "user"]);
    let user = |ends| (ends, ["user", "film"]);
    let reader = |ends| (ends, ["reader", "book"]);
    let cases: [Case; 10] = [
        // The rows are numbered, and the ends are of integers and of text.
        (
            ",user,film\n33,4598,a\n12,77,b\n",
            ["user", "film"],
            Ok(user([1, 2])),
        ),
        (
            ",user,film\n33,4598,a\n12,77,b\n",
            ["film", "user"],
            Ok(film([2, 1])),
        ),
        (
            ",who,what\n0,4598,a\n1,77,b\n",
            ["reader", "book"],
            Ok(reader([1, 2])),
        ),
        (
            "\"who\" \"what\"\n\"1\" 4598 \"a\"\n\"2\" 77 \"b\"\n",
            ["reader", "book"],
            Ok(reader([1, 2])),
        ),
        // Whole numbers without order before two ends of text: these may be the first two.
        (
            ",who,what\n12,a,b\n7,b,c\n",
            ["reader", "book"],
            Err(vec![reader([1, 2]), reader([0, 1])]),
        ),
        (
            "who what\n1 a b\n2 b c\n",
            ["reader", "book"],
            Err(vec![reader([1, 2]), reader([0, 1])]),
        ),
        // The type of the column `film` is at its end of each pair.
        (
            ",film,seats\n7,a,3\n9,b,4\n",
            ["film", "user"],
            Err(vec![film([1, 2]), user([0, 1])]),
        ),
        (
            "user film\n1 5 a\n2 7 b\n",
            ["film", "user"],
            Err(vec![film([2, 1]), film([1, 0])]),
        ),
        // The direction of the names stays, and each type goes with its column.
        (
            "to from\nx a b\ny b c\n",
            ["to", "from"],
            Err(vec![([2, 1], ["from", "to"]), ([1, 0], ["from", "to"])]),
        ),
        // An answer gives both ends, so a type may have the name of a column that is none of them.
        (
            ",who,what,book\n12,a,b,x\n7,b,c,y\n",
            ["reader", "book"],
            Err(vec![reader([1, 2]), reader([0, 1])]),
        ),
    ];
    for (text, types, expected) in cases {
        let options = TextOptions {
            node_types: Some(types.map(str::to_owned)),
            ..TextOptions::default()
        };
        let source = MemorySource::new(text.as_bytes());
        let found = match TextReader::open_within(source, &options, &Memory::unlimited()) {
            Ok(reader) => {
                let layout = reader.layout();
                let types = layout.node_types.clone().unwrap();
                Ok(([layout.source, layout.target], types.names))
            }
            Err(TextError::Open(open)) => Err((open.readings.into_iter())
                .map(|reading| {
                    let types = reading.call.on(&options).node_types;
                    (reading.ends, types.unwrap())
                })
                .collect::<Vec<_>>()),
            Err(error) => panic!("{text}: {error:?}"),
        };
        let owned = |(ends, types): Typed| (ends, types.map(str::to_owned));
        let expected = (expected.map(owned))
            .map_err(|answers| answers.into_iter().map(owned).collect::<Vec<_>>());
        assert_eq!(found, expected, "{text} {types:?}");
    }
}

/// A mark that is between the two nodes of every row is no node: the table is refused, with the pair
/// around it first, which an arrow that points to the second says to be directed; an arrow that is a
/// column by itself, wherever it stands. Where it is in a text, no pair of columns has the nodes, and
/// the refusal has the marks to write in its place. An arrow in another column says nothing. The
/// source of truth is `docs/spec/graph-semantics.md` § 2.3.
#[test]
fn a_mark_between_the_two_nodes_of_an_edge_is_no_node_in_silence() {
    let auto = TextOptions::default();
    let beside = |ends, directed| vec![(ends, directed), ([0, 1], None)];
    // A time is no more a node than the arrow is: each pair of them counts on what they have.
    let after_time = |ends, others: Vec<[usize; 2]>| -> Vec<([usize; 2], Option<bool>)> {
        let others = others.into_iter().map(|ends| (ends, None));
        std::iter::once((ends, Some(true))).chain(others).collect()
    };
    let around = |directed| Some((beside([0, 2], directed), ""));
    let by_place = |instead| Some((vec![([0, 1], None)], instead));
    let mut wrong = String::new();
    for (text, expected) in [
        ("0 -> 1\n0 -> 2\n", around(Some(true))),
        (
            "anna -> bruno 0.5\nbruno -> carla 0.7\n",
            around(Some(true)),
        ),
        ("0,=>,1\n0,=>,2\n", around(Some(true))),
        ("a \u{2192} b\nb \u{2192} c\n", around(Some(true))),
        ("a --> b\nb --> c\n", around(Some(true))),
        (
            "10.0.0.1 > 10.0.0.2\n10.0.0.2 > 10.0.0.3\n",
            around(Some(true)),
        ),
        ("0 -- 1\n0 -- 2\n", around(None)),
        ("0 : 1\n0 : 2\n", around(None)),
        ("0 <- 1\n0 <- 2\n", around(None)),
        // A head on both sides is no direction.
        (
            "10.0.0.1 <-> 10.0.0.2\n10.0.0.2 <-> 10.0.0.3\n",
            around(None),
        ),
        ("a,<=>,b\nb,<=>,c\n", around(None)),
        ("a \u{2194} b\nb \u{2194} c\n", around(None)),
        (
            "- anna bruno\n- bruno carla\n",
            Some((beside([1, 2], None), "")),
        ),
        // Wherever it stands: after a time, and after the column of a program.
        (
            "10:30 anna -> bruno\n10:31 bruno -> carla\n",
            Some((after_time([1, 3], vec![[0, 1]]), "")),
        ),
        (
            "2020-01-03 10:30:05 a -> b\n2020-01-03 10:30:07 b -> c\n",
            Some((after_time([2, 4], vec![[0, 1], [0, 2], [1, 2]]), "")),
        ),
        (
            // The mark of the line after the second node is no part of its name.
            "10:30:05 IP a.80 > b.443: Flags [S]\n10:30:06 IP b.443 > a.80: Flags [.]\n",
            Some((vec![([1, 2], None), ([0, 1], None)], "-:4")),
        ),
        (
            "x,anna,->,bruno\ny,bruno,->,carla\n",
            Some((beside([1, 3], Some(true)), "")),
        ),
        // In a text: with the names alone, a comma; in a word, a blank.
        (
            "Anna Rossi -> Bruno Verdi\nCarla Neri -> Dan Po\n",
            Some((beside([1, 3], Some(true)), ",")),
        ),
        ("New York -> Rome\nParis -> New York\n", by_place(",")),
        ("0->1 5\n0->2 6\n", by_place(" ")),
        ("a->b knows\nb->c likes\n", by_place(", ")),
        ("Anna Po->Bruno Verdi\nCarla Po->Dan Po\n", by_place(", ")),
        (
            "Anna Rossi -> Bruno Verdi, 5\nBruno Verdi -> Dan Po, 7\n",
            by_place(","),
        ),
        (
            "Anna Rossi -> Bruno Verdi; 5\nBruno Verdi -> Dan Po; 7\n",
            by_place(";"),
        ),
        (
            "10:30 anna -> bruno,5\n10:31 bruno -> carla,7\n",
            by_place(""),
        ),
        ("a->b->c 5\nb->c->d 6\n", by_place("")),
        ("a->b->c;5\nb->c->d;6\n", by_place("")),
        // A blank parts it from the name that it starts or ends.
        ("7 ->b 5\n8 ->c 6\n", by_place(" ")),
        ("7-> b 5\n8-> c 6\n", by_place(" ")),
        // The names of the columns are above it.
        ("edge,count\na->b,5\nb->c,6\n", by_place(",")),
        // The arrow is not in every row, is of no end, has no node beside it, has no name after it, or
        // is between two names of a direction, in whatever order.
        ("a->b 5\nc 6\n", None),
        ("TP53 d1 < 0.05\nMDM2 d2 < 0.01\n", None),
        ("a b < 5\nb c < 6\n", None),
        ("TP53 d1 > 5\nMDM2 d2 > 6\n", None),
        ("anna,bruno,a -> b\nbruno,carla,b -> c\n", None),
        ("from -> to\na -> b\n", None),
        ("to,mark,from\na,->,b\n", None),
        ("anna bruno -\nbruno carla -\n", None),
        ("anna bruno ->\nbruno carla ->\n", None),
        ("anna ->\nbruno ->\n", None),
    ] {
        let source = MemorySource::new(text.as_bytes());
        let found = match TextReader::open_within(source, &auto, &Memory::unlimited()) {
            Err(TextError::Open(open)) => {
                let is_of_a_mark = matches!(
                    &open.question,
                    Question::End {
                        sign: NoEnd::Arrow { .. },
                        ..
                    }
                ) || matches!(
                    &open.question,
                    Question::End { sign: NoEnd::Value(mark), .. } if mark == ":" || mark == "-"
                );
                assert!(is_of_a_mark, "{text}: {:?}", open.question);
                let reading = |reading: &Reading| (reading.ends, reading.call.directed);
                let edit = |(edit, _): &(Edit, Call)| match edit {
                    Edit::InPlaceOfArrow(mark) => char::from(*mark).to_string(),
                    Edit::CutCells { mark, .. } => format!("\"{}\"", char::from(*mark)),
                    Edit::TakeOff(mark, at) => format!("-{}{at}", char::from(*mark)),
                };
                let readings: Vec<_> = open.readings.iter().map(reading).collect();
                Some((readings, open.edits.iter().map(edit).collect::<String>()))
            }
            Err(e) => panic!("{text}: {e}"),
            Ok(_) => None,
        };
        let expected = expected.map(|(readings, edits)| (readings, edits.to_owned()));
        if found != expected {
            write!(wrong, "\n{text}\n  is: {found:?}\n not: {expected:?}\n").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// A column of names of one form, of which some are numbers to a reader, is an end by its place:
/// hashes in hexadecimal of every length, of which one of sixty has digits around one `e`, and
/// three capitals that are no currency before a number. The source of truth is the form.
#[test]
fn names_of_one_form_are_nodes_though_some_are_numbers_to_a_reader() {
    let mut rng = SplitMix64::new(0x0984_0010);
    let mut below = |bound: u32| rng.below_u32(bound) as usize;
    let mut numbers = 0;
    for case in 0..400 {
        let mut name = || match case % 2 {
            0 => {
                let hash: String = (0..4 + case % 9)
                    .map(|_| char::from(b"0123456789abcdef"[below(16)]))
                    .collect();
                numbers += usize::from(hash.contains('e') && hash.parse::<f64>().is_ok());
                hash
            }
            _ => format!(
                "{} {}",
                ["CSE", "MAT", "BUS", "PHY", "QED"][below(5)],
                100 + below(300)
            ),
        };
        // One name has a letter that no number has, as nearly every table of such names.
        let first = if case % 2 == 0 { "4f2a1bc" } else { "CSE 101" };
        let mut text = format!("commit,ancestor,x\n{first},{first},a\n");
        for _ in 0..60 {
            text.push_str(&format!("{},{},b\n", name(), name()));
        }
        assert_eq!(
            read_by_names(&text, &TextOptions::default()),
            Ok(Some([0, 1])),
            "{text}"
        );
    }
    assert!(numbers > 300, "{numbers}");
}

/// An end that no name and no option says is refused where it has numbers with a fraction or dates, or
/// the name of a column that seldom has nodes, with the table by each answer: also without a
/// header. It is read where the table has no other column, and where a name or an option says it. The
/// source of truth is the same section.
#[test]
fn an_end_that_only_its_place_says_may_be_none() {
    use Claim::LastHasNoName as Last;
    let ends = |with: &[usize], without: &[usize]| vec![nodes(with, without)];
    let asked = |source: Option<&str>, weight: Option<&str>| TextOptions {
        source: source.map(str::to_owned),
        weight: weight.map(str::to_owned),
        ..TextOptions::default()
    };
    let auto = asked(None, None);
    let second = Err(vec![(ends(&[], &[1]), [0, 2]), (ends(&[1], &[]), [0, 1])]);
    let first = Err(vec![(ends(&[], &[0]), [1, 2]), (ends(&[0], &[]), [0, 1])]);
    let (by_score, by_user) = (asked(None, Some("score")), asked(Some("user"), None));
    let from_score = asked(Some("score"), None);
    assert_read([
        ("user,score,item\n5,0.5,a\n6,0.7,b\n", &auto, second.clone()),
        (
            "user\tscore\titem\n5\t0.5\t7\n6\t1\t8\n",
            &auto,
            second.clone(),
        ),
        (
            "date,who,whom\n2026-01-05,a,b\n2026-01-06,b,c\n",
            &auto,
            first.clone(),
        ),
        ("id,user_id,item_id\n1,5,7\n2,5,8\n", &auto, first.clone()),
        ("Time,who,whom\n1700000000,5,7\n", &auto, first.clone()),
        ("index,who,whom\n0,a,b\n", &auto, first.clone()),
        ("user,rating,item\n5,4,7\n", &auto, second.clone()),
        // One value of a column says it, as the readers of the weights and of the times take it; what
        // stands for none says nothing.
        (
            "user,sim,item\n5,0.5,a\n6,1e-05,b\n7,0.25,c\n",
            &auto,
            second.clone(),
        ),
        ("user,stars,item\n5,0.5,a\n6,NA,b\n", &auto, second.clone()),
        ("user,stars,item\n5,4,a\n6,inf,b\n", &auto, second.clone()),
        ("user,stars,item\n5,low,a\n6,0.5,b\n", &auto, second.clone()),
        (
            "when,who,whom\n1/2/2020,a,b\n2/2/2020,b,c\n",
            &auto,
            first.clone(),
        ),
        (
            "when,who,whom\n03 Jan 2020,a,b\n,b,c\n",
            &auto,
            first.clone(),
        ),
        ("pay,who,whom\nEUR 5,a,b\nEUR 7,b,c\n", &auto, first.clone()),
        // So do small numbers with one word beside them, one with a sign that no reader has, and an
        // amount: only letters and digits alone may be a name.
        (
            "gene,p.value,drug\nTP53,<2e-16,d1\nMDM2,1.2e-15,d2\nEGFR,3.4e-12,d3\n",
            &auto,
            second.clone(),
        ),
        (
            "gene,p,drug\nTP53,1e-05,d1\nMDM2,2e-07,d2\nEGFR,low,d3\n",
            &auto,
            second.clone(),
        ),
        (
            "shop,entry,item\na,EUR 0.50,x\nb,free,y\n",
            &auto,
            second.clone(),
        ),
        ("user,stars,item\n5,Inf,a\n6,low,b\n", &auto, second.clone()),
        // A share, a time of the day, and a bound.
        ("user,share,item\n5,5%,a\n6,7%,b\n", &auto, second.clone()),
        (
            "user,at,item\n5,10:30,a\n6,11:05,b\n",
            &auto,
            second.clone(),
        ),
        (
            "gene,p,drug\nTP53,<2e-16,a\nMDM2,<1e-9,b\n",
            &auto,
            second.clone(),
        ),
        // Marks that are no arrow; a picture is a name.
        (
            "+ - 1\n+ + 2\n",
            &auto,
            Err(vec![
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
            ]),
        ),
        (
            "\u{1f600},\u{1f601},1\n\u{1f601},\u{1f602},2\n",
            &auto,
            Ok(None),
        ),
        // Names with the form of an amount, whole numbers beside a missing one, and forms that no
        // reader has.
        (
            "gene,other,x\nSOX2,TP53,a\nABC1,NANOG,b\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        ("user,item,x\n5,7,a\nNA,8,b\n", &auto, Ok(Some([0, 1]))),
        (
            "line,stop,x\nBUS 5,Roma,a\nNight,Pisa,b\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        (
            "ip,host,x\n192.168.100.100,a,5\n10.0.0.1,b,6\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        // A column of types beside its nodes, on either side.
        (
            "customer_type,customer,shop_type,shop\ngold,anna,food,s1\n",
            &auto,
            Err(vec![
                (ends(&[], &[0, 2]), [1, 3]),
                (ends(&[0], &[]), [0, 1]),
                (ends(&[2], &[0]), [1, 2]),
            ]),
        ),
        ("user,User_Type,item\n5,a,7\n", &auto, second.clone()),
        ("user,item_type,price\n5,a,7\n", &auto, Ok(Some([0, 1]))),
        // A column without a name is a question too: each option says what both are.
        (
            ",user,score,item\n7,5,0.5,a\n3,6,0.7,b\n1,7,0.9,c\n",
            &auto,
            Err(vec![
                (ends(&[], &[0, 2]), [1, 3]),
                (ends(&[0], &[]), [0, 1]),
                (ends(&[2], &[0]), [1, 2]),
            ]),
        ),
        (
            ",rating,user,item\n7,5,1,a\n3,6,2,b\n1,7,3,c\n",
            &auto,
            Err(vec![
                (ends(&[], &[0, 1]), [2, 3]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
            ]),
        ),
        (
            "who,,amount,whom\na,3,5,b\nb,4,6,c\n",
            &auto,
            Err(vec![
                (ends(&[], &[1, 2]), [0, 3]),
                (ends(&[1], &[]), [0, 1]),
                (ends(&[2], &[1]), [0, 2]),
            ]),
        ),
        (
            "amount,,who,whom\n5,3,a,b\n6,4,b,c\n",
            &auto,
            Err(vec![
                (ends(&[], &[0, 1]), [2, 3]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
            ]),
        ),
        (
            // The first four of seven.
            "Unnamed: 0,Unnamed: 1,score,who,whom\n5,3,4,a,b\n7,4,5,b,c\n",
            &auto,
            Err(vec![
                (ends(&[], &[0, 1, 2]), [3, 4]),
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1, 2]), [0, 3]),
                (ends(&[1], &[0, 2]), [1, 3]),
            ]),
        ),
        // Three columns that say no node. The first two are alike, which is a sign for them.
        (
            "id,when,who,score,whom\n1,2026-01-05,a,0.5,b\n2,2026-01-06,b,0.7,c\n",
            &auto,
            Err(vec![
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[], &[0, 1, 3]), [2, 4]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
            ]),
        ),
        // Fewer than two columns are left without them: the pair is not surely the edge.
        (
            "lat,lon,city\n1.5,2.5,rome\n",
            &auto,
            Err(vec![
                (ends(&[0, 1], &[]), [0, 1]),
                (ends(&[0], &[1]), [0, 2]),
                (ends(&[1], &[0]), [1, 2]),
            ]),
        ),
        // So is one after the two ends: the table has another column than these.
        (
            "user,score,\n5,0.5,a\n6,0.7,b\n",
            &auto,
            Err(vec![(ends(&[1], &[]), [0, 1]), (ends(&[2], &[1]), [0, 2])]),
        ),
        (
            "friend,rating,Unnamed: 2\nn4,0.85,n0\nn1,0.7,n4\n",
            &auto,
            Err(vec![(ends(&[1], &[]), [0, 1]), (ends(&[2], &[1]), [0, 2])]),
        ),
        (
            ",user,score,\n0,5,0.5,a\n1,6,0.7,b\n",
            &auto,
            Err(vec![(ends(&[2], &[]), [1, 2]), (ends(&[3], &[2]), [1, 3])]),
        ),
        ("user,score,\n5,0.5,\n6,0.7,\n", &auto, Ok(Some([0, 1]))),
        // It names no row then, where a column after it may have no nodes.
        (
            "name,friend,note,amount\nr1,2.1.0,0.5,24,\nr2,2.2.1,1.5,10,\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        // The row of words over figures is no header, since the line above it is one.
        (
            "user|item|amount\nvan dam|dario||\nelena|de luca|1.5|\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        // A mark ends each row, and a cell of the names is blank: an answer to each of the two.
        (
            "user,score,,item\n5,0.5,x,a,\n6,0.7,y,b,\n",
            &auto,
            Err(vec![
                (vec![ROWS, nodes(&[2, 3], &[1])], [2, 3]),
                (vec![Last, nodes(&[], &[1, 2])], [0, 3]),
                (vec![Last, nodes(&[1], &[])], [0, 1]),
                (vec![Last, nodes(&[2], &[1])], [0, 2]),
            ]),
        ),
        (
            "user,score,\n5,0.5,x,\n6,0.7,y,\n",
            &auto,
            Err(vec![
                (vec![Last, nodes(&[1], &[])], [0, 1]),
                (vec![Last, nodes(&[2], &[1])], [0, 2]),
            ]),
        ),
        (
            "user,score,item,\n5,0.5,x,a,\n6,0.7,y,b,\n",
            &auto,
            Err(vec![
                (vec![ROWS, nodes(&[2], &[1])], [2, 3]),
                (vec![Last, nodes(&[], &[1])], [0, 2]),
                (vec![Last, nodes(&[1], &[])], [0, 1]),
            ]),
        ),
        // A number with a letter is one where every value is a number.
        (
            "commit,parent,author\n4f2a1bc,12e4567,a\n12e4567,99b1c04,b\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        (
            "nick,friend,x\nInf1,Bob,a\n1e5,Eve,b\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        (
            "course,prereq,term\nCSE 101,MAT 201,a\nBUS 5,CSE 101,b\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        // The first column or the last has no name, and an end of an answer may be none.
        (
            "who,score,whom\nanna,0.5,bruno,3\ncarla,0.7,dario,4\n",
            &auto,
            Err(vec![
                (vec![ROWS, nodes(&[2], &[1])], [2, 3]),
                (vec![Claim::TitleOrNoName, nodes(&[], &[1])], [0, 2]),
                (vec![Claim::TitleOrNoName, nodes(&[1], &[])], [0, 1]),
            ]),
        ),
        // The table has no other column, or a name or an option says the ends.
        ("user,score\n5,0.5\n6,0.7\n", &auto, Ok(Some([0, 1]))),
        ("from,to,x\n1.5,2.5,7\n", &auto, Ok(Some([0, 1]))),
        ("id,from,to\n1,5,7\n2,5,8\n", &auto, Ok(Some([1, 2]))),
        ("user,score,item\n5,0.5,a\n", &by_score, Ok(Some([0, 2]))),
        ("score,user\n0.5,5\n", &by_user, Ok(Some([1, 0]))),
        ("score,user,item\n0.5,5,7\n", &from_score, Ok(Some([0, 1]))),
        ("user,score,item\n5,0.5,a\n", &by_user, second.clone()),
        // Identifiers that pandas wrote as decimals are integers.
        (
            "user,item,score\n5.0,7.0,0.5\n6.0,8.0,0.7\n",
            &auto,
            Ok(Some([0, 1])),
        ),
        // Without a header only the values say it, those of the first row too.
        ("5,0.5,7\n", &auto, second.clone()),
        ("2026-01-05 a b\n2026-01-06 b c\n", &auto, first.clone()),
        ("5,7,0.5\n6,8,0.7\n", &auto, Ok(None)),
    ]);
}

/// `Unnamed: 0` in a first line makes it a header, also over names of rows that have a digit as
/// it has: no edge is made of it, and no refusal takes it for a guess. The source of truth is the
/// name that pandas gives a blank cell.
#[test]
fn the_name_that_pandas_gives_a_blank_cell_is_of_a_header() {
    let auto = TextOptions::default();
    let (layout, ..) = read(b"\"user\" \"Unnamed: 1\"\n\"carla\" \"gina\"\n", &auto);
    assert!(layout.header.is_some());
    assert_eq!(layout.first_line, FirstLine::Sure);
    let text = "Unnamed: 0;user;item\nr0;bruno;carla\nr7;carla;gina\n";
    let open = open_question(text, &auto);
    assert_eq!(open.question, Question::NoName);
    let top = open.top.unwrap();
    assert_eq!((top.is_header, top.known), (true, FirstLine::Sure));
}

/// A column without a name that is empty in the first rows, and passed over for that, is empty in
/// every row: one with a value there is not valid, wherever it is.
#[test]
fn a_column_that_is_passed_over_for_it_has_no_value_is_empty_to_the_end() {
    for (names, rows, last) in [
        ("who,,whom", "a,,b\n", "a,c,b\n"),
        (",who,whom", ",a,b\n", "c,a,b\n"),
        ("who,whom", "a,b,\n", "a,b,c\n"),
    ] {
        let text = format!("{names}\n{}{last}{rows}", rows.repeat(300));
        let (layout, edges, summary) = read(text.as_bytes(), &TextOptions::default());
        assert_eq!((layout.empty.len(), edges.len()), (1, 301), "{names}");
        let problems: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
        assert_eq!(problems, [(302, ProblemKind::NoName)], "{names}");
        assert_same_everywhere(text.as_bytes(), &TextOptions::default());
    }
}

/// A line that a database client draws under the names is no row, by each mark that the client may
/// have and wherever it is, and is counted; the same signs in quotes, or one alone, are values. The
/// source of truth is the list of the rows.
#[test]
fn a_line_that_draws_a_rule_is_no_row_and_is_counted() {
    let rows = "anna;bruno\nbruno;carla\n".repeat(100);
    for (mark, rule, rules, others) in [
        (" ", "---- --", 1, 0),
        (" ", "==== ==", 1, 0),
        (
            " ",
            "\u{2500}\u{2500}\u{2500}\u{2500} \u{2500}\u{2500}",
            1,
            0,
        ),
        (",", "----,--", 1, 0),
        ("\t", "----\t--", 1, 0),
        ("|", "----+--", 1, 0),
        ("|", ":---|---:", 1, 0),
        (" ", "\"----\" \"--\"", 0, 1),
        (",", "-,-", 0, 0),
    ] {
        let rows = rows.replace(';', mark);
        let text = format!("from{mark}to\n{rule}\n{rows}{rule}\n");
        let (layout, edges, summary) = read(text.as_bytes(), &TextOptions::default());
        let is_header = layout.header.is_some() && layout.first_line == FirstLine::Sure;
        let found = (is_header, edges.len(), summary.remarks.rules);
        assert_eq!(found, (true, 200 + 2 * others, 2 * rules), "{rule}");
        let invalid = 2 * u64::from(rules == 0 && others == 0);
        assert_eq!(summary.invalid_rows, invalid, "{rule}");
        assert_same_everywhere(text.as_bytes(), &TextOptions::default());
    }
    // One among the rows alone, and each line has its number.
    let text = "from,to\n1,2\n2,3\n----,----\n3,4\n3\n====,====\n";
    let (_, edges, summary) = read(text.as_bytes(), &TextOptions::default());
    let found = (edges.len(), summary.remarks.rules, summary.problems[0].line);
    assert_eq!(found, (3, 2, 6));
    assert_eq!(summary.remarks.first_rule, Some(4));
    // The strands of DNA are no rules, and a table has a line that is none.
    for (text, count) in [("from,to\n++,--\n--,++\n++,++\n", 3), ("----,----\n", 1)] {
        let (_, edges, summary) = read(text.as_bytes(), &TextOptions::default());
        let found = (edges.len(), summary.remarks.rules);
        assert_eq!(found, (count, 0), "{text}");
    }
    // One above the names too.
    let text = "---- --\n\nfrom to\n---- --\nanna bruno\nbruno\n";
    let (layout, edges, summary) = read(text.as_bytes(), &TextOptions::default());
    assert!(layout.header.is_some());
    assert_eq!(
        (edges.len(), summary.remarks.rules, summary.lines),
        (1, 2, 6)
    );
    assert_eq!(summary.problems[0].line, 6);
}

/// The other call of a first line that is a guess leaves out the rows that are not valid then.
#[test]
fn the_other_first_line_may_be_a_row_that_is_not_valid() {
    let text: &[u8] = b"anna,NA\nbruno,carla\ndan,elsa\n";
    let source = MemorySource::new(text);
    let memory = Memory::unlimited();
    let reader = TextReader::open_within(source, &TextOptions::default(), &memory).unwrap();
    let layout = reader.layout();
    assert!(layout.header.is_some() && layout.first_line == FirstLine::Guessed);
    let call = Call {
        header: Some(false),
        skip_invalid: true,
        ..Call::default()
    };
    assert_eq!(layout.if_first.as_deref(), Some(&call));
}
