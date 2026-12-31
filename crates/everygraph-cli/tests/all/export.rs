// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an export holds, and what it says that it does not hold (`docs/api-sketch.md`
//! § 5.1): the file, read again, is the same graph.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::support::{dir, document, quoted, run, schema, stderr, stdout};

/// Runs `args`, which succeed, and returns what they printed as a document.
fn ok(dir: &Path, args: &[&str]) -> serde_json::Value {
    let out = run(dir, &[args, &["--json"]].concat());
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    document(&out)
}

/// A text with a pair that repeats, two opposite arcs, a loop, and a hub.
fn edges() -> String {
    let mut text = "1,2\n1,2\n1,2\n2,1\n1,3\n3,4\n4,4\n4,4\n".to_owned();
    for i in 0..300 {
        let _ = writeln!(text, "9,{}\n{},9", 10 + i, 10 + i / 7);
    }
    text
}

/// The scores of `graph`, byte for byte.
fn pagerank(dir: &Path, graph: &str) -> String {
    let out = format!("pagerank-{graph}.csv");
    ok(dir, &["run", "pagerank", graph, "--out", &out]);
    fs::read_to_string(dir.join(out)).unwrap()
}

/// The identity of the graph in `graph`, as the record of the result kept on it has it.
fn identity(dir: &Path, graph: &str) -> serde_json::Value {
    let info = ok(dir, &["info", graph]);
    let identity = info["results"][0]["parameters"]["graph"].clone();
    assert!(identity.is_string(), "{info}");
    identity
}

/// The command that the last line of an export names is the shortest whose graph is the
/// exported one: the same identity, and the same calculation that counts the rows of a
/// pair. A directed graph without loops needs no option, and has no line.
#[test]
fn an_export_names_the_command_that_reads_it_as_the_same_graph() {
    let digits = "1,2\n1,2\n1,2\n2,1\n1,3\n3,4\n";
    let no_loops: String = edges().replace("4,4\n", "");
    // Text whose first rows are integers: the export writes the smallest node first.
    let late: String = (0..20_000)
        .map(|i| format!("{i},{}\n", i + 1))
        .collect::<String>()
        + "x,y\n";
    let cases = [
        (edges(), "--directed --self-loops keep", "--self-loops keep"),
        (
            edges(),
            "--undirected --self-loops keep",
            "--undirected --self-loops keep",
        ),
        (
            no_loops.clone(),
            "--undirected --self-loops keep",
            "--undirected",
        ),
        (no_loops, "--directed --self-loops keep", ""),
        (digits.to_owned(), "--directed", ""),
        (digits.to_owned(), "--undirected", "--undirected"),
        (digits.to_owned(), "--directed --ids string", "--ids string"),
        (
            digits.to_owned(),
            "--undirected --ids string",
            "--undirected --ids string",
        ),
        ("a,b\nb,c\n".to_owned(), "--directed", ""),
        ("1,-2\n2,3\n".to_owned(), "--directed", ""),
        // Names that a reader takes for one without their quotes.
        (
            "\" x\",x\nx,\"x \"\n\"a\rb\",#c\n".to_owned(),
            "--directed",
            "",
        ),
        (late, "--directed --ids string", "--ids string"),
    ];
    for (i, (text, asked, options)) in cases.iter().enumerate() {
        let dir = dir("export-next", &i.to_string());
        fs::write(dir.join("in.csv"), text).unwrap();
        let ingest = ["ingest", "in.csv", "--out", "g.eg"].into_iter();
        ok(&dir, &ingest.chain(asked.split(' ')).collect::<Vec<_>>());
        let out = run(&dir, &["export", "g.eg", "--out", "again.csv"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let said = stderr(&out);
        let next = said.lines().find_map(|l| l.strip_prefix("  next: "));
        let command = format!("everygraph ingest again.csv {options}");
        assert_eq!(
            next,
            (!options.is_empty()).then_some(&*command),
            "{asked}: {said}"
        );
        // The summary of an ingest without options says why it has a direction.
        let plan = run(&dir, &["ingest", "again.csv", "--dry-run"]);
        let edges = "  edges     directed (from the column names; ";
        assert!(stdout(&plan).contains(edges), "{}", stdout(&plan));
        let command = next.unwrap_or("everygraph ingest again.csv");
        ok(&dir, &command.split(' ').skip(1).collect::<Vec<_>>());
        assert_eq!(
            pagerank(&dir, "g.eg"),
            pagerank(&dir, "again.eg"),
            "{asked}"
        );
        assert_eq!(
            identity(&dir, "g.eg"),
            identity(&dir, "again.eg"),
            "{asked}"
        );
        // The types of Parquet say how the identifiers are read.
        let out = run(&dir, &["export", "g.eg", "--out", "typed.parquet"]);
        let said = stderr(&out);
        let next = said.lines().find_map(|l| l.strip_prefix("  next: "));
        let asked = options.split("--ids").next().unwrap().trim_end();
        let command = format!("everygraph ingest typed.parquet {asked}");
        assert_eq!(next, (!asked.is_empty()).then_some(&*command), "{said}");
        let command = next.unwrap_or("everygraph ingest typed.parquet");
        let args = [command, "--out typed.eg"].join(" ");
        ok(&dir, &args.split(' ').skip(1).collect::<Vec<_>>());
        let ranks = fs::read_to_string(dir.join("pagerank-g.eg.csv")).unwrap();
        assert_eq!(ranks, pagerank(&dir, "typed.eg"), "{asked}");
        assert_eq!(identity(&dir, "g.eg"), identity(&dir, "typed.eg"));
        // No line for a file that an ingest refuses.
        for name in ["e.arrow", "e.json"] {
            let out = run(&dir, &["export", "g.eg", "--out", name]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            assert!(!stderr(&out).contains("next:"), "{}", stderr(&out));
            assert_ne!(
                run(&dir, &["ingest", name, "--out", "e.eg"]).status.code(),
                Some(0)
            );
        }
    }
}

/// Ingest, export and ingest again: the same edges, and the same bits of a calculation that
/// counts the rows of a pair, for a directed and an undirected graph that keeps its loops.
#[test]
fn an_export_read_again_is_the_same_graph() {
    for direction in ["--directed", "--undirected"] {
        let dir = dir("export", &direction[2..]);
        fs::write(dir.join("in.csv"), edges()).unwrap();
        let read = |input: &str, out: &str| {
            let keep = [direction, "--self-loops", "keep"];
            ok(
                &dir,
                &[&["ingest", input, "--out", out], &keep[..]].concat(),
            )
        };
        let first = read("in.csv", "g.eg");
        assert_eq!(first["counts"]["edges"], 608, "{first}");
        let exported = ok(&dir, &["export", "g.eg", "--out", "out.csv"]);
        assert_eq!(exported["counts"]["rows"], 608, "{exported}");
        let again = read("out.csv", "again.eg");
        assert_eq!(first["counts"]["nodes"], again["counts"]["nodes"]);
        assert_eq!(first["counts"]["edges"], again["counts"]["edges"]);
        for operation in ["pagerank", "communities", "degrees"] {
            let of = |graph: &str| {
                let out = format!("{operation}-{graph}.csv");
                ok(&dir, &["run", operation, graph, "--out", &out]);
                fs::read_to_string(dir.join(out)).unwrap()
            };
            assert_eq!(of("g.eg"), of("again.eg"), "{operation} {direction}");
        }
        // Without its repeated rows it is another graph, on purpose.
        let args = ["export", "g.eg", "--out", "t.csv", "--topology-only"];
        let pairs = ok(&dir, &args)["counts"]["rows"].as_u64().unwrap();
        assert!(pairs < 608, "{pairs}");
        ok(&dir, &["verify", "again.eg", "--deep"]);
    }
}

/// Names that are not UTF-8 fit no table, and two of them could be written as one: the
/// export is refused before it writes anything.
#[test]
fn an_export_of_names_that_are_not_utf_8_is_refused() {
    let dir = dir("export", "not-utf-8");
    fs::write(dir.join("in.csv"), b"a,b\n\xe9a,\xe8a\n\xe9a,b\n").unwrap();
    ok(&dir, &["ingest", "in.csv", "--out", "g.eg"]);
    for name in ["e.csv", "e.json", "e.arrow", "e.parquet"] {
        let out = run(&dir, &["export", "g.eg", "--out", name]);
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        let said = stderr(&out);
        assert!(
            said.starts_with(
                "error: A table cannot hold the names of g.eg.\n\n  2 nodes have a name that is \
                 not UTF-8, the first \\xe9a. A table holds text in\n  UTF-8, and two such names \
                 could become one.\n"
            ),
            "{said}"
        );
        let convert = if cfg!(windows) {
            "convert in.csv to UTF-8, then read it again"
        } else {
            "iconv -f CP1252 -t UTF-8 in.csv > NEW"
        };
        assert!(said.contains(convert), "{said}");
        assert!(said.ends_with("Nothing was changed.\n"), "{said}");
        assert!(!dir.join(name).exists());
    }
}

/// An export says what of the graph is not in the file, in the text and in its document: the
/// declared columns, the nodes whose only row was a loop, and the rows of a pair that is
/// written once. A node that is only a target is in the file.
#[test]
fn an_export_says_what_is_not_in_the_file() {
    let text = "from,to,amount,when\na,b,1,10\na,b,2,11\na,b,3,12\nb,a,1,13\nc,c,1,14\nd,d,1,15\nb,e,1,16\n";
    let columns = ["--weight", "amount", "--time", "when"];
    // The options of the ingest and of the export, and the rows written and left out.
    let cases: [(&[&str], &[&str], u64, u64); 6] = [
        (&["--directed"], &[], 5, 0),
        (&["--directed"], &["--topology-only"], 3, 2),
        (&["--directed", "--duplicates", "sum"], &[], 3, 2),
        (
            &["--directed", "--duplicates", "sum"],
            &["--topology-only"],
            3,
            2,
        ),
        (&["--undirected"], &["--topology-only"], 2, 3),
        (&["--undirected", "--duplicates", "sum"], &[], 2, 3),
    ];
    for (i, (ingest, export, written, repeated)) in cases.into_iter().enumerate() {
        let dir = dir("export", &format!("left-out-{i}"));
        fs::write(dir.join("in.csv"), text).unwrap();
        let read = ["ingest", "in.csv", "--out", "g.eg"];
        ok(&dir, &[&read[..], &columns, ingest].concat());
        let args = [&["export", "g.eg", "--out", "e.csv", "--overwrite"], export].concat();
        let made = ok(&dir, &args);
        schema::check("file", &made).unwrap();
        assert_eq!(made["counts"]["rows"], written, "{made}");
        assert_eq!(made["dropped"], serde_json::json!({}));
        assert_eq!(
            made["left_out"],
            serde_json::json!({"columns": ["amount", "when"], "nodes": 2, "rows": repeated}),
            "{ingest:?} {export:?}"
        );
        let rows = if repeated > 0 {
            format!(" | {repeated} repeated rows")
        } else {
            String::new()
        };
        let line = format!("  left out: columns amount, when | 2 nodes without an edge{rows}\n");
        let said = stderr(&run(&dir, &args));
        assert!(said.contains(&line), "{said}");
    }
    // One of each, and nothing.
    let dir = dir("export", "left-out-one");
    fs::write(dir.join("one.csv"), "from,to,w\na,b,1\na,b,2\nc,c,3\n").unwrap();
    ok(&dir, &["ingest", "one.csv", "--weight", "w"]);
    let one = run(
        &dir,
        &["export", "one.eg", "--out", "e.csv", "--topology-only"],
    );
    let line = "  left out: column w | 1 node without an edge | 1 repeated row\n";
    assert!(stderr(&one).contains(line), "{}", stderr(&one));
    fs::write(dir.join("all.csv"), "from,to\na,b\na,b\nb,c\n").unwrap();
    ok(&dir, &["ingest", "all.csv"]);
    let all = ["export", "all.eg", "--out", "a.csv", "--overwrite"];
    let none = serde_json::json!({"columns": [], "nodes": 0, "rows": 0});
    assert_eq!(ok(&dir, &all)["left_out"], none);
    let said = stderr(&run(&dir, &all));
    assert!(!said.contains("left out"), "{said}");
}

/// A text with a NUL byte is read as no text, so an export to CSV of a name with one, which
/// the first rows of its input did not show, is refused before it writes. A format that holds
/// the name is its way, and works.
#[test]
fn an_export_to_csv_of_a_name_with_a_nul_byte_is_refused() {
    // Not `nul`, which Windows keeps for a device.
    let dir = dir("export", "nul-byte");
    let mut text: String = (0..20_000).map(|i| format!("n{i} n{}\n", i + 1)).collect();
    text.push_str("n0 a\0b\n");
    fs::write(dir.join("in.txt"), text).unwrap();
    ok(&dir, &["ingest", "in.txt", "--out", "g.eg"]);
    let out = run(&dir, &["export", "g.eg", "--out", "e.csv"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let words = "error: A CSV file cannot hold the names of g.eg.\n\n  1 node has a name with a NUL byte, \
                 the first a\\x00b. A file with such a byte\n  is not read as text.\n\n  Ways \
                 forward:\n    --out FILE.parquet      a format that holds such a name\n\n\
                 Nothing was changed.\n";
    assert_eq!(stderr(&out), words);
    assert!(!dir.join("e.csv").exists());
    ok(&dir, &["export", "g.eg", "--out", "e.parquet"]);
}

/// The command that an export names never writes over a file, first of all not over the graph
/// that was exported, which may hold a weight that the text does not: it has a free name for
/// its own graph, and runs as it is.
#[test]
fn the_command_that_reads_an_export_again_has_a_free_output() {
    let dir = dir("export", "free");
    fs::write(dir.join("my g.csv"), "from,to,w\na,b,1\nb,c,2\n").unwrap();
    ok(&dir, &["ingest", "my g.csv", "--weight", "w"]);
    let graph = fs::read(dir.join("my g.eg")).unwrap();
    for free in ["my g-2.eg", "my g-3.eg"] {
        let out = run(
            &dir,
            &["export", "my g.eg", "--out", "my g.csv", "--overwrite"],
        );
        let next = format!(
            "  next: everygraph ingest {} --out {}\n",
            quoted("my g.csv"),
            quoted(free)
        );
        assert!(stderr(&out).ends_with(&next), "{}", stderr(&out));
        let read = ok(&dir, &["ingest", "my g.csv", "--out", free]);
        assert_eq!(read["counts"]["edges"], 2);
        assert_eq!(fs::read(dir.join("my g.eg")).unwrap(), graph);
    }
}
