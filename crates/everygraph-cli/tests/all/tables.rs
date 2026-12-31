// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables as spreadsheets, an accounting system and banks save them: each gives the graph
//! beside it, or a refusal with the option that reads it.

use std::fs;

use everygraph_fixtures::tables::{TABLES, Table};
use serde_json::{Value, json};

use crate::support::{dir, document, quoted, run, stderr};

/// The ends of each row, in order: those of an undirected graph from the smaller name.
fn sorted<'a>(
    ends: impl Iterator<Item = (&'a Value, &'a Value)>,
    directed: bool,
) -> Vec<[String; 2]> {
    let text = |value: &Value| value.as_str().map_or(value.to_string(), str::to_owned);
    let mut rows: Vec<_> = ends
        .map(|(source, target)| [text(source), text(target)])
        .collect();
    if !directed {
        rows.iter_mut().for_each(|row| row.sort());
    }
    rows.sort();
    rows
}

/// Each of the [`TABLES`]: with the options that the user knows to give, and then each way that
/// a refusal names, it is the graph that a person reads in it. Where no option that
/// it shows is right, the last way says what to write. No other graph is ever made.
#[test]
fn a_table_as_a_program_saves_it_gives_its_graph_or_the_option_that_reads_it() {
    'tables: for (n, table) in TABLES.iter().enumerate() {
        let Table { name, asked, .. } = table;
        let dir = dir("tables", &n.to_string());
        fs::write(dir.join("table.csv"), table.text).unwrap();
        let mut args = [&["ingest", "table.csv", "--out", "g.eg"], *asked].concat();
        for way in table.ways {
            let out = run(&dir, &args);
            let said = stderr(&out);
            let way_said: Vec<String> = way.iter().map(|word| quoted(word)).collect();
            assert_eq!(out.status.code(), Some(3), "{name}: {args:?}: {said}");
            assert!(!dir.join("g.eg").exists(), "{name}");
            if !way[0].starts_with("--") {
                let ways = said.split_once("Ways forward:\n").unwrap().1;
                let ways: Vec<_> = ways.lines().take_while(|line| !line.is_empty()).collect();
                assert!(
                    ways.contains(&&*format!("    {}", way[0])),
                    "{name}: {said}"
                );
                continue 'tables;
            }
            assert!(
                said.contains(&format!("    {}", way_said.join(" "))),
                "{name}: {said}"
            );
            args.extend(*way);
        }
        let out = run(&dir, &[&args[..], &["--json"]].concat());
        assert_eq!(
            out.status.code(),
            Some(0),
            "{name}: {args:?}: {}",
            stderr(&out)
        );
        let document = document(&out);
        assert_eq!(document["read"]["directed"], table.directed, "{name}");
        let weights: Vec<f64> = (table.edges.iter())
            .filter_map(|(_, _, weight, _)| weight.parse().ok())
            .collect();
        if !weights.is_empty() {
            let of = |pick: fn(f64, f64) -> f64| weights.iter().copied().reduce(pick);
            let [sum, min, max] = [of(|a, b| a + b), of(f64::min), of(f64::max)];
            let [_, name] = asked.windows(2).find(|w| w[0] == "--weight").unwrap() else {
                unreachable!()
            };
            // A column that is asked for by its position has the name of the header.
            let of_header = || document["weight"]["name"].clone();
            let name = (name.parse::<usize>()).map_or_else(|_| json!(name), |_| of_header());
            let total = json!({"name": name, "sum": sum, "min": min, "max": max});
            assert_eq!(document["weight"], total, "{name}");
        }
        let out = run(&dir, &["export", "g.eg", "--out", "again.json"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let rows = fs::read(dir.join("again.json")).unwrap();
        let rows: Vec<Value> = serde_json::from_slice(&rows).unwrap();
        let found = rows.iter().map(|row| (&row["source"], &row["target"]));
        let ends =
            (table.edges.iter()).map(|(source, target, ..)| [source, target].map(|end| json!(end)));
        let ends: Vec<_> = ends.collect();
        let expected = ends.iter().map(|[source, target]| (source, target));
        let directed = table.directed;
        assert_eq!(
            sorted(found, directed),
            sorted(expected, directed),
            "{name}"
        );
    }
}

/// A text with an arrow in each line is refused, and each way whose condition is true of the text
/// gives the graph that a person reads in it: the option of the columns beside the arrow, and the
/// mark that is written in its place. The ways whose condition is false of it are there too, each
/// with its condition. No way loses the first line.
#[test]
fn each_way_of_a_text_with_an_arrow_gives_its_graph() {
    let beside = |source: u8, target: u8| format!("--source {source} --target {target}");
    let directed = |source, target| format!("{} --directed", beside(source, target));
    let write = |mark: char, options: String| {
        format!("write '{mark}' for each arrow: --header no {options}")
    };
    let by_place = || beside(1, 2);
    // Where the first line is a row then without the option.
    let as_rows = |mark: char, options| format!("write '{mark}' for each arrow: {options}");
    let people = "Anna Rossi>Bruno Verdi/Carla Neri>Dan Po/Ugo Po>Elsa Neri";
    // The text; the ways, each with whether its condition is true of it; and the edges.
    for (n, (text, ways, edges)) in [
        (
            "0 -> 1\n1 -> 2\n",
            vec![(directed(1, 3), true), (by_place(), false)],
            "0>1/1>2",
        ),
        (
            "bruno\t=>\tcarla\nugo\t=>\telsa\ngina\t=>\tdino\n",
            vec![(directed(1, 3), true), (by_place(), false)],
            "bruno>carla/gina>dino/ugo>elsa",
        ),
        (
            "10.0.0.1 <-> 10.0.0.2\n10.0.0.2 <-> 10.0.0.3\n",
            vec![(beside(1, 3), true), (by_place(), false)],
            "10.0.0.1>10.0.0.2/10.0.0.2>10.0.0.3",
        ),
        (
            "10:30 anna -> bruno\n10:31 bruno -> carla\n",
            vec![(directed(2, 4), true), (by_place(), false)],
            "anna>bruno/bruno>carla",
        ),
        (
            "2020-01-03 10:30:05 a -> b\n2020-01-03 10:30:07 b -> c\n",
            vec![
                (directed(3, 5), true),
                (by_place(), false),
                (beside(1, 3), false),
                (beside(2, 3), false),
            ],
            "a>b/b>c",
        ),
        (
            "Anna Rossi -> Bruno Verdi\nCarla Neri -> Dan Po\nUgo Po -> Elsa Neri\n",
            vec![
                (write(',', directed(1, 2)), true),
                (directed(2, 4), false),
                (by_place(), false),
            ],
            people,
        ),
        (
            "Anna Rossi->Bruno Verdi\nCarla Neri->Dan Po\nUgo Po->Elsa Neri\n",
            vec![
                (write(',', directed(1, 2)), true),
                (as_rows(' ', directed(2, 3)), false),
                (by_place(), false),
            ],
            people,
        ),
        (
            "Anna Rossi -> Bruno Verdi;5\nCarla Neri -> Dan Po;6\nUgo Po -> Elsa Neri;7\n",
            vec![(as_rows(';', directed(1, 2)), true), (by_place(), false)],
            people,
        ),
        (
            "0->1 5\n1->2 6\n",
            vec![(as_rows(' ', directed(1, 2)), true), (by_place(), false)],
            "0>1/1>2",
        ),
        (
            "a->b knows\nb->c likes\n",
            vec![
                (write(',', directed(1, 2)), false),
                (as_rows(' ', directed(1, 2)), true),
                (by_place(), false),
            ],
            "a>b/b>c",
        ),
        (
            "a<->b 5\nb<->c 6\n",
            vec![(as_rows(' ', beside(1, 2)), true), (by_place(), false)],
            "a>b/b>c",
        ),
        // A column before the text with the arrow stays.
        (
            "10:30,anna -> bruno\n10:31,bruno -> carla\n",
            vec![(as_rows(',', directed(2, 3)), true), (by_place(), false)],
            "anna>bruno/bruno>carla",
        ),
        (
            "10:30 anna->bruno\n10:31 bruno->carla\n",
            vec![(as_rows(' ', directed(2, 3)), true), (by_place(), false)],
            "anna>bruno/bruno>carla",
        ),
        (
            "1,8 -> 7\n2,7 -> 6\n",
            vec![(as_rows(',', directed(2, 3)), true), (by_place(), false)],
            "7>6/8>7",
        ),
        (
            "1 10.0.0.5=>10.0.0.4 5\n2 10.0.0.4=>10.0.0.3 6\n",
            vec![(as_rows(' ', directed(2, 3)), true), (by_place(), false)],
            "10.0.0.4>10.0.0.3/10.0.0.5>10.0.0.4",
        ),
        (
            "1;anna Neri -> dino Rossi;0.25\n2;dino Rossi -> ugo Po;0.5\n",
            vec![(as_rows(';', directed(2, 3)), true), (by_place(), false)],
            "anna Neri>dino Rossi/dino Rossi>ugo Po",
        ),
        // Two columns of numbers before it.
        (
            "10:30,1,anna -> bruno\n10:31,2,bruno -> carla\n",
            vec![
                (as_rows(',', directed(3, 4)), true),
                (beside(2, 3), false),
                (by_place(), false),
            ],
            "anna>bruno/bruno>carla",
        ),
        // Arrows of two directions, and lines without a head.
        (
            "10:30 anna -> bruno\n10:31 bruno <- carla\n",
            vec![(beside(2, 4), true), (by_place(), false)],
            "anna>bruno/bruno>carla",
        ),
        (
            "10:30 6 -- 10\n10:31 10 -- 7\n",
            vec![(beside(2, 4), true), (by_place(), false)],
            "10>6/10>7",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = dir("arrows", &n.to_string());
        fs::write(dir.join("table.txt"), text).unwrap();
        let out = run(&dir, &["ingest", "table.txt", "--json"]);
        assert_eq!(out.status.code(), Some(3), "{text}");
        let said = document(&out);
        // `column 1 has ->, which may be between the two nodes of an edge`
        let reason = said["reason"].as_str().unwrap();
        let arrow = reason.split(' ').find_map(|word| word.strip_suffix(','));
        let arrow = arrow.unwrap().to_owned();
        let said: Vec<_> = (said["ways_forward"].as_array().unwrap().iter())
            .map(|way| {
                [&way["command"], &way["note"]].map(|part| part.as_str().unwrap().to_owned())
            })
            .collect();
        let commands: Vec<_> = said[..said.len() - 1].iter().map(|[way, _]| way).collect();
        assert_eq!(
            commands,
            ways.iter().map(|(way, _)| way).collect::<Vec<_>>(),
            "{text}"
        );
        assert!(
            said[..said.len() - 1]
                .iter()
                .all(|[_, note]| note.starts_with("if ")),
            "{said:?}"
        );
        for way in ways
            .iter()
            .filter(|(_, is_true)| *is_true)
            .map(|(way, _)| way)
        {
            let mut written = text.to_owned();
            let options = match way.strip_prefix("write '") {
                None => way.as_str(),
                Some(mark) => {
                    let (mark, options) = mark.split_once("' for each arrow: ").unwrap();
                    written = written.replace(&arrow, mark);
                    options
                }
            };
            fs::write(dir.join("table.txt"), written).unwrap();
            let options: Vec<_> = options.split(' ').collect();
            let given = ["ingest", "table.txt", "--out", "g.eg", "--overwrite"];
            let out = run(&dir, &[&given, &options[..]].concat());
            assert_eq!(out.status.code(), Some(0), "{text} {way}: {}", stderr(&out));
            let out = run(
                &dir,
                &["export", "g.eg", "--out", "again.json", "--overwrite"],
            );
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let rows = fs::read(dir.join("again.json")).unwrap();
            let rows: Vec<Value> = serde_json::from_slice(&rows).unwrap();
            let found = rows.iter().map(|row| (&row["source"], &row["target"]));
            let found = sorted(found, way.contains("--directed"));
            let found: Vec<_> = found.iter().map(|ends| ends.join(">")).collect();
            assert_eq!(found.join("/"), edges, "{text} {way}");
        }
    }
}

/// Where the marks of a title are none of its table, a refusal offers the table below it, and no
/// mark of the title alone: each way that is offered reads the file.
#[test]
fn a_title_with_a_mark_of_its_own_is_passed_over_by_the_option_that_is_offered() {
    let bank = "Mittente;Destinatario;Importo;Causale\nanna;bruno;1,50;a\nbruno;carla;2,00;b, c\n\
                carla;dan;3,00;d\n";
    let names = "Socio;Amico\nRossi, Anna;Bianchi, B\nBianchi, B;Verdi, C\n";
    let tags = "user,friend,tags\nanna,bruno,a;b\nbruno,carla,c;d\ncarla,dan,e;f\n";
    let [skip, by] = ["--skip-lines 1".to_owned(), quoted(";")];
    let edges = "anna bruno/bruno carla/carla dan";
    for (n, (text, way, edges)) in [
        (
            format!("Movimenti, dicembre 2026;;;\n{bank}"),
            skip.clone(),
            edges,
        ),
        (
            format!("Movimenti, dicembre 2026\n{bank}"),
            skip.clone(),
            edges,
        ),
        (
            format!("Soci, elenco\n{names}"),
            format!("{skip} --separator {by}"),
            "Bianchi, B Verdi, C/Rossi, Anna Bianchi, B",
        ),
        (format!("Report December\n{tags}"), skip.clone(), edges),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = dir("titles", &n.to_string());
        fs::write(dir.join("table.csv"), &text).unwrap();
        let args = ["ingest", "table.csv", "--out", "g.eg"];
        let out = run(&dir, &args);
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(3), "{text}: {said}");
        let ways: Vec<_> = (said.lines())
            .filter_map(|line| line.strip_prefix("    ")?.split_once("  "))
            .map(|(way, _)| way)
            .collect();
        // Nothing says what words over words are, so there is an option for each.
        let expected = match n {
            2 | 3 => ["yes", "no"]
                .map(|is| format!("{way} --header {is}"))
                .to_vec(),
            _ => vec![way],
        };
        assert_eq!(ways, expected, "{text}: {said}");
        let mut args = args.to_vec();
        args.extend(["--skip-lines", "1"]);
        if n == 2 {
            args.extend(["--separator", ";"]);
        }
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "{text}: {}", stderr(&out));
        let out = run(&dir, &["export", "g.eg", "--out", "again.json"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let rows: Vec<Value> =
            serde_json::from_slice(&fs::read(dir.join("again.json")).unwrap()).unwrap();
        let mut found: Vec<_> = (rows.iter())
            .map(|row| {
                let mut ends = ["source", "target"].map(|end| row[end].as_str().unwrap());
                if n != 2 {
                    ends.sort_unstable();
                }
                ends.join(" ")
            })
            .collect();
        found.sort();
        assert_eq!(found.join("/"), edges, "{text}");
    }
}

/// A line that names the columns is never offered to be passed over with the next line as what
/// follows it, where each row has a field more than it; and a title of one column over a header
/// with years is.
#[test]
fn the_names_of_the_columns_are_not_passed_over_as_a_title() {
    let rows = "--skip-lines 1 --header no --source 2 --target 3";
    let last = "--skip-lines 1 --header no --source 1 --target 2";
    let directed = format!("{last} --directed");
    let name = "give the places of the two columns of an edge with --source and --target";
    let [yes, no] = ["yes", "no"].map(|header| format!("--skip-lines 1 --header {header}"));
    for (n, (text, expected)) in [
        ("from to\n1 2 0.5\n2 3 0.7\n", vec![&*directed, name]),
        (
            "who whom\nx anna bruno\ny bruno carla\n",
            vec![rows, last, name],
        ),
        (
            "who\twhom\nRome\tanna\tbruno\nRome\tbruno\tcarla\n",
            vec![last, name],
        ),
        (
            "Vendite 2026\nda;a;2025;2026\nanna;bruno;1;2\nbruno;carla;3;4\n",
            vec![&*yes, &*no],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = dir("names", &n.to_string());
        fs::write(dir.join("table.csv"), text).unwrap();
        let out = run(&dir, &["ingest", "table.csv", "--json"]);
        assert_eq!(out.status.code(), Some(3), "{text}");
        let document = document(&out);
        let ways = document["ways_forward"].as_array().unwrap();
        let ways: Vec<_> = (ways.iter())
            .map(|way| way["command"].as_str().or(way["text"].as_str()).unwrap())
            .collect();
        assert_eq!(ways, expected, "{text}: {document}");
    }
}
