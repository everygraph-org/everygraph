// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a command does with its outputs (`docs/ux-contract.md` § 2.1, § 6.1, § 6.2): it
//! never writes over the file that it reads, and it says when standard output cannot be
//! written, when a result did not converge, and which file keeps it.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

use crate::support::{dir, document, run, stderr, stdout};

const EDGES: &str = "a b\nb c\nc a\nc i\nd e\ne f\nh a\n";

/// A directory with the table `in.txt` and its graph `g.eg`.
fn graph(name: &str) -> PathBuf {
    let dir = dir("output", name);
    fs::write(dir.join("in.txt"), EDGES).unwrap();
    ok(&dir, &["ingest", "in.txt", "--undirected", "--out", "g.eg"]);
    dir
}

/// Runs `args`, which succeed.
fn ok(dir: &Path, args: &[&str]) -> Output {
    let out = run(dir, args);
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    out
}

/// Runs `args` with standard output on `to`: its status, and what it said.
fn printing_to(dir: &Path, args: &[&str], to: impl Into<Stdio>) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_everygraph"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(to)
        .env_remove("EVERYGRAPH_MEMORY")
        .env("LANG", "C.UTF-8")
        .output()
        .unwrap();
    (out.status.code(), stderr(&out))
}

/// An output that is the file that the command reads, by another spelling of its path or
/// by a link, or whose temporary name is that file, is refused before the work, also with
/// `--overwrite`: a new name is its only way, and the file is as it was.
mod no_command_writes_over_the_file_that_it_reads {
    use super::*;

    /// The names of the input `FILE.EXT` as an output: other spellings, a link, a hard
    /// link, and a name whose temporary name is a hard link.
    const NAMES: [&str; 6] = ["FILE", "./FILE", "sub/../FILE", "link", "hard", "first"];

    /// Runs `command` on `input`, whose links end in `extension`, with each of `names` as
    /// `--out`.
    fn refused(name: &str, command: &[&str], input: &str, extension: &str, names: &[&str]) {
        let dir = directory(name);
        let file = dir.join(input);
        let linked = |name: &str| dir.join(format!("{name}.{extension}"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(input, linked("link")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(input, linked("link")).unwrap();
        fs::hard_link(&file, linked("hard")).unwrap();
        fs::hard_link(&file, dir.join(format!("first.{extension}.partial"))).unwrap();
        let before = fs::read(&file).unwrap();
        for (name, overwrite) in names.iter().flat_map(|n| [(n, false), (n, true)]) {
            let out = if name.contains("FILE") {
                name.replace("FILE", input)
            } else {
                format!("{name}.{extension}")
            };
            let mut args = [command, &["--out", &out]].concat();
            if overwrite {
                args.push("--overwrite");
            }
            let why = if *name == "first" {
                format!("it is first written as {out}.partial, the same file as the input, {input}")
            } else {
                format!("it is the same file as the input, {input}")
            };
            let refused = run(&dir, &args);
            let said = stderr(&refused);
            assert_eq!(refused.status.code(), Some(1), "{args:?}: {said}");
            // A long headline goes on in the next line.
            let (head, rest) = said.split_once("\n\n").unwrap();
            let head = head.replace("\n  ", " ");
            assert_eq!(
                head,
                format!("error: Cannot write {out}: {why}."),
                "{args:?}"
            );
            let way = "  Ways forward:\n    --out FILE              write it under another \
                       name\n\nNothing was changed.\n";
            assert_eq!(rest, way, "{args:?}");
            args.push("--json");
            let refused = document(&run(&dir, &args));
            crate::support::schema::check("error", &refused)
                .unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!(refused["error"], "OutputExists", "{refused}");
            assert_eq!(refused["holds"], "the input", "{refused}");
            assert!(fs::read(&file).unwrap() == before, "{args:?}");
        }
    }

    /// [`graph`]'s files, a directory `sub`, and the graph as `g.csv`: a command takes a
    /// graph under any name, and `--out` a name that says a format.
    fn directory(name: &str) -> PathBuf {
        let dir = graph(&format!("same-file-{name}"));
        fs::create_dir(dir.join("sub")).unwrap();
        fs::copy(dir.join("g.eg"), dir.join("g.csv")).unwrap();
        dir
    }

    #[test]
    fn ingest() {
        refused("ingest", &["ingest", "in.txt"], "in.txt", "eg", &NAMES);
    }

    #[test]
    fn run_pagerank() {
        let command = ["run", "pagerank", "g.csv"];
        refused("pagerank", &command, "g.csv", "csv", &NAMES);
    }

    #[test]
    fn run_bfs() {
        let command = ["run", "bfs", "g.csv", "a"];
        refused("bfs", &command, "g.csv", "csv", &NAMES);
    }

    #[test]
    fn export() {
        refused("export", &["export", "g.csv"], "g.csv", "csv", &NAMES);
    }

    /// By another path that leads to it, a graph is compacted in place.
    #[test]
    fn compact() {
        let command = ["compact", "g.csv"];
        refused("compact", &command, "g.csv", "csv", &["hard", "first"]);
        let dir = directory("in-place");
        ok(&dir, &["compact", "g.eg", "--out", "./g.eg"]);
        ok(&dir, &["verify", "g.eg", "--deep"]);
    }

    #[test]
    fn a_plan() {
        let dir = directory("plan");
        for args in [
            &["ingest", "in.txt", "--out", "./in.txt", "--dry-run"][..],
            &["run", "pagerank", "g.csv", "--out", "./g.csv", "--dry-run"],
            &["explain", "pagerank", "g.csv", "--out", "./g.csv"],
        ] {
            let refused = run(&dir, args);
            let said = stderr(&refused);
            assert_eq!(refused.status.code(), Some(1), "{args:?}: {said}");
            assert!(
                said.contains("the same file as the input"),
                "{args:?}: {said}"
            );
        }
    }
}

/// Each command that prints a result, in each form, with the last line of its message when
/// that result cannot be printed. `run` and `ingest` come in the order that makes a result
/// computed, then served.
fn printers() -> Vec<(Vec<&'static str>, &'static str)> {
    const CHANGED: &str = "Nothing was changed.";
    const WRITTEN: &str = "Nothing was written.";
    const KEPT: &str =
        "The result is kept in g.eg: once there is room, run the same command again.";
    let mut all = vec![
        (vec!["--help"], WRITTEN),
        (vec!["run", "--help"], WRITTEN),
        (vec!["run", "pagerank", "--help"], WRITTEN),
        (vec!["info", "--help"], WRITTEN),
        (vec!["--version"], WRITTEN),
        (vec!["--json-usage"], WRITTEN),
        (
            vec!["export", "g.eg", "--out", "e.csv", "--overwrite", "--json"],
            "e.csv is written.",
        ),
        (vec!["compact", "g.eg", "--json"], "g.eg is written."),
        (
            vec!["compact", "g.eg", "--out", "c.eg", "--overwrite", "--json"],
            "c.eg is written.",
        ),
        (
            vec!["ingest", "in.txt", "--out", "n.eg", "--overwrite", "--json"],
            "n.eg is written.",
        ),
        // Up to date: opened, not rebuilt.
        (vec!["ingest", "in.txt", "--out", "n.eg", "--json"], CHANGED),
        (
            vec![
                "run",
                "degrees",
                "g.eg",
                "--out",
                "d.csv",
                "--overwrite",
                "--json",
            ],
            "d.csv is written.",
        ),
    ];
    for (command, left) in [
        (&["info", "g.eg"][..], CHANGED),
        (&["verify", "g.eg"], CHANGED),
        (&["verify", "g.eg", "--deep"], CHANGED),
        (&["explain", "pagerank", "g.eg"], WRITTEN),
        (&["run", "pagerank", "g.eg", "--dry-run"], WRITTEN),
        (&["ingest", "in.txt", "--out", "m.eg", "--dry-run"], WRITTEN),
        (&["run", "pagerank", "g.eg"], KEPT),
        (&["run", "pagerank", "g.eg", "--top", "3"], KEPT),
        (&["run", "bfs", "g.eg", "a"], WRITTEN),
    ] {
        all.push((command.to_vec(), left));
        all.push(([command, &["--json"]].concat(), left));
    }
    all
}

/// Standard output on a full disk: every command says so, ends with exit status 1, and its
/// last line is true of the files.
#[cfg(target_os = "linux")]
#[test]
fn a_result_that_cannot_be_printed_is_said_by_every_command() {
    let dir = graph("full");
    for (args, left) in printers() {
        let full = fs::File::options().write(true).open("/dev/full").unwrap();
        let (status, said) = printing_to(&dir, &args, full);
        assert_eq!(status, Some(1), "{args:?}: {said}");
        let error = "error: Cannot write standard output: No space left on device.\n\n  \
                     Ways forward:\n    check that the place it goes to can be written and has \
                     room\n";
        assert!(said.contains(error), "{args:?}: {said}");
        assert!(said.ends_with(&format!("\n\n{left}\n")), "{args:?}: {said}");
    }
    // What the last line says is there.
    for name in ["e.csv", "c.eg", "n.eg", "d.csv"] {
        assert!(dir.join(name).exists(), "{name}");
    }
    let again = document(&ok(&dir, &["run", "pagerank", "g.eg", "--json"]));
    assert_eq!(again["cached"], true, "{again}");
}

/// A reader that closed the pipe asked for no more: every command ends in silence, with the
/// status that it has when all is read.
#[test]
fn a_closed_pipe_ends_every_command_in_silence() {
    let dir = graph("closed");
    fs::write(
        dir.join("damaged.eg"),
        &fs::read(dir.join("g.eg")).unwrap()[..9000],
    )
    .unwrap();
    let mut all = printers();
    all.push((vec!["verify", "damaged.eg"], ""));
    all.push((vec!["verify", "damaged.eg", "--json"], ""));
    for (args, _) in all {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let (status, said) = printing_to(&dir, &args, writer);
        let expected = if args.contains(&"damaged.eg") { 5 } else { 0 };
        assert_eq!(status, Some(expected), "{args:?}: {said}");
        assert!(
            !said.contains("error") && !said.contains("panicked"),
            "{args:?}: {said}"
        );
        if matches!(args[0], "info" | "verify" | "explain") || args.contains(&"--help") {
            assert_eq!(said, "", "{args:?}");
        }
    }
}

/// Standard error that cannot be written changes neither the result nor the exit status.
#[cfg(target_os = "linux")]
#[test]
fn a_full_standard_error_changes_no_status() {
    let dir = graph("full-stderr");
    let status = |args: &[&str]| {
        let full = fs::File::options().write(true).open("/dev/full").unwrap();
        Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .current_dir(&dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(full)
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(status(&[]), Some(2));
    assert_eq!(status(&["run", "pagerank", "g.eg"]), Some(0));
    assert_eq!(status(&["run", "bfs", "g.eg", "zz"]), Some(6));
    assert_eq!(status(&["export", "g.eg", "--out", "e.csv"]), Some(0));
}

/// An iteration that stops at its limit says so wherever the result is said: when it is
/// computed, when it is read from the file, with `--out`, with `--json`, and in `info`. On
/// a path of three nodes with damping 1 the ranks swing for ever: 1/3 each after an even
/// number of iterations, where the answer is 1/4, 1/2, 1/4.
#[test]
fn a_result_that_did_not_converge_says_so() {
    let dir = dir("output", "converged");
    fs::write(dir.join("s.csv"), "a,b\n1,2\n2,3\n").unwrap();
    ok(&dir, &["ingest", "s.csv"]);
    let swings = ["run", "pagerank", "s.eg", "--damping", "1"];
    let words = "100 iterations, not converged";
    let warning = format!(
        "warning: pagerank: {words}.\n\n  The last iteration still changed the values by --tol \
         (0.000001) or more: they\n  are not the final ones.\n\n  Ways forward:\n    \
         --damping 0.85          the default: the values always settle\n"
    );
    let first = ok(&dir, &swings);
    assert_eq!(stderr(&first), warning);
    // Read from the file, the line of the run says it too.
    let again = ok(&dir, &swings);
    let said = stderr(&again);
    let (line, rest) = said.split_once('\n').unwrap();
    assert!(line.contains(words) && line.ends_with("kept"), "{said}");
    assert_eq!(rest, warning);
    assert_eq!(stdout(&first), stdout(&again));
    let out = ok(&dir, &[&swings[..], &["--json"]].concat());
    assert_eq!(document(&out)["meta"]["converged"], false);
    assert!(stderr(&out).ends_with(&warning), "{}", stderr(&out));
    let out = ok(&dir, &[&swings[..], &["--out", "pr.csv"]].concat());
    assert!(stderr(&out).ends_with(&warning), "{}", stderr(&out));
    let info = stdout(&ok(&dir, &["info", "s.eg"]));
    assert!(info.contains(words), "{info}");

    // One that converged has no warning.
    let settled = ok(&dir, &["run", "pagerank", "s.eg"]);
    assert_eq!(stderr(&settled), "");
    let info: Value = document(&ok(&dir, &["info", "s.eg", "--json"]));
    let kept = info["results"].as_array().unwrap();
    assert!(
        kept.iter().any(|r| r["facts"]["converged"] == true),
        "{info}"
    );
}

/// A tolerance of 0 asks for a number of iterations, as a comparison of engines does: the
/// run, the kept result and `info` say that they ran as asked, and nothing warns; the
/// document keeps the fact.
#[test]
fn a_run_of_a_given_number_of_iterations_does_not_warn() {
    let dir = graph("as-asked");
    let run = ["run", "pagerank", "g.eg", "--tol", "0", "--max-iter", "7"];
    let first = ok(&dir, &[&run[..], &["--json"]].concat());
    assert_eq!(stderr(&first), "");
    assert_eq!(document(&first)["meta"]["converged"], false);
    // Read from the file, and by a phase line that is always printed.
    let kept = stderr(&ok(&dir, &run));
    assert!(kept.contains("7 iterations, as asked"), "{kept}");
    assert_eq!(kept.lines().count(), 1, "{kept}");
    let info = stdout(&ok(&dir, &["info", "g.eg"]));
    assert!(info.contains("7 iterations, as asked"), "{info}");
    assert!(!(kept + &info).contains("converged"));
}

/// The last line of a run with `--out` says that the graph's file holds the result too: when
/// it was calculated now and when it was read from there, and not when the file cannot be
/// written or the operation keeps none. The help of `run` says it before the options.
#[test]
fn a_run_says_that_the_file_of_the_graph_keeps_its_result() {
    let dir = graph("kept-in");
    let kept = |args: &str| {
        let args = [&["run"], &*args.split(' ').collect::<Vec<_>>()].concat();
        let said = stderr(&ok(
            &dir,
            &[&args[..], &["--out", "r.csv", "--overwrite"]].concat(),
        ));
        let last = said.lines().last().unwrap();
        assert!(last.starts_with("ok r.csv | "), "{said}");
        last.ends_with(" | also kept in g.eg")
    };
    assert!(!kept("bfs g.eg a"));
    assert!(kept("pagerank g.eg"));
    assert!(kept("pagerank g.eg"));
    let mut permissions = fs::metadata(dir.join("g.eg")).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(dir.join("g.eg"), permissions).unwrap();
    // The administrator writes such a file too.
    if fs::File::options()
        .write(true)
        .open(dir.join("g.eg"))
        .is_err()
    {
        assert!(!kept("components g.eg"));
        assert!(kept("pagerank g.eg"));
    }
    let help = stdout(&ok(&dir, &["run", "--help"]));
    let (before, _) = help.split_once("\nOptions\n").unwrap();
    let before = before.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = "is kept in GRAPH, and the same call reads it from there.";
    assert!(before.contains(line), "{help}");
}

/// The way that the warning gives converges: it is run as it is printed, for each damping,
/// tolerance and precision, on a path, whose ranks swing the longest, and on a graph with
/// a node without out-links.
#[test]
fn the_way_of_a_result_that_did_not_converge_converges() {
    let dir = dir("output", "ways");
    fs::write(dir.join("path.csv"), "a,b\n1,2\n2,3\n").unwrap();
    fs::write(dir.join("arcs.csv"), "source,target\n1,2\n2,1\n2,3\n4,1\n").unwrap();
    let mut given = 0;
    for graph in ["path", "arcs"] {
        ok(&dir, &["ingest", &format!("{graph}.csv")]);
        let graph = format!("{graph}.eg");
        for damping in ["1", "0.99", "0.85"] {
            for tol in ["0.000001", "0.000000001"] {
                for precision in ["full", "low"] {
                    let call = format!(
                        "run pagerank {graph} --damping {damping} --tol {tol} \
                         --precision {precision} --max-iter 5"
                    );
                    let said = stderr(&ok(&dir, &call.split(' ').collect::<Vec<_>>()));
                    let Some((_, ways)) = said.split_once("Ways forward:\n") else {
                        continue;
                    };
                    let way = ways.trim().split("  ").next().unwrap().trim();
                    // The option of the way takes the place of the one that the call had.
                    let mut args: Vec<&str> = call.split(' ').collect();
                    for option in way.split(" --").map(|o| o.trim_start_matches("--")) {
                        let (name, value) = option.split_once(' ').unwrap();
                        let at = args.iter().position(|a| a.strip_prefix("--") == Some(name));
                        args[at.unwrap() + 1] = value;
                    }
                    let said = stderr(&ok(&dir, &args));
                    assert!(!said.contains("not converged"), "{args:?}: {said}");
                    given += 1;
                }
            }
        }
    }
    assert!(given >= 20, "{given} ways");
}
