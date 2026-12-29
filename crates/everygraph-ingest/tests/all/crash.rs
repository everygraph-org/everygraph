// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An ALICE-style crash model of a job (Pillai et al., OSDI'14; `CrashMonkey`, Mohan et
//! al., OSDI'18): a whole build runs on a [`Store`] that records every operation that
//! reaches the file system, the manifest, the kept files, the partial graph and
//! `persist` included. For every prefix of that record, every state a crash may leave
//! is rebuilt, and a new run of the same job starts from it.
//!
//! What a crash may leave, the model of a file system that keeps no order it was not
//! asked for: every operation that a later sync covers is there (a file's data by a
//! sync of the file, a name by a sync of its directory); of the others, any subset is
//! there, in program order, and a write may be there only in part.
//!
//! What must hold in every crash state: `out.eg` is absent or the whole graph (C-1);
//! a manifest is whole; and the next run completes with the graph of an uninterrupted
//! run, and leaves only `out.eg` (R-8, C-9).

#![cfg(all(feature = "native", not(miri)))]

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use everygraph_core::{
    ByteSink, ByteSource, Memory, MemorySource, ReadError, WriteError as SinkError, par, widen,
};
use everygraph_format::container::{Input, Provenance};

use everygraph_ingest::build::{BuildOptions, GraphOptions, Silent};
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::native::*;
use everygraph_ingest::text::{TextOptions, TextReader};

/// An operation that reaches the file system. A name lives in its parent directory.
#[derive(Clone, Debug)]
enum Op {
    Mkdir(PathBuf),
    /// A new name for inode `.1`, or an existing name whose file is emptied.
    Create(PathBuf, u64, bool),
    Write(u64, u64, Vec<u8>),
    SetLen(u64, u64),
    SyncFile(u64),
    Rename(PathBuf, PathBuf),
    SyncDir(PathBuf),
    Unlink(PathBuf),
    Rmdir(PathBuf),
}

fn parent(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

impl Op {
    /// Whether `sync` makes this operation durable: a sync of the inode for its bytes, a
    /// sync of the parent directory for a name.
    fn covered_by(&self, sync: &Self) -> bool {
        match (self, sync) {
            (
                Self::Write(i, ..) | Self::SetLen(i, _) | Self::Create(_, i, false),
                Self::SyncFile(j),
            ) => i == j,
            (
                Self::Create(p, _, true) | Self::Mkdir(p) | Self::Unlink(p) | Self::Rmdir(p),
                Self::SyncDir(d),
            ) => parent(p) == *d,
            (Self::Rename(a, b), Self::SyncDir(d)) => parent(a) == *d && parent(b) == *d,
            _ => false,
        }
    }
}

/// The file system: directories, names and the bytes of each inode.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Image {
    dirs: BTreeSet<PathBuf>,
    names: BTreeMap<PathBuf, u64>,
    inodes: BTreeMap<u64, Vec<u8>>,
}

impl Image {
    /// Applies `op`; a write survives in part when `torn`.
    fn apply(&mut self, op: &Op, torn: bool) {
        match op {
            Op::Mkdir(p) => {
                self.dirs.insert(p.clone());
            }
            Op::Create(p, ino, _) => {
                self.names.insert(p.clone(), *ino);
                self.inodes.insert(*ino, Vec::new());
            }
            Op::Write(ino, at, bytes) => {
                let bytes = if torn {
                    &bytes[..bytes.len() / 2]
                } else {
                    bytes
                };
                let file = self.inodes.entry(*ino).or_default();
                let at = usize::try_from(*at).unwrap();
                if file.len() < at + bytes.len() {
                    file.resize(at + bytes.len(), 0);
                }
                file[at..at + bytes.len()].copy_from_slice(bytes);
            }
            Op::SetLen(ino, len) => {
                let file = self.inodes.entry(*ino).or_default();
                file.resize(usize::try_from(*len).unwrap(), 0);
            }
            Op::Rename(a, b) => {
                if let Some(ino) = self.names.remove(a) {
                    self.names.insert(b.clone(), ino);
                }
            }
            Op::Unlink(p) => {
                self.names.remove(p);
            }
            Op::Rmdir(p) => {
                self.dirs.remove(p);
            }
            Op::SyncFile(_) | Op::SyncDir(_) => {}
        }
    }

    fn read(&self, path: &Path) -> Option<&Vec<u8>> {
        self.inodes.get(self.names.get(path)?)
    }

    /// The directories under the root, and every name.
    fn listing(&self) -> Vec<PathBuf> {
        let root = root();
        let dirs = self.dirs.iter().filter(|d| **d != root);
        dirs.chain(self.names.keys()).cloned().collect()
    }
}

#[derive(Debug, Default)]
struct Live {
    image: Image,
    log: Vec<Op>,
    next: u64,
}

/// A [`Store`] in memory that records what it does.
#[derive(Clone, Debug, Default)]
struct Model(Arc<Mutex<Live>>);

impl Model {
    fn from_image(image: Image) -> Self {
        let next = image.inodes.keys().max().map_or(0, |i| i + 1);
        Self(Arc::new(Mutex::new(Live {
            image,
            log: Vec::new(),
            next,
        })))
    }

    fn live(&self) -> std::sync::MutexGuard<'_, Live> {
        self.0.lock().unwrap()
    }

    fn record(&self, op: Op) {
        let mut live = self.live();
        live.image.apply(&op, false);
        live.log.push(op);
    }

    fn no_entry() -> io::Error {
        io::Error::from(io::ErrorKind::NotFound)
    }
}

#[derive(Debug)]
struct ModelFile {
    model: Model,
    ino: u64,
}

impl ByteSource for ModelFile {
    fn len(&self) -> u64 {
        let live = self.model.live();
        widen(live.image.inodes.get(&self.ino).map_or(0, Vec::len))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let live = self.model.live();
        let file = live.image.inodes.get(&self.ino).map_or(&[][..], |f| f);
        MemorySource::new(file).read_at(offset, buf)
    }
}

impl ByteSink for ModelFile {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), SinkError> {
        self.model
            .record(Op::Write(self.ino, offset, data.to_vec()));
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), SinkError> {
        self.model.record(Op::SetLen(self.ino, len));
        Ok(())
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        self.model.record(Op::SyncFile(self.ino));
        Ok(())
    }
}

impl Store for Model {
    type File = ModelFile;
    type Source = MemorySource<Vec<u8>>;
    type Lock = ();

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        if self.live().image.dirs.contains(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.record(Op::Mkdir(path.to_path_buf()));
        Ok(())
    }

    fn owned(&self, path: &Path) -> bool {
        self.live().image.dirs.contains(path)
    }

    fn lock(&self, path: &Path) -> io::Result<Option<()>> {
        self.create(path)?;
        Ok(Some(()))
    }

    fn create(&self, path: &Path) -> io::Result<ModelFile> {
        let (ino, new) = {
            let mut live = self.live();
            if !live.image.dirs.contains(&parent(path)) {
                return Err(Self::no_entry());
            }
            match live.image.names.get(path) {
                Some(&ino) => (ino, false),
                None => {
                    live.next += 1;
                    (live.next, true)
                }
            }
        };
        self.record(Op::Create(path.to_path_buf(), ino, new));
        Ok(ModelFile {
            model: self.clone(),
            ino,
        })
    }

    fn open(&self, path: &Path) -> io::Result<Self::Source> {
        let live = self.live();
        let bytes = live.image.read(path).ok_or_else(Self::no_entry)?;
        Ok(MemorySource::new(bytes.clone()))
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        if !self.live().image.names.contains_key(from) {
            return Err(Self::no_entry());
        }
        self.record(Op::Rename(from.to_path_buf(), to.to_path_buf()));
        self.record(Op::SyncDir(parent(to)));
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if !self.live().image.names.contains_key(path) {
            return Err(Self::no_entry());
        }
        self.record(Op::Unlink(path.to_path_buf()));
        Ok(())
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let live = self.live();
        let full = live.image.names.keys().any(|n| n.starts_with(path));
        drop(live);
        if full {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        self.record(Op::Rmdir(path.to_path_buf()));
        Ok(())
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        let live = self.live();
        if !live.image.dirs.contains(path) {
            return Err(Self::no_entry());
        }
        Ok(live
            .image
            .names
            .keys()
            .filter(|n| n.parent() == Some(path))
            .filter_map(|n| n.file_name()?.to_str().map(str::to_owned))
            .collect())
    }
}

const TEXT: &str = "user-1 user-2\nuser-2 user-3\nuser-3 user-1\nhub user-1\nhub user-2\n\
                    user-1 user-2\nhub hub\nleaf-1 hub\nleaf-2 hub\n";

fn root() -> PathBuf {
    PathBuf::from("/r")
}

/// Runs the job of [`TEXT`] to `/r/out.eg` on `model`, as a run of the command does; of
/// its gzip file when `compressed`, through the job's plain copy.
fn run(model: &Model, compressed: bool) -> Result<(), WriteError> {
    let text = if compressed {
        crate::support::gzip(TEXT.as_bytes())
    } else {
        TEXT.as_bytes().to_vec()
    };
    let open = |text: MemorySource<Vec<u8>>| {
        TextReader::open_within(text, &TextOptions::default(), &Memory::unlimited()).unwrap()
    };
    let mut reader = open(MemorySource::new(text));
    let mut options = BuildOptions::new(GraphOptions::default(), NonZeroUsize::MIN);
    options.graph.directed = true;
    let spec = Spec {
        operation: "ingest",
        input: Input {
            name: "/r/edges.txt".into(),
            bytes: widen(TEXT.len()),
            ..Input::default()
        },
        output: "/r/out.eg".into(),
        parameters: BTreeMap::new(),
        call: Call::default(),
        budget_bytes: u64::MAX,
        threads: 1,
    };
    let job = Job::open_in(model.clone(), &root(), &spec, &Silent)?;
    // A small budget: few dictionary workers, each run quick.
    let memory = Memory::from(Arc::new(everygraph_core::Budget::new(32 << 20)));
    let out = root().join("out.eg");
    if compressed {
        let copy = job.plain_copy(&reader, &memory, &Silent)?;
        reader = open(copy.into_source().expect("a copy on a disk"));
    }
    let outcome = write(
        &reader,
        &options,
        &memory,
        &MemoryScratch,
        &job,
        Output::File(&out),
        Provenance::default(),
        &Silent,
        &|| true,
    );
    if outcome.is_err() {
        let _ = job.fail(false);
    }
    outcome.map(drop)
}

/// A file system with `/r` and the input, durable.
fn start() -> Image {
    let mut image = Image::default();
    image.dirs.insert(root());
    image
}

/// Every state a crash after the first `k` operations of `log` may leave on `base`,
/// as [`super`] says. Subsets of more than `MAX_PENDING` operations are sampled.
fn crash_states(base: &Image, log: &[Op], k: usize) -> Vec<Image> {
    const MAX_PENDING: usize = 10;
    let ops = &log[..k];
    let syncs: Vec<(usize, &Op)> = ops
        .iter()
        .enumerate()
        .filter(|(_, o)| matches!(o, Op::SyncFile(_) | Op::SyncDir(_)))
        .collect();
    let durable: Vec<bool> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| {
            matches!(op, Op::SyncFile(_) | Op::SyncDir(_))
                || syncs.iter().any(|&(j, s)| j > i && op.covered_by(s))
        })
        .collect();
    let pending: Vec<usize> = (0..k).filter(|&i| !durable[i]).collect();
    let mut subsets: Vec<Vec<bool>> = Vec::new();
    if pending.len() <= MAX_PENDING {
        for mask in 0_u32..1 << pending.len() {
            subsets.push((0..pending.len()).map(|b| mask >> b & 1 == 1).collect());
        }
    } else {
        // All, none, each one alone, all but each one.
        let n = pending.len();
        subsets.push(vec![true; n]);
        subsets.push(vec![false; n]);
        for b in 0..n {
            subsets.push((0..n).map(|c| c == b).collect());
            subsets.push((0..n).map(|c| c != b).collect());
        }
    }
    let build = |keep: &[bool], torn: Option<usize>| {
        let mut image = base.clone();
        for (i, op) in ops.iter().enumerate() {
            let at = pending.iter().position(|&p| p == i);
            if at.is_none_or(|a| keep[a]) {
                image.apply(op, torn == Some(i));
            }
        }
        image
    };
    let mut states: Vec<Image> = subsets.iter().map(|keep| build(keep, None)).collect();
    // A pending write that survives in part, alone among the pending operations.
    for (a, &i) in pending.iter().enumerate() {
        if matches!(ops[i], Op::Write(..)) {
            let keep: Vec<bool> = (0..pending.len()).map(|b| b == a).collect();
            states.push(build(&keep, Some(i)));
        }
    }
    states.sort();
    states.dedup();
    states
}

#[test]
fn every_crash_state_of_a_job_continues_to_the_same_graph() {
    // Thousands of small runs, each of one thread: on more they spend their time waking others.
    par::with_threads(NonZeroUsize::MIN, || {
        // The manifest at the start and at two checkpoints, and once the plain copy is written.
        for (compressed, manifests) in [(false, 3), (true, 4)] {
            continues_from_every_crash_state(compressed, manifests);
        }
    })
    .unwrap();
}

fn continues_from_every_crash_state(compressed: bool, kept: usize) {
    let clean = Model::from_image(start());
    run(&clean, compressed).expect("a clean run");
    let (reference, log, end) = {
        let live = clean.live();
        let out = live.image.read(&root().join("out.eg")).unwrap().clone();
        (out, live.log.clone(), live.image.listing())
    };
    assert_eq!(
        end,
        [root().join("out.eg")],
        "a clean run leaves the graph alone"
    );
    let manifests = log
        .iter()
        .filter(|o| matches!(o, Op::Rename(_, b) if b.ends_with("manifest.json")))
        .count();
    assert_eq!(manifests, kept, "manifests written");
    // A state is tried once: that of a crash before an operation is also one of the states
    // after it, without it.
    let mut tried = BTreeSet::new();
    for k in 0..=log.len() {
        for image in crash_states(&start(), &log, k) {
            if !tried.insert(image.clone()) {
                continue;
            }
            if let Some(out) = image.read(&root().join("out.eg")) {
                assert_eq!(out, &reference, "k = {k}: a damaged graph took its name");
            }
            for (name, _) in image
                .names
                .iter()
                .filter(|(n, _)| n.ends_with("manifest.json"))
            {
                let bytes = image.read(name).unwrap();
                assert!(
                    serde_json::from_slice::<serde_json::Value>(bytes).is_ok(),
                    "k = {k}: a torn manifest"
                );
            }
            let again = Model::from_image(image);
            if again
                .live()
                .image
                .names
                .contains_key(&root().join("out.eg"))
            {
                // The command refuses an output in the way; the graph there is whole.
                continue;
            }
            run(&again, compressed)
                .unwrap_or_else(|e| panic!("k = {k}: the next run failed: {e:?}"));
            let live = again.live();
            assert_eq!(
                live.image.read(&root().join("out.eg")),
                Some(&reference),
                "k = {k}: the next run made another graph"
            );
            assert_eq!(
                live.image.listing(),
                [root().join("out.eg")],
                "k = {k}: scratch left"
            );
        }
    }
    let states = tried.len();
    assert!(states > log.len(), "{states} crash states");
    #[expect(
        clippy::print_stderr,
        reason = "the size of the model is the test's report"
    )]
    {
        eprintln!("{} operations, {states} crash states", log.len());
    }
}

/// The same model, with a phase's kept file damaged after the crash: the run sees it
/// (R-7) and makes that phase again.
#[test]
fn a_damaged_kept_file_is_made_again() {
    let model = Model::from_image(start());
    run(&model, false).unwrap();
    let log = model.live().log.clone();
    let reference = model
        .live()
        .image
        .read(&root().join("out.eg"))
        .unwrap()
        .clone();
    // The state just after the manifest names the dictionary.
    let named = log
        .iter()
        .enumerate()
        .filter(
            |(_, o)| matches!(o, Op::SyncDir(d) if d.to_string_lossy().contains(".everygraph-")),
        )
        .nth(1)
        .unwrap()
        .0;
    let mut image = start();
    log[..=named].iter().for_each(|op| image.apply(op, false));
    let dir = image
        .dirs
        .iter()
        .find(|d| d.to_string_lossy().contains(".everygraph-"))
        .unwrap()
        .clone();
    let blocks = *image.names.get(&dir.join("blocks")).unwrap();
    image.inodes.get_mut(&blocks).unwrap()[0] ^= 1;
    let again = Model::from_image(image);
    run(&again, false).unwrap();
    assert_eq!(
        again.live().image.read(&root().join("out.eg")),
        Some(&reference)
    );
}
