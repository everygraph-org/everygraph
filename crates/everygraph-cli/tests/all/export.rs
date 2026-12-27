// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an export holds, and what it says that it does not hold (`docs/api-sketch.md`
//! § 5.1): the file, read again, is the same graph.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::support::{dir, document, run, stderr};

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
