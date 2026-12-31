// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph query`: the questions about nodes, their golden transcripts, the nodes that come
//! from a file or a pipe, and what an answer that is cut short says.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::commands::golden;
use super::support::{dir, document, in_terminal, run, run_reading, schema, stderr, stdout};

/// The payments between five people, with an amount and a day: directed, 10 edges.
const PAYMENTS: &str = "from,to,amount,day
anna,bruno,50,2024-03-01
anna,bruno,30,2024-03-04
anna,bruno,40,2024-03-09
anna,carla,40,2024-03-02
anna,dora,10,2024-03-05
anna,dora,5,2024-03-07
carla,anna,10,2024-03-06
bruno,carla,60,2024-03-03
dora,carla,5,2024-03-08
elio,dora,25,2024-03-10
";

/// A directory with `pay.eg`, the graph of [`PAYMENTS`]; `ratings.eg`, of two types of node; and
/// files of nodes.
fn graphs(name: &str) -> PathBuf {
    let dir = dir("queries", name);
    std::fs::write(dir.join("pay.csv"), PAYMENTS).unwrap();
    std::fs::write(dir.join("ratings.csv"), "user,film\n1,1\n1,2\n3,1\n3,1\n").unwrap();
    std::fs::write(dir.join("a.txt"), "anna\nelio\n").unwrap();
    std::fs::write(dir.join("b.txt"), "carla\ndora\n").unwrap();
    for read in [
        ["pay.csv", "--weight=amount", "--time=day"],
        ["ratings.csv", "--node-types=user,film", "--directed"],
    ] {
        let read = [&["ingest"][..], &read].concat();
        let out = run(&dir, &read);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
    dir
}

/// The rows that a call of `query` pipes, its header first, with the cells of each.
fn piped(dir: &Path, args: &[&str]) -> Vec<Vec<String>> {
    let out = run(dir, &[&["query"][..], args].concat());
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    let cells = |line: &str| line.split('\t').map(str::to_owned).collect();
    stdout(&out).lines().map(cells).collect()
}

/// The document of a call of `query`, of its schema.
fn answered(dir: &Path, args: &[&str]) -> Value {
    let out = run(dir, &[&["query"][..], args, &["--json"]].concat());
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    let doc = document(&out);
    schema::check("result", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
    doc
}

#[test]
#[expect(clippy::print_stderr, reason = "a test says what it could not check")]
fn golden_queries() {
    let dir = graphs("golden");
    let asked: &[&[&str]] = &[
        &["neighbors", "pay.eg", "anna"],
        &["neighbors", "pay.eg", "anna", "--direction", "both"],
        &["neighbors", "pay.eg", "elio", "--direction", "in"],
        &["neighbors", "pay.eg", "zoe", "dora"],
        &["neighbors", "pay.eg", "zoe"],
        &["neighbors", "pay.eg", "--nodes-from", "b.txt"],
        &["neighbors", "pay.eg", "anna", "--limit", "2"],
        &["neighbors", "pay.eg", "anna", "--by", "last", "--top", "2"],
        &["khop", "pay.eg", "anna", "--k", "2"],
        &["khop", "pay.eg", "anna", "--k", "2", "--limit", "3"],
        &["khop", "pay.eg", "anna"],
        &["has-edge", "pay.eg", "anna", "bruno"],
        &["has-edge", "pay.eg", "bruno", "anna"],
        &["has_edge", "pay.eg", "bruno", "anna"],
        &["common-neighbors", "pay.eg", "anna", "bruno"],
        &["edges-between", "pay.eg", "anna", "carla"],
        &[
            "edges-between",
            "pay.eg",
            "--nodes-from",
            "a.txt",
            "--nodes-from",
            "b.txt",
        ],
        &["edges-between", "pay.eg", "anna"],
        &["neighbors", "ratings.eg", "film:1"],
        &["edges-between", "ratings.eg", "user:1", "film:2"],
        &["has-edge", "ratings.eg", "1", "2"],
    ];
    let intro = "# Golden transcripts of `everygraph query`\n\nWritten by `tests/all/queries.rs` \
                 (`EVERYGRAPH_BLESS=1` writes them again); checked by\n\
                 `docs/tools/check_transcripts.py`.\n";
    let mut md = format!("{intro}Piped: standard output, then standard error.\n");
    let mut answered = Vec::new();
    for args in asked {
        let args = [&["query"][..], args].concat();
        let out = run(&dir, &args);
        let said = format!("{}{}", stdout(&out), stderr(&out));
        let status = out.status.code().unwrap();
        let line = args.join(" ");
        if status == 0 {
            answered.push(args);
        }
        md.push_str(&format!(
            "\n```console\n$ everygraph {line}\n{said}$ echo $?\n{status}\n```\n"
        ));
    }
    golden("query-piped.md", &md);

    let env = [("LANG", "C.UTF-8"), ("TERM", "dumb")];
    if in_terminal(&dir, &answered[0], &env).is_none() {
        eprintln!("no `script` here: the terminal transcripts were not checked");
        return;
    }
    let mut md =
        format!("{intro}Those with an answer, on a terminal under `TERM=dumb`: no colour.\n");
    for args in answered {
        let shown = in_terminal(&dir, &args, &env).unwrap().replace('\r', "");
        let line = args.join(" ");
        md.push_str(&format!("\n```console\n$ everygraph {line}\n{shown}```\n"));
    }
    golden("query-terminal.md", &md);
}

/// A node of a file is asked as the one that is typed, and what `run` or `query` pipes names the
/// nodes of the next question.
#[test]
fn the_nodes_of_a_question_come_from_a_file_or_a_pipe() {
    let dir = graphs("nodes-from");
    let typed = piped(&dir, &["neighbors", "pay.eg", "carla", "dora"]);
    assert_eq!(typed.len(), 3, "{typed:?}");
    let from = |file: &str| piped(&dir, &["neighbors", "pay.eg", "--nodes-from", file]);
    assert_eq!(from("b.txt"), typed);
    std::fs::write(dir.join("table.csv"), "x,node\n1,carla\n2,dora\n").unwrap();
    assert_eq!(from("table.csv"), typed);
    // A node typed for one set, and a file for the other.
    let between = |a: &[&str]| piped(&dir, &[&["edges-between", "pay.eg"][..], a].concat());
    assert_eq!(
        between(&["anna", "--nodes-from", "b.txt"]),
        between(&["--nodes-from", "b.txt", "anna"])
    );
    // One node of a file is a set: the column `node` does not depend on what the file has.
    std::fs::write(dir.join("one.txt"), "carla\n").unwrap();
    assert_eq!(from("one.txt")[0][0], "node");
    let near = run(&dir, &["query", "khop", "pay.eg", "carla", "--k", "1"]);
    let ask = ["query", "neighbors", "pay.eg", "--nodes-from", "-"];
    let out = run_reading(&dir, &ask, stdout(&near).as_bytes());
    let asked = run(&dir, &["query", "neighbors", "pay.eg", "carla", "anna"]);
    assert_eq!(stdout(&out), stdout(&asked), "{}", stderr(&out));
    // The nodes of one typed set and of a file do not go together, and a question needs one.
    for wrong in [
        &["neighbors", "pay.eg", "anna", "--nodes-from", "one.txt"][..],
        &["neighbors", "pay.eg"],
        &[
            "edges-between",
            "pay.eg",
            "anna",
            "dora",
            "--nodes-from",
            "one.txt",
        ],
        &["khop", "pay.eg", "--k", "1", "--nodes-from", "one.txt"],
    ] {
        let out = run(&dir, &[&["query"][..], wrong].concat());
        assert_eq!(out.status.code(), Some(2), "{wrong:?}: {}", stderr(&out));
    }
}

/// A name that is not UTF-8 is one name in what a pipe gets, and the node of it in the next question:
/// each node asked from there has its own neighbour, also beside a name with the same letters. A
/// terminal and a message tell the two apart too, and a terminal gets no control character of a name.
#[test]
fn a_name_that_is_not_utf_8_is_its_own_node_in_a_pipe() {
    let dir = dir("queries", "not-utf-8");
    let names: [(&[u8], &str); 5] = [
        (b"al\xff", r"al\xff"),
        (b"al\xfe", r"al\xfe"),
        (br"al\xff", r"al\\xff"),
        ("ré\t\u{e9}\u{e8}".as_bytes(), "ré\\t\u{e9}\u{e8}"),
        (b"\"\x1b[31m\xc3 \"", "\"\u{1b}[31m\\xc3 \""),
    ];
    let mut text = b"from,to\n".to_vec();
    for (i, (name, _)) in names.iter().enumerate() {
        text.extend([name, format!(",{i}\n").as_bytes()].concat());
    }
    std::fs::write(dir.join("n.csv"), text).unwrap();
    let made = run(&dir, &["ingest", "n.csv"]);
    assert!(made.status.success(), "{}", stderr(&made));
    let table = run(&dir, &["run", "degrees", "n.eg"]);
    let table = String::from_utf8(table.stdout).unwrap();
    let (header, rows) = table.split_once('\n').unwrap();
    for (i, (_, written)) in names.iter().enumerate() {
        let is_of = |row: &&str| row.split('\t').next() == Some(written);
        let row = rows.lines().find(is_of);
        let row = row.unwrap_or_else(|| panic!("{written} is not in {rows}"));
        std::fs::write(dir.join("one.tsv"), format!("{header}\n{row}\n")).unwrap();
        let asked = piped(&dir, &["neighbors", "n.eg", "--nodes-from", "one.tsv"]);
        let i = i.to_string();
        assert_eq!(asked[1..], [[*written, &i, "1"]], "{written}");
    }
    // The name that may be either: a graph that has both, and one that has the bytes alone.
    let edges = b"from,to\nal\xff,bob\n";
    std::fs::write(dir.join("one.csv"), edges).unwrap();
    assert!(run(&dir, &["ingest", "one.csv"]).status.success());
    std::fs::write(dir.join("list.txt"), "node\nal\\xff\n").unwrap();
    for (graph, said) in [
        (
            "n.eg",
            r"al\xff, on line 2 of list.txt, may be two nodes of n.eg: al\\xff and al\xff.",
        ),
        (
            "one.eg",
            r"it is al\\xff, and with its escapes turned back al\xff.",
        ),
    ] {
        let args = ["run", "pagerank", graph, "--personalize", "list.txt"];
        let words = stderr(&run(&dir, &args));
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(said), "{words}");
    }
    // The first column alone is a list, read as it is written; its refusal names what does work.
    let columns = |count: usize| -> String {
        let cut = |row: &str| row.split('\t').take(count).collect::<Vec<_>>().join("\t") + "\n";
        let two = table
            .lines()
            .filter(|row| !row.starts_with(['1', '"']))
            .take(4);
        two.map(cut).collect()
    };
    for (count, status) in [(1, 3), (2, 0)] {
        std::fs::write(dir.join("some.tsv"), columns(count)).unwrap();
        let args = ["run", "pagerank", "n.eg", "--personalize", "some.tsv"];
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(status), "{}", stderr(&out));
        let way = "keep two columns of a piped table (cut -f 1,2): its escapes are turned back";
        assert_eq!(stderr(&out).contains(way), status != 0, "{}", stderr(&out));
    }
    let Some(shown) = in_terminal(&dir, &["run", "degrees", "n.eg"], &[]) else {
        return;
    };
    for name in [r"al\xfe ", r"al\xff ", r"al\\xff "] {
        assert_eq!(shown.matches(name).count(), 1, "{name}: {shown}");
    }
    assert!(shown.contains(r"\u{1b}[31m\xc3"), "{shown}");
    assert!(!shown.contains("\u{1b}[31m"), "{shown}");
}

/// One rule for the rows that leave: the first ones are the highest of all the neighbours of a hub,
/// a limit leaves these too, and `--top` has as many as it asks for, printed or written.
#[test]
fn the_rows_of_a_hub_that_leave_are_its_highest_ones() {
    let dir = dir("queries", "hub");
    let most = 100_000_u32;
    let mut rows = "from,to,amount\n".to_owned();
    for i in 1..=most + 1 {
        rows.push_str(&format!("0,{i},{i}\n"));
    }
    std::fs::write(dir.join("hub.csv"), rows).unwrap();
    let read = ["ingest", "hub.csv", "--weight", "amount", "--directed"];
    assert_eq!(run(&dir, &read).status.code(), Some(0));
    // A document has the first ten with no word of it, as a terminal.
    let ten = answered(&dir, &["neighbors", "hub.eg", "0"]);
    let highest: Vec<u32> = (0..10).map(|i| most + 1 - i).collect();
    let nodes = |rows: &Value| -> Vec<u32> {
        let rows = rows.as_array().unwrap().iter();
        rows.map(|row| serde_json::from_value(row[0].clone()).unwrap())
            .collect()
    };
    assert_eq!(nodes(&ten["rows"]), highest);
    assert_eq!(
        (&ten["rows_total"], &ten["truncated"]),
        (&json!(most + 1), &Value::Null)
    );
    let top = answered(&dir, &["neighbors", "hub.eg", "0", "--top", "1"]);
    assert_eq!(top["rows"], json!([[most + 1, 1, f64::from(most + 1), 1]]));
    assert_eq!(
        (&top["rows_total"], &top["truncated"]),
        (&json!(most + 1), &Value::Null)
    );
    // A limit leaves the highest too, and the document says that there are more.
    let args = ["neighbors", "hub.eg", "0", "--top", "1", "--limit", "10"];
    let limited = answered(&dir, &args);
    assert_eq!(limited["rows"][0][0], most + 1);
    let cut = json!({"by": "limit", "limit": 10, "rows": 10, "where": null, "total": most + 1});
    assert_eq!(limited["truncated"], cut);
    // The document counts all the rows, and its command writes them.
    let whole = &top["whole"];
    assert_eq!(whole["rows"], most + 1);
    let command = whole["command"].as_str().unwrap();
    let written = "--limit 100001 --out neighbors.parquet";
    assert_eq!(
        command,
        format!("everygraph query neighbors hub.eg 0 {written}")
    );
    let words = command.replace("parquet", "csv");
    let words: Vec<&str> = words.split(' ').skip(1).collect();
    let out = run(&dir, &words);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let rows = std::fs::read_to_string(dir.join("neighbors.csv")).unwrap();
    assert_eq!(rows.lines().count(), 2 + usize::try_from(most).unwrap());
    // `--top` asks for more rows than the default limit, and gets them: ranked or in the order of
    // the search, in a pipe and in a document. A limit that is given cuts them, and says so.
    let above = (most + 1).to_string();
    let near = (most + 2).to_string();
    for (query, top) in [
        (&["neighbors", "hub.eg", "0"][..], &above),
        (&["khop", "hub.eg", "0", "--k", "1"], &near),
    ] {
        let args = [query, &["--top", top]].concat();
        let out = run(&dir, &[&["query"][..], &args].concat());
        assert_eq!(stdout(&out).lines().count().to_string(), {
            let rows: usize = top.parse().unwrap();
            (1 + rows).to_string()
        });
        assert_eq!(stderr(&out), "", "{args:?}");
        let all = answered(&dir, &args);
        assert_eq!(all["rows_returned"].to_string(), *top);
        assert_eq!(
            (&all["rows_total"], &all["whole"]["rows"], &all["truncated"]),
            (&all["rows_returned"], &all["rows_returned"], &Value::Null)
        );
        let args = [&args[..], &["--limit", "7"]].concat();
        let out = run(&dir, &[&["query"][..], &args].concat());
        assert_eq!(stdout(&out).lines().count(), 8);
        assert!(stderr(&out).contains("limit of 7"), "{}", stderr(&out));
        let cut = answered(&dir, &args);
        assert_eq!(cut["rows_returned"], 7);
        assert_eq!(cut["truncated"]["limit"], 7);
        assert_eq!(cut["whole"]["rows"], 7);
        let command = cut["whole"]["command"].as_str().unwrap();
        assert!(command.contains("--limit=7"), "{command}");
    }
    // `--top` above the default limit has its rows in a file too, with a document or without.
    let hub = ["query", "neighbors", "hub.eg", "0"];
    for (words, rows) in [
        (&["--top", &above][..], most + 1),
        (&["--top", &above, "--json"], most + 1),
        (&["--top", "3"], most),
        (&["--json"], most),
        (&["--limit", "7", "--top", "9"], 7),
    ] {
        let out = ["--out", "rows.csv", "--overwrite"];
        let ran = run(&dir, &[&hub[..], words, &out].concat());
        assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
        let written = std::fs::read_to_string(dir.join("rows.csv")).unwrap();
        let written: Vec<u32> = (written.lines().skip(1))
            .map(|row| row.split(',').next().unwrap().parse().unwrap())
            .collect();
        // The highest ones, in the order of the graph.
        assert!(written.is_sorted(), "{words:?}");
        assert_eq!(written.len(), rows as usize, "{words:?}");
        assert_eq!(written[0], most + 2 - rows, "{words:?}");
        assert_eq!(
            stderr(&ran).contains("cut short"),
            rows <= most,
            "{words:?}"
        );
        if words.contains(&"--json") {
            let shown: Value = serde_json::from_str(&stdout(&ran)).unwrap();
            assert_eq!(nodes(&shown["rows"])[..10], highest, "{words:?}");
        }
    }
    // A pipe has as many rows as the default limit: the highest, in the order of the graph or
    // ranked by a column.
    for (by, first, says) in [
        (&[][..], 2, "the highest by amount"),
        (&["--by", "edges"], 1, "the highest by edges"),
        (&["--by", "amount"], most + 1, "the highest by amount"),
    ] {
        let args = [&["query", "neighbors", "hub.eg", "0"][..], by].concat();
        let out = run(&dir, &args);
        let text = stdout(&out);
        assert_eq!(text.lines().count(), 1 + usize::try_from(most).unwrap());
        let row = text.lines().nth(1).unwrap();
        assert!(row.starts_with(&format!("{first}\t")), "{row}");
        let said = stderr(&out)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            said.contains("cut short: neighbors stopped at its limit of 100,000 rows"),
            "{said}"
        );
        assert!(
            said.contains(says) && said.contains("--limit 100001"),
            "{said}"
        );
    }
}

/// A question keeps nothing in the file, and takes none of the options of a whole-graph call.
#[test]
fn a_question_leaves_the_file_as_it_is() {
    let dir = graphs("no-trace");
    let before = std::fs::read(dir.join("pay.eg")).unwrap();
    for args in [
        &["neighbors", "pay.eg", "anna"][..],
        &["khop", "pay.eg", "anna", "--k", "2", "--out", "near.csv"],
    ] {
        let doc = answered(&dir, args);
        // The file that was written, where one was asked for.
        assert_ne!(doc["stored_in"], "pay.eg");
        assert_eq!(doc["cached"], false);
    }
    assert_eq!(std::fs::read(dir.join("pay.eg")).unwrap(), before);
    let near = std::fs::read_to_string(dir.join("near.csv")).unwrap();
    assert_eq!(near, "node,distance\nanna,0\nbruno,1\ncarla,1\ndora,1\n");
    for option in [
        "--dry-run",
        "--threads=2",
        "--no-keep",
        "--recompute",
        "--progress=plain",
    ] {
        let out = run(&dir, &["query", "neighbors", "pay.eg", "anna", option]);
        assert_eq!(out.status.code(), Some(2), "{option}: {}", stderr(&out));
    }
    let out = run(&dir, &["explain", "khop", "pay.eg", "anna"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    // The command of a question that `run` is asked by mistake.
    let out = run(&dir, &["run", "khop", "pay.eg", "anna"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("everygraph query khop"),
        "{}",
        stderr(&out)
    );
}

/// A budget with no room for the answer refuses it before any work.
#[test]
fn a_question_is_admitted_by_its_plan() {
    let dir = graphs("budget");
    let out = run(
        &dir,
        &[
            "query", "khop", "pay.eg", "anna", "--k", "2", "--memory", "1MB", "--json",
        ],
    );
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert_eq!(document(&out)["error"], "InsufficientBudget");
}
