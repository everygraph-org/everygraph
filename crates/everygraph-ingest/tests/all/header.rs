// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is taken for, and the direction that its names say.

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::text::{FirstLine, Header, TextError, TextOptions, TextReader};

use crate::text::{assert_same_everywhere, read};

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
        ("note,Weight,x\na,b,c\n", &auto, true, Sure),
        ("who,whom,amount\na,b,c\n", &weighted, true, Sure),
        ("payer,payee\n", &auto, true, Sure),
        // `parent` alone, or with another word, is a word.
        ("parent,house\nhouse,garden\n", &auto, false, Guessed),
        // 2. Figures, and no word.
        ("1,2\n2,3\n", &auto, false, Sure),
        ("0 1\n2 3\n", &auto, false, Sure),
        ("1,2,NA\n2,3,4\n", &auto, false, Sure),
        // 3. The only line; an end that is a figure.
        ("anna,bruno\n", &auto, false, Guessed),
        ("anna,bruno,12\n", &auto, false, Guessed),
        (
            "anna,2024-01-02,bruno\ncarla,x,dora\n",
            &auto,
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
        ("node,friend\nn1,m1\nn2,m2\n", &auto, true, Sure),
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

/// Where each row has one field more than the first line has names, the first field is the number
/// of the row where these count up by one, and an empty last one is after a mark that ends the
/// row. Any other table is refused, and only one whose first fields all differ says that they may
/// be the names of the rows. The source of truth is the rule of `read.table` in R.
#[test]
fn a_column_that_the_names_leave_out_is_the_number_of_the_row_or_is_asked_for() {
    let columns = |text: &str| {
        let source = MemorySource::new(text.as_bytes());
        match TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited()) {
            Ok(reader) => {
                let layout = reader.layout();
                Ok(layout
                    .header
                    .as_ref()
                    .map(|_| [layout.source, layout.target]))
            }
            Err(TextError::NameLeftOut { may_be_rows, .. }) => Err(may_be_rows),
            Err(error) => panic!("{text}: {error:?}"),
        }
    };
    for (text, expected) in [
        ("who whom\n1 a b\n2 b c\n", Ok(Some([1, 2]))),
        ("who whom\n0 7 5\n1 5 3\n", Ok(Some([1, 2]))),
        ("from,to,w\n1,7,5,0.5\n2,5,3,1\n", Ok(Some([1, 2]))),
        // Without names, pandas numbers the columns from 0, as the rows.
        ("0 1\n0 a b\n1 b c\n", Ok(Some([1, 2]))),
        ("a;b\n7;2;\n8;3;\n", Ok(Some([0, 1]))),
        ("a;b\n1;2;\n2;3;\n", Ok(Some([0, 1]))),
        // Nothing counts, or one row alone cannot show it.
        ("who whom\nx a b\ny b c\n", Err(true)),
        ("who whom\n1 a b\n", Err(true)),
        ("who whom\n2 a b\n3 b c\n", Err(true)),
        ("who,whom\nRome,a,b\nRome,b,c\n", Err(false)),
        ("who whom\nRome a b\nRome b c\n", Err(false)),
        // The last column is a weight or a day, and no end of an edge: it is that which has no name.
        ("from to\n1 2 0.5\n2 3 0.7\n", Err(false)),
        ("from,to\n1,2,2026-01-05\n2,3,2026-01-06\n", Err(false)),
        ("from,to\na,b,2026-01-05\nb,c,2026-01-06\n", Err(false)),
        // A row that is as long as the names shows that they leave out none.
        ("from,to\n1,2\n2,3,x\n", Ok(Some([0, 1]))),
        ("7,8\n1,2,3\n2,3,4\n", Ok(None)),
    ] {
        assert_eq!(columns(text), expected, "{text}");
    }
    let absent = TextOptions {
        header: Header::Absent,
        ..TextOptions::default()
    };
    let (layout, ..) = read(b"who whom\n1 a b\n2 b c\n", &absent);
    assert_eq!((layout.header, layout.source, layout.target), (None, 0, 1));
    assert_same_everywhere(b"who whom\n1 a b\n2 b c\n", &TextOptions::default());
}

/// pandas calls a column `Unnamed: 0` that had no name when it was read: it is no end of an edge
/// unless it is asked for.
#[test]
fn a_column_that_pandas_calls_unnamed_has_no_name() {
    let ends = |header: &str, source: Option<&str>| {
        let options = TextOptions {
            source: source.map(str::to_owned),
            ..TextOptions::default()
        };
        let fields = header.split(',').count();
        let text = format!("{header}\n{}\n", vec!["a"; fields].join(","));
        let (layout, ..) = read(text.as_bytes(), &options);
        (layout.source, layout.target)
    };
    assert_eq!(ends("Unnamed: 0,who,whom", None), (1, 2));
    assert_eq!(ends("Unnamed: 0.1,Unnamed: 0,who,whom", None), (2, 3));
    assert_eq!(ends("Unnamed: 0,who,whom", Some("Unnamed: 0")), (0, 1));
    assert_eq!(ends("Unnamed: x,who,whom", None), (0, 1));
    assert_eq!(ends("Unnamed,who,whom", None), (0, 1));
}
