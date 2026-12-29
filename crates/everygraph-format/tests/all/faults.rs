// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Error paths of the container, swept: the same work is run once for
//! every operation `k` of a clean run, with operation `k` failing — a write or a length
//! change with `ENOSPC`, a read with `EIO` or a short read, a sync with `EIO` that leaves
//! the new bytes (ext4, XFS) or the old ones (btrfs).
//!
//! For each `k`: the work ends in a typed error, never in success (an error dropped on
//! the way is the bug class of Gunawi et al., FAST'08); the file, as the process sees it
//! and as a crash would leave it, reads as the last commit that returned or as the one
//! that failed, whole, with the length it had before unless the commit had begun its
//! header block; and a new writer can go on from it. A reader that fails returns
//! an error, or the true answer, or says that it fell back. Each test prints how many
//! distinct error paths it reached.
//!
//! Not run under Miri: each test runs the work hundreds of times.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use crate::support;

use std::collections::{BTreeMap, BTreeSet};

use everygraph_core::{ByteSink, ByteSource, Memory, MemorySource, ReadError};
use everygraph_format::container::{Container, ContainerError, Kind, Provenance, Writer, compact};
use everygraph_format::verify::{Depth, verify};
use everygraph_io::faults::{AfterFailedSync, FaultPlan, Faulty, Op};
use support::bytes;

type Mem = MemorySource<Vec<u8>>;
/// The sections of a commit, by name.
type State = BTreeMap<String, Vec<u8>>;

const PRIVATE: Kind = Kind::PRIVATE;

fn record() -> Provenance {
    Provenance {
        engine: "everygraph test".into(),
        operation: "ingest".into(),
        ..Provenance::default()
    }
}

fn state<S: ByteSource>(file: &Container<S>) -> State {
    file.entries()
        .iter()
        .filter(|e| e.kind != Kind::PROVENANCE)
        .map(|e| {
            let mut buf = vec![0; usize::try_from(e.len).unwrap()];
            file.section(&e.name).unwrap().read_at(0, &mut buf).unwrap();
            (e.name.to_string(), buf)
        })
        .collect()
}

/// The state `bytes` read as, `None` for a file that is not a container yet; and that
/// it is whole (a header block left torn by the failure is a note, not a problem).
fn reads_as(bytes: &[u8]) -> Option<State> {
    let source = MemorySource::new(bytes);
    let file = match Container::open(&source) {
        Ok(file) => file,
        Err(ContainerError::NotAContainer | ContainerError::NotCommitted) => return None,
        Err(e) => panic!("a file left by a failure does not open: {e}"),
    };
    let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
    assert!(
        report.problems.is_empty() && report.bytes_unread == 0,
        "{report:?}"
    );
    Some(state(&file))
}

type Failed = (&'static str, ContainerError);

/// Runs `steps` on `w`. After a failure the writer must refuse to go on (it is
/// poisoned): a further change or commit writes nothing and says so.
fn on<S: ByteSink>(
    w: &mut Writer<S>,
    steps: impl FnOnce(&mut Writer<S>) -> Result<(), Failed>,
) -> Result<(), Failed> {
    let outcome = steps(w);
    if outcome.is_err() {
        for refused in [w.remove("a").map(drop), w.commit().map(drop)] {
            assert!(
                matches!(refused, Err(ContainerError::Poisoned)),
                "a writer went on after a failure"
            );
        }
    }
    outcome
}

/// Two generations by two writers: create and commit, then update, remove, add and
/// commit. Each commit that returns pushes the state it made.
fn work(sink: &mut Faulty<Mem>, done: &mut Vec<State>) -> Result<(), Failed> {
    let mut w = Writer::create(&mut *sink).map_err(|e| ("create", e))?;
    on(&mut w, |w| {
        w.add_provenance("provenance/ingest", &record())
            .map_err(|e| ("add_provenance", e))?;
        w.add_section("a", PRIVATE, &bytes(1, 5000), Some("provenance/ingest"))
            .map_err(|e| ("add_section", e))?;
        let mut big = w
            .begin_section("b", PRIVATE, None)
            .map_err(|e| ("begin_section", e))?;
        for piece in 0..3 {
            big.write(&bytes(piece, 3000)).map_err(|e| ("write", e))?;
        }
        big.finish().map_err(|e| ("finish", e))?;
        w.commit().map(drop).map_err(|e| ("commit", e))
    })?;
    done.push(State::from([
        ("a".into(), bytes(1, 5000)),
        (
            "b".into(),
            [bytes(0, 3000), bytes(1, 3000), bytes(2, 3000)].concat(),
        ),
    ]));
    drop(w);
    let mut w = Writer::update(&mut *sink).map_err(|e| ("update", e))?;
    on(&mut w, |w| {
        w.remove("b").map_err(|e| ("remove", e))?;
        w.add_section("c", PRIVATE, &bytes(3, 100), None)
            .map_err(|e| ("add_section", e))?;
        w.commit().map(drop).map_err(|e| ("commit", e))
    })?;
    done.push(State::from([
        ("a".into(), bytes(1, 5000)),
        ("c".into(), bytes(3, 100)),
    ]));
    // A second commit of one writer: its failures leave the length of the first.
    on(&mut w, |w| {
        w.add_section("e", PRIVATE, &bytes(4, 9000), None)
            .map_err(|e| ("add_section", e))?;
        w.commit().map(drop).map_err(|e| ("commit", e))
    })?;
    done.push(State::from([
        ("a".into(), bytes(1, 5000)),
        ("c".into(), bytes(3, 100)),
        ("e".into(), bytes(4, 9000)),
    ]));
    Ok(())
}

/// What a commit in progress at a failure would have made.
fn next_state(done: &[State]) -> State {
    let mut all = Vec::new();
    work(&mut Faulty::new(Mem::default(), FaultPlan::NONE), &mut all).unwrap();
    all[done.len()].clone()
}

#[expect(
    clippy::print_stderr,
    clippy::disallowed_macros,
    reason = "the count of error paths is the test's report"
)]
fn report(name: &str, sweeps: usize, paths: &BTreeSet<String>) {
    eprintln!(
        "{name}: {sweeps} runs, {} distinct error paths: {paths:?}",
        paths.len()
    );
}

#[test]
fn every_failing_write_sync_or_read_of_a_writer_is_reported_and_leaves_a_whole_file() {
    let mut clean = Faulty::new(Mem::default(), FaultPlan::NONE);
    work(&mut clean, &mut Vec::new()).unwrap();
    let ops = clean.ops();
    let mut paths = BTreeSet::new();
    for after_failed_sync in [AfterFailedSync::KeepNew, AfterFailedSync::Revert] {
        // Failures one after the other inside one commit: the write of its table of
        // contents, the length, the sync, the write of the header block, the sync.
        let mut step_of_commit = 0;
        for k in 0..ops {
            let plan = FaultPlan {
                after_failed_sync,
                ..FaultPlan::at(k)
            };
            let mut sink = Faulty::new(Mem::default(), plan);
            let mut done = Vec::new();
            let outcome = work(&mut sink, &mut done);
            let op = sink.failed().expect("operation k was reached");
            let Err((call, error)) = outcome else {
                // Opening reads each header block again after a failed read of both
                // (spec § 7), so one failed read may be absorbed; nothing else may.
                assert_eq!(op, Op::Read, "operation {k} failed and the work succeeded");
                let file = sink.into_inner().into_inner();
                assert_eq!(reads_as(&file), done.last().cloned(), "k = {k}");
                paths.insert("Read absorbed".to_owned());
                continue;
            };
            assert!(
                matches!(error, ContainerError::Write(_) | ContainerError::Read(_)),
                "k = {k}: {call} returned {error}"
            );
            step_of_commit = if call == "commit" {
                step_of_commit + 1
            } else {
                0
            };
            // What was not committed is cut off, in one operation; never once the header
            // block may be on the disk, and there is nothing to cut before the writer is.
            let cut = !["create", "update"].contains(&call) && step_of_commit < 4;
            assert_eq!(
                sink.ops(),
                k + 1 + u64::from(cut),
                "k = {k}: operations after the failure of {call}"
            );
            if cut {
                let before = Container::open(sink.inner()).map_or(8192, |f| f.committed_len());
                assert_eq!(sink.len(), before, "k = {k}: the length of before");
            }
            paths.insert(format!("{op:?} in {call}"));
            let last = done.last().cloned();
            let allowed = [last.clone(), Some(next_state(&done))];
            let durable = reads_as(sink.durable());
            assert!(
                allowed.contains(&durable),
                "k = {k}: a crash now leaves {durable:?}"
            );
            let seen = reads_as(sink.inner().as_slice().unwrap());
            match (after_failed_sync, op) {
                // A sync that failed and reverted leaves exactly the last commit.
                (AfterFailedSync::Revert, Op::Sync) => assert_eq!(seen, last, "k = {k}"),
                _ => assert!(
                    allowed.contains(&seen),
                    "k = {k}: the file reads as {seen:?}"
                ),
            }
            // A new writer goes on from what the process sees, on the same sink: after a
            // failed sync the pages it did not write never become durable, and the new
            // commit must not rely on them (spec § 8, "A failed write or sync").
            let mut w = match seen {
                None => Writer::create(&mut sink).unwrap(),
                Some(_) => Writer::update(&mut sink).unwrap(),
            };
            w.add_section("d", PRIVATE, b"after", None).unwrap();
            w.commit().unwrap();
            drop(w);
            let mut expected = seen.unwrap_or_default();
            expected.insert("d".into(), b"after".to_vec());
            assert_eq!(
                reads_as(sink.inner().as_slice().unwrap()),
                Some(expected.clone()),
                "k = {k}"
            );
            assert_eq!(
                reads_as(sink.durable()),
                Some(expected),
                "k = {k}: after a crash"
            );
        }
    }
    report("writer", 2 * usize::try_from(ops).unwrap(), &paths);
    assert!(
        paths.contains("Sync in commit"),
        "a failed sync was never reached"
    );
}

/// The committed file of [`work`].
fn finished() -> Vec<u8> {
    let mut sink = Faulty::new(Mem::default(), FaultPlan::NONE);
    work(&mut sink, &mut Vec::new()).unwrap();
    sink.into_inner().into_inner()
}

#[test]
fn a_compaction_that_fails_leaves_no_file_or_the_whole_copy() {
    let original = finished();
    let from = Container::open(MemorySource::new(original.as_slice())).unwrap();
    let mut clean = Faulty::new(Mem::default(), FaultPlan::NONE);
    compact(&from, &mut clean, |_| true).unwrap();
    let ops = clean.ops();
    let mut paths = BTreeSet::new();
    for k in 0..ops {
        let mut sink = Faulty::new(Mem::default(), FaultPlan::at(k));
        let Err(error) = compact(&from, &mut sink, |_| true) else {
            panic!("operation {k} failed and compact succeeded");
        };
        assert!(
            matches!(error, ContainerError::Write(_)),
            "k = {k}: {error}"
        );
        paths.insert(format!("{:?}", sink.failed().unwrap()));
        let copy = reads_as(&sink.into_inner().into_inner());
        assert!(
            copy.is_none() || copy == Some(state(&from)),
            "k = {k}: {copy:?}"
        );
    }
    report("compact", usize::try_from(ops).unwrap(), &paths);
}

/// A device that acknowledges a sync and loses a write before it (Zheng et al., FAST'13)
/// is swept over every write of [`work`]. The promise is "never a silent mix": the file
/// as a crash leaves it reads as one whole commit, or a reader reports the damage
/// (opening refuses or falls back, or a deep `verify` finds a problem or a lost
/// generation). One loss is not detected: a lost header block write of the last commit,
/// after the sync that acknowledged it, leaves the previous commit whole, and the file
/// reads as that commit (spec § 8, "A lost write").
#[test]
fn a_write_lost_after_its_sync_is_reported_or_leaves_one_whole_commit() {
    let mut states = Vec::new();
    let mut clean = Faulty::new(Mem::default(), FaultPlan::NONE);
    work(&mut clean, &mut states).unwrap();
    let ops = clean.ops();
    let last = clean.into_inner().into_inner();
    let mut paths = BTreeSet::new();
    for k in 0..ops {
        let plan = FaultPlan {
            lost_write: Some(k),
            ..FaultPlan::NONE
        };
        let mut sink = Faulty::new(Mem::default(), plan);
        work(&mut sink, &mut Vec::new()).expect("a lost write is not seen by the writer");
        let durable = sink.durable();
        if durable == last {
            paths.insert("no change".to_owned());
            continue;
        }
        let source = MemorySource::new(durable);
        let file = match Container::open(&source) {
            Ok(file) => file,
            Err(e) => {
                paths.insert(format!("open refused: {e}"));
                continue;
            }
        };
        let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
        if file.recovered_from().is_some() || report.lost_generation.is_some() {
            paths.insert("open fell back".to_owned());
            continue;
        }
        if !report.is_intact() {
            paths.insert("verify found damage".to_owned());
            continue;
        }
        let seen = state(&file);
        assert!(states.contains(&seen), "k = {k}: a silent mix {seen:?}");
        if Some(&seen) == states.last() {
            paths.insert("lost in bytes the last commit does not use".to_owned());
            continue;
        }
        let header_only = durable.len() == last.len() && durable[8192..] == last[8192..];
        assert!(
            header_only,
            "k = {k}: the file reads as an older commit, silently"
        );
        paths.insert("header lost: older commit, silently".to_owned());
    }
    report("lost write", usize::try_from(ops).unwrap(), &paths);
    assert!(paths.contains("header lost: older commit, silently"));
    assert!(paths.contains("verify found damage"));
}

/// What a reader found in [`finished`].
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    generation: u64,
    sections: State,
    /// The container opened an older commit, and said so.
    fell_back: bool,
    /// What a deep `verify` found: a newer commit it could not read, and problems.
    lost: Option<u64>,
    problems: Vec<String>,
}

/// Everything a reader can be asked about [`finished`]: each section, a provenance
/// record, and a deep `verify`.
fn read(source: &Faulty<Mem>) -> Result<Answer, String> {
    let file = Container::open(source).map_err(|e| format!("open: {e}"))?;
    let mut sections = State::new();
    for e in file.entries().iter().filter(|e| e.kind != Kind::PROVENANCE) {
        let mut buf = vec![0; usize::try_from(e.len).unwrap()];
        file.section(&e.name)
            .map_err(|e| format!("values: {e}"))?
            .read_at(0, &mut buf)
            .map_err(|e| format!("section: {e}"))?;
        sections.insert(e.name.to_string(), buf);
    }
    file.provenance("a")
        .map_err(|e| format!("provenance: {e}"))?;
    let report = verify(source, Depth::Deep, &Memory::unlimited())
        .map_err(|e: ReadError| format!("verify: {e}"))?;
    Ok(Answer {
        generation: file.generation(),
        sections,
        fell_back: file.recovered_from().is_some() || file.unreadable_block().is_some(),
        lost: report.lost_generation,
        problems: report.problems.into_iter().map(|p| p.what).collect(),
    })
}

#[test]
fn a_failing_read_is_an_error_a_reported_fall_back_or_the_true_answer() {
    let file = finished();
    let clean = Faulty::new(Mem::new(file.clone()), FaultPlan::NONE);
    let truth = read(&clean).unwrap();
    assert!(!truth.fell_back && truth.lost.is_none() && truth.problems.is_empty());
    let mut states = Vec::new();
    work(
        &mut Faulty::new(Mem::default(), FaultPlan::NONE),
        &mut states,
    )
    .unwrap();
    // The commit before the last, and its generation.
    let before_last = states.len() - 1;
    let older = &states[before_last - 1];
    let ops = clean.ops();
    let mut paths = BTreeSet::new();
    for short_read in [false, true] {
        for k in 0..ops {
            let plan = FaultPlan {
                short_read,
                ..FaultPlan::at(k)
            };
            let path = match read(&Faulty::new(Mem::new(file.clone()), plan)) {
                Err(e) => e.split(':').next().unwrap().to_owned(),
                Ok(answer) if answer.fell_back => {
                    assert_eq!(answer.generation, before_last as u64, "k = {k}");
                    assert_eq!(&answer.sections, older, "k = {k}");
                    "open fell back".to_owned()
                }
                Ok(answer) if answer.lost.is_some() || !answer.problems.is_empty() => {
                    assert!(
                        answer.problems.iter().all(|p| p.contains("cannot be read")),
                        "k = {k}: {:?}",
                        answer.problems
                    );
                    "verify fell back".to_owned()
                }
                Ok(answer) => {
                    assert_eq!(
                        answer, truth,
                        "k = {k}: a read failed and the answer changed"
                    );
                    "absorbed".to_owned()
                }
            };
            paths.insert(path);
        }
    }
    report("reader", 2 * usize::try_from(ops).unwrap(), &paths);
}
