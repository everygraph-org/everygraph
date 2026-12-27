// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Error paths of a build to a file, swept: the text reader's spills, the dictionary
//! build and the CSR build all write to the job's scratch; the job writes its manifest
//! and its kept files, and the partial graph, through its store. Every
//! write, sync and read of all of them is made to fail in turn — a write with `ENOSPC`,
//! a sync or a read with `EIO`, a read short — and so is every read of the input. For
//! each: the build ends in a typed error that names the file that failed, never in
//! success; the job's scratch directory and the `.partial` file are gone
//! (`docs/ux-contract.md` C-8, C-9); and the graph file already at the output reads as
//! before, intact.
//!
//! Not run under Miri: the build runs hundreds of times.

#![cfg(all(feature = "native", not(miri)))]
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::io;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Memory, MemorySource, ReadError};
use everygraph_format::container::Input;
use everygraph_format::container::Provenance;
use everygraph_format::verify::{Depth, verify};
use everygraph_ingest::build::{BuildError, BuildOptions, GraphOptions, Silent};
use everygraph_ingest::ids::Scratch;
use everygraph_ingest::native::{
    self, Call, Disk, Job, JobScratch, Output, ReadBack, Spec, Store, WriteError,
};
use everygraph_ingest::text::{TextError, TextOptions, TextReader};
use everygraph_io::faults::{FaultPlan, Faults, Faulty, FaultyWriter, Op};
use everygraph_io::{FileSource, ScratchFile};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::scratch::Dir;

use crate::support;

use support::names;
use support::stores::{Quick, Unsynced};

/// The job's scratch, with every write and read of its files counted in one plan.
struct FaultyScratch<'a> {
    inner: &'a JobScratch,
    faults: Arc<Faults>,
}

impl Scratch for FaultyScratch<'_> {
    type Source = Faulty<FileSource>;
    type Writer = FaultyWriter<ScratchFile>;

    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer> {
        let file = self.inner.create(purpose)?;
        Ok(FaultyWriter::sharing(file, Arc::clone(&self.faults)))
    }

    fn seal(&self, writer: Self::Writer) -> io::Result<Self::Source> {
        let source = self.inner.seal(writer.into_inner())?;
        Ok(Faulty::sharing(source, Arc::clone(&self.faults)))
    }
}

/// The job's directory and the partial graph, counted in the same plan; or the partial
/// graph alone.
struct FaultyStore {
    faults: Arc<Faults>,
    partial_only: bool,
}

impl FaultyStore {
    /// The count of the file at `path`.
    fn faults(&self, path: &Path) -> Arc<Faults> {
        let partial = path.extension().is_some_and(|e| e == "partial");
        if partial || !self.partial_only {
            Arc::clone(&self.faults)
        } else {
            Faults::new(FaultPlan::NONE)
        }
    }
}

impl Store for FaultyStore {
    type File = Faulty<Unsynced>;
    type Source = Faulty<ReadBack>;
    type Lock = <Disk as Store>::Lock;

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        Disk.create_dir(path)
    }

    fn owned(&self, path: &Path) -> bool {
        Disk.owned(path)
    }

    fn lock(&self, path: &Path) -> io::Result<Option<Self::Lock>> {
        Disk.lock(path)
    }

    fn create(&self, path: &Path) -> io::Result<Self::File> {
        Ok(Faulty::sharing(Quick.create(path)?, self.faults(path)))
    }

    fn open(&self, path: &Path) -> io::Result<Self::Source> {
        Ok(Faulty::sharing(Disk.open(path)?, self.faults(path)))
    }

    fn open_lookups(&self, path: &Path) -> io::Result<Self::Source> {
        Ok(Faulty::sharing(Disk.open_lookups(path)?, self.faults(path)))
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        Quick.persist(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        Disk.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        Disk.remove_dir(path)
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        Disk.list(path)
    }
}

/// An edge list of string identifiers (so that the dictionary is built) on a random
/// graph and a star.
fn edges() -> String {
    let mut rng = SplitMix64::new(190);
    let mut text = String::new();
    for _ in 0..600 {
        let (a, b) = (rng.below(300), rng.below(300));
        text.push_str(&format!("user-{a} user-{b}\n"));
    }
    for leaf in 0..100 {
        text.push_str(&format!("hub leaf-{leaf}\n"));
    }
    text
}

/// The files of a build that a plan counts and fails.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Failing {
    /// The job's scratch.
    Scratch,
    /// The job's scratch, its own files and the partial graph.
    ScratchAndStore,
    /// The partial graph.
    Partial,
    /// The input.
    Input,
}

/// Builds `text` to `output` in `root`, with the files `failing` names failing as `plan`
/// says. Returns the outcome and the count.
fn build(
    text: &str,
    root: &Path,
    output: &Path,
    plan: FaultPlan,
    failing: Failing,
) -> (Result<(), WriteError>, Arc<Faults>) {
    let faults = Faults::new(plan);
    let on = |files: &[Failing]| {
        if files.contains(&failing) {
            Arc::clone(&faults)
        } else {
            Faults::new(FaultPlan::NONE)
        }
    };
    let input = Faulty::sharing(MemorySource::new(text.as_bytes()), on(&[Failing::Input]));
    let reader = match TextReader::open_within(input, &TextOptions::default(), &Memory::unlimited())
    {
        Ok(reader) => reader,
        Err(e) => return (Err(WriteError::Build(e.into())), faults),
    };
    let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::new(2).unwrap());
    options.in_adjacency = true;
    let spec = Spec {
        operation: "ingest",
        input: Input {
            name: "faults".into(),
            ..Input::default()
        },
        output: output.display().to_string(),
        parameters: Default::default(),
        call: Call::default(),
        budget_bytes: u64::MAX,
        threads: 2,
    };
    let store = FaultyStore {
        faults: on(&[Failing::ScratchAndStore, Failing::Partial]),
        partial_only: failing == Failing::Partial,
    };
    let job = match Job::open_in(store, root, &spec, &Silent) {
        Ok(job) => job,
        Err(e) => return (Err(e.into()), faults),
    };
    let scratch = FaultyScratch {
        inner: job.scratch(),
        faults: on(&[Failing::Scratch, Failing::ScratchAndStore]),
    };
    let outcome = native::write(
        &reader,
        &options,
        &Memory::unlimited(),
        &scratch,
        &job,
        Output::File(output),
        Provenance::default(),
        &Silent,
        &|| true,
    );
    if outcome.is_err() {
        let _ = job.fail(false);
    }
    (outcome.map(drop), faults)
}

/// The error's kind and, for an I/O error, what the system said.
fn path_of(error: &WriteError) -> String {
    match error {
        WriteError::Build(e) => format!("{e:?}").split('(').next().unwrap().to_owned(),
        WriteError::Io { error, .. } => format!("Io {:?}", error.kind()),
        WriteError::Withdrawn => "Withdrawn".to_owned(),
    }
}

#[test]
fn every_failing_scratch_write_or_read_of_a_build_is_reported_and_leaves_no_trace() {
    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), "ingest-faults");
    let root = held.path();
    let output = root.join("g.eg");
    let text = edges();
    // The previous graph at the output, and the count of a clean run.
    let (clean, faults) = build(
        &text,
        root,
        &output,
        FaultPlan::NONE,
        Failing::ScratchAndStore,
    );
    clean.unwrap();
    let ops = faults.ops();
    assert!(ops > 10, "the build used the scratch {ops} times");
    let previous = std::fs::read(&output).unwrap();
    let mut paths = BTreeSet::new();
    let (mut runs, mut reads) = (0, Vec::new());
    for short_read in [false, true] {
        let ks: Vec<u64> = if short_read {
            std::mem::take(&mut reads)
        } else {
            (0..ops).collect()
        };
        for k in ks {
            let plan = FaultPlan {
                short_read,
                ..FaultPlan::at(k)
            };
            let (outcome, faults) = build(&text, root, &output, plan, Failing::ScratchAndStore);
            runs += 1;
            let op = faults.failed().expect("operation k was reached");
            if op == Op::Read && !short_read {
                reads.push(k);
            }
            match outcome {
                Err(error) => {
                    // Never the input's error, nor the dictionary's own: the scratch
                    // holds the dictionary of a build.
                    let misnamed = matches!(
                        error,
                        WriteError::Withdrawn
                            | WriteError::Build(
                                BuildError::Text(_)
                                    | BuildError::InputChanged
                                    | BuildError::Dictionary(_)
                            )
                    );
                    assert!(!misnamed, "k = {k}: {error:?}");
                    paths.insert(format!("{op:?}: {}", path_of(&error)));
                }
                // A read the container does without: the other of its two headers.
                Ok(()) if op == Op::Read => {
                    paths.insert("Read: tolerated".to_owned());
                }
                Ok(()) => panic!("k = {k}: {op:?} failed and the build succeeded"),
            }
            assert_eq!(
                names(root),
                ["g.eg"],
                "k = {k}: scratch or partial file left"
            );
            assert_eq!(std::fs::read(&output).unwrap(), previous, "k = {k}");
        }
    }
    let source = FileSource::open(&output).unwrap();
    assert!(
        verify(&source, Depth::Deep, &Memory::unlimited())
            .unwrap()
            .is_intact()
    );
    #[expect(
        clippy::print_stderr,
        reason = "the count of error paths is the test's report"
    )]
    {
        eprintln!(
            "ingest: {runs} runs, {} distinct error paths: {paths:?}",
            paths.len()
        );
    }
}

/// Fails each read of the files `failing` names in turn, with `EIO` and short, in a build
/// in a directory named `name`. Gives `check` each outcome, with the number of the read
/// and whether it was short, and requires that the build leaves no trace. Returns the
/// reads failed.
fn fail_each_read(
    name: &str,
    failing: Failing,
    check: impl Fn(u64, bool, Result<(), WriteError>),
) -> u64 {
    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), name);
    let root = held.path();
    let output = root.join("g.eg");
    let text = edges();
    let (clean, _) = build(&text, root, &output, FaultPlan::NONE, failing);
    clean.unwrap();
    let mut reads = 0;
    for k in 0.. {
        let plan = |short_read| FaultPlan {
            short_read,
            ..FaultPlan::at(k)
        };
        let (outcome, faults) = build(&text, root, &output, plan(false), failing);
        match faults.failed() {
            None => break,
            Some(Op::Read) => {}
            Some(_) => continue,
        }
        reads += 1;
        let (short, _) = build(&text, root, &output, plan(true), failing);
        for (short_read, outcome) in [(false, outcome), (true, short)] {
            check(k, short_read, outcome);
            assert_eq!(names(root), ["g.eg"], "read {k}: scratch left");
        }
    }
    reads
}

/// A read of the scratch that fails, with an error or short, ends the build in a scratch
/// read error that keeps the system's kind of error: a read of a spill file, of a run or
/// of a section of the dictionary alike. It never ends in a failed read of the input, nor
/// in an error of the dictionary's own.
#[test]
fn a_failed_scratch_read_is_a_scratch_error() {
    let check = |k, short_read, outcome| match outcome {
        Err(WriteError::Build(BuildError::ScratchRead(e))) => {
            // EIO for a failed read, an early end for a short one.
            let kind = if short_read {
                io::ErrorKind::UnexpectedEof
            } else {
                io::ErrorKind::Other
            };
            assert_eq!(e.kind(), kind, "read {k}: {e}");
        }
        outcome => panic!("read {k}, short {short_read}: {outcome:?}"),
    };
    let reads = fail_each_read("ingest-scratch-reads", Failing::Scratch, check);
    assert!(reads > 0, "no read of the scratch failed");
}

/// A read of the partial graph that fails, while the build reads back what it wrote,
/// ends the build in an error of the graph file: the container's, the digest's, or the
/// system's on the file. It is never a scratch error: the sections of the dictionary that
/// the check opens are the file's.
#[test]
fn a_failed_read_of_the_partial_graph_is_an_error_of_the_graph_file() {
    let check = |k, short_read, outcome| match outcome {
        Err(WriteError::Build(BuildError::Container(_) | BuildError::Digest(_))) => {}
        Err(WriteError::Io { path, .. }) if path.extension().is_some_and(|e| e == "partial") => {}
        // A read the container does without: the other of its two headers.
        Ok(()) => {}
        outcome => panic!("read {k}, short {short_read}: {outcome:?}"),
    };
    let reads = fail_each_read("ingest-partial-reads", Failing::Partial, check);
    assert!(reads > 0, "no read of the partial graph failed");
}

/// A read of the input that fails ends the build in the input's error, never in a
/// scratch error. A read that fails with `EIO` is an input that could not be read. So is
/// a short read while the input is opened; a short read of a block of the build is an
/// input that changed.
#[test]
fn a_failed_input_read_is_the_error_of_the_input() {
    // The reads of the open come first.
    let opening = {
        let input = Faulty::new(MemorySource::new(edges().into_bytes()), FaultPlan::NONE);
        let reader = TextReader::open_within(input, &TextOptions::default(), &Memory::unlimited())
            .expect("an edge list");
        reader.source().ops()
    };
    let check = |k, short_read, outcome| {
        let unread = |kind| match &outcome {
            Err(WriteError::Build(BuildError::Text(TextError::Read(ReadError::Backend(e))))) => e
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == kind),
            _ => false,
        };
        let as_its_fault = match (short_read, k < opening) {
            (false, _) => unread(io::ErrorKind::Other),
            (true, true) => unread(io::ErrorKind::UnexpectedEof),
            (true, false) => matches!(outcome, Err(WriteError::Build(BuildError::InputChanged))),
        };
        assert!(as_its_fault, "read {k}, short {short_read}: {outcome:?}");
    };
    let reads = fail_each_read("ingest-input-reads", Failing::Input, check);
    assert!(reads > opening, "no read of a block failed");
}

/// Each read of a compressed input that fails, in the headers of a frame or inside its
/// blocks, while the input is opened or its plain copy is made, is a failed read of the
/// input, never damaged data. Each write or read of the copy that fails is an error of
/// the copy's file, or of the manifest that keeps it, never of the input.
#[test]
fn a_failure_while_the_plain_copy_is_made_names_the_file_that_failed() {
    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), "ingest-copy-faults");
    let root = held.path();
    let mut rng = SplitMix64::new(836);
    // More compressed bytes than the 1 MiB read at a time.
    let text: String = (0..250_000)
        .map(|_| format!("{} {}\n", rng.below(1 << 40), rng.below(1 << 40)))
        .collect();
    let level = ruzstd::encoding::CompressionLevel::Fastest;
    let zstd = ruzstd::encoding::compress_to_vec(text.as_bytes(), level);
    let gzip = support::gzip(text.as_bytes());
    for (name, bytes) in [("zstd", zstd), ("gzip", gzip)] {
        assert!(bytes.len() > 2 << 20, "{name}: {} bytes", bytes.len());
        let copy = |input: &Arc<Faults>, store: &Arc<Faults>| {
            let source = Faulty::sharing(MemorySource::new(bytes.as_slice()), Arc::clone(input));
            let reader =
                TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited())
                    .map_err(|e| WriteError::Build(e.into()))?;
            let store = FaultyStore {
                faults: Arc::clone(store),
                partial_only: false,
            };
            // A job whose own files fail makes no copy.
            let Ok(job) = Job::open_in(store, root, &Spec::default(), &Silent) else {
                return Err(WriteError::Withdrawn);
            };
            let copied = job
                .plain_copy(&reader, &Memory::unlimited(), &Silent)
                .map(drop);
            let _ = job.fail(false);
            copied
        };
        let none = || Faults::new(FaultPlan::NONE);
        let clean = none();
        copy(&clean, &none()).unwrap();
        for k in 0..clean.ops() {
            let failed = copy(&Faults::new(FaultPlan::at(k)), &none());
            assert!(
                matches!(
                    failed,
                    Err(WriteError::Build(BuildError::Text(TextError::Read(_))))
                ),
                "{name}, read {k}: {failed:?}"
            );
        }
        let mut failures = 0;
        for k in 0.. {
            match copy(&none(), &Faults::new(FaultPlan::at(k))) {
                Ok(()) => break,
                Err(WriteError::Withdrawn) => {}
                Err(WriteError::Io { path, .. }) if path.ends_with("plain") => failures += 1,
                Err(WriteError::Io { path, .. }) if path.ends_with("manifest.json.tmp") => {}
                Err(e) => panic!("{name}, operation {k}: {e:?}"),
            }
        }
        assert!(
            failures > 4,
            "{name}: {failures} operations of the copy failed"
        );
    }
}

/// A build refused at its cut (`docs/ux-contract.md` P-22) ends in a refusal for memory
/// and leaves no trace: no scratch, no `.partial` file, the graph already at the output
/// as it was, and every reservation given back. The refusal comes from the build's
/// checkpoint, as the engine gives it when what the build counted does not fit.
#[test]
fn a_build_refused_at_its_cut_leaves_no_trace() {
    use everygraph_core::{Budget, InsufficientBudget};
    use everygraph_ingest::build::{Cut, MappedRows, Progress, Resources};

    /// Refuses the build at its cut, once it has counted.
    struct Refuse(std::sync::atomic::AtomicU32);

    impl Progress for Refuse {
        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), InsufficientBudget> {
            self.0
                .store(cut.nodes(), std::sync::atomic::Ordering::Relaxed);
            Err(InsufficientBudget::new(
                "ingest",
                cut.available() + 1,
                cut.available(),
            ))
        }
    }

    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), "ingest-cut");
    let root = held.path();
    let output = root.join("g.eg");
    let text = edges();
    let (clean, _) = build(&text, root, &output, FaultPlan::NONE, Failing::Scratch);
    clean.unwrap();
    let previous = std::fs::read(&output).unwrap();
    let reader = TextReader::open_within(
        MemorySource::new(text.as_bytes()),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::new(2).unwrap());
    let spec = Spec {
        operation: "ingest",
        input: Input {
            name: "cut".into(),
            ..Input::default()
        },
        output: output.display().to_string(),
        parameters: Default::default(),
        call: Call::default(),
        budget_bytes: 64 << 20,
        threads: 2,
    };
    let job = Job::open_in(Disk, root, &spec, &Silent).unwrap();
    let ledger = Arc::new(Budget::new(64 << 20));
    let memory = Memory::from(Arc::clone(&ledger));
    let refuse = Refuse(0.into());
    let outcome = native::write(
        &reader,
        &options,
        &memory,
        job.scratch(),
        &job,
        Output::File(&output),
        Provenance::default(),
        &refuse,
        &|| true,
    );
    assert!(
        matches!(outcome, Err(WriteError::Build(BuildError::Budget(_)))),
        "{outcome:?}"
    );
    let nodes = everygraph_ingest::build::check(
        FileSource::open(&output).unwrap(),
        &Memory::unlimited(),
        &Silent,
    )
    .unwrap()
    .nodes;
    assert_eq!(
        refuse.0.into_inner(),
        nodes,
        "the cut counted every identifier"
    );
    let _ = job.fail(false);
    drop(job);
    assert_eq!(names(root), ["g.eg"], "scratch or partial file left");
    assert_eq!(std::fs::read(&output).unwrap(), previous);
    assert_eq!(ledger.used(), 0, "a reservation was kept");
}
