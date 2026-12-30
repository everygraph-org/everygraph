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
/// a refusal names, it is the graph that a person reads in it. Where the only way is no option,
/// the refusal has it alone. No other graph is ever made.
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
                assert_eq!(ways, [format!("    {}", way[0])], "{name}");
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
        assert_eq!(ways, [way], "{text}: {said}");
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
    let name = "name the two columns of an edge with --source and --target";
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
