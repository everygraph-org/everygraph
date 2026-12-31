// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph file made from a file: its name, its job, and a file that appears whole or
//! not at all.

#![cfg(all(feature = "native", not(miri)))]

use std::num::NonZeroUsize;

use std::collections::BTreeMap;
use std::path::Path;

use everygraph_core::{Memory, MemorySource};
use everygraph_format::container::{Container, Input, Provenance};

use everygraph_core::ByteSource;
use everygraph_ingest::build::{
    self, BuildError, BuildOptions, Checked, GraphOptions, Report, Silent,
};
use everygraph_ingest::hooks::open_with_chunk;
use everygraph_ingest::ids::Scratch;
use everygraph_ingest::native::*;
use everygraph_ingest::parquet::{Dataset, ParquetOptions, ParquetTable};
use everygraph_ingest::table::EdgeTable;
use everygraph_ingest::text::{TextOptions, TextReader};
use everygraph_oracle::scratch::Dir;

use crate::support::names;

/// A directory of the test's own, removed on drop.
fn dir(name: &str) -> Dir {
    Dir::new(env!("CARGO_TARGET_TMPDIR"), &format!("native-{name}"))
}

fn spec(name: &str) -> Spec {
    Spec {
        operation: "ingest",
        input: Input {
            name: name.into(),
            ..Input::default()
        },
        output: name.into(),
        parameters: BTreeMap::new(),
        call: Call::default(),
        budget_bytes: u64::MAX,
        threads: 1,
    }
}

fn write_text(
    text: &str,
    dir: &Dir,
    output: Output<'_>,
) -> Result<(Written, Report, Checked), WriteError> {
    let source = MemorySource::new(text.as_bytes());
    let reader = TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited())
        .expect("an edge list");
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let job = Job::open(dir.path(), &spec(text), &Silent).expect("a job");
    let memory = Memory::unlimited();
    let provenance = Provenance::default();
    write(
        &reader,
        &options,
        &memory,
        job.scratch(),
        &job,
        output,
        provenance,
        &Silent,
        &|| true,
    )
}

/// The plain copy of a compressed input holds the text of the input: read within a
/// budget, as a caller that holds one reads it, it gives the input's rows.
#[test]
fn the_plain_copy_of_a_compressed_input_holds_its_rows() {
    let dir = dir("plain-copy");
    let text: String = (0..4_000).map(|i| format!("{i} {}\n", i + 1)).collect();
    let packed = crate::support::gzip(text.as_bytes());
    let options = TextOptions::default();
    let reader = TextReader::open_within(
        MemorySource::new(&packed[..]),
        &options,
        &Memory::unlimited(),
    )
    .expect("gzip");
    let job = Job::open(dir.path(), &spec("plain-copy"), &Silent).expect("a job");
    let copy = job
        .plain_copy(&reader, &Memory::unlimited(), &Silent)
        .expect("a copy")
        .into_source()
        .expect("on a disk");
    assert_eq!(everygraph_core::ByteSource::len(&copy), text.len() as u64);
    let plain = TextReader::open_within(copy, &options, &Memory::unlimited()).expect("text");
    let rows = plain.read(|batch| batch.len()).expect("rows").summary.rows;
    assert_eq!(rows, 4_000);
}

/// A job maps only a file whose records it looks up in any order, a kept section of its
/// identifier dictionary ([`Store::open_lookups`]): a file it reads in order or by spans
/// holds no map, and so no page table (ADR 0035, decision 4). The source of truth is
/// the map: only a mapped source hands out its bytes (`ByteSource::as_slice`).
#[test]
fn a_job_maps_only_the_files_it_looks_records_up_in() {
    use std::io::Write as _;

    use everygraph_core::ByteSource as _;

    let dir = dir("read-back");
    let scratch = JobScratch::create(dir.path(), "read-back").expect("a scratch directory");
    let mut file = scratch.create("spill").expect("a spill file");
    file.write_all(b"spilled").expect("written");
    let spilled = scratch.seal(file).expect("sealed");
    assert_eq!(spilled.as_slice(), None);
    let mut read = [0; 7];
    spilled.read_at(0, &mut read).expect("read back");
    assert_eq!(&read, b"spilled");

    let kept = dir.path().join("kept");
    std::fs::write(&kept, b"kept").expect("a kept file");
    assert_eq!(Disk.open(&kept).expect("opened").as_slice(), None);
    let section = Disk.open_lookups(&kept).expect("opened");
    assert_eq!(section.as_slice(), Some(&b"kept"[..]));
}

/// A build counts the page tables of the dictionary that it maps, and no index of its files
/// (`docs/ux-contract.md` P-21): once its identifiers are read, its plan has room for them,
/// and at its cut it counts what the dictionary of the graph holds in memory and the page
/// tables of the files that the job kept, to a byte. Integers of a bitmap, whose one section
/// is a small file, and text and integers far apart, whose sections are 12 bytes and more an
/// identifier.
#[test]
fn a_build_counts_the_page_tables_of_the_dictionary_it_maps() {
    use std::sync::{Arc, Mutex};

    use everygraph_core::{Budget, InsufficientBudget, page_tables};
    use everygraph_format::container::Container;
    use everygraph_ingest::build::{
        BuildNeeds, Cut, Identifiers, MappedRows, Progress, Resources, Sample,
    };
    use everygraph_ingest::ids::Dictionary;

    /// What the plan of a build counts for its dictionary while the items are counted, once
    /// the identifiers are read and at the cut, and the files kept then.
    struct Counted<'a> {
        sample: Sample,
        options: BuildOptions,
        job: &'a Path,
        dictionary: Mutex<Vec<u64>>,
        files: Mutex<BTreeMap<String, u64>>,
    }
    impl Counted<'_> {
        fn take(&self, needs: &BuildNeeds) {
            let counting = needs.stages.iter().find(|s| s.name == "counting").unwrap();
            let mut holders = counting.needs.iter();
            let dictionary = holders.find(|n| n.name == "identifier dictionary").unwrap();
            self.dictionary.lock().unwrap().push(dictionary.least);
        }
    }
    impl Progress for Counted<'_> {
        fn identifiers(&self, read: &Identifiers<'_>) -> Result<NonZeroUsize, InsufficientBudget> {
            self.take(&read.needs(&self.sample, &self.options, u64::MAX));
            Ok(self.options.threads)
        }

        fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
            self.take(&cut.needs(1, u64::MAX, MappedRows::GiveBack));
            *self.files.lock().unwrap() = std::fs::read_dir(self.job)
                .unwrap()
                .map(|file| file.unwrap())
                .map(|file| {
                    let name = file.file_name().into_string().unwrap();
                    (name, file.metadata().unwrap().len())
                })
                .collect();
            Ok((cut.resources(), MappedRows::Keep))
        }
    }

    let dir = dir("mapped-dictionary");
    let rows = |name: &str, step: u64| -> String {
        (0..60_000_u64)
            .map(|i| format!("{name}{} {name}{}\n", i * step, (i + 1) * step))
            .collect()
    };
    for (case, text, least) in [
        ("a bitmap", rows("", 1), 1),
        ("text", rows("account-", 1), 2_000),
        ("integers far apart", rows("", 100_000), 1_400),
    ] {
        let reader = TextReader::open_within(
            MemorySource::new(text.as_bytes()),
            &TextOptions::default(),
            &Memory::unlimited(),
        )
        .unwrap();
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let sample = Sample::within(&reader, &Memory::unlimited(), &Silent);
        let job = Job::open(dir.path(), &spec(case), &Silent).unwrap();
        let counted = Counted {
            sample: sample.unwrap().unwrap(),
            options,
            job: job.dir(),
            dictionary: Mutex::default(),
            files: Mutex::default(),
        };
        let written = write(
            &reader,
            &options,
            &Memory::unlimited(),
            job.scratch(),
            &job,
            Output::Memory,
            Provenance::default(),
            &counted,
            &|| true,
        );
        let (Written::Memory(graph), ..) = written.unwrap() else {
            panic!("in memory")
        };
        let graph = Container::open(MemorySource::new(graph)).unwrap();
        // What the job mapped: the files kept of the sections that the dictionary opens.
        let files = counted.files.into_inner().unwrap();
        let (heap, mut mapped) = (Arc::new(Budget::new(u64::MAX)), 0);
        let dictionary = Dictionary::open(&*heap, |name| {
            let section = graph.find(name)?;
            if let Some(section) = &section {
                assert_eq!(files.get(name), Some(&section.len()), "{case}: {name}");
                mapped += section.len();
            }
            Ok(section)
        });
        let expected = heap.used() + page_tables(mapped);
        drop(dictionary.unwrap());
        assert!(
            page_tables(mapped) >= least,
            "{case}: {mapped} bytes mapped"
        );
        let counts = counted.dictionary.into_inner().unwrap();
        let [read, cut] = counts[..] else {
            panic!("{case}: {counts:?}")
        };
        assert_eq!(cut, expected, "{case}");
        assert!(read >= cut, "{case}: {read} once read, {cut} at the cut");
    }
}

/// A killed run can leave a scratch file under the first name the next run makes.
#[test]
fn a_scratch_file_left_by_a_stopped_run_is_skipped() {
    let dir = dir("stale-scratch");
    let job = job_id(&["stale"]);
    let left = dir.path().join(format!(".everygraph-{job}"));
    std::fs::create_dir(&left).expect("the stopped run's directory");
    std::fs::write(left.join("00000000-ids"), b"stale").expect("its file");
    let scratch = JobScratch::create(dir.path(), &job).expect("taken over");
    scratch
        .create("ids")
        .expect("a new file beside the stale one");
    drop(scratch);
    assert!(names(dir.path()).is_empty(), "{:?}", names(dir.path()));
}

#[test]
fn the_output_drops_the_extensions_of_an_edge_list() {
    let out = |p| default_output(Path::new(p));
    assert_eq!(out("a/transfers.csv.gz"), Path::new("a/transfers.eg"));
    assert_eq!(out("lj.txt"), Path::new("lj.eg"));
    assert_eq!(out("graph.v2.tsv"), Path::new("graph.v2.eg"));
    assert_eq!(out(".csv"), Path::new(".csv.eg"));
    assert_eq!(out("a/transfers.parquet"), Path::new("a/transfers.eg"));
}

/// A job's identifier is the first 16 hexadecimal digits of its fingerprint, the same
/// from its parts, from its `Spec` and from the open job; the fingerprint is XXH3-128
/// of the parts joined by NUL, and does not change across releases (a known answer).
#[test]
fn a_job_id_is_the_first_sixteen_hex_digits_of_its_fingerprint() {
    let id = job_id(&["a", "b"]);
    assert_eq!(id, format!("{:032x}", fingerprint(&["a", "b"]))[..16]);
    assert_eq!(id, "39797789ed4c7ea0");
    assert_eq!(
        fingerprint(&["a", "b"]),
        0x3979_7789_ed4c_7ea0_d5a0_6cd0_7812_5351
    );
    assert_ne!(id, job_id(&["ab"]));
    let mut s = spec("id");
    s.parameters.insert("weight".into(), "w".into());
    assert_eq!(s.job_id(), job_id(&["ingest", "id", "id", "weight=w"]));
    assert_eq!(
        s.fingerprint(),
        fingerprint(&["ingest", "id", "id", "weight=w"])
    );
    let dir = dir("job-id");
    let job = Job::open(dir.path(), &s, &Silent).expect("a job");
    assert_eq!(job.id(), s.job_id());
}

#[test]
fn a_file_appears_whole_and_the_scratch_goes() {
    let dir = dir("whole");
    let out = dir.path().join("g.eg");
    let (written, report, checked) =
        write_text("1 2\n2 3\n", &dir, Output::File(&out)).expect("a graph");
    let Written::File(_, bytes) = written else {
        panic!("a file")
    };
    assert_eq!(bytes, std::fs::metadata(&out).expect("the file").len());
    assert_eq!((report.nodes, report.edges, checked.nodes), (3, 2, 3));
    assert_eq!(
        names(dir.path()),
        ["g.eg"],
        "no partial file and no scratch"
    );
}

#[test]
fn a_failed_build_leaves_nothing() {
    let dir = dir("failed");
    let out = dir.path().join("g.eg");
    let failed = write_text("1 2\n3\n", &dir, Output::File(&out));
    let refused = matches!(failed, Err(WriteError::Build(BuildError::Text(_))));
    assert!(refused, "{failed:?}");
    assert!(names(dir.path()).is_empty(), "{:?}", names(dir.path()));
}

#[test]
fn a_graph_in_memory_is_checked_too() {
    let dir = dir("memory");
    let (written, _, checked) = write_text("1 2\n", &dir, Output::Memory).expect("a graph");
    assert!(matches!(written, Written::Memory(b) if !b.is_empty()));
    assert_eq!(checked.nodes, 2);
}

/// A graph's provenance says when its last section was written, not when the caller
/// made the provenance: its `finished` is not before the end of the phase `building`,
/// whose last step writes the last section, whatever the caller set there. A
/// provenance that records no start records no finish.
#[test]
fn the_provenance_finishes_once_the_last_section_is_written() {
    use std::sync::Mutex;

    use everygraph_format::container::Container;
    use everygraph_ingest::build::{BuildPhase, PROVENANCE, Progress};

    #[derive(Default)]
    struct Built(Mutex<Option<i64>>);
    impl Progress for Built {
        fn end(&self, phase: BuildPhase, _: u64) {
            if phase == BuildPhase::Building {
                *self.0.lock().expect("the time") = everygraph_io::now_ns();
            }
        }
    }

    let dir = dir("finished");
    let out = dir.path().join("g.eg");
    for output in [Output::Memory, Output::File(&out)] {
        let reader = TextReader::open_within(
            MemorySource::new(&b"1 2\n2 3\n"[..]),
            &TextOptions::default(),
            &Memory::unlimited(),
        )
        .expect("an edge list");
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let job = Job::open(dir.path(), &spec("finished"), &Silent).expect("a job");
        let built = Built::default();
        let provenance = Provenance {
            started: Some(0),
            finished: Some(0),
            ..Provenance::default()
        };
        let memory = Memory::unlimited();
        let (written, ..) = write(
            &reader,
            &options,
            &memory,
            job.scratch(),
            &job,
            output,
            provenance,
            &built,
            &|| true,
        )
        .expect("a graph");
        let stored = match written {
            Written::Memory(bytes) => Container::open(MemorySource::new(bytes))
                .expect("a container")
                .read_provenance(PROVENANCE),
            Written::File(path, _) => {
                Container::open(everygraph_io::FileSource::open(&path).expect("the file"))
                    .expect("a container")
                    .read_provenance(PROVENANCE)
            }
        }
        .expect("a provenance");
        let built = built.0.into_inner().expect("the time");
        assert!(built.is_some());
        assert!(
            stored.finished >= built,
            "{:?} before {built:?}",
            stored.finished
        );
    }
    let (Written::Memory(bytes), ..) = write_text("1 2\n", &dir, Output::Memory).expect("a graph")
    else {
        panic!("in memory")
    };
    let untimed = Container::open(MemorySource::new(bytes))
        .expect("a container")
        .read_provenance(PROVENANCE)
        .expect("a provenance");
    assert_eq!((untimed.started, untimed.finished), (None, None));
}

/// Each phase of a build is told how much it has to do before the work, and comes to the end of
/// it (`docs/ux-contract.md` § 4.1, G-21): `reading` in the bytes of the input, and of the plain
/// copy of a compressed one, which the copy counts too; `identifiers` in its nodes, about;
/// `checking` in the bytes that it reads of the file. The sources of truth are the lengths of the
/// input and of the file, and the nodes of the graph. It fails when a phase begins with no total or
/// a part of its work is not counted, when a block counts as one, when the copy of a kept run is
/// left out, and when what is read twice is counted once, so that the phase passes its end.
#[test]
fn each_phase_of_a_build_counts_to_its_end() {
    use std::sync::Mutex;

    use everygraph_ingest::build::{
        BuildPhase, IN_EVENTS, IN_INDEX, OUT_EVENTS, OUT_INDEX, Progress,
    };

    /// Its total, and what each of its events says was done.
    type Told = (Option<u64>, Vec<u64>);
    /// What each phase told.
    #[derive(Default)]
    struct Counts(Mutex<BTreeMap<&'static str, Told>>);
    impl Progress for Counts {
        fn begin(&self, phase: BuildPhase, total: Option<u64>) {
            let mut counts = self.0.lock().unwrap();
            counts.entry(phase.name()).or_default().0 = total;
        }

        fn advance(&self, phase: BuildPhase, done: u64) {
            let mut counts = self.0.lock().unwrap();
            counts.entry(phase.name()).or_default().1.push(done);
        }
    }

    let dir = dir("counts");
    let names: String = (0..40_000)
        .map(|i| format!("name-{i} other-{}\n", i / 2))
        .collect();
    let polars = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parquet/polars-zstd.parquet");
    let packed = crate::support::gzip(names.as_bytes());
    let [text, copied] = [names.len(), packed.len() + names.len()];
    let (memory, out) = (Memory::unlimited(), dir.path().join("g.eg"));
    let build = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    for (name, bytes, input) in [
        ("names.txt", names.clone().into_bytes(), Some(text)),
        ("names.txt.gz", packed.clone(), Some(copied)),
        // The copy is there, of a run that made it and stopped.
        ("kept.txt.gz", packed, Some(copied)),
        ("rows.parquet", std::fs::read(polars).unwrap(), None),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        let source = Disk.open(&path).unwrap();
        let open = |source| open_with_chunk(source, &TextOptions::default(), 1 << 16).unwrap();
        let job = Job::open(dir.path(), &spec(name), &Silent).unwrap();
        let counts = Counts::default();
        let (scratch, about) = (job.scratch(), Provenance::default());
        let output = Output::File(&out);
        let (_, report, checked) = if name.ends_with(".parquet") {
            let table = ParquetTable::open(vec![source], &ParquetOptions::default(), &memory);
            let table = table.unwrap();
            write(
                &table,
                &build,
                &memory,
                scratch,
                &job,
                output,
                about,
                &counts,
                &|| true,
            )
        } else {
            let mut reader = open(source);
            if name.starts_with("kept") {
                job.plain_copy(&reader, &memory, &Silent).unwrap();
            }
            if name.ends_with(".gz") {
                let Copied::Whole(copy) = job.plain_copy(&reader, &memory, &counts).unwrap() else {
                    panic!("on a disk");
                };
                reader.read_copy(copy);
            }
            write(
                &reader,
                &build,
                &memory,
                scratch,
                &job,
                output,
                about,
                &counts,
                &|| true,
            )
        }
        .unwrap();
        let counts = counts.0.into_inner().unwrap();
        let done = |phase: &str| {
            let (total, done) = &counts[phase];
            (
                total.expect("a total"),
                done.iter().sum::<u64>(),
                done.len(),
            )
        };
        let input = input.unwrap_or(bytes.len()) as u64;
        assert_eq!(done("reading").0, input, "{name}");
        // The head of a text is read as the file is opened, and a row group has its share of a
        // file, rounded down.
        assert!(
            done("reading").1.abs_diff(input) <= 64,
            "{name}: {:?}",
            done("reading")
        );
        assert_eq!(done("reading").2 > 10, name != "rows.parquet", "{name}");
        let (found, passed, parts) = done("identifiers");
        // The read counts them in a sketch, which gives no fewer.
        assert!(
            (report.nodes..=report.nodes * 11 / 10).contains(&found),
            "{name}: {found}"
        );
        // Integers have a bitmap, which is their dictionary as it is.
        let hashed = name != "rows.parquet";
        assert_eq!(passed, if hashed { report.nodes } else { 0 }, "{name}");
        assert_eq!(parts > 1, hashed, "{name}");
        // Each section is read for its hash, and an index and its events again to be parsed.
        let file = Container::open(MemorySource::new(std::fs::read(&out).unwrap())).unwrap();
        let parsed = [OUT_INDEX, OUT_EVENTS, IN_INDEX, IN_EVENTS].map(|name| file.get(name));
        let parsed: u64 = parsed.iter().flatten().map(|entry| entry.len).sum();
        let (total, read, reads) = done("checking");
        assert_eq!(total, file.source().len() + parsed, "{name}");
        // Before a section there may be up to a page of nothing.
        let least = total - 4096 * checked.sections as u64;
        assert!(
            (least..=total).contains(&read) && reads > 10,
            "{name}: {read} of {total}"
        );
    }
}

#[test]
fn a_withdrawn_graph_leaves_the_file_in_the_way_as_it_was() {
    let dir = dir("withdrawn");
    let out = dir.path().join("g.eg");
    std::fs::write(&out, b"mine").expect("a file");
    let source = MemorySource::new(&b"1 2\n"[..]);
    let reader = TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited())
        .expect("an edge list");
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let job = Job::open(dir.path(), &spec("w"), &Silent).expect("a job");
    let memory = Memory::unlimited();
    let output = Output::File(&out);
    let provenance = Provenance::default();
    let withdrawn = write(
        &reader,
        &options,
        &memory,
        job.scratch(),
        &job,
        output,
        provenance,
        &Silent,
        &|| false,
    );
    assert!(
        matches!(withdrawn, Err(WriteError::Withdrawn)),
        "{withdrawn:?}"
    );
    let _ = job.fail(false);
    drop(job);
    assert_eq!(std::fs::read(&out).expect("the file"), b"mine");
    assert_eq!(names(dir.path()), ["g.eg"]);
}

/// A graph file is shared, and tells nothing of the folders of who built it: built from an
/// input named by its absolute path, as text, compressed text or Parquet, no byte of it holds
/// the name of the input's folder. The name of the input alone is there: of a folder of files
/// its own, and of a pattern its last part.
#[test]
fn a_graph_file_holds_the_name_of_its_input_and_no_folder() {
    /// The rows of the text of `source`.
    fn text<S: ByteSource + Sync>(source: S) -> TextReader<S> {
        TextReader::open_within(source, &TextOptions::default(), &Memory::unlimited()).unwrap()
    }
    /// The graph file built from `table`, the rows of the input `identity`.
    fn built(table: &impl EdgeTable, job: &Job, identity: Input, out: &Path) -> Vec<u8> {
        let about = Provenance {
            inputs: vec![identity],
            ..Provenance::default()
        };
        let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
        let (memory, scratch) = (Memory::unlimited(), job.scratch());
        let output = Output::File(out);
        write(
            table,
            &options,
            &memory,
            scratch,
            job,
            output,
            about,
            &Silent,
            &|| true,
        )
        .unwrap();
        std::fs::read(out).unwrap()
    }

    let dir = dir("a-folder-of-mine");
    let folder = dir.path().file_name().unwrap().to_str().unwrap();
    let parquet = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parquet/polars-zstd.parquet");
    let parquet = std::fs::read(parquet).unwrap();
    let options = ParquetOptions::default();
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    for (name, bytes) in [
        ("rows.txt", b"1 2\n2 3\n".to_vec()),
        ("rows.txt.gz", crate::support::gzip(b"1 2\n2 3\n")),
        ("rows.parquet", parquet.clone()),
    ] {
        let path = std::path::absolute(dir.path().join(name)).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let (source, identity) = open_input(&path).unwrap();
        let (memory, out) = (Memory::unlimited(), dir.path().join("g.eg"));
        let job = Job::open(dir.path(), &spec(name), &Silent).unwrap();
        let file = match name {
            "rows.txt" => built(&text(source), &job, identity, &out),
            "rows.txt.gz" => {
                let copy = job.plain_copy(&text(source), &memory, &Silent).unwrap();
                built(&text(copy.into_source().unwrap()), &job, identity, &out)
            }
            _ => {
                let table = ParquetTable::open(vec![source], &options, &memory).unwrap();
                built(&table, &job, identity, &out)
            }
        };
        assert!(holds(&file, name), "{name}");
        assert!(!holds(&file, folder), "{name}");
    }

    let moves = std::path::absolute(dir.path().join("moves-of-mine")).unwrap();
    std::fs::create_dir(&moves).unwrap();
    std::fs::write(moves.join("part-0.parquet"), parquet).unwrap();
    let pattern = moves.join("part-*.parquet");
    for (asked, name, folders) in [
        (&moves, "moves-of-mine", vec![folder]),
        (&pattern, "part-*.parquet", vec![folder, "moves-of-mine"]),
    ] {
        let (memory, out) = (Memory::unlimited(), dir.path().join("g.eg"));
        let (files, _held) = Dataset::find(asked, None, &memory).unwrap();
        let identity = files.identity(asked, &[], &memory).unwrap();
        let table = ParquetTable::open(files, &options, &memory).unwrap();
        let job = Job::open(dir.path(), &spec(name), &Silent).unwrap();
        let file = built(&table, &job, identity, &out);
        assert!(holds(&file, name), "{name}");
        for folder in folders {
            assert!(!holds(&file, folder), "{name}");
        }
    }
}

/// What a path holds for a build: nothing only where there is no file, the same graph
/// only for the same input and every parameter the same both ways (a weight column the
/// build of the file read and the new build does not is another graph).
#[test]
fn only_a_missing_path_holds_nothing() {
    let dir = dir("held");
    let input = dir.path().join("e.txt");
    let text = b"1 2 5\n";
    std::fs::write(&input, text).expect("an input");
    let (_, identity) = open_input(&input).expect("its identity");
    let weighted = TextOptions {
        weight: Some("3".into()),
        ..TextOptions::default()
    };
    let layout = |options: &TextOptions| {
        TextReader::open_within(MemorySource::new(&text[..]), options, &Memory::unlimited())
            .expect("an edge list")
            .layout()
            .clone()
    };
    let plain = build::parameters(&GraphOptions::default(), &layout(&TextOptions::default()));
    let parameters = build::parameters(&GraphOptions::default(), &layout(&weighted));
    assert_eq!(
        held(&dir.path().join("none.eg"), &identity, &parameters),
        Held::Nothing
    );
    assert_eq!(held(&input, &identity, &parameters), Held::NotOurs);
    assert_eq!(
        held(dir.path(), &identity, &parameters),
        Held::NotOurs,
        "a directory"
    );
    let out = dir.path().join("g.eg");
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &weighted,
        &Memory::unlimited(),
    )
    .expect("an edge list");
    let options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    let job = Job::open(dir.path(), &spec("h"), &Silent).expect("a job");
    let provenance = Provenance {
        inputs: vec![identity.clone()],
        ..Provenance::default()
    };
    let memory = Memory::unlimited();
    write(
        &reader,
        &options,
        &memory,
        job.scratch(),
        &job,
        Output::File(&out),
        provenance,
        &Silent,
        &|| true,
    )
    .expect("a graph");
    assert_eq!(held(&out, &identity, &parameters), Held::Same);
    assert_eq!(held(&out, &identity, &plain), Held::OtherGraph, "no weight");
    let elsewhere = Input {
        name: "f.txt".into(),
        ..identity.clone()
    };
    assert_eq!(held(&out, &elsewhere, &parameters), Held::OtherGraph);
    let directed = GraphOptions {
        directed: true,
        ..GraphOptions::default()
    };
    let other = build::parameters(&directed, &layout(&weighted));
    assert_eq!(held(&out, &identity, &other), Held::OtherGraph);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.path().join("locked.eg");
        std::fs::write(&locked, b"mine").expect("a file");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("mode");
        let readable = std::fs::File::open(&locked).is_ok();
        if !readable {
            assert_eq!(held(&locked, &identity, &parameters), Held::NotOurs);
        }
    }
}

#[test]
fn the_identity_sees_a_change_of_the_same_size_and_time() {
    let dir = dir("identity");
    let input = dir.path().join("e.txt");
    std::fs::write(&input, b"1,2\n2,3\n").expect("an input");
    let (_, first) = open_input(&input).expect("its identity");
    let time = std::fs::metadata(&input)
        .and_then(|m| m.modified())
        .expect("a time");
    std::fs::write(&input, b"1,2\n2,4\n").expect("the same size");
    let file = std::fs::File::options()
        .write(true)
        .open(&input)
        .expect("the file");
    file.set_modified(time).expect("the old time");
    let (_, second) = open_input(&input).expect("its identity");
    assert_eq!(
        (first.bytes, first.modified),
        (second.bytes, second.modified)
    );
    assert_ne!(first.digest, second.digest);
    assert_eq!(first.name, "e.txt", "the last part of the path alone");
    assert_eq!(
        open_input(&dir.path().join(".").join("e.txt"))
            .expect("again")
            .1
            .name,
        first.name
    );
}
