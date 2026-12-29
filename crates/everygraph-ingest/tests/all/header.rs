// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is taken for, and the direction that its names say.

use everygraph_ingest::text::{FirstLine, Header, TextOptions};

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
        // 2. The only line.
        ("anna,bruno\n", &auto, false, Guessed),
        // 3. A figure.
        ("1,2\n2,3\n", &auto, false, Sure),
        ("0 1\n2 3\n", &auto, false, Sure),
        ("anna,bruno,12\ncarla,dora,7\n", &auto, false, Sure),
        ("anna,2024-01-02,bruno\ncarla,x,dora\n", &auto, false, Sure),
        ("x 1\n2 3\n", &auto, false, Sure),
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
        // 6. A name with a digit over one with a digit.
        ("user1,user2\nuser3,user4\n", &auto, false, Guessed),
        // 7. Words over words: the separator says who wrote it.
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
    // Exact names come first.
    assert_eq!(of("from_id,to_id,src"), (0, 1, true));
    assert_eq!(of("source,from_id,to_id"), (1, 2, true));
}
