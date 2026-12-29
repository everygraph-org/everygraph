// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph verify` as a user runs it: the binary, its streams and its exit statuses
//! (`docs/api-sketch.md` § 5, `docs/ux-contract.md` § 6.4). Output is piped here, so it
//! is in the ASCII rendering.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Output;

use everygraph_community::map::{self, MapOptions};
use everygraph_core::{Budget, ByteSink, ByteSource, Memory, MemorySource, ReadError, WriteError};
use everygraph_format::adjacency::encode;
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_ingest::ids::{
    Batches, BuildOptions, DictionaryError, IdColumnType, KeySource, Keys, MemoryScratch,
    build_dictionary,
};
use everygraph_io::FileSink;
use everygraph_kernels::edge_map::{Raw, Settings};
use everygraph_map::layout;
use serde_json::json;

use crate::support::{self, schema, stderr, stdout};

/// Runs the command on `args`, which name their files by whole paths.
fn everygraph(args: &[&str]) -> Output {
    support::run(Path::new(env!("CARGO_TARGET_TMPDIR")), args)
}

/// The keys `"k0"`, `"k1"`, …: the identifier column of a test graph.
struct Names(usize);

impl KeySource for Names {
    fn column(&self) -> IdColumnType {
        IdColumnType::Utf8
    }

    fn chunks(&self) -> usize {
        1
    }

    fn read_chunk(&self, _: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        for i in 0..self.0 {
            let key = format!("k{i}");
            let key = Keys::Bytes {
                bytes: key.as_bytes(),
                first: 0,
                ends: &[key.len()],
            };
            f(i as u64, &[key])?;
        }
        Ok(())
    }
}

/// A graph file: the undirected path 0–1–2–3, and a dictionary of `keys` keys.
fn graph_file(dir: &Path, keys: usize) -> PathBuf {
    let e = encode(&[0, 1, 3, 5, 6], &[1, 0, 2, 1, 3, 2]).unwrap();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let record = Provenance {
        engine: "everygraph test".into(),
        operation: "ingest".into(),
        parameters: [
            ("directed", "false"),
            ("self_loops", "drop"),
            ("counts.edges", "3"),
            ("counts.pairs", "3"),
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
    identity::seal(
        &mut w,
        "provenance/ingest",
        record,
        false,
        &Memory::unlimited(),
    )
    .unwrap();
    let budget = Budget::unlimited();
    let built = build_dictionary(
        &Names(keys),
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
    let path = dir.join(format!("graph-{keys}.eg"));
    std::fs::write(&path, w.into_sink().into_inner()).unwrap();
    path
}

/// The words of `text`, whose lines are broken by the length of a path.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Only a check that read every byte says that the file is intact, in its text and in its
/// document; the quick one says what it read and what it did not.
#[test]
fn an_intact_file_passes_each_check_with_its_report_on_standard_output() {
    let dir = support::dir("verify", "intact");
    let path = graph_file(&dir, 4);
    let file = path.to_str().unwrap();
    let bytes: u64 = {
        let file = Container::open(MemorySource::new(std::fs::read(&path).unwrap())).unwrap();
        file.entries().iter().map(|e| e.len).sum()
    };
    for args in [vec!["verify", file], vec!["verify", file, "--deep"]] {
        let o = everygraph(&args);
        assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
        assert!(
            words(&stdout(&o)).starts_with(&format!("ok {file} is intact. ")),
            "{}",
            stdout(&o)
        );
        assert!(o.stderr.is_empty());
    }
    let o = everygraph(&["verify", file, "--quick"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    let text = words(&stdout(&o));
    let right = "ok The header and the table of contents of";
    let unread = format!("{file} are right. Its data was not read.");
    assert!(
        text.starts_with(right) && text.contains(&unread) && !text.contains("intact."),
        "{text}"
    );
    for (depth, options) in [
        ("quick", &["--quick"][..]),
        ("bytes", &[]),
        ("deep", &["--deep"]),
    ] {
        let o = everygraph(&[&["verify", "--json", file], options].concat());
        assert_eq!(o.status.code(), Some(0));
        let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        let whole = depth != "quick";
        let all = doc["sections"].as_u64().unwrap();
        let read = doc["bytes_read"].as_u64().unwrap();
        assert_eq!(
            doc,
            json!({
                "schema": 1,
                "verify": file,
                "depth": depth,
                "intact": whole.then_some(true),
                "generation": 1,
                "lost_generation": null,
                "sections": all,
                "sections_read": if whole { all } else { 1 },
                "bytes_read": read,
                "bytes_unread": bytes - read,
                "reclaimable_bytes": 0,
                "problems": [],
                "notes": [],
                "unchecked": [],
            })
        );
        assert_eq!(read == bytes, whole, "{doc}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn damage_exits_with_status_5_and_names_the_section() {
    let dir = support::dir("verify", "damaged");
    let path = graph_file(&dir, 4);
    let mut bytes = std::fs::read(&path).unwrap();
    let lists = {
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        file.get("adjacency.out.data").unwrap().offset
    };
    bytes[usize::try_from(lists).unwrap() + 1] ^= 0x10;
    std::fs::write(&path, &bytes).unwrap();
    let o = everygraph(&["verify", "--quick", path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(!stdout(&o).contains("intact."), "{}", stdout(&o));
    let o = everygraph(&["verify", path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(5));
    let text = stdout(&o);
    assert!(text.contains("is damaged: 1 problem.\n"), "{text}");
    assert!(
        text.contains("  adjacency.out.data: its bytes are not those that were written\n"),
        "{text}"
    );
    assert!(text.ends_with("\nNothing was changed.\n"), "{text}");
    let o = everygraph(&["verify", "--json", path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(5));
    assert!(
        stdout(&o).contains(
            r#""problems":[{"section":"adjacency.out.data","problem":"its bytes are not those that were written"}]"#
        ),
        "{}",
        stdout(&o)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_deep_check_compares_the_dictionary_with_the_graph() {
    let dir = support::dir("verify", "dictionary");
    let path = graph_file(&dir, 3);
    let file = path.to_str().unwrap();
    assert_eq!(everygraph(&["verify", file]).status.code(), Some(0));
    let o = everygraph(&["verify", file, "--deep"]);
    assert_eq!(o.status.code(), Some(5));
    assert!(
        stdout(&o).contains("ids.header: the dictionary has 3 keys, but adjacency.out has 4 nodes"),
        "{}",
        stdout(&o)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_that_cannot_be_read_is_an_io_error_with_status_1() {
    let o = everygraph(&["verify", "/nonexistent/graph.eg"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
    assert!(
        stderr(&o).starts_with("error: Cannot read /nonexistent/graph.eg: "),
        "{}",
        stderr(&o)
    );
    let o = everygraph(&["verify", "--json", "/nonexistent/graph.eg"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).starts_with(r#"{"schema":1,"error":"IoError","#));
    assert!(stdout(&o).contains(r#""path":"/nonexistent/graph.eg""#));
}

#[test]
fn what_is_not_a_graph_file_says_so_and_a_directory_cannot_be_read() {
    let dir = support::dir("verify", "other");
    let csv = dir.join("-edges.csv");
    std::fs::write(&csv, "source,target\n1,2\n").unwrap();
    // `--` ends the options: a file may start with `-`.
    let o = everygraph(&["verify", "--", csv.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(5));
    assert!(
        words(&stdout(&o)).starts_with(&words(&format!(
            "error: {} is not a graph file.",
            csv.display()
        ))),
        "{}",
        stdout(&o)
    );
    assert!(!words(&stdout(&o)).contains("restore a copy"));
    let o = everygraph(&["verify", dir.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        words(&stderr(&o)).contains("it is a directory."),
        "{}",
        stderr(&o)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// A file whose newest commit is lost, or may be, is intact at no depth: the headline says what
/// was lost and what is whole, nothing tells to compact the file, which would remove what is left
/// of the commit, and the status is 5. `info` says the same, and `compact` refuses the file and
/// writes nothing, until it is asked to go on. The commit is lost by a bit of its table of
/// contents, by a bit of what its header block says of that table, by zeros in the place of that
/// block, by a cut of the file, or by two of these.
#[test]
fn a_file_that_lost_its_newest_commit_is_not_intact_and_is_not_made_smaller() {
    let dir = support::dir("verify", "lost");
    let path = graph_file(&dir, 4);
    let first = std::fs::read(&path).unwrap();
    let mut w = Writer::update(MemorySource::new(first.clone())).unwrap();
    w.add_section("results/x", Kind::PRIVATE, b"a result", None)
        .unwrap();
    w.commit().unwrap();
    let whole = w.into_sink().into_inner();
    let flipped = |at: usize| {
        let mut bytes = whole.clone();
        bytes[at] ^= 1;
        bytes
    };
    let file = path.to_str().unwrap();
    // The newest table of contents is the last block, and block 1 points to it from byte 48 on.
    let mut cases = vec![
        (flipped(whole.len() - 4096 + 40), Some(2)),
        (whole[..first.len()].to_vec(), Some(2)),
    ];
    cases.extend([0, 50, 56, 95].map(|at| (flipped(4096 + at), Some(2))));
    let mut empty = whole.clone();
    empty[4096..8192].fill(0);
    cases.push((empty, Some(2)));
    let mut torn = flipped(4096 + 50);
    torn.truncate(first.len());
    cases.push((torn, None));
    for (bytes, lost) in cases {
        std::fs::write(&path, &bytes).unwrap();
        for (depth, options) in [
            ("quick", &["--quick"][..]),
            ("bytes", &[]),
            ("deep", &["--deep"]),
        ] {
            let o = everygraph(&[&["verify", file], options].concat());
            let text = words(&stdout(&o));
            assert_eq!(o.status.code(), Some(5), "{text}");
            assert!(o.stderr.is_empty(), "{}", stderr(&o));
            let lost_one = match lost {
                Some(lost) => format!("has lost its newest commit, generation {lost}"),
                None => "may have lost its newest commit".to_owned(),
            };
            let left = match depth {
                "quick" => "it reads as generation 1.",
                _ => "generation 1 is whole.",
            };
            let headline = format!("error: {file} {lost_one}: {left} ");
            assert!(text.starts_with(&headline), "{text}");
            assert!(
                !text.contains("intact") && !text.contains("compact"),
                "{text}"
            );
            let o = everygraph(&[&["verify", "--json", file], options].concat());
            assert_eq!(o.status.code(), Some(5));
            let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
            assert_eq!(doc["intact"], false, "{doc}");
            assert_eq!(doc["generation"], 1, "{doc}");
            assert_eq!(doc["lost_generation"], json!(lost), "{doc}");
            assert_eq!(doc["problems"], json!([]), "{doc}");
            assert_eq!(doc["notes"].as_array().unwrap().len(), 1, "{doc}");
        }
        let lost_one = match lost {
            Some(lost) => format!("has lost its newest commit, generation {lost}"),
            None => "may have lost its newest commit".to_owned(),
        };
        let o = everygraph(&["info", file]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let text = stdout(&o);
        assert!(
            words(&text).contains(&format!(" lost it {lost_one}: "))
                && text.ends_with(&format!("\n  next: everygraph verify {file}\n"))
                && !text.contains("reclaimable")
                && !text.contains("compact"),
            "{text}"
        );
        let o = everygraph(&["info", "--json", file]);
        let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        schema::check("info", &doc).unwrap();
        assert_eq!(doc["lost_generation"], json!(lost), "{doc}");
        assert_eq!(doc["notes"].as_array().unwrap().len(), 1, "{doc}");

        let copy = dir.join("copy.eg");
        let copy = copy.to_str().unwrap();
        for options in [&[][..], &["--out", copy], &["--drop-results"]] {
            let o = everygraph(&[&["compact", file, "--json"], options].concat());
            assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
            let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
            schema::check("error", &doc).unwrap();
            assert_eq!(
                (&doc["error"], &doc["path"]),
                (&json!("CorruptFile"), &json!(file))
            );
            assert!(words(&stderr(&o)).contains(&lost_one), "{}", stderr(&o));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        }
        let o = everygraph(&["compact", file, "--drop-lost"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(everygraph(&["verify", file]).status.code(), Some(0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A file that calls `between` in the first sync of a commit: when the table of contents is
/// written, and the header block that points to it is not.
struct Paused<F> {
    file: FileSink,
    between: Option<F>,
}

impl<F> ByteSource for Paused<F> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.file.read_at(offset, buf)
    }
}

impl<F: FnOnce()> ByteSink for Paused<F> {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.file.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.file.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.file.sync()?;
        if let Some(between) = self.between.take() {
            between();
        }
        Ok(())
    }
}

/// While another process keeps a result in the file, between the two syncs of its commit, no
/// command says that a commit is lost or that a copy is to be put back: `verify` says what is
/// whole and what is not known, `info` shows the graph, and `compact --out` makes the copy. In
/// place, `compact` is refused as beside any writer. After the commit the file is intact.
///
/// It fails when the lock of the writer is not asked for.
#[test]
fn a_commit_that_another_process_is_making_is_not_a_lost_one() {
    let dir = support::dir("verify", "commit");
    let path = graph_file(&dir, 4);
    let file = path.to_str().unwrap();
    let doubt = "the newest commit (another program may be writing to the file)";
    let copy = dir.join("copy.eg");
    let between = || {
        for (options, headline) in [
            (&[][..], format!("ok Generation 1 of {file} is whole. ")),
            (
                &["--quick"],
                format!("ok The header and the table of contents of {file} are right. "),
            ),
        ] {
            let o = everygraph(&[&["verify", file], options].concat());
            let text = words(&stdout(&o));
            assert_eq!(o.status.code(), Some(0), "{text}");
            assert!(text.starts_with(&headline), "{text}");
            assert!(text.contains(&format!(" unchecked {doubt}")), "{text}");
            assert!(
                !text.contains("lost") && !text.contains("compact"),
                "{text}"
            );
        }
        let doc = support::document(&everygraph(&["verify", "--json", file]));
        schema::check("verify", &doc).unwrap();
        assert_eq!(doc["intact"], json!(null), "{doc}");
        assert_eq!(doc["lost_generation"], json!(null), "{doc}");
        assert_eq!(doc["notes"], json!([]), "{doc}");
        assert_eq!(doc["unchecked"], json!([doubt]), "{doc}");

        let o = everygraph(&["info", file]);
        let text = words(&stdout(&o));
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(text.contains(&format!(" unchecked {doubt}")), "{text}");
        assert!(!text.contains("lost") && !text.contains("next:"), "{text}");
        let doc = support::document(&everygraph(&["info", "--json", file]));
        assert_eq!(doc["lost_generation"], json!(null), "{doc}");
        assert_eq!(doc["notes"], json!([]), "{doc}");

        let o = everygraph(&["compact", file]);
        assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
        assert!(
            words(&stderr(&o)).contains("Another program is writing"),
            "{}",
            stderr(&o)
        );
        let o = everygraph(&["compact", file, "--out", copy.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(
            words(&stderr(&o)).contains("without what another program may be writing"),
            "{}",
            stderr(&o)
        );
    };
    let sink = Paused {
        file: FileSink::open(&path).unwrap(),
        between: Some(between),
    };
    let mut w = Writer::update(sink).unwrap();
    w.add_section("results/x", Kind::PRIVATE, b"a result", None)
        .unwrap();
    w.commit().unwrap();
    assert!(w.sink().between.is_none(), "the commands ran");
    drop(w);
    for (path, generation) in [(&path, 2), (&copy, 1)] {
        let o = everygraph(&["verify", "--json", path.to_str().unwrap()]);
        let doc = support::document(&o);
        assert_eq!(doc["intact"], json!(true), "{doc}");
        assert_eq!(doc["generation"], json!(generation), "{doc}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A section name is any UTF-8: its control characters are shown escaped, never sent
/// to the terminal.
#[test]
fn control_characters_in_names_are_escaped() {
    let dir = support::dir("verify", "escape");
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    w.add_section("x\u{1b}[2J", Kind::PRIVATE, b"bytes", None)
        .unwrap();
    w.commit().unwrap();
    let mut bytes = w.into_sink().into_inner();
    bytes[8192] ^= 1;
    let path = dir.join("graph.eg");
    std::fs::write(&path, &bytes).unwrap();
    let o = everygraph(&["verify", path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(5));
    assert!(
        stdout(&o).contains("  x\\u{1b}[2J: its bytes are not those that were written\n"),
        "{}",
        stdout(&o)
    );
    assert!(!o.stdout.contains(&0x1b));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn usage_errors_exit_with_status_2_and_help_is_a_result() {
    for args in [
        &[][..],
        &["verify"],
        &["verify", "a.eg", "b.eg"],
        &["verify", "--deeep", "a.eg"],
        &["verify", "--quick", "--deep", "a.eg"],
        &["vrify"],
    ] {
        let o = everygraph(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(o.stdout.is_empty(), "{args:?}");
    }
    let o = everygraph(&["verify", "--deeep", "a.eg"]);
    assert!(
        stderr(&o).starts_with("error: Unknown option --deeep: did you mean --deep?\n"),
        "{}",
        stderr(&o)
    );
    let o = everygraph(&["verify", "--json", "--deeep"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stdout(&o)
            .starts_with(r#"{"schema":1,"error":"UsageError","message":"Unknown option --deeep: did you mean --deep?""#)
    );
    for args in [&["--help"][..], &["verify", "--help"]] {
        let o = everygraph(args);
        assert_eq!(o.status.code(), Some(0));
        assert!(stdout(&o).contains("verify FILE"));
        assert!(stdout(&o).lines().all(|l| l.chars().count() <= 80));
        assert!(
            stdout(&o).is_ascii(),
            "piped output is ASCII (ux-contract S-9)"
        );
    }
    let o = everygraph(&["--version"]);
    assert_eq!(
        stdout(&o),
        format!("everygraph {}\n", env!("CARGO_PKG_VERSION"))
    );
}

/// `EVERYGRAPH_MEMORY` above the machine's memory is refused as `info` refuses it, by
/// every command (P-16): a usage error, status 2, before the file is read, that names
/// the variable, and whose ways change it. The probe is on Linux.
#[test]
#[cfg(target_os = "linux")]
fn a_budget_above_the_machine_is_a_usage_error() {
    let dir = support::dir("verify", "too-much");
    let path = graph_file(&dir, 4);
    let file = path.to_str().unwrap();
    for command in [
        vec!["verify", file],
        vec!["info", file],
        vec!["explain", "pagerank", file],
        vec!["run", "pagerank", file],
    ] {
        let args = [&command[..], &["--json"]].concat();
        let o = support::run_with(&dir, &args, &[("EVERYGRAPH_MEMORY", "900TB")]);
        assert_eq!(
            o.status.code(),
            Some(2),
            "{command:?}: {}{}",
            stdout(&o),
            stderr(&o)
        );
        assert!(
            stdout(&o).starts_with(r#"{"schema":1,"error":"UsageError""#),
            "{command:?}: {}",
            stdout(&o)
        );
        let text = stderr(&o);
        assert!(
            text.contains("EVERYGRAPH_MEMORY=900TB asks for 900 TB")
                && text.contains("\n    leave out EVERYGRAPH_MEMORY  the default: ")
                && !text.contains("--memory"),
            "{command:?}: {text}"
        );
    }
    let o = support::run_with(&dir, &["verify", file], &[("EVERYGRAPH_MEMORY", "1GB")]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The path graph with a hierarchy of one level written by hand: {0, 1} and {2, 3},
/// each with one internal edge and one edge between them; `volume` as given.
fn with_communities(dir: &Path, volume: [u64; 2]) -> PathBuf {
    let path = graph_file(dir, 4);
    let mut w = Writer::update(MemorySource::new(std::fs::read(&path).unwrap())).unwrap();
    let key =
        everygraph_community::hierarchy::key(w.graph_identity().unwrap(), &Default::default())
            .unwrap();
    w.add_result(&key, &Provenance::default(), &[1_u64, 4])
        .unwrap();
    w.add_result_part(&key, "membership", [0_u32, 0, 1, 1])
        .unwrap();
    w.add_result_part(&key, "1/nodes", [2_u32, 2]).unwrap();
    w.add_result_part(&key, "1/internal", [1_u64, 1]).unwrap();
    w.add_result_part(&key, "1/volume", volume).unwrap();
    let q = encode(&[0, 2, 4], &[0, 1, 0, 1]).unwrap();
    for (part, kind, bytes) in [
        ("1/quotient.data", Kind::RESULT_ADJACENCY_DATA, &q.data[..]),
        (
            "1/quotient.index",
            Kind::RESULT_ADJACENCY_INDEX,
            q.index.as_bytes(),
        ),
    ] {
        let mut s = w.begin_result_part(&key, part, kind).unwrap();
        s.write(bytes).unwrap();
        s.finish().unwrap();
    }
    w.commit().unwrap();
    std::fs::write(&path, w.into_sink().into_inner()).unwrap();
    path
}

#[test]
fn the_deep_check_checks_a_stored_hierarchy() {
    let dir = support::dir("verify", "communities");
    let path = with_communities(&dir, [3, 3]);
    let o = everygraph(&["verify", path.to_str().unwrap(), "--deep"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let path = with_communities(&dir, [3, 4]);
    let o = everygraph(&["verify", path.to_str().unwrap(), "--deep", "--json"]);
    assert_eq!(o.status.code(), Some(5));
    assert!(
        stdout(&o).contains(r#""problem":"level 1: its quotient graph does not hold its table""#),
        "{}",
        stdout(&o)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// The path graph of four nodes with its map tree, a root with one leaf, and a layout of
/// it written by hand: four equal discs at `places`.
fn with_layout(dir: &Path, places: [f32; 8]) -> PathBuf {
    let path = graph_file(dir, 4);
    let mut w = Writer::update(MemorySource::new(std::fs::read(&path).unwrap())).unwrap();
    let (offsets, targets) = ([0, 1, 3, 5, 6], [1, 0, 2, 1, 3, 2]);
    let graph = Raw::new(&offsets, &targets).unwrap();
    let (memory, options) = (Memory::unlimited(), MapOptions::default());
    let settings = Settings::default();
    let tree = map::build(&graph, &memory, settings, &[0; 4], &options).unwrap();
    assert_eq!(tree.parent.len(), 2);
    let about = Provenance::default();
    let of = map::key(w.graph_identity().unwrap(), &options).unwrap();
    map::store(&mut w, &of, &about, &graph, &memory, settings, &tree).unwrap();
    let key = layout::key(of.graph(), &of).unwrap();
    w.add_result(&key, &about, &[2_u64, 4]).unwrap();
    w.add_result_part(&key, "discs", [0.0_f32, 0.0, 1.0, 0.0, 0.0, 0.5])
        .unwrap();
    w.add_result_part(&key, "radius", [0.0_f32, 0.25]).unwrap();
    w.add_result_part(&key, "places", places).unwrap();
    w.commit().unwrap();
    std::fs::write(&path, w.into_sink().into_inner()).unwrap();
    path
}

#[test]
fn the_deep_check_checks_a_stored_layout() {
    let dir = support::dir("verify", "layout");
    let path = with_layout(&dir, [0.5, 0.0, 0.0, 0.5, -0.5, 0.0, 0.0, -0.5]);
    let o = everygraph(&["verify", path.to_str().unwrap(), "--deep"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(!stdout(&o).contains("results/layout"), "{}", stdout(&o));
    // The second node is over the first.
    let path = with_layout(&dir, [0.5, 0.0, 0.5, 0.1, -0.5, 0.0, 0.0, -0.5]);
    let o = everygraph(&["verify", path.to_str().unwrap(), "--deep"]);
    assert_eq!(o.status.code(), Some(5), "{}", stdout(&o));
    assert!(stdout(&o).contains("results/layout/"), "{}", stdout(&o));
    assert!(stdout(&o).contains("overlap"), "{}", stdout(&o));
    std::fs::remove_dir_all(dir).unwrap();
}
