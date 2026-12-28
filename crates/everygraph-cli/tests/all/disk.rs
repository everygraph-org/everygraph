// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Outputs and graph files that cannot be written, as a user meets them: what a command
//! says before its work, what it says after it, and what is left in the files (P-5 of
//! `docs/ux-contract.md`).

#![forbid(unsafe_code)]
#![allow(clippy::print_stderr, reason = "a test says what it could not check")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use everygraph_oracle::scratch::small_disk;
use serde_json::Value;

use crate::support::{dir, document, run, schema, stderr};

/// A directory with the graph `g.eg`, of eight nodes.
fn graph(name: &str) -> PathBuf {
    graph_of(name, "a b\nb c\nc a\nc i\nd e\ne f\nh a\n")
}

/// A directory with the graph `g.eg` of `edges`.
fn graph_of(name: &str, edges: &str) -> PathBuf {
    let dir = dir("disk", name);
    fs::write(dir.join("g.txt"), edges).unwrap();
    let out = run(&dir, &["ingest", "g.txt", "--undirected"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    dir
}

/// Every file under `dir`, by its path, with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    found
}

/// Runs `args` with `--json`: its status, its document, and what it said.
fn json(dir: &Path, args: &[&str], form: &str) -> (Option<i32>, Value, String) {
    let out = run(dir, &[args, &["--json"]].concat());
    let doc = document(&out);
    schema::check(form, &doc).unwrap_or_else(|e| panic!("{args:?}: {e}: {doc}"));
    (out.status.code(), doc, stderr(&out))
}

/// An output that cannot be created is refused before the work, with the words of a failed
/// write, by every command that takes `--out`: no file is made, a file that was there is as
/// it was, and the graph file keeps no result, so nothing was computed.
#[test]
fn an_output_that_cannot_be_created_is_refused_before_the_work() {
    let dir = graph("before");
    fs::create_dir_all(dir.join("taken.csv/inside")).unwrap();
    fs::create_dir_all(dir.join("taken.eg")).unwrap();
    // Left by a stopped run, or being written by another.
    fs::write(dir.join("rows.csv.partial"), "another's").unwrap();
    let before = files(&dir);
    let missing = std::io::Error::from_raw_os_error(if cfg!(windows) { 3 } else { 2 });
    let missing = missing.to_string();
    let missing = missing.split(" (os error").next().unwrap();
    // Windows ends its reason with a full stop.
    let missing = missing.trim_end_matches('.');
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut cases = vec![
        (vec!["run", "pagerank", "g.eg"], "none/rows.csv", missing),
        (
            vec!["run", "communities", "g.eg"],
            "none/rows.parquet",
            missing,
        ),
        (
            vec!["run", "pagerank", "g.eg", "--overwrite"],
            "taken.csv",
            "Is a directory",
        ),
        (
            vec!["run", "pagerank", "g.eg"],
            "taken.csv",
            "Is a directory",
        ),
        (
            vec!["export", "g.eg", "--overwrite"],
            "taken.csv",
            "Is a directory",
        ),
        (
            vec!["compact", "g.eg", "--overwrite"],
            "taken.eg",
            "Is a directory",
        ),
        (
            vec!["ingest", "g.txt", "--undirected", "--overwrite"],
            "taken.eg",
            "Is a directory",
        ),
        (
            vec!["ingest", "g.txt", "--undirected", "--temp-dir", "."],
            "none/g.eg",
            missing,
        ),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let closed = dir.join("closed");
        fs::create_dir(&closed).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)).unwrap();
        // Root writes there all the same.
        if fs::write(closed.join("probe"), "").is_ok() {
            fs::remove_file(closed.join("probe")).unwrap();
            eprintln!("root here: a directory closed to this user was not checked");
        } else {
            let args = vec!["run", "pagerank", "g.eg"];
            cases.push((args, "closed/rows.csv", "Permission denied"));
        }
    }
    for (args, out, why) in &cases {
        let args = [&args[..], &["--out", out]].concat();
        let (status, doc, said) = json(&dir, &args, "error");
        assert_eq!(status, Some(1), "{args:?}: {said}");
        assert_eq!(
            (&doc["error"], &doc["path"]),
            (&"IoError".into(), &(*out).into())
        );
        assert_eq!(doc["changed"], false);
        let expected = format!(
            "error: Cannot write {out}: {why}.\n\n  Ways forward:\n    check that the directory \
             exists, can be written and has room\n\nNothing was written.\n"
        );
        // The reason is the system's, and a long one goes on in the next line.
        let (first, rest) = said.split_once("\n\n").unwrap();
        let said = format!("{}\n\n{rest}", first.replace("\n  ", " "));
        assert_eq!(said, expected, "{args:?}");
        assert_eq!(files(&dir), before, "{args:?}");
    }
    // The checks do not stand in the way of an output that can be written.
    let args = ["run", "pagerank", "g.eg", "--out", "rows.csv"];
    assert_eq!(json(&dir, &args, "result").0, Some(0));
    assert_eq!(json(&dir, &args, "error").1["error"], "OutputExists");
    let again = [&args[..], &["--overwrite"]].concat();
    assert_eq!(json(&dir, &again, "result").1["cached"], true);
    assert!(!dir.join("rows.csv.partial").exists());
}

/// A disk that fills after the check, here a device that is always full under the
/// output's temporary name: the last line says that the result is kept, also when it was
/// kept before, and the same command then only writes it. A result that is not kept is
/// lost, and nothing says otherwise.
#[cfg(target_os = "linux")]
#[test]
fn an_output_that_fails_after_the_work_says_that_the_result_is_kept() {
    let dir = graph("after");
    let full = || std::os::unix::fs::symlink("/dev/full", dir.join("rows.csv.partial")).unwrap();
    let kept = "The result is kept in g.eg: once there is room, run the same command again.\n";
    let args = ["run", "pagerank", "g.eg", "--out", "rows.csv"];
    for changed in [true, false] {
        full();
        let (status, doc, said) = json(&dir, &args, "error");
        assert_eq!((status, &doc["changed"]), (Some(1), &changed.into()));
        assert!(
            said.contains("error: Cannot write rows.csv: No space left on device.\n")
                && said.ends_with(&format!("can be written and has room\n\n{kept}")),
            "{said}"
        );
        assert!(!dir.join("rows.csv").exists() && !dir.join("rows.csv.partial").exists());
    }
    assert_eq!(json(&dir, &args, "result").1["cached"], true);
    fs::remove_file(dir.join("rows.csv")).unwrap();
    full();
    let lost = ["run", "bfs", "g.eg", "a", "--out", "rows.csv"];
    let (_, doc, said) = json(&dir, &lost, "error");
    assert_eq!(doc["changed"], false);
    assert!(said.ends_with("\nNothing was written.\n"), "{said}");
}

/// A run whose graph file cannot be written says so in one line before its work, prints
/// its result, and leaves the file as it is; its plan says it too.
#[test]
fn a_result_that_a_read_only_file_cannot_keep_is_said_before_the_work() {
    let dir = graph("read-only");
    let path = dir.join("g.eg");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    if fs::File::options().write(true).open(&path).is_ok() {
        eprintln!("root here: a file closed to this user was not checked");
        return;
    }
    let before = files(&dir);
    let line = "The result will not be kept in g.eg: the file cannot be written.";
    let (status, doc, said) = json(&dir, &["run", "kcore", "g.eg"], "result");
    assert_eq!((status, &doc["stored_in"]), (Some(0), &Value::Null));
    assert_eq!(said, format!("warning: {line}\n"));
    let (_, plan, _) = json(&dir, &["explain", "kcore", "g.eg"], "plan");
    assert_eq!(plan["output"]["unkept"]["reason"], line);
    assert_eq!(files(&dir), before);
    // An operation that keeps no result has nothing to warn of.
    assert_eq!(json(&dir, &["run", "bfs", "g.eg", "a"], "result").2, "");
}

/// `text` on one line.
#[cfg(target_os = "linux")]
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The disk of the graph file, or of the output, is short.
#[cfg(target_os = "linux")]
#[test]
fn a_small_disk_is_told_before_the_work() {
    const TEST: &str = "disk::a_small_disk_is_told_before_the_work";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.as_path();
    // Pairs of integers: components of many digits, and an output that takes more than the
    // rounding to blocks.
    let edges: String = (1..2000)
        .map(|v| format!("{} {}\n", 2 * v, 2 * v + 1))
        .collect();
    let home = graph_of("small", &edges);
    let (small, fill) = (disk.join("g.eg"), disk.join("fill"));
    fs::copy(home.join("g.eg"), &small).unwrap();
    let before = fs::read(&small).unwrap();
    // Leaves `free` bytes of the disk.
    let leave = |free: u64| {
        let _ = fs::remove_file(&fill);
        let now = everygraph_io::storage(disk).unwrap().free_bytes.unwrap();
        fs::write(&fill, vec![1; usize::try_from(now - free).unwrap()]).unwrap();
        assert_eq!(everygraph_io::storage(disk).unwrap().free_bytes, Some(free));
    };
    let (g, rows) = (small.to_str().unwrap(), disk.join("rows.csv"));
    let rows = rows.to_str().unwrap();

    leave(4096);
    let (status, doc, said) = json(disk, &["run", "components", g], "result");
    assert_eq!((status, &doc["stored_in"]), (Some(0), &Value::Null));
    let line = "warning: The result will not be kept in g.eg: it needs ";
    assert!(
        said.starts_with(line) && flat(&said).ends_with(", and 4.1 kB are free."),
        "{said}"
    );
    assert!(said.lines().all(|l| l.len() <= 80), "{said}");
    // An output on another disk is written all the same.
    let elsewhere = home.join("rows.csv");
    let to = ["run", "components", g, "--out", elsewhere.to_str().unwrap()];
    assert_eq!(json(disk, &to, "result").0, Some(0));
    assert!(elsewhere.exists());
    // One on this disk is refused before the work, and in the plan.
    let call = ["run", "components", g, "--out", rows];
    let (status, doc, said) = json(disk, &call, "error");
    assert_eq!(
        (status, &doc["error"]),
        (Some(4), &"InsufficientDisk".into())
    );
    assert_eq!(
        (&doc["step"], &doc["available_bytes"]),
        (&"components".into(), &4096.into())
    );
    assert!(
        said.contains("rows.csv takes up to ") && said.ends_with("\nNothing was written.\n"),
        "{said}"
    );
    let (status, plan, _) = json(disk, &[&call[..], &["--dry-run"]].concat(), "plan");
    assert_eq!((status, &plan["fits"]), (Some(4), &false.into()));
    assert_eq!(plan["refusal"], doc);
    assert_eq!(fs::read(&small).unwrap(), before);
    let mut left: Vec<_> = files(disk).into_keys().collect();
    left.sort();
    assert_eq!(left, [fill.clone(), small.clone()]);
    // The bound counts the digits of the integers: the file of the other disk holds it.
    let most = doc["needs_bytes"].as_u64().unwrap();
    assert!(fs::metadata(&elsewhere).unwrap().len() <= most, "{doc}");

    // The two rooms are one: with room for each alone, the output goes first, also under
    // another path of the disk, and the result is not kept; with room for both it is.
    let result = plan["output"]["unkept"]["needs_bytes"].as_u64().unwrap();
    let other_path = home.join("link");
    std::os::unix::fs::symlink(disk, &other_path).unwrap();
    let other_path = other_path.join("rows.csv");
    let blocks = |bytes: u64| bytes.next_multiple_of(4096);
    let one = blocks(result.max(most));
    assert!(one < result + most, "{result} and {most} bytes");
    for (free, out, kept) in [
        (one, Path::new(rows), false),
        (one, other_path.as_path(), false),
        (blocks(result) + blocks(most), Path::new(rows), true),
    ] {
        leave(free);
        let call = ["run", "components", g, "--out", out.to_str().unwrap()];
        let (status, plan, _) = json(disk, &[&call[..], &["--dry-run"]].concat(), "plan");
        assert_eq!((status, &plan["fits"]), (Some(0), &true.into()));
        let unkept = &plan["output"]["unkept"]["reason"];
        assert_eq!(unkept.is_null(), kept, "{plan}");
        let (status, _, said) = json(disk, &call, "result");
        assert_eq!(status, Some(0), "{said}");
        let line = unkept.as_str().map(|line| format!("warning: {line}"));
        assert_eq!(flat(&said), line.unwrap_or_default());
        assert_eq!(fs::read(&small).unwrap() == before, !kept);
        assert_eq!(fs::read(out).unwrap(), fs::read(&elsewhere).unwrap());
        fs::remove_file(out).unwrap();
    }
    fs::remove_file(fill).unwrap();
    fs::remove_file(small).unwrap();
}
