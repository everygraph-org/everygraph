// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a spreadsheet writes in a table beside its rows and in other forms: a title, its
//! separator, numbers and dates of a country, identifiers as decimals.

use everygraph_core::{Memory, MemorySource};
use everygraph_fixtures::tables::TABLES;
use everygraph_ingest::text::{
    Decimal, Delimiter, Header, IdType, OnInvalid, Open, ProblemKind, Question, Summary, TextError,
    TextOptions, TextReader, TimeFormat, Times,
};
use proptest::prelude::*;

use crate::text::{assert_same_everywhere, open_question, read};

fn with(change: impl FnOnce(&mut TextOptions)) -> TextOptions {
    let mut options = TextOptions::default();
    change(&mut options);
    options
}

fn refused(text: &str, options: &TextOptions) -> TextError {
    let source = MemorySource::new(text.as_bytes());
    TextReader::open_within(source, options, &Memory::unlimited())
        .map(|reader| reader.layout().clone())
        .expect_err(text)
}

/// The rows of `text` as `source>target weight time`, the same from every source.
fn rows(text: impl AsRef<[u8]>, options: &TextOptions) -> (Vec<String>, Summary) {
    assert_same_everywhere(text.as_ref(), options);
    let (_, rows, summary) = read(text.as_ref(), options);
    let shown = rows.into_iter().map(|(source, target, weight, time, ..)| {
        let weight = weight.map_or(String::new(), |w| format!(" {}", f64::from_bits(w)));
        let time = time.map_or(String::new(), |t| format!(" @{t}"));
        format!("{source}>{target}{weight}{time}")
    });
    (shown.collect(), summary)
}

/// The lines above a table are passed over when the caller says how many, whatever they hold,
/// and count as lines of the file.
#[test]
fn the_lines_above_a_table_are_passed_over() {
    let text = "Payments, \"all\n\n# of December\nfrom,to\n1,2\n3\n";
    let options = with(|o| o.skip_lines = 3);
    let (found, summary) = rows(text, &options);
    assert_eq!(found, ["#1>#2"]);
    assert_eq!((summary.lines, summary.problems[0].line), (6, 6));
    let (layout, ..) = read(text.as_bytes(), &options);
    assert_eq!((layout.skipped, layout.comments.lines), (3, 0));
    // Comments and empty lines after them are passed over as ever.
    let (found, _) = rows("title\n# note\n\n1,2\n", &with(|o| o.skip_lines = 1));
    assert_eq!(found, ["#1>#2"]);
    let all = refused("a,b\n1,2\n", &with(|o| o.skip_lines = 5));
    assert!(matches!(all, TextError::Empty(_)), "{all:?}");
}

/// A title above a table is no header and no row: the table is refused, with the line of its
/// header, or with one column where the title has no separator.
#[test]
fn a_title_above_a_table_is_not_read_as_its_header() {
    let auto = TextOptions::default();
    for (text, named, columns, line) in [
        (
            "Payments of December;;;\nPayer;Payee;Amount;Note\na;b;1,50;x\n",
            1,
            4,
            2,
        ),
        ("Payments;\nPayer;Payee\na;b\n", 1, 2, 2),
        ("Payments;;;\nPayer;Payee;2024;2025\n1;2;5;6\n", 1, 4, 2),
        (
            "Payments;December;;;\n\nIBAN;12;;;\nPayer;Payee;Amount;Note;Day\na;b;1;x;y\n",
            2,
            5,
            4,
        ),
        (
            ";Payments 2026;;\nPayer;Payee;Amount;Note\na;b;1;x\n",
            1,
            4,
            2,
        ),
    ] {
        let title = Question::Title {
            named,
            columns,
            line,
        };
        assert_eq!(open_question(text, &auto).question, title, "{text}");
        let (layout, ..) = read(text.as_bytes(), &with(|o| o.skip_lines = line - 1));
        assert_eq!(layout.header.unwrap()[..2], ["Payer", "Payee"], "{text}");
    }
    // The title has as many words as the rows have between blanks.
    let text = "Payments December\nPayer X;Payee;Note\nanna X;bruno;n\nbruno X;carla;n\n";
    assert!(matches!(
        open_question(text, &auto).question,
        Question::Separator(_)
    ));
    // What is no title: the index of pandas, an empty note, columns with a role.
    for text in [
        ",name,friend\nr,anna,bruno\n",
        "anna,bruno,\ncarla,dora,friend\n",
        "from,,,\na,b,c,d\n",
        "a,,,\n1,2,3,4\n",
    ] {
        let source = MemorySource::new(text.as_bytes());
        let read = TextReader::open_within(source, &auto, &Memory::unlimited());
        let is_title = |open: &Open| matches!(open.question, Question::Title { .. });
        assert!(
            !matches!(read, Err(TextError::Open(open)) if is_title(&open)),
            "{text}"
        );
    }
}

/// The separator is the one asked for, else the one of the line that Excel writes for itself,
/// else the one that leaves the commas of numbers in them.
#[test]
fn a_separator_is_asked_for_or_written_or_found_beside_decimal_commas() {
    let auto = TextOptions::default();
    let skip = with(|o| o.on_invalid = OnInvalid::Skip);
    let short_of_one = "source,target,at (lat;lon)\nanna,bruno,45.1;9.2\nbruno,carla,45.2;9.3\n\
                        carla,dan,45.3;9.4\ndan,anna,Rome, 45.4;9.5\n";
    let none = with(|o| o.header = Header::Absent);
    let ends = |source: &str, target: &str| {
        with(|o| (o.source, o.target) = (Some(source.into()), Some(target.into())))
    };
    let dates = "Da;A;Date, Time\nanna;bruno;28/12/2026, 10:30\nbruno;carla;29/12/2026, 11:45\n\
                 carla;anna;30/12/2026, 09:10\n";
    let named = |header: &str| dates.replacen("Da;A;Date, Time", header, 1);
    let payer = named("Payer;Payee;Date, Time");
    for (text, options, delimiter, found) in [
        (
            "a:b:c\nb:c:d\n",
            &with(|o| o.delimiter = Delimiter::named(":").unwrap()),
            b':',
            "a>b",
        ),
        (
            "a,b;c\nb,c;d\n",
            &with(|o| {
                o.delimiter = Delimiter::named(";").unwrap();
                o.header = Header::Absent;
            }),
            b';',
            "a,b>c",
        ),
        ("sep=;\na,b;c,d\n", &none, b';', "a,b>c,d"),
        ("\"SEP=|\"\r\na,b|c,d\r\n", &none, b'|', "a,b>c,d"),
        (
            "anna;bruno;1,50\nbruno;carla;2,75\n",
            &auto,
            b';',
            "anna>bruno",
        ),
        (
            "anna;bruno;1.234,50 \u{20ac}\nbruno;carla;2,75\n",
            &auto,
            b';',
            "anna>bruno",
        ),
        // The other mark gives half of the rows as many fields, not more.
        ("a,b,c;d\ne,f,g\n", &none, b',', "a>b"),
        // One malformed row, and names in a line that has the other mark too.
        (short_of_one, &skip, b',', "anna>bruno"),
        // A tab is no part of a name.
        ("a, b\tc, d\ne, f\tg, h\n", &none, b'\t', "a, b>c, d"),
        // The names of both ends say it, those asked for too, whatever the row lengths.
        (&payer, &auto, b';', "anna>bruno"),
        (dates, &ends("Da", "a"), b';', "anna>bruno"),
        (
            "Name, First;Other, First\na, b;c, d\n",
            &ends("Name, First", "Other, First"),
            b';',
            "a, b>c, d",
        ),
        ("source,target,note\na,b,x;y\nc,d,z;w\n", &auto, b',', "a>b"),
        ("from|to|at, a;b\na|b|1, 2;3\n", &auto, b'|', "a>b"),
        // Text between quotes has the other mark.
        ("a;b;c\n\"x, y\";\"z, w\";1\n", &auto, b';', "x, y>z, w"),
        ("id1;id2;v\n10,0;11,0;1,5\n", &auto, b';', "#10>#11"),
        ("a,b\tc\td, e\nf, g\th\ti\n", &none, b'\t', "a,b>c"),
        (
            "2024-01-02 10:00:00 x,1,2\n2024-01-02 11:00:00 x,2,3\n",
            &none,
            b',',
            "2024-01-02 10:00:00 x>1",
        ),
        ("1,2\n2,3\n", &auto, b',', "#1>#2"),
    ] {
        let (edges, _) = rows(text, options);
        let (layout, ..) = read(text.as_bytes(), options);
        assert_eq!(layout.delimiter, Delimiter::Byte(delimiter), "{text}");
        assert_eq!(edges[0], found, "{text}");
    }
    // Two marks can separate the rows, and nothing proves which one: one name, a name that is
    // half of a pair, or that one of them gives every row as many fields.
    let no_amount = "Cognome, Nome;Cliente, Nome;Importo\nRossi, Anna;Bianchi, Luca;10\n\
                     Verdi, Ugo;Rossi, Anna;20\nVerdi, Carla;Rossi, Anna\n";
    let longer = "Cognome, Nome;Cliente, Nome;Importo\nRossi, Anna;Bianchi, Luca;10;x\n\
                  Verdi, Ugo;Rossi, Anna;20;y\nVerdi, Carla;Rossi, Anna;30;z\n";
    for (text, marks) in [
        (no_amount, &b",;"[..]),
        ("a,b;c,d\ne;f\ng,h;i,j\n", b",;"),
        ("anna;bruno;1,50\nbruno, jr;carla;2\n", b",;"),
        ("x,1;2;3\ny,4;5;6\n", b",;"),
        ("a, b;c, d;5\ne, f;g, h;6\n", b",;"),
        ("a;b|c\nd;e|f\n", b";|"),
        ("1,5;2,5\n3,5;4,5\n", b",;"),
        (dates, b",;"),
        (&named("Person;Friend;Date, Time"), b",;"),
        (
            "Mittente;Destinatario;Colli, weight\na;b;2, 5 kg\nb;c;3, 6 kg\n",
            b",;",
        ),
        ("Name,Friend,at;time\na,b,1;2\nb,c,3;4\n", b",;"),
        ("from, a;to, b;n\nRossi, Anna;Bianchi, Bruno;100\n", b",;"),
        ("from;to, city\na;b, c\n", b",;"),
        ("x|y|at, a;b\na|b|1, 2;3\n", b",;|"),
        // Every row has a field more than the first line, or half of them have.
        (longer, b",;"),
        ("a,b,x;y\nc,d,z;w, v\ne,f,x;y\ng,h,z;w, v\n", b",;"),
        // The comma makes rows of several lengths, and no table.
        ("a 1,2\nb 1,2,3\nc 1,2,3,4\n", b" "),
        ("one two note\na b x,y\nc d z,w\n", b", "),
    ] {
        let marks = marks.iter().map(|&mark| match mark {
            b' ' => Delimiter::Whitespace,
            mark => Delimiter::Byte(mark),
        });
        let expected = Question::Separator(marks.collect());
        assert_eq!(open_question(text, &auto).question, expected, "{text}");
    }
    // The caller is before the line of Excel, which is no row either way.
    let asked = with(|o| o.delimiter = Delimiter::Byte(b','));
    let (edges, _) = rows("sep=;\n1,2\n", &asked);
    assert_eq!(edges, ["#1>#2"]);
    for name in ["", "ab", "\"", "1", "\u{e9}"] {
        assert_eq!(Delimiter::named(name), None, "{name}");
    }
    for name in ["tab", "space", ";", ","] {
        assert_eq!(Delimiter::named(name).unwrap().name().unwrap(), name);
    }
}

proptest! {
    /// A table by one mark or by blanks, whose header says no pair, and whose cells have other marks beside
    /// the ends or in them: its edges, or a refusal that names the mark. Never another graph.
    #[test]
    fn another_mark_in_the_cells_never_makes_another_graph(
        mark in 0..4_usize,
        columns in 2..5_usize,
        cells in proptest::collection::vec("[a-c]{1,2}|[0-9]{1,2}|[ab] ?[,;|] ?[a-c0-9]|[0-9][,;|][0-9]", 5..40),
    ) {
        let mark = [",", ";", "|", " "][mark];
        let name = if mark == " " { "space" } else { mark };
        let cells: Vec<_> = cells
            .iter()
            .map(|cell| if cell.contains(mark) { "x" } else { cell })
            .collect();
        let rows_of = cells.chunks_exact(columns);
        prop_assume!(rows_of.len() > 0);
        let mut text = ["one", "two", "three", "four"][..columns].join(mark);
        text.push('\n');
        let mut expected = Vec::new();
        for (k, row) in rows_of.enumerate() {
            // An end is a word, so that the header is one in every table.
            let row: Vec<String> = (row.iter().enumerate())
                .map(|(at, cell)| if at < 2 { format!("n{k}{cell}") } else { (*cell).to_owned() })
                .collect();
            expected.push(format!("{}>{}", row[0], row[1]));
            text.push_str(&row.join(mark));
            text.push('\n');
        }
        let options = with(|o| o.header = Header::Present);
        let source = MemorySource::new(text.as_bytes());
        match TextReader::open_within(source, &options, &Memory::unlimited()) {
            Ok(_) => prop_assert_eq!(rows(&text, &options).0, expected, "{}", text),
            Err(TextError::Open(open)) => {
                let mark = Delimiter::named(name).unwrap();
                let names_it =
                    matches!(&open.question, Question::Separator(marks) if marks.contains(&mark));
                prop_assert!(names_it, "{}: {:?}", text, open);
            }
            Err(error) => prop_assert!(false, "{}: {:?}", text, error),
        }
    }
}

/// A weight in the form of its column, and no other: a number that may be two is a row that
/// is not read, wherever it is.
#[test]
fn a_weight_is_read_in_the_form_of_its_column() {
    let weight = |decimal| {
        with(|o| {
            o.weight = Some("amount".into());
            o.decimal = decimal;
        })
    };
    let text = "from;to;amount\na;b;1.234,56 \u{20ac}\nb;c;1.500\nc;d;-7\nd;e;1,2,3\n";
    let (found, summary) = rows(text, &weight(None));
    assert_eq!(found, ["a>b 1234.56", "b>c 1500", "c>d -7"]);
    assert_eq!(summary.problems[0].kind, ProblemKind::NotANumber);

    let text = "from,to,amount\na,b,1.500\nb,c,2.250\n";
    let error = refused(text, &weight(None));
    let TextError::UnclearNumbers { line, number, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!((*line, &*number.value), (2, "1.500"));
    assert_eq!(
        rows(text, &weight(Some(Decimal::Comma))).0,
        ["a>b 1500", "b>c 2250"]
    );
    assert_eq!(
        rows(text, &weight(Some(Decimal::Point))).0,
        ["a>b 1.5", "b>c 2.25"]
    );

    // After all the rows that settle the form.
    let mut text = "from,to,amount\n".to_owned();
    text.extend((0..150).map(|n| format!("{n},{n},7\n")));
    text.push_str("a,b,12.5\nb,c,1.500\nc,d,\"1,500.25\"\n");
    let (_, _, summary) = read(
        text.as_bytes(),
        &with(|o| {
            o.weight = Some("amount".into());
            o.ids = IdType::String;
        }),
    );
    assert_eq!(summary.invalid_rows, 1);
    let problem = &summary.problems[0];
    assert_eq!((problem.line, problem.kind), (153, ProblemKind::Unclear));
    assert_eq!(
        problem.to_string(),
        "amount has 1.500, which is 1500 or 1.5"
    );
}

/// Dates that are not ISO 8601 are read in the format that the caller gives; without it the
/// table is refused, with every format that reads its first rows.
#[test]
fn dates_of_a_country_are_read_in_the_format_that_is_given() {
    let time = |format: Option<&str>| {
        with(|o| {
            o.time = Some("day".into());
            o.time_format = format.map(|text| TimeFormat::new(text).unwrap());
        })
    };
    let text = "from,to,day\na,b,03/04/1970\nb,c,28/12/1970\nc,d,13/13/1970\n";
    const DAY: i64 = 86_400_000_000;
    let (found, summary) = rows(text, &time(Some("%d/%m/%Y")));
    assert_eq!(
        found,
        [format!("a>b @{}", 92 * DAY), format!("b>c @{}", 361 * DAY)]
    );
    assert_eq!(summary.problems[0].kind, ProblemKind::NotATime);
    let of = |text: &str| match refused(text, &time(None)) {
        TextError::OtherDates {
            line,
            value,
            formats,
            ..
        } => {
            let formats = formats
                .iter()
                .map(|(format, at)| format!("{format} {}", at / DAY));
            (line, value, formats.collect::<Vec<_>>())
        }
        error => panic!("{error:?}"),
    };
    let text = "from,to,day\na,b,\nb,c,03/04/1970\n";
    let both = ["%d/%m/%Y 92", "%m/%d/%Y 62"].map(str::to_owned);
    assert_eq!(of(text), (3, "03/04/1970".to_owned(), both.to_vec()));
    let (.., one) = of(&format!("{text}c,d,28/12/1970\n"));
    assert_eq!(one, both[..1]);
    let (layout, ..) = read(b"from,to,day\na,b,soon\n", &time(None));
    assert_eq!(layout.times, Some(Times::Numbers));
}

/// The tables that programs save ([`TABLES`]): every row has the numbers and the times that a person
/// reads in it, from every source, with the options that a refusal names.
#[test]
fn the_numbers_and_the_times_of_a_table_as_a_program_saves_it() {
    // A table whose only way is no option is refused, and has no row to compare.
    let is_option = |way: &&[&str]| way[0].starts_with("--");
    for table in TABLES
        .iter()
        .filter(|table| table.ways.iter().all(is_option))
    {
        let mut options = TextOptions::default();
        let mut given = [table.asked, &table.ways.concat()].concat().into_iter();
        while let Some(option) = given.next() {
            let mut value = || given.next().unwrap();
            match option {
                "--source" => options.source = Some(value().into()),
                "--target" => options.target = Some(value().into()),
                "--weight" => options.weight = Some(value().into()),
                "--time" => options.time = Some(value().into()),
                "--time-format" => options.time_format = TimeFormat::new(value()),
                "--separator" => options.delimiter = Delimiter::named(value()).unwrap(),
                "--decimal" => options.decimal = Decimal::named(value()),
                "--skip-lines" => options.skip_lines = value().parse().unwrap(),
                "--header" => {
                    options.header = match value() {
                        "yes" => Header::Present,
                        _ => Header::Absent,
                    }
                }
                "--skip-invalid" => options.on_invalid = OnInvalid::Skip,
                "--directed" => {}
                other => panic!("{other}"),
            }
        }
        let iso = TimeFormat::new("%Y-%m-%d %H:%M:%S").unwrap();
        let expected = table.edges.iter().map(|&(source, target, weight, time)| {
            let weight = Some(weight).filter(|weight| !weight.is_empty());
            let weight = weight.map_or(String::new(), |weight| format!(" {weight}"));
            let time = match iso.read(time.as_bytes()) {
                Some(time) => format!(" @{time}"),
                None if time.is_empty() => String::new(),
                None => format!(" @{time}"),
            };
            format!("{source}>{target}{weight}{time}")
        });
        // `#` says that an identifier is an integer.
        let found = rows(table.text, &options).0.into_iter();
        let found: Vec<_> = found.map(|row| row.replace('#', "")).collect();
        let expected: Vec<_> = expected.collect();
        assert_eq!(found, expected, "{}", table.name);
    }
}

/// A column of integers that a program wrote as decimals is of these integers, in every row;
/// one with a fraction is not, and one whose last digits are lost is refused.
#[test]
fn integers_written_as_decimals_are_these_integers() {
    let auto = TextOptions::default();
    let text =
        "citing,cited\n10.0,11\n11.0,12\n,12\n12.0,10\n10.5,11\n13,10\n9007199254740992.0,1\n";
    let first = &text[..text.find("10.5").unwrap()];
    let mut later = first.to_owned();
    later.extend((0..100).map(|_| "10.0,11\n"));
    later.push_str(&text[first.len()..]);
    let (_, found, summary) = read(later.as_bytes(), &auto);
    let edges: Vec<_> = found
        .iter()
        .map(|row| format!("{}>{}", row.0, row.1))
        .collect();
    assert_eq!(edges[..3], ["#10>#11", "#11>#12", "#12>#10"]);
    // One written without a fraction is the integer that it is.
    assert_eq!((edges.len(), &*edges[103]), (104, "#13>#10"));
    let kinds: Vec<_> = summary.problems.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        [
            ProblemKind::Empty,
            ProblemKind::NotAnInteger,
            ProblemKind::LostDigits
        ]
    );
    assert_same_everywhere(first.as_bytes(), &auto);

    let (layout, ..) = read(first.as_bytes(), &auto);
    assert_eq!(
        (layout.all_ids(), layout.ids[0].decimal.as_deref()),
        (IdType::Integer, Some("10.0"))
    );
    for (text, found) in [
        ("x,y\n-1.0,2.0\n3.0,-4.00\n", ["#-1>#2", "#3>#-4"]),
        ("x;y\n1,0;2\n3,00;4\n", ["#1>#2", "#3>#4"]),
        // It may be a thousand.
        ("x;y\n1.000;2\n3.000;4\n", ["1.000>2", "3.000>4"]),
        // Beside names they are the text of the integer.
        ("x,y\n1.0,a\n2.0,b\n", ["1>a", "2>b"]),
        // The two columns name the same nodes: what one says is of both.
        ("x,y\n1.0,2.0\n2.0,2.1\n", ["1>2", "2>2.1"]),
        ("x,y\nabc,12.0\n12.0,10.0\n", ["abc>12", "12>10"]),
        ("x,y\n1.5,2.0\n2,3.0\n", ["1.5>2", "2>3"]),
        // One that is no integer in each: they are decimals, or versions.
        ("x,y\n1.0,2.5\n1.5,2.0\n", ["1.0>2.5", "1.5>2.0"]),
        ("x,y\n1.0,2\n1.5,3\n", ["1.0>2", "1.5>3"]),
    ] {
        assert_eq!(rows(text, &auto).0, found, "{text}");
    }
    let (layout, ..) = read(b"x;y\n10,0;2\n", &auto);
    assert_eq!(layout.ids_said().unwrap(), "10,0 is read as 10");
    let as_text = with(|o| o.ids = IdType::String);
    assert_eq!(rows("x,y\n1.0,2\n", &as_text).0, ["1.0>2"]);

    for id in [
        "9007199254740992.0",
        "1.2345678901234568e+18",
        "99999999999999999999.0",
    ] {
        let error = refused(&format!("citing,cited\n1.0,2\n{id},3\n"), &auto);
        let TextError::LostDigits {
            column,
            line,
            value,
        } = &error
        else {
            panic!("{error:?}");
        };
        assert_eq!((&**column, *line, &**value), ("citing", 3, id));
    }
    let (found, _) = rows("x,y\n9007199254740991.0,2\n", &auto);
    assert_eq!(found, ["#9007199254740991>#2"]);
}
