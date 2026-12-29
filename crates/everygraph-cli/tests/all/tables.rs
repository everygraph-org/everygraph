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
/// a refusal names, it is the graph that a person reads in it. No other graph is ever made.
#[test]
fn a_table_as_a_program_saves_it_gives_its_graph_or_the_option_that_reads_it() {
    for (n, table) in TABLES.iter().enumerate() {
        let Table { name, asked, .. } = table;
        let dir = dir("tables", &n.to_string());
        fs::write(dir.join("table.csv"), table.text).unwrap();
        let mut args = [&["ingest", "table.csv", "--out", "g.eg"], *asked].concat();
        for way in table.ways {
            let out = run(&dir, &args);
            let said = stderr(&out);
            let way_said: Vec<String> = way.iter().map(|word| quoted(word)).collect();
            assert_eq!(out.status.code(), Some(3), "{name}: {args:?}: {said}");
            assert!(
                said.contains(&format!("    {}", way_said.join(" "))),
                "{name}: {said}"
            );
            assert!(!dir.join("g.eg").exists(), "{name}");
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
