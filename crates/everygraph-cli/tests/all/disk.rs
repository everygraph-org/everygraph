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
    // So is a folder for the scratch that is not there, by the dry run too.
    let args = "ingest g.txt --undirected --overwrite --dry-run --temp-dir none";
    let args: Vec<_> = args.split(' ').collect();
    let (status, doc, said) = json(&dir, &args, "error");
    assert_eq!((status, &doc["path"]), (Some(1), &"none".into()), "{said}");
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
        assert_eq!((status, &doc["changed"]), (Some(4), &changed.into()));
        assert_eq!(
            (&doc["error"], &doc["step"], &doc["when"]),
            (
                &"InsufficientDisk".into(),
                &"pagerank".into(),
                &"checkpoint".into()
            )
        );
        let full = "error: Not enough disk space to go on.\n\n  pagerank could not write rows.csv: \
                    its disk is full.\n";
        assert!(said.contains(full) && said.ends_with(kept), "{said}");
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

/// Leaves `free` bytes of the small `disk`, with a file that takes the rest; gives that file.
#[cfg(target_os = "linux")]
fn leave(disk: &Path, free: u64) -> PathBuf {
    let fill = disk.join("fill");
    let _ = fs::remove_file(&fill);
    let now = everygraph_io::storage(disk).unwrap().free_bytes.unwrap();
    fs::write(&fill, vec![1; usize::try_from(now - free).unwrap()]).unwrap();
    assert_eq!(everygraph_io::storage(disk).unwrap().free_bytes, Some(free));
    fill
}

/// The bytes of the blocks that hold `bytes` of a small disk.
#[cfg(target_os = "linux")]
fn blocks(bytes: &Value) -> u64 {
    bytes.as_u64().unwrap().next_multiple_of(4096)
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
    let disk = disk.path();
    // Pairs of integers: components of many digits, and an output that takes more than the
    // rounding to blocks.
    let edges: String = (1..2000)
        .map(|v| format!("{} {}\n", 2 * v, 2 * v + 1))
        .collect();
    let home = graph_of("small", &edges);
    let small = disk.join("g.eg");
    fs::copy(home.join("g.eg"), &small).unwrap();
    let before = fs::read(&small).unwrap();
    let (g, rows) = (small.to_str().unwrap(), disk.join("rows.csv"));
    let rows = rows.to_str().unwrap();

    let fill = leave(disk, 4096);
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
        said.contains("rows.csv takes at least ") && said.ends_with("\nNothing was written.\n"),
        "{said}"
    );
    let (status, plan, _) = json(disk, &[&call[..], &["--dry-run"]].concat(), "plan");
    assert_eq!((status, &plan["fits"]), (Some(4), &false.into()));
    assert_eq!(plan["refusal"], doc);
    assert_eq!(fs::read(&small).unwrap(), before);
    let mut left: Vec<_> = files(disk).into_keys().collect();
    left.sort();
    assert_eq!(left, [fill.clone(), small.clone()]);
    // The least counts no digit that may not be there, and the most, by the digits of the
    // integers, is near the file.
    let size = fs::metadata(&elsewhere).unwrap().len();
    assert!(doc["needs_bytes"].as_u64().unwrap() <= size, "{doc}");
    let most = size + size / 8 + 4096;

    // The two rooms are one: with room for each alone, the output goes first, also under
    // another path of the disk, and the result is not kept; with room for both it is.
    let result = &plan["output"]["unkept"]["needs_bytes"];
    let other_path = home.join("link");
    std::os::unix::fs::symlink(disk, &other_path).unwrap();
    let other_path = other_path.join("rows.csv");
    let (result, output) = (blocks(result), blocks(&most.into()));
    let one = result.max(output);
    for (free, out, kept) in [
        (one, Path::new(rows), false),
        (one, other_path.as_path(), false),
        (result + output, Path::new(rows), true),
    ] {
        leave(disk, free);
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

/// `export` and `compact` compare what they write with the free bytes of its disk before the
/// work: less than the least is refused, with nothing written, and a file that may not fit is told
/// and written. The source of truth is the size of each file on a disk that has room for it. It
/// fails when either command leaves out the check, or refuses for the high end of its estimate.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_too_small_for_a_table_or_a_copy_is_told_before_the_work() {
    const TEST: &str = "disk::a_disk_too_small_for_a_table_or_a_copy_is_told_before_the_work";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    // Identifiers of one digit and of ten: the least of an export is far from its most.
    let edges: String = (0..8000)
        .map(|i| format!("{} {}\n", i % 10, 4_000_000_000_u64 + i))
        .collect();
    let home = graph_of("told", &edges);
    let whole = |args: &[&str], out: &str| {
        let written = [args, &["--out", out]].concat();
        assert_eq!(json(&home, &written, "file").0, Some(0));
        fs::metadata(home.join(out)).unwrap().len()
    };
    let export = ["export", "g.eg"];
    let compact = ["compact", "g.eg"];
    for (args, out, size) in [
        (export, "rows.csv", whole(&export, "rows.csv")),
        (export, "rows.arrow", whole(&export, "rows.arrow")),
        (compact, "copy.eg", whole(&compact, "copy.eg")),
    ] {
        let target = disk.join(out);
        let args = [&args[..], &["--out", target.to_str().unwrap()]].concat();
        let fill = leave(disk, 4096);
        let (status, doc, said) = json(&home, &args, "error");
        assert_eq!(
            (status, &doc["error"], &doc["step"]),
            (Some(4), &"InsufficientDisk".into(), &args[0].into())
        );
        assert_eq!(doc["available_bytes"], 4096);
        let least = doc["needs_bytes"].as_u64().unwrap();
        assert!(least <= size, "{least} and {size} bytes: {said}");
        assert!(
            said.contains(&format!("{out} takes at least "))
                && said.ends_with("\nNothing was written.\n"),
            "{said}"
        );
        assert!(files(disk).into_keys().eq([fill.clone()]), "{said}");
        // Its file fits: it is written, also where its estimate does not.
        leave(disk, size.next_multiple_of(4096));
        let (status, _, said) = json(&home, &args, "file");
        assert_eq!(status, Some(0), "{said}");
        let told = format!("warning: {out} takes up to ");
        assert_eq!(said.contains(&told), out != "copy.eg", "{said}");
        fs::remove_file(target).unwrap();
        fs::remove_file(fill).unwrap();
    }
}

/// An answer that is there is written, though its disk may have no room for the most that it takes:
/// that is told, and only a disk that fills refuses it. A query knows how many rows it has at its
/// end, and the digits of a run are known then. The source of truth is the size of the file on a
/// disk that has room for it, and its bytes. It fails when an estimate refuses an answer, when
/// nothing is told, or when a part of a file stays.
#[cfg(target_os = "linux")]
#[test]
fn an_answer_is_written_where_its_disk_may_be_too_small() {
    const TEST: &str = "disk::an_answer_is_written_where_its_disk_may_be_too_small";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    let edges: String = (0..5000)
        .map(|i| format!("7 {}\n", 4_000_000_000_u64 + i))
        .collect();
    let home = graph_of("query", &edges);
    let (elsewhere, target) = (home.join("rows.csv"), disk.join("rows.csv"));
    let told = "warning: rows.csv takes up to ";
    for call in [
        &["query", "neighbors", "g.eg", "7", "--limit", "10000"][..],
        &["run", "components", "g.eg"],
    ] {
        let ask = |out: &Path, form| {
            let out = ["--out", out.to_str().unwrap()];
            json(&home, &[call, &out].concat(), form)
        };
        let (status, _, said) = ask(&elsewhere, "result");
        assert_eq!((status, said.contains(told)), (Some(0), false), "{said}");
        let whole = fs::read(&elsewhere).unwrap();
        fs::remove_file(&elsewhere).unwrap();
        let size = (whole.len() as u64).next_multiple_of(4096);
        let fill = leave(disk, size);
        let (status, _, said) = ask(&target, "result");
        assert_eq!((status, said.contains(told)), (Some(0), true), "{said}");
        let still = "The work goes on, and stops if the disk fills.";
        assert!(flat(&said).contains(still), "{said}");
        assert_eq!(fs::read(&target).unwrap(), whole);
        fs::remove_file(&target).unwrap();

        leave(disk, size - 4096);
        let (status, doc, said) = ask(&target, "error");
        assert_eq!(
            (status, &doc["error"], &doc["when"]),
            (Some(4), &"InsufficientDisk".into(), &"checkpoint".into())
        );
        assert!(
            said.contains(told) && said.contains("could not write rows.csv: its disk is full."),
            "{said}"
        );
        assert!(files(disk).into_keys().eq([fill.clone()]), "{said}");
        fs::remove_file(fill).unwrap();
    }
}

/// With the scratch on another disk than the graph file, the plan of an ingest gives the free
/// bytes of both, each with its name, and with one disk the one figure (P-2). The source of truth
/// is what the system says of the two file systems, the project's disk and a small one. It fails
/// when the plan takes the two for one, or shows the disk of the graph file alone.
#[cfg(target_os = "linux")]
#[test]
fn the_free_bytes_of_two_disks_are_both_in_the_plan() {
    const TEST: &str = "disk::the_free_bytes_of_two_disks_are_both_in_the_plan";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let dir = graph("two-disks");
    let call = [
        "ingest",
        "g.txt",
        "--undirected",
        "--dry-run",
        "--overwrite",
    ];
    let small = [&call[..], &["--temp-dir", disk.to_str().unwrap()]].concat();
    let free = everygraph_io::storage(&disk).unwrap().free_bytes;
    let (_, plan, _) = json(&dir, &small, "plan");
    assert_eq!(plan["scratch"]["free_bytes"].as_u64(), free, "{plan}");
    assert_eq!(plan["scratch"]["on_output_disk"], false);
    assert_ne!(plan["output"]["free_bytes"].as_u64(), free);
    let text = |args: &[&str]| {
        let out = run(&dir, args);
        let text = flat(&String::from_utf8_lossy(&out.stdout));
        let (_, line) = text.split_once(" machine ").expect("a plan block");
        line.split_once(" budget ").unwrap().0.to_owned()
    };
    let both = text(&small);
    assert!(
        both.contains(" | 260 kB free for scratch, ") && both.ends_with(" free for the output"),
        "{both}"
    );
    let (_, plan, _) = json(&dir, &call, "plan");
    assert_eq!(plan["scratch"]["on_output_disk"], true);
    let one = text(&call);
    assert!(
        one.ends_with(" free on disk") && one.matches("free").count() == 2,
        "{one}"
    );
}

/// A disk that fills under the scratch of an ingest is a refusal, with the folder that has no
/// room, and nothing is written; with room the same ingest ends. It fails when an error of the
/// scratch files stays one of the system.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_fills_under_the_scratch_of_an_ingest_is_a_refusal() {
    const TEST: &str = "disk::a_disk_that_fills_under_the_scratch_of_an_ingest_is_a_refusal";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let dir = dir("disk", "scratch-fills");
    // Names, whose runs take more than the disk has, though the least of them does not.
    let edges: String = (0..3000)
        .map(|i| format!("name-{i} other-{}\n", i / 2))
        .collect();
    fs::write(dir.join("names.txt"), edges).unwrap();
    let call = ["ingest", "names.txt", "--directed"];
    let small = [&call[..], &["--temp-dir", disk.to_str().unwrap()]].concat();
    let (status, doc, said) = json(&dir, &small, "error");
    assert_eq!(
        (status, &doc["error"], &doc["step"], &doc["when"]),
        (
            Some(4),
            &"InsufficientDisk".into(),
            &"ingest".into(),
            &"checkpoint".into()
        ),
        "{said}"
    );
    let folder = doc["path"].as_str().unwrap();
    assert!(folder.starts_with(disk.to_str().unwrap()), "{doc}");
    let why = format!("ingest could not write its scratch in {folder}: its disk is full.");
    assert!(flat(&said).contains(&why), "{said}");
    assert!(!dir.join("names.eg").exists() && files(&disk).is_empty());
    assert_eq!(json(&dir, &call, "file").0, Some(0));
}

/// What an ingest of a small disk is given beyond the least that its refusal asks for: the blocks
/// that its files do not fill, its manifest while it is written again, and what the buffer of the
/// file of its weights may hold.
#[cfg(target_os = "linux")]
const BESIDE: u64 = (8 << 12) + (64 << 10);

/// An ingest compares its scratch with the free bytes of its disk before it reads, in a dry run
/// too: the least that it writes refuses, and what is likely only warns, there and at its cut.
/// There it compares what it still writes, and keeps what it finished: the same command is then
/// checked at its cut alone, however little is free, and goes on once there is the room that is
/// asked for. The source of truth is the disk, which has at each run the bytes that the refusal
/// before it named. It fails when what is likely refuses, when the cut has no check, or when a run
/// that kept its identifiers is checked as one that writes them.
#[cfg(target_os = "linux")]
#[test]
fn an_ingest_checks_its_scratch_before_it_reads_and_at_its_cut() {
    const TEST: &str = "disk::an_ingest_checks_its_scratch_before_it_reads_and_at_its_cut";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    let home = dir("disk", "scratch-checked");
    // Few names in many rows, with weights: most of the scratch is of the rows.
    let name = |i: u32| format!("a-name-of-some-length-{}", i % 300);
    let rows: String = (0..20_000)
        .map(|i| format!("{} {} {}.5\n", name(i), name(7 * i + 1), i % 9))
        .collect();
    fs::write(home.join("w.txt"), rows).unwrap();
    let call = "ingest w.txt --directed --header no --weight 3 --threads 1 --out g.eg --temp-dir";
    let call: Vec<_> = call.split(' ').chain([disk.to_str().unwrap()]).collect();
    let dry_run = [&call[..], &["--dry-run"]].concat();

    let fill = leave(disk, 4096);
    let (status, first, said) = json(&home, &call, "error");
    let refused = (Some(4), &"InsufficientDisk".into(), &4096.into());
    assert_eq!(
        (status, &first["error"], &first["available_bytes"]),
        refused
    );
    assert_eq!(first["path"], disk.to_str().unwrap());
    assert!(
        flat(&said).contains("error: Not enough disk space for this step. ingest writes at least "),
        "{said}"
    );
    assert!(
        said.contains("--temp-dir DIR ") && said.ends_with("\nNothing was written.\n"),
        "{said}"
    );
    let (status, plan, _) = json(&home, &dry_run, "plan");
    assert_eq!(
        (status, &plan["fits"], &plan["refusal"]),
        (Some(4), &false.into(), &first)
    );

    let whole = blocks(&first["needs_bytes"]);
    leave(disk, whole);
    let may_not_fit = "warning: ingest writes about ";
    let (status, plan, said) = json(&home, &dry_run, "plan");
    assert_eq!((status, &plan["fits"]), (Some(0), &true.into()));
    assert!(said.starts_with(may_not_fit), "{said}");
    assert!(files(disk).into_keys().eq([fill.clone()]) && !home.join("g.eg").exists());
    let checked_at_its_cut = || {
        let (status, cut, said) = json(&home, &call, "error");
        assert_eq!(
            (status, &cut["error"], &cut["when"]),
            (Some(4), &"InsufficientDisk".into(), &"checkpoint".into()),
            "{said}"
        );
        let bytes = |key| cut[key].as_u64().unwrap();
        let [needs, free] = ["needs_bytes", "available_bytes"].map(bytes);
        assert!(free < needs && needs < whole, "{cut}");
        let words = flat(&said);
        for part in [
            "ingest still writes at least ",
            "free at least ",
            " there to go on from here Kept reading, identifiers in ",
            ": once there is room, run the same command again.",
        ] {
            assert!(words.contains(part), "{part}: {said}");
        }
        (needs, said)
    };
    let (still, said) = checked_at_its_cut();
    assert!(said.starts_with(may_not_fit), "{said}");
    leave(disk, 4096);
    let (again, said) = checked_at_its_cut();
    assert!(again == still && !said.contains("warning"), "{said}");

    leave(disk, still.next_multiple_of(4096) + BESIDE);
    let (status, _, said) = json(&home, &call, "file");
    assert_eq!(status, Some(0), "{said}");
    assert!(said.contains("Continuing the run stopped "), "{said}");
    let may_fill = "warning: ingest still writes about ";
    assert!(said.contains(may_fill), "{said}");
    assert!(files(disk).into_keys().eq([fill]) && home.join("g.eg").exists());
}

/// The graph file of an ingest is compared with the free bytes of its own disk, at the cut too, and
/// with its scratch on the same disk the two together: each alone would fit there. It warns of what
/// is likely, never of the most, which can be many times what it writes. A graph that the disk does
/// not take in the end, though its least did, is a refusal, and no error to report. The source of
/// truth is the disk, as above. It fails when the two files are compared one by one, when the
/// scratch of another disk counts, when the most warns, or when a write of the graph file that
/// fails is told as an error of the build.
#[cfg(target_os = "linux")]
#[test]
fn an_ingest_checks_its_graph_file_alone_and_with_its_scratch() {
    const TEST: &str = "disk::an_ingest_checks_its_graph_file_alone_and_with_its_scratch";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    let home = dir("disk", "graph-checked");
    let rows: String = (0..5000)
        .map(|i| format!("{} {} {}.5\n", i % 700, (i * 37 + 5) % 700, i % 9))
        .collect();
    fs::write(home.join("w.txt"), rows).unwrap();
    let here = disk.join("g.eg");
    let call = |out: &Path, scratch: &Path| {
        let paths = [
            "--out",
            out.to_str().unwrap(),
            "--temp-dir",
            scratch.to_str().unwrap(),
        ];
        let call = "ingest w.txt --directed --weight 3 --threads 1".split(' ');
        call.chain(paths).map(str::to_owned).collect::<Vec<_>>()
    };
    let ingest = |out: &Path, scratch: &Path, form: &str| {
        let call = call(out, scratch);
        json(
            &home,
            &call.iter().map(String::as_str).collect::<Vec<_>>(),
            form,
        )
    };

    let fill = leave(disk, 16 * 4096);
    let (status, both, said) = ingest(&here, disk, "error");
    assert_eq!(
        (status, &both["error"]),
        (Some(4), &"InsufficientDisk".into()),
        "{said}"
    );
    let said = flat(&said);
    assert!(
        said.contains(" ingest writes at least ")
            && said.contains(" of scratch and g.eg together, and 65.5 kB are free on their disk. "),
        "{said}"
    );
    // The graph has no room there alone.
    assert!(
        said.contains(" --out FILE a file on another disk, with at least ")
            && !said.contains(" --temp-dir DIR "),
        "{said}"
    );
    // With the graph elsewhere the same room is enough, though less than what is likely, which is
    // told. With that much nothing is said of the most, which is more than there is.
    let elsewhere = home.join("g.eg");
    let mut dry_run = call(&elsewhere, disk);
    dry_run.push("--dry-run".to_owned());
    let dry_run: Vec<_> = dry_run.iter().map(String::as_str).collect();
    let (_, plan, _) = json(&home, &dry_run, "plan");
    let (status, _, said) = ingest(&elsewhere, disk, "file");
    assert_eq!(status, Some(0), "{said}");
    assert!(
        said.starts_with("warning: ingest writes about ") && flat(&said).contains(" 65.5 kB "),
        "{said}"
    );
    let scratch = &plan["estimate"]["scratch_bytes"];
    let likely = blocks(&scratch["value"]);
    assert!(likely < scratch["high"].as_u64().unwrap(), "{scratch}");
    leave(disk, likely);
    fs::remove_file(&elsewhere).unwrap();
    let (status, _, said) = ingest(&elsewhere, disk, "file");
    assert_eq!(status, Some(0), "{said}");
    assert!(!said.contains("warning"), "{said}");
    assert!(files(disk).into_keys().eq([fill.clone()]));

    // With the scratch elsewhere: refused before the work, then at the cut, where the figure is
    // nearer, and then the least fits, but not the graph.
    leave(disk, 4096);
    let (status, before, said) = ingest(&here, &home, "error");
    assert_eq!(
        (status, &before["path"]),
        (Some(4), &here.to_str().unwrap().into()),
        "{said}"
    );
    assert!(
        said.contains("  g.eg takes at least ") && said.contains("--out FILE "),
        "{said}"
    );
    leave(disk, blocks(&before["needs_bytes"]));
    let (status, cut, said) = ingest(&here, &home, "error");
    assert_eq!(
        (status, &cut["when"]),
        (Some(4), &"checkpoint".into()),
        "{said}"
    );
    assert!(
        flat(&said).contains("to go on. g.eg takes at least ")
            && flat(&said).contains(" Kept reading, identifiers in "),
        "{said}"
    );
    leave(disk, blocks(&cut["needs_bytes"]));
    let (status, full, said) = ingest(&here, &home, "error");
    assert_eq!(
        (status, &full["error"], &full["needs_bytes"]),
        (Some(4), &"InsufficientDisk".into(), &Value::Null),
        "{said}"
    );
    assert!(
        said.contains("  ingest could not write g.eg: its disk is full.\n"),
        "{said}"
    );
    assert!(
        flat(&said).contains(" Kept reading, identifiers in ") && !here.exists(),
        "{said}"
    );
    fs::remove_file(fill).unwrap();
    assert_eq!(ingest(&here, &home, "file").0, Some(0));
    fs::remove_file(here).unwrap();
}

/// A compressed input whose plain text is not known has a guess for its files: it warns and does
/// not refuse, for the text may be short. Once the plain copy is there its sample decides, and the
/// copy is kept: it has its room, and is no part of what the ingest still writes. The source of
/// truth is the disk, as above. It fails when the guess refuses, when the check after the copy is
/// left out, or when what is there is counted again.
#[cfg(target_os = "linux")]
#[test]
fn an_ingest_checks_its_disk_again_once_it_has_its_plain_copy() {
    use std::io::Write as _;

    const TEST: &str = "disk::an_ingest_checks_its_disk_again_once_it_has_its_plain_copy";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    let home = dir("disk", "copy-checked");
    let write = |rows: &str| {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(rows.as_bytes()).unwrap();
        fs::write(home.join("c.txt.gz"), gz.finish().unwrap()).unwrap();
    };
    let call = "ingest c.txt.gz --directed --header no --weight 3 --threads 1 --out g.eg --overwrite --temp-dir";
    let call: Vec<_> = call.split(' ').chain([disk.to_str().unwrap()]).collect();
    let rows = |rows: u32| -> String {
        (0..rows)
            .map(|i| format!("{} {} {}.5\n", i % 8, i % 9, i % 9))
            .collect()
    };
    let guess = "warning: ingest writes about ";

    // The text is much shorter than the guess of a text that is random.
    let short: String = (0..4000_u32)
        .map(|i| {
            format!(
                "{} {} 1\n",
                i.wrapping_mul(2_654_435_769) % 997,
                i.wrapping_mul(40_503) % 991
            )
        })
        .collect();
    write(&short);
    let fill = leave(disk, 30 * 4096);
    let (status, _, said) = json(&home, &call, "file");
    assert_eq!(status, Some(0), "{said}");
    assert!(said.starts_with(guess), "{said}");

    // The disk takes the copy and the small files of the job, and little beside them.
    let text = rows(12_500);
    write(&text);
    leave(disk, (text.len() as u64).next_multiple_of(4096) + (4 << 12));
    let (status, copied, said) = json(&home, &call, "error");
    assert_eq!(
        (status, &copied["error"], &copied["when"]),
        (Some(4), &"InsufficientDisk".into(), &"checkpoint".into()),
        "{said}"
    );
    assert!(said.starts_with(guess), "{said}");
    assert!(
        flat(&said).contains("ingest still writes at least ")
            && flat(&said).contains(" Kept the plain copy in "),
        "{said}"
    );
    let needs = copied["needs_bytes"].as_u64().unwrap();
    assert!(needs < text.len() as u64, "{copied}");
    fs::remove_file(fill).unwrap();
    let (status, _, said) = json(&home, &call, "file");
    assert_eq!(status, Some(0), "{said}");
    assert!(files(disk).is_empty(), "{said}");
}

/// Runs `args` with `--json`, as [`json`]: the document of a file, or of an error.
#[cfg(target_os = "linux")]
fn one_of(dir: &Path, args: &[&str]) -> (Option<i32>, Value, String) {
    let out = run(dir, &[args, &["--json"]].concat());
    let (status, doc) = (out.status.code(), document(&out));
    let form = if status == Some(0) { "file" } else { "error" };
    schema::check(form, &doc).unwrap_or_else(|e| panic!("{args:?}: {e}: {doc}"));
    (status, doc, stderr(&out))
}

/// A disk that fills under a map is a refusal that says what the graph's file keeps: whatever the
/// phase, the file is whole, and the same command goes on from there once there is room, to the
/// bytes of a map on a disk that had it. It fails when a phase that filled the disk leaves a part of
/// the map or of its scratch, or is told as an error of the system.
#[cfg(target_os = "linux")]
#[test]
fn a_map_goes_on_after_its_disk_was_full() {
    const TEST: &str = "disk::a_map_goes_on_after_its_disk_was_full";
    let Some(disk) = small_disk(env!("CARGO_TARGET_TMPDIR"), TEST) else {
        return;
    };
    let disk = disk.path();
    let edges: String = (0..600)
        .flat_map(|v| [1, 2, 5].map(|to| format!("{v} {}\\n", v / 20 * 20 + (v + to) % 20)))
        .collect();
    let home = graph_of("map", &edges);
    fs::copy(home.join("g.eg"), disk.join("g.eg")).unwrap();
    let call = ["map", "g.eg", "--threads", "2", "--memory", "1GB"];
    assert_eq!(json(&home, &call, "file").0, Some(0));
    // The phase that a disk with `free` bytes ends, and how many the graph's file has then; `None`
    // where the map is made.
    let ended = |free: u64| {
        let fill = leave(disk, free);
        let (status, doc, said) = one_of(disk, &call);
        fs::remove_file(fill).unwrap();
        if status == Some(0) {
            return None;
        }
        assert_eq!(
            (status, &doc["error"], &doc["when"]),
            (Some(4), &"InsufficientDisk".into(), &"checkpoint".into()),
            "{said}"
        );
        let kept = doc["kept"]["phases"].as_array().map_or(0, Vec::len);
        let last = said.trim_end().rsplit("\n\n").next().unwrap();
        let again = "in g.eg: once there is room, run the same command again.";
        assert_eq!(flat(last).ends_with(again), kept > 0, "{said}");
        assert_eq!(doc["ways_forward"].as_array().unwrap().len(), 1, "{said}");
        assert!(files(disk).into_keys().eq([disk.join("g.eg")]), "{said}");
        Some((doc["step"].as_str().unwrap().to_owned(), kept))
    };
    let same = || {
        let [whole, map] = [home.as_path(), disk].map(|dir| fs::read(dir.join("g.egmap")).unwrap());
        assert!(whole == map, "the maps differ");
    };
    let mut steps: Vec<_> = (0..).map_while(|n| ended(4096 + n * 4096)).collect();
    same();
    assert!(steps.is_sorted_by_key(|step| step.1), "{steps:?}");
    steps.dedup();
    let some = |step: &str, kept| (step.to_owned(), kept);
    let steps_of = ["communities", "hierarchy", "layout"];
    assert_eq!(steps, [0, 1, 2].map(|kept| some(steps_of[kept], kept)));
    // The last phase alone.
    fs::remove_file(disk.join("g.egmap")).unwrap();
    assert_eq!(ended(4096), Some(some("tiles", 3)));
    assert_eq!(ended(32 << 10), None);
    same();
}
