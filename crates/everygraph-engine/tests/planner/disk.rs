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

use super::builds::{Case, InputShape, Names, input_of, mixed, text_options};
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
    /// The spills that are gone, in their order.
    gone: Vec<String>,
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
            let mut watched = self.watch.lock();
            watched.set(&self.name, 0);
            watched.gone.push(std::mem::take(&mut self.name));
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
    /// The spills in the order in which they were given back.
    gone: Vec<String>,
}

/// The build of `input`, made of `text` in blocks of `block` bytes, within `budget` bytes on
/// `cores` threads, in a directory of `test`: the tests of one process run at once.
fn build_of(
    test: &str,
    (text, input): &(Vec<u8>, BuildInput),
    block: usize,
    on: (usize, u64),
) -> Written {
    let (cores, budget) = on;
    let machine = Machine {
        cores: threads(cores),
        ..machine()
    };
    let plan = planner::build(input, &machine, &request(budget, Force::default())).unwrap();
    assert!(plan.fits(), "on {on:?}");
    let (plan, claim) =
        (plan.admit(&planner::process_ledger(budget, Pages::HEAP).unwrap())).unwrap();
    let reader = open_with_chunk(MemorySource::new(&text[..]), &text_options(text), block);
    let reader = reader.unwrap();
    let held = Dir::new(env!("CARGO_TARGET_TMPDIR"), &format!("disk-{test}"));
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
    .unwrap_or_else(|e| panic!("on {on:?}: {e:?} {:?}", checkpoint.refusal()));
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
        gone: watched.gone.clone(),
    }
}

/// Whether each of the figures of `low` is at most that of `high`.
fn within(low: Files, high: Files) -> bool {
    let each = |files: Files| [files.scratch, files.output, files.both];
    (each(low).iter().zip(each(high))).all(|(&low, high)| low <= high)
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
/// identifiers, or the files of a phase that are gone when it ends, are left out. How often each
/// entry is there is given back before the columns are copied: it fails when that file waits for
/// them.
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
        (Names::Wide { types: 0 }, columns, false, false),
        (Names::Wide { types: 2 }, InputShape::PLAIN, true, true),
    ] {
        let of = Case {
            rows: 200_000,
            nodes: 40_000,
            block: 1 << 19,
            directed,
            in_adjacency,
            names,
            shape,
            cores: 1,
        };
        let input = of.input();
        for (cores, budget) in [(1, 1 << 30), (1, 28 << 20), (4, 1 << 30), (4, 48 << 20)] {
            let case = Case { cores, ..of };
            let written = build_of("said", &input, case.block, (cores, budget));
            for (what, [took, said]) in [("wrote", written.wrote), ("held", written.scratch)] {
                let again = (took / 50).max(64 << 10);
                assert!(
                    took.abs_diff(said) <= again,
                    "{case:?} at {budget} {what} {took}: {said}"
                );
            }
            let gone = |purpose| (written.gone.iter()).position(|name| name.starts_with(purpose));
            if let (Some(counts), Some(column)) = (gone("multiplicities"), gone("column")) {
                assert!(counts < column, "{case:?} at {budget}: {:?}", written.gone);
            }
            let of = [
                ("before", written.took, written.said),
                ("at the cut", written.after_cut, written.counted),
            ];
            for (when, took, said) in of {
                let what = format!("{case:?} at {budget}, {when}: {took:?} of {said:?}");
                let most = said.most.unwrap();
                assert!(within(said.least.get(), took), "{what}");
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

/// The scratch that is likely has the runs of every worker that collects the identifiers: it is
/// from nine tenths of the scratch of a build to twice that, whether its tables of them are full
/// again and again, or once, or never. The source of truth is each byte that the job has on its disk
/// ([`Watch`]), at the least budget of four and of eight threads, and above it. It fails when the
/// plan has fewer workers than a budget makes.
#[test]
fn the_scratch_that_is_likely_has_the_runs_of_every_worker() {
    let case = Case {
        rows: 400_000,
        nodes: 100_000,
        block: 1 << 19,
        directed: true,
        in_adjacency: true,
        names: Names::TEXT,
        shape: InputShape::PLAIN,
        cores: 1,
    };
    let input = case.input();
    let budgets = [(4, 35), (4, 70), (8, 54), (8, 67), (8, 108)];
    let of = budgets.map(|(cores, mib)| {
        let written = build_of("runs", &input, case.block, (cores, mib << 20));
        [written.took.scratch, written.said.likely.scratch]
    });
    let near = |&[took, said]: &[u64; 2]| 10 * said >= 9 * took && said <= 2 * took;
    assert!(of.iter().all(near), "on {budgets:?}: {of:?}");
}

/// The least that a plan says of the files of a build is written whatever the rows are, before the
/// read, of a sample that saw all of them or their start, and at the cut. The inputs are those that
/// take less than others of as many rows: integers of 64 bits, with and without types; addresses,
/// each also in capitals; neighbours that are near; rows that are loops; long names; rows so few
/// that the buffers have their columns; and rows that are ten times as long where no sample reads
/// them. The source of truth is each byte that the job has on its disk ([`Watch`]). It fails when
/// the least counts rows that no sample read, an identifier that comes again, a byte for a key that
/// has none, the likely bytes of an entry, a loop, what a buffer holds, or the sections of a
/// dictionary more than twice while they are copied; and when it counts next to nothing.
#[test]
fn the_least_that_a_plan_says_of_its_files_is_written() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions};
    const ROWS: u64 = 120_000;
    let of = |row: u64, end: u64| mixed(2 * row + end) % 40_000;
    let wide = |types| {
        let case = Case {
            rows: ROWS,
            nodes: 40_000,
            block: 1 << 19,
            directed: true,
            in_adjacency: true,
            names: Names::Wide { types },
            shape: InputShape::PLAIN,
            cores: 1,
        };
        case.input().0
    };
    let lines = |rows, header: &str, row: &dyn Fn(u64) -> String| {
        let rows = (0..rows).map(row).map(|row| row + "\n");
        (header.to_owned() + &rows.collect::<String>()).into_bytes()
    };
    let addresses = lines(ROWS, "", &|i| {
        let address = |end| {
            let digits = format!("{:040x}", mixed(of(i, end)));
            match (i + end) % 2 {
                0 => digits.to_uppercase(),
                _ => digits,
            }
        };
        format!("0x{} 0x{}", address(0), address(1))
    });
    let near = lines(ROWS, "", &|i| {
        let from = of(i, 0);
        format!("{from} {}", from + 1 + mixed(i) % 9)
    });
    let loops = lines(ROWS, "source target weight\n", &|i| match i % 2 {
        0 => format!("{} {} 0.5", 7_000_000_000 + i, 7_000_000_000 + i),
        _ => format!("{} {} 0.5", i % 8, 8 + i % 16),
    });
    let few = lines(4_000, "source target weight time\n", &|i| {
        format!("{} {} 0.5 7", of(i, 0), of(i, 1))
    });
    let names = lines(ROWS, "", &|i| {
        let name = |end| format!("{:0200x}", mixed(of(i, end)));
        format!("{} {}", name(0), name(1))
    });
    // A sample of blocks of 512 KiB reads the first rows and those in the middle of the text.
    let grown = lines(ROWS, "source target weight time note\n", &|i| {
        let is_seen = i < 30_000 || (51_000..96_000).contains(&i);
        let note = "x".repeat(if is_seen { 1 } else { 200 });
        format!("{} {} 0.5 7 {note}", of(i, 0), of(i, 1))
    });
    // With the tenths of the scratch that the least is, of a sample that saw every row: next to
    // nothing for neighbours that are near and for columns that the buffers may hold.
    for (what, text, tenths) in [
        ("integers", wide(0), 4),
        ("integers with types", wide(5), 9),
        ("addresses", addresses, 5),
        ("near", near, 0),
        ("loops", loops, 4),
        ("few", few, 0),
        ("names", names, 9),
        ("grown", grown, 0),
    ] {
        const WHOLE: usize = 64 << 20;
        for (directed, block, on) in [
            (true, 1 << 19, (1, 1 << 30)),
            (true, 1 << 19, (2, 40 << 20)),
            (false, 1 << 19, (2, 40 << 20)),
            (false, WHOLE, (1, 1 << 30)),
        ] {
            let graph = GraphOptions {
                directed,
                ..GraphOptions::default()
            };
            let input = input_of(&text, block, BuildOptions::new(graph, threads(1)));
            let written = build_of("least", &(text.clone(), input), block, on);
            let least = [written.said, written.counted].map(|room| room.least.get());
            let said = format!(
                "{what}, directed {directed}, blocks of {block}, on {on:?}: {least:?} of {:?} \
                 and {:?}",
                written.took, written.after_cut
            );
            assert!(within(least[0], written.took), "{said}");
            assert!(within(least[1], written.after_cut), "{said}");
            if block == WHOLE {
                let of_all = tenths * written.took.scratch;
                assert!(10 * least[0].scratch >= of_all, "{said}");
            }
        }
    }
}
