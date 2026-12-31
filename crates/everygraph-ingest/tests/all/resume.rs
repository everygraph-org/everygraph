// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A job that stops and continues (`docs/ux-contract.md` § 5, and the tests of § 8 for
//! it): a stop at each phase, then the same job under another thread count and a
//! smaller budget, gives the bytes of an uninterrupted build, on every graph of the
//! oracle's CI corpus; the fingerprint (R-4); each row of the checks of R-7; the warning
//! about other scratch (R-10); and what is left after a success, a failure or a stop
//! (C-3, C-8, C-9, R-9).

#![cfg(all(feature = "native", not(miri)))]
#![forbid(unsafe_code)]

use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_format::container::{Input, Provenance};
use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::{
    self, BuildError, BuildOptions, BuildPhase, Cut, Duplicates, GraphOptions, MappedRows,
    Progress, Report, Resources, SelfLoops,
};
use everygraph_ingest::native::{
    self, Disk, Job, JobError, Output, Restart, Spec, Store, WriteError, others,
};
use everygraph_ingest::text::{TextOptions, TextReader};
use everygraph_io::FileSource;
use everygraph_oracle::corpus::{Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::scratch::Dir;

use crate::support;

use support::stores::{InMemory, Quick, Unsynced};
use support::{names, text_of};

/// A fresh directory for one test, removed on drop.
fn dir(name: &str) -> Dir {
    Dir::new(env!("CARGO_TARGET_TMPDIR"), &format!("resume-{name}"))
}

/// The job of building `text` with `graph` into `out`.
fn spec(text: &[u8], graph: GraphOptions, out: &Path, budget: u64, threads: usize) -> Spec {
    let reader = TextReader::open_within(
        MemorySource::new(text),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    Spec {
        operation: "ingest",
        input: Input {
            name: "edges".into(),
            bytes: u64::try_from(text.len()).unwrap(),
            algorithm: "xxh3-128".into(),
            digest: xxhash_rust::xxh3::xxh3_128(text).to_le_bytes().to_vec(),
            ..Input::default()
        },
        output: out.display().to_string(),
        parameters: build::parameters(&graph, reader.layout()),
        budget_bytes: budget,
        threads,
        ..Spec::default()
    }
}

/// Stops the build once phase `at` has begun: at its first check.
struct StopAt {
    at: Option<BuildPhase>,
    asked: AtomicBool,
}

impl StopAt {
    fn new(at: Option<BuildPhase>) -> Self {
        Self {
            asked: AtomicBool::new(at == Some(BuildPhase::Reading)),
            at,
        }
    }
}

impl Progress for StopAt {
    fn end(&self, phase: BuildPhase, _: u64) {
        let next = match phase {
            BuildPhase::Reading => BuildPhase::Identifiers,
            BuildPhase::Identifiers => BuildPhase::Building,
            _ => BuildPhase::Checking,
        };
        if self.at == Some(next) {
            self.asked.store(true, Ordering::Relaxed);
        }
    }

    fn stopped(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }
}

/// A caller that takes events late, as the Python package does on its own thread: a
/// stop it asks for in answer to its `k`-th phase event (the first begin of a phase, or its end)
/// is seen only once the build settles.
struct Late {
    k: usize,
    taken: AtomicUsize,
    asked: AtomicBool,
    seen: AtomicBool,
    begun: Mutex<Vec<BuildPhase>>,
}

impl Late {
    fn new(k: usize) -> Self {
        Self {
            k,
            taken: AtomicUsize::new(0),
            asked: AtomicBool::new(false),
            seen: AtomicBool::new(false),
            begun: Mutex::default(),
        }
    }

    fn take(&self) {
        if self.taken.fetch_add(1, Ordering::Relaxed) + 1 == self.k {
            self.asked.store(true, Ordering::Relaxed);
        }
    }
}

impl Progress for Late {
    fn begin(&self, phase: BuildPhase, _: Option<u64>) {
        let mut begun = self.begun.lock().unwrap();
        if !begun.contains(&phase) {
            begun.push(phase);
            self.take();
        }
    }

    fn end(&self, _: BuildPhase, _: u64) {
        self.take();
    }

    fn stopped(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }

    fn settle(&self) {
        if self.asked.load(Ordering::Relaxed) {
            self.seen.store(true, Ordering::Relaxed);
        }
    }
}

/// What one run made, or why it did not; and the phases it found kept.
type Ran = (
    Result<(Vec<u8>, Report), WriteError>,
    Option<Vec<BuildPhase>>,
);

/// One run of the job: the file's bytes and the report, or the error.
fn run_on<F: Store>(
    store: F,
    text: &[u8],
    graph: GraphOptions,
    root: &Path,
    (budget, threads): (u64, usize),
    progress: &dyn Progress,
) -> Ran {
    let out = root.join("g.eg");
    let reader = TextReader::open_within(
        MemorySource::new(text),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let job = match Job::open_in(
        store,
        root,
        &spec(text, graph, &out, budget, threads),
        progress,
    ) {
        Ok(job) => job,
        Err(e) => return (Err(e.into()), None),
    };
    let kept = job.found().kept.clone();
    let memory = Memory::from(Arc::new(Budget::new(budget)));
    let options = BuildOptions::new(graph, NonZeroUsize::new(threads).unwrap());
    let written = native::write(
        &reader,
        &options,
        &memory,
        job.scratch(),
        &job,
        Output::File(&out),
        Provenance::default(),
        progress,
        &|| !progress.stopped(),
    );
    match written {
        Ok((_, report, _)) => (Ok((std::fs::read(&out).unwrap(), report)), Some(kept)),
        Err(e) => {
            if matches!(
                e,
                WriteError::Build(BuildError::Stopped) | WriteError::Withdrawn
            ) {
                let _ = job.stop();
            } else {
                let _ = job.fail(false);
            }
            (Err(e), Some(kept))
        }
    }
}

const PHASES: [BuildPhase; 4] = [
    BuildPhase::Reading,
    BuildPhase::Identifiers,
    BuildPhase::Building,
    BuildPhase::Checking,
];

/// R-1 – R-3, R-8, C-3 and the identities of `docs/spec/graph-semantics.md` § 2.8: on
/// every graph of the CI corpus, a stop at each phase keeps the phases before it, and
/// the same job under a smaller budget and another thread count continues to the bytes
/// of an uninterrupted build, which the strictest reader finds intact.
#[test]
fn a_stop_at_each_phase_continues_to_the_same_bytes_on_every_oracle_graph() {
    let held = dir("corpus");
    let root = held.path();
    let budgets = [(96 << 20, 4), (32 << 20, 2)];
    for (g_at, spec) in specs(Tier::Ci).into_iter().enumerate() {
        let g = generate(&spec);
        let text = text_of(&g);
        for (p_at, at) in PHASES.into_iter().enumerate() {
            let options = [SelfLoops::Drop, SelfLoops::Keep]
                .into_iter()
                .flat_map(|self_loops| {
                    [Duplicates::Events, Duplicates::Collapse, Duplicates::Sum].map(|duplicates| {
                        GraphOptions {
                            directed: g.directed,
                            self_loops,
                            duplicates,
                        }
                    })
                })
                .nth((g_at + p_at) % 6)
                .unwrap();
            let case = format!("{} {options:?}, stopped in {}", g.name, at.name());
            let (reference, _) =
                run_on(Quick, &text, options, root, budgets[0], &StopAt::new(None));
            let (reference, report) = reference.unwrap_or_else(|e| panic!("{case}: {e:?}"));
            assert_eq!(names(root), ["g.eg"], "{case}");
            std::fs::remove_file(root.join("g.eg")).unwrap();

            let (stopped, _) = run_on(
                Quick,
                &text,
                options,
                root,
                budgets[0],
                &StopAt::new(Some(at)),
            );
            assert!(
                matches!(stopped, Err(WriteError::Build(BuildError::Stopped))),
                "{case}: {stopped:?}"
            );
            let (again, kept) = run_on(Quick, &text, options, root, budgets[1], &StopAt::new(None));
            let expected = match at {
                BuildPhase::Reading | BuildPhase::Identifiers => vec![],
                BuildPhase::Building => vec![BuildPhase::Reading, BuildPhase::Identifiers],
                BuildPhase::Checking => vec![
                    BuildPhase::Reading,
                    BuildPhase::Identifiers,
                    BuildPhase::Building,
                ],
            };
            assert_eq!(kept, Some(expected), "{case}");
            let (bytes, again) = again.unwrap_or_else(|e| panic!("{case}: {e:?}"));
            assert!(bytes == reference, "{case}: other bytes");
            assert_eq!(again, report, "{case}");
            assert_eq!(
                report.rows,
                report.rejected
                    + report.dropped_self_loops
                    + report.dropped_duplicates
                    + report.merged
                    + report.edges,
                "{case}"
            );
            assert_eq!(report.edges, report.pairs + report.repeated, "{case}");
            let file = FileSource::open(root.join("g.eg")).unwrap();
            let deep = verify(&file, Depth::Deep, &Memory::unlimited()).unwrap();
            assert!(deep.is_intact(), "{case}");
            assert_eq!(names(root), ["g.eg"], "{case}");
            std::fs::remove_file(root.join("g.eg")).unwrap();
        }
    }
}

/// C-2, C-3 and G-18 for a caller that takes events late: a stop asked for at any
/// phase event keeps exactly the phases that ended at or before it, the graph takes its
/// name only when no stop was asked, and the same job then continues from what was kept
/// to the bytes of an uninterrupted build.
#[test]
fn a_late_stop_at_any_event_keeps_the_phases_ended_before_it() {
    let held = dir("late");
    let root = held.path();
    let (graph, budget) = (GraphOptions::default(), (64 << 20, 2));
    // What a read remarks is kept too: here a comment and a name that is not UTF-8.
    let text = [&b"# c\n"[..], &small(), b"Jos\xE9 a\n"].concat();
    let (reference, _) = run_on(Quick, &text, graph, root, budget, &StopAt::new(None));
    let (reference, report) = reference.unwrap();
    let remarks = report.remarks;
    assert_eq!((remarks.comments, remarks.not_utf8), (1, 1));
    assert_eq!(remarks.not_utf8_line, Some(8));
    std::fs::remove_file(root.join("g.eg")).unwrap();
    // Each phase sends a begin and an end: event `k` comes after `k / 2` ends.
    for k in 1..=2 * PHASES.len() {
        let (stopped, _) = run_on(Quick, &text, graph, root, budget, &Late::new(k));
        assert!(
            matches!(
                stopped,
                Err(WriteError::Build(BuildError::Stopped) | WriteError::Withdrawn)
            ),
            "event {k}: {stopped:?}"
        );
        // `reading` alone keeps nothing, and `checking` is never kept.
        let expected = match k / 2 {
            0 | 1 => vec![],
            ended => PHASES[..ended.min(3)].to_vec(),
        };
        let mut left = names(root);
        if !expected.is_empty() {
            assert!(left.remove(0).starts_with(".everygraph-"), "event {k}");
        }
        let partial = expected.contains(&BuildPhase::Building);
        assert_eq!(left, ["g.eg.partial"][..usize::from(partial)], "event {k}");
        let (again, kept) = run_on(Quick, &text, graph, root, budget, &StopAt::new(None));
        assert_eq!(kept, Some(expected), "event {k}");
        let (bytes, report) = again.unwrap();
        assert!(bytes == reference, "event {k}: other bytes");
        assert_eq!(report.remarks, remarks, "event {k}");
        assert_eq!(names(root), ["g.eg"], "event {k}");
        std::fs::remove_file(root.join("g.eg")).unwrap();
    }
}

fn small() -> Vec<u8> {
    b"a b\nb c\nc a\nhub a\nhub b\na b\n".to_vec()
}

/// The directory of the only job in `root`.
fn job_dir(root: &Path) -> PathBuf {
    let found: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".everygraph-")
        })
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

/// Stops `small()` in `building`, leaving `reading` and `identifiers` kept in `root`.
fn stopped_in_building(root: &Path) {
    let (stopped, _) = run_on(
        Quick,
        &small(),
        GraphOptions::default(),
        root,
        (64 << 20, 1),
        &StopAt::new(Some(BuildPhase::Building)),
    );
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
}

/// A build looks its identifiers up in the kept dictionary ([`Job::keys`]), so every
/// section of it is mapped: read by positional reads, each lookup is a system call. The
/// source of truth is the map: only a mapped source hands out its bytes
/// (`ByteSource::as_slice`).
#[test]
fn the_kept_dictionary_a_build_looks_up_is_mapped() {
    use everygraph_core::ByteSource as _;

    let held = dir("kept-dictionary");
    stopped_in_building(held.path());
    let root = held.path();
    let spec = spec(
        &small(),
        GraphOptions::default(),
        &root.join("g.eg"),
        64 << 20,
        1,
    );
    let job = Job::open(root, &spec, &StopAt::new(None)).unwrap();
    assert!(job.found().kept.contains(&BuildPhase::Identifiers));
    let memory = Memory::unlimited();
    let keys = job.keys(NonZeroUsize::MIN, &memory).unwrap();
    let mut sections = keys.dictionary().sections().peekable();
    assert!(sections.peek().is_some());
    for (name, section) in sections {
        assert!(section.as_slice().is_some(), "{name} is not mapped");
    }
}

/// The ledger of a build at its cut, and what the plan made there counts for the digests with what
/// the reader holds.
#[derive(Default)]
struct AtCut(Mutex<[u64; 2]>);

impl Progress for AtCut {
    fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
        let needs = cut.needs(1, u64::MAX, MappedRows::Keep);
        let mut writing = needs.stages.last().unwrap().needs.iter();
        let digests = writing.find(|need| need.name == "block digests").unwrap();
        *self.0.lock().unwrap() = [cut.resources().ledger, digests.least];
        Ok((cut.resources(), MappedRows::Keep))
    }
}

/// What a reader holds is a part of what its build has at the cut, and of what it needs from there,
/// also where the build goes on from identifiers that another run kept. The source of truth is the
/// budget, which the build has alone, and the reader. It fails when the build does not hold it,
/// and when either count leaves it out.
#[test]
fn a_build_counts_at_its_cut_what_its_reader_holds() {
    let held = dir("reader-at-cut");
    let root = held.path();
    let text = format!("a,b,{}\n1,2,3\n2,3,4\n", "n".repeat(300_000)).into_bytes();
    let options = TextOptions::default();
    let reader = TextReader::open_within(MemorySource::new(&text), &options, &Memory::unlimited());
    let names = reader.unwrap().holds().header;
    assert!(names > 300_000);
    let (graph, budget) = (GraphOptions::default(), 64 << 20);
    let run = |progress: &dyn Progress| run_on(Quick, &text, graph, root, (budget, 1), progress);
    for kept in [false, true] {
        if kept {
            let _ = run(&StopAt::new(Some(BuildPhase::Building)));
        }
        let at = AtCut::default();
        let (built, found) = run(&at);
        built.unwrap();
        assert_eq!(found.unwrap().contains(&BuildPhase::Identifiers), kept);
        // One block, of a digest.
        assert_eq!(*at.0.lock().unwrap(), [budget, 8 + names], "{kept}");
        std::fs::remove_file(root.join("g.eg")).unwrap();
    }
}

/// R-4: what changes the job's fingerprint, and what does not.
#[test]
fn the_fingerprint_names_the_work_and_nothing_else() {
    let out = Path::new("/data/g.eg");
    let base = spec(&small(), GraphOptions::default(), out, 1 << 30, 4);
    let same = [
        Spec {
            budget_bytes: 1 << 20,
            ..base.clone()
        },
        Spec {
            threads: 1,
            ..base.clone()
        },
        Spec {
            input: Input {
                bytes: 7,
                modified: Some(1),
                digest: vec![1],
                ..base.input.clone()
            },
            ..base.clone()
        },
        Spec {
            call: native::Call {
                python: "eg.read(\"edges\")".into(),
                command: "everygraph ingest edges".into(),
            },
            ..base.clone()
        },
    ];
    for other in same {
        assert_eq!(other.fingerprint(), base.fingerprint(), "{other:?}");
    }
    let mut parameter = base.parameters.clone();
    parameter.insert("duplicates".into(), "sum".into());
    let differ = [
        Spec {
            operation: "map",
            ..base.clone()
        },
        Spec {
            input: Input {
                name: "other".into(),
                ..base.input.clone()
            },
            ..base.clone()
        },
        Spec {
            output: "/data/h.eg".into(),
            ..base.clone()
        },
        Spec {
            parameters: parameter,
            ..base.clone()
        },
    ];
    for other in differ {
        assert_ne!(other.fingerprint(), base.fingerprint(), "{other:?}");
    }
}

/// R-7, one row at a time: what the next run finds, in the order of the table.
#[test]
fn each_check_of_r7_decides_what_is_kept() {
    let graph = GraphOptions::default();
    let out = |root: &Path| root.join("g.eg");
    let open = |root: &Path, text: &[u8], budget: u64| {
        Job::open_in(
            Quick,
            root,
            &spec(text, graph, &out(root), budget, 2),
            &StopAt::new(None),
        )
    };

    // No directory: a new run, nothing said.
    let held = dir("r7-new");
    let root = held.path();
    let job = open(root, &small(), 1 << 30).unwrap();
    assert_eq!((job.found().kept.len(), job.found().restarts.len()), (0, 0));
    assert_eq!(job.found().stopped, None);

    // A live run holds the directory: refused, nothing touched.
    let busy = open(root, &small(), 1 << 30);
    assert!(matches!(busy, Err(JobError::Busy(_))), "{busy:?}");
    drop(job);
    assert!(names(root).is_empty(), "{:?}", names(root));

    // Kept, and used.
    let held = dir("r7-kept");
    let root = held.path();
    stopped_in_building(root);
    let job = open(root, &small(), 1 << 20).unwrap();
    assert_eq!(
        job.found().kept,
        [BuildPhase::Reading, BuildPhase::Identifiers]
    );
    assert!(job.found().restarts.is_empty() && job.found().stopped.is_some());
    let _ = job.stop();

    // The input changed: the kept files are gone, the run starts from the first phase.
    let changed = b"a b\nb c\nc a\nhub a\nhub b\na c\n";
    let job = open(root, changed, 1 << 30);
    let job = job.unwrap();
    assert_eq!(job.found().restarts, [Restart::InputChanged]);
    assert!(job.found().kept.is_empty());
    assert_eq!(names(job.dir()), ["holder", "lock", "manifest.json"]);
    drop(job);

    // A phase's version, its layout, a kept file: each makes that checkpoint again.
    let edit = |root: &Path, f: &dyn Fn(&mut serde_json::Value)| {
        let path = job_dir(root).join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        f(&mut manifest);
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    };
    type Damage<'a> = &'a dyn Fn(&Path);
    let cases: [(&str, Damage<'_>, Restart); 3] = [
        (
            "version",
            // Version 3, as a build that read `00100` as the integer 100 kept it.
            &|root| edit(root, &|m| m["phase_versions"]["identifiers"] = 3.into()),
            Restart::Version(BuildPhase::Reading),
        ),
        (
            "layout",
            &|root| {
                edit(root, &|m| {
                    m["phases"][1]["layout"]["memory_bytes"] = (1_u64 << 40).into();
                });
            },
            Restart::Layout(BuildPhase::Reading),
        ),
        (
            "missing",
            &|root| std::fs::remove_file(job_dir(root).join("blocks")).unwrap(),
            Restart::Missing(BuildPhase::Reading),
        ),
    ];
    for (name, damage, restart) in cases {
        let held = dir(&format!("r7-{name}"));
        let root = held.path();
        stopped_in_building(root);
        damage(root);
        let job = open(root, &small(), 1 << 30).unwrap();
        assert_eq!(job.found().restarts, [restart], "{name}");
        assert!(job.found().kept.is_empty(), "{name}");
        drop(job);
        assert!(names(root).is_empty(), "{name}: {:?}", names(root));
    }

    // A layout that needs exactly the budget fits it.
    let held = dir("r7-layout-fits");
    let root = held.path();
    stopped_in_building(root);
    edit(root, &|m| {
        m["phases"][1]["layout"]["memory_bytes"] = (1_u64 << 30).into();
    });
    let job = open(root, &small(), 1 << 30).unwrap();
    assert!(job.found().restarts.is_empty());
    assert_eq!(
        job.found().kept,
        [BuildPhase::Reading, BuildPhase::Identifiers]
    );
    drop(job);

    // A damaged partial graph: `building` again, the dictionary kept.
    let held = dir("r7-partial");
    let root = held.path();
    let (stopped, _) = run_on(
        Quick,
        &small(),
        graph,
        root,
        (64 << 20, 1),
        &StopAt::new(Some(BuildPhase::Checking)),
    );
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
    let partial = root.join("g.eg.partial");
    let len = std::fs::metadata(&partial).unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&partial)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    let job = open(root, &small(), 1 << 30).unwrap();
    assert_eq!(
        job.found().restarts,
        [Restart::Missing(BuildPhase::Building)]
    );
    assert_eq!(
        job.found().kept,
        [BuildPhase::Reading, BuildPhase::Identifiers]
    );
    // The damaged partial graph is not used, so it is removed (C-3).
    assert!(!partial.exists());
}

/// When the kept work stopped, as the next run and the list of other scratch give it:
/// the stop the manifest records, else the end of its last phase, else its start.
#[test]
fn the_time_a_job_stopped_is_its_stop_its_last_phase_or_its_start() {
    // The job started at 1,000; its two phases finished at the times given, or none did.
    let cases: [(serde_json::Value, Option<[i64; 2]>, i64); 4] = [
        (7_000.into(), Some([3_000, 2_000]), 7_000),
        (serde_json::Value::Null, Some([3_000, 2_000]), 3_000),
        (serde_json::Value::Null, Some([2_000, 3_000]), 3_000),
        (serde_json::Value::Null, None, 1_000),
    ];
    for (i, (stop, finished, expected)) in cases.into_iter().enumerate() {
        let held = dir(&format!("stopped-at-{i}"));
        let root = held.path();
        stopped_in_building(root);
        let path = job_dir(root).join("manifest.json");
        let mut m: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        m["started"] = 1_000.into();
        m["stopped"] = stop;
        match finished {
            Some(finished) => {
                for (phase, at) in finished.into_iter().enumerate() {
                    assert_eq!(m["phases"][phase]["state"], "done");
                    m["phases"][phase]["finished"] = at.into();
                }
            }
            None => m["phases"] = serde_json::json!([]),
        }
        std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        let listed = others(root, &root.join("none"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].stopped, Some(expected), "{i}");
        let job = Job::open_in(
            Quick,
            root,
            &spec(
                &small(),
                GraphOptions::default(),
                &root.join("g.eg"),
                1 << 30,
                1,
            ),
            &StopAt::new(None),
        )
        .unwrap();
        assert_eq!(job.found().stopped, Some(expected), "{i}");
    }
}

/// R-7, a kept file: it is used exactly when its length and XXH3-128 are those its
/// manifest records, whatever its size about the 1 MiB pieces it is read in, and a
/// change to any one byte, the last of a piece included, makes its checkpoint again.
#[test]
fn a_kept_file_is_used_exactly_when_it_has_the_recorded_hash() {
    let open = |root: &Path| {
        Job::open_in(
            Quick,
            root,
            &spec(
                &small(),
                GraphOptions::default(),
                &root.join("g.eg"),
                1 << 30,
                1,
            ),
            &StopAt::new(None),
        )
        .unwrap()
    };
    const MIB: usize = 1 << 20;
    for len in [1, MIB - 1, MIB, MIB + 1, 3 * MIB + 5] {
        let held = dir(&format!("kept-hash-{len}"));
        let root = held.path();
        stopped_in_building(root);
        // `blocks` replaced by other bytes, and their length and hash recorded.
        let mut bytes = vec![0_u8; len];
        let mut x = len as u64;
        for b in &mut bytes {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            *b = (x >> 56) as u8;
        }
        let blocks = job_dir(root).join("blocks");
        std::fs::write(&blocks, &bytes).unwrap();
        let path = job_dir(root).join("manifest.json");
        let mut m: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let file = m["phases"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .flat_map(|p| p["files"].as_array_mut().into_iter().flatten())
            .find(|f| f["name"] == "blocks")
            .unwrap();
        file["bytes"] = len.into();
        file["hash"] = format!("{:032x}", xxhash_rust::xxh3::xxh3_128(&bytes)).into();
        std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        let job = open(root);
        assert_eq!(
            job.found().kept,
            [BuildPhase::Reading, BuildPhase::Identifiers],
            "{len}"
        );
        assert!(job.found().restarts.is_empty(), "{len}");
        let _ = job.stop();
        let mut at = [0, len / 2, len - 1, MIB - 1, MIB, 3 * MIB];
        at.sort_unstable();
        for at in at.into_iter().filter(|&at| at < len) {
            let mut damaged = bytes.clone();
            damaged[at] ^= 1;
            std::fs::write(&blocks, &damaged).unwrap();
            let job = open(root);
            assert_eq!(
                job.found().restarts,
                [Restart::Missing(BuildPhase::Reading)],
                "{len} {at}"
            );
            assert!(job.found().kept.is_empty(), "{len} {at}");
            drop(job);
            // Each damage is tried on the job as it was.
            stopped_in_building(root);
            std::fs::write(&blocks, &bytes).unwrap();
            std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        }
    }
}

/// R-10 and R-9: other scratch with no live owner is listed and never removed, by any
/// run; a live run's is not listed.
#[test]
fn other_scratch_is_reported_and_left_alone() {
    let held = dir("others");
    let root = held.path();
    stopped_in_building(root);
    let stopped = job_dir(root);
    let old = root.join(".everygraph-dead");
    Disk.create_dir(&old).unwrap();
    std::fs::write(old.join("x"), b"12345").unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(old.join("x"))
        .unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();

    let text = b"x y\n".to_vec();
    let live = Job::open_in(
        Quick,
        root,
        &spec(
            &text,
            GraphOptions::default(),
            &root.join("h.eg"),
            1 << 30,
            1,
        ),
        &StopAt::new(None),
    )
    .unwrap();
    let listed = others(root, live.dir());
    let dirs: Vec<&Path> = listed.iter().map(|o| o.dir.as_path()).collect();
    let mut expected = [old.as_path(), stopped.as_path()];
    expected.sort();
    assert_eq!(dirs, expected);
    let dead = listed.iter().find(|o| o.dir == old).unwrap();
    assert_eq!((dead.bytes, dead.call.is_none()), (5, true));
    assert!(
        listed
            .iter()
            .find(|o| o.dir == stopped)
            .unwrap()
            .call
            .is_some()
    );
    assert!(others(root, &stopped).iter().all(|o| o.dir != live.dir()));
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    native::write(
        &reader,
        &BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN),
        &Memory::unlimited(),
        live.scratch(),
        &live,
        Output::File(&root.join("h.eg")),
        Provenance::default(),
        &StopAt::new(None),
        &|| true,
    )
    .unwrap();
    assert!(old.join("x").exists() && stopped.join("manifest.json").exists());
}

/// A store whose disk fills up while the partial graph is written: its writes fail
/// with `ENOSPC`.
struct FullDisk;

/// A file of [`FullDisk`].
struct Filling(Unsynced, bool);

impl everygraph_core::ByteSource for Filling {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), everygraph_core::ReadError> {
        self.0.read_at(offset, buf)
    }
}

impl everygraph_core::ByteSink for Filling {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), everygraph_core::WriteError> {
        if self.1 {
            let full = io::Error::from(io::ErrorKind::StorageFull);
            return Err(everygraph_core::WriteError::Backend(Box::new(full)));
        }
        self.0.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), everygraph_core::WriteError> {
        self.0.set_len(len)
    }

    fn sync(&mut self) -> Result<(), everygraph_core::WriteError> {
        self.0.sync()
    }
}

impl Store for FullDisk {
    type File = Filling;
    type Source = everygraph_ingest::native::ReadBack;
    type Lock = <Quick as Store>::Lock;

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        Quick.create_dir(path)
    }

    fn owned(&self, path: &Path) -> bool {
        Quick.owned(path)
    }

    fn lock(&self, path: &Path) -> io::Result<Option<Self::Lock>> {
        Quick.lock(path)
    }

    fn create(&self, path: &Path) -> io::Result<Filling> {
        let partial = path.to_string_lossy().ends_with(".partial");
        Ok(Filling(Quick.create(path)?, partial))
    }

    fn open(&self, path: &Path) -> io::Result<Self::Source> {
        Quick.open(path)
    }

    fn open_lookups(&self, path: &Path) -> io::Result<Self::Source> {
        Quick.open_lookups(path)
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        Quick.persist(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        Quick.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        Quick.remove_dir(path)
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        Quick.list(path)
    }
}

/// C-8, C-9: a success leaves no scratch; a failure in each phase leaves none, or,
/// when the disk filled up and the caller keeps them, exactly the finished phases,
/// which the next run uses.
#[test]
fn what_success_failure_and_a_full_disk_leave() {
    let held = dir("cleanup");
    let root = held.path();
    let graph = GraphOptions::default();
    let (built, _) = run_on(
        Disk,
        &small(),
        graph,
        root,
        (64 << 20, 1),
        &StopAt::new(None),
    );
    built.unwrap();
    assert_eq!(names(root), ["g.eg"]);
    std::fs::remove_file(root.join("g.eg")).unwrap();

    // An invalid row, in `reading`.
    let (failed, _) = run_on(
        Quick,
        b"a b\nc\n",
        graph,
        root,
        (64 << 20, 1),
        &StopAt::new(None),
    );
    assert!(
        matches!(failed, Err(WriteError::Build(BuildError::Text(_)))),
        "{failed:?}"
    );
    assert!(names(root).is_empty(), "{:?}", names(root));

    // A budget that cannot hold the build.
    let (failed, _) = run_on(
        Quick,
        &small(),
        graph,
        root,
        (4 << 10, 1),
        &StopAt::new(None),
    );
    assert!(
        matches!(failed, Err(WriteError::Build(BuildError::Budget(_)))),
        "{failed:?}"
    );
    assert!(names(root).is_empty(), "{:?}", names(root));

    // The disk fills up in `building`: kept, and used by the next run.
    let out = root.join("g.eg");
    let job = Job::open_in(
        FullDisk,
        root,
        &spec(&small(), graph, &out, 1 << 30, 1),
        &StopAt::new(None),
    )
    .unwrap();
    let text = small();
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let memory = Memory::unlimited();
    let failed = native::write(
        &reader,
        &BuildOptions::new(graph, NonZeroUsize::MIN),
        &memory,
        job.scratch(),
        &job,
        Output::File(&out),
        Provenance::default(),
        &StopAt::new(None),
        &|| true,
    );
    // An error of the system on the graph file, by the name that its caller gave.
    let failed = failed.unwrap_err();
    let WriteError::Io { path, error } = &failed else {
        panic!("{failed:?}");
    };
    assert_eq!((path, error.kind()), (&out, io::ErrorKind::StorageFull));
    assert!(native::recoverable(&failed), "{failed:?}");
    let left = job.fail(native::recoverable(&failed));
    assert_eq!(left.kept, [BuildPhase::Reading, BuildPhase::Identifiers]);
    drop(job);
    let mut kept = names(&job_dir(root));
    kept.retain(|n| n.starts_with("ids.") || n == "blocks");
    assert!(!kept.is_empty());
    let (built, found) = run_on(
        Quick,
        &small(),
        graph,
        root,
        (64 << 20, 1),
        &StopAt::new(None),
    );
    built.unwrap();
    assert_eq!(
        found,
        Some(vec![BuildPhase::Reading, BuildPhase::Identifiers])
    );
    assert_eq!(names(root), ["g.eg"]);
}

/// The job's scratch directory name in `root` with `digits` hexadecimal digits.
fn named(root: &Path, spec: &Spec, digits: usize) -> PathBuf {
    let full = format!("{:032x}", spec.fingerprint());
    root.join(format!(".everygraph-{}", &full[..digits]))
}

/// A store that sees every directory as another user's.
struct Foreign;

impl Store for Foreign {
    type File = Unsynced;
    type Source = everygraph_ingest::native::ReadBack;
    type Lock = <Quick as Store>::Lock;

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        Quick.create_dir(path)
    }

    fn owned(&self, _: &Path) -> bool {
        false
    }

    fn lock(&self, path: &Path) -> io::Result<Option<Self::Lock>> {
        Quick.lock(path)
    }

    fn create(&self, path: &Path) -> io::Result<Unsynced> {
        Quick.create(path)
    }

    fn open(&self, path: &Path) -> io::Result<Self::Source> {
        Quick.open(path)
    }

    fn open_lookups(&self, path: &Path) -> io::Result<Self::Source> {
        Quick.open_lookups(path)
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        Quick.persist(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        Quick.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        Quick.remove_dir(path)
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        Quick.list(path)
    }
}

/// A job never takes over, empties or removes a directory that is a link (planted by
/// another user in a shared directory) or another user's: it passes over the name.
#[test]
fn a_planted_link_or_another_users_directory_is_passed_over() {
    let held = dir("planted");
    let root = held.path();
    let spec = spec(
        &small(),
        GraphOptions::default(),
        &root.join("g.eg"),
        1 << 30,
        1,
    );
    let victim = root.join("victim");
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(victim.join("thesis.tex"), b"mine").unwrap();
    std::fs::write(victim.join("manifest.json"), b"{}").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&victim, named(root, &spec, 4)).unwrap();
        let job = Job::open(root, &spec, &StopAt::new(None)).unwrap();
        assert_eq!(job.dir(), named(root, &spec, 5));
        drop(job);
        assert_eq!(names(&victim), ["manifest.json", "thesis.tex"]);
        assert!(
            std::fs::symlink_metadata(named(root, &spec, 4))
                .unwrap()
                .is_symlink()
        );
        std::fs::remove_file(named(root, &spec, 4)).unwrap();
    }
    // Another user's directory (the store says so): left as it is.
    let theirs = named(root, &spec, 4);
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("x"), b"theirs").unwrap();
    let job = Job::open_in(Foreign, root, &spec, &StopAt::new(None)).unwrap();
    assert_eq!(job.dir(), named(root, &spec, 5));
    drop(job);
    assert_eq!(names(&theirs), ["x"]);
}

/// R-7 row 2: a second run of the job is refused, also when the first holds the lock
/// and has not yet written its manifest; a live run of another job is passed over.
#[test]
fn a_second_run_of_a_job_is_refused_from_its_first_instant() {
    let held = dir("second");
    let root = held.path();
    let spec = spec(
        &small(),
        GraphOptions::default(),
        &root.join("g.eg"),
        1 << 30,
        1,
    );
    let first = named(root, &spec, 4);
    Disk.create_dir(&first).unwrap();
    let full = format!("{:032x}", spec.fingerprint());
    let held = Disk.lock(&first.join("lock")).unwrap().unwrap();
    std::fs::write(first.join("holder"), &full).unwrap();
    let second = Job::open(root, &spec, &StopAt::new(None));
    assert!(matches!(second, Err(JobError::Busy(_))), "{second:?}");
    drop(held);
    // Another job whose fingerprint starts with the same four digits.
    let other = Disk.lock(&first.join("lock")).unwrap().unwrap();
    std::fs::write(first.join("holder"), format!("{}{:028x}", &full[..4], 0)).unwrap();
    let job = Job::open(root, &spec, &StopAt::new(None)).unwrap();
    assert_eq!(job.dir(), named(root, &spec, 5));
    drop((job, other));
}

/// C-3: a kept partial graph that the next run does not use is removed with the kept
/// work it belonged to.
#[test]
fn an_unused_kept_partial_graph_is_removed() {
    let held = dir("unused-partial");
    let root = held.path();
    let graph = GraphOptions::default();
    let at_checking = StopAt::new(Some(BuildPhase::Checking));
    let (stopped, _) = run_on(Quick, &small(), graph, root, (64 << 20, 1), &at_checking);
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
    assert!(root.join("g.eg.partial").exists());
    let changed = b"a b\nb c\nc d\n";
    let job = Job::open_in(
        Quick,
        root,
        &spec(changed, graph, &root.join("g.eg"), 1 << 30, 1),
        &StopAt::new(None),
    )
    .unwrap();
    assert_eq!(job.found().restarts, [Restart::InputChanged]);
    assert!(!root.join("g.eg.partial").exists());
}

/// R-7 row 6 for the kept graph: a damaged section is found before any work, and
/// `building` runs again while the identifiers stay kept.
#[test]
fn a_damaged_section_of_the_kept_graph_makes_building_again() {
    let held = dir("damaged-section");
    let root = held.path();
    let graph = GraphOptions::default();
    let at_checking = StopAt::new(Some(BuildPhase::Checking));
    let (stopped, _) = run_on(Quick, &small(), graph, root, (64 << 20, 1), &at_checking);
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
    let partial = root.join("g.eg.partial");
    let data = {
        let file =
            everygraph_format::container::Container::open(FileSource::open(&partial).unwrap())
                .unwrap();
        file.get(build::OUT_DATA).unwrap().offset
    };
    let mut bytes = std::fs::read(&partial).unwrap();
    bytes[usize::try_from(data).unwrap()] ^= 1;
    std::fs::write(&partial, bytes).unwrap();
    let (again, kept) = run_on(
        Quick,
        &small(),
        graph,
        root,
        (64 << 20, 1),
        &StopAt::new(None),
    );
    assert_eq!(
        kept,
        Some(vec![BuildPhase::Reading, BuildPhase::Identifiers])
    );
    let (reference, _) = run_on(
        Quick,
        &small(),
        graph,
        dir("damaged-reference").path(),
        (64 << 20, 1),
        &StopAt::new(None),
    );
    assert_eq!(again.unwrap().0, reference.unwrap().0);
}

/// C-4: a stop while the kept work is checked changes nothing; a stop while a
/// compressed input is copied keeps nothing.
#[test]
fn a_stop_while_checking_kept_work_or_copying_the_input_is_prompt() {
    let held = dir("stop-checks");
    let root = held.path();
    stopped_in_building(root);
    let before = names(&job_dir(root));
    let manifest = std::fs::read(job_dir(root).join("manifest.json")).unwrap();
    let spec = spec(
        &small(),
        GraphOptions::default(),
        &root.join("g.eg"),
        1 << 30,
        1,
    );
    let stopped = Job::open_in(Quick, root, &spec, &StopAt::new(Some(BuildPhase::Reading)));
    let Err(JobError::Stopped(left)) = stopped else {
        panic!("{stopped:?}")
    };
    assert_eq!(left.kept, [BuildPhase::Reading, BuildPhase::Identifiers]);
    assert_eq!(names(&job_dir(root)), before);
    assert_eq!(
        std::fs::read(job_dir(root).join("manifest.json")).unwrap(),
        manifest
    );

    // Stopped in `checking`: the partial graph is kept beside the scratch, whose bytes
    // are those of the files in it.
    let held = dir("stop-checks-partial");
    let root = held.path();
    let (stopped, _) = run_on(
        Quick,
        &small(),
        GraphOptions::default(),
        root,
        (64 << 20, 1),
        &StopAt::new(Some(BuildPhase::Checking)),
    );
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
    let here = Spec {
        output: root.join("g.eg").display().to_string(),
        ..spec.clone()
    };
    let stopped = Job::open_in(Quick, root, &here, &StopAt::new(Some(BuildPhase::Reading)));
    let Err(JobError::Stopped(left)) = stopped else {
        panic!("{stopped:?}")
    };
    // Compared as files: a run names it by its canonical path (`\\?\` on Windows).
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    assert_eq!(
        left.partial.as_deref().map(canonical),
        Some(canonical(&root.join("g.eg.partial")))
    );
    let scratch: u64 = names(&job_dir(root))
        .iter()
        .filter(|n| !["holder", "lock", "manifest.json"].contains(&n.as_str()))
        .map(|n| std::fs::metadata(job_dir(root).join(n)).unwrap().len())
        .sum();
    assert!(scratch > 0);
    assert_eq!(left.bytes, scratch);

    let held = dir("stop-copy");
    let root = held.path();
    let packed = support::gzip(&small());
    let reader = TextReader::open_within(
        MemorySource::new(&packed[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let job = Job::open_in(Quick, root, &spec, &StopAt::new(None)).unwrap();
    let copied = job.plain_copy(
        &reader,
        &Memory::unlimited(),
        &StopAt::new(Some(BuildPhase::Reading)),
    );
    assert!(
        matches!(copied, Err(WriteError::Build(BuildError::Stopped))),
        "{:?}",
        copied.err()
    );
    let left = job.stop();
    assert!(left.kept.is_empty() && left.scratch.is_none());
    drop(job);
    assert!(names(root).is_empty(), "{:?}", names(root));
}

/// C-8 for the plain copy of a compressed input, kept from the moment it is whole
/// (`tests/all/crash.rs` has the runs that die there): a job refused right after it leaves
/// the copy, the same job then reads it without decompressing the input, and a clean stop
/// keeps it too, one that the run made and one that it found (C-3). A damaged copy is written again. A decompression asks whether to stop
/// before each piece, so a run that is asked to stop gets the copy only where it was kept.
#[test]
fn the_plain_copy_is_kept_as_soon_as_it_is_whole() {
    use everygraph_core::ByteSource as _;

    let held = dir("kept-copy");
    let root = held.path();
    let packed = support::gzip(&small());
    let open = || {
        let spec = spec(
            &packed,
            GraphOptions::default(),
            &root.join("g.eg"),
            1 << 30,
            1,
        );
        let job = Job::open_in(Quick, root, &spec, &StopAt::new(None)).unwrap();
        assert!(job.found().kept.is_empty() && job.found().restarts.is_empty());
        job
    };
    let memory = Memory::unlimited();
    let reader = TextReader::open_within(
        MemorySource::new(&packed[..]),
        &TextOptions::default(),
        &memory,
    )
    .unwrap();
    let copy = |job: &Job<Quick>, at| {
        let copied = job.plain_copy(&reader, &memory, &StopAt::new(at));
        copied.map(|copied| copied.into_source().unwrap())
    };
    let reading = Some(BuildPhase::Reading);
    let is_whole = |copy: &native::ReadBack| {
        let mut bytes = vec![0; usize::try_from(copy.len()).unwrap()];
        copy.read_at(0, &mut bytes).unwrap();
        assert!(bytes == small());
    };

    // Refused: the job says what it leaves, and that is all there is.
    let job = open();
    is_whole(&copy(&job, None).unwrap());
    let left = job.fail(true);
    assert!(left.kept.is_empty() && left.partial.is_none());
    assert_eq!(
        (left.scratch, left.bytes),
        (Some(job_dir(root)), small().len() as u64)
    );
    drop(job);
    let mut files = names(&job_dir(root));
    files.retain(|n| n != "holder" && n != "lock");
    assert_eq!(files, ["manifest.json", "plain"]);

    // Found by the same job, refused again.
    let job = open();
    is_whole(&copy(&job, reading).unwrap());
    assert_eq!(job.fail(true).bytes, small().len() as u64);
    drop(job);

    // Damaged in between: not the kept copy.
    let plain = job_dir(root).join("plain");
    let mut bytes = std::fs::read(&plain).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&plain, bytes).unwrap();
    let mut job = open();
    let stopped = copy(&job, reading);
    assert!(matches!(
        stopped,
        Err(WriteError::Build(BuildError::Stopped))
    ));
    is_whole(&copy(&job, None).unwrap());

    // Stopped, once it is made and once it is found; a failure that nothing fixes removes it.
    for _ in 0..2 {
        let left = job.stop();
        assert!(left.kept.is_empty() && left.copy);
        assert_eq!(left.bytes, small().len() as u64);
        drop(job);
        job = open();
        is_whole(&copy(&job, reading).unwrap());
    }
    let left = job.fail(false);
    assert!(left.scratch.is_none() && !left.copy);
    drop(job);
    assert!(names(root).is_empty(), "{:?}", names(root));
}

/// P-18: where the scratch is on a file system held in memory, the plain copy takes its
/// bytes from the budget for as long as it is read, when it is made and when a later run
/// finds it. One that the budget does not hold leaves nothing there, and says how large it
/// is; one found that the budget does not hold is still the job's. A zstd input leaves the
/// copy the room to grow in: a group of its frames that took all the budget has free would
/// refuse the copy where the budget holds both.
#[test]
fn a_plain_copy_held_in_memory_takes_its_bytes_from_the_budget() {
    let held = dir("shm-copy");
    let root = held.path();
    // 8 MB of digits, which compress to about half.
    let mut digits = everygraph_oracle::rng::SplitMix64::new(702);
    let mut text = Vec::new();
    while text.len() < 8_000_000 {
        text.extend(format!("{} {}\n", digits.below(1 << 40), digits.below(1 << 40)).into_bytes());
    }
    let size = text.len() as u64;
    let level = ruzstd::encoding::CompressionLevel::Fastest;
    let frames: Vec<u8> = (text.chunks(1 << 17))
        .flat_map(|frame| ruzstd::encoding::compress_to_vec(frame, level))
        .collect();
    for (name, packed) in [("gzip", support::gzip(&text)), ("zstd", frames)] {
        // The size of a copy too large for `budget`, what the ledger held with the copy and
        // what the job left.
        let copied = |budget: u64| {
            let ledger = Arc::new(Budget::new(budget));
            let memory = Memory::from(Arc::clone(&ledger));
            let source = MemorySource::new(&packed[..]);
            let options = TextOptions::default();
            let reader = TextReader::open_within(source, &options, &memory).unwrap();
            let spec = spec(&packed, GraphOptions::default(), Path::new(name), budget, 1);
            let job = Job::open_in(InMemory, root, &spec, &StopAt::new(None)).unwrap();
            // One thread: the groups of zstd frames hold no decoders beside their content.
            let copied = everygraph_core::par::with_threads(NonZeroUsize::MIN, || {
                job.plain_copy(&reader, &memory, &StopAt::new(None))
            })
            .unwrap()
            .unwrap();
            let used = ledger.used();
            let too_large = match &copied {
                native::Copied::TooLarge(bytes) => Some(*bytes),
                native::Copied::Whole(_) => None,
            };
            let left = job.fail(true);
            drop((copied, job, reader));
            assert_eq!(ledger.used(), 0, "{name}");
            (too_large, used, left)
        };
        let (too_large, used, left) = copied(size);
        assert_eq!((too_large, used), (Some(size), 0), "{name}");
        assert!(left.scratch.is_none() && !left.copy);
        assert!(names(root).is_empty(), "{name}: {:?}", names(root));
        // A piece, a decoder and the last frames beside the copy; then the copy found.
        for budget in [size + (5 << 20), size] {
            let (too_large, used, left) = copied(budget);
            assert_eq!((too_large, used), (None, size), "{name}");
            assert_eq!((left.copy, left.bytes), (true, size), "{name}");
        }
        let (too_large, used, left) = copied(size / 2);
        assert_eq!((too_large, used, left.copy), (None, 0, true), "{name}");
        std::fs::remove_dir_all(left.scratch.unwrap()).unwrap();
    }
}

/// P-18: every file of a scratch held in memory takes its bytes from the budget before
/// they are written. A build is refused for them, as for any other memory, at budgets that
/// are enough with scratch on a disk; where it completes, it does so at every larger
/// budget, with the same bytes.
#[test]
fn a_build_whose_scratch_is_held_in_memory_counts_its_files() {
    let held = dir("shm-build");
    let root = held.path();
    let mut digits = everygraph_oracle::rng::SplitMix64::new(702);
    let text: Vec<u8> = (0..100_000)
        .flat_map(|_| format!("{} {}\n", digits.below(1 << 30), digits.below(1 << 30)).into_bytes())
        .collect();
    let (mut refused_for_files, mut completed) = (false, false);
    let mut reference = None;
    for budget in 8..=28_u64 {
        let run = |in_memory: bool| {
            let (at, graph) = ((budget << 20, 1), GraphOptions::default());
            let none = StopAt::new(None);
            let (made, _) = if in_memory {
                run_on(InMemory, &text, graph, root, at, &none)
            } else {
                run_on(Quick, &text, graph, root, at, &none)
            };
            let kept = names(root);
            match made {
                Ok((bytes, _)) => {
                    assert_eq!(kept, ["g.eg"], "{budget} MiB");
                    std::fs::remove_file(root.join("g.eg")).unwrap();
                    Ok(bytes)
                }
                Err(WriteError::Build(BuildError::Budget(e))) => {
                    assert!(kept.is_empty(), "{budget} MiB: {kept:?}");
                    Err(e.purpose)
                }
                Err(e) => panic!("{budget} MiB: {e:?}"),
            }
        };
        let (on_disk, in_memory) = (run(false), run(true));
        assert!(on_disk.is_ok() || in_memory.is_err(), "{budget} MiB");
        assert!(
            in_memory.is_ok() || !completed,
            "{budget} MiB: {in_memory:?}"
        );
        completed = in_memory.is_ok();
        refused_for_files |= in_memory == Err("scratch held in memory");
        for bytes in [on_disk, in_memory].into_iter().flatten() {
            let reference = reference.get_or_insert_with(|| bytes.clone());
            assert!(bytes == *reference, "{budget} MiB: other bytes");
        }
    }
    assert!(refused_for_files && completed);
}

/// The close race: a run that ends removes its lock file while it holds it, then lets
/// go. A run that arrives meanwhile takes the lock on the file now at the name, never
/// on the removed one, so two runs never both hold the job.
#[cfg(unix)]
#[test]
fn a_lock_taken_on_a_removed_file_is_taken_again() {
    let held = dir("lock-race");
    let root = held.path();
    let path = root.join("lock");
    let ending = Disk.lock(&path).unwrap().unwrap();
    // The arriving run opened the file before the ending run removed it.
    let stale = std::fs::File::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    drop(ending);
    assert!(stale.try_lock().is_ok(), "the removed file is free to lock");
    stale.unlock().unwrap();
    let arriving = Disk
        .lock(&path)
        .unwrap()
        .expect("the lock on the file at the name");
    assert!(Disk.lock(&path).unwrap().is_none(), "held");
    drop((arriving, stale));
}
