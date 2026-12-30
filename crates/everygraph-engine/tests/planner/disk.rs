// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a plan of a build says of its files against the files that the build writes
//! (`docs/ux-contract.md` P-5).

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;

use everygraph_core::{ByteSink, WriteError};
use everygraph_ingest::build::{Duplicates, Files, Room, Silent};
use everygraph_ingest::hooks::open_with_chunk;
use everygraph_ingest::ids::Scratch;
use everygraph_ingest::native::{self, Disk, Job, Output as To, Spec, Store};
use everygraph_oracle::scratch::Dir;

use super::builds::{Case, InputShape, Names, text_options};
use super::*;

/// The files that a job has on its disk, counted as they are written, renamed and removed: the
/// source of truth of these tests.
#[derive(Clone, Default)]
struct Watch(Arc<Mutex<Watched>>);

#[derive(Default)]
struct Watched {
    sizes: HashMap<String, u64>,
    /// The scratch and the graph file at once, now, at the most, and the most of their sum.
    now: [u64; 2],
    most: Files,
    /// The files at the cut of the build, and from there on the most beside them.
    at_cut: Option<[u64; 2]>,
    after_cut: Files,
    /// What was written to scratch and to the graph file.
    written: u64,
}

impl Watch {
    fn lock(&self) -> std::sync::MutexGuard<'_, Watched> {
        self.0.lock().unwrap()
    }
}

impl Watched {
    /// The file `name` has `bytes` bytes now.
    fn set(&mut self, name: &str, bytes: u64) {
        let at = usize::from(name.ends_with(".eg.partial"));
        let before = self.sizes.insert(name.to_owned(), bytes).unwrap_or(0);
        self.now[at] = self.now[at] - before + bytes;
        let Self { now, .. } = *self;
        let more = |files: Files, now: [u64; 2]| files.at(now[0], now[1]);
        self.most = more(self.most, now);
        if let Some(cut) = self.at_cut {
            let beside = [0, 1].map(|at| now[at].saturating_sub(cut[at]));
            self.after_cut = more(self.after_cut, beside);
        }
    }
}

/// A file of a [`Watch`], as `name`.
struct Seen<T> {
    file: T,
    name: String,
    watch: Watch,
    /// A spill, which is gone once it is dropped.
    spill: bool,
}

impl<T> Drop for Seen<T> {
    fn drop(&mut self) {
        if self.spill {
            self.watch.lock().set(&self.name, 0);
        }
    }
}

impl<S: ByteSource> ByteSource for Seen<S> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.file.read_at(offset, buf)
    }
}

impl ByteSink for Seen<everygraph_io::FileSink> {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.file.write_at(offset, data)?;
        let mut watched = self.watch.lock();
        watched.written += data.len() as u64;
        watched.set(&self.name, self.file.len());
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.file.set_len(len)?;
        self.watch.lock().set(&self.name, len);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        Ok(())
    }
}

impl Write for Seen<Vec<u8>> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.extend_from_slice(buf);
        let mut watched = self.watch.lock();
        watched.written += buf.len() as u64;
        watched.set(&self.name, self.file.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Scratch for Watch {
    type Source = Seen<MemorySource<Vec<u8>>>;
    type Writer = Seen<Vec<u8>>;

    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer> {
        let name = format!("{purpose} {}", self.lock().sizes.len());
        self.lock().set(&name, 0);
        Ok(Seen {
            file: Vec::new(),
            name,
            watch: self.clone(),
            spill: true,
        })
    }

    fn seal(&self, mut writer: Self::Writer) -> io::Result<Self::Source> {
        writer.spill = false;
        Ok(Seen {
            file: MemorySource::new(std::mem::take(&mut writer.file)),
            name: writer.name.clone(),
            watch: self.clone(),
            spill: true,
        })
    }
}

impl Store for Watch {
    type File = Seen<everygraph_io::FileSink>;
    type Source = <Disk as Store>::Source;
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
        let (file, name) = (Disk.create(path)?, path.display().to_string());
        self.lock().set(&name, 0);
        Ok(Seen {
            file,
            name,
            watch: self.clone(),
            spill: false,
        })
    }

    fn open(&self, path: &Path) -> io::Result<Self::Source> {
        Disk.open(path)
    }

    fn open_lookups(&self, path: &Path) -> io::Result<Self::Source> {
        Disk.open_lookups(path)
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)?;
        let [from, to] = [from, to].map(|path| path.display().to_string());
        let mut watched = self.lock();
        let bytes = watched.sizes.get(&from).copied().unwrap_or(0);
        watched.set(&from, 0);
        // The graph takes its name once all is written.
        if !from.ends_with(".eg.partial") {
            watched.set(&to, bytes);
        }
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        Disk.remove_file(path)?;
        self.lock().set(&path.display().to_string(), 0);
        Ok(())
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        Disk.remove_dir(path)
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        Disk.list(path)
    }
}

/// What a build took of its disks, and what its plan said before it, and at its cut.
struct Written {
    took: Files,
    said: Room,
    after_cut: Files,
    counted: Room,
    /// The bytes that were written, and the most scratch at once; then what the job says of each.
    wrote: [u64; 2],
    scratch: [u64; 2],
}

/// The build of `case` within `budget` bytes.
fn build_of(case: &Case, budget: u64) -> Written {
    let (text, input) = case.input();
    let machine = Machine {
        cores: threads(case.cores),
        ..machine()
    };
    let plan = planner::build(&input, &machine, &request(budget, Force::default())).unwrap();
    assert!(plan.fits(), "{case:?} at {budget}");
    let (plan, claim) =
        (plan.admit(&planner::process_ledger(budget, Pages::HEAP).unwrap())).unwrap();
    let reader = open_with_chunk(
        MemorySource::new(&text[..]),
        &text_options(&text),
        case.block,
    );
    let reader = reader.unwrap();
    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), "disk-of-a-build");
    let watch = Watch::default();
    let spec = Spec {
        operation: "ingest",
        ..Spec::default()
    };
    let job = Job::open_in(watch.clone(), held.path(), &spec, &Silent).unwrap();
    let counted = OnceLock::new();
    let at_cut = |room: &Room| {
        let mut watched = watch.lock();
        watched.at_cut = Some(watched.now);
        counted.set(*room).unwrap();
        Ok(())
    };
    let checkpoint = planner::Checkpoint::new(&plan, &claim, &Silent).with_disks(&at_cut);
    native::write(
        &reader,
        plan.options(),
        &Memory::from(Arc::clone(&claim)),
        &watch,
        &job,
        To::File(&held.path().join("g.eg")),
        Provenance::default(),
        &checkpoint,
        &|| true,
    )
    .unwrap_or_else(|e| panic!("{case:?} at {budget}: {e:?} {:?}", checkpoint.refusal()));
    let watched = watch.lock();
    Written {
        took: watched.most,
        said: plan.room_on_disk(),
        after_cut: watched.after_cut,
        counted: counted.into_inner().unwrap(),
        wrote: [
            watched.written,
            job.wrote().iter().map(|phase| phase.bytes).sum(),
        ],
        scratch: [watched.most.scratch, job.most_scratch()],
    }
}

/// The scratch of a build and its graph file take no less than the least that its plan says before
/// it reads and at its cut, no more than the most, and about what it says is likely: of integers in
/// a bitmap, of others and of text, with columns, with rows that are merged, with the types of each
/// row, undirected and directed, in memory and with its items on disk. The source of truth is each
/// byte that the job has on its disk ([`Watch`]). A file that the plan leaves out breaks the most:
/// the copy that keeps the dictionary, the values of the columns until they are in the graph, the
/// items, the lists of the other direction. A plan that takes two files that are never there
/// together for one moment breaks what is likely.
///
/// The job says as many bytes written as there were, and as many of scratch at once, but for its
/// manifest and the head of the graph, which are written again. It fails when the runs of the
/// identifiers, or the files of a phase that are gone when it ends, are left out.
#[test]
fn the_files_of_a_build_take_what_its_plan_says() {
    let columns = InputShape {
        weight: true,
        time: true,
        ..InputShape::PLAIN
    };
    let merged = |duplicates| InputShape {
        duplicates,
        ..InputShape::PLAIN
    };
    let summed = InputShape {
        weight: true,
        ..merged(Duplicates::Sum)
    };
    let long = Names::Text {
        long: u64::MAX,
        pad: 40,
    };
    // Its identifiers, what it stores, and whether it is directed, with its in-lists.
    for (names, shape, directed, in_adjacency) in [
        (Names::INTEGERS, InputShape::PLAIN, false, false),
        (Names::INTEGERS, columns, true, true),
        (Names::INTEGERS, columns, true, false),
        (Names::INTEGERS, merged(Duplicates::Collapse), true, true),
        (Names::Integers { from: 1 << 40 }, summed, false, false),
        (Names::Spread { step: 60 }, columns, false, false),
        (Names::TEXT, InputShape::PLAIN, true, true),
        (long, summed, true, true),
        (Names::TypesOfRows(3), columns, true, true),
    ] {
        let case = Case {
            rows: 200_000,
            nodes: 40_000,
            block: 1 << 19,
            directed,
            in_adjacency,
            names,
            shape,
            cores: 1,
        };
        for (cores, budget) in [(1, 1 << 30), (1, 28 << 20), (4, 1 << 30), (4, 48 << 20)] {
            let case = Case { cores, ..case };
            let written = build_of(&case, budget);
            for (what, [took, said]) in [("wrote", written.wrote), ("held", written.scratch)] {
                let again = (took / 50).max(64 << 10);
                assert!(
                    took.abs_diff(said) <= again,
                    "{case:?} at {budget} {what} {took}: {said}"
                );
            }
            let of = [
                ("before", written.took, written.said),
                ("at the cut", written.after_cut, written.counted),
            ];
            for (when, took, said) in of {
                let what = format!("{case:?} at {budget}, {when}: {took:?} of {said:?}");
                let most = said.most.unwrap();
                let each = |f: Files| [f.scratch, f.output, f.both];
                let within = |low: Files, high: Files| {
                    (each(low).iter().zip(each(high))).all(|(&low, high)| low <= high)
                };
                assert!(within(said.least, took), "{what}");
                assert!(within(took, most), "{what}");
                assert!(most.both <= most.scratch + most.output, "{what}");
                // In tenths, and beside them what the budget holds of the items more or less.
                let near = |said: u64, took: u64, [low, high]: [u64; 2]| {
                    let slack = 10 << 20;
                    10 * said + slack >= low * took && 10 * said <= high * took + slack
                };
                // On more threads each has a table of the identifiers, as full as its blocks make
                // it.
                let of_scratch = match (when, cores) {
                    ("before", 1) => [8, 15],
                    ("before", _) => [8, 30],
                    _ => [10, 11],
                };
                assert!(
                    near(said.likely.scratch, took.scratch, of_scratch),
                    "{what}"
                );
                assert!(near(said.likely.output, took.output, [9, 12]), "{what}");
            }
        }
    }
}
