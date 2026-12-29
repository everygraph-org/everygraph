// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `run`, `info`, `export` and `compact` as a user runs them: results checked against
//! an independent computation and under a relabelling of the input, stored in the
//! graph file and served from it, written to every format and read back, every JSON
//! document checked against its closed schema, exit statuses (`docs/ux-contract.md`
//! § 6.4), plain progress in a terminal (S-10), and the golden transcripts.

#![forbid(unsafe_code)]
#![allow(clippy::print_stderr, reason = "a test says what it could not check")]

use crate::support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use everygraph_core::MemorySource;
use everygraph_format::container::Container;
use serde_json::Value;
use support::{dir, document, quoted, run, run_with, schema, stderr, stdout};

/// An undirected graph: the triangle a b c with i hanging from c, the path d e f, and
/// h, whose only row is a loop (dropped, so h has no edge).
const EDGES: &str = "a b\nb c\nc a\nc i\nd e\ne f\nh h\n";

/// The same graph with its rows in another order and every name changed.
const RELABELLED: &str = "xf xe\nxh xh\nxi xc\nxe xd\nxa xc\nxc xb\nxb xa\n";

fn graph(group: &str, name: &str) -> std::path::PathBuf {
    let dir = dir(group, name);
    std::fs::write(dir.join("g.txt"), EDGES).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    dir
}

/// Every row of `run NAME g.eg` as `identifier → values`, from its result document.
fn rows(dir: &Path, args: &[&str]) -> BTreeMap<String, Vec<Value>> {
    let mut all = vec!["run"];
    all.extend_from_slice(args);
    all.push("--json");
    let out = run(dir, &all);
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    let doc = document(&out);
    schema::check("result", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
    doc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let r = r.as_array().unwrap();
            (r[0].as_str().unwrap().to_owned(), r[1..].to_vec())
        })
        .collect()
}

/// The component of each node of `graph`, as `--out` writes them: what is printed is a row
/// for each component.
fn components(dir: &Path, graph: &str) -> BTreeMap<String, Value> {
    let out = run(
        dir,
        &["run", "components", graph, "--out", "c.csv", "--overwrite"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = std::fs::read_to_string(dir.join("c.csv")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("node,component"));
    lines
        .map(|line| {
            let (node, component) = line.split_once(',').unwrap();
            (node.to_owned(), component.parse::<u64>().unwrap().into())
        })
        .collect()
}

fn first(rows: BTreeMap<String, Vec<Value>>) -> BTreeMap<String, Value> {
    rows.into_iter().map(|(k, v)| (k, v[0].clone())).collect()
}

/// `PageRank` by power iteration on the undirected `edges`, dangling rank spread
/// over `seeds`, where it restarts: the oracle of `run pagerank`.
fn pagerank(edges: &[(&str, &str)], nodes: &[&str], seeds: &[&str]) -> BTreeMap<String, f64> {
    let n = nodes.len() as f64;
    let restart = |v: &str| f64::from(u8::from(seeds.contains(&v))) / seeds.len() as f64;
    let mut adj: BTreeMap<&str, Vec<&str>> = nodes.iter().map(|&v| (v, Vec::new())).collect();
    for &(u, v) in edges {
        adj.get_mut(u).unwrap().push(v);
        adj.get_mut(v).unwrap().push(u);
    }
    let mut x: BTreeMap<&str, f64> = nodes.iter().map(|&v| (v, 1.0 / n)).collect();
    for _ in 0..1000 {
        let dangling: f64 = nodes
            .iter()
            .filter(|v| adj[*v].is_empty())
            .map(|v| x[v])
            .sum();
        let next: BTreeMap<&str, f64> = nodes
            .iter()
            .map(|&v| {
                let pulled: f64 = adj[v].iter().map(|u| x[u] / adj[u].len() as f64).sum();
                (
                    v,
                    0.15 * restart(v) + 0.85 * (pulled + dangling * restart(v)),
                )
            })
            .collect();
        x = next;
    }
    x.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

#[test]
fn whole_graph_results_equal_an_independent_computation() {
    let dir = graph("commands", "oracle");
    let component = components(&dir, "g.eg");
    // Numbered by decreasing size: {a b c i}, {d e f}, {h}.
    for (v, c) in [
        ("a", 0),
        ("b", 0),
        ("c", 0),
        ("i", 0),
        ("d", 1),
        ("e", 1),
        ("f", 1),
        ("h", 2),
    ] {
        assert_eq!(component[v], c, "{v}");
    }
    let out = document(&run(&dir, &["run", "components", "g.eg", "--json"]));
    assert_eq!(out["columns"], serde_json::json!(["component", "nodes"]));
    assert_eq!(out["rows"], serde_json::json!([[0, 4], [1, 3], [2, 1]]));
    assert_eq!(out["rows_total"], 3);
    let core = first(rows(&dir, &["kcore", "g.eg"]));
    for (v, k) in [
        ("a", 2),
        ("b", 2),
        ("c", 2),
        ("i", 1),
        ("d", 1),
        ("e", 1),
        ("f", 1),
        ("h", 0),
    ] {
        assert_eq!(core[v], k, "{v}");
    }
    let degree = first(rows(&dir, &["degrees", "g.eg"]));
    for (v, d) in [
        ("a", 2),
        ("b", 2),
        ("c", 3),
        ("i", 1),
        ("d", 1),
        ("e", 2),
        ("f", 1),
        ("h", 0),
    ] {
        assert_eq!(degree[v], d, "{v}");
    }
    let bfs = rows(&dir, &["bfs", "g.eg", "a"]);
    let expect = [
        ("a", Value::from(0), Value::Null),
        ("b", 1.into(), "a".into()),
        ("c", 1.into(), "a".into()),
        ("i", 2.into(), "c".into()),
        ("d", Value::Null, Value::Null),
        ("h", Value::Null, Value::Null),
    ];
    for (v, d, p) in expect {
        assert_eq!(bfs[v], [d, p], "{v}");
    }
    let edges = [
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
        ("c", "i"),
        ("d", "e"),
        ("e", "f"),
    ];
    let nodes = ["a", "b", "c", "d", "e", "f", "h", "i"];
    let oracle = pagerank(&edges, &nodes, &nodes);
    let got = first(rows(
        &dir,
        &["pagerank", "g.eg", "--tol", "0", "--max-iter", "1000"],
    ));
    for v in nodes {
        let x = got[v].as_f64().unwrap();
        assert!(
            (x - oracle[v]).abs() < 1e-12,
            "{v}: {x} against {}",
            oracle[v]
        );
    }
    let sum: f64 = got.values().map(|x| x.as_f64().unwrap()).sum();
    assert!((sum - 1.0).abs() < 1e-12);
}

/// D-16: on a directed file, which holds its in-lists, the operations that read them
/// run: `bfs` follows the edges the other way and both ways, `kcore` and the degrees
/// ignore direction, and `pagerank` pulls along the in-lists, its scores summing to 1.
#[test]
fn a_directed_file_runs_what_reads_its_in_lists() {
    let dir = graph("commands", "directed");
    std::fs::write(dir.join("d.txt"), EDGES).unwrap();
    let out = run(&dir, &["ingest", "d.txt", "--directed"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // The edges reversed: a ← b ← c ← a, i ← c, d ← e ← f.
    let into = first(rows(&dir, &["bfs", "d.eg", "a", "--direction", "in"]));
    for (v, d) in [("a", 0), ("c", 1), ("b", 2)] {
        assert_eq!(into[v], d, "{v}");
    }
    for v in ["i", "d", "e", "f", "h"] {
        assert!(into[v].is_null(), "{v}");
    }
    let both = first(rows(&dir, &["bfs", "d.eg", "i", "--direction", "both"]));
    let undirected = first(rows(&dir, &["bfs", "g.eg", "i"]));
    assert_eq!(both, undirected);
    assert_eq!(
        first(rows(&dir, &["kcore", "d.eg"])),
        first(rows(&dir, &["kcore", "g.eg"]))
    );
    let degrees = rows(&dir, &["degrees", "d.eg"]);
    let undirected = first(rows(&dir, &["degrees", "g.eg"]));
    for (v, row) in &degrees {
        let (inn, out, degree) = (&row[0], &row[1], &row[2]);
        assert_eq!(degree, &undirected[v], "{v}");
        assert_eq!(
            inn.as_u64().unwrap() + out.as_u64().unwrap(),
            undirected[v].as_u64().unwrap(),
            "{v}"
        );
    }
    let ranks = first(rows(&dir, &["pagerank", "d.eg"]));
    let sum: f64 = ranks.values().map(|x| x.as_f64().unwrap()).sum();
    assert!((sum - 1.0).abs() < 1e-9, "{sum}");
}

/// With no option a pair counts its edges (`docs/spec/graph-semantics.md` § 3, § 4.1): the
/// rows that `--duplicates sum` adds up, and on a directed graph the arcs of both
/// directions; `--no-weight` counts each pair once. The result says which. `a` of the first
/// graph, whose edge to `b` is there four times, has the rank 0.3808 of its rows kept one by
/// one; the ring with one arc back has the modularity 0.2245 = 4/7 - (6² + 4² + 4²)/14².
///
/// It fails when the default asks for pairs that weigh 1 on a file without events.
#[test]
fn a_pair_counts_its_edges_by_default_whatever_its_file_holds() {
    let dir = dir("commands", "edges-of-a-pair");
    std::fs::write(dir.join("rows.txt"), "a b\na b\na b\na b\nb c\n").unwrap();
    std::fs::write(dir.join("ring.txt"), "a b\nb c\nc d\nd e\ne f\nf a\nb a\n").unwrap();
    for (input, options) in [
        ("rows.txt", &["--duplicates", "sum", "--out", "sum.eg"][..]),
        ("rows.txt", &["--out", "events.eg"]),
        ("ring.txt", &["--directed"]),
    ] {
        let out = run(&dir, &[&["ingest", input], options].concat());
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
    let result = |args: &[&str]| {
        let out = run(&dir, &[&["run"], args, &["--json"]].concat());
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        document(&out)
    };
    let close = |got: &Value, want: f64| {
        let got = got.as_f64().unwrap();
        assert!((got - want).abs() < 5e-5, "{got} against {want}");
    };
    let summed = result(&["pagerank", "sum.eg"]);
    assert_eq!(summed["rows"][0][0], "a");
    close(&summed["rows"][0][1], 0.3808);
    assert_eq!(summed["rows"], result(&["pagerank", "events.eg"])["rows"]);
    let ring = result(&["communities", "ring.eg"]);
    close(&ring["summary"]["modularity"], 0.2245);
    for doc in [&summed, &ring] {
        assert_eq!(doc["meta"]["weight"], "edges");
    }
    let summed = result(&["pagerank", "sum.eg", "--no-weight"]);
    close(&summed["rows"][0][1], 0.2568);
    let ring = result(&["communities", "ring.eg", "--no-weight"]);
    close(&ring["summary"]["modularity"], 0.1667);
    for doc in [&summed, &ring] {
        assert_eq!(doc["meta"]["weight"], Value::Null);
    }
    // The default is no parameter that the user set.
    let plan = result(&["pagerank", "sum.eg", "--dry-run"]);
    assert_eq!(plan["given"], serde_json::json!([]));
}

#[test]
fn results_do_not_depend_on_the_order_or_the_names_of_the_input() {
    let dir = graph("commands", "relabel");
    std::fs::write(dir.join("r.txt"), RELABELLED).unwrap();
    let out = run(&dir, &["ingest", "r.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // Component numbers are by size; sizes are distinct here.
    let renamed = components(&dir, "r.eg");
    for (v, component) in components(&dir, "g.eg") {
        assert_eq!(component, renamed[&format!("x{v}")], "{v}");
    }
    for name in ["pagerank", "kcore", "degrees"] {
        let a = rows(&dir, &[name, "g.eg"]);
        let b = rows(&dir, &[name, "r.eg"]);
        for (v, values) in &a {
            let x = &b[&format!("x{v}")];
            // The first value: a rank follows it, which ties may order differently.
            match name {
                "pagerank" => {
                    let (p, q) = (values[0].as_f64().unwrap(), x[0].as_f64().unwrap());
                    assert!((p - q).abs() < 1e-12, "{name} {v}: {p} {q}");
                }
                _ => assert_eq!(values[0], x[0], "{name} {v}"),
            }
        }
    }
}

/// The help of `run` says of each operation whether its result is kept, and what a call does
/// is that: on an undirected and on a directed graph, its document says where the result is,
/// and the same call again is served from there or not. A result that nothing keeps leaves
/// whole by the command that its document names.
#[test]
fn the_help_says_which_results_are_kept() {
    let dir = graph("commands", "help-kept");
    let read = run(&dir, &["ingest", "g.txt", "--directed", "--out", "d.eg"]);
    assert_eq!(read.status.code(), Some(0), "{}", stderr(&read));
    let help = stdout(&run(&dir, &["run", "--help"]));
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentences: Vec<&str> = help.split(". ").collect();
    for listed in everygraph_engine::listing() {
        let name = listed.entry.name;
        let of = |s: &&&str| s.contains(" of ") && s.split([' ', ',']).any(|word| word == name);
        let said = sentences.iter().find(of);
        let said = *said.unwrap_or_else(|| panic!("the help says nothing of {name}: {help}"));
        for (graph, directed) in [("g.eg", false), ("d.eg", true)] {
            let kept = if said.contains("is kept of an undirected") {
                !directed
            } else {
                said.contains("is kept in GRAPH")
            };
            let node = listed.entry.params.iter().any(|p| p.default.is_none());
            let call: Vec<&str> = ["run", name, graph]
                .into_iter()
                .chain(node.then_some("a"))
                .chain(["--json"])
                .collect();
            let first = document(&run(&dir, &call));
            schema::check("result", &first).unwrap_or_else(|e| panic!("{e}: {first}"));
            let stored = if kept { graph.into() } else { Value::Null };
            assert_eq!(first["stored_in"], stored, "{call:?}: {said}");
            let again = document(&run(&dir, &call));
            assert_eq!(again["cached"], kept, "{call:?}: {said}");
            assert_eq!(first["whole"]["rows"], 8, "{first}");
            let whole = first["whole"]["command"].as_str().unwrap();
            let words: Vec<&str> = whole.split(' ').skip(1).chain(["--overwrite"]).collect();
            let out = run(&dir, &words);
            assert_eq!(out.status.code(), Some(0), "{whole}: {}", stderr(&out));
            assert!(dir.join(format!("{name}.parquet")).is_file(), "{whole}");
        }
    }
}

#[test]
fn a_result_is_kept_in_the_graph_file_and_served_from_it() {
    let dir = graph("commands", "cache");
    let out = run(&dir, &["run", "pagerank", "g.eg", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let computed = document(&out);
    schema::check("result", &computed).unwrap();
    assert_eq!(computed["cached"], false);
    assert_eq!(computed["stored_in"], "g.eg");
    assert_eq!(computed["meta"]["converged"], true);
    // The facts of the run that made it: its kernel's and the executor's.
    assert!(computed["meta"]["iterations"].as_u64().unwrap() > 0);
    let measured = &computed["meta"]["run"];
    assert!(measured["regime"].is_string(), "{measured}");
    assert!(measured["peak_memory_bytes"].as_u64().unwrap() > 0);
    assert!(measured["wall_ns"].as_u64().is_some());
    // The process's own peak, as its system counts it, beside the ledger's.
    let kind = if cfg!(windows) {
        "peak commit"
    } else {
        "peak resident"
    };
    assert_eq!(measured["process_peak_kind"], kind, "{measured}");
    assert!(measured["process_peak_bytes"].as_u64().unwrap() > 0);
    support::ran_on(measured);
    let out = run(&dir, &["run", "pagerank", "g.eg", "--json"]);
    let served = document(&out);
    schema::check("result", &served).unwrap();
    assert_eq!(served["cached"], true);
    assert_eq!(served["meta"]["cached"], true);
    assert_eq!(served["rows"], computed["rows"]);
    // Read back from the file, the meta is the same but for `cached`, and the peak of
    // the process that computed it and where it ran, which the file does not keep.
    let without_cached = |d: &Value| {
        let mut meta = d["meta"].clone();
        meta.as_object_mut().unwrap().remove("cached");
        let run = meta["run"].as_object_mut().unwrap();
        run.remove("process_peak_bytes");
        run.remove("process_peak_kind");
        run.remove("system");
        run.remove("kernel_start");
        meta
    };
    assert!(served["meta"]["run"]["process_peak_bytes"].is_null());
    assert!(served["meta"]["run"]["system"].is_null());
    assert_eq!(without_cached(&served), without_cached(&computed));
    let verified = run(&dir, &["verify", "g.eg", "--deep"]);
    assert_eq!(verified.status.code(), Some(0), "{}", stdout(&verified));
    assert!(
        stderr(&out).contains("  pagerank "),
        "a hit shows its phase as kept (G-3)"
    );
    assert!(
        stderr(&out).trim_end().ends_with("kept"),
        "{}",
        stderr(&out)
    );
    // Another parameter is another result; bfs is never kept (§ 2.8).
    let out = run(
        &dir,
        &["run", "pagerank", "g.eg", "--damping", "0.5", "--json"],
    );
    assert_eq!(document(&out)["cached"], false);
    let out = run(&dir, &["run", "bfs", "g.eg", "a", "--json"]);
    assert_eq!(document(&out)["stored_in"], Value::Null);

    let out = run(&dir, &["info", "g.eg", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let info = document(&out);
    schema::check("info", &info).unwrap_or_else(|e| panic!("{e}: {info}"));
    let results = info["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|r| r["operation"] == "pagerank" && r["stale"].is_null())
    );
    let dampings: BTreeSet<&str> = results
        .iter()
        .map(|r| r["parameters"]["damping"].as_str().unwrap())
        .collect();
    assert_eq!(dampings, BTreeSet::from(["0.5", "0.85"]));
    // The facts of each run, beside its key, and never in it.
    for r in results {
        assert!(r["facts"]["iterations"].as_u64().unwrap() > 0, "{r}");
        assert!(r["run"]["peak_memory_bytes"].as_u64().is_some(), "{r}");
        assert!(
            r["parameters"]
                .as_object()
                .unwrap()
                .keys()
                .all(|k| !k.starts_with("run."))
        );
    }
    assert_eq!(info["graph"]["nodes"], 8);
    assert_eq!(info["graph"]["edges"], 6);
    assert_eq!(info["graph"]["directed"], false);
    assert_eq!(info["graph"]["weight"], Value::Null);
    assert_eq!(info["build"]["dropped"]["self_loops"], 1);
    assert!(info["reclaimable_bytes"].as_u64().unwrap() > 0);
    let text = stdout(&run(&dir, &["info", "g.eg"]));
    assert!(!text.contains("columns"), "{text}");
    assert!(
        text.contains("  computed so far, dates in UTC\n    pagerank"),
        "{text}"
    );
    assert!(text.contains(" iterations"), "{text}");
}

/// A result whose record has a changed byte is damaged, not of an earlier graph: its record
/// does not say of which graph it is. The other result is served.
#[test]
fn a_result_whose_record_is_damaged_is_listed_as_damaged() {
    let dir = graph("commands", "damaged-record");
    for name in ["pagerank", "components"] {
        assert_eq!(run(&dir, &["run", name, "g.eg"]).status.code(), Some(0));
    }
    let mut bytes = std::fs::read(dir.join("g.eg")).unwrap();
    let record = {
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let mut entries = file.entries().iter();
        let of =
            |name: &str| name.starts_with("results/pagerank/") && name.ends_with(".provenance");
        entries.find(|e| of(&e.name)).unwrap().offset
    };
    bytes[usize::try_from(record).unwrap() + 40] ^= 1;
    std::fs::write(dir.join("g.eg"), &bytes).unwrap();
    let out = run(&dir, &["info", "g.eg", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let info = document(&out);
    schema::check("info", &info).unwrap_or_else(|e| panic!("{e}: {info}"));
    let results = info["results"].as_array().unwrap();
    let stale: BTreeMap<&str, &Value> = results
        .iter()
        .map(|r| (r["operation"].as_str().unwrap(), &r["stale"]))
        .collect();
    let damaged = Value::from("damaged");
    assert_eq!(
        stale,
        BTreeMap::from([("components", &Value::Null), ("pagerank", &damaged)])
    );
    let text = stdout(&run(&dir, &["info", "g.eg"]));
    let line = text.lines().find(|l| l.contains("    pagerank ")).unwrap();
    assert!(
        line.ends_with("damaged: everygraph verify says more"),
        "{text}"
    );
    assert!(!text.contains("stale"), "{text}");
}

#[test]
fn compact_reclaims_what_replaced_commits_left_and_keeps_every_result() {
    let dir = graph("commands", "compact");
    for name in ["pagerank", "components", "kcore"] {
        assert_eq!(run(&dir, &["run", name, "g.eg"]).status.code(), Some(0));
    }
    let info = |file: &str| document(&run(&dir, &["info", file, "--json"]));
    let before = info("g.eg");
    assert!(before["reclaimable_bytes"].as_u64().unwrap() > 0);
    let original = std::fs::read(dir.join("g.eg")).unwrap();

    // With --out, the file is not changed.
    let out = run(&dir, &["compact", "g.eg", "--out", "copy.eg", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    schema::check("file", &document(&out)).unwrap();
    assert_eq!(std::fs::read(dir.join("g.eg")).unwrap(), original);
    let out = run(&dir, &["compact", "g.eg", "--out", "copy.eg"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "an existing NEW needs --overwrite"
    );

    let out = run(&dir, &["compact", "g.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(!dir.join("g.eg.partial").exists());
    for file in ["g.eg", "copy.eg"] {
        let after = info(file);
        assert_eq!(after["reclaimable_bytes"], 0, "{file}");
        assert_eq!(after["results"], before["results"], "{file}");
        let out = run(&dir, &["verify", file, "--deep"]);
        assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    }
    let out = run(&dir, &["run", "kcore", "g.eg", "--json"]);
    assert_eq!(document(&out)["cached"], true);
}

/// The names of `listed` that keep a result of an undirected graph.
fn keeping() -> Vec<&'static str> {
    let listing = everygraph_engine::listing().into_iter();
    listing
        .filter(|l| l.kept[0])
        .map(|l| l.entry.name)
        .collect()
}

/// `compact --drop-results` writes the graph alone: no result, no byte of one, and every
/// operation on it gives what it gives on the file, computed. In place, the same.
#[test]
fn a_copy_without_results_is_the_graph_alone() {
    let dir = graph("commands", "drop-results");
    let answer = |name: &str, file: &str| {
        let mut call = vec!["run", name, file, "--json"];
        if keeping().contains(&name) {
            call.push("--no-keep");
        }
        if name == "bfs" {
            call.push("a");
        }
        let out = run(&dir, &call);
        assert_eq!(out.status.code(), Some(0), "{name}: {}", stderr(&out));
        let doc = document(&out);
        (doc["rows"].clone(), doc["summary"].clone())
    };
    for name in keeping() {
        assert_eq!(run(&dir, &["run", name, "g.eg"]).status.code(), Some(0));
    }
    let results = keeping().len();
    let original = std::fs::read(dir.join("g.eg")).unwrap();
    let out = run(
        &dir,
        &["compact", "g.eg", "--drop-results", "--out", "share.eg"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let said = format!("| the graph alone: {results} results left out |");
    assert!(stderr(&out).contains(&said), "{}", stderr(&out));
    assert_eq!(std::fs::read(dir.join("g.eg")).unwrap(), original);
    let in_place = ["compact", "g.eg", "--drop-results", "--json"];
    let doc = document(&run(&dir, &in_place));
    schema::check("file", &doc).unwrap();
    assert_eq!(doc["dropped"], serde_json::json!({"results": results}));

    std::fs::write(dir.join("with.eg"), &original).unwrap();
    let whole = Container::open(MemorySource::new(original.clone())).unwrap();
    for file in ["share.eg", "g.eg"] {
        let info = document(&run(&dir, &["info", file, "--json"]));
        assert_eq!(info["results"], serde_json::json!([]), "{file}");
        assert_eq!(info["reclaimable_bytes"], 0, "{file}");
        let deep = run(&dir, &["verify", file, "--deep"]);
        assert_eq!(deep.status.code(), Some(0), "{}", stdout(&deep));
        let copy = std::fs::read(dir.join(file)).unwrap();
        let mut left_out = 0;
        for e in (whole.entries().iter()).filter(|e| e.name.starts_with("results/")) {
            let at = usize::try_from(e.offset).unwrap();
            let bytes = &original[at..at + usize::try_from(e.len).unwrap()];
            // Fewer bytes, or zeros alone, can be any other section's.
            if bytes.len() >= 32 && bytes.iter().any(|&b| b != 0) {
                assert!(!copy.windows(bytes.len()).any(|w| w == bytes), "{}", e.name);
                left_out += 1;
            }
        }
        assert!(left_out >= results, "{left_out}");
        for operation in everygraph_engine::operations() {
            let name = operation.name;
            assert_eq!(answer(name, file), answer(name, "with.eg"), "{name} {file}");
        }
    }
}

/// `compact FILE --drop-results` that is killed while it writes leaves FILE as it was: the
/// copy takes its place only once it is whole.
#[test]
#[cfg(unix)]
fn a_stop_while_results_are_dropped_leaves_the_file_as_it_was() {
    let dir = dir("commands", "drop-stopped");
    let text: String = (0..100_000_u32)
        .map(|i| format!("{i} {}\n", i.wrapping_mul(7_919) % 100_000))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let ingest = ["ingest", "g.txt", "--undirected"];
    assert_eq!(run(&dir, &ingest).status.code(), Some(0));
    let kept = run(&dir, &["run", "pagerank", "g.eg"]);
    assert_eq!(kept.status.code(), Some(0));
    let (file, partial) = (dir.join("g.eg"), dir.join("g.eg.partial"));
    let original = std::fs::read(&file).unwrap();
    // The kill may come once the copy is in place: the file is then put back, and it is
    // tried again.
    let stopped = (0..50).any(|_| {
        let mut compact = spawn(&dir, &["compact", "g.eg", "--drop-results"]);
        while !partial.exists() && compact.try_wait().unwrap().is_none() {
            std::hint::spin_loop();
        }
        compact.kill().unwrap();
        compact.wait().unwrap();
        let stopped = partial.exists();
        if stopped {
            assert!(std::fs::read(&file).unwrap() == original);
        } else {
            std::fs::write(&file, &original).unwrap();
        }
        stopped
    });
    assert!(stopped, "no kill came before the end");
    let again = run(&dir, &["compact", "g.eg", "--drop-results"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert!(!partial.exists() && std::fs::read(&file).unwrap() != original);
}

/// `--no-keep` leaves the file as it is, byte for byte, and computes, whether the file holds
/// the result or not; its document says that nothing is kept, and nothing else does. On a
/// file that cannot be written it has nothing to warn of.
#[test]
fn a_call_that_keeps_nothing_leaves_the_file_as_it_is() {
    let dir = graph("commands", "no-keep");
    let path = dir.join("g.eg");
    assert!(keeping().len() >= 5);
    for name in keeping() {
        let mut computed = Vec::new();
        for holds in [false, true] {
            let before = std::fs::read(&path).unwrap();
            let out = run(&dir, &["run", name, "g.eg", "--no-keep", "--json"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            assert_eq!(stderr(&out), "", "{name}");
            let doc = document(&out);
            let kept = (&doc["cached"], &doc["stored_in"], &doc["meta"]["cached"]);
            assert_eq!(kept, (&false.into(), &Value::Null, &false.into()), "{name}");
            computed.push(doc["rows"].clone());
            let file = [
                "run",
                name,
                "g.eg",
                "--no-keep",
                "--out",
                "o.csv",
                "--overwrite",
            ];
            let out = run(&dir, &file);
            let said = stderr(&out);
            assert!(said.contains("o.csv") && !said.contains("kept"), "{said}");
            assert_eq!(std::fs::read(&path).unwrap(), before, "{name}, {holds}");
            if !holds {
                let kept = document(&run(&dir, &["run", name, "g.eg", "--json"]));
                assert_eq!(kept["stored_in"], "g.eg");
                assert_ne!(std::fs::read(&path).unwrap(), before);
            }
        }
        assert_eq!(computed[0], computed[1]);
    }
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let out = run(&dir, &["run", "kcore", "g.eg", "--no-keep"]);
    assert_eq!((out.status.code(), &*stderr(&out)), (Some(0), ""));
    // What keeps nothing anyway has no such option.
    let out = run(&dir, &["run", "bfs", "g.eg", "a", "--no-keep"]);
    assert_eq!(out.status.code(), Some(2));
}

/// `--recompute` computes a kept result and puts it in place of the one there is: the file
/// has one result still, of a new record and the same values.
#[test]
fn a_kept_result_is_computed_again_and_replaced() {
    let dir = graph("commands", "recompute");
    let call = ["run", "pagerank", "g.eg", "--recompute", "--json"];
    // The sections of the results, with where each is and its hash.
    let results = || {
        let bytes = std::fs::read(dir.join("g.eg")).unwrap();
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        let of = |e: &everygraph_format::container::Entry| (e.offset, e.hash);
        let results = file
            .entries()
            .iter()
            .filter(|e| e.name.starts_with("results/"));
        results
            .map(|e| (e.name.to_string(), of(e)))
            .collect::<BTreeMap<_, _>>()
    };
    let mut before: Option<BTreeMap<_, _>> = None;
    // Where the file has no result, it is a call as every other.
    for _ in 0..3 {
        let doc = document(&run(&dir, &call));
        assert_eq!(doc["cached"], false);
        assert_eq!(doc["stored_in"], "g.eg");
        let after = results();
        if let Some(before) = before {
            assert!(before.keys().eq(after.keys()));
            for (name, (offset, hash)) in &after {
                let (was_at, was) = &before[name];
                assert_ne!(offset, was_at, "{name}");
                let record = name.ends_with(".provenance");
                assert_eq!(hash == was, !record, "{name}");
            }
        }
        before = Some(after);
    }
    let served = document(&run(&dir, &["run", "pagerank", "g.eg", "--json"]));
    assert_eq!(served["cached"], true);
    let both = run(
        &dir,
        &["run", "pagerank", "g.eg", "--recompute", "--no-keep"],
    );
    assert_eq!(both.status.code(), Some(2));
}

#[test]
fn a_whole_result_is_written_in_every_format() {
    let dir = graph("commands", "formats");
    let expected = rows(&dir, &["bfs", "g.eg", "a"]);
    for name in ["bfs.csv", "bfs.json", "bfs.parquet", "bfs.arrow"] {
        let out = run(&dir, &["run", "bfs", "g.eg", "a", "--out", name]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert!(
            out.stdout.is_empty(),
            "with --out, the table goes to the file"
        );
        assert!(
            stderr(&out).starts_with(&format!("ok {name} | ")),
            "{}",
            stderr(&out)
        );
    }
    let csv = std::fs::read_to_string(dir.join("bfs.csv")).unwrap();
    let mut lines = csv.lines();
    assert_eq!(lines.next(), Some("node,distance,parent"));
    let from_csv: BTreeMap<String, Vec<Value>> = lines
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let cell = |s: &str| match s {
                "" => Value::Null,
                s => s
                    .parse::<u64>()
                    .map_or_else(|_| Value::from(s), Value::from),
            };
            (f[0].to_owned(), vec![cell(f[1]), cell(f[2])])
        })
        .collect();
    assert_eq!(from_csv, expected);
    let json: Value =
        serde_json::from_slice(&std::fs::read(dir.join("bfs.json")).unwrap()).unwrap();
    let from_json: BTreeMap<String, Vec<Value>> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["node"].as_str().unwrap().to_owned(),
                vec![r["distance"].clone(), r["parent"].clone()],
            )
        })
        .collect();
    assert_eq!(from_json, expected);
    for (name, batches) in [
        ("bfs.parquet", read_parquet(&dir.join("bfs.parquet"))),
        ("bfs.arrow", read_arrow(&dir.join("bfs.arrow"))),
    ] {
        assert_eq!(batches, expected, "{name}");
    }

    let out = run(&dir, &["run", "bfs", "g.eg", "a", "--out", "bfs.csv"]);
    assert_eq!(out.status.code(), Some(1));
    let out = run(
        &dir,
        &["run", "bfs", "g.eg", "a", "--out", "bfs.csv", "--overwrite"],
    );
    assert_eq!(out.status.code(), Some(0));
    let out = run(
        &dir,
        &["run", "bfs", "g.eg", "a", "--out", "bfs.txt", "--json"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "an extension that names no format"
    );
    schema::check("error", &document(&out)).unwrap();
    assert!(!dir.join("bfs.txt").exists() && !dir.join("bfs.txt.partial").exists());
}

fn to_rows(batch: &arrow_array::RecordBatch, into: &mut BTreeMap<String, Vec<Value>>) {
    use arrow_array::Array;
    use arrow_array::cast::AsArray;
    use arrow_array::types::UInt32Type;
    let node = batch.column(0).as_string::<i32>();
    let distance = batch.column(1).as_primitive::<UInt32Type>();
    let parent = batch.column(2).as_string::<i32>();
    for i in 0..batch.num_rows() {
        let d = if distance.is_null(i) {
            Value::Null
        } else {
            distance.value(i).into()
        };
        let p = if parent.is_null(i) {
            Value::Null
        } else {
            parent.value(i).into()
        };
        into.insert(node.value(i).to_owned(), vec![d, p]);
    }
}

fn read_parquet(path: &Path) -> BTreeMap<String, Vec<Value>> {
    let file = std::fs::File::open(path).unwrap();
    let reader =
        parquet::arrow::arrow_reader::ParquetRecordBatchReader::try_new(file, 1024).unwrap();
    let mut rows = BTreeMap::new();
    for batch in reader {
        to_rows(&batch.unwrap(), &mut rows);
    }
    rows
}

fn read_arrow(path: &Path) -> BTreeMap<String, Vec<Value>> {
    let file = std::fs::File::open(path).unwrap();
    let reader = arrow_ipc::reader::FileReader::try_new(file, None).unwrap();
    let mut rows = BTreeMap::new();
    for batch in reader {
        to_rows(&batch.unwrap(), &mut rows);
    }
    rows
}

#[test]
fn a_topology_export_writes_each_pair_once() {
    let dir = graph("commands", "export");
    let out = run(
        &dir,
        &[
            "export",
            "g.eg",
            "--out",
            "edges.csv",
            "--topology-only",
            "--json",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let doc = document(&out);
    schema::check("file", &doc).unwrap();
    assert_eq!(doc["made"]["kind"], "file");
    assert_eq!(doc["counts"]["rows"], 6);
    assert!(
        stderr(&out).contains("The output is not anonymized"),
        "{}",
        stderr(&out)
    );
    let csv = std::fs::read_to_string(dir.join("edges.csv")).unwrap();
    let pairs: BTreeSet<(String, String)> = csv
        .lines()
        .skip(1)
        .map(|l| {
            let (u, v) = l.split_once(',').unwrap();
            (u.min(v).to_owned(), u.max(v).to_owned())
        })
        .collect();
    let input: BTreeSet<(String, String)> = EDGES
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(u, v)| u != v)
        .map(|(u, v)| (u.min(v).to_owned(), u.max(v).to_owned()))
        .collect();
    assert_eq!(pairs, input);
    assert_eq!(csv.lines().count(), 7, "a header, then each pair once");
    // Without --topology-only there is no notice; the export needs --out.
    let out = run(&dir, &["export", "g.eg", "--out", "e.parquet"]);
    assert!(!stderr(&out).contains("anonymized"));
    assert_eq!(run(&dir, &["export", "g.eg"]).status.code(), Some(2));

    // `info` names the edge columns with their roles.
    std::fs::write(dir.join("w.csv"), "src,dst,w,ts\na,b,1.5,10\nb,c,2,11\n").unwrap();
    let out = run(&dir, &["ingest", "w.csv", "--weight", "w", "--time", "ts"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&run(&dir, &["info", "w.eg"]));
    assert!(
        text.contains("\n  columns   w (weight), ts (time)\n"),
        "{text}"
    );
    let info = document(&run(&dir, &["info", "w.eg", "--json"]));
    schema::check("info", &info).unwrap_or_else(|e| panic!("{e}: {info}"));
    assert_eq!(
        (&info["graph"]["weight"], &info["graph"]["time"]),
        (&"w".into(), &"ts".into())
    );
}

/// Each kind of failure has its exit status, one document and a way forward. One that is about
/// a file names it as `path`: the file that is damaged, that lacks what was asked for, or that
/// is in the way. Its kind is never that of a wrong option.
#[test]
fn every_failure_has_its_exit_status_and_one_document_that_names_its_file() {
    let dir = graph("commands", "statuses");
    let write = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
    write("d.csv", b"from,to\na,b\nb,c\n");
    write("w.csv", b"from,to,w\na,b,1\nb,c,-2\n");
    for args in [
        &["ingest", "d.csv"][..],
        &["ingest", "w.csv", "--weight", "w"],
    ] {
        assert_eq!(run(&dir, args).status.code(), Some(0));
    }
    write("not.eg", b"not a graph");
    write("taken.csv", b"mine");
    let whole = std::fs::read(dir.join("d.eg")).unwrap();
    write("cut.eg", &whole[..9000]);
    write("cut.csv.gz", b"\x1f\x8b\x08\0\0\0\0\0\0\x03K+");
    write("damaged.parquet", b"PAR1\0\0\0\0PAR1");
    write("bytes.csv", b"\0\x01\x02\x03\0\x01\x02\x03");
    write("empty.csv", b"");
    write("rows.csv", b"from,to\na,b\nb\n");
    std::fs::create_dir(dir.join("folder")).unwrap();
    // The words of the command, then its status, its kind and its file.
    let of_files = "\
        run bfs g.eg zz | 6 UnknownNode g.eg
        run pagerank g.eg --personalize empty.csv | 3 InvalidInput empty.csv
        run pagerank g.eg --personalize taken.csv | 6 UnknownNode taken.csv
        run components g.eg --strong | 2 Unsupported g.eg
        run triangles g.eg --use-direction | 2 Unsupported g.eg
        run pagerank g.eg --weight x | 2 Unsupported g.eg
        run pagerank w.eg | 3 InvalidInput w.eg
        run degrees missing.eg | 1 IoError missing.eg
        run degrees not.eg | 5 CorruptFile not.eg
        run degrees d.csv | 5 CorruptFile d.csv
        run degrees cut.eg | 5 CorruptFile cut.eg
        run degrees g.eg --out no/such/x.csv | 1 IoError no/such/x.csv
        run degrees g.eg --out taken.csv | 1 OutputExists taken.csv
        info missing.eg | 1 IoError missing.eg
        info not.eg | 5 CorruptFile not.eg
        compact missing.eg | 1 IoError missing.eg
        compact cut.eg | 5 CorruptFile cut.eg
        export g.eg --out taken.csv | 1 OutputExists taken.csv
        export cut.eg --out e.csv | 5 CorruptFile cut.eg
        ingest missing.csv | 1 IoError missing.csv
        ingest cut.csv.gz --out x.eg | 5 CorruptFile cut.csv.gz
        ingest damaged.parquet --out x.eg | 5 CorruptFile damaged.parquet
        ingest bytes.csv --out x.eg | 3 InvalidInput bytes.csv
        ingest empty.csv --out x.eg | 3 InvalidInput empty.csv
        ingest rows.csv --out x.eg | 3 InvalidInput rows.csv
        ingest folder --out x.eg | 3 InvalidInput folder
        ingest d.csv --weight x --out x.eg | 3 InvalidInput d.csv
        ingest d.csv --source 7 --out x.eg | 3 InvalidInput d.csv
        ingest d.csv --nodes w.csv --out x.eg | 3 InvalidInput w.csv
        ingest d.csv --undirected --out d.eg | 1 OutputExists d.eg";
    let of_options = "\
        run pagerank g.eg --memory 1 | 4 InsufficientBudget
        run components d.eg --strong --weight w | 2 UsageError
        run pagerank g.eg --max-hops 2 | 2 UsageError
        run pagerank g.eg --damping 2 | 2 UsageError
        run frobnicate g.eg | 2 UsageError
        run bfs g.eg | 2 UsageError
        run degrees g.eg --progress fancy | 2 UsageError
        run degrees g.eg --json=yes | 2 UsageError
        run degrees g.eg --out x.foo | 2 UsageError x.foo
        info | 2 UsageError
        ingest d.csv --ids text --out x.eg | 2 UsageError
        ingest d.csv --source to --target to --out x.eg | 2 UsageError d.csv";
    let cases = |lines: &'static str| {
        lines.lines().map(|line| {
            let (words, then) = line.trim().split_once(" | ").unwrap();
            let mut then = then.split(' ');
            let status: u8 = then.next().unwrap().parse().unwrap();
            (words, status, then.next().unwrap(), then.next())
        })
    };
    let kinds = |lines| cases(lines).map(|c| c.2).collect::<BTreeSet<_>>();
    assert!(kinds(of_files).is_disjoint(&kinds(of_options)));
    // The machine's memory is known where the probe is (Linux): a budget above it is a
    // usage error (P-16).
    let above = ("run degrees g.eg --memory 900TB", 2, "UsageError", None);
    let above = cfg!(target_os = "linux").then_some(above);
    for (words, status, class, path) in cases(of_files).chain(cases(of_options)).chain(above) {
        let args: Vec<&str> = words.split(' ').collect();
        let out = run(&dir, &[&args[..], &["--json"]].concat());
        assert_eq!(
            out.status.code(),
            Some(i32::from(status)),
            "{words}: {}",
            stderr(&out)
        );
        let doc = document(&out);
        schema::check("error", &doc).unwrap_or_else(|e| panic!("{words}: {e}: {doc}"));
        assert_eq!(doc["error"], class, "{words}: {doc}");
        assert_eq!(doc["path"].as_str(), path, "{words}: {doc}");
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(i32::from(status)));
        assert!(
            out.stdout.is_empty(),
            "{words}: an error is on standard error"
        );
        let text = stderr(&out);
        // An ingest that read its first rows said what they are.
        let error = text.split("\nerror: ").last().unwrap();
        let said = error.len() < text.len() && args[0] == "ingest";
        assert!(said || text.starts_with("error: "), "{words}: {text}");
        assert!(
            text.contains("  Ways forward:\n"),
            "{words}: every error has one (T-5)"
        );
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    }
}

/// `--personalize FILE` restarts at the nodes that FILE names, in each form that it takes.
/// The scores are those of an independent computation.
#[test]
fn a_set_of_nodes_comes_from_a_file() {
    let dir = graph("commands", "personalize");
    let edges = [
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
        ("c", "i"),
        ("d", "e"),
        ("e", "f"),
    ];
    let nodes = ["a", "b", "c", "d", "e", "f", "h", "i"];
    let expected = pagerank(&edges, &nodes, &["a", "h"]);
    for (name, text) in [
        ("lines.txt", "a\nh\n"),
        ("windows.txt", "\u{feff}h\r\n\r\na\r\nh"),
        ("table.csv", "score,node\n\"1,\"\"\n2\",a\n3,\"h\"\n"),
        ("table.tsv", "node\tscore\n a \t\"1\nh\t2\n"),
        ("column.csv", "\"node\"\nh\na\n"),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
        let before = std::fs::read(dir.join("g.eg")).unwrap();
        let of = [
            "pagerank",
            "g.eg",
            "--personalize",
            name,
            "--tol",
            "1e-14",
            "--max-iter",
            "1000",
        ];
        let got = first(rows(&dir, &of));
        assert_eq!(got.len(), nodes.len());
        for (node, score) in &expected {
            let got = got[node].as_f64().unwrap();
            assert!(
                (got - score).abs() < 1e-12,
                "{name}, {node}: {got}, not {score}"
            );
        }
        // It is one result of many of the graph: none is kept.
        assert_eq!(std::fs::read(dir.join("g.eg")).unwrap(), before);
    }
    // A plan and a result say that a set was given, and no number that the graph has for a
    // node; a command to type again has the file.
    let call = ["pagerank", "g.eg", "--personalize", "lines.txt", "--json"];
    let plan = document(&run(&dir, &[&["explain"], &call[..]].concat()));
    assert_eq!(plan["parameters"]["personalize"], true, "{plan}");
    let done = document(&run(&dir, &[&["run"], &call[..]].concat()));
    assert_eq!(done["meta"]["parameters"]["personalize"], true);
    let whole = done["whole"]["command"].as_str().unwrap();
    assert!(whole.contains("--personalize=lines.txt"), "{whole}");
}

/// A name with a separator or a quote in it is the name of the row, in a table and in a
/// list, and never the part of it that is another node: each file gives the bytes of the
/// list that has the names one on each line.
#[test]
fn a_name_in_a_table_of_nodes_is_read_whole() {
    let dir = dir("commands", "personalize-names");
    let names = ["Doe, John", "Doe", "\"q", "Doe\tJohn", "say \"hi\"", "b"];
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let edges: String = (names.windows(2))
        .map(|w| format!("{},{}\n", quoted(w[0]), quoted(w[1])))
        .collect();
    std::fs::write(dir.join("h.csv"), format!("from,to\n{edges}")).unwrap();
    let made = run(&dir, &["ingest", "h.csv", "--undirected"]);
    assert!(made.status.success(), "{}", stderr(&made));
    let of = |file: &str, text: &str| {
        std::fs::write(dir.join(file), text).unwrap();
        run(&dir, &["run", "pagerank", "h.eg", "--personalize", file])
    };
    let edges: Vec<(&str, &str)> = names.windows(2).map(|w| (w[0], w[1])).collect();
    for name in names {
        let list = of("list.txt", &format!("{name}\n"));
        let scores: BTreeMap<String, f64> = (stdout(&list).lines().skip(1))
            .map(|row| {
                let (node, score) = row.split_once('\t').unwrap();
                (node.replace("\\t", "\t"), score.parse().unwrap())
            })
            .collect();
        for (node, score) in pagerank(&edges, &names, &[name]) {
            let got = scores[&node];
            assert!(
                (got - score).abs() < 1e-5,
                "{name}, {node}: {got}, not {score}"
            );
        }
        let field = quoted(name);
        let mut files = vec![
            ("one.csv", format!("node\n{field}\n")),
            ("first.csv", format!("node,score\n{field},1\n")),
            ("last.csv", format!("score,node\n1,{field}\n")),
            ("last.tsv", format!("score\tnode\n1\t{field}\n")),
            ("bare.csv", format!("node\n{name}\n")),
        ];
        // A tab separates the fields of a row of tabs.
        if !name.contains('\t') {
            files.push(("bare.tsv", format!("node\tscore\n{name}\t1\n")));
        }
        for (file, text) in files {
            let table = of(file, &text);
            assert!(
                stdout(&table) == stdout(&list),
                "{file}: {text}{}",
                stderr(&table)
            );
        }
    }
    // The command that a person writes: the nearest nodes of one, then the ranks around them.
    let near = run(&dir, &["run", "bfs", "h.eg", "Doe, John", "--top", "1"]);
    let seeds: String = (stdout(&near).lines())
        .map(|row| format!("{}\n", row.split('\t').next().unwrap()))
        .collect();
    assert_eq!(seeds, "node\nDoe, John\n");
    assert!(stdout(&of("seeds.txt", &seeds)) == stdout(&of("list.txt", "Doe, John\n")));
}

/// A large set is read whole, each name of it once, and held once: the run holds no more
/// beyond its ledger than with a set of one node, and the plan names what the set takes.
#[test]
fn a_large_set_of_nodes_is_held_once() {
    const NODES: u32 = 400_000;
    let dir = dir("commands", "personalize-large");
    // A name with quotes in it, then the numbers.
    let name = |v: u32| match v {
        0 => "\"say \"\"0\"\"\"".to_owned(),
        v => v.to_string(),
    };
    let edges: String = (0..NODES / 2)
        .map(|v| format!("{},{}\n", name(2 * v), name(2 * v + 1)))
        .collect();
    std::fs::write(dir.join("g.csv"), format!("a,b\n{edges}")).unwrap();
    assert!(
        run(&dir, &["ingest", "g.csv", "--undirected"])
            .status
            .success()
    );
    let ask = |verb: &str, more: &[&str]| {
        let call = [verb, "pagerank", "g.eg", "--threads", "1", "--json"];
        let out = run(&dir, &[&call[..], more].concat());
        assert!(out.status.success(), "{}", stderr(&out));
        document(&out)
    };
    // Each of the pairs is alone: the ranks of a set that has both nodes of some are the
    // same for each of those, and 0 for the others.
    let few = 5_000;
    let names = |of: u32| -> String { (0..of).map(|v| name(v) + ",1\n").collect() };
    std::fs::write(dir.join("few.csv"), format!("node,x\n{}", names(few))).unwrap();
    let ranks = run(
        &dir,
        &["run", "pagerank", "g.eg", "--personalize", "few.csv"],
    );
    let ranks = stdout(&ranks);
    let mut ranked = 0;
    for row in ranks.lines().skip(1) {
        let (node, score) = row.split_once('\t').unwrap();
        let score: f64 = score.parse().unwrap();
        let given = node == "say \"0\"" || node.parse::<u32>().is_ok_and(|v| v < few);
        let expected = if given { 1.0 / f64::from(few) } else { 0.0 };
        assert!((score - expected).abs() < 1e-9, "{node}: {score}");
        ranked += u32::from(given);
    }
    assert_eq!(ranked, few);
    std::fs::write(dir.join("one.txt"), "7\n").unwrap();
    let all = names(NODES);
    std::fs::write(dir.join("all.csv"), format!("node,x\n{all}{all}")).unwrap();
    let untracked = |file: &str| {
        let done = ask("run", &["--personalize", file]);
        done["meta"]["run"]["untracked_peak_bytes"]
            .as_u64()
            .unwrap()
    };
    let (one, all) = (untracked("one.txt"), untracked("all.csv"));
    let set = u64::from(4 * NODES);
    // What the allocator counts by, on this thread and on that of the run.
    let slack = 4 * everygraph_io::LARGE_BLOCK as u64;
    assert!(
        all <= one + slack && slack < set / 2,
        "{all} bytes, {one} for one node"
    );
    let plan = ask("explain", &["--personalize", "all.csv"]).to_string();
    assert!(plan.contains("\"nodes given\""), "{plan}");
    assert!(!ask("explain", &[]).to_string().contains("nodes given"));
}

/// A file with an identifier that is not in the graph stops the call before any work, and
/// says how many there are and where the first is; so does one that is no set of nodes.
#[test]
fn a_file_that_names_no_set_of_nodes_is_refused() {
    let dir = graph("commands", "personalize-refused");
    let refused = |file: &[u8]| {
        std::fs::write(dir.join("s.txt"), file).unwrap();
        let call = ["run", "pagerank", "g.eg", "--personalize", "s.txt"];
        let said = run(&dir, &call);
        assert!(said.stdout.is_empty());
        let out = run(&dir, &[&call[..], &["--json"]].concat());
        assert_eq!(out.status, said.status);
        let doc = document(&out);
        schema::check("error", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
        assert_eq!(doc["changed"], false);
        (out.status.code().unwrap(), stderr(&said), doc)
    };
    let (status, said, doc) = refused(b"a\n\n900001\nb\nzz\n");
    assert_eq!((status, &doc["error"]), (6, &"UnknownNode".into()));
    assert_eq!(doc["node"], "900001");
    assert_eq!(
        said,
        "error: 2 of the 4 identifiers in s.txt are not in g.eg.\n\n  \
         The first is 900001, on line 3.\n\n  Ways forward:\n    \
         check the identifiers: they are matched as the input wrote them\n\n\
         Nothing was changed.\n"
    );
    let (status, said, _) = refused(b"zz");
    assert!(status == 6 && said.contains("zz, on line 1 of s.txt, is not in g.eg."));
    let long = vec![b'a'; (1 << 16) + 1];
    for (file, reason) in [
        (&b""[..], "it names no node"),
        (b"node,score\n", "it names no node"),
        (b"score,node\n1,a\n2,\n", "line 3 has no node"),
        (
            b"score,node\n1,a\n2\n",
            "line 3 has 1 field, and the header has 2",
        ),
        (
            b"score,node\n1,a, b\n",
            "line 2 has 3 fields, and the header has 2",
        ),
        (
            b"node\tscore\na\tb\t1\n",
            "line 2 has 3 fields, and the header has 2",
        ),
        (
            b"node,score\na,1\n\"b,2\n",
            "line 3 opens quotes that are not closed",
        ),
        (
            b"node,score\n\"a\"b,1\n",
            "line 2 has text after a closing quote",
        ),
        (b"PAR1\x15\0\x15", "it is not a text file"),
        (b"\x1F\x8B\x08a", "it is not a text file"),
        (&long, "line 1 is longer than 64 KiB"),
    ] {
        let (status, said, doc) = refused(file);
        assert_eq!(
            (status, &doc["error"]),
            (3, &"InvalidInput".into()),
            "{said}"
        );
        assert_eq!(doc["reason"], reason);
        assert!(
            said.starts_with(&format!("error: Cannot read s.txt: {reason}.\n")),
            "{said}"
        );
    }
    let call = ["run", "pagerank", "g.eg", "--personalize"];
    let missing = run(&dir, &[&call[..], &["none.txt"]].concat());
    assert_eq!(missing.status.code(), Some(1));
    // A result is not written over the file that names the nodes.
    std::fs::write(dir.join("s.csv"), "node\na\n").unwrap();
    let over = run(
        &dir,
        &[&call[..], &["s.csv", "--out", "s.csv", "--overwrite"]].concat(),
    );
    assert_eq!(over.status.code(), Some(1), "{}", stderr(&over));
    assert_eq!(std::fs::read(dir.join("s.csv")).unwrap(), b"node\na\n");
}

/// A node typed before the graph is the usage error that says the order, with the
/// command to type: the two words swapped, every other word where it was. A node that is
/// not a file either is still a graph that cannot be read.
#[test]
fn a_node_typed_before_the_graph_is_told_the_order() {
    let dir = graph("commands", "graph-first");
    for (args, way) in [
        (
            &["run", "bfs", "a", "g.eg"][..],
            "everygraph run bfs g.eg a",
        ),
        (
            &["run", "bfs", "a", "--max-hops", "2", "g.eg"],
            "everygraph run bfs g.eg --max-hops 2 a",
        ),
        (
            &["explain", "bfs", "--threads", "1", "1", "g.eg"],
            "everygraph explain bfs --threads 1 g.eg 1",
        ),
    ] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(
            stderr(&out),
            format!(
                "error: {} bfs takes the GRAPH first, then the NODE.\n\n  Ways forward:\n    \
                 {way}\n\nNothing was changed.\n",
                args[0]
            ),
            "{args:?}"
        );
        let doc = document(&run(&dir, &[args, &["--json"]].concat()));
        schema::check("error", &doc).unwrap_or_else(|e| panic!("{args:?}: {e}: {doc}"));
        assert_eq!(doc["error"], "UsageError", "{args:?}");
        assert_eq!(
            doc["ways_forward"][0]["command"],
            format!("{way} --json"),
            "{args:?}"
        );
    }
    let out = run(&dir, &["run", "bfs", "a", "b"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).starts_with("error: Cannot read a"));
}

/// A run whose process peaked above its budget, as the system counts it, says under its
/// result what its ledger held within the budget and that the rest are pages of the
/// graph file: `components` on one thread reads a graph file of some 15 MB through its
/// map within a budget of 24 MB. The rest it names is no more than the file. Within its
/// budget, and with `--json`, the process says nothing more.
#[test]
fn a_process_above_its_budget_says_what_the_rest_is() {
    let dir = dir("commands", "memory-note");
    let n = 40_000_u64;
    // 150 distinct neighbours a node, so that the file holds each edge.
    let text: String = (0..6_000_000_u64)
        .map(|i| format!("{} {}\n", i % n, (i % n + 1 + i / n * 211) % n))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    std::fs::remove_file(dir.join("g.txt")).unwrap();
    // A copy for `--json`: a run keeps its result in the file it read.
    std::fs::copy(dir.join("g.eg"), dir.join("h.eg")).unwrap();
    let components = ["run", "components", "g.eg", "--threads", "1", "--memory"];
    let note = |args: &[&str]| {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        let text = stderr(&out);
        let note = text
            .split_once("the process peaked at ")
            .map(|(_, note)| note.to_owned());
        (note, text)
    };
    // The peak is of resident pages on Linux; Windows counts the commit charge. The
    // pages of a file held in memory are not pages that the system can drop.
    if cfg!(target_os = "linux") && !everygraph_io::memory_backed(&dir) {
        let (note, text) = note(&[&components[..], &["24MB"]].concat());
        let note = note.unwrap_or_else(|| panic!("no note: {text}"));
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        let note = note.replace('\n', " ");
        let megabytes = |figure: &str| {
            let (value, unit) = figure.split_once(' ').unwrap();
            assert_eq!(unit, "MB", "{note}");
            value.parse::<f64>().unwrap()
        };
        let (peak, rest) = note.split_once(" resident: the run held ").unwrap();
        let (held, rest) = rest.split_once(", within its ").unwrap();
        let (peak, held) = (megabytes(peak), megabytes(held));
        assert!(peak > 24.0 && held <= 24.0, "{note}");
        let file = std::fs::metadata(dir.join("g.eg")).unwrap().len();
        let file = f64::from(u32::try_from(file / 1000).unwrap()) / 1000.0;
        // Each figure is rounded to a tenth.
        assert!(peak - held <= file + 0.1, "{note}: a file of {file} MB");
        assert_eq!(
            rest,
            "24.0 MB budget; the rest are pages of g.eg that the system can drop "
        );
    }
    let (within, text) = note(&[&components[..], &["1GB"]].concat());
    assert_eq!(within, None, "{text}");
    let json = ["run", "components", "h.eg", "--threads", "1", "--json"];
    let (json, text) = note(&[&json[..], &["--memory", "26MB"]].concat());
    assert_eq!(json, None, "{text}");
}

/// The bytes of a graph file with the number `major.minor` of the format in its header.
fn renumbered(mut bytes: Vec<u8>, major: u16, minor: u16) -> Vec<u8> {
    for block in [0, 4096] {
        if bytes[block] != 0 {
            bytes[block + 12..block + 14].copy_from_slice(&major.to_le_bytes());
            bytes[block + 14..block + 16].copy_from_slice(&minor.to_le_bytes());
            let hash = blake3::hash(&bytes[block..block + 96]);
            bytes[block + 96..block + 128].copy_from_slice(hash.as_bytes());
        }
    }
    bytes
}

/// A graph file of another number of the format, earlier or later, is refused by every
/// command that opens one, `verify` too, with both numbers and the way, and is never said to
/// be damaged. It is in the way of a build as another graph is, and stays as it was.
#[test]
fn a_file_of_another_version_is_refused_with_both_numbers_and_the_way() {
    use everygraph_format::container::FORMAT;

    let dir = graph("commands", "another-version");
    let file = std::fs::read(dir.join("g.eg")).unwrap();
    let earlier = "error: Cannot read t.eg: an earlier version of Everygraph wrote it.\n\n  \
                   The file has format OTHER, and this version reads format OURS only.\n\n  \
                   Ways forward:\n    \
                   build it again          from your data, with everygraph ingest\n\n\
                   Nothing was changed.\n";
    let later = earlier.replace("an earlier", "a later").replace(
        "    build",
        "    update                  Everygraph, to the version that wrote the file\n    build",
    );
    for (major, minor, text) in [
        (FORMAT.major, FORMAT.minor - 1, earlier),
        (1, 0, earlier),
        (FORMAT.major, FORMAT.minor + 1, &*later),
    ] {
        let text = text
            .replace("OTHER", &format!("{major}.{minor}"))
            .replace("OURS", &FORMAT.to_string());
        let other = renumbered(file.clone(), major, minor);
        std::fs::write(dir.join("t.eg"), &other).unwrap();
        for command in [
            &["run", "degrees", "t.eg"][..],
            &["explain", "degrees", "t.eg"],
            &["info", "t.eg"],
            &["export", "t.eg", "--out", "x.csv"],
            &["compact", "t.eg"],
            &["verify", "t.eg"],
            &["verify", "t.eg", "--deep"],
        ] {
            let out = run(&dir, command);
            assert_eq!(out.status.code(), Some(5), "{command:?}");
            assert_eq!(stdout(&out) + &stderr(&out), text, "{command:?}");
        }
        let out = run(&dir, &["info", "t.eg", "--json"]);
        let doc = document(&out);
        assert_eq!(doc["error"], "CorruptFile", "{doc}");
        let ways = doc["ways_forward"].as_array().unwrap();
        assert_eq!(ways.last().unwrap()["command"], "build it again", "{doc}");
        let doc = document(&run(&dir, &["verify", "t.eg", "--json"]));
        let problem = doc["problems"][0]["problem"].as_str().unwrap();
        let numbers = format!("has format {major}.{minor}, and this version reads format {FORMAT}");
        assert!(problem.contains(&numbers), "{doc}");
        let out = run(&dir, &["ingest", "g.txt", "--undirected", "--out", "t.eg"]);
        assert!(stderr(&out).contains("t.eg exists and holds another graph."));
        assert!(std::fs::read(dir.join("t.eg")).unwrap() == other);
    }
}

/// A graph file without the sections of a column that its record names, the weight or the
/// time, is damaged on every command, each with the name of the column: `info` does not list
/// what the file lacks, and `verify` does not pass it at either depth.
#[test]
fn a_file_without_a_column_that_its_record_names_is_damaged() {
    use everygraph_core::MemorySource;
    use everygraph_format::container::Writer;

    let dir = dir("commands", "missing-column");
    let text = "from,to,amount,at\na,b,2,7\nb,c,3,9\n";
    weighed(&dir, text, &["--weight", "amount", "--time", "at"]);
    let whole = std::fs::read(dir.join("g.eg")).unwrap();
    for column in ["amount", "at"] {
        let mut file = Writer::update(MemorySource::new(whole.clone())).unwrap();
        for part in ["arrow", "layout", "stats"] {
            let name = format!("adjacency.out.event/{part}/{column}");
            file.remove(&name).unwrap();
        }
        file.commit().unwrap();
        std::fs::write(dir.join("t.eg"), file.into_sink().into_inner()).unwrap();
        for command in [
            &["info", "t.eg"][..],
            &["run", "degrees", "t.eg"],
            &["verify", "t.eg"],
            &["verify", "t.eg", "--deep"],
        ] {
            let out = run(&dir, command);
            assert_eq!(out.status.code(), Some(5), "{command:?}: {}", stdout(&out));
            let said = (stdout(&out) + &stderr(&out)).replace("\n  ", " ");
            let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
            let named = format!("its record names the column \"{column}\"");
            assert!(said.contains(&named), "{command:?}: {said}");
        }
    }

    // The name of a column is bytes of the file, and none reaches the terminal as a control.
    let file = Container::open(MemorySource::new(&whole[..])).unwrap();
    let mut record = file.graph_record().unwrap();
    record
        .parameters
        .insert("weight".into(), "a\u{1b}]0;b\u{7}c".into());
    let mut file = Writer::update(MemorySource::new(whole)).unwrap();
    file.add_provenance("provenance/second", &record).unwrap();
    file.set_provenance("adjacency.out.index", Some("provenance/second"))
        .unwrap();
    file.commit().unwrap();
    std::fs::write(dir.join("t.eg"), file.into_sink().into_inner()).unwrap();
    for command in [["info", "t.eg"], ["verify", "t.eg"]] {
        let out = run(&dir, &command);
        assert_eq!(out.status.code(), Some(5), "{command:?}");
        let said = stdout(&out) + &stderr(&out);
        assert!(
            !said.contains(|c: char| c.is_control() && c != '\n'),
            "{command:?}: {said:?}"
        );
    }
}

/// The records of a graph file and of its kept results hold no folder: neither that of the
/// input, given by its absolute path, nor that of the file.
#[test]
fn a_file_with_kept_results_holds_no_folder() {
    let dir = dir("commands", "a-folder-of-mine");
    let of = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    std::fs::write(of("g.txt"), EDGES).unwrap();
    for command in [
        &["ingest", &of("g.txt"), "--undirected", "--out", &of("g.eg")][..],
        &["run", "pagerank", &of("g.eg")],
    ] {
        let out = run(&dir, command);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
    let info = document(&run(&dir, &["info", "g.eg", "--json"]));
    assert_eq!(info["results"][0]["operation"], "pagerank");
    assert_eq!(info["build"]["inputs"][0]["name"], "g.txt");
    let file = std::fs::read(of("g.eg")).unwrap();
    assert!(!file.windows(16).any(|w| w == b"a-folder-of-mine"));
}

/// A file that is not a graph is named with the way that fits it, on every command that
/// opens a graph: a file of edges is offered `ingest`, a `.eg` file its input. A container
/// that holds no graph, and a graph whose index is damaged, are damaged files whose way
/// is `verify`. A budget that holds the process but not the open graph is refused as
/// memory.
#[test]
fn a_file_that_is_not_a_graph_is_named_with_the_way_that_fits() {
    use everygraph_core::MemorySource;
    use everygraph_format::container::{Kind, Writer};

    let dir = graph("commands", "not-a-graph");
    std::fs::write(dir.join("my edges.txt"), EDGES).unwrap();
    std::fs::write(dir.join("my notes.eg"), "not a graph").unwrap();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    w.add_section("notes", Kind::COLUMN, b"x", None).unwrap();
    w.commit().unwrap();
    std::fs::write(dir.join("my empty.eg"), w.into_sink().into_inner()).unwrap();
    // The graph with the bytes of its out-index overwritten.
    let mut bytes = std::fs::read(dir.join("g.eg")).unwrap();
    let file = Container::open(MemorySource::new(bytes.clone())).unwrap();
    let index = file.get("adjacency.out.index").unwrap();
    let start = usize::try_from(index.offset).unwrap();
    bytes[start..start + usize::try_from(index.len).unwrap()].fill(0xFF);
    std::fs::write(dir.join("my cut.eg"), bytes).unwrap();
    let cases = [
        (
            "my edges.txt",
            5,
            "my edges.txt is not a graph file.",
            format!("everygraph ingest {}", quoted("my edges.txt")),
        ),
        (
            "my notes.eg",
            5,
            "my notes.eg is not a graph file.",
            "read the input again".to_owned(),
        ),
        (
            "my empty.eg",
            5,
            "",
            format!("everygraph verify {}", quoted("my empty.eg")),
        ),
        (
            "my cut.eg",
            5,
            "",
            format!("everygraph verify {}", quoted("my cut.eg")),
        ),
    ];
    for (file, status, message, way) in cases {
        for command in [
            &["run", "degrees", file][..],
            &["explain", "degrees", file],
            &["info", file],
            &["export", file, "--out", "x.csv"],
        ] {
            let out = run(&dir, &[command, &["--json"]].concat());
            assert_eq!(out.status.code(), Some(status), "{command:?}");
            let doc = document(&out);
            assert_eq!(doc["error"], "CorruptFile", "{command:?}: {doc}");
            if !message.is_empty() {
                assert_eq!(doc["message"], message, "{command:?}");
            }
            assert_eq!(doc["ways_forward"][0]["command"], way, "{command:?}");
        }
    }
    // A budget of one byte more than the reserve of `info`, which holds the process but
    // not the open graph's index.
    let info = |budget: &str| {
        run_with(
            &dir,
            &["info", "g.eg", "--json"],
            &[("EVERYGRAPH_MEMORY", budget)],
        )
    };
    let reserve = document(&info("1MB"))["needs_bytes"].as_u64().unwrap();
    let out = info(&(reserve + 1).to_string());
    assert_eq!(out.status.code(), Some(4));
    let doc = document(&out);
    let why = doc["why"].as_str().unwrap();
    assert!(why.starts_with("Opening the graph needs "), "{doc}");
    assert_eq!(doc["error"], "InsufficientBudget", "{doc}");
}

#[test]
fn the_schemas_of_the_docs_are_closed_to_a_misspelt_key() {
    let dir = graph("commands", "closed");
    let result = document(&run(&dir, &["run", "degrees", "g.eg", "--json"]));
    let info = document(&run(&dir, &["info", "g.eg", "--json"]));
    let file = document(&run(&dir, &["export", "g.eg", "--out", "e.csv", "--json"]));
    for (name, doc) in [("result", &result), ("info", &info), ("file", &file)] {
        schema::check(name, doc).unwrap();
        let mut bad = doc.clone();
        bad["rwos"] = 1.into();
        assert!(schema::check(name, &bad).is_err(), "{name}");
    }
}

/// `docs/api-sketch.md` § 6 names every operation of `everygraph --json-usage`, and
/// each of its parameters and flags by its Python name and its options
/// (`docs/tools/check_api_sketch.py --usage`). Where there is no `python3`, it says so.
#[test]
fn the_api_sketch_names_every_operation_and_option_of_the_json_usage() {
    let dir = dir("commands", "usage");
    let out = run(&dir, &["--json-usage"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    std::fs::write(dir.join("usage.json"), &out.stdout).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let checked = Command::new("python3")
        .current_dir(&root)
        .arg("docs/tools/check_api_sketch.py")
        .arg("--usage")
        .arg(dir.join("usage.json"))
        .output();
    match checked {
        Ok(out) => assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out)),
        Err(e) => eprintln!("no python3 here ({e}): docs/api-sketch.md § 6 was not checked"),
    }
}

/// The help of `ingest`, of `run` and of an operation ends with the exit statuses as
/// `docs/ux-contract.md` § 6.4 has them, which are those of the table of
/// `docs/api-sketch.md` § 5.4. A status that one of the three loses, or gets, fails here.
#[test]
fn the_help_ends_with_the_exit_statuses_of_the_contract() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let section = |file: &str, title: &str| {
        let text = std::fs::read_to_string(docs.join(file)).unwrap();
        let (_, after) = text.split_once(title).unwrap();
        after.split("\n#").next().unwrap().to_owned()
    };
    let contract = section("ux-contract.md", "\n### 6.4 Exit status\n");
    let (_, block) = contract.split_once("```text\n").unwrap();
    let block = block.split("```").next().unwrap();
    let table = section("api-sketch.md", "\n### 5.4 Exit status\n");
    let of_table: Vec<&str> = (table.lines())
        .filter_map(|line| line.strip_prefix("| ")?.split(' ').next())
        .filter(|first| first.parse::<u8>().is_ok())
        .collect();
    let of_block: Vec<&str> = (block.lines().skip(1))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(of_block, of_table);
    assert_eq!(of_table.len(), 9, "{table}");

    let dir = dir("commands", "help-statuses");
    for command in [
        &["ingest", "--help"][..],
        &["run", "--help"],
        &["run", "pagerank", "--help"],
        &["run", "communities", "--help"],
    ] {
        let help = stdout(&run(&dir, command));
        assert!(
            help.ends_with(&format!("\n\n{block}")),
            "{command:?}: {help}"
        );
    }
}

/// The budget is `--memory`, else `EVERYGRAPH_MEMORY`, else the default, and the plan
/// says which (`docs/api-sketch.md` § 2.4, `docs/ux-contract.md` § 3.4); a variable that
/// is not a size is a usage error.
#[test]
fn the_budget_comes_from_memory_then_the_environment() {
    let dir = graph("commands", "environment");
    let plan = |args: &[&str], env: &[(&str, &str)]| {
        let out = run_with(&dir, args, env);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        document(&out)["budget"].clone()
    };
    let explain = ["explain", "components", "g.eg", "--json"];
    let env = [("EVERYGRAPH_MEMORY", "1GB")];
    let budget = plan(&explain, &env);
    assert_eq!(budget["memory_bytes"], 1_000_000_000_u64, "{budget}");
    assert_eq!(budget["memory_from"], "environment", "{budget}");
    // The text names where the budget came from, and a node as it was typed.
    let out = run_with(&dir, &["explain", "bfs", "g.eg", "a"], &env);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Plan for bfs() on g.eg - source a", "{text}");
    assert!(lines[1].ends_with(" budget (EVERYGRAPH_MEMORY)"), "{text}");
    let out = run_with(&dir, &["explain", "bfs", "g.eg", "a", "--json"], &env);
    assert_eq!(document(&out)["parameters"]["source"], "a");
    let given = [&explain[..], &["--memory", "2GB"]].concat();
    let budget = plan(&given, &env);
    assert_eq!(budget["memory_bytes"], 2_000_000_000_u64, "{budget}");
    assert_eq!(budget["memory_from"], "argument", "{budget}");
    assert_eq!(plan(&explain, &[])["memory_from"], "default");
    std::fs::write(dir.join("e.txt"), EDGES).unwrap();
    let out = run_with(&dir, &["ingest", "e.txt", "--dry-run"], &env);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("  budget    1.0 GB memory (EVERYGRAPH_MEMORY)\n"),
        "{}",
        stdout(&out)
    );
    // Below the smallest budget of a run, the run is refused before any work.
    let out = run_with(
        &dir,
        &["run", "pagerank", "g.eg"],
        &[("EVERYGRAPH_MEMORY", "1MB")],
    );
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    // `info` and `verify` take no `--memory`: the way forward of a budget that is too
    // small for them types the variable.
    for args in [
        &["info", "g.eg", "--json"][..],
        &["verify", "g.eg", "--deep", "--json"],
    ] {
        let out = run_with(&dir, args, &[("EVERYGRAPH_MEMORY", "1MB")]);
        assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
        let doc = document(&out);
        let way = doc["ways_forward"][0]["command"].as_str().unwrap();
        assert!(way.starts_with("EVERYGRAPH_MEMORY="), "{args:?}: {doc}");
    }
    for args in [
        &explain[..],
        &["info", "g.eg", "--json"],
        &["verify", "g.eg", "--json"],
    ] {
        let out = run_with(&dir, args, &[("EVERYGRAPH_MEMORY", "lots")]);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        let doc = document(&out);
        assert_eq!(
            doc["message"],
            "EVERYGRAPH_MEMORY=lots is not a size, such as 8GB."
        );
    }
}

/// `explain` plans the command it explains: with `--top` and `--out` its stages are those
/// of `run … --dry-run` with the same options, which they change, and nothing is written.
/// With `--json` the plan document is all they print (S-2).
#[test]
fn explain_plans_the_rows_that_run_prints_and_writes() {
    let dir = graph("commands", "explain-top-out");
    let stages = |args: &[&str]| {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        assert_eq!(stderr(&out), "", "{args:?}");
        document(&out)["stages"].clone()
    };
    let explain = ["explain", "pagerank", "g.eg", "--json"];
    let bare = stages(&explain);
    for more in [&["--top", "3"][..], &["--out", "r.parquet"]] {
        let explained = stages(&[&explain[..], more].concat());
        let dry = stages(
            &[
                &["run", "pagerank", "g.eg", "--json", "--dry-run"][..],
                more,
            ]
            .concat(),
        );
        assert_eq!(explained, dry, "{more:?}");
        assert_ne!(explained, bare, "{more:?}");
    }
    assert!(!dir.join("r.parquet").exists());
}

/// `info`, `verify` and `export` check their reserve first (P-21: the process, their
/// threads, and the page tables and the page cache's index of the mapped file), as `run`
/// checks the process's part:
/// every budget below it is refused with that exact figure, whatever the budget, not
/// with the budget plus the step that failed. These commands do not plan: the reserve is
/// a least, so the refusal names no smallest budget (M-5), and its way says "at least".
/// On one thread the words are those of the process's reserve; on several, the reserve is
/// said with its threads, and one thread is the first way. From the reserve on the
/// command is past it: it fails at a step and names a budget above the one it had, or it
/// completes; from the first budget that completes, every larger one completes.
#[test]
fn info_export_and_verify_check_their_reserve_first() {
    let dir = dir("commands", "reserve");
    // 40,000 nodes: an open graph of some hundred kB, above the rounding of a budget.
    let n = 40_000_u64;
    let text: String = (0..n)
        .map(|i| format!("{} {}\n", i * 63, (i * 7 + 1) % n * 63))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let file =
        everygraph_core::FileBytes::mapped(std::fs::metadata(dir.join("g.eg")).unwrap().len());
    let reserve = |threads| everygraph_core::reserve(threads, file, 0);
    let process = everygraph_core::PROCESS_RESERVE;
    let export = ["export", "g.eg", "--out", "e.csv", "--overwrite", "--json"];
    for (args, threads, by_variable) in [
        (&["info", "g.eg", "--json"][..], 1, true),
        (&["verify", "g.eg", "--deep", "--json"], 1, true),
        (&[&export[..], &["--threads", "3"]].concat(), 3, false),
        (&[&export[..], &["--threads", "1"]].concat(), 1, false),
        (
            &[
                "export",
                "g.eg",
                "--out",
                "e.arrow",
                "--overwrite",
                "--json",
                "--threads",
                "1",
            ],
            1,
            false,
        ),
    ] {
        let at = |budget: u64| {
            let budget = budget.to_string();
            if by_variable {
                run_with(&dir, args, &[("EVERYGRAPH_MEMORY", &budget)])
            } else {
                run(&dir, &[args, &["--memory", &budget]].concat())
            }
        };
        let needs = reserve(threads);
        for budget in [1, 1_000_000, process - 1, process, process + 1, needs - 1] {
            let out = at(budget);
            let what = format!("{args:?} at {budget}");
            assert_eq!(out.status.code(), Some(4), "{what}: {}", stderr(&out));
            let doc = document(&out);
            assert!(doc["smallest_budget_bytes"].is_null(), "{what}: {doc}");
            assert_eq!(doc["needs_bytes"], needs, "{what}: {doc}");
            assert_eq!(doc["step"], "the process itself", "{what}: {doc}");
            assert_eq!(doc["budget_bytes"], budget, "{what}: {doc}");
            assert_eq!(doc["changed"], false, "{what}: {doc}");
            let why = doc["why"].as_str().unwrap();
            assert!(!why.contains("was left"), "{what}: {doc}");
            let way = &doc["ways_forward"][0];
            let typed = way["command"].as_str().unwrap();
            if threads == 1 {
                assert!(why.contains(" for the process itself."), "{what}: {doc}");
                let option = if by_variable {
                    "EVERYGRAPH_MEMORY="
                } else {
                    "--memory "
                };
                assert!(typed.starts_with(option), "{what}: {doc}");
                assert!(way["note"].as_str().unwrap().starts_with("at least this"));
                assert_eq!(way["needs_bytes"], needs, "{what}: {doc}");
                continue;
            }
            // Several threads: their reserve, and one thread first.
            assert!(
                why.contains(" for the process's reserve on 3 threads.")
                    && !why.contains("process itself"),
                "{what}: {doc}"
            );
            assert_eq!(way["needs_bytes"], reserve(1), "{what}: {doc}");
            if budget >= reserve(1) {
                assert_eq!(typed, "--threads 1", "{what}: {doc}");
            } else {
                assert!(
                    typed.starts_with("--memory ") && typed.ends_with(" --threads 1"),
                    "{what}: {doc}"
                );
            }
            assert_eq!(
                doc["ways_forward"][1]["needs_bytes"], needs,
                "{what}: {doc}"
            );
        }
        // Past the reserve: each failed step names more than the budget had, a budget
        // that the step does not refuse again, and the budgets it names lead to one that
        // completes.
        let (mut budget, mut steps, mut refused) = (needs, 0, Value::Null);
        let completes = loop {
            let out = at(budget);
            if out.status.code() == Some(0) {
                break budget;
            }
            let what = format!("{args:?} at {budget}");
            assert_eq!(out.status.code(), Some(4), "{what}: {}", stderr(&out));
            let doc = document(&out);
            assert_ne!(doc["step"], "the process itself", "{what}: {doc}");
            assert_ne!(
                doc["step"], refused,
                "{what}: the budget named for it: {doc}"
            );
            refused = doc["step"].clone();
            assert!(doc["smallest_budget_bytes"].is_null(), "{what}: {doc}");
            let more = doc["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
            assert!(more > budget, "{what}: {doc}");
            budget = more;
            steps += 1;
            assert!(steps < 64, "{args:?}: no budget completes below {budget}");
        };
        assert!(steps > 0, "{args:?}: completes at its reserve");
        // `verify` checks on the one thread its reserve counts: the size of the global
        // pool changes nothing at the least budget that completes, which may be below
        // the one the refusals named: they count the page tables of the larger ledger.
        if args[0] == "verify" {
            let mut least = completes;
            while at(least - 1).status.code() == Some(0) {
                least -= 1;
                assert!(
                    completes - least < 64,
                    "{args:?}: completes far below {completes}"
                );
            }
            for pool in ["1", "64"] {
                let at = |budget: u64| {
                    let budget = budget.to_string();
                    let env = [("EVERYGRAPH_MEMORY", &*budget), ("RAYON_NUM_THREADS", pool)];
                    run_with(&dir, args, &env).status.code()
                };
                assert_eq!((at(least - 1), at(least)), (Some(4), Some(0)), "{pool}");
            }
        }
        for budget in [completes + 1, completes + 4096, 2 * completes, 1 << 30] {
            let out = at(budget);
            assert_eq!(
                out.status.code(),
                Some(0),
                "{args:?} at {budget}: {}",
                stderr(&out)
            );
        }
    }
}

#[test]
fn the_parameters_of_a_result_are_typed_as_given() {
    let dir = graph("commands", "parameters");
    let doc = document(&run(
        &dir,
        &["run", "pagerank", "g.eg", "--json", "--max-iter", "50"],
    ));
    let p = &doc["meta"]["parameters"];
    assert_eq!(p["max_iter"], 50, "{p}");
    assert!(p["max_iter"].is_u64(), "{p}");
    assert_eq!(p["damping"], 0.85);
    assert_eq!(p["precision"], "full");
    let doc = document(&run(&dir, &["run", "bfs", "g.eg", "c", "--json"]));
    assert_eq!(
        doc["meta"]["parameters"]["source"], "c",
        "the identifier typed"
    );
}

#[test]
fn numbers_out_of_range_are_said_in_sentences() {
    let dir = graph("commands", "numbers");
    for (args, said) in [
        (
            &["run", "pagerank", "g.eg", "--tol", "-1"][..],
            "--tol must be at least 0, not -1.",
        ),
        (
            &["run", "pagerank", "g.eg", "--damping", "2"],
            "--damping must be between 0 and 1, not 2.",
        ),
        (
            &["run", "pagerank", "g.eg", "--damping", "abc"],
            "--damping abc is not a number.",
        ),
        (
            &["run", "pagerank", "g.eg", "--max-iter", "-3"],
            "--max-iter -3 is not a whole number of at least 0.",
        ),
        (
            &["run", "degrees", "g.eg", "--top", "x"],
            "--top x is not a whole number of at least 0.",
        ),
    ] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            stderr(&out).starts_with(&format!("error: {said}\n")),
            "{args:?}: {}",
            stderr(&out)
        );
    }
}

/// The holders of each stage of a plan document but the opening, by stage, with the
/// bytes the plan counts for each: its most, or its least when it is elastic or has no
/// bound.
fn stages(plan: &Value) -> BTreeMap<String, Vec<(String, u64)>> {
    let mut stages: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
    for h in plan["holders"].as_array().unwrap() {
        let stage = h["stage"].as_str().unwrap();
        if stage == "opening" {
            continue;
        }
        let planned = match h["most_bytes"].as_u64() {
            Some(most) if h["elastic"] == false => most,
            _ => h["least_bytes"].as_u64().unwrap(),
        };
        let name = h["name"].as_str().unwrap().to_owned();
        stages
            .entry(stage.to_owned())
            .or_default()
            .push((name, planned));
    }
    stages
}

/// The most the run of a plan document holds in the ledger beside the open graph: its
/// largest stage before the stage after the run, without the graph's holder and the
/// memory outside the ledger.
fn run_bytes(plan: &Value) -> u64 {
    stages(plan)
        .iter()
        .filter(|(stage, _)| *stage != "result")
        .map(|(_, holders)| {
            holders
                .iter()
                .filter(|(name, _)| name != "graph indexes" && name != "memory outside the ledger")
                .map(|(_, bytes)| bytes)
                .sum()
        })
        .max()
        .unwrap()
}

/// Every call of the registry, as the JSON usage lists it, on an undirected and a
/// directed graph: below the smallest budget its plan names it is refused before any
/// work, and at that budget it runs, its run within what the plan gives it beside the
/// open graph. One that counts what it needs on the way names the budget that is enough in its
/// place, and ends at it. A call the graph cannot take is `Unsupported`; a plan without a
/// bound names no smallest budget.
#[test]
fn every_call_runs_at_the_smallest_budget_its_plan_names() {
    let dir = graph("commands", "smallest");
    std::fs::write(dir.join("d.txt"), EDGES).unwrap();
    let out = run(&dir, &["ingest", "d.txt", "--directed"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let usage = document(&run(&dir, &["--json-usage"]));
    // Enough for the process and the opening of a tiny graph, not for a run.
    let start = format!("{}", everygraph_core::PROCESS_RESERVE + 100_000);
    let (mut ran, mut unsupported, mut unbounded, mut counted) = (0, 0, 0, 0);
    for op in usage["operations"].as_array().unwrap() {
        let name = op["name"].as_str().unwrap();
        let flags = op["flags"].as_array().unwrap().iter();
        let variants = std::iter::once(None).chain(flags.map(|f| f[1]["option"].as_str()));
        for flag in variants {
            for graph in ["g.eg", "d.eg"] {
                let mut args = vec!["run", name, graph];
                for p in op["params"].as_array().unwrap() {
                    if p.get("argument").is_some() {
                        args.push("a");
                    }
                }
                args.extend(flag);
                let at = |budget: &str, more: &[&str]| {
                    let mut all = args.clone();
                    all.extend(["--memory", budget]);
                    all.extend(more);
                    run(&dir, &all)
                };
                let out = at(&start, &["--json"]);
                let doc = document(&out);
                if out.status.code() == Some(2) {
                    assert_eq!(doc["error"], "Unsupported", "{args:?}: {doc}");
                    unsupported += 1;
                    continue;
                }
                assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
                let status = |fits| Some(if fits { 0 } else { 4 });
                let ways = doc["ways_forward"].as_array().unwrap().iter();
                let ways: Vec<u64> = ways.filter_map(|w| w["needs_bytes"].as_u64()).collect();
                let smallest = match (doc["smallest_budget_bytes"].as_u64(), ways.as_slice()) {
                    (Some(smallest), _) => smallest,
                    // Decided once it has counted: the budget that is enough for sure.
                    (None, &[enough, ..]) if doc["cause"]["at_most_bytes"].is_u64() => {
                        let there = at(&format!("{enough}"), &["--json"]);
                        assert_eq!(there.status.code(), Some(0), "{args:?}: {}", stderr(&there));
                        counted += 1;
                        continue;
                    }
                    // A plan without a bound names a lower bound of what it needs, and no
                    // budget.
                    (None, _) => {
                        assert!(doc["needs_bytes"].as_u64().is_some(), "{args:?}: {doc}");
                        unbounded += 1;
                        continue;
                    }
                };
                let below = format!("{}", smallest - 1);
                let out = at(&below, &[]);
                assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
                // A dry run of a plan that does not fit says how to run it only once it
                // fits: the refusal follows it instead.
                let mut explain = args.clone();
                explain[0] = "explain";
                for (budget, fits) in [(below.as_str(), false), (&format!("{smallest}"), true)] {
                    let explained = run(&dir, &[&explain[..], &["--memory", budget]].concat());
                    for out in [at(budget, &["--dry-run"]), explained] {
                        let text = stdout(&out);
                        assert!(text.contains("Dry run: nothing was written.\n"), "{text}");
                        assert_eq!(text.contains("to run it:"), fits, "{args:?}: {text}");
                        assert_eq!(out.status.code(), status(fits));
                    }
                }
                let smallest = format!("{smallest}");
                let plan = document(&at(&smallest, &["--dry-run", "--json"]));
                let out = at(&smallest, &["--json"]);
                assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
                // The run is admitted into a budget of its own: it never holds the open
                // graph, which a run in the graph's budget would.
                let done = document(&out);
                if done["cached"] == false {
                    let peak = done["meta"]["run"]["peak_memory_bytes"].as_u64().unwrap();
                    assert!(peak <= run_bytes(&plan), "{args:?}: {peak}, {plan}");
                }
                ran += 1;
            }
        }
    }
    // With pages of 16 KiB (macOS) the peak of communities on the undirected graph is the
    // result, rounded to pages: no count at a checkpoint lowers it.
    assert!(
        ran >= 2 * 6 && unsupported >= 2 && counted >= 1,
        "{ran} ran, {unsupported} unsupported, {unbounded} without a bound, {counted} counted"
    );
}

/// Communities count what they need in two steps, and the command says at each what it knows:
/// before the work, the least that gets the run to its first count and what is enough for
/// sure; at the first count, a refusal with both ways, or in more memory a warning that it may
/// still need more; at the second, the exact smallest budget. The run begins at each least and
/// not one byte below it, and ends at each budget that is called enough, or the smallest.
#[test]
fn communities_say_at_each_count_what_they_need() {
    let dir = dir("commands", "counts");
    // 6,000 nodes of no structure: the first quotient graph keeps most of their pairs.
    let mut state = 1_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state >> 33
    };
    let edges: String = (0..240_000)
        .map(|_| format!("{} {}\n", next() % 6_000, next() % 6_000))
        .collect();
    std::fs::write(dir.join("g.txt"), edges).unwrap();
    let ingest = [
        "ingest",
        "g.txt",
        "--undirected",
        "--duplicates",
        "collapse",
    ];
    assert!(run(&dir, &ingest).status.success());
    let at = |budget: u64| {
        // Each run computes: the file keeps no result.
        let _ = std::fs::remove_file(dir.join("h.eg"));
        std::fs::copy(dir.join("g.eg"), dir.join("h.eg")).unwrap();
        let budget = format!("{budget}");
        let args = [
            "run",
            "communities",
            "h.eg",
            "--threads",
            "1",
            "--json",
            "--memory",
            &budget,
        ];
        let out = run(&dir, &args);
        let said = stderr(&out)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (out.status.code(), document(&out), said)
    };
    let ways = |doc: &Value| -> Vec<u64> {
        let ways = doc["ways_forward"].as_array().unwrap().iter();
        ways.map(|w| w["needs_bytes"].as_u64().unwrap()).collect()
    };
    let (status, before, _) = at(everygraph_core::PROCESS_RESERVE + 100_000);
    assert_eq!(status, Some(4));
    assert_eq!(before["smallest_budget_bytes"], Value::Null);
    let &[enough, at_least] = ways(&before).as_slice() else {
        panic!("{before}")
    };
    let (status, below, _) = at(at_least - 1);
    assert_eq!((status, &below["when"]), (Some(4), &Value::Null), "{below}");

    let (status, first, _) = at(at_least);
    assert_eq!(
        (status, &first["when"]),
        (Some(4), &"checkpoint".into()),
        "{first}"
    );
    assert_eq!(first["cause"]["named"], "first_count");
    assert_eq!(first["smallest_budget_bytes"], Value::Null);
    let &[safe, goes_on] = ways(&first).as_slice() else {
        panic!("{first}")
    };
    assert!(
        at_least < goes_on && goes_on < safe && safe <= enough,
        "{first}"
    );
    assert_eq!(at(goes_on - 1).1["cause"]["named"], "first_count");

    let warns = "warning: communities may need more than its budget, late in the run.";
    let (status, second, said) = at(goes_on);
    assert!(said.starts_with(warns), "{said}");
    assert_eq!(
        (status, &second["when"]),
        (Some(4), &"checkpoint".into()),
        "{second}"
    );
    assert!(second["cause"]["named"].is_null(), "{second}");
    let smallest = second["smallest_budget_bytes"].as_u64().unwrap();
    assert!(goes_on < smallest && smallest <= safe, "{second}");
    let (status, below, said) = at(smallest - 1);
    assert_eq!(
        (status, &below["smallest_budget_bytes"]),
        (Some(4), &smallest.into())
    );
    assert!(said.starts_with(warns), "{said}");
    for (budget, open) in [(smallest, true), (safe, false), (enough, false)] {
        let (status, done, said) = at(budget);
        assert_eq!(
            (status, done["cached"].as_bool()),
            (Some(0), Some(false)),
            "{done}"
        );
        assert_eq!(said.starts_with(warns), open, "at {budget}: {said}");
    }
}

/// What a call holds beside its run, at the smallest budget its plan names, on a graph
/// whose dictionary and printed rows are larger than the slack: the plan counts all the
/// open graph holds, its dictionary's resident part included, and in a stage after the
/// run the rows the command prints, beside the result and without the run's working
/// memory. So the smallest budget is the open graph and the larger of the run and the
/// rows with the result, not their sum: the call runs at it, with every way of giving
/// its rows, is refused one byte below, and the process allocates no more beside its
/// ledger.
#[test]
fn the_smallest_budget_holds_the_open_graph_and_the_printed_rows() {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory};
    use everygraph_host::GraphFile;

    // What the process may allocate beyond its ledger: the counted allocator's resolution,
    // a block below `LARGE_BLOCK` that each thread of the run, and the calling thread,
    // may hold without handing it back.
    let slack = |threads: u64| (threads + 1) * everygraph_io::LARGE_BLOCK as u64;
    let dir = dir("commands", "held");
    // 40,000 nodes, more than a batch of printed rows, named by integers 63 apart: a
    // dense dictionary of one bit per integer up to the largest, held in memory whole.
    let n = 40_000_u64;
    let text: String = (0..n)
        .map(|i| format!("{} {}\n", i * 63, (i * 7 + 1) % n * 63))
        .collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // What the open graph holds of its budget, opened as the command opens it: before its
    // identifiers, and with them. A result that the file keeps adds what checks its blocks.
    let holds = || {
        let path = dir.join("g.eg");
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let (handle, map) = everygraph_host::map(&path).unwrap();
        let file = GraphFile::open(map, Some((path, handle)), &memory).unwrap();
        let indexes = budget.used();
        let _dictionary = file.graph().dictionary(&memory).unwrap();
        (indexes, budget.used())
    };
    // What the rows hold while they are printed (`table::rows_bytes`): a batch of
    // 16,384 rows of 256 bytes, and the order of every row that `--top` ranks; written
    // to a file, also what its writer holds: a CSV file's buffer, and for Parquet more
    // (`Format::bound`).
    let batch = n.min(1 << 14) * 256;
    let buffer = everygraph_io::table::Format::Csv.bound(&[], 0, 0, 0);
    let all = n.to_string();
    let mut after_the_run = 0;
    // What is printed of `components` is a row for each group, whose table is a holder: 8
    // bytes for each number a group can have. The graph has this many.
    let groups = 260;
    for (call, table, printable) in [
        (&["degrees"][..], 0, n),
        (&["pagerank", "--no-weight"], 0, n),
        (&["components"], 8 * n, groups),
    ] {
        // The rows ranked, the 10 rows of a document, and every row written to a file:
        // a batch holds the rows the call shows, not every row of the result. A Parquet
        // file runs at the smallest budget its plan names.
        for (rows, printed) in [
            (&["--top", &all][..], Some(batch + 8 * n)),
            (&[], Some(10 * 256 + table)),
            (
                &["--out", "rows.csv", "--overwrite"],
                Some(batch + buffer + table),
            ),
            (&["--out", "rows.parquet", "--overwrite"], None),
        ] {
            let what = format!("{call:?} {rows:?}");
            // A graph file that keeps no result yet.
            std::fs::remove_file(dir.join("g.eg")).unwrap();
            let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let at = |budget: &str, more: &[&str]| {
                let mut args = vec!["run", call[0], "g.eg", "--memory", budget];
                args.extend(&call[1..]);
                args.extend(more);
                run(&dir, &args)
            };
            let given = |budget: &str, more: &[&str]| at(budget, &[rows, more].concat());
            // The run that computes the result and keeps it, then the run that the file
            // serves, its table as text: each at the smallest budget of its own plan.
            for computed in [true, false] {
                let what = format!("{what}, computed: {computed}");
                let (indexes, held) = holds();
                let mut refused = document(&given("17MB", &["--json"]));
                // A budget that cannot open the identifiers names a lower bound of the
                // budget that can.
                if refused["smallest_budget_bytes"].is_null() {
                    let least = refused["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
                    refused = document(&given(&least.to_string(), &["--json"]));
                }
                let smallest = refused["smallest_budget_bytes"]
                    .as_u64()
                    .unwrap_or_else(|| panic!("{what}: {refused}"));
                let below = given(&(smallest - 1).to_string(), &["--json"]);
                assert_eq!(below.status.code(), Some(4), "{what}: {}", stderr(&below));
                assert_eq!(
                    document(&below)["smallest_budget_bytes"],
                    smallest,
                    "{what}"
                );
                let smallest = smallest.to_string();
                let dry = [rows, &["--dry-run", "--json"]].concat();
                let plan = document(&at(&smallest, &dry));
                let stages = stages(&plan);
                let graph = &stages[call[0]];
                let kept = graph.iter().any(|(h, _)| h == "kept result");
                assert_eq!(kept, !computed, "{what}: {plan}");
                let (_, counted) = graph.iter().find(|(h, _)| h == "graph indexes").unwrap();
                // The open graph and its identifiers, and nothing of the rows.
                assert_eq!(*counted, held, "{what}: {counted} counted, {held} held");
                // The rows are a holder of the stage after the run, and of no other.
                let result = &stages["result"];
                let rows_of = |stage: &[(String, u64)]| {
                    let rows = stage.iter().find(|(h, _)| h == "rows");
                    rows.map(|(_, bytes)| *bytes)
                };
                assert_eq!(rows_of(graph), None, "{what}: {plan}");
                let counted = rows_of(result).unwrap_or(0);
                match printed {
                    Some(printed) => assert_eq!(counted, printed, "{what}: {plan}"),
                    None => assert!(counted > batch + buffer, "{what}: {plan}"),
                }
                // The smallest budget is the larger stage, each with the memory outside
                // the ledger that the plan counts beside it.
                let total = |stage: &[(String, u64)]| stage.iter().map(|(_, b)| b).sum::<u64>();
                let peak = plan["estimate"]["peak_memory_bytes"]["value"].as_u64();
                let larger = total(graph).max(total(result));
                assert_eq!(peak, Some(larger), "{what}: {plan}");
                assert_eq!(smallest, larger.to_string(), "{what}: {plan}");
                after_the_run += u64::from(total(result) > total(graph));
                // As text, a pipe gets every row: the same rows only where the call
                // names them.
                let text = !computed && !rows.is_empty();
                let out = given(&smallest, if text { &[] } else { &["--json"] });
                assert_eq!(out.status.code(), Some(0), "{what}: {}", stderr(&out));
                if !computed && !text {
                    assert_eq!(document(&out)["cached"], true, "{what}");
                    continue;
                }
                if !computed {
                    let lines = if rows.first() == Some(&"--out") {
                        0
                    } else {
                        printable + 1
                    };
                    assert_eq!(stdout(&out).lines().count() as u64, lines, "{what}");
                    continue;
                }
                let done = document(&out);
                assert_eq!(done["cached"], false, "{what}");
                // A document holds the rows asked for with `--top`, else the first 10.
                let returned = if rows.first() == Some(&"--top") {
                    printable
                } else {
                    10
                };
                assert_eq!(done["rows_returned"], returned, "{what}");
                let run = &done["meta"]["run"];
                let untracked = run["untracked_peak_bytes"].as_u64().unwrap();
                let slack = slack(run["threads"].as_u64().unwrap());
                // A dictionary the plan left out would not fit the slack.
                assert!(
                    held - indexes > slack,
                    "a dictionary of {} bytes",
                    held - indexes
                );
                assert!(
                    untracked <= slack,
                    "{what}: {untracked} bytes beyond the ledger"
                );
                let peak = run["peak_memory_bytes"].as_u64().unwrap();
                assert!(peak <= run_bytes(&plan), "{what}: {peak}, {plan}");
            }
        }
    }
    // Piped as text, every row is shown: the plan counts a whole batch, and the smallest
    // budget its refusal types holds them.
    let piped = |budget: &str| run(&dir, &["run", "degrees", "g.eg", "--memory", budget]);
    let refused = piped("19MB");
    assert_eq!(refused.status.code(), Some(4), "{}", stderr(&refused));
    let text = stderr(&refused);
    let typed = text
        .lines()
        .find(|l| l.contains("the smallest budget that works"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("{text}"));
    let shown = piped(typed);
    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    assert_eq!(stdout(&shown).lines().count() as u64, n + 1);
    let in_a_document = document(&run(
        &dir,
        &["run", "degrees", "g.eg", "--memory", "19MB", "--json"],
    ));
    let (whole, ten) = (
        everygraph_host::text::parse_size(typed).unwrap(),
        in_a_document["smallest_budget_bytes"].as_u64().unwrap(),
    );
    assert!(
        whole >= ten + batch - 10 * 256,
        "{whole} for every row, {ten} for 10"
    );
    // The rows with the result are above the run's own memory in some of these calls,
    // and below it in none would leave the stage unchecked.
    assert!(
        after_the_run >= 3,
        "{after_the_run} calls whose peak is after the run"
    );

    // Identifiers of 4,000 bytes, far past the 256 bytes of a row: the plan counts the
    // longest identifier's text in each row of a batch and in the file's writer, so
    // their rows, written to a Parquet file, fit the smallest budget the plan names, and
    // the process allocates no more beside its ledger, computed and served.
    let n = 1000;
    let text: String = (0..n)
        .map(|i| format!("n{i:0>3999} n{:0>3999}\n", (i * 7 + 1) % n))
        .collect();
    std::fs::write(dir.join("long.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "long.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    for computed in [true, false] {
        let at = |budget: &str| {
            let call = [
                "run",
                "pagerank",
                "long.eg",
                "--no-weight",
                "--memory",
                budget,
            ];
            run(
                &dir,
                &[
                    &call[..],
                    &["--out", "long.parquet", "--overwrite", "--json"],
                ]
                .concat(),
            )
        };
        let refused = document(&at("17MB"));
        let smallest = refused["smallest_budget_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("computed: {computed}: {refused}"));
        let out = at(&smallest.to_string());
        assert_eq!(
            out.status.code(),
            Some(0),
            "computed: {computed}: {}",
            stderr(&out)
        );
        let done = document(&out);
        assert_eq!(done["cached"], !computed, "{done}");
        if computed {
            let run = &done["meta"]["run"];
            let untracked = run["untracked_peak_bytes"].as_u64().unwrap();
            let slack = slack(run["threads"].as_u64().unwrap());
            assert!(untracked <= slack, "{untracked} bytes beyond the ledger");
        }
    }
}

/// A second writer on a graph file is refused, and nothing waits (`docs/api-sketch.md`
/// § 2.9): the command prints its result, says that it could not keep it and why, and a
/// later run keeps it.
#[test]
fn a_result_is_printed_at_once_when_another_writer_holds_the_file() {
    let dir = graph("commands", "busy");
    let writer = everygraph_io::FileSink::open(dir.join("g.eg")).unwrap();
    let out = run(&dir, &["run", "kcore", "g.eg", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let doc = document(&out);
    assert_eq!(doc["rows_returned"], 8);
    assert_eq!(doc["stored_in"], Value::Null);
    let said = stderr(&out);
    assert!(
        said.contains("The result could not be kept in g.eg.")
            && said.contains("run again once it has finished"),
        "{said}"
    );
    drop(writer);
    let doc = document(&run(&dir, &["run", "kcore", "g.eg", "--json"]));
    assert_eq!(
        (&doc["cached"], &doc["stored_in"]),
        (&Value::Bool(false), &Value::from("g.eg"))
    );
    assert_eq!(
        document(&run(&dir, &["run", "kcore", "g.eg", "--json"]))["cached"],
        true
    );
}

/// `everygraph_host::keep`, which the command line and Python share, refuses a file that
/// another writer holds at once: it does not wait for the writer to let go.
#[test]
fn keeping_a_result_never_waits_for_another_writer() {
    use std::sync::{Arc, mpsc};

    use everygraph_core::{Budget, Memory};
    use everygraph_engine::planner::{self, Request};
    use everygraph_engine::run::{self as engine, Session};
    use everygraph_host::{DataParts, GraphFile};

    let dir = graph("commands", "busy-now");
    let path = dir.join("g.eg");
    let budget = Arc::new(Budget::new(u64::MAX));
    let memory = Memory::from(Arc::clone(&budget));
    let (handle, map) = everygraph_host::map(&path).unwrap();
    let file = GraphFile::open(map, Some((path.clone(), handle)), &memory).unwrap();
    let op = everygraph_engine::call("degrees", []).unwrap();
    let parts = DataParts::of(&file, None, &op, &memory).unwrap();
    let root = planner::process_ledger(1 << 40, everygraph_io::PAGES).unwrap();
    let mut session = Session::new();
    let machine = everygraph_host::machine(None);
    let own = budget.used();
    let plan = parts
        .plan(&op, &session, Request::default(), (&root, own), &machine)
        .unwrap();
    let grant = plan.admit(&root, &mut session).unwrap();
    let output = engine::execute(
        grant.plan(),
        &parts.lists(),
        &grant.memory(),
        &mut session,
        &|_| {},
        None,
    )
    .unwrap();
    let (taken, held) = mpsc::channel();
    let (returned, done) = mpsc::channel::<()>();
    // The other writer holds the file until `keep` returns: a `keep` that waited for it
    // would be kept after the minute, and the assertion below would fail.
    let other = std::thread::spawn(move || {
        let writer = everygraph_io::FileSink::open(&path).unwrap();
        taken.send(()).unwrap();
        let _ = done.recv_timeout(std::time::Duration::from_secs(60));
        drop(writer);
    });
    held.recv().unwrap();
    let kept = everygraph_host::keep(&file, &op, &output, None, &grant.memory());
    returned.send(()).unwrap();
    other.join().unwrap();
    let why = kept.unwrap_err();
    // On Windows the system refuses the second open itself (the file is opened without
    // sharing), so the refusal names another program; elsewhere the sink's own lock
    // names this process. Either way it comes at once, not after the writer lets go.
    assert!(
        why.contains("another sink of this process is writing it")
            || (cfg!(windows) && why.contains("another program has this file open")),
        "{why}"
    );
}

/// The graph `g.eg` of `dir`, the rows of `text` read with `options`.
fn weighed(dir: &Path, text: &str, options: &[&str]) {
    std::fs::write(dir.join("g.csv"), text).unwrap();
    let ingest = ["ingest", "g.csv", "--undirected"];
    let out = run(dir, &[&ingest, options].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// D-17: the weight column that a graph was read with is the weight of its pairs, and
/// `degrees` adds it up in the column `weighted`; `--weight` names it, `--no-weight` ignores
/// it, and the result and its plan say which. The weights are whole numbers, so a pair is as
/// many edges as it weighs in the graph of the independent computation. The first rows of
/// `degrees` are those of the highest `degree`, whatever they weigh.
///
/// It fails when an operation reads the number of edges, 1 each, for the column.
#[test]
fn a_weight_column_is_the_weight_until_no_weight() {
    let dir = dir("commands", "weight-column");
    let pairs = [
        ("a", "b", 1),
        ("b", "c", 3),
        ("c", "a", 2),
        ("c", "d", 5),
        ("d", "e", 9),
    ];
    let text = pairs.map(|(u, v, w)| format!("{u},{v},{w}\n")).concat();
    weighed(
        &dir,
        &format!("from,to,amount\n{text}"),
        &["--weight", "amount"],
    );
    let result = |args: &[&str]| {
        let out = run(&dir, &[&["run"], args, &["--json"]].concat());
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        document(&out)
    };
    let bare = pairs.map(|(u, v, _)| (u, v));
    let heavy: Vec<(&str, &str)> = (pairs.iter())
        .flat_map(|&(u, v, w)| std::iter::repeat_n((u, v), w))
        .collect();
    let nodes = ["a", "b", "c", "d", "e"];
    for (option, edges, weight, asked) in [
        (
            &[][..],
            &heavy[..],
            Value::from("amount"),
            Value::from(true),
        ),
        (
            &["--weight", "amount"],
            &heavy,
            "amount".into(),
            "amount".into(),
        ),
        (&["--no-weight"], &bare, Value::Null, false.into()),
    ] {
        let doc = result(&[&["pagerank", "g.eg"], option].concat());
        let want = pagerank(edges, &nodes, &nodes);
        for row in doc["rows"].as_array().unwrap() {
            let (got, want) = (row[1].as_f64().unwrap(), want[row[0].as_str().unwrap()]);
            assert!((got - want).abs() < 1e-6, "{option:?} {row}: {want}");
        }
        assert_eq!(doc["meta"]["weight"], weight, "{option:?}");
        assert_eq!(doc["meta"]["parameters"]["weight"], asked, "{option:?}");
        let communities = result(&[&["communities", "g.eg"], option].concat());
        assert_eq!(communities["meta"]["weight"], weight, "{option:?}");
        let plan = document(&run(
            &dir,
            &[&["explain", "pagerank", "g.eg", "--json"], option].concat(),
        ));
        let given = if weight.is_null() {
            vec!["weight"]
        } else {
            vec![]
        };
        assert_eq!(plan["given"], serde_json::json!(given), "{option:?}");
    }
    let degrees = result(&["degrees", "g.eg", "--top", "3"]);
    assert_eq!(
        degrees["columns"],
        serde_json::json!(["node", "degree", "weighted", "rank"])
    );
    assert_eq!(
        degrees["rows"],
        serde_json::json!([["c", 3, 10.0, 1], ["a", 2, 3.0, 2], ["b", 2, 4.0, 3]])
    );
    let bare = result(&["degrees", "g.eg", "--no-weight"]);
    assert_eq!(bare["columns"], serde_json::json!(["node", "degree"]));
}

/// A column whose values cannot weigh a pair is refused before any work, by its statistics,
/// as an invalid input with exit status 3; a name that the graph has no column of is a call
/// that it cannot run. `degrees`, which adds up any values, runs, and so does `--no-weight`.
#[test]
fn a_column_that_cannot_weigh_a_pair_has_the_exit_status_of_an_invalid_input() {
    for (value, cannot) in [
        ("-3", "negative_weights"),
        ("NaN", "nan_weights"),
        ("inf", "infinite_weights"),
    ] {
        let dir = dir("commands", "bad-weight");
        let text = format!("from,to,amount\na,b,1\nb,c,{value}\n");
        weighed(&dir, &text, &["--weight", "amount"]);
        let ask = |args: &[&str]| run(&dir, &[&["run"], args, &["--json"]].concat());
        for name in ["pagerank", "communities"] {
            let out = ask(&[name, "g.eg"]);
            assert_eq!(out.status.code(), Some(3), "{name} {value}");
            let doc = document(&out);
            let refused = (&doc["error"], &doc["column"], &doc["cause"]["cannot"]);
            assert_eq!(
                refused,
                (&"InvalidInput".into(), &"amount".into(), &cannot.into())
            );
            assert_eq!(doc["ways_forward"][0]["command"], "--no-weight");
            let out = ask(&[name, "g.eg", "--no-weight"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let out = ask(&[name, "g.eg", "--weight", "price"]);
            assert_eq!(out.status.code(), Some(2), "{name}");
            assert_eq!(document(&out)["cause"]["cannot"], "no_property");
        }
        let out = ask(&["degrees", "g.eg"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
}

/// `text` with each run of white space as one space.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The whole message of a weight column that cannot be used: the values that no weight may
/// be, by the headline of § 6.1, and a name that the graph does not have, by the operation
/// and the columns that it has.
#[test]
fn a_weight_column_that_cannot_be_used_is_refused_in_these_words() {
    let dir = dir("commands", "weight-words");
    for (value, holds) in [("-3", "negative"), ("NaN", "NaN"), ("inf", "infinite")] {
        let _ = std::fs::remove_file(dir.join("g.eg"));
        let text = format!("from,to,amount\na,b,1\nb,c,{value}\n");
        weighed(&dir, &text, &["--weight", "amount"]);
        let out = run(&dir, &["run", "pagerank", "g.eg"]);
        assert_eq!(out.status.code(), Some(3));
        let said = format!(
            "error: Cannot use amount as a weight: it has {holds} values. Ways forward: \
             --no-weight each pair weighs 1 Nothing was changed."
        );
        assert_eq!(flat(&stderr(&out)), said);
    }
    std::fs::remove_file(dir.join("g.eg")).unwrap();
    weighed(&dir, "from,to,amount\na,b,1\n", &["--weight", "amount"]);
    let out = run(&dir, &["run", "pagerank", "g.eg", "--weight", "amunt"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        flat(&stderr(&out)),
        "error: pagerank cannot be done on g.eg. The graph has no column amunt that can be a \
         weight; it has amount. Ways forward: --weight amount Nothing was changed."
    );
}

/// The name of a column comes from the graph file: in the way forward it is one word of the
/// shell, and the message writes nothing to the terminal but its letters.
#[test]
fn a_column_name_in_a_way_forward_does_not_control_the_terminal() {
    let dir = dir("commands", "odd-column");
    let name = "my \u{1b}[31mcol\u{7}'s";
    let text = format!("from,to,{name}\na,b,1\nb,c,2\n");
    weighed(&dir, &text, &["--weight", name]);
    let out = run(&dir, &["run", "pagerank", "g.eg", "--weight", "zzz"]);
    assert_eq!(out.status.code(), Some(2));
    let text = stderr(&out);
    // No form of a control character is read by both shells of Windows: there it is left out.
    let word = if cfg!(windows) {
        r#"--weight "my [31mcol's""#
    } else {
        r"--weight $'my \x1b[31mcol\x07\'s'"
    };
    for said in [word, r"it has my \u{1b}[31mcol\u{7}'s."] {
        assert!(flat(&text).contains(said), "{text}");
    }
    let odd = |c: char| c.is_control() && c != '\n';
    assert!(!text.contains(odd), "{text:?}");
}

/// The entry of the communities has the version that a hierarchy is stored under: `info`
/// lists one of this version as served.
#[test]
fn info_lists_a_stored_hierarchy_as_current() {
    use everygraph_format::container::{Provenance, Writer};
    let dir = graph("commands", "hierarchy-info");
    let sink = everygraph_io::FileSink::open(dir.join("g.eg")).unwrap();
    let mut writer = Writer::update(sink).unwrap();
    let identity = writer.graph_identity().unwrap();
    let key = everygraph_community::hierarchy::key(identity, &Default::default()).unwrap();
    // The table of a hierarchy of one level, and one of its parts: `info` reads neither.
    let about = Provenance::default();
    writer.add_result(&key, &about, &[1_u64, 1]).unwrap();
    writer
        .add_result_part(&key, "membership", [0_u32; 8])
        .unwrap();
    writer.commit().unwrap();
    drop(writer);
    let listed = document(&run(&dir, &["info", "g.eg", "--json"]));
    let result = &listed["results"][0];
    assert_eq!(result["operation"], "communities", "{listed}");
    assert_eq!(result["stale"], Value::Null, "{listed}");
}

#[test]
fn a_stored_result_without_one_value_per_node_is_not_served() {
    use everygraph_format::container::{Provenance, Writer};
    let dir = graph("commands", "length");
    let path = dir.join("g.eg");
    // A result of the right key but of 3 values, where the graph has 8 nodes: what a
    // result of another graph committed to this file would look like.
    let sink = everygraph_io::FileSink::open(&path).unwrap();
    let mut writer = Writer::update(sink).unwrap();
    let degrees = everygraph_engine::call("degrees", []).unwrap();
    let key =
        everygraph_engine::run::key(&degrees, writer.graph_identity().unwrap(), false).unwrap();
    writer
        .add_result(&key, &Provenance::default(), &[7_u32, 7, 7])
        .unwrap();
    writer.commit().unwrap();
    drop(writer);
    let file = Container::open(everygraph_io::MmapSource::open(&path).unwrap()).unwrap();
    assert_eq!(file.results().unwrap().len(), 1);
    drop(file);
    let doc = document(&run(
        &dir,
        &["run", "degrees", "g.eg", "--json", "--top", "100"],
    ));
    assert_eq!(doc["cached"], false, "{doc}");
    assert_eq!(doc["rows_total"], 8);
    assert!(
        doc["rows"].as_array().unwrap().iter().all(|r| r[1] != 7),
        "{doc}"
    );
}

/// The standard output of the command run with `args` in `dir`, its exit status and
/// the most anonymous memory it held, sampled from `/proc` (the mapped graph file is the
/// page cache's).
#[cfg(target_os = "linux")]
fn anonymous_peak(dir: &Path, args: &[&str]) -> (Vec<u8>, Option<i32>, u64) {
    use std::io::Read;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_everygraph"))
        .current_dir(dir)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let status = format!("/proc/{}/status", child.id());
    let mut peak = 0_u64;
    let mut out = Vec::new();
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        stdout.read_to_end(&mut out).unwrap();
        out
    });
    while child.try_wait().unwrap().is_none() {
        if let Ok(s) = std::fs::read_to_string(&status) {
            let anon = |key: &str| {
                s.lines()
                    .find(|l| l.starts_with(key))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|kb| kb.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            peak = peak.max(anon("RssAnon:") * 1024);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let out = reader.join().unwrap();
    (out, child.wait().unwrap().code(), peak)
}

/// A table far longer than the rows in flight, piped and as the rows of the result
/// document, is printed within the budget.
#[cfg(target_os = "linux")]
#[test]
fn a_piped_table_is_printed_within_the_budget() {
    let dir = dir("commands", "piped-budget");
    // A path of 400,000 nodes: its table in text is far more than the rows in flight.
    let mut text = String::new();
    for i in 0..400_000_u32 {
        text.push_str(&format!("{i} {}\n", i + 1));
    }
    std::fs::write(dir.join("p.txt"), text).unwrap();
    assert_eq!(
        run(&dir, &["ingest", "p.txt", "--undirected"])
            .status
            .code(),
        Some(0)
    );
    let piped = ["run", "degrees", "p.eg", "-m", "60MB", "-t", "1"];
    let (out, status, peak) = anonymous_peak(&dir, &piped);
    assert_eq!(status, Some(0));
    assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 400_002);
    assert!(
        peak < 60_000_000,
        "{peak} bytes of anonymous memory, budget 60 MB"
    );
    // Every row in the result document, ranked.
    let json = [&piped[..], &["--json", "--top", "400001"]].concat();
    let (out, status, peak) = anonymous_peak(&dir, &json);
    assert_eq!(status, Some(0));
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["rows"].as_array().unwrap().len(), 400_001);
    assert!(
        peak < 60_000_000,
        "{peak} bytes of anonymous memory, budget 60 MB"
    );
}

#[test]
fn identifiers_that_need_quoting_round_trip_through_csv_and_json() {
    let dir = dir("commands", "quoting");
    let names = ["a,b", "c\"d", "e\\f", "x y"];
    let mut text = String::from("from\tto\n");
    text.push_str(&format!(
        "{}\t{}\n{}\t{}\n",
        names[0], names[1], names[2], names[3]
    ));
    std::fs::write(dir.join("q.tsv"), text).unwrap();
    let out = run(
        &dir,
        &["ingest", "q.tsv", "--ids", "string", "--undirected"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        run(&dir, &["run", "degrees", "q.eg", "-o", "d.csv"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run(&dir, &["run", "degrees", "q.eg", "-o", "d.json"])
            .status
            .code(),
        Some(0)
    );
    let csv = std::fs::read_to_string(dir.join("d.csv")).unwrap();
    let mut seen = BTreeSet::new();
    for line in csv.lines().skip(1) {
        let (node, degree) = line.rsplit_once(',').unwrap();
        let node = match node.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
            Some(quoted) => quoted.replace("\"\"", "\""),
            None => node.to_owned(),
        };
        assert_eq!(degree, "1");
        seen.insert(node);
    }
    assert_eq!(seen, names.iter().map(|n| (*n).to_owned()).collect());
    let json: Value = serde_json::from_slice(&std::fs::read(dir.join("d.json")).unwrap()).unwrap();
    let from_json: BTreeSet<String> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["node"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(from_json, seen);
}

/// The graph `name` of `dir` with three nodes, keyed `keys` from a column of type
/// `column`, and one edge between the first two.
fn keyed_graph(
    dir: &Path,
    name: &str,
    column: everygraph_ingest::ids::IdColumnType,
    keys: [everygraph_ingest::ids::Key<'static>; 3],
) -> std::path::PathBuf {
    use everygraph_core::{Budget, ByteSource, Memory, MemorySource};
    use everygraph_format::adjacency::encode;
    use everygraph_format::container::{Kind, Provenance, Writer};
    use everygraph_format::identity;
    use everygraph_ingest::ids::{
        Batches, BuildOptions, DictionaryError, IdColumnType, Key, KeySource, Keys, MemoryScratch,
        build_dictionary,
    };
    struct Three(IdColumnType, [Key<'static>; 3]);
    impl KeySource for Three {
        fn column(&self) -> IdColumnType {
            self.0
        }
        fn chunks(&self) -> usize {
            1
        }
        fn read_chunk(&self, _: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
            for (i, k) in self.1.iter().enumerate() {
                let end;
                let key = match k {
                    Key::Int(v) => Keys::Int(std::slice::from_ref(v)),
                    Key::UInt(v) => Keys::UInt(std::slice::from_ref(v)),
                    Key::Bytes(bytes) => {
                        end = [bytes.len()];
                        Keys::Bytes {
                            bytes,
                            first: 0,
                            ends: &end,
                        }
                    }
                };
                f(i as u64, &[key])?;
            }
            Ok(())
        }
    }
    let e = encode(&[0, 1, 2, 2], &[1, 0]).unwrap();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let mut record = Provenance {
        engine: "everygraph test".into(),
        operation: "ingest".into(),
        parameters: [
            ("directed", "false"),
            ("self_loops", "drop"),
            ("counts.edges", "1"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into_iter()
        .collect(),
        ..Provenance::default()
    };
    for (name, kind, bytes) in [
        (
            "adjacency.out.index",
            Kind::ADJACENCY_INDEX,
            e.index.as_bytes(),
        ),
        ("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data[..]),
    ] {
        w.add_section(name, kind, bytes, None).unwrap();
    }
    // The graph identity, as the build records it.
    let digests = identity::compute(w.sink(), w.entries(), (false, false), &Memory::unlimited());
    record.parameters.extend(digests.unwrap().parameters());
    w.add_provenance("provenance/ingest", &record).unwrap();
    for name in ["adjacency.out.index", "adjacency.out.data"] {
        w.set_provenance(name, Some("provenance/ingest")).unwrap();
    }
    let budget = Budget::unlimited();
    let built = build_dictionary(
        &Three(column, keys),
        &BuildOptions::default(),
        &budget,
        &MemoryScratch,
    )
    .unwrap();
    for (name, section) in built.dictionary.sections() {
        let mut bytes = vec![0; usize::try_from(section.len()).unwrap()];
        section.read_at(0, &mut bytes).unwrap();
        w.add_section(name, Kind::ID_DICTIONARY, &bytes, None)
            .unwrap();
    }
    w.commit().unwrap();
    let path = dir.join(name);
    std::fs::write(&path, w.into_sink().into_inner()).unwrap();
    path
}

/// A graph whose identifiers are signed integers: the dictionary of a signed column.
fn signed_graph(dir: &Path) -> std::path::PathBuf {
    use everygraph_ingest::ids::{IdColumnType, Key};
    keyed_graph(
        dir,
        "s.eg",
        IdColumnType::Int { bits: 64 },
        [Key::Int(-5), Key::Int(3), Key::Int(-1)],
    )
}

#[test]
fn piped_values_with_tabs_and_newlines_round_trip() {
    use everygraph_ingest::ids::{IdColumnType, Key};
    let dir = dir("commands", "piped-escape");
    let names = ["a\tb\nc", "d\\t\re", "plain"];
    keyed_graph(&dir, "e.eg", IdColumnType::Utf8, names.map(Key::from));
    let out = run(&dir, &["run", "degrees", "e.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    let unescape = |field: &str| {
        let mut value = String::new();
        let mut chars = field.chars();
        while let Some(c) = chars.next() {
            value.push(if c == '\\' {
                match chars.next() {
                    Some('t') => '\t',
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some('\\') => '\\',
                    other => panic!("{other:?} after a backslash in {field:?}"),
                }
            } else {
                c
            });
        }
        value
    };
    let lines: Vec<&str> = text.lines().collect();
    let width = lines[0].split('\t').count();
    assert_eq!(lines.len(), 1 + names.len(), "{text:?}");
    let mut seen = BTreeSet::new();
    for line in &lines[1..] {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), width, "{line:?}");
        seen.insert(unescape(fields[0]));
    }
    assert_eq!(seen, names.iter().map(|n| (*n).to_owned()).collect());
}

#[test]
fn signed_identifiers_stay_signed_integers() {
    let dir = dir("commands", "signed");
    signed_graph(&dir);
    let doc = document(&run(&dir, &["run", "degrees", "s.eg", "--json"]));
    schema::check("result", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
    let nodes: BTreeSet<i64> = doc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[0].as_i64().unwrap())
        .collect();
    assert_eq!(nodes, BTreeSet::from([-5, -1, 3]), "{doc}");
    assert_eq!(
        run(&dir, &["run", "degrees", "s.eg", "-o", "d.csv"])
            .status
            .code(),
        Some(0)
    );
    let csv = std::fs::read_to_string(dir.join("d.csv")).unwrap();
    assert!(csv.lines().any(|l| l.starts_with("-5,")), "{csv}");
    assert_eq!(
        run(&dir, &["run", "degrees", "s.eg", "-o", "d.parquet"])
            .status
            .code(),
        Some(0)
    );
    let file = std::fs::File::open(dir.join("d.parquet")).unwrap();
    let batch = parquet::arrow::arrow_reader::ParquetRecordBatchReader::try_new(file, 16)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        batch.schema().field(0).data_type(),
        &arrow_schema::DataType::Int64
    );
}

/// Runs `args` in a pseudo-terminal through util-linux `script`, with `env`; returns
/// what the terminal showed, or `None` where `script` is not there.
fn in_terminal(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Option<String> {
    let command = std::iter::once(env!("CARGO_BIN_EXE_everygraph"))
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ");
    let out = Command::new("script")
        .current_dir(dir)
        .args(["-q", "-e", "-c", &command, "/dev/null"])
        .envs(env.iter().copied())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// On a terminal the rows are aligned, their decimals chosen from the values of every
/// row shown, 8 bytes a row (`table::printing_bytes`): with `--top` past 2^19 rows those
/// take more than a batch of rows, and the plan counts them; piped, a batch.
#[test]
fn a_plan_on_a_terminal_counts_the_values_of_every_row_shown() {
    let dir = dir("commands", "aligned");
    let n = 1_u64 << 20;
    let text: String = (0..n).map(|i| format!("{i} {}\n", (i + 1) % n)).collect();
    std::fs::write(dir.join("g.txt"), text).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let call = [
        "run",
        "degrees",
        "g.eg",
        "--top",
        &n.to_string(),
        "--dry-run",
    ];
    let rows = |plan: &str| {
        let line = plan.lines().find(|l| l.trim_start().starts_with("rows "));
        line.map(|l| l.split_whitespace().skip(1).collect::<Vec<_>>().join(" "))
    };
    // A batch of 2^14 rows of 256 bytes and the order of every row: 4 MiB and 8 MiB.
    let piped = stdout(&run(&dir, &call));
    assert_eq!(rows(&piped).as_deref(), Some("12.6 MB"), "{piped}");
    let Some(shown) = in_terminal(&dir, &call, &[("TERM", "dumb")]) else {
        eprintln!("no `script` here: the terminal plan was not checked");
        return;
    };
    // The values of every row, 8 MiB, in place of the batch.
    assert_eq!(rows(&shown).as_deref(), Some("16.8 MB"), "{shown}");
}

#[test]
fn progress_is_plain_in_a_terminal_under_term_dumb_and_with_progress_plain() {
    let dir = dir("commands", "terminal");
    std::fs::write(dir.join("g.txt"), EDGES).unwrap();
    let ingest = ["ingest", "g.txt", "--undirected", "--overwrite"];
    let utf8 = [("LANG", "C.UTF-8"), ("TERM", "xterm-256color")];
    let Some(bars) = in_terminal(&dir, &ingest, &utf8) else {
        eprintln!("no `script` here: the terminal test did not run");
        return;
    };
    assert!(bars.contains('█'), "a terminal shows bars: {bars}");
    let mut plain_args = ingest.to_vec();
    plain_args.push("--progress=plain");
    let dumb = [("LANG", "C.UTF-8"), ("TERM", "dumb")];
    for (args, env) in [(&ingest[..], &dumb[..]), (&plain_args[..], &utf8[..])] {
        let shown = in_terminal(&dir, args, env).unwrap();
        let progress: Vec<&str> = shown
            .lines()
            .filter(|l| {
                ["  reading", "  identifiers", "  building", "  checking"]
                    .iter()
                    .any(|p| l.starts_with(p))
            })
            .collect();
        assert_eq!(progress.len(), 4, "{shown}");
        for line in progress {
            assert!(line.is_ascii() && !line.contains('#'), "{line:?}");
            assert!(
                !line.trim_end_matches('\r').contains('\r'),
                "nothing is redrawn: {line:?}"
            );
            assert!(!line.contains('\u{1b}'), "{line:?}");
        }
    }
}

/// `text` with what changes from run to run masked: times, dates and ages; and in
/// `info` the size of a kept result, which holds the figures of its run (the threads,
/// the memory, the nanoseconds) in as many digits as they take.
fn masked(text: &str) -> String {
    let mut out = String::new();
    let mut computed = false;
    for line in text.lines() {
        computed = line.starts_with("  computed so far") || (computed && line.starts_with("    "));
        let mut words: Vec<String> = Vec::new();
        let tokens: Vec<&str> = line.split(' ').collect();
        let mut sized = false;
        let mut i = 0;
        while i < tokens.len() {
            let t = tokens[i];
            let unit = tokens.get(i + 1).copied().unwrap_or("");
            if computed && !sized && t.parse::<f64>().is_ok() && ["B", "kB", "MB"].contains(&unit) {
                words.push("<kept>".into());
                sized = true;
                i += 2;
                continue;
            }
            if t.parse::<f64>().is_ok() && ["ms", "s", "min", "h"].contains(&unit) {
                words.push("<time>".into());
                i += 2;
                while tokens.get(i).is_some_and(|t| t.parse::<f64>().is_ok())
                    && ["s", "min"].contains(&tokens.get(i + 1).copied().unwrap_or(""))
                {
                    i += 2;
                }
                continue;
            }
            if t.len() == 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
                words.push("<date>".into());
            } else if t == "just" && unit == "now" {
                words.push("<age>".into());
                i += 1;
            } else {
                words.push(t.to_owned());
            }
            i += 1;
        }
        out.push_str(words.join(" ").trim_end());
        out.push('\n');
    }
    out
}

/// Compares `md` with the stored transcripts `name`, which `EVERYGRAPH_BLESS=1`
/// writes again, and checks them against the terminal rules.
fn golden(name: &str, md: &str) {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("EVERYGRAPH_BLESS").is_some() {
        std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
        std::fs::write(&golden, md).unwrap();
    }
    // A checkout may have written the file with CRLF line ends (Windows).
    let stored = std::fs::read_to_string(&golden)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert_eq!(
        md, stored,
        "run with EVERYGRAPH_BLESS=1 to write the new transcripts"
    );
    let checker =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/tools/check_transcripts.py");
    if let Ok(out) = Command::new("python3").arg(&checker).arg(&golden).output() {
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    }
}

const PREAMBLE: &str = "# Golden transcripts of the command\n\nWritten by `tests/all/commands.rs` \
     (`EVERYGRAPH_BLESS=1` writes them again); checked by\n\
     `docs/tools/check_transcripts.py`. Times, dates, ages and the sizes of kept\n\
     results (the figures of their runs) are masked. The plans count pages of 16 KiB\n\
     on every platform.\n";

/// The page the transcripts' plans count: macOS arm64's, the largest of the platforms,
/// set on every one, so that no transcript holds a figure of the host it ran on.
const PAGE: (&str, &str) = (everygraph_host::TEST_PAGE_VARIABLE, "16384");

#[test]
fn golden_transcripts() {
    let dir = graph("commands", "golden");
    // A graph with a weight column.
    let rows = "from,to,amount\na,b,1\nb,c,3\nc,a,2\nc,d,5\nd,e,9\n";
    std::fs::write(dir.join("w.csv"), rows).unwrap();
    let out = run(
        &dir,
        &["ingest", "w.csv", "--undirected", "--weight", "amount"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let sessions: &[&[&str]] = &[
        &["run", "components", "g.eg"],
        &["run", "components", "g.eg", "--top", "2"],
        &["run", "triangles", "g.eg", "--top", "4"],
        &["run", "pagerank", "g.eg", "--top", "3"],
        &["run", "pagerank", "g.eg", "--top", "3"],
        &["run", "kcore", "g.eg", "--out", "core.csv"],
        &["run", "bfs", "g.eg", "a", "--top", "4"],
        &["run", "bfs", "g.eg", "zz"],
        &["info", "g.eg"],
        &["export", "g.eg", "--out", "edges.csv", "--topology-only"],
        &["compact", "g.eg"],
        &["run", "pagerank", "g.eg", "--max-hops", "3"],
        &["explain", "components", "g.eg", "--memory", "1GB"],
        &["explain", "communities", "g.eg", "--memory", "1GB"],
        // The bare name is the default call, also beside no other result.
        &["run", "pagerank", "w.eg", "--top", "3", "--no-weight"],
        &["info", "w.eg"],
        &["run", "pagerank", "w.eg", "--top", "3"],
        &["info", "w.eg"],
        &["run", "pagerank", "w.eg", "--weight", "amunt"],
    ];
    let mut md = format!("{PREAMBLE}Piped: standard output, then standard error.\n");
    for args in sessions {
        let out = run_with(&dir, args, &[PAGE]);
        md.push_str(&format!("\n```console\n$ everygraph {}\n", args.join(" ")));
        md.push_str(&masked(&stdout(&out)));
        md.push_str(&masked(&stderr(&out)));
        md.push_str(&format!("$ echo $?\n{}\n```\n", out.status.code().unwrap()));
    }
    golden("piped.md", &md);

    // On a terminal, with TERM=dumb: no colour, Unicode, aligned tables (§ 5.3).
    let terminal: &[&[&str]] = &[
        &["run", "pagerank", "g.eg", "--top", "3"],
        &["run", "components", "g.eg", "--top", "2"],
        &["run", "bfs", "g.eg", "a", "--top", "4"],
        &["run", "bfs", "g.eg", "a"],
        // A result that is never kept, weighed by a column.
        &["run", "communities", "w.eg", "--top", "3"],
        &["info", "g.eg"],
        &["explain", "components", "g.eg", "--memory", "1GB"],
        &["run", "degrees", "w.eg", "--top", "3"],
        &["run", "pagerank", "w.eg", "--top", "3", "--no-weight"],
        &["run", "pagerank", "w.eg", "--memory", "1GB", "--dry-run"],
    ];
    let env = [("LANG", "C.UTF-8"), ("TERM", "dumb"), PAGE];
    let mut md = format!("{PREAMBLE}On a terminal under `TERM=dumb`: no colour.\n");
    for args in terminal {
        let Some(shown) = in_terminal(&dir, args, &env) else {
            eprintln!("no `script` here: the terminal transcripts were not checked");
            return;
        };
        md.push_str(&format!("\n```console\n$ everygraph {}\n", args.join(" ")));
        md.push_str(&masked(&shown.replace('\r', "")));
        md.push_str("```\n");
    }
    golden("terminal.md", &md);
}

#[test]
fn a_reader_that_closes_the_pipe_ends_the_command_quietly() {
    use std::io::Read;
    let dir = dir("commands", "closed-pipe");
    let mut text = String::new();
    for i in 0..100_000_u32 {
        text.push_str(&format!("{i} {}\n", i + 1));
    }
    std::fs::write(dir.join("p.txt"), text).unwrap();
    assert_eq!(
        run(&dir, &["ingest", "p.txt", "--undirected"])
            .status
            .code(),
        Some(0)
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
        .current_dir(&dir)
        .args(["run", "degrees", "p.eg"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // As `head -1` does: read the first line, then close the pipe.
    let mut first = [0_u8; 64];
    let n = child.stdout.take().unwrap().read(&mut first).unwrap();
    assert!(n > 0);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(out.stderr.is_empty(), "{}", stderr(&out));
}

/// C-7 and § 5.4 for `run`: SIGINT or SIGTERM while a whole-graph algorithm runs
/// stops it with 130 or 143, the stop block and the stop document; nothing is kept, and
/// the graph file is unchanged. The signal is sent once the plan block is shown.
#[cfg(unix)]
#[test]
fn an_interrupted_run_stops_cleanly_and_keeps_nothing() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    let dir = graph("commands", "interrupted");
    let before = std::fs::read(dir.join("g.eg")).unwrap();
    for (signal, status, first) in [
        ("INT", 130, "Stopped at your request, during pagerank."),
        ("TERM", 143, "Stopped by a signal, during pagerank."),
    ] {
        // A bound of 10^8 iterations makes the run long (P-3), and no tolerance
        // ends it early.
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args([
                "run",
                "pagerank",
                "g.eg",
                "--max-iter",
                "100000000",
                "--tol",
                "0",
            ])
            .args(["--memory", "1GB", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut err = BufReader::new(child.stderr.take().unwrap());
        let mut text = String::new();
        loop {
            let mut line = String::new();
            assert!(
                err.read_line(&mut line).unwrap() > 0,
                "no plan block: {text}"
            );
            text.push_str(&line);
            if line.starts_with("  needs ") {
                break;
            }
        }
        let kill = Command::new("kill")
            .args([&format!("-{signal}"), &child.id().to_string()])
            .status();
        assert!(kill.unwrap().success());
        err.read_to_string(&mut text).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{text}");
        assert!(
            text.contains(&format!("{first}\n\n  kept      nothing\n")),
            "{text}"
        );
        assert!(
            text.contains("  written   nothing: g.eg is unchanged\n"),
            "{text}"
        );
        let doc = document(&output);
        schema::check("stop", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
        assert_eq!(doc["operation"], "pagerank");
        assert_eq!(doc["stopped"]["kept"], serde_json::json!([]));
        // The whole call, on both surfaces.
        let resume = &doc["stopped"]["resume"];
        assert_eq!(
            resume["python"],
            r#"g.pagerank(max_iter=100000000, tol=0.0, memory="1GB")"#
        );
        assert_eq!(
            resume["command"],
            "everygraph run pagerank g.eg --max-iter 100000000 --tol 0 --memory 1GB --json"
        );
        assert_eq!(std::fs::read(dir.join("g.eg")).unwrap(), before);
    }
}

/// Starts the command in `dir` with `args`, its standard streams piped.
#[cfg(unix)]
fn spawn(dir: &Path, args: &[&str]) -> std::process::Child {
    use std::process::Stdio;
    Command::new(env!("CARGO_BIN_EXE_everygraph"))
        .current_dir(dir)
        .args(args)
        .env_remove("EVERYGRAPH_MEMORY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Sends SIGINT to `child`.
#[cfg(unix)]
fn interrupt(child: &std::process::Child) {
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    assert!(kill.unwrap().success());
}

/// Makes a named pipe at `path`.
#[cfg(unix)]
fn fifo(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
}

/// Takes a lease on the file `name` of `dir`: the kernel holds whoever opens it until the
/// child ends, or its limit for a lease (45 seconds, if it was not changed) is over. `None`
/// where there is no `python3`.
#[cfg(target_os = "linux")]
fn lease(dir: &Path, name: &str) -> Option<std::process::Child> {
    use std::io::Read;
    use std::process::Stdio;
    let take = "import fcntl, signal, sys\n\
                signal.signal(signal.SIGIO, signal.SIG_IGN)\n\
                held = open(sys.argv[1], 'r+b')\n\
                fcntl.fcntl(held, fcntl.F_SETLEASE, fcntl.F_WRLCK)\n\
                print('held', flush=True)\n\
                sys.stdin.read()";
    let mut child = Command::new("python3")
        .current_dir(dir)
        .args(["-c", take, name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut said = [0; 4];
    let held = child.stdout.as_mut().unwrap().read_exact(&mut said);
    assert!(held.is_ok(), "no lease on {name}");
    Some(child)
}

/// C-7 and § 5.4 at each stage of `run` and `explain` that waits on a file: opening the
/// graph (also for a dry run and `explain`), held there by a lease; writing `--out` once the
/// result is kept, held there by a named pipe; and the rows printed into a pipe nobody reads,
/// which a stop cuts short with no block. Each stop exits with 130.
#[cfg(unix)]
#[test]
fn a_run_stops_at_each_stage_with_its_block() {
    use std::io::Read;
    let dir = dir("commands", "stages");

    // Opening the graph: nothing is changed. Linux says where a process waits.
    #[cfg(target_os = "linux")]
    for args in [
        &["run", "pagerank", "f.eg", "--json"][..],
        &["run", "pagerank", "f.eg", "--dry-run", "--json"],
        &["explain", "pagerank", "f.eg", "--json"],
    ] {
        std::fs::write(dir.join("f.eg"), "").unwrap();
        let Some(mut lease) = lease(&dir, "f.eg") else {
            eprintln!("no python3 here: the opening of the graph was not held");
            break;
        };
        let child = spawn(&dir, args);
        let wchan = format!("/proc/{}/wchan", child.id());
        let opening = (0..10_000_000).find(|_| {
            std::thread::yield_now();
            std::fs::read_to_string(&wchan).is_ok_and(|w| w == "__break_lease")
        });
        assert!(opening.is_some(), "{args:?} never waited to open the graph");
        interrupt(&child);
        let out = child.wait_with_output().unwrap();
        lease.kill().unwrap();
        lease.wait().unwrap();
        let text = stderr(&out);
        assert_eq!(out.status.code(), Some(130), "{args:?}: {text}");
        assert!(
            text.contains("Stopped at your request, during pagerank.\n"),
            "{text}"
        );
        assert!(
            text.contains("  written   nothing: f.eg is unchanged\n"),
            "{text}"
        );
        let doc = document(&out);
        schema::check("stop", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
        assert_eq!(doc["stopped"]["written"], serde_json::json!([]));
    }

    // A path of 100,000 nodes: its rows are far more than a pipe holds.
    let path: String = (0..100_000).map(|i| format!("{i} {}\n", i + 1)).collect();
    std::fs::write(dir.join("p.txt"), path).unwrap();
    let out = run(&dir, &["ingest", "p.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    // Writing --out, once the result is kept: the block says so, and names the
    // partial file to delete.
    fifo(&dir.join("rows.csv.partial"));
    let args = ["run", "components", "p.eg", "--out", "rows.csv", "--json"];
    let mut child = spawn(&dir, &args);
    // The command opens the partial file before the work, to see that it can, and again to
    // write it: the first bytes say that it writes, and half of the file that its first
    // rows are counted. It then waits for room in the pipe.
    let mut reader = std::fs::File::open(dir.join("rows.csv.partial")).unwrap();
    let (mut read, mut bytes) = (0, vec![0; 1 << 16]);
    while read < 400_000 {
        assert!(child.try_wait().unwrap().is_none(), "nothing was written");
        read += reader.read(&mut bytes).unwrap();
        std::thread::yield_now();
    }
    interrupt(&child);
    let out = child.wait_with_output().unwrap();
    drop(reader);
    let text = stderr(&out);
    assert_eq!(out.status.code(), Some(130), "{text}");
    for line in [
        "Stopped at your request, during writing.\n",
        "  kept      components\n",
        "  written   components kept in p.eg; no rows.csv yet\n",
        "  discard:   delete rows.csv.partial\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
    let doc = document(&out);
    schema::check("stop", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
    assert_eq!(doc["stopped"]["written"], serde_json::json!(["p.eg"]));
    assert_eq!(doc["stopped"]["partial"], "rows.csv.partial");
    assert_eq!(doc["stopped"]["during"], "writing");
    let part = doc["stopped"]["fraction"].as_f64().unwrap();
    assert!(part > 0.0 && part < 1.0, "{doc}");
    std::fs::remove_file(dir.join("rows.csv.partial")).unwrap();
    // The result is kept: the next run is served from the file.
    let out = run(&dir, &["run", "components", "p.eg", "--json", "--top", "1"]);
    assert_eq!(document(&out)["cached"], true);

    // Printing the rows into a pipe nobody reads: they are cut short, with no block. The
    // pipe stays full, so the call is still printing when its watch sees the signal.
    let mut child = spawn(&dir, &["run", "kcore", "p.eg"]);
    let mut first = [0_u8; 1];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
    interrupt(&child);
    let status = child.wait().unwrap();
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert_eq!(status.code(), Some(130), "{said}");
    assert!(!said.contains("Stopped"), "{said}");
}

/// A run whose counted work reaches `B_PLAN` prints its plan block and then its phase
/// line on standard error, as Python does; a short one prints neither (P-3).
#[test]
fn a_long_run_prints_its_plan_block_first() {
    let dir = graph("commands", "long");
    let short = run(&dir, &["run", "pagerank", "g.eg", "--memory", "1GB"]);
    assert_eq!(short.status.code(), Some(0), "{}", stderr(&short));
    assert!(!stderr(&short).contains("  plan "), "{}", stderr(&short));
    // A bound of 10^8 passes over the edges: long, though it converges at once.
    let args = [
        "run",
        "pagerank",
        "g.eg",
        "--max-iter",
        "100000000",
        "--memory",
        "1GB",
    ];
    let long = run(&dir, &args);
    assert_eq!(long.status.code(), Some(0), "{}", stderr(&long));
    let text = stderr(&long);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("g.eg"), "{text}");
    let labels: Vec<&str> = lines[2..6].iter().map(|l| &l[..12]).collect();
    assert_eq!(
        labels,
        [
            "  machine   ",
            "  budget    ",
            "  plan      ",
            "  needs     "
        ],
        "{text}"
    );
    assert!(lines[6].trim_start().starts_with("pagerank "), "{text}");
}
