// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph ingest` as a user runs it: the file it makes, the same graph at any
//! thread count and budget, refusals before any work, and hard stops that leave no
//! damaged graph behind (`docs/ux-contract.md` P-1, P-5, P-16, C-1, C-9, § 6.4).

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};

use everygraph_format::container::{Container, Kind};
use everygraph_io::MmapSource;

use crate::support::{self, dir, run, schema, stderr, stdout};

/// Rows with loops, repeats in both directions and a few hubs.
fn edges(rows: u64) -> String {
    let mut text = String::new();
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    for i in 0..rows {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let u = if i % 5 == 0 { x % 7 } else { x % 20_000 };
        let v = (x >> 24) % 20_000;
        text.push_str(&format!("{u} {v}\n"));
        if i % 17 == 0 {
            text.push_str(&format!("{v} {u}\n"));
        }
    }
    text
}

/// The sections that make the graph, by name, with their kind and hash: everything
/// but the provenance, which holds times.
fn graph_sections(path: &Path) -> Vec<(String, u32, [u8; 32])> {
    let file = Container::open(MmapSource::open(path).unwrap()).unwrap();
    file.verify_all().unwrap();
    file.entries()
        .iter()
        .filter(|e| e.kind != Kind::PROVENANCE)
        .map(|e| (e.name.to_string(), e.kind.code(), e.hash))
        .collect()
}

/// Nothing but the input, and the graph when `graph` is given, is in `dir`.
fn only(dir: &Path, expected: &[&str]) {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut expected: Vec<String> = expected.iter().map(|&s| s.to_owned()).collect();
    expected.sort();
    assert_eq!(names, expected);
}

/// The name of the scratch directory a job left in `dir`.
fn scratch_of(dir: &Path) -> String {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with(".everygraph-"))
        .expect("a job that kept its work")
}

#[test]
fn ingest_writes_a_graph_and_says_so() {
    let dir = dir("ingest", "writes");
    std::fs::write(dir.join("edges.txt"), edges(2_000)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        out.stdout.is_empty(),
        "the result goes to standard error (S-1)"
    );
    let text = stderr(&out);
    assert!(text.contains("ok edges.eg | "), "{text}");
    // The hint is a command that runs (G-13).
    let next = text
        .lines()
        .find_map(|l| l.strip_prefix("  next: everygraph "))
        .unwrap_or_else(|| panic!("{text}"));
    assert_eq!(next, "info edges.eg");
    let hinted = run(&dir, &next.split(' ').collect::<Vec<_>>());
    assert_eq!(hinted.status.code(), Some(0), "{}", stderr(&hinted));
    for phase in ["reading", "identifiers", "building", "checking"] {
        assert!(text.contains(&format!("  {phase} ")), "{text}");
    }
    assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    only(&dir, &["edges.eg", "edges.txt"]);
    assert!(!graph_sections(&dir.join("edges.eg")).is_empty());

    // With --json, standard output is one file document (S-2, G-20).
    let out = run(
        &dir,
        &[
            "ingest",
            "edges.txt",
            "--json",
            "--out",
            "again.eg",
            "--memory",
            "256MB",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(document["operation"], "ingest");
    assert_eq!(document["made"]["path"], "again.eg");
    let counts = &document["counts"];
    let dropped = &document["dropped"];
    let rows = counts["rows"].as_u64().unwrap();
    let sum = counts["edges"].as_u64().unwrap()
        + dropped["self_loops"].as_u64().unwrap_or(0)
        + dropped["duplicates"].as_u64().unwrap_or(0)
        + counts["merged"].as_u64().unwrap();
    assert_eq!(rows, sum);
    // What it wrote: the graph and the dictionary, per edge, and each phase's write rate.
    schema::check("file", &document).unwrap();
    // What was measured of the build, as a result's `meta.run`: its budget's peak within
    // the budget, and what the counted allocator held beyond the ledger.
    let facts = &document["run"];
    let peak = facts["peak_memory_bytes"].as_u64().unwrap();
    assert!(peak > 0 && peak <= 256_000_000, "{facts}");
    let reserved: u64 = facts["reserved_bytes"]
        .as_object()
        .unwrap()
        .values()
        .map(|b| b.as_u64().unwrap())
        .max()
        .unwrap();
    assert!(reserved <= peak, "{facts}");
    assert!(facts["untracked_peak_bytes"].is_u64(), "{facts}");
    assert!(facts["threads"].as_u64().unwrap() >= 1, "{facts}");
    support::ran_on(facts);
    assert!(facts["system"]["scratch_fs"].is_string() || !cfg!(target_os = "linux"));
    let written = &document["written"];
    let bytes = written["bytes"].as_u64().unwrap();
    let edges = counts["edges"].as_u64().unwrap();
    let per_edge = written["bytes_per_edge"].as_f64().unwrap();
    assert!((per_edge - bytes as f64 / edges as f64).abs() <= 1e-9 * per_edge);
    let phases = written["phases"].as_array().unwrap();
    let names: Vec<&str> = phases
        .iter()
        .map(|p| p["phase"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["identifiers", "building"]);
    assert!(phases[1]["bytes"].as_u64().unwrap() >= document["made"]["bytes"].as_u64().unwrap());
    let total: u64 = phases.iter().map(|p| p["bytes"].as_u64().unwrap()).sum();
    assert_eq!(total, bytes);
    for p in phases {
        let (b, s) = (p["bytes"].as_u64().unwrap(), p["seconds"].as_f64().unwrap());
        if s > 0.0 {
            let rate = p["bytes_per_second"].as_f64().unwrap();
            assert!((rate - b as f64 / s).abs() <= 1e-9 * rate, "{p}");
        }
    }
}

#[test]
fn the_graph_does_not_depend_on_threads_or_the_budget() {
    let dir = dir("ingest", "threads");
    // More than three blocks of 4 MiB of text.
    let text = edges(1_400_000);
    assert!(text.len() > 3 * (4 << 20));
    std::fs::write(dir.join("edges.txt"), text).unwrap();
    // At this budget the plan, which spills less readily than the build, spills: 30 MB
    // for the build beside the reserve of two threads (`docs/ux-contract.md` P-21).
    let small = "50MB";
    let out = run(
        &dir,
        &[
            "ingest",
            "edges.txt",
            "--threads",
            "2",
            "--memory",
            small,
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["regime"]["name"], "on_disk", "{plan}");
    let mut seen = Vec::new();
    for (threads, memory) in [("1", "2GB"), ("3", "2GB"), ("8", "2GB"), ("2", small)] {
        let name = format!("t{threads}-{memory}.eg");
        let out = run(
            &dir,
            &[
                "ingest",
                "edges.txt",
                "--threads",
                threads,
                "--memory",
                memory,
                "--out",
                &name,
            ],
        );
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        seen.push(graph_sections(&dir.join(&name)));
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn a_budget_that_cannot_hold_the_build_is_refused_before_any_work() {
    let dir = dir("ingest", "refused");
    std::fs::write(dir.join("edges.txt"), edges(1_000)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt", "--memory", "1MB", "--json"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    let text = stderr(&out);
    assert!(text.contains("Not enough memory for this step."), "{text}");
    assert!(text.trim_end().ends_with("Nothing was written."), "{text}");
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(document["error"], "InsufficientBudget");
    schema::check("error", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
    assert_eq!(document["budget_bytes"], 1_000_000);
    only(&dir, &["edges.txt"]);
}

/// Files of 250,000 rows of distinct identifiers (`a.txt`), and 250,000 rows followed by 1,500,000 of
/// one source, whose list only the cut knows (`hub.txt`), in `dir`.
fn wide_and_hub(dir: &Path) {
    let wide = (0..250_000_u64).map(|i| format!("{i} {}\n", i + 1_000_000));
    std::fs::write(dir.join("a.txt"), wide.collect::<String>()).unwrap();
    let hub = (0..250_000_u64)
        .map(|i| format!("{} {}\n", i % 100_000, (i * 7_919 + 1) % 100_000))
        .chain((0..1_500_000).map(|i| format!("0 {}\n", i % 100_000)));
    std::fs::write(dir.join("hub.txt"), hub.collect::<String>()).unwrap();
}

/// P-14: `--threads` is the most threads, not a demand. A refusal names the least on one
/// thread and that on all, as budgets, and each completes with the same command as it is
/// typed, on 1 to 8 threads, with the scratch on a disk and in memory. After the read a
/// build of these files is refused once at the most (P-22), with `when: "checkpoint"` and the exact smallest
/// budget: one byte less is refused with the same, and there it goes on from what it kept
/// (C-8), as one from nothing does.
#[test]
fn the_budgets_a_build_names_complete_whatever_the_threads_asked() {
    let dir = dir("ingest", "named-budgets");
    wide_and_hub(&dir);
    let ingest = |file: &str, memory: &str, threads: usize, scratch: &[&str]| {
        let threads = threads.to_string();
        let args = ["ingest", file, "--threads", &threads, "--json"];
        let out = run(&dir, &[&args[..], &["--memory", memory], scratch].concat());
        let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        (out, document)
    };
    let done = |file: &str, memory: &str, threads: usize, scratch: &[&str]| {
        let (out, document) = ingest(file, memory, threads, scratch);
        let status = out.status.code();
        assert_eq!(status, Some(0), "{threads} at {memory}: {}", stderr(&out));
        assert!(document["run"]["threads"].as_u64().unwrap() <= threads as u64);
        std::fs::remove_file(dir.join(file).with_extension("eg")).unwrap();
        document
    };
    // The refusal of `file`, and the budgets that its ways name, as they are typed: that of
    // one thread first, that of all last.
    let refused = |file: &str, memory: &str, threads: usize, scratch: &[&str]| {
        let (out, document) = ingest(file, memory, threads, scratch);
        assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
        schema::check("error", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
        let ways = document["ways_forward"].as_array().unwrap();
        let typed = |w: &serde_json::Value| {
            let budget = w["command"].as_str().unwrap().strip_prefix("--memory ");
            budget.unwrap_or_else(|| panic!("{document}")).to_owned()
        };
        let named: Vec<String> = (ways.iter())
            .filter(|w| !w["needs_bytes"].is_null())
            .map(typed)
            .collect();
        (named, document, stderr(&out))
    };
    #[cfg(target_os = "linux")]
    let shm = InMemory::new("named-budgets");
    #[cfg(target_os = "linux")]
    let in_memory = shm.as_ref().map(|shm| shm.0.to_str().unwrap());
    #[cfg(not(target_os = "linux"))]
    let in_memory = None;
    let in_memory = in_memory.map(|root| vec!["--temp-dir", root]);
    for scratch in std::iter::once(Vec::new()).chain(in_memory) {
        let mut after_read = 0;
        for (file, threads) in [1, 2, 3, 6, 8]
            .map(|t| [("a.txt", t), ("hub.txt", t)])
            .concat()
        {
            let (named, document, _) = refused(file, "1MB", threads, &scratch);
            assert!(document["when"].is_null(), "{document}");
            assert_eq!(named.len(), if threads == 1 { 1 } else { 2 }, "{document}");
            for memory in &named {
                let (out, document) = ingest(file, memory, threads, &scratch);
                if out.status.code() == Some(0) {
                    std::fs::remove_file(dir.join(file).with_extension("eg")).unwrap();
                    continue;
                }
                // The per-node state, or the list of the hub.
                assert_eq!(document["when"], "checkpoint", "{document}");
                after_read += 1;
                let (named, ..) = refused(file, memory, threads, &scratch);
                for memory in &named {
                    done(file, memory, threads, &scratch);
                }
            }
        }
        assert!(after_read >= 5, "{after_read} {scratch:?}");
    }
    let (named, ..) = refused("hub.txt", "1MB", 8, &[]);
    let (_, document, words) = refused("hub.txt", &named[0], 8, &[]);
    assert!(words.contains("Not enough memory to go on."), "{words}");
    let kept = scratch_of(&dir);
    let last = format!(
        "Kept reading, identifiers in {kept}: once there is room, run the same command again."
    );
    let flat = words.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.ends_with(&last), "{words}");
    only(&dir, &["a.txt", "hub.txt", &kept]);
    let smallest = document["smallest_budget_bytes"].as_u64().unwrap();
    let (_, document, _) = refused("hub.txt", &format!("{}B", smallest - 1), 8, &[]);
    assert_eq!(document["smallest_budget_bytes"], smallest, "{document}");
    for kept in [&["reading", "identifiers"][..], &[]] {
        let document = done("hub.txt", &format!("{smallest}B"), 8, &[]);
        assert_eq!(document["kept"], serde_json::json!(kept), "{document}");
    }
    only(&dir, &["a.txt", "hub.txt"]);
}

/// P-22: nodes and a hub that no sample of the input shows, after its middle. An ingest is
/// refused once at each of its two checkpoints, each time before any output, and says what
/// the budget named promises: at the first the least it needs, for only the cut knows the
/// largest lists; at the cut the exact one, which completes with the same command.
#[test]
fn an_ingest_is_refused_once_at_each_checkpoint_and_says_what_each_budget_promises() {
    let dir = dir("ingest", "both-checkpoints");
    let text = (0..2_500_000_u64)
        .map(|i| format!("{} {}\n", i % 1_000, i * 7_919 % 1_000))
        .chain((0..300_000).map(|i| format!("{i} {}\n", i + 1_000_000)))
        .chain((0..1_200_000).map(|i| format!("0 {}\n", i % 100_000)));
    std::fs::write(dir.join("e.txt"), text.collect::<String>()).unwrap();
    let ingest = |memory: &str| {
        let args = ["ingest", "e.txt", "--threads", "4", "--json", "--memory"];
        let out = run(&dir, &[&args[..], &[memory]].concat());
        let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        (out, document)
    };
    let mut memory = "1MB".to_owned();
    let sizes = "The size of the largest lists is known only after them.";
    for (named, note, says) in [
        (
            None,
            "the least it needs (1 thread); the per-node state",
            "",
        ),
        (
            Some("identifiers"),
            "the least it needs (1 thread); the size of the largest lists is known only \
             after the identifiers",
            sizes,
        ),
        (
            Some("exact"),
            "the smallest budget that works for this graph",
            "now counted exactly",
        ),
    ] {
        let (out, document) = ingest(&memory);
        assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
        schema::check("error", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
        assert_eq!(document["cause"]["named"].as_str(), named, "{document}");
        assert_eq!(document["when"] == "checkpoint", named.is_some());
        // `needs_bytes` is of all the threads asked before the read, of one after it.
        let threads = if named.is_some() { 1 } else { 4 };
        assert_eq!(document["cause"]["threads"], threads, "{document}");
        let exact = named == Some("exact");
        assert_eq!(document["smallest_budget_bytes"].is_u64(), exact);
        let why = document["why"].as_str().unwrap();
        assert!(why.contains(says), "{why}");
        assert_eq!(why.contains("needs at least"), says == sizes, "{why}");
        let way = &document["ways_forward"][0];
        assert!(
            way["note"].as_str().unwrap().starts_with(note),
            "{document}"
        );
        // No output; the cut comes after two finished phases, which the next run uses again.
        if exact {
            only(&dir, &["e.txt", &scratch_of(&dir)]);
        } else {
            only(&dir, &["e.txt"]);
        }
        let command = way["command"].as_str().unwrap();
        memory = command.strip_prefix("--memory ").unwrap().to_owned();
    }
    let (out, document) = ingest(&memory);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let kept = serde_json::json!(["reading", "identifiers"]);
    assert_eq!(document["kept"], kept, "{document}");
    only(&dir, &["e.txt", "e.eg"]);
}

/// `n` rows of 1,000 identifiers that are multiples of `step`.
fn among_few(n: u64, step: u64) -> impl Iterator<Item = String> {
    (0..n).map(move |i| format!("{} {}\n", i % 1_000 * step, i * 7_919 % 1_000 * step))
}

/// `--threads` is the most threads (P-14), and the bitmap of integer identifiers grows
/// beside the blocks of them all: a budget that holds it on one thread completes on any
/// number, with the same graph. The identifiers, 100 apart after the start of the input,
/// take far more in the bitmap than its sample shows.
#[test]
fn sparse_integers_complete_on_any_threads_where_one_does() {
    let dir = dir("ingest", "sparse-integers");
    let sparse = (0..260_000_u64).map(|i| format!("{} {}\n", i * 100, i * 100 + 50));
    let text = (among_few(600_000, 50).chain(sparse)).chain(among_few(100_000, 50));
    std::fs::write(dir.join("e.txt"), text.collect::<String>()).unwrap();
    let sections = |memory: &str, threads: &str| {
        let args = ["ingest", "e.txt", "--memory", memory, "--threads", threads];
        let out = run(&dir, &args);
        let status = out.status.code();
        assert_eq!(status, Some(0), "{threads} at {memory}: {}", stderr(&out));
        let sections = graph_sections(&dir.join("e.eg"));
        std::fs::remove_file(dir.join("e.eg")).unwrap();
        sections
    };
    let graph = sections("1GB", "1");
    for memory in ["36MB", "38MB"] {
        for threads in ["1", "4", "8", "16"] {
            let same = sections(memory, threads) == graph;
            assert!(same, "{threads} at {memory}");
        }
    }
}

/// O8 of `design/preview/operations.md`: a build whose budget does not hold the threads
/// asked for says so in its plan and in one line under its result, with what they all need;
/// its document has both numbers. One that runs on all of them says nothing, nor does
/// `--json` on standard error.
#[test]
fn a_build_on_fewer_threads_than_asked_says_so() {
    let dir = dir("ingest", "fewer-threads");
    wide_and_hub(&dir);
    let args = |memory: &'static str| ["ingest", "a.txt", "--memory", memory, "--threads", "8"];
    let ingest = |memory: &'static str, more: &[&str]| {
        let out = run(&dir, &[&args(memory)[..], more].concat());
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let _ = std::fs::remove_file(dir.join("a.eg"));
        let words = stderr(&out);
        (String::from_utf8(out.stdout).unwrap(), words)
    };
    let (plan, _) = ingest("40MB", &["--dry-run", "--json"]);
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    let budget = &plan["budget"];
    let on = budget["threads"].as_u64().unwrap();
    assert!((2..8).contains(&on), "{plan}");
    assert_eq!(budget["threads_asked"], 8, "{plan}");
    let need = budget["threads_asked_need_bytes"].as_u64().unwrap();
    assert!(need > 40_000_000, "{plan}");
    let need = format!("{:.1} MB", need.div_ceil(100_000) as f64 / 10.0);
    let (words, _) = ingest("40MB", &["--dry-run"]);
    let line = format!("\n  threads   {on} of 8 | all 8 need {need}\n");
    assert!(words.contains(&line), "{words}");
    let (_, words) = ingest("40MB", &[]);
    let line = format!("  ran on {on} of 8 threads: all 8 need {need}");
    assert_eq!(words.lines().last(), Some(&*line), "{words}");
    let (document, words) = ingest("40MB", &["--json"]);
    let document: serde_json::Value = serde_json::from_str(&document).unwrap();
    assert_eq!(document["run"]["threads"], on, "{document}");
    assert!(!words.contains("ran on"), "{words}");
    for more in [&[][..], &["--dry-run"]] {
        let (plan, words) = ingest("100MB", more);
        assert!(!(plan + &words).contains("of 8"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_budget_above_the_machine_is_a_usage_error() {
    let dir = dir("ingest", "too-much");
    std::fs::write(dir.join("edges.txt"), edges(10)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt", "--memory", "900TB"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("more than this machine has"));
    only(&dir, &["edges.txt"]);
}

#[test]
fn invalid_rows_are_refused_with_their_lines() {
    let dir = dir("ingest", "invalid");
    std::fs::write(dir.join("edges.txt"), "1 2\n3\n4 5\n").unwrap();
    let out = run(&dir, &["ingest", "edges.txt"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let text = stderr(&out);
    assert!(
        text.contains("Cannot read edges.txt: 1 line is not a valid row."),
        "{text}"
    );
    assert!(text.contains("edges.txt:2"), "{text}");
    only(&dir, &["edges.txt"]);
    // An input that has no rows to name says why.
    std::fs::write(dir.join("cut.gz"), b"\x1f\x8b\x08\x00cut").unwrap();
    let (document, _) = refused(&dir, "cut.gz");
    let reason = document["reason"].as_str().unwrap();
    assert!(reason.starts_with("the gzip data is damaged"), "{reason}");
}

/// The words of a read that the previews of `design/preview/own-data.md` draw: `args` on a
/// file of `text`, its exit status, and what it prints, without its phases, its times and
/// sizes.
#[test]
fn a_file_is_read_and_refused_in_the_words_of_the_previews() {
    let summary = "  edges     undirected (the column names give no direction)\n            \
                   duplicates kept as events | self-loops dropped\n";
    let (integers, text) = ("  ids       integers\n", "  ids       text\n");
    let columns = "  columns   column 1 -> source | column 2 -> target\n";
    let one_set = "  nodes     one set: 1 in column 1 and 1 in column 2 are the same node\n";
    let messages = [
        ("5 6 1.5 7\n6 7 1.5 8\n", "--time 4 --time-unit s", 0, format!(
            "\n{integers}{one_set}{summary}  columns   column 1 -> source | column 2 -> target | \
             column 4 -> time (seconds)\n            ignored: column 3\n\n"
        )),
        // The index that pandas writes: each of its numbers would be a node.
        (",a,b\n0,5,6\n1,6,7\n", "", 0, format!(
            "\n{integers}  nodes     one set: a 1 and b 1 are the same node\n{summary}  \
             columns   a -> source | b -> target | ignored: column 1 (it has no name)\n\n"
        )),
        ("a,b,when\n1,2,1764547200123\n2,3,5\n", "--time 3", 0, format!(
            "\n{integers}  nodes     one set: a 1 and b 1 are the same node\n{summary}  \
             columns   a -> source | b -> target\n            when -> time \
             (whole numbers, as written; a unit: --time-unit ms)\n\n"
        )),
        ("# Directed graph (each unordered pair of nodes is saved once): CollegeMsg.txt\n\
          # Nodes: 2\n1 2\n", "", 0, format!(
            "\n{integers}{one_set}  edges     directed (from the comment # Directed graph)\n            \
             duplicates kept as events | self-loops dropped\n{columns}  comments  \
             2 lines at the head, the first: # Directed graph (each unordered ...\n\n"
        )),
        ("#ai,#ml\na,b\n", "", 0, format!(
            "\n{text}  nodes     one set: \"a\" in column 1 and \"a\" in column 2 are the same \
             node\n{summary}{columns}  comments  1 line at the head: #ai,#ml\n            \
             if it is a row: --no-comments\n\n"
        )),
        ("from,to,value\n1,2,9007199254740993\nx,3,1\n3,3,2\n4,5\n",
         "--weight value --ids uint64 --skip-invalid", 0,
            "  dropped: 2 invalid rows | 1 self-loop\n  weights: 1 of value is above 2^53 in size \
             and was rounded to the nearest\n    number\n  next: ".to_owned()),
        ("from,to,at\n007,2,2024-03-02T11:04:35.1234567Z\n", "--time at --ids int64", 0,
            "  ids: 1 starts with a zero and was read as the integer without it\n  times: 1 of \
             at has a digit beyond a microsecond, which was not kept\n  next: ".to_owned()),
        ("from,to,w,at\n1,2,-9007199254740993,1.5\n2,3,1,1.0000000015\n3,4,9007199254740993,2\n",
         "--weight w --time at --time-unit ns", 0,
            "  weights: 2 of w are above 2^53 in size and were rounded to the nearest number\n  \
             times: 2 of at have a digit beyond a nanosecond, which was not kept\n  next: "
                .to_owned()),
        ("from,to\ncaf\u{fffd},b\nna\u{fffd}f,\u{fffd}\n", "", 0,
            "  names: 3 are not UTF-8, the first at line 2;\n    \
             to convert: iconv -f LATIN1 -t UTF-8 file.csv > NEW\n  next: ".to_owned()),
        ("from,to,when\n1,2,1764547200.123\n", "--time when", 3,
            "error: Cannot read file.csv: when has numbers with a fraction, and no unit.\n\n  \
             file.csv:2 is 1764547200.123.\n\n  Ways forward:\n    --time-unit s           \
             read them as seconds\n    leave out --time when\n\nNothing was written.\n"
                .to_owned()),
        ("from,to,when\n1,2,2024-03-02\n", "--time when --time-unit ms", 3,
            "error: Cannot read file.csv: when has dates, which take no unit.\n\n  Ways \
             forward:\n    leave out --time-unit ms\n\nNothing was written.\n"
                .to_owned()),
        ("0 1 2 3\n1 2\n2 3\n", "", 3,
            "error: Cannot read file.csv: 2 lines are not valid rows.\n\n  file.csv:2    2 \
             fields where the first row has 4\n    1 2\n\n  file.csv:3    2 fields where the \
             first row has 4\n    2 3\n\n  The whole file was checked: 3 lines, 2 of them \
             invalid.\n\n  Ways forward:\n    correct those 2 lines, then run the same command \
             again\n    or, if each line is a node and its neighbours: write one edge in each \
             row\n\nNothing was written.\n"
                .to_owned()),
        ("from,to,value\n1,2,3\n-1,3,n/a\n2,3,1\n", "--weight value --ids uint64", 3,
            "error: Cannot read file.csv: 1 line is not a valid row.\n\n  file.csv:3    from \
             is negative, in a column of unsigned integers\n    -1,3,n/a\n\n  The whole file \
             was checked: 4 lines, 1 of them invalid.\n\n  Ways forward:\n    correct that \
             line, then run the same command again\n    --ids int64             read them as \
             signed integers\n    --skip-invalid          leave it out: the graph has 1 row \
             fewer\n\nNothing was written.\n"
                .to_owned()),
        // The column to leave out is the one that is wrong, and rows are left out only of a table
        // that has others.
        ("from,to,value,at\n1,2,x,1\n2,3,y,2\n", "--weight value --time at", 3,
            "  Ways forward:\n    correct those 2 lines, then run the same command again\n\x20                           a number is \
             read as 1.5\n    or \
             leave out --weight value: those rows are then valid edges\n\nNothing was written.\n"
                .to_owned()),
        ("from,to,value,at\n1,2,3,x\n2,3,4,2\n", "--weight value --time at", 3,
            "    or leave out --time at: line 2 is then a valid edge\n    --skip-invalid          \
             leave it out: the graph has 1 row fewer\n\nNothing was written.\n"
                .to_owned()),
        ("1 2 3\n2 3 4\n", "--weight 7", 3,
            "error: Cannot read file.csv: it has 3 columns, so there is no column 7.\n\n  Ways \
             forward:\n    give a position from 1 to 3\n\nNothing was written.\n"
                .to_owned()),
        ("", "", 3,
            "error: Cannot read file.csv: it is empty: there is no header and no row to read.\n\n  \
             Ways forward:\n    check the step that wrote it\n\nNothing was written.\n"
                .to_owned()),
        ("#ai,#ml\n", "", 3,
            "  It has 1 comment, the first: #ai,#ml\n\n  Ways forward:\n    \
             --no-comments           read every line as a row\n    check the step that wrote \
             it\n".to_owned()),
    ];
    for (n, (text, args, status, expected)) in messages.into_iter().enumerate() {
        let dir = dir("ingest", &format!("as-written-{n}"));
        // A character that no text has stands for one that is not UTF-8.
        let text: Vec<u8> = (text.chars())
            .flat_map(|c| match c {
                '\u{fffd}' => vec![0xe9],
                c => c.to_string().into_bytes(),
            })
            .collect();
        std::fs::write(dir.join("file.csv"), text).unwrap();
        let args: Vec<&str> = (["ingest", "file.csv"].into_iter())
            .chain(args.split_whitespace())
            .collect();
        let out = run(&dir, &args);
        let words = stderr(&out);
        assert_eq!(out.status.code(), Some(status), "{args:?}: {words}");
        assert!(
            words.contains(&expected),
            "{args:?}: {words}\n--- not\n{expected}"
        );
        let json = run(&dir, &[&args[..], &["--json", "--overwrite"]].concat());
        let document: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let kind = if status == 0 { "file" } else { "error" };
        schema::check(kind, &document).unwrap_or_else(|e| panic!("{e}: {document}"));
    }
}

/// What a build left out and changed is in its document and stays in its graph file, where
/// `info` says it; a table with a comment that is not UTF-8 and a wide header has the same.
#[test]
fn what_a_read_left_out_is_kept_with_its_graph() {
    let dir = dir("ingest", "left-out");
    let text = "# a\n# b\nfrom,to,value,at\n1,2,9007199254740993,1.0000001\nx,3,1,1\n3,3,2,2\n";
    std::fs::write(dir.join("t.csv"), text).unwrap();
    let args =
        "ingest t.csv --weight value --time at --time-unit s --ids int64 --skip-invalid --json";
    let args: Vec<&str> = args.split(' ').collect();
    let out = run(&dir, &args);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let made: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let info = run(&dir, &["info", "t.eg", "--json"]);
    let info: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    for document in [&made, &info["build"]] {
        assert_eq!(document["dropped"]["rejected"], 1, "{document}");
        assert_eq!(document["dropped"]["self_loops"], 1, "{document}");
        for count in ["rounded_weights", "truncated_times"] {
            assert_eq!(document["counts"][count], 1, "{count}: {document}");
        }
        assert_eq!(document["counts"]["comments"], 2, "{document}");
    }
    let words = run(&dir, &["info", "t.eg"]);
    let words = String::from_utf8(words.stdout).unwrap();
    let lines = "  dropped   1 invalid row | 1 self-loop\n  comments  2 lines at the head\n";
    assert!(words.contains(lines), "{words}");
}

/// The error document of `ingest FILE` with `--json`, valid by its schema, and the words,
/// the same with and without it; the exit status is 3 and nothing is written.
fn refused(dir: &Path, file: &str) -> (serde_json::Value, String) {
    let before = std::fs::read_dir(dir).unwrap().count();
    let words = run(dir, &["ingest", file]);
    let out = run(dir, &["ingest", file, "--json"]);
    for out in [&words, &out] {
        assert_eq!(out.status.code(), Some(3), "{file}: {}", stderr(out));
    }
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), before, "{file}");
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    schema::check("error", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
    assert_eq!(document["error"], "InvalidInput", "{document}");
    let words = stderr(&words);
    let error = words.find("error: ").unwrap();
    (document, words[error..].to_owned())
}

/// `00100` and `100` are two nodes (U1 of `design/preview/first-use.md`): in the first lines
/// it makes the column text, and the plan says why; after them it is refused with its line
/// and the way, which works; with another invalid row, both ways are given.
#[test]
fn an_identifier_that_starts_with_a_zero_is_kept_or_refused() {
    let dir = dir("ingest", "zeros");
    std::fs::write(
        dir.join("zips.csv"),
        "zip_from,zip_to\n00100,20121\n20121,100\n",
    )
    .unwrap();
    let out = run(&dir, &["ingest", "zips.csv"]);
    let words = stderr(&out);
    assert_eq!(out.status.code(), Some(0), "{words}");
    let ids = "  ids       text (00100 starts with a zero: as an integer it would be 100)\n";
    assert!(words.contains(ids), "{words}");
    assert!(words.contains(" 3 nodes "), "{words}");

    // More lines than those that choose the type, in blocks of their own.
    let many: String = (0..1_000_000).map(|i| format!("{i},{}\n", i + 1)).collect();
    let late = format!("from,to\n{many}7,00100\n");
    std::fs::write(dir.join("late.csv"), &late).unwrap();
    let (document, words) = refused(&dir, "late.csv");
    assert_eq!(
        words,
        "error: Cannot read late.csv: some identifiers do not fit their column.\n\
         \n  late.csv:1000002 00100 starts with a zero: as an integer it would be 100\n  \
         1 identifier in all.\n\
         \n  Ways forward:\n    --ids string            read every identifier as text\n\
         \nNothing was written.\n"
    );
    let problem = &document["problems"][0];
    assert_eq!(problem["line"], 1_000_002, "{document}");
    assert_eq!(problem["column"], "to", "{document}");
    let why = "00100 starts with a zero: as an integer it would be 100";
    assert_eq!(problem["problem"], why, "{document}");
    assert_eq!(document["invalid_rows"], 1, "{document}");
    assert_eq!(document["ways_forward"][0]["command"], "--ids string");

    std::fs::write(dir.join("both.csv"), format!("{late}8,x\n")).unwrap();
    let (document, words) = refused(&dir, "both.csv");
    assert!(words.contains("2 lines are not valid rows."), "{words}");
    let ways: Vec<_> = (document["ways_forward"].as_array().unwrap().iter())
        .map(|way| way["command"].as_str().unwrap())
        .collect();
    assert_eq!(ways[1..], ["--ids string", "--skip-invalid"], "{document}");

    let out = run(&dir, &["ingest", "late.csv", "--ids", "string"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(" 1,000,002 nodes "),
        "{}",
        stderr(&out)
    );
}

/// A Matrix Market file and a KONECT file of two kinds of node are refused before the read
/// (U2 of `design/preview/first-use.md`), whatever their names; what each refusal says to
/// change makes the file one that is read. `% sym` is a comment.
#[test]
fn a_format_that_looks_like_an_edge_list_is_refused_before_the_read() {
    let dir = dir("ingest", "formats");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "rect.mtx",
        "%%MatrixMarket matrix coordinate real general\n4 9 3\n1 2 1\n2 3 1\n4 9 1\n",
    );
    let (document, words) = refused(&dir, "rect.mtx");
    assert_eq!(
        words,
        "error: Cannot read rect.mtx: it is a Matrix Market file, which is not read yet.\n\
         \n  Its line of sizes would be read as an edge.\n\
         \n  Ways forward:\n    remove the lines that start with % and the line of sizes after them\n\
         \nNothing was written.\n"
    );
    let reason = "it is a Matrix Market file, which is not read yet";
    assert_eq!(document["reason"], reason, "{document}");

    write("out.films", "% bip unweighted\n1 1\n1 2\n2 2\n3 1\n");
    let (document, words) = refused(&dir, "out.films");
    assert_eq!(
        words,
        "error: Cannot read out.films: its first line, % bip, declares two kinds of node.\n\
         \n  Both count from 1, so node 1 of one kind would be node 1 of the other.\n\
         \n  Ways forward:\n    put a prefix on the identifiers of one column\n\
         \nNothing was written.\n"
    );
    let reason = "its first line, % bip, declares two kinds of node";
    assert_eq!(document["reason"], reason, "{document}");

    write("matrix.txt", "1 2 1\n2 3 1\n4 9 1\n");
    write("prefixed", "% bip unweighted\n1 f1\n1 f2\n2 f2\n3 f1\n");
    write("minus", "% bip unweighted\n0 -0\n0 -1\n1 -1\n1 -0\n");
    write("out.words", "% sym unweighted\n1 2\n2 3\n");
    for (file, counts) in [
        ("matrix.txt", " 5 nodes | 3 edges "),
        ("prefixed", " 5 nodes | 4 edges "),
        ("minus", " 4 nodes | 4 edges "),
        ("out.words", " 3 nodes | 2 edges "),
    ] {
        let out = run(&dir, &["ingest", file, "--out", "g.eg", "--overwrite"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert!(stderr(&out).contains(counts), "{file}: {}", stderr(&out));
    }
}

/// A file in the way is replaced only with `--overwrite`; a graph built from the same
/// input, unchanged, with the same parameters is opened, not rebuilt
/// (`docs/api-sketch.md` § 2.7, `docs/ux-contract.md` § 6.3).
#[test]
fn an_existing_file_is_replaced_only_when_asked() {
    let dir = dir("ingest", "exists");
    std::fs::write(dir.join("edges.txt"), edges(100)).unwrap();
    std::fs::write(dir.join("edges.eg"), "mine").unwrap();
    let out = run(&dir, &["ingest", "edges.txt"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("edges.eg exists and was not written by Everygraph."));
    assert_eq!(std::fs::read(dir.join("edges.eg")).unwrap(), b"mine");
    let out = run(&dir, &["ingest", "edges.txt", "--overwrite", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let built: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!graph_sections(&dir.join("edges.eg")).is_empty());
    let bytes = std::fs::read(dir.join("edges.eg")).unwrap();

    // The same command again opens the graph: the file is untouched.
    for args in [
        &["ingest", "edges.txt"][..],
        &["ingest", "edges.txt", "--json"],
    ] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert_eq!(
            stderr(&out),
            "edges.eg is up to date with edges.txt: opened, not rebuilt.\n"
        );
        assert_eq!(std::fs::read(dir.join("edges.eg")).unwrap(), bytes);
        if out.stdout.is_empty() {
            continue;
        }
        let opened: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        schema::check("file", &opened).unwrap();
        assert_eq!(opened["job"], built["job"]);
        assert_eq!(opened["made"], built["made"]);
        for count in ["nodes", "edges"] {
            assert_eq!(opened["counts"][count], built["counts"][count], "{count}");
        }
        let kept = ["reading", "identifiers", "building", "checking"];
        assert_eq!(opened["kept"], serde_json::json!(kept));
        assert!(opened.get("run").is_none(), "nothing ran: {opened}");
    }
    only(&dir, &["edges.eg", "edges.txt"]);

    // Other parameters, or a changed input, make another graph: refused, then rebuilt
    // with --overwrite.
    let collapse = ["ingest", "edges.txt", "--duplicates", "collapse"];
    let out = run(&dir, &collapse);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("edges.eg exists and holds another graph."));
    std::fs::write(dir.join("edges.txt"), edges(101)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(std::fs::read(dir.join("edges.eg")).unwrap(), bytes);
    let out = run(&dir, &["ingest", "edges.txt", "--overwrite"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("ok edges.eg | "), "{}", stderr(&out));
    assert_ne!(std::fs::read(dir.join("edges.eg")).unwrap(), bytes);
}

#[test]
fn usage_errors_exit_with_two() {
    let dir = dir("ingest", "usage");
    for args in [
        &["ingest"][..],
        &["ingest", "a.txt", "--duplicates", "some"],
        &["ingest", "a.txt", "--memroy", "8GB"],
        &["ingest", "a.txt", "--ids", "hex"],
        &["ingest", "a.txt", "--time", "when", "--time-unit", "h"],
        &["ingest", "a.txt", "--time-unit", "ms"],
        &["frobnicate"],
    ] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    }
}

/// A Parquet file, known by its magic bytes or by its name, is not read as text: its
/// bytes are not lines. It is refused as an input the build does not read yet, and
/// nothing is written.
#[test]
fn a_parquet_file_is_not_read_as_text() {
    let dir = dir("ingest", "parquet");
    let mut bytes = b"PAR1".to_vec();
    bytes.extend_from_slice(&[0, 1, 2, 0xff, b'\n', 7, 8]);
    bytes.extend_from_slice(b"\n1 2\nPAR1");
    std::fs::write(dir.join("edges.bin"), &bytes).unwrap();
    std::fs::write(dir.join("edges.parquet"), edges(10)).unwrap();
    for file in ["edges.bin", "edges.parquet"] {
        let out = run(&dir, &["ingest", file, "--json"]);
        assert_eq!(out.status.code(), Some(2), "{file}: {}", stderr(&out));
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        schema::check("error", &doc).unwrap_or_else(|e| panic!("{e}: {doc}"));
        assert_eq!(doc["error"], "Unsupported");
        assert_eq!(doc["message"], format!("ingest cannot be done on {file}."));
        let why = doc["why"].as_str().unwrap();
        assert!(
            why.starts_with("It is a Parquet file, and Parquet is not read yet"),
            "{why}"
        );
    }
    only(&dir, &["edges.bin", "edges.parquet"]);
    // A text whose first identifier starts with the magic is text.
    std::fs::write(dir.join("par.txt"), "PAR1 b\nb c\n").unwrap();
    let out = run(&dir, &["ingest", "par.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn a_dry_run_prints_the_plan_and_writes_nothing() {
    let dir = dir("ingest", "dry-run");
    std::fs::write(dir.join("edges.txt"), edges(100)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt", "--dry-run"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let plan = String::from_utf8_lossy(&out.stdout);
    for line in [
        "  machine ",
        "  budget ",
        "  plan ",
        "  needs     peak ",
        "Dry run: nothing was written.",
    ] {
        assert!(plan.contains(line), "{plan}");
    }
    only(&dir, &["edges.txt"]);
    // Integers that no 64-bit type holds together are text, and the summary says why.
    std::fs::write(dir.join("mixed.txt"), "-1 18446744073709551615\n").unwrap();
    let out = run(&dir, &["ingest", "mixed.txt", "--dry-run"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(
            "  ids       text (negative and above 2^63 - 1: no 64-bit integer type holds both)\n"
        ),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    std::fs::remove_file(dir.join("mixed.txt")).unwrap();

    // With --json, standard output is the plan document (§ 3.6) and nothing else, and
    // standard error is empty (S-2).
    let out = run(&dir, &["ingest", "edges.txt", "--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    // No time is predicted and no storage kind is shown (P-19, P-2).
    assert!(!plan.to_string().contains("seconds") && plan["machine"].get("storage").is_none());
    let mut misspelt = plan.clone();
    misspelt["machine"]["memroy_bytes"] = 1.into();
    assert!(schema::check("plan", &misspelt).is_err());
    assert_eq!(plan["fits"], true);
    assert!(plan["refusal"].is_null());
    assert_eq!(plan["input"]["rows"]["value"], 100.0 + 6.0);
    assert_eq!(plan["input"]["rows"]["basis"], "exact");

    // A plan that does not fit is returned, with its refusal, and exits with 4.
    let out = run(
        &dir,
        &[
            "ingest",
            "edges.txt",
            "--dry-run",
            "--json",
            "--memory",
            "1MB",
        ],
    );
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    assert_eq!(plan["fits"], false);
    assert_eq!(plan["refusal"]["error"], "InsufficientBudget");
    assert_eq!(stderr(&out), "");
    // Its text says nothing was written, and no way to run it: the refusal follows.
    let out = run(
        &dir,
        &["ingest", "edges.txt", "--dry-run", "--memory", "1MB"],
    );
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Dry run: nothing was written.\n"), "{text}");
    assert!(!text.contains("to run it"), "{text}");
    assert!(
        stderr(&out).contains("Not enough memory"),
        "{}",
        stderr(&out)
    );

    // The least it names is the smallest budget admitted before any work; one byte less
    // is refused. Admitted, the build is decided at its cut: until then it holds its
    // budget, the peak's value and high end, and the text's `needs peak` (P-7, D27).
    let dry = |budget: u64, json: bool| {
        let memory = budget.to_string();
        let mut args = vec!["ingest", "edges.txt", "--dry-run", "--threads", "1"];
        args.extend(["--memory", &memory]);
        if json {
            args.push("--json");
        }
        run(&dir, &args)
    };
    let refused: serde_json::Value = serde_json::from_slice(&dry(1_000_000, true).stdout).unwrap();
    let least = refused["refusal"]["needs_bytes"].as_u64().unwrap();
    let refused = dry(least - 1, true);
    assert_eq!(refused.status.code(), Some(4), "{}", stderr(&refused));
    let plan: serde_json::Value = serde_json::from_slice(&dry(least, true).stdout).unwrap();
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    assert_eq!(plan["fits"], true);
    let peak = &plan["estimate"]["peak_memory_bytes"];
    assert_eq!(
        (&peak["value"], &peak["high"]),
        (&least.into(), &least.into())
    );
    assert!(peak["low"].as_u64().unwrap() <= least, "{plan}");
    let text = String::from_utf8_lossy(&dry(least, false).stdout).into_owned();
    let figure = |label: &str| {
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with(label))
            .unwrap();
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| w.parse::<f64>().is_ok()).unwrap();
        let scale = match words[at + 1] {
            "kB" => 1e3,
            "MB" => 1e6,
            "GB" => 1e9,
            unit => panic!("{unit} in {line}"),
        };
        words[at].parse::<f64>().unwrap() * scale
    };
    let (budget, needs) = (figure("budget"), figure("needs"));
    assert!((needs - budget).abs() <= budget * 0.05, "{text}");
    only(&dir, &["edges.txt"]);
}

#[test]
fn a_compressed_input_gives_the_same_graph() {
    let dir = dir("ingest", "gzip");
    let text = edges(5_000);
    std::fs::write(dir.join("edges.txt"), &text).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(text.as_bytes()).unwrap();
    std::fs::write(dir.join("packed.txt.gz"), gz.finish().unwrap()).unwrap();
    // A compressed input is not sampled before its plain copy: its plan is a model's.
    let out = run(&dir, &["ingest", "packed.txt.gz", "--dry-run", "--json"]);
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    assert_eq!(plan["input"]["compression"], "gzip");
    // What rests on the rows claims no range: a figure of the input not read is the
    // model's, from 0 to no bound (P-7).
    let open = |e: &serde_json::Value| {
        assert_eq!(e["basis"], "model", "{plan}");
        assert_eq!(e["low"].as_f64(), Some(0.0), "{plan}");
        assert_eq!(e["high"].as_f64(), Some(u64::MAX as f64), "{plan}");
    };
    open(&plan["input"]["rows"]);
    open(&plan["detected"]["ids"]["distinct"]);
    open(&plan["estimate"]["scratch_bytes"]);
    open(&plan["estimate"]["output_bytes"]);
    let distinct = plan["detected"]["ids"]["distinct"]["value"]
        .as_f64()
        .unwrap();
    assert!(distinct > 0.0, "{plan}");
    assert_eq!(plan["estimate"]["peak_memory_bytes"]["basis"], "model");
    for input in ["edges.txt", "packed.txt.gz"] {
        let out = run(&dir, &["ingest", input]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
    assert_eq!(
        graph_sections(&dir.join("edges.eg")),
        graph_sections(&dir.join("packed.eg"))
    );
    only(
        &dir,
        &["edges.eg", "edges.txt", "packed.eg", "packed.txt.gz"],
    );
}

/// A zstd frame of `text`, each of its blocks the bytes as they are, then `blank`
/// line ends, a block of 4 bytes for each 128 KiB of them. Its window is of 128 KiB
/// (RFC 8878, § 3.1.1).
fn zstd(text: &[u8], blank: usize) -> Vec<u8> {
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 7 << 3];
    let mut block = |bytes: &[u8], size: usize, kind: u32| {
        let header = u32::try_from(size).unwrap() << 3 | kind << 1;
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(bytes);
    };
    for piece in text.chunks(100_000) {
        block(piece, piece.len(), 0);
    }
    for at in (0..blank).step_by(128 << 10) {
        block(b"\n", (blank - at).min(128 << 10), 1);
    }
    // The last block of the frame, which holds nothing.
    frame.extend_from_slice(&[1, 0, 0]);
    frame
}

/// Runs the ingest of `args` in `dir` at 1 MB, then at each budget its refusals name,
/// until it completes: the document of each refusal with its text, and that budget.
fn until_it_completes(dir: &Path, args: &[&str]) -> (Vec<(serde_json::Value, String)>, u64) {
    let (mut refused, mut memory) = (Vec::new(), 1_000_000);
    loop {
        let budget = format!("{memory}B");
        let args = [&["ingest"], args, &["--memory", &budget, "--json"]].concat();
        let out = run(dir, &args);
        if out.status.code() == Some(0) {
            return (refused, memory);
        }
        assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
        let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        schema::check("error", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
        assert_eq!(document["budget_bytes"], memory, "{document}");
        // What it held and what it asked for, not a step alone (M-5).
        assert!(
            document["needs_bytes"].as_u64().unwrap() > memory,
            "{document}"
        );
        // The way for all the threads asked is the last.
        let ways = document["ways_forward"].as_array().unwrap();
        let least = ways.last().unwrap()["needs_bytes"].as_u64().unwrap();
        assert!(least > memory, "{document}");
        refused.push((document, stderr(&out)));
        memory = least;
    }
}

/// The ways of a refused read are those of the same rows with a small window: each is tried
/// in the budget of the read, and not in a smaller one that does not hold the window.
#[test]
fn a_refused_zstd_with_a_large_window_has_its_ways() {
    let dir = dir("ingest", "refused-window");
    let text = format!("{}x,y\n", "1,2\n".repeat(30_000));
    let said = [7, 16, 17].map(|window: u8| {
        let mut frame = zstd(text.as_bytes(), 40 << 20);
        frame[5] = window << 3;
        std::fs::write(dir.join("e.csv.zst"), frame).unwrap();
        let out = run(&dir, &["ingest", "e.csv.zst"]);
        assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
        let said = stderr(&out);
        said[said.find("error: ").unwrap()..].to_owned()
    });
    for way in ["--skip-invalid", "--ids string"] {
        assert!(said[0].contains(way), "{}", said[0]);
    }
    assert_eq!(said[0], said[1]);
    assert_eq!(said[0], said[2]);
}

/// The plan of a compressed input counts what decompresses its first frames. One whose
/// later frame has the largest window that zstd takes by default, 128 MiB, is refused where
/// that frame starts, and completes at the budget named there, whatever its threads (P-22):
/// the budget is the same, for no thread of the build works yet, and all but the reserve of
/// one is there for the window.
#[test]
fn a_zstd_frame_with_a_larger_window_names_a_budget_that_completes() {
    let dir = dir("ingest", "late-window");
    let mut frames = zstd(edges(200_000).as_bytes(), 0);
    let large = frames.len();
    frames.extend(zstd(b"1 2\n", 130 << 20));
    frames[large + 5] = 17 << 3;
    std::fs::write(dir.join("e.txt.zst"), frames).unwrap();
    let mut budgets = Vec::new();
    for threads in ["1", "4", "16"] {
        let ingest = |memory: &str| {
            let args = ["ingest", "e.txt.zst", "--overwrite", "--json"];
            run(
                &dir,
                &[&args[..], &["--threads", threads, "--memory", memory]].concat(),
            )
        };
        let out = ingest("40MB");
        assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
        let refused: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(refused["when"], "checkpoint", "{refused}");
        assert!(refused["smallest_budget_bytes"].is_null(), "{refused}");
        let named = refused["ways_forward"][0]["needs_bytes"].as_u64().unwrap();
        assert!(named > 128 << 20, "{refused}");
        budgets.push(named);
        let out = ingest(&format!("{named}B"));
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    }
    assert!(budgets.iter().all(|b| *b == budgets[0]), "{budgets:?}");
}

/// A compressed input is planned from a guess, and once its plain copy is written, on a
/// sample of that, before the read (P-22): refused there, it goes on from the copy at the
/// budget named, to the graph of the plain text. gzip, and zstd whose text is many times
/// what its size says, which is told so (R2 of `design/preview/refusals.md`). A run told
/// the last budget at once completes as well.
#[test]
fn a_compressed_input_is_planned_again_on_its_plain_copy() {
    let dir = dir("ingest", "compressed-budget");
    let text: Vec<u8> = (0..300_000_u64)
        .flat_map(|i| format!("{i} {}\n", i + 1).into_bytes())
        .collect();
    std::fs::write(dir.join("plain.txt"), &text).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&text).unwrap();
    std::fs::write(dir.join("gzip.txt.gz"), gz.finish().unwrap()).unwrap();
    std::fs::write(dir.join("zstd.txt.zst"), zstd(&text, 40 << 20)).unwrap();
    let out = run(&dir, &["ingest", "plain.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let plain = graph_sections(&dir.join("plain.eg"));
    for (input, graph, larger) in [
        ("gzip.txt.gz", "gzip.eg", false),
        ("zstd.txt.zst", "zstd.eg", true),
    ] {
        let args = [input, "--threads", "1"];
        let (refused, memory) = until_it_completes(&dir, &args);
        assert_eq!(graph_sections(&dir.join(graph)), plain, "{input}");
        let [(first, before), (copied, words), ..] = &refused[..] else {
            panic!("{input}: {refused:?}")
        };
        assert!(first["when"].is_null(), "{first}");
        assert_eq!(copied["when"], "checkpoint", "{copied}");
        // Its two largest holders, not what the read counted.
        assert!(copied["cause"]["parts"].is_object(), "{copied}");
        assert_eq!(copied["cause"]["copy"].is_object(), larger, "{copied}");
        // Refused before the copy, nothing is there; refused on it, it is kept (O9 of
        // `design/preview/operations.md`).
        assert!(before.trim_end().ends_with("Nothing was written."));
        let last = words.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        assert!(
            last.contains("Kept the plain copy in .everygraph-")
                && last
                    .trim_end()
                    .ends_with(": once there is room, run the same command again."),
            "{words}"
        );
        assert_eq!(
            words.contains("Not enough memory to go on."),
            larger,
            "{words}"
        );
        only(
            &dir,
            &[
                "gzip.txt.gz",
                "plain.eg",
                "plain.txt",
                "zstd.txt.zst",
                graph,
            ],
        );
        std::fs::remove_file(dir.join(graph)).unwrap();
        let memory = format!("{memory}B");
        let out = run(
            &dir,
            &[&["ingest", "--memory", &memory], &args[..]].concat(),
        );
        assert_eq!(out.status.code(), Some(0), "{input}: {}", stderr(&out));
        std::fs::remove_file(dir.join(graph)).unwrap();
    }
    // The blocks of 8 threads, which the guess had too few of, do not fit the least it
    // named for them: the plan on the copy goes on with fewer.
    let args = ["zstd.txt.zst", "--threads", "8"];
    let (refused, _) = until_it_completes(&dir, &args);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(graph_sections(&dir.join("zstd.eg")), plain);
}

/// The peak of a run is the most that it held at once, also where that is what decompressed
/// its input: here a window of 32 MiB, full, for a graph of 100 edges.
#[test]
fn the_peak_of_a_compressed_input_counts_its_decompression() {
    let dir = dir("ingest", "compressed-peak");
    let mut frame = zstd(edges(100).as_bytes(), 40 << 20);
    let window = 32 << 20;
    frame[5] = 15 << 3;
    std::fs::write(dir.join("e.txt.zst"), frame).unwrap();
    let out = run(&dir, &["ingest", "e.txt.zst", "--threads", "1", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let peak = document["run"]["peak_memory_bytes"].as_u64().unwrap();
    assert!(peak > window, "{document}");
}

/// A directory of a test in the file system held in memory at `/dev/shm`, removed on drop;
/// `None` where the system has none, which is said.
#[cfg(target_os = "linux")]
struct InMemory(std::path::PathBuf);

#[cfg(target_os = "linux")]
impl InMemory {
    #[expect(clippy::print_stderr, reason = "a skipped test says so")]
    fn new(name: &str) -> Option<Self> {
        let shm = Path::new("/dev/shm");
        if !everygraph_io::memory_backed(shm) {
            eprintln!("skipped {name}: /dev/shm is not a file system held in memory");
            return None;
        }
        let dir = shm.join(format!("everygraph-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some(Self(dir))
    }
}

#[cfg(target_os = "linux")]
impl Drop for InMemory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// With scratch on a file system held in memory (P-18), its files count against the budget:
/// the plain copy, also one found again, is in every plan and in the peak. Each refusal
/// shows the budget given and offers a disk first; the budgets it names are followed to the
/// graph of the plain text, which leaves nothing there.
#[cfg(target_os = "linux")]
#[test]
fn a_compressed_input_completes_at_the_budgets_named_with_scratch_in_memory() {
    let Some(scratch) = InMemory::new("scratch-in-memory") else {
        return;
    };
    let dir = dir("ingest", "scratch-in-memory");
    let root = scratch.0.to_str().unwrap();
    let text = edges(200_000);
    std::fs::write(dir.join("plain.txt"), &text).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(text.as_bytes()).unwrap();
    std::fs::write(dir.join("gzip.txt.gz"), gz.finish().unwrap()).unwrap();
    // 24 MB of blank lines, which the copy holds and the build does not.
    let blank = 24_000_000;
    std::fs::write(dir.join("zstd.txt.zst"), zstd(text.as_bytes(), blank)).unwrap();
    let out = run(&dir, &["ingest", "plain.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let plain = graph_sections(&dir.join("plain.eg"));
    for (input, graph, copy) in [
        ("gzip.txt.gz", "gzip.eg", text.len()),
        ("zstd.txt.zst", "zstd.eg", text.len() + blank),
    ] {
        let args = [input, "--threads", "1", "--temp-dir", root];
        let (refused, memory) = until_it_completes(&dir, &args);
        assert_eq!(graph_sections(&dir.join(graph)), plain, "{input}");
        // Only the first plan does not know how large the zstd input is.
        let on_the_copy = refused.iter().any(|(d, _)| d["when"] == "checkpoint");
        assert_eq!(on_the_copy, input == "zstd.txt.zst", "{refused:?}");
        for (document, words) in &refused {
            let first = &document["ways_forward"][0];
            assert_eq!(first["command"], "--temp-dir DIR", "{words}");
        }
        let left = std::fs::read_dir(root).unwrap().count();
        assert_eq!(left, 0, "{input}");
        let memory = format!("{memory}B");
        let args = [
            &["ingest", "--overwrite", "--json", "--memory", &memory],
            &args[..],
        ]
        .concat();
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "{input}: {}", stderr(&out));
        let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let peak = document["run"]["peak_memory_bytes"].as_u64().unwrap();
        assert!(peak > copy as u64, "{document}");
    }
}

/// Text identifiers that are read more than once, on several threads with scratch held in
/// memory (P-18): each budget that a refusal names for these threads completes, and so do
/// budgets 1 and 2 % above it, whichever thread reads which block. Three runs at each, as how
/// the blocks fall to the threads changes from run to run.
#[cfg(target_os = "linux")]
#[test]
fn text_identifiers_with_scratch_in_memory_complete_at_the_budget_named_and_above() {
    let Some(scratch) = InMemory::new("text-in-memory") else {
        return;
    };
    let dir = dir("ingest", "text-in-memory");
    let root = scratch.0.to_str().unwrap();
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut drawn = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 20) % 700_000
    };
    let rows = (0..700_000).map(|_| format!("{},{}\n", drawn(), drawn()));
    std::fs::write(dir.join("text.csv"), rows.collect::<String>()).unwrap();
    for threads in ["2", "4"] {
        let args = [
            &["text.csv", "--ids", "string", "--threads", threads][..],
            &["--temp-dir", root, "--overwrite"],
        ]
        .concat();
        let (refused, named) = until_it_completes(&dir, &args);
        // Before the read, and once more when it has counted the identifiers.
        assert!(refused.len() <= 2, "{refused:?}");
        for budget in [100, 101, 102].map(|percent| named * percent / 100) {
            for _ in 0..3 {
                let memory = format!("{budget}B");
                let out = run(
                    &dir,
                    &[&["ingest"], &args[..], &["--memory", &memory]].concat(),
                );
                let status = out.status.code();
                assert_eq!(status, Some(0), "{threads}, {budget}: {}", stderr(&out));
            }
        }
    }
}

/// Identifiers that each block after the middle of the input holds again, which no sample
/// shows: with scratch held in memory (P-18), the runs of all the threads asked for do not
/// fit in budgets that hold those of one. The ingest reads on fewer and completes, with the
/// same graph.
#[cfg(target_os = "linux")]
#[test]
fn runs_in_memory_that_do_not_fit_are_read_again_on_fewer_threads() {
    let Some(scratch) = InMemory::new("runs-in-memory") else {
        return;
    };
    let dir = dir("ingest", "runs-in-memory");
    let root = scratch.0.to_str().unwrap();
    let few = (0..700_000_u64).map(|i| (i % 1_000, i * 7_919 % 1_000));
    let again = (0..700_000_u64).map(|i| (i % 150_000, i * 7_919 % 150_000));
    let rows = few.chain(again).map(|(u, v)| format!("n{u} n{v}\n"));
    std::fs::write(dir.join("e.txt"), rows.collect::<String>()).unwrap();
    let ingest = |more: &[&str]| {
        let out = run(&dir, &[&["ingest", "e.txt"], more].concat());
        assert_eq!(out.status.code(), Some(0), "{more:?}: {}", stderr(&out));
        let sections = graph_sections(&dir.join("e.eg"));
        std::fs::remove_file(dir.join("e.eg")).unwrap();
        sections
    };
    let graph = ingest(&[]);
    for (memory, threads) in [("82MB", "4"), ("82MB", "16"), ("94MB", "8")] {
        let given = ["--memory", memory, "--threads", threads, "--temp-dir", root];
        assert!(ingest(&given) == graph, "{threads} at {memory}");
    }
}

/// The plan made on the plain copy counts the copy where it is held in memory (P-18): at
/// the least that the first plan of a small input names, a copy of 200 MB is refused for
/// more than its own bytes and what the same input needs with scratch on a disk.
#[cfg(target_os = "linux")]
#[test]
fn the_plan_on_a_plain_copy_in_memory_counts_the_copy() {
    let Some(scratch) = InMemory::new("copy-in-the-plan") else {
        return;
    };
    let dir = dir("ingest", "copy-in-the-plan");
    let blank = 200_000_000;
    std::fs::write(dir.join("e.txt.zst"), zstd(b"1 2\n", blank)).unwrap();
    let needs = |args: &[&str]| {
        let args = [&["e.txt.zst", "--threads", "1", "--overwrite"], args].concat();
        let (refused, _) = until_it_completes(&dir, &args);
        let needs = |(document, _): &(serde_json::Value, _)| document["needs_bytes"].as_u64();
        refused.last().and_then(needs).unwrap()
    };
    let (on_disk, in_memory) = (
        needs(&[]),
        needs(&["--temp-dir", scratch.0.to_str().unwrap()]),
    );
    let most = on_disk + blank as u64 * 11 / 10;
    assert!(
        (on_disk + blank as u64..most).contains(&in_memory),
        "{on_disk} {in_memory}"
    );
}

/// A build is planned with the kind of identifiers it makes: numbers read as text
/// (`--ids string`) take more memory than as integers, and the first budget named counts
/// it, so the build that follows it completes.
#[test]
fn an_ingest_is_planned_with_the_kind_of_its_identifiers() {
    let dir = dir("ingest", "planned-kind");
    std::fs::write(dir.join("e.txt"), edges(200_000)).unwrap();
    let needs = |ids: &str| {
        let args = ["e.txt", "--ids", ids, "--threads", "1", "--overwrite"];
        let (refused, _) = until_it_completes(&dir, &args);
        let [(document, _)] = &refused[..] else {
            panic!("{ids}: {refused:?}")
        };
        document["needs_bytes"].as_u64().unwrap()
    };
    let (integers, text) = (needs("auto"), needs("string"));
    assert!(integers < text, "{integers} {text}");
}

/// A text that starts with a byte order mark, as Excel saves "CSV UTF-8", gives the graph of
/// the same text without it, also when it is longer than the sample of its layout.
#[test]
fn a_long_text_with_a_byte_order_mark_gives_the_graph_without_it() {
    let dir = dir("ingest", "mark");
    let text = format!("from,to\n{}", edges(20_000).replace(' ', ","));
    assert!(text.len() > 1 << 17);
    let mut graphs = Vec::new();
    for (name, mark) in [("plain", ""), ("marked", "\u{feff}")] {
        std::fs::write(dir.join(format!("{name}.csv")), format!("{mark}{text}")).unwrap();
        let out = run(&dir, &["ingest", &format!("{name}.csv")]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        graphs.push(graph_sections(&dir.join(format!("{name}.eg"))));
    }
    assert_eq!(graphs[0], graphs[1]);
}

/// `kill -9` at drifting moments: `NAME.eg` is never there unless whole, and the next
/// run continues from what was kept to the graph of an uninterrupted one (C-1, R-8).
#[cfg(unix)]
#[test]
fn a_killed_ingest_leaves_no_damaged_graph() {
    let dir = dir("ingest", "killed");
    std::fs::write(dir.join("edges.txt"), edges(150_000)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt", "--out", "reference.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let reference = graph_sections(&dir.join("reference.eg"));
    let mut killed = 0;
    for step in 0..12_u64 {
        let _ = std::fs::remove_file(dir.join("edges.eg"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args(["ingest", "edges.txt"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15 * step * step));
        if child.try_wait().unwrap().is_none() {
            child.kill().unwrap();
            killed += 1;
        }
        child.wait().unwrap();
        if dir.join("edges.eg").exists() {
            assert_eq!(
                graph_sections(&dir.join("edges.eg")),
                reference,
                "step {step}"
            );
        }
        // The next run continues under other threads and another budget (R-8).
        let threads = if step % 2 == 0 { "1" } else { "4" };
        let memory = if step % 3 == 0 { "128MB" } else { "1GB" };
        let args = [
            "ingest",
            "edges.txt",
            "--overwrite",
            "-t",
            threads,
            "-m",
            memory,
        ];
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "step {step}: {}", stderr(&out));
        assert_eq!(
            graph_sections(&dir.join("edges.eg")),
            reference,
            "step {step}"
        );
        only(&dir, &["edges.eg", "edges.txt", "reference.eg"]);
    }
    assert!(killed > 0, "every run finished before it was killed");
}

/// A build that goes on from the identifiers of a stopped one takes the threads that one
/// from nothing takes in the same budget, fewer than asked (P-14, P-22, C-8).
#[cfg(unix)]
#[test]
fn a_stopped_ingest_goes_on_with_the_threads_its_budget_holds() {
    use std::io::{BufRead, BufReader};
    let dir = dir("ingest", "stopped-threads");
    let wide = (0..600_000_u64).map(|i| format!("{i} {}\n", i + 1_000_000));
    // The self-loops, which no list holds, are kept as a count with the identifiers.
    let loops = (0..1_500_000).map(|_| "7 7\n".to_owned());
    let text = among_few(600_000, 1).chain(wide).chain(loops);
    let text = text.chain(among_few(200_000, 1)).collect::<String>();
    std::fs::write(dir.join("e.txt"), text).unwrap();
    for (more, memory) in [
        (&["--directed"][..], "44MB"),
        (&["--directed"], "60MB"),
        (&[], "47MB"),
        (&[], "60MB"),
    ] {
        let args = ["ingest", "e.txt", "--threads", "16", "--json"];
        let args = [&args[..], &["--memory", memory], more].concat();
        let threads = |kept: &[&str]| {
            let out = run(&dir, &args);
            let status = out.status.code();
            assert_eq!(status, Some(0), "{memory} {more:?}: {}", stderr(&out));
            let document = support::document(&out);
            assert_eq!(document["kept"], serde_json::json!(kept), "{document}");
            std::fs::remove_file(dir.join("e.eg")).unwrap();
            document["run"]["threads"].as_u64().unwrap()
        };
        let from_nothing = threads(&[]);
        assert!(from_nothing < 16, "{from_nothing}");
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().starts_with("  identifiers ")));
        let kill = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status();
        assert!(kill.unwrap().success());
        let rest = lines.map(Result::unwrap).collect::<String>();
        assert_eq!(child.wait().unwrap().code(), Some(130), "{rest}");
        let again = threads(&["reading", "identifiers"]);
        assert_eq!(again, from_nothing, "{memory} {more:?}");
    }
}

/// R-1 – R-3, R-8, C-1 – C-3, C-7 and § 5.4: SIGINT or SIGTERM at each progress event
/// (the headline, then the line of each phase as it ends) stops the run cleanly with 130 or 143, the stop block and the stop document; the
/// graph in the way is unchanged and nothing but what the block names is left; the same
/// command under another thread count and budget continues from the kept phases to the
/// graph of an uninterrupted run. A signal that comes once the run has ended changes
/// nothing.
#[cfg(unix)]
#[test]
fn an_interrupted_ingest_continues_to_the_same_graph() {
    use std::io::{BufRead, BufReader};
    let dir = dir("ingest", "interrupted");
    std::fs::write(dir.join("edges.txt"), edges(400_000)).unwrap();
    let out = run(&dir, &["ingest", "edges.txt", "--out", "reference.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let reference = graph_sections(&dir.join("reference.eg"));
    // The graph in the way: another job's.
    let out = run(&dir, &["ingest", "edges.txt", "--directed"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let old = std::fs::read(dir.join("edges.eg")).unwrap();
    let phases = ["reading", "identifiers", "building", "checking"];
    let mut stopped = 0;
    for k in 1.. {
        let signal = if k % 2 == 1 { "INT" } else { "TERM" };
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args([
                "ingest",
                "edges.txt",
                "--overwrite",
                "--json",
                "--threads",
                "3",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut err = BufReader::new(child.stderr.take().unwrap());
        let mut text = String::new();
        let (mut events, mut sent) = (0, false);
        while !sent {
            let mut line = String::new();
            if err.read_line(&mut line).unwrap() == 0 {
                break;
            }
            text.push_str(&line);
            let phase = phases.iter().any(|p| line.starts_with(&format!("  {p} ")));
            events += usize::from(text.lines().count() == 1 || phase);
            if events == k {
                let pid = child.id().to_string();
                let kill = Command::new("kill")
                    .args([&format!("-{signal}"), &pid])
                    .status();
                assert!(kill.unwrap().success());
                sent = true;
            }
        }
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
        text.push_str(&rest);
        let output = child.wait_with_output().unwrap();
        if output.status.code() == Some(0) {
            // The signal came once the run had ended, or there was no event `k`.
            assert_eq!(graph_sections(&dir.join("edges.eg")), reference, "{text}");
            only(&dir, &["edges.eg", "edges.txt", "reference.eg"]);
            std::fs::write(dir.join("edges.eg"), &old).unwrap();
            if sent {
                continue;
            }
            break;
        }
        stopped += 1;
        let status = if signal == "INT" { 130 } else { 143 };
        assert_eq!(output.status.code(), Some(status), "{text}");
        let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        schema::check("stop", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
        let stop = &document["stopped"];
        let during = stop["during"].as_str().unwrap();
        let first = if signal == "INT" {
            format!("Stopped at your request, during {during}.")
        } else {
            format!("Stopped by a signal, during {during}.")
        };
        assert!(text.contains(&first), "{text}");
        assert!(
            text.contains("that phase starts again from its beginning"),
            "{text}"
        );
        assert!(
            text.contains("written   nothing: edges.eg is unchanged"),
            "{text}"
        );
        assert!(
            std::fs::read(dir.join("edges.eg")).unwrap() == old,
            "{text}"
        );
        // What is kept: the phases that ended before the stop. A phase's line is
        // printed when it ends, so the stop falls after every phase printed, or in
        // `checking` once the graph was about to take its name.
        let at = phases.iter().position(|p| *p == during).unwrap();
        let printed = k - 1;
        assert!(at >= printed.min(3), "{during} after event {k}: {text}");
        let kept: Vec<&str> = match at {
            0 | 1 => vec![],
            _ => phases[..at].to_vec(),
        };
        assert_eq!(stop["kept"], serde_json::json!(kept), "{text}");
        let mut left = vec![
            "edges.eg".to_owned(),
            "edges.txt".to_owned(),
            "reference.eg".to_owned(),
        ];
        left.extend(
            stop["discard"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d.as_str().unwrap().to_owned()),
        );
        assert_eq!(stop["partial"].is_string(), during == "checking", "{text}");
        let left: Vec<&str> = left.iter().map(String::as_str).collect();
        only(&dir, &left);

        let out = run(
            &dir,
            &[
                "ingest",
                "edges.txt",
                "--overwrite",
                "--json",
                "--threads",
                "1",
                "--memory",
                "256MB",
            ],
        );
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let again = stderr(&out);
        assert_eq!(
            !kept.is_empty(),
            again.contains("Continuing the run stopped"),
            "{again}"
        );
        for phase in &kept {
            let line = again
                .lines()
                .find(|l| l.starts_with(&format!("  {phase} ")));
            assert!(line.is_some_and(|l| l.ends_with("kept")), "{again}");
        }
        let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        schema::check("file", &document).unwrap_or_else(|e| panic!("{e}: {document}"));
        assert_eq!(document["kept"], serde_json::json!(kept));
        assert_eq!(
            graph_sections(&dir.join("edges.eg")),
            reference,
            "event {k}"
        );
        only(&dir, &["edges.eg", "edges.txt", "reference.eg"]);
        std::fs::write(dir.join("edges.eg"), &old).unwrap();
    }
    assert!(stopped > 0, "every run ended before its signal");
}

/// R-7 and § 5.4: kept work of an input that changed since is not used; the line says
/// so once, the old scratch is gone, and a full run follows with its summary.
#[cfg(unix)]
#[test]
fn a_changed_input_starts_again_and_says_so() {
    let dir = dir("ingest", "changed");
    let text = edges(400_000);
    std::fs::write(dir.join("edges.txt"), &text).unwrap();
    for _ in 0..5 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args(["ingest", "edges.txt"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let err = std::io::BufReader::new(child.stderr.take().unwrap());
        for line in std::io::BufRead::lines(err) {
            if line.unwrap().starts_with("  identifiers ") {
                let pid = child.id().to_string();
                Command::new("kill").args(["-INT", &pid]).status().unwrap();
                break;
            }
        }
        if child.wait().unwrap().code() == Some(130) {
            break;
        }
        std::fs::remove_file(dir.join("edges.eg")).unwrap();
    }
    let kept = scratch_of(&dir);
    std::fs::write(dir.join("edges.txt"), format!("{text}1 2\n")).unwrap();
    let out = run(&dir, &["ingest", "edges.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stderr(&out);
    assert_eq!(
        text.matches("The file has changed since the run stopped")
            .count(),
        1,
        "{text}"
    );
    assert_eq!(text.matches("edges.txt |").count(), 1, "{text}");
    assert!(
        text.contains("  columns ") && !text.contains("Continuing"),
        "{text}"
    );
    assert!(!text.lines().any(|l| l.ends_with("kept")), "{text}");
    assert!(!dir.join(kept).exists());
    only(&dir, &["edges.eg", "edges.txt"]);
}

/// A graph with a repeated pair has a `.events` section that its index announces, and
/// `everygraph verify --deep` finds it intact.
#[test]
fn a_graph_with_repeated_pairs_passes_the_deep_check() {
    let dir = dir("ingest", "repeated");
    std::fs::write(dir.join("edges.csv"), "u,v\n1,2\n2,3\n1,2\n").unwrap();
    let out = run(&dir, &["ingest", "edges.csv"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let file = Container::open(MmapSource::open(dir.join("edges.eg")).unwrap()).unwrap();
    assert!(file.get("adjacency.out.events").is_some());
    let out = run(&dir, &["verify", "--deep", "edges.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// `--weight` and `--time` store their columns beside the lists, the plan names them,
/// and `everygraph verify --deep` reads every value and finds the file intact.
#[test]
fn weight_and_time_columns_are_stored() {
    let dir = dir("ingest", "columns");
    let text =
        "from,to,amount,at\n1,2,0.5,2024-01-01T00:00:00Z\n2,3,1.5,2024-01-02\n1,2,2.0,2023-12-31\n";
    std::fs::write(dir.join("edges.csv"), text).unwrap();
    let args = [
        "ingest",
        "edges.csv",
        "--weight",
        "amount",
        "--time",
        "at",
        "--undirected",
    ];
    let out = run(&dir, &args);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("amount -> weight | at -> time"),
        "{}",
        stderr(&out)
    );
    let file = Container::open(MmapSource::open(dir.join("edges.eg")).unwrap()).unwrap();
    for name in [
        "adjacency.out.event/arrow/amount",
        "adjacency.out.event/arrow/at",
        "adjacency.out.pair/arrow/amount",
    ] {
        assert!(file.get(name).is_some(), "{name}");
    }
    let out = run(&dir, &["verify", "--deep", "edges.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// A weight column named like a column that `--duplicates sum` stores is refused before
/// any work, naming the clash, and no graph is written.
#[test]
fn a_weight_column_named_like_a_stored_one_is_refused() {
    let dir = dir("ingest", "clash");
    std::fs::write(dir.join("edges.csv"), "from,to,edges\n1,2,0.5\n2,3,1.5\n").unwrap();
    let args = [
        "ingest",
        "edges.csv",
        "--weight",
        "edges",
        "--duplicates",
        "sum",
    ];
    let out = run(&dir, &args);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("two stored columns would be named edges"),
        "{}",
        stderr(&out)
    );
    only(&dir, &["edges.csv"]);
    let out = run(&dir, &["ingest", "edges.csv", "--weight", "edges"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}
