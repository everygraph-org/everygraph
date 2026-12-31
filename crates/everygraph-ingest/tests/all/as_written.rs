// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A text is read as it is written: what is passed over, cut, rounded or given a meaning is
//! counted or refused, and a file that is no table of edges is refused before the read.

use std::path::Path;

use everygraph_core::{Memory, MemorySource, widen};
use everygraph_ingest::hooks::{TEXT_TUNING, open_tuned};
use everygraph_ingest::text::*;
use everygraph_oracle::rng::SplitMix64;

use crate::support::gzip;
use crate::text::{assert_same_everywhere, read, read_with, tunings, zstd_frames};

/// The identifiers of the rows of `text`, `from>to`; integers have a `#`.
fn edges(text: &[u8], options: &TextOptions) -> (Vec<String>, Layout, Summary) {
    assert_same_everywhere(text, options);
    let (layout, rows, summary) = read(text, options);
    let edges = rows.iter().map(|row| format!("{}>{}", row.0, row.1));
    (edges.collect(), layout, summary)
}

/// Opens `text` as it is, in one gzip member and in zstd frames; the three agree.
fn open(text: &[u8], options: &TextOptions) -> Result<Layout, TextError> {
    let one = |bytes: Vec<u8>| {
        TextReader::open_within(MemorySource::new(bytes), options, &Memory::unlimited())
            .map(|reader| reader.layout().clone())
    };
    let opened = one(text.to_vec());
    for bytes in [gzip(text), zstd_frames(text, 7)] {
        match (&opened, one(bytes)) {
            (Ok(plain), Ok(packed)) => assert_eq!(plain.header, packed.header),
            (Err(plain), Err(packed)) => assert_eq!(plain.to_string(), packed.to_string()),
            (plain, packed) => panic!("{plain:?} and {packed:?}"),
        }
    }
    opened
}

fn with(change: impl FnOnce(&mut TextOptions)) -> TextOptions {
    let mut options = TextOptions::default();
    change(&mut options);
    options
}

/// A line that starts with `#` or `%` is a comment before the header or the first row, and
/// a row after it; the comments are counted.
#[test]
fn a_comment_is_only_at_the_head_of_a_text_and_is_counted() {
    let no_comments = with(|o| o.comments = false);
    let tags = "source,target\n#ai,#ml\n#ml,#data\n#data,python\npython,#ai\n";
    let tag_rows = &["#ai>#ml", "#ml>#data", "#data>python", "python>#ai"][..];
    let default = TextOptions::default();
    for (text, options, rows, comments, invalid) in [
        (tags.to_owned(), &default, tag_rows, 0, 0),
        (format!("# a\n\n \t% b\r\n{tags}"), &default, tag_rows, 2, 0),
        (
            tags.replace('#', "%"),
            &default,
            &["%ai>%ml", "%ml>%data", "%data>python", "python>%ai"],
            0,
            0,
        ),
        // Tags at the head are a comment, unless the options say otherwise.
        (
            "#ai,#ml\n1,2\n#ml,3\n".to_owned(),
            &default,
            &["1>2", "#ml>3"],
            1,
            0,
        ),
        (
            "#ai,#ml\n1,2\n#ml,3\n".to_owned(),
            &no_comments,
            &["#ai>#ml", "1>2", "#ml>3"],
            0,
            0,
        ),
        (
            "# From\tTo\n1\t2\n".to_owned(),
            &no_comments,
            &["1>2"],
            0,
            0,
        ),
        // In a table of numbers a comment among the rows is an invalid row.
        (
            "1 2\n# a b\n3 4\n".to_owned(),
            &default,
            &["1>2", "3>4"],
            0,
            1,
        ),
        (
            "# a\n1 2 3\n# a b\n3 4 5\n".to_owned(),
            &default,
            &["1>2", "#>a", "3>4"],
            1,
            0,
        ),
    ] {
        let (found, layout, summary) = edges(text.as_bytes(), options);
        // Rows of integers and of text are shown alike here.
        let found: Vec<_> = (found.iter())
            .map(|row| {
                if layout.all_ids() == IdType::String {
                    row.clone()
                } else {
                    row.replace('#', "")
                }
            })
            .collect();
        assert_eq!(found, rows, "{text}");
        assert_eq!(
            (summary.remarks.comments, summary.invalid_rows),
            (comments, invalid),
            "{text}"
        );
        assert_eq!(layout.comments.lines, comments, "{text}");
        assert_eq!(layout.comments.first.is_some(), comments > 0, "{text}");
        assert_eq!(summary.lines, widen(text.lines().count()), "{text}");
    }
    // The counts are of the whole text, and not of what the options pass over.
    let layout = open(b"  # Nodes: 4 Edges: 4 \n1 2\n", &default).unwrap();
    assert_eq!(layout.comments.first.unwrap(), "  # Nodes: 4 Edges: 4");
}

/// Comments of any length are passed over, longer in all and one by one than the bytes
/// looked at, and an invalid row after them has its line.
#[test]
fn comments_longer_than_the_sample_are_passed_over() {
    let many = "# word\n\n".repeat(30_000);
    let one = format!("% {}\n", "word ".repeat(60_000));
    for head in [&many, &one, &format!("{many}{one}{many}")] {
        let text = format!("{head}from,to\n1,2\n3\n#4,5\n");
        for bytes in [text.clone().into_bytes(), gzip(text.as_bytes())] {
            let skip = with(|o| (o.on_invalid, o.ids) = (OnInvalid::Skip, IdType::Integer));
            let (layout, rows, summary) = read_with(&bytes, &skip, TEXT_TUNING).unwrap();
            assert_eq!(layout.header.unwrap(), ["from", "to"]);
            assert_eq!(rows.len(), 1);
            let comments = widen(head.lines().filter(|line| !line.is_empty()).count());
            assert_eq!(summary.remarks.comments, comments);
            let lines = widen(head.lines().count());
            let problems: Vec<_> = summary.problems.iter().map(|p| p.line).collect();
            assert_eq!(problems, [lines + 3, lines + 4]);
        }
    }
    // One longer than all that is looked at, by more and by less than a step, and the last
    // line of a text.
    let tuning = tunings()[0];
    for length in [65_535, 65_536, 65_537, 65_538, 131_072, 200_000] {
        let comment = format!("#a,{}", "b".repeat(length - 3));
        for bytes in [
            format!("{comment}\n1,2\n1,2\n3\n").into_bytes(),
            gzip(format!("{comment}\r\n\n# c\n1,2\n1,2\n3\n").as_bytes()),
        ] {
            let skip = with(|o| o.on_invalid = OnInvalid::Skip);
            let (layout, rows, summary) = read_with(&bytes, &skip, tuning).unwrap();
            assert_eq!((layout.columns, rows.len()), (2, 2), "{length}");
            assert_eq!(layout.comments.first.unwrap().len(), 160);
            let line = if summary.remarks.comments == 1 { 4 } else { 6 };
            assert_eq!(summary.problems[0].line, line, "{length}");
        }
        let alone = read_with(comment.as_bytes(), &TextOptions::default(), tuning);
        assert_eq!(
            alone.unwrap_err(),
            "it is empty: there is no header and no row to read"
        );
        let text = format!("{comment}\r1 2\r2 3\r");
        let refused = read_with(text.as_bytes(), &TextOptions::default(), tuning);
        assert_eq!(
            refused.unwrap_err(),
            "its lines end with \\r, which is not read"
        );
    }
}

/// A first line after the head that is longer than all that is looked at says neither the
/// columns nor how many there are: the text is refused, also when invalid rows are left out.
#[test]
fn a_first_row_longer_than_the_sample_is_refused() {
    for on_invalid in [OnInvalid::Refuse, OnInvalid::Skip] {
        for (length, refused) in [(65_535, false), (65_536, true), (300_000, true)] {
            let text = format!("# a\n\n1,{}\n1,2\n3,4\n", "2".repeat(length - 2));
            for bytes in [text.clone().into_bytes(), gzip(text.as_bytes())] {
                let options = with(|o| o.on_invalid = on_invalid);
                let opened = open_tuned(MemorySource::new(&bytes[..]), &options, tunings()[0]);
                match opened {
                    Ok(_) => assert!(!refused, "{length}"),
                    Err(e) => {
                        assert!(refused, "{length}: {e}");
                        assert_eq!(
                            e.to_string(),
                            "line 3, its first, is longer than 65,535 bytes"
                        );
                    }
                }
            }
        }
    }
}

/// A comment may be a row when it has the fields of the first row and no blank after its
/// `#`: only then is there something to say of it.
#[test]
fn a_comment_that_may_be_a_row_is_told_apart() {
    let tab = with(|o| o.delimiter = Delimiter::Byte(b'\t'));
    let default = TextOptions::default();
    for (text, options, may_be_rows) in [
        ("#ai,#ml\n1,2\n", &default, true),
        ("%ai,#ml\n1,2\n", &default, true),
        ("# ai,#ml\n1,2\n", &default, false),
        ("#ai,#ml,#db\n1,2\n", &default, false),
        ("#ai #ml\n1,2\n", &default, false),
        ("#ai\t#ml\n1\t2\n", &default, true),
        ("#ai #ml\n1\t2\n", &tab, false),
        ("#a b\t#ml\n1\t2\n", &tab, true),
        ("# FromNodeId\tToNodeId\n1\t2\n", &default, false),
        ("#\n1\t2\n", &default, false),
        ("#ai,#ml\n# a\n1,2\n", &default, true),
        ("#ai,#ml\nfrom,to\n1,2\n", &default, true),
    ] {
        let layout = open(text.as_bytes(), options).unwrap();
        assert_eq!(layout.comments.may_be_rows, may_be_rows, "{text}");
    }
    // Of a file of tags that has nothing else, all are comments.
    for (text, may_be_rows) in [
        ("#ai,#ml\n#ml,#db\n", true),
        ("#ai #ml\n", true),
        ("# a b\n#\n#c\n", false),
    ] {
        let Err(TextError::Empty(comments)) = open(text.as_bytes(), &default) else {
            panic!("{text} is read");
        };
        assert_eq!(comments.lines, widen(text.lines().count()));
        assert_eq!(comments.may_be_rows, may_be_rows, "{text}");
        let no_comments = with(|o| o.comments = false);
        if may_be_rows {
            assert_eq!(
                read(text.as_bytes(), &no_comments).1.len(),
                text.lines().count()
            );
        }
    }
}

/// The direction that a comment at the head says: SNAP's words in any comment, KONECT's on
/// the first line.
#[test]
fn a_comment_says_the_direction() {
    let directed = |comment| {
        Some(Direction {
            directed: true,
            comment,
        })
    };
    let undirected = |comment| {
        Some(Direction {
            directed: false,
            comment,
        })
    };
    for (head, direction) in [
        (
            "# Directed graph (each unordered pair of nodes is saved once): a.txt\n",
            directed("# Directed graph"),
        ),
        (
            "# DIRECTED GRAPH\r\n# Nodes: 2\n",
            directed("# Directed graph"),
        ),
        (
            "# Amazon\n# Undirected graph: a.txt\n",
            undirected("# Undirected graph"),
        ),
        ("#undirected graph\n", undirected("# Undirected graph")),
        (
            "# Directed graph\n# Undirected graph\n",
            directed("# Directed graph"),
        ),
        ("% asym unweighted\n% 3 2 2\n", directed("% asym")),
        ("% sym\n", undirected("% sym")),
        ("% SYM posweighted\n", undirected("% sym")),
        ("% from KONECT\n% sym\n", None),
        ("# sym\n", None),
        ("% symmetric\n", None),
        ("% sym of three words\n", None),
        ("# Directed graphs are read\n", None),
        ("# A directed graph\n", None),
        ("# Directed\n", None),
        ("", None),
    ] {
        let text = format!("{head}1 2\n");
        let layout = open(text.as_bytes(), &TextOptions::default()).unwrap();
        assert_eq!(layout.direction, direction, "{head}");
        let no_comments = with(|o| o.comments = false);
        if let Ok(layout) = open(text.as_bytes(), &no_comments) {
            assert_eq!(layout.direction, None, "{head}");
        }
    }
}

/// Every row has the fields of the header or of the first row, and another number makes it
/// invalid. Blanks at the end of a line are no field where blanks separate them; an empty
/// last field is one with another separator.
#[test]
fn a_row_of_another_length_than_the_first_is_invalid() {
    use ProblemKind::{FieldsNotFirst, FieldsNotHeader};
    let first = |found, first| FieldsNotFirst { found, first };
    for (text, rows, problems) in [
        // A list of neighbours.
        (
            "0 1 2 3\n1 2\n2 3 4\n3 4\n",
            &["#0>#1"][..],
            &[(2, first(2, 4)), (3, first(3, 4)), (4, first(2, 4))][..],
        ),
        ("0 1\n0 2 3\n", &["#0>#1"], &[(2, first(3, 2))]),
        (
            "0,1,2,3\n1,2\n2,3,4\n3,4\n",
            &["#0>#1"],
            &[(2, first(2, 4)), (3, first(3, 4)), (4, first(2, 4))],
        ),
        (
            "a;b;c\nb;c\nc;d;e;f\n",
            &["a>b"],
            &[(2, first(2, 3)), (3, first(4, 3))],
        ),
        (
            " 0 1 \t\n 0   2  \n5 6\n",
            &["#0>#1", "#0>#2", "#5>#6"],
            &[],
        ),
        (
            "1,2,\n3,4,\n5,6\n7,8,9\n",
            &["#1>#2", "#3>#4", "#7>#8"],
            &[(3, first(2, 3))],
        ),
        (
            "1\t2\tx\n3\t4\n5\t6\t\n",
            &["#1>#2", "#5>#6"],
            &[(2, first(2, 3))],
        ),
        // A line of tabs alone is a row of empty fields.
        (
            "1\t2\n\t\n \n3\t4\n",
            &["#1>#2", "#3>#4"],
            &[(2, ProblemKind::Empty)],
        ),
        (
            "a,b\n1,2\n1,2,3\n",
            &["#1>#2"],
            &[(
                3,
                FieldsNotHeader {
                    found: 3,
                    header: 2,
                },
            )],
        ),
        // The first row that is not malformed counts.
        (
            "\"1,2,3\n1,2\n3,4\n",
            &["#1>#2", "#3>#4"],
            &[(1, ProblemKind::UnclosedQuote)],
        ),
    ] {
        let (found, _, summary) = edges(text.as_bytes(), &TextOptions::default());
        assert_eq!(found, rows, "{text}");
        let found: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
        assert_eq!(found, problems, "{text}");
    }
}

/// Between blanks a last field in braces, as `NetworkX` writes the attributes of an edge, is one
/// field however many blanks it has; two such fields are two, and one that is not closed is none.
#[test]
fn a_last_field_in_braces_is_one_field_between_blanks() {
    for (text, columns, invalid) in [
        (
            "1 2 {}\n2 3 {'a': 1}\n3 1 {'a': {'b': 2}, 'c': 3} \r\n",
            3,
            0,
        ),
        // A row of the first form alone has as many fields as this one has by its blanks.
        ("1 2 a b\n1 2 {a b}\n", 4, 1),
        ("{1} {2} {3}\n{2} {3} {4}\n", 3, 0),
        ("1 2 {a b\n2 3 {c d\n", 4, 0),
    ] {
        let (_, layout, summary) = edges(text.as_bytes(), &TextOptions::default());
        assert_eq!(
            (layout.columns, summary.invalid_rows),
            (columns, invalid),
            "{text}"
        );
    }
    let (found, ..) = edges(b"1,2,{'a': 1, 'b': 2}\n", &TextOptions::default());
    assert_eq!(found, ["#1>#2"]);
}

/// With tabs and with blanks a field is quoted when it is whole between two quotes, and is
/// as it is written with any other quote; with another separator a quote out of place makes
/// the row invalid.
#[test]
fn a_quoted_field_of_tabs_or_blanks_is_whole_between_its_quotes() {
    for (field, read_as) in [
        ("\"0\"", "0"),
        ("\"\"\"\"", "\""),
        ("\"5\"\"\"", "5\""),
        ("\"say \"\"hi\"\"\"", "say \"hi\""),
        ("\" a \"", " a "),
        ("\"a,b\"", "a,b"),
        ("5\"", "5\""),
        ("\"", "\""),
        ("\"\"\"", "\"\"\""),
        ("\"starts", "\"starts"),
        ("\"in\"side", "\"in\"side"),
        ("a\"b\"", "a\"b\""),
    ] {
        for separator in ["\t", "  "] {
            // A field after it, and one before: the line's end ends a field too.
            for text in [
                format!("{field}{separator}y\ny{separator}{field}\n"),
                format!("{field} {separator}y\r\ny{separator} {field} "),
            ] {
                let (found, _, summary) =
                    edges(text.as_bytes(), &with(|o| o.header = Header::Absent));
                assert_eq!(
                    found,
                    [format!("{read_as}>y"), format!("y>{read_as}")],
                    "{text}"
                );
                assert_eq!(summary.invalid_rows, 0, "{text}");
            }
        }
    }
    // A delimiter inside the quotes is of the field; one that a quote only starts is not.
    let (found, layout, _) = edges(
        b"\"a\tb\"\tc\n\"d\te\nf\t\"g\n",
        &with(|o| o.header = Header::Absent),
    );
    assert_eq!(found, ["a\tb>c", "\"d>e", "f>\"g"]);
    assert_eq!(layout.delimiter, Delimiter::Byte(b'\t'));
    let (found, ..) = edges(b"\"a b\" c\n\"d e\n", &TextOptions::default());
    assert_eq!(found, ["a b>c", "\"d>e"]);
    // An empty identifier is refused, quoted or not.
    let (found, _, summary) = edges(b"\"1\"\t2\n\"\"\t3\n", &TextOptions::default());
    assert_eq!(
        (&*found, summary.problems[0].kind),
        (&["#1>#2".to_owned()][..], ProblemKind::Empty)
    );
    // One node and integers, as in the same rows with a comma.
    for separator in ["\t", " ", ","] {
        let text = "\"0\"\t13\n0\t5\n".replace('\t', separator);
        let (found, layout, _) = edges(text.as_bytes(), &TextOptions::default());
        assert_eq!(
            (&*found, layout.all_ids()),
            (
                &["#0>#13".to_owned(), "#0>#5".to_owned()][..],
                IdType::Integer
            )
        );
    }
}

/// What pandas writes with tabs and with blanks is read as what it writes with commas, and
/// is the names that it was given.
#[test]
fn the_quotes_of_pandas_are_read() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let names = [
        "0",
        "5\"",
        "\"starts",
        "ends\"",
        "a \"b\" c",
        "tab\there",
        "comma, here",
        "two words",
        "\"",
        "\"\"",
        "\"all\"",
        "José",
        "#ai",
        "x",
    ];
    for file in ["pandas.csv", "pandas.tsv", "pandas-all.tsv", "pandas.txt"] {
        let text = std::fs::read(corpus.join(file)).unwrap();
        let options = with(|o| o.header = Header::Present);
        let (layout, rows, summary) = read(&text, &options);
        assert_eq!((summary.invalid_rows, layout.columns), (0, 3), "{file}");
        for (i, (from, to, ..)) in rows.iter().enumerate() {
            // Blanks end a field in the file that they separate, and pandas quotes no tab.
            let name = |i: usize| match names[i % names.len()] {
                "tab\there" if file == "pandas.txt" => "tab_here",
                name => name,
            };
            assert_eq!((&**from, &**to), (name(i), name(i + 1)), "{file}");
        }
        assert_eq!(rows.len(), names.len(), "{file}");
    }
}

/// A time is kept as its number, in microseconds or nanoseconds since 1970 when its unit is
/// given, or from a date; what is not of the form that the first times have is said.
#[test]
fn a_time_is_read_as_it_is_written_or_in_the_unit_given() {
    use TimeUnit::{Microseconds, Milliseconds, Nanoseconds, Seconds};
    let read_times = |values: &[&str], unit| {
        let rows = values.iter().map(|value| format!("1,2,{value}\n"));
        let options = with(|o| {
            o.time = Some("3".into());
            o.time_unit = unit;
            o.on_invalid = OnInvalid::Skip;
        });
        let text: String = rows.collect();
        if open(text.as_bytes(), &options).is_ok() {
            assert_same_everywhere(text.as_bytes(), &options);
        }
        let (layout, rows, summary) = read_with(text.as_bytes(), &options, TEXT_TUNING)?;
        let times: Vec<i64> = rows.iter().map(|row| row.3.unwrap()).collect();
        let problems: Vec<_> = summary.problems.iter().map(|p| p.kind).collect();
        Ok::<_, String>((layout.times.unwrap(), times, problems))
    };
    let read = |times, values: &[i64], problems: &[ProblemKind]| {
        Ok((times, values.to_vec(), problems.to_vec()))
    };
    let (at, dated) = (1_764_547_200_123, 1_733_011_200_000_000);
    for (values, unit, found) in [
        (
            &["1764547200123", "-5", "19000000"][..],
            None,
            read(Times::Numbers, &[at, -5, 19_000_000], &[]),
        ),
        (
            &["1764547200123"],
            Some(Milliseconds),
            read(Times::Since1970(Milliseconds), &[at * 1000], &[]),
        ),
        (
            &["1764547200.123"],
            Some(Seconds),
            read(Times::Since1970(Seconds), &[at * 1000], &[]),
        ),
        (
            &["1764547200123"],
            Some(Microseconds),
            read(Times::Since1970(Microseconds), &[at], &[]),
        ),
        (
            &["1764547200123"],
            Some(Nanoseconds),
            read(Times::Since1970(Nanoseconds), &[at], &[]),
        ),
        (
            &["2024-12-01", "2024-12-01T00:00:00Z"],
            None,
            read(Times::Dates, &[dated, dated], &[]),
        ),
        // The first time that has a form decides; the others are invalid.
        (
            &["", "7", "2024-12-01", "1.5x", "8"],
            None,
            read(
                Times::Numbers,
                &[7, 8],
                &[
                    ProblemKind::Empty,
                    ProblemKind::DateAmongNumbers,
                    ProblemKind::NotATime,
                ],
            ),
        ),
        (
            &["2024-12-01", "20241201"],
            None,
            read(Times::Dates, &[dated], &[ProblemKind::NumberAmongDates]),
        ),
        (
            &["5", "2024-12-01"],
            Some(Seconds),
            read(
                Times::Since1970(Seconds),
                &[5_000_000],
                &[ProblemKind::DateAmongNumbers],
            ),
        ),
        (
            &["9223372036854775807", "9223372036854775808"],
            None,
            read(Times::Numbers, &[i64::MAX], &[ProblemKind::TimeOutsideI64]),
        ),
        (
            &["1", "9223372036854775807"],
            Some(Seconds),
            read(
                Times::Since1970(Seconds),
                &[1_000_000],
                &[ProblemKind::TimeOutOfRange],
            ),
        ),
        (
            &["7", "1764547200.123"],
            None,
            Err("column 3 has numbers with a fraction, and no unit".to_owned()),
        ),
        (
            &["2024-12-01"],
            Some(Seconds),
            Err("column 3 has dates, which take no unit".to_owned()),
        ),
    ] {
        assert_eq!(read_times(values, unit), found, "{values:?} {unit:?}");
    }
    // The refusal names the first of the numbers with a fraction, after the lines passed over.
    let options = with(|o| o.time = Some("when".into()));
    let text = b"# a\n\nfrom,to,when\n1,2,7\n\n1,2,1764547200.123\n1,2,8.5\n";
    let Err(TextError::FractionOfTime {
        column,
        line,
        value,
        layout,
    }) = open(text, &options)
    else {
        panic!("a fraction without a unit is read");
    };
    assert_eq!((&*column, line, &*value), ("when", 6, "1764547200.123"));
    assert_eq!((layout.source, layout.target, layout.time), (0, 1, Some(2)));
    // One that comes after the first rows is an invalid row.
    let late = format!("{}1,2,8.5\n", "1,2,7\n".repeat(120));
    let options = with(|o| o.time = Some("3".into()));
    let (_, rows, summary) = read_with(
        late.as_bytes(),
        &TextOptions {
            on_invalid: OnInvalid::Skip,
            ..options
        },
        TEXT_TUNING,
    )
    .unwrap();
    assert_eq!(
        (rows.len(), &summary.problems[0]),
        (
            120,
            &Problem {
                line: 121,
                kind: ProblemKind::FractionOfTime,
                column: Some("column 3".into()),
                span: Some(4..7),
                excerpt: b"1,2,8.5".to_vec(),
                row_without: true,
            }
        )
    );
    assert_eq!(
        summary.problems[0].to_string(),
        "column 3 has a fraction, and no unit"
    );
}

/// A problem says whether its line is a row without the column that it is of.
#[test]
fn a_problem_of_a_weight_or_a_time_says_whether_the_rest_is_a_row() {
    let text = "a,b,w,t\n1,2,3,4\n1,2,x,4\n1,2,3,y\n1,2,x,y\n1,,x,4\n1,2,3\n";
    let options = with(|o| {
        o.weight = Some("w".into());
        o.time = Some("t".into());
        o.on_invalid = OnInvalid::Skip;
    });
    let (.., summary) = read_with(text.as_bytes(), &options, TEXT_TUNING).unwrap();
    let found: Vec<_> = (summary.problems.iter())
        .map(|p| (p.line, p.column.as_deref(), p.row_without))
        .collect();
    assert_eq!(
        found,
        [
            (3, Some("w"), true),
            (4, Some("t"), true),
            (5, Some("w"), false),
            (6, Some("b"), false),
            (7, None, false)
        ]
    );
}

/// A time that has a digit beyond the ones that are kept is counted: a microsecond, or a
/// nanosecond in the unit of these.
#[test]
fn a_time_that_loses_a_digit_is_counted() {
    use TimeUnit::{Microseconds, Milliseconds, Nanoseconds, Seconds};
    for (value, unit, truncated) in [
        ("1764547200.123456", Some(Seconds), false),
        ("1764547200.123456000", Some(Seconds), false),
        ("1764547200.1234567", Some(Seconds), true),
        ("-1.0000001", Some(Seconds), true),
        ("12.345", Some(Milliseconds), false),
        ("12.3450001", Some(Milliseconds), true),
        ("7.0", Some(Microseconds), false),
        ("7.5", Some(Microseconds), true),
        ("7", Some(Nanoseconds), false),
        ("7.5", Some(Nanoseconds), true),
        ("7", None, false),
        ("2024-12-01", None, false),
        ("2024-12-01T00:00:00.123456Z", None, false),
        ("2024-12-01T00:00:00.1234560Z", None, false),
        ("2024-12-01T00:00:00.123456789Z", None, true),
        ("2024-12-01 00:00:00,1234567+01:30", None, true),
    ] {
        // Of an invalid row nothing is read.
        let text = format!("1\t2\t{value}\n1\t\t{value}\n");
        let options = with(|o| {
            o.time = Some("3".into());
            o.time_unit = unit;
        });
        let (rows, _, summary) = edges(text.as_bytes(), &options);
        assert_eq!(rows.len(), 1);
        let found = summary.remarks.truncated_times;
        assert_eq!(found, u64::from(truncated), "{value}");
    }
}

/// The caller's type of integers reads the zeros that identifiers start with, and counts the
/// identifiers that had one; a first negative after the lines that choose the type is
/// invalid, and is read with the type that holds it.
#[test]
fn a_type_of_integers_that_is_asked_for_is_kept() {
    let ids = |ids| with(|o| o.ids = ids);
    for (text, asked, rows, zeros) in [
        (
            "00100,20121\n20121,100\n",
            IdType::Integer,
            &["#100>#20121", "#20121>#100"][..],
            1,
        ),
        (
            "00,-0\n007,07\n0,0\n",
            IdType::Signed,
            &["#0>#0", "#7>#7", "#0>#0"],
            3,
        ),
        ("-007,1\n", IdType::Signed, &["#-7>#1"], 1),
        ("00100,x\n001,2\n", IdType::Integer, &["#1>#2"], 1),
        ("00100,1\n", IdType::Hex, &["#256>#1"], 0),
        ("00100,1\n", IdType::String, &["00100>1"], 0),
        ("00100,1\n", IdType::Auto, &["00100>1"], 0),
    ] {
        let (found, layout, summary) = edges(text.as_bytes(), &ids(asked));
        assert_eq!(
            (&*found, summary.remarks.leading_zeros),
            (
                &*rows.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>(),
                zeros
            ),
            "{text}"
        );
        assert_eq!(layout.ids_asked, asked != IdType::Auto);
    }
    let late = format!("{}-7 5\n", "1 2\n".repeat(120));
    let (layout, rows, summary) = read(late.as_bytes(), &TextOptions::default());
    assert_eq!((layout.all_ids(), rows.len()), (IdType::Integer, 120));
    assert_eq!(
        (summary.problems[0].line, summary.problems[0].kind),
        (121, ProblemKind::Negative)
    );
    let (_, rows, summary) = read(late.as_bytes(), &ids(IdType::Signed));
    assert_eq!((summary.invalid_rows, &*rows[120].0), (0, "#-7"));
}

/// Identifiers that are not UTF-8 are read as their bytes, and counted, with the line of the
/// first of them.
#[test]
fn identifiers_that_are_not_utf_8_are_counted() {
    let default = TextOptions::default();
    let extra = with(|o| o.extra = vec!["3".into()]);
    for (text, options, count, line) in [
        ("from,to\nJosé,x\n".as_bytes(), &default, 0, None),
        (
            b"from,to\na,x\nJos\xE9,x\nx,Jos\xE9\n\xE9,\xE8\n",
            &default,
            4,
            Some(3),
        ),
        // Of an invalid row nothing is read, nor of a column that is no identifier.
        (b"from,to\n\xE9,\na,b\n", &default, 0, None),
        (b"a,b,\xE9\n", &extra, 0, None),
    ] {
        let (_, _, summary) = edges(text, options);
        let remarks = summary.remarks;
        assert_eq!((remarks.not_utf8, remarks.not_utf8_line), (count, line));
    }
}

/// A weight that has more digits than a 64-bit float keeps is counted, whatever its length and its
/// form: written again with as many, the float is another number, and so is an infinite one. One that
/// comes back is not, though the float is another number than it, nor is one for its zeros at the end.
/// The numbers are those that Python writes for them, `f"{float(weight):.{digits - 1}e}"`, and the other
/// of two that are as near.
#[test]
fn a_weight_that_is_rounded_is_counted() {
    let options = with(|o| (o.weight, o.ids) = (Some("3".into()), IdType::Integer));
    let power = |zeros: usize| format!("1{}", "0".repeat(zeros));
    for (weight, is_rounded) in [
        ("9007199254740992", false),
        ("9007199254740993", true),
        ("-9007199254740993", true),
        ("+9007199254740993", true),
        ("9007199254740994", false),
        ("0009007199254740993", true),
        ("9007199254740993.0", true),
        ("9007199254740993.5", true),
        ("9.007199254740993e15", true),
        ("9.007199254740993E+15", true),
        ("900719925474099300e-2", true),
        (&power(22), false),
        (&power(23), false),
        (&format!("{}1", power(22)), true),
        // 2^127, 2^127 + 1, and above what 128 bits hold: 2^129, 2^200, 2^200 + 1.
        (&2_u128.pow(127).to_string(), false),
        (&(2_u128.pow(127) + 1).to_string(), true),
        ("680564733841876926926749214863536422912", false),
        (
            "1606938044258990275541962092341162602522202993782792835301376",
            false,
        ),
        (
            "01606938044258990275541962092341162602522202993782792835301376",
            false,
        ),
        (
            "1606938044258990275541962092341162602522202993782792835301377",
            true,
        ),
        ("0.1", false),
        ("0.10000000000000001", false),
        ("0.10000000000000004", true),
        ("0.1000000000000000055511151231257827", false),
        ("0.1000000000000000055511151231257828", true),
        // The float is a little above halfway between these two, so one is nearer.
        ("0.149999999999999994448884876874217297881841659", true),
        ("0.149999999999999994448884876874217297881841660", false),
        ("1.100000000000000000", false),
        ("12345678901234567.25", true),
        ("0.1234567890123456789", true),
        // 2^-25 is 2.98023223876953125e-8, and 2^-52 has 37 digits. Programs write either of the two
        // numbers that are as near.
        ("2.9802322387695312e-8", false),
        ("2.9802322387695313e-8", false),
        ("2.9802322387695314e-8", true),
        ("2.22044604925031308084726333618164062e-16", false),
        ("2.22044604925031308084726333618164063e-16", false),
        ("2.22044604925031308084726333618164064e-16", true),
        ("1.667716631459370546508580446243286132811e-9", true),
        ("1.667716631459370546508580446243286132812e-9", false),
        ("1.667716631459370546508580446243286132813e-9", false),
        ("1.667716631459370546508580446243286132814e-9", true),
        // Above the largest float there is none.
        ("1.7976931348623157e308", false),
        ("1.8e308", true),
        ("-1e400", true),
        ("1.00e400", true),
        ("1.2345678901234567e400", true),
        ("1e300", false),
        ("1.2345678901234568e-300", false),
        ("1.2345678901234567e-300", true),
        // Near 0 a float has fewer digits, and then none.
        ("5e-324", false),
        ("4e-324", true),
        ("1.5e-323", false),
        ("1.2345e-320", true),
        ("1e-400", true),
        ("0", false),
        ("-0.000000000000000000", false),
        ("0e-400", false),
        (&format!("0.{}1", "0".repeat(400)), true),
        // More digits than a program may ask a float to be written with.
        (&format!("1.{}1", "0".repeat(66_000)), true),
        (&format!("1.5{}", "0".repeat(66_000)), false),
        ("inf", false),
        ("-Infinity", false),
    ] {
        // Of an invalid row nothing is counted.
        let text = format!("1,2,{weight}\n1,2,5\n1,x,{weight}\n");
        let (_, _, summary) = edges(text.as_bytes(), &options);
        let count = summary.remarks.rounded_weights;
        assert_eq!(count, u64::from(is_rounded), "{weight}");
    }
}

/// A float written with any number of digits comes back as it was, so none is counted; a number that is
/// read as the same float is, with a last digit that is two or more from the one written. All the digits
/// of a float with a fraction end in 5: without it, the float is halfway between two numbers, and
/// neither is counted.
#[test]
fn a_float_that_is_written_is_a_weight_that_comes_back() {
    let options = with(|o| o.weight = Some("3".into()));
    let rounded = |weight: &str| {
        let (_, _, summary) = read(format!("1,2,{weight}\n").as_bytes(), &options);
        summary.remarks.rounded_weights
    };
    let mut rng = SplitMix64::new(839);
    let mut others = 0;
    // Of the digits that 128 bits hold, and of more.
    let mut halfway = [0_u64; 2];
    for case in 0..4_000 {
        let bits = rng.next_u64();
        // Any float, and one of the size that weights have, from 2^-40 to 2^87.
        let value = match case % 2 {
            0 => f64::from_bits(bits),
            _ => f64::from_bits((983 + (bits >> 57)) << 52 | bits & ((1 << 52) - 1)),
        };
        if !value.is_finite() {
            continue;
        }
        let digits = 16 + usize::try_from(rng.next_u64() % 30).unwrap();
        let written = format!("{value:.*e}", digits - 1);
        let (number, exponent) = written.split_once('e').unwrap();
        let with_zeros = format!("{number}000E{exponent}");
        for form in [&written, &with_zeros, &value.to_string()] {
            assert_eq!(rounded(form), 0, "{form} is {value:e}");
        }
        let (rest, last) = number.split_at(number.len() - 1);
        let last = last.parse::<u8>().unwrap();
        let other = format!("{rest}{}e{exponent}", (last + 1) % 9 + 1);
        if other.parse() == Ok(value) {
            others += 1;
            assert_eq!(rounded(&other), 1, "{other} is {value:e}");
        }
        let exact = format!("{value:.766e}");
        let (number, exponent) = exact.split_once('e').unwrap();
        if let Some(below) = number.trim_end_matches('0').strip_suffix('5') {
            let (rest, last) = below.split_at(below.len() - 1);
            let last: u8 = last.parse().unwrap_or(9);
            for last in [last, last + 1].into_iter().filter(|&last| last < 10) {
                let near = format!("{rest}{last}e{exponent}");
                halfway[usize::from(below.len() > 39)] += u64::from(near.parse() == Ok(value));
                assert_eq!(rounded(&near), 0, "{near} is {value:e}");
            }
        }
    }
    assert!(halfway.iter().all(|&count| count > 500), "{halfway:?}");
    assert!(others > 2_000, "{others}");
}

/// Two columns whose names say no direction may be two types of node read as one set, when
/// their identifiers are integers or names.
#[test]
fn two_columns_that_may_be_two_types_are_told_apart() {
    let address = |c: char| format!("0x{}", c.to_string().repeat(40));
    let addresses = format!("wallet,pool\n{},{}\n", address('a'), address('b'));
    let uuids =
        "user,film\n67e55044-10b1-426f-9247-bb680e5fe0c8,67e55044-10b1-426f-9247-bb680e5fe0c9\n";
    let swapped = with(|o| (o.source, o.target) = (Some("to".into()), Some("from".into())));
    let default = TextOptions::default();
    for (text, options, one_set) in [
        ("user,film\n1,1\n1,2\n", &default, true),
        ("follower,followee\nana,bo\n1,2\n", &default, true),
        ("1,2\n", &default, true),
        ("From,TO\n1,2\n", &default, false),
        ("target,source\n1,2\n", &default, false),
        ("from,to\n1,2\n", &swapped, true),
        ("from,target\n1,2\n", &default, true),
        (&*addresses, &default, false),
        (uuids, &default, false),
        // It declares two kinds, and a prefix tells them apart.
        ("% bip\nu1 1\nu2 1\n", &default, false),
    ] {
        let layout = open(text.as_bytes(), options).unwrap();
        assert_eq!(layout.may_be_two_types, one_set, "{text}");
    }
    let hex = with(|o| o.ids = IdType::Hex);
    assert!(!open(b"user,film\n1,1\n", &hex).unwrap().may_be_two_types);
}

/// A file of another format is refused with its name, by its first bytes, compressed or not.
#[test]
fn a_file_of_another_format_is_refused_by_its_name() {
    let tar = |name: &[u8], magic: &[u8]| {
        let mut header = [name, &vec![0; 257 - name.len()], magic].concat();
        header.resize(512, 0);
        [header, b"from,to\n1,2\n".to_vec()].concat()
    };
    let entry = |name: &[u8]| {
        let length = [u8::try_from(name.len()).unwrap(), 0, 0, 0];
        [b"PK\x03\x04", &[0_u8; 22][..], &length, name, b"content"].concat()
    };
    let utf16 = "from,to\n1,2\n".encode_utf16();
    let utf16: Vec<u8> = [0xFEFF]
        .into_iter()
        .chain(utf16)
        .flat_map(u16::to_le_bytes)
        .collect();
    let swapped: Vec<u8> = utf16
        .chunks(2)
        .flat_map(|pair| [pair[1], pair[0]])
        .collect();
    for (bytes, format) in [
        (b"\x89EGRAPH\n\x0D\x0C\x0B\x0A".to_vec(), Format::Graph),
        (b"PMTiles\x03\x7F\0".to_vec(), Format::Map),
        (entry(b"edges.csv"), Format::Zip),
        (b"PK\x05\x06\0\0\0\0".to_vec(), Format::Zip),
        (entry(b"xl/workbook.xml"), Format::Excel),
        (
            [entry(b"[Content_Types].xml"), entry(b"xl/workbook.xml")].concat(),
            Format::Excel,
        ),
        (b"7z\xBC\xAF\x27\x1C\0\x04".to_vec(), Format::SevenZip),
        (tar(b"edges.csv", b"ustar\x0000"), Format::Tar),
        (tar(b"edges.csv", b"ustar  \0"), Format::Tar),
        (b"BZh91AY&SY\x01".to_vec(), Format::Bzip2),
        (b"BZh9\x17\x72\x45\x38\x50\x90\0".to_vec(), Format::Bzip2),
        (b"\xFD7zXZ\0\0\x04".to_vec(), Format::Xz),
        (b"SQLite format 3\0\x10\0".to_vec(), Format::Sqlite),
        (b"ARROW1\0\0\xFF\xFF".to_vec(), Format::Arrow),
        (b"FEA1\0\0\0\0\x01".to_vec(), Format::Arrow),
        (utf16, Format::Utf16),
        (swapped, Format::Utf16),
        (b"\xFF\xFE\0\x001\0\0\0".to_vec(), Format::Binary),
        (b"1,2\n3,\0\n".to_vec(), Format::Binary),
        (b"[{\"source\": 1}]".to_vec(), Format::Json),
        (b"{\"source\": 1, \"target\": 2}\n".to_vec(), Format::Json),
        (b"\xEF\xBB\xBF\n {\n \"nodes\": []}".to_vec(), Format::Json),
        (b"[[1, 2]]".to_vec(), Format::Json),
        (b"[]".to_vec(), Format::Json),
        (
            b"graph [\n  node [\n    id 1\n  ]\n]\n".to_vec(),
            Format::Gml,
        ),
        (
            b"# c\nCreator \"igraph\"\nVersion 1\ngraph\n[\n".to_vec(),
            Format::Gml,
        ),
        (b"graph[ directed 1\n".to_vec(), Format::Gml),
        (b"graph [node [ id 1 ] ]\n".to_vec(), Format::Gml),
        (b"graph[directed 1\n".to_vec(), Format::Gml),
        (
            b"<?xml version=\"1.0\"?>\n<graphml xmlns=\"a\">\n".to_vec(),
            Format::GraphMl,
        ),
        (b"<gexf version=\"1.3\">\n".to_vec(), Format::Gexf),
        (b"from,to\r1,2\r3,4\r".to_vec(), Format::CarriageReturns),
        (b"from,to\r1,2".to_vec(), Format::CarriageReturns),
        (
            b"# Directed graph\r1 2\r2 3\r".to_vec(),
            Format::CarriageReturns,
        ),
        (b"# a\n# b\r1 2".to_vec(), Format::CarriageReturns),
        (b"p sp 3 2\na 1 2 5\n".to_vec(), Format::Dimacs),
        (
            b"c 9th challenge\r\nc\n\n p  edge 5 4 \r\ne 1 2\n".to_vec(),
            Format::Dimacs,
        ),
        // Comments past all that is looked at for the columns, one of them alone longer.
        (
            format!("{}p sp 3 2\na 1 2 5\n", "c a b d\n".repeat(20_000)).into_bytes(),
            Format::Dimacs,
        ),
        // Comments of two words, as the rows of a table with the column `c` are.
        (
            format!("{}p sp 3 2\na 1 2 5\n", "c a\n".repeat(20_000)).into_bytes(),
            Format::Dimacs,
        ),
        (
            format!("c {}\np sp 3 2\n", "a ".repeat(3_000_000)).into_bytes(),
            Format::Dimacs,
        ),
    ] {
        for options in [
            TextOptions::default(),
            with(|o| o.on_invalid = OnInvalid::Skip),
        ] {
            let Err(TextError::Format(found, _)) = open(&bytes, &options) else {
                panic!("{format:?} is read");
            };
            assert_eq!(found, format);
        }
    }
    // Names that only look like one.
    for text in [
        "[deleted],alice\nalice,bob\n",
        "{a},{b}\n",
        "graph theory\nset theory\n",
        "graph,1\n",
        "BZh9,1\n",
        "PKX,1\n",
        "7z,rar\n",
        "<a>,<b>\n",
        "ustar,1\n",
        &format!("{},ustar\n", "x".repeat(256)),
        "FEA1,BRCA1\nBRCA1,TP53\n",
        "ARROW1 b\nb c\n",
        "graph [deleted]\n[deleted] a\n",
        "graph[1],a\n",
        "graph [node]\n[node] a\n",
        "graphs [\n",
        "# a\rb\n1 2\n",
        "p sp 3\n",
        "p 1 3 2\n",
        "p sp 3 2.5\n",
        "p sp 3 4 5\nq max 5 6 7\n",
        "c d 1 2\np q 3 4\nq r 5 6\n",
        "p,q,3,2\n",
        "c a\np q\n",
        "1,2\r",
        // `c` is a name there, and the text goes on as it began.
        &"c a b d\n".repeat(20_000),
        &format!("# x\n{}p sp 3 q\n", "c a b d\n".repeat(20_000)),
    ] {
        open(text.as_bytes(), &TextOptions::default()).unwrap();
        if text.contains("c a b d") {
            for bytes in [text.as_bytes().to_vec(), gzip(text.as_bytes())] {
                let read = read_with(&bytes, &TextOptions::default(), TEXT_TUNING).unwrap();
                assert_eq!(
                    read.1.len(),
                    text.matches("a b d").count() + text.matches("p sp").count()
                );
            }
        }
    }
}

/// A file of whose first rows, of 10 at the least, fewer than 1 in 10 are valid is refused
/// before the read, also when invalid rows are to be left out.
#[test]
fn a_text_with_few_valid_rows_at_its_start_is_no_table() {
    let comma = with(|o| o.delimiter = Delimiter::Byte(b','));
    for (valid, invalid, refused) in [
        (0, 9, false),
        (0, 10, true),
        (1, 9, false),
        (1, 10, true),
        (9, 91, true),
        (10, 90, false),
    ] {
        for header in ["", "from,to\n"] {
            for before in [true, false] {
                let (good, bad) = ("1,2\n".repeat(valid), "x\n".repeat(invalid));
                // The first row says how many fields a row has: one, if it is a bad one.
                if header.is_empty() && (!before || valid == 0) {
                    continue;
                }
                let text = if before {
                    format!("# a\n{header}{good}{bad}")
                } else {
                    format!("# a\n{header}{bad}{good}")
                };
                let options = TextOptions {
                    ids: IdType::Integer,
                    on_invalid: OnInvalid::Skip,
                    ..comma.clone()
                };
                match open(text.as_bytes(), &options) {
                    Ok(_) => assert!(!refused, "{valid} of {invalid}"),
                    Err(e) => {
                        assert!(refused, "{valid} of {invalid}: {e}");
                        let rows = valid + invalid;
                        assert_eq!(
                            e.to_string(),
                            format!(
                                "it does not look like a table of edges: {invalid} of its first {rows} lines are not valid rows"
                            )
                        );
                        let TextError::NotATable { first, .. } = e else {
                            panic!("{e}")
                        };
                        let line =
                            2 + usize::from(!header.is_empty()) + if before { valid } else { 0 };
                        assert_eq!(first.problems[0].line, widen(line));
                    }
                }
            }
        }
    }
    // Rows after the first 100 do not count: the read says what is wrong with them.
    let late = format!("{}{}", "1,2\n".repeat(100), "x\n".repeat(5_000));
    open(late.as_bytes(), &TextOptions::default()).unwrap();
    let early = format!("from,to\n{}{}", "x\n".repeat(100), "1,2\n".repeat(5_000));
    assert!(matches!(
        open(early.as_bytes(), &comma),
        Err(TextError::NotATable { .. })
    ));
}

/// The only line of a text is a header when it holds a name that a header has, or one that
/// is asked for; any other is a row.
#[test]
fn the_only_line_of_a_text_is_a_row_unless_it_names_the_columns() {
    let asked = with(|o| o.weight = Some("amount".into()));
    let position = with(|o| o.weight = Some("3".into()));
    let default = TextOptions::default();
    for (line, options, rows) in [
        ("a,b", &default, 1),
        ("1,2", &default, 1),
        ("a,to", &default, 0),
        ("SRC,x", &default, 0),
        ("a,b,Amount", &asked, 0),
        ("a,b,5", &position, 1),
    ] {
        for text in [
            line.to_owned(),
            format!("{line}\r\n"),
            format!("# a\n\n{line}\n\n"),
        ] {
            let found = read(text.as_bytes(), options).1.len();
            assert_eq!(found, rows, "{text}");
        }
    }
    // A name that it lacks is refused as in any text without a header.
    let e = open(b"a,b\n", &asked).unwrap_err();
    assert_eq!(
        e.to_string(),
        "it has no header, so there is no column named amount"
    );
}

/// The counts of the reads of a text in blocks are of the whole text, at any tuning, with
/// the comments counted once.
#[test]
fn remarks_are_of_the_whole_text() {
    let text = b"# a\n#b,c\nfrom,to,w\n\xE9,1,9007199254740993\nx,\xE9,1\n1,2,18014398509481985\n";
    let options = with(|o| o.weight = Some("w".into()));
    for tuning in tunings() {
        let reader = open_tuned(MemorySource::new(text.as_slice()), &options, tuning).unwrap();
        for _ in 0..2 {
            let remarks = reader.read(|_| ()).unwrap().summary.remarks;
            assert_eq!(
                remarks,
                Remarks {
                    comments: 2,
                    leading_zeros: 0,
                    not_utf8: 2,
                    not_utf8_line: Some(4),
                    rounded_weights: 2,
                    truncated_times: 0,
                    ..Remarks::default()
                }
            );
        }
    }
}

/// A source that counts the bytes read from it.
struct Counting<'a>(MemorySource<Vec<u8>>, &'a std::sync::atomic::AtomicU64);

impl everygraph_core::ByteSource for Counting<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), everygraph_core::ReadError> {
        self.1
            .fetch_add(widen(buf.len()), std::sync::atomic::Ordering::Relaxed);
        self.0.read_at(offset, buf)
    }
}

/// The lines of a table whose first column is `c` look like the comments of a DIMACS file, so
/// its first opening reads them to their end. One that was opened before is read as the same
/// table from its first lines.
#[test]
fn a_text_that_was_opened_before_is_not_searched_again() {
    let table = "c a\n".repeat(1 << 20).into_bytes();
    let len = widen(table.len());
    let open = |again: bool| {
        let read = std::sync::atomic::AtomicU64::new(0);
        let source = Counting(MemorySource::new(table.clone()), &read);
        let (options, memory) = (&TextOptions::default(), &Memory::unlimited());
        let reader = match again {
            true => TextReader::open_again(source, options, memory),
            false => TextReader::open_within(source, options, memory),
        }
        .unwrap();
        let layout = reader.layout().clone();
        drop(reader);
        (layout, read.into_inner())
    };
    let (first, read) = open(false);
    assert!(read >= len, "{read} of {len}");
    let (again, read) = open(true);
    assert_eq!(first, again);
    assert!(read < len / 8, "{read} of {len}");
}
