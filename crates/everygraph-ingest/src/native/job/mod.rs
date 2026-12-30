// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A job that stops and continues (`docs/ux-contract.md` § 5): its scratch directory
//! `.everygraph-ID`, the manifest that names the phases kept there, and the checks of
//! R-7 that decide what a new run of the same job uses.
//!
//! # The protocol
//!
//! A later run trusts the directory only through these steps, in this order, so that a
//! crash at any moment leaves a state that the next run reads correctly. The model in
//! `tests/all/crash.rs` replays every crash state of every step, ALICE-style.
//!
//! 1. A kept file is written and synced before a manifest names it.
//! 2. The manifest is written to `manifest.json.tmp`, synced, and renamed over
//!    `manifest.json` by [`everygraph_io::persist`], which then syncs the directory. So
//!    a manifest is always whole, the old one or the new one, and the files it names in
//!    the directory are durable entries.
//! 3. A run uses a kept file only once its size and hash match the manifest (R-7).
//! 4. On success the kept files are removed, then the manifest, then the directory;
//!    then the graph takes its name. A crash in between leaves a manifest that names
//!    missing files, or no manifest, and the next run starts again.
//!
//! The plain copy of a compressed input is kept so as soon as it is written, by a manifest
//! that names it beside the phases: it is no finished phase, and it is the first of the
//! files of `identifiers` once that is kept.
//!
//! A directory with no manifest and no live owner holds nothing a run can use: the
//! next run of a job whose name it has takes it over.

mod hash;
mod manifest;
mod stale;
mod store;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use everygraph_core::{ByteSink, ByteSource, Memory, MemoryKind, Reservation, widen};
use everygraph_format::container::Input;
use everygraph_io::now_ns;
use hash::graph_hash;
use manifest::{report_json, report_of, usable};
use serde_json::{Map, Value, json};
pub use stale::{StaleScratch, left, others};
pub use store::{Disk, Locked, ReadBack, Store};
use xxhash_rust::xxh3::Xxh3;

use super::metered::Taken;
use super::{JobScratch, WriteError, io_error};
use crate::build::{BuildError, BuildPhase, KeyCounts, Keys, Progress, Report};
use crate::ids::Dictionary;
use crate::text::{PlainCopy, SCRATCH_IN_MEMORY, TextReader};

/// The version of the algorithm of each phase whose output a job keeps (R-4, R-7).
/// Raise one when a change makes that phase write other bytes, or read its kept files
/// otherwise: a run then makes the phase again instead of using what an older
/// Everygraph kept.
const VERSIONS: [(BuildPhase, u64); 3] = [
    (BuildPhase::Reading, 1),
    (BuildPhase::Identifiers, 5),
    (BuildPhase::Building, 3),
];

const MANIFEST: &str = "manifest.json";
const MANIFEST_TMP: &str = "manifest.json.tmp";
const LOCK: &str = "lock";
/// The fingerprint of the run that holds [`LOCK`], beside it: Windows lets no other
/// process read a locked file.
const HOLDER: &str = "holder";
/// The digest of each block's identifiers ([`Keys::blocks`]).
const BLOCKS: &str = "blocks";
/// The plain copy of a compressed input.
const PLAIN: &str = "plain";

/// The plain copy of a compressed input, as a job gives it ([`Job::plain_copy`]).
#[derive(Debug)]
pub enum Copied<S> {
    /// The whole copy.
    Whole(PlainCopy<S>),
    /// None: the job's directory is on a file system held in memory, and the budget does
    /// not hold a copy of this many bytes there.
    TooLarge(u64),
}

impl<S> Copied<S> {
    /// The copy's text; `None` where the budget does not hold it.
    pub fn into_source(self) -> Option<S> {
        match self {
            Self::Whole(copy) => Some(copy.into_source()),
            Self::TooLarge(_) => None,
        }
    }
}

/// How a job was asked for: what names it (R-4) and what its manifest records (R-5).
/// The default names no input, no output and no parameter: a job of a test or a tool.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    /// `ingest`.
    pub operation: &'static str,
    /// The input's identity ([`super::open_input`]), but its name is the whole canonical
    /// path.
    pub input: Input,
    /// The destination: a canonical path, or the words a caller uses when it decides
    /// later.
    pub output: String,
    /// Every parameter that changes what a phase writes ([`crate::build::parameters`]).
    pub parameters: BTreeMap<String, String>,
    /// The call, as the stop block and the `old-scratch` warning quote it.
    pub call: Call,
    /// The memory budget of this run.
    pub budget_bytes: u64,
    /// The threads of this run.
    pub threads: usize,
}

/// The same job asked for on each surface (`docs/ux-contract.md` § 5.4, `resume`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    /// `eg.read("transfers.parquet", …)`.
    pub python: String,
    /// `everygraph ingest transfers.parquet …`.
    pub command: String,
}

impl Spec {
    /// The job's fingerprint (R-4): XXH3-128 of the operation, the input's path, the
    /// output and the parameters. Not the input's identity, the phases' versions, the
    /// budget or the threads: those are checked against the manifest (R-7).
    #[must_use]
    pub fn fingerprint(&self) -> u128 {
        super::fingerprint(&self.parts())
    }

    /// The job's identifier in events, documents and stop blocks (G-19): [`super::job_id`]
    /// of the parts of its [`Spec::fingerprint`].
    #[must_use]
    pub fn job_id(&self) -> String {
        super::job_id(&self.parts())
    }

    fn parts(&self) -> Vec<String> {
        let mut parts = vec![
            self.operation.to_owned(),
            self.input.name.clone(),
            self.output.clone(),
        ];
        parts.extend(self.parameters.iter().map(|(k, v)| format!("{k}={v}")));
        parts
    }
}

/// Why kept work is not used (the four cases of R-7 after the first two, in their
/// order), and the phase that runs again first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The input is not the one the kept work was made of: the directory was removed.
    InputChanged,
    /// The algorithm of this phase, or of one before it, changed.
    Version(BuildPhase),
    /// This phase's kept layout does not fit the budget.
    Layout(BuildPhase),
    /// A file of this phase is missing or damaged.
    Missing(BuildPhase),
}

/// What a job found when it was opened.
#[derive(Clone, Debug, PartialEq)]
pub struct ResumePoint {
    /// The phases kept, in order: the run begins after them.
    pub kept: Vec<BuildPhase>,
    /// When the run that kept them stopped, in nanoseconds since 1970-01-01 UTC; `None`
    /// for a new job.
    pub stopped: Option<i64>,
    /// Kept work not used, with why.
    pub restarts: Vec<Restart>,
}

/// The names that the directory of the job with `fingerprint` can have in `root`, in the order in
/// which they are tried: `.everygraph-ID`, `ID` the first four hexadecimal digits of the
/// fingerprint, then more, for a name can hold another job.
fn directories(root: &Path, fingerprint: u128) -> impl Iterator<Item = PathBuf> {
    let full = format!("{fingerprint:032x}");
    (4..=full.len()).map(move |digits| root.join(format!(".everygraph-{}", &full[..digits])))
}

/// Why a job could not be opened.
#[derive(Debug)]
pub enum JobError {
    /// Another run of this job holds the directory (R-7).
    Busy(PathBuf),
    /// The caller asked to stop while the kept work was checked; nothing was changed,
    /// and this is what the directory keeps.
    Stopped(Leftover),
    /// The directory could not be made, read or written.
    Io {
        /// The file or directory.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy(dir) => write!(f, "another run of this job holds {}", dir.display()),
            Self::Stopped(_) => f.write_str("stopped at the caller's request"),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for JobError {}

fn job_io(path: &Path) -> impl FnOnce(io::Error) -> JobError + '_ {
    move |error| JobError::Io {
        path: path.to_path_buf(),
        error,
    }
}

/// What a clean stop left (`docs/ux-contract.md` § 5.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    /// The phases kept.
    pub kept: Vec<BuildPhase>,
    /// Whether the plain copy of a compressed input is kept.
    pub copy: bool,
    /// The scratch directory, when it holds kept work.
    pub scratch: Option<PathBuf>,
    /// Its bytes.
    pub bytes: u64,
    /// `NAME.eg.partial`, when it is kept.
    pub partial: Option<PathBuf>,
}

/// One kept file: its name in the directory, its bytes and its hash.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeptFile {
    name: String,
    bytes: u64,
    hash: String,
}

/// What one phase of a job wrote, and how long it took ([`Job::wrote`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseWrite {
    /// The phase.
    pub phase: BuildPhase,
    /// The bytes it wrote: the files it keeps and its spills.
    pub bytes: u64,
    /// The seconds it took, measured when it ran.
    pub seconds: f64,
}

/// What an ingest wrote, as its report gives it (`docs/ux-contract.md` § 4.7, `written`):
/// the bytes in all, the bytes per edge of the `edges` stored, and for each phase its
/// bytes and its measured write rate, the bytes over the seconds it took; a rate or a
/// share that cannot be computed is null.
#[must_use]
pub fn written(wrote: &[PhaseWrite], edges: u64) -> Value {
    #[expect(clippy::cast_precision_loss, reason = "a printed rate")]
    let ratio = |bytes: u64, of: f64| (of > 0.0).then_some(bytes as f64 / of);
    let total: u64 = wrote.iter().map(|w| w.bytes).sum();
    #[expect(clippy::cast_precision_loss, reason = "a count of edges, for a ratio")]
    let edges = edges as f64;
    let phases: Vec<Value> = wrote
        .iter()
        .map(|w| {
            json!({
                "phase": w.phase.name(),
                "bytes": w.bytes,
                "seconds": w.seconds,
                "bytes_per_second": ratio(w.bytes, w.seconds),
            })
        })
        .collect();
    json!({"bytes": total, "bytes_per_edge": ratio(total, edges), "phases": phases})
}

/// One finished phase in the manifest.
#[derive(Clone, Debug, PartialEq)]
struct Done {
    phase: BuildPhase,
    finished: i64,
    elapsed_seconds: f64,
    detail: Map<String, Value>,
    layout: Map<String, Value>,
    files: Vec<KeptFile>,
}

/// The manifest of R-5.
#[derive(Clone, Debug, PartialEq)]
struct Manifest {
    fingerprint: String,
    operation: String,
    parameters: BTreeMap<String, String>,
    call: Call,
    engine: String,
    versions: Vec<(String, u64)>,
    input: Input,
    output: String,
    partial: Option<PathBuf>,
    /// The plain copy of a compressed input, until `identifiers` keeps it.
    plain: Option<KeptFile>,
    done: Vec<Done>,
    budget_bytes: u64,
    threads: usize,
    started: i64,
    stopped: Option<i64>,
    owner: Option<(String, u32)>,
}

/// A job: its directory, held for this run, and its manifest.
pub struct Job<F: Store = Disk> {
    store: F,
    dir: PathBuf,
    in_memory: bool,
    scratch: JobScratch,
    id: String,
    found: ResumePoint,
    state: Mutex<State<F>>,
}

struct State<F: Store> {
    manifest: Manifest,
    /// The directory, held for this run; `None` once it is closed or left.
    lock: Option<F::Lock>,
    /// This run wrote the plain copy of its compressed input, in a directory on a file
    /// system held in memory.
    copied_in_memory: bool,
    /// When this run's current phase began.
    since: Instant,
    /// The directory could not be removed: on Windows, a file in it was still open or
    /// mapped. Tried again when the job is dropped.
    leftover: bool,
}

impl<F: Store> fmt::Debug for Job<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Job")
            .field("dir", &self.dir)
            .field("found", &self.found)
            .finish_non_exhaustive()
    }
}

impl Job<Disk> {
    /// Opens the job `spec` in `root` on the file system ([`Job::open_in`]).
    ///
    /// # Errors
    ///
    /// As [`Job::open_in`].
    pub fn open(root: &Path, spec: &Spec, progress: &dyn Progress) -> Result<Self, JobError> {
        Self::open_in(Disk, root, spec, progress)
    }
}

impl<F: Store> Job<F> {
    /// Opens the job `spec` in `root`, through `store`: finds its directory
    /// ([`directories`]; the first that holds no other job), holds it for this run, and decides with the
    /// checks of R-7 which kept phases this run uses; `progress` can stop the checks.
    /// Files of the directory that no kept phase lists are removed, and a kept partial
    /// graph that is not used. A name that is a link, or another user's directory, is
    /// passed over.
    ///
    /// # Errors
    ///
    /// [`JobError::Busy`] when a live run holds the directory; [`JobError::Stopped`]
    /// when `progress` asked to stop; [`JobError::Io`] when it cannot be made, read or
    /// written.
    pub fn open_in(
        store: F,
        root: &Path,
        spec: &Spec,
        progress: &dyn Progress,
    ) -> Result<Self, JobError> {
        let fingerprint = spec.fingerprint();
        let full = format!("{fingerprint:032x}");
        for dir in directories(root, fingerprint) {
            let made = match store.create_dir(&dir) {
                Ok(()) => true,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                Err(e) => return Err(job_io(&dir)(e)),
            };
            if !made && !store.owned(&dir) {
                continue;
            }
            let manifest = if made {
                None
            } else {
                store
                    .open(&dir.join(MANIFEST))
                    .ok()
                    .and_then(|s| read_all(&s))
                    .and_then(|b| Manifest::parse(&b))
            };
            if manifest.as_ref().is_some_and(|m| m.fingerprint != full) {
                continue;
            }
            let lock = store.lock(&dir.join(LOCK)).map_err(job_io(&dir))?;
            let Some(lock) = lock else {
                // A live run: of this job unless it names another.
                if holder(&store, &dir, full.len()).is_some_and(|other| other != full) {
                    continue;
                }
                return Err(JobError::Busy(dir));
            };
            if let Err(e) = mark(&store, &dir, &full) {
                let _ = store.remove_file(&dir.join(HOLDER));
                if made {
                    unlock(&store, &dir, lock);
                    let _ = store.remove_dir(&dir);
                }
                return Err(e);
            }
            return Self::held(store, dir, lock, manifest, spec, fingerprint, progress);
        }
        Err(JobError::Io {
            path: root.to_path_buf(),
            error: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "every name of this job's scratch directory is taken",
            ),
        })
    }

    fn held(
        store: F,
        dir: PathBuf,
        lock: F::Lock,
        old: Option<Manifest>,
        spec: &Spec,
        fingerprint: u128,
        progress: &dyn Progress,
    ) -> Result<Self, JobError> {
        let mut manifest = Manifest::new(spec, fingerprint);
        let mut found = ResumePoint {
            kept: Vec::new(),
            stopped: None,
            restarts: Vec::new(),
        };
        if let Some(old) = old {
            found.stopped = Some(old.stopped_at());
            manifest.started = old.started;
            let i = &old.input;
            let same_input = (&i.name, i.bytes, i.modified, &i.algorithm, &i.digest)
                == (
                    &spec.input.name,
                    spec.input.bytes,
                    spec.input.modified,
                    &spec.input.algorithm,
                    &spec.input.digest,
                );
            if same_input {
                let usable = usable(&store, &dir, &old, spec.budget_bytes, progress)?;
                found.restarts = usable.restarts;
                manifest.done = usable.done;
                manifest.partial = usable.partial;
                manifest.plain = usable.plain;
            } else {
                found.restarts.push(Restart::InputChanged);
                manifest.started = now_ns().unwrap_or(0);
            }
            // The fingerprint matched: a kept partial graph that is not used is this
            // job's, and nothing else will name it (C-3).
            if let Some(partial) = old.partial.filter(|p| manifest.partial.as_ref() != Some(p)) {
                let _ = store.remove_file(&partial);
            }
        }
        found.kept = manifest
            .done
            .iter()
            .map(|d| d.phase)
            .collect::<Vec<BuildPhase>>();
        let job = Self {
            scratch: JobScratch::within(dir.clone()),
            in_memory: store.in_memory(&dir),
            store,
            dir,
            id: spec.job_id(),
            found,
            state: Mutex::new(State {
                manifest,
                lock: Some(lock),
                copied_in_memory: false,
                since: Instant::now(),
                leftover: false,
            }),
        };
        job.sweep(&job.state())?;
        job.write_manifest(&job.state())?;
        Ok(job)
    }

    fn state(&self) -> MutexGuard<'_, State<F>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Removes every file of the directory that the manifest does not list.
    fn sweep(&self, state: &State<F>) -> Result<(), JobError> {
        let listed: Vec<&str> = state
            .manifest
            .files()
            .map(|f| f.name.as_str())
            .chain([MANIFEST, LOCK, HOLDER])
            .collect();
        for name in self.store.list(&self.dir).map_err(job_io(&self.dir))? {
            if !listed.contains(&name.as_str()) {
                let path = self.dir.join(&name);
                match self.store.remove_file(&path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        return Err(job_io(&path)(e));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Writes the manifest of `state` (steps 1 and 2 of the protocol).
    fn write_manifest(&self, state: &State<F>) -> Result<(), JobError> {
        let tmp = self.dir.join(MANIFEST_TMP);
        let text = serde_json::to_vec_pretty(&state.manifest.to_json()).expect("JSON");
        let mut file = self.store.create(&tmp).map_err(job_io(&tmp))?;
        let failed = |e| job_io(&tmp)(io::Error::other(e));
        file.write_at(0, &text).map_err(failed)?;
        file.sync().map_err(failed)?;
        drop(file);
        self.store
            .persist(&tmp, &self.dir.join(MANIFEST))
            .map_err(job_io(&self.dir))
    }

    /// The job's identifier in events and documents: the first 16 hexadecimal digits of
    /// its fingerprint (G-19).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The store of the directory, where the partial graph is written too.
    pub(super) fn store(&self) -> &F {
        &self.store
    }

    /// Where the build spills: files in the directory, unlinked once made.
    #[must_use]
    pub fn scratch(&self) -> &JobScratch {
        &self.scratch
    }

    /// What opening the job found.
    #[must_use]
    pub fn found(&self) -> &ResumePoint {
        &self.found
    }

    /// Whether `phase` is kept and this run does not make it again.
    #[must_use]
    pub fn kept(&self, phase: BuildPhase) -> bool {
        self.state().manifest.done.iter().any(|d| d.phase == phase)
    }

    /// What phase `phase` recorded when it finished, if it is kept: its counts.
    #[must_use]
    pub fn detail(&self, phase: BuildPhase) -> Option<Map<String, Value>> {
        let state = self.state();
        let done = state.manifest.done.iter().find(|d| d.phase == phase)?;
        Some(done.detail.clone())
    }

    /// What each finished phase wrote, in order, as its record says: the bytes of the
    /// files it keeps (the dictionary, the plain copy, the graph) and of its other scratch,
    /// and the seconds it took when it ran. A phase that wrote nothing is left out.
    #[must_use]
    pub fn wrote(&self) -> Vec<PhaseWrite> {
        self.state()
            .manifest
            .done
            .iter()
            .map(|d| {
                let spilled = d.detail.get("spilled_bytes").and_then(Value::as_u64);
                PhaseWrite {
                    phase: d.phase,
                    bytes: d.files.iter().map(|f| f.bytes).sum::<u64>() + spilled.unwrap_or(0),
                    seconds: d.elapsed_seconds,
                }
            })
            .filter(|w| w.bytes > 0)
            .collect()
    }

    /// The most bytes that the scratch of a finished phase held at once, the files that the
    /// job keeps included.
    #[must_use]
    pub fn most_scratch(&self) -> u64 {
        let state = self.state();
        let held = |done: &Done| done.detail.get("scratch_bytes").and_then(Value::as_u64);
        (state.manifest.done.iter().filter_map(held).max()).unwrap_or(0)
    }

    /// The bytes the directory holds.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.state().manifest.files().map(|f| f.bytes).sum()
    }

    /// Records `phase` as finished with `files`, `spilled` bytes written to other scratch and at
    /// the most `scratch` bytes of it held at once, and writes the manifest.
    fn finish_phase(
        &self,
        state: &mut State<F>,
        phase: BuildPhase,
        mut detail: Map<String, Value>,
        files: Vec<KeptFile>,
        (spilled, scratch): (u64, u64),
    ) -> Result<(), JobError> {
        detail.insert("spilled_bytes".into(), spilled.into());
        detail.insert("scratch_bytes".into(), scratch.into());
        let elapsed_seconds = state.since.elapsed().as_secs_f64();
        state.since = Instant::now();
        state.manifest.done.push(Done {
            phase,
            finished: now_ns().unwrap_or(0),
            elapsed_seconds,
            detail,
            layout: Map::new(),
            files,
        });
        self.write_manifest(state)
    }

    /// The plain copy of the compressed input of `reader`: the kept one, else a new one,
    /// which the job keeps from here on. Its writing holds what
    /// [`TextReader::decompress_into`] does, in `memory`. In a directory on a file system
    /// held in memory the copy itself is reserved there too, as it is written
    /// (`docs/ux-contract.md` P-18). Where `memory` does not hold it, its pages are given
    /// back and the input is read to its end, which gives its size; a kept copy, there
    /// before this run, stays, and is not reserved.
    ///
    /// # Errors
    ///
    /// [`WriteError::Build`] when the input cannot be decompressed within `memory`, or
    /// `progress` asked to stop; [`WriteError::Io`] when the copy cannot be written or
    /// opened.
    pub fn plain_copy<S: ByteSource + Sync>(
        &self,
        reader: &TextReader<S>,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<Copied<F::Source>, WriteError> {
        let path = self.dir.join(PLAIN);
        let in_memory = self.in_memory();
        let mut held = Reservation::empty(memory, SCRATCH_IN_MEMORY, MemoryKind::Anonymous);
        let whole = |bytes, held| {
            Ok(Copied::Whole(PlainCopy {
                source: self.store.open(&path).map_err(io_error(&path))?,
                whole: true,
                bytes,
                in_memory,
                held,
            }))
        };
        let kept = self.state().manifest.copy().map(|file| file.bytes);
        if let Some(bytes) = kept {
            if in_memory {
                let _ = held.try_grow(bytes);
            }
            progress.advance(BuildPhase::Reading, reader.source_bytes());
            return whole(bytes, held);
        }
        let mut file = Some(self.store.create(&path).map_err(io_error(&path))?);
        let (mut bytes, mut hasher) = (0, Xxh3::new());
        reader.decompress_into(memory, in_memory, |piece, read| {
            if progress.stopped() {
                return Err(WriteError::Build(BuildError::Stopped));
            }
            progress.advance(BuildPhase::Reading, read);
            if in_memory && file.is_some() && held.try_grow(widen(piece.len())).is_err() {
                file = None;
                self.store.remove_file(&path).map_err(io_error(&path))?;
                held.shrink(held.bytes());
            }
            if let Some(file) = &mut file {
                file.write_at(bytes, piece)
                    .map_err(|e| io_error(&path)(io::Error::other(e)))?;
                hasher.update(piece);
            }
            bytes += widen(piece.len());
            Ok(())
        })?;
        let Some(mut file) = file else {
            return Ok(Copied::TooLarge(bytes));
        };
        file.sync()
            .map_err(|e| io_error(&path)(io::Error::other(e)))?;
        let mut state = self.state();
        state.manifest.plain = Some(KeptFile {
            name: PLAIN.to_owned(),
            bytes,
            hash: format!("{:032x}", hasher.digest128()),
        });
        self.write_manifest(&state)?;
        state.copied_in_memory = in_memory;
        whole(bytes, held)
    }

    /// Removes the plain copy that this run wrote where its directory is on a file system
    /// held in memory; whether there was one. The caller needs its room, and reads it no
    /// more.
    ///
    /// # Errors
    ///
    /// [`WriteError::Io`] when the copy cannot be removed or the manifest written.
    pub fn give_up_copy(&self) -> Result<bool, WriteError> {
        let mut state = self.state();
        if !std::mem::take(&mut state.copied_in_memory) {
            return Ok(false);
        }
        state.manifest.plain = None;
        self.write_manifest(&state)?;
        let path = self.dir.join(PLAIN);
        self.store.remove_file(&path).map_err(io_error(&path))?;
        Ok(true)
    }

    /// Whether the directory is on a file system held in memory, whose files count against
    /// the budget (`docs/ux-contract.md` P-18); it still says so once the directory is gone.
    #[must_use]
    pub fn in_memory(&self) -> bool {
        self.in_memory
    }

    /// The bytes of the files kept in the directory, where it is [held in
    /// memory](Self::in_memory).
    pub(super) fn held_in_memory(&self) -> Option<u64> {
        (self.in_memory()).then(|| kept_bytes(&self.state().manifest))
    }

    /// Keeps `keys`, what `reading` and `identifiers` made: the dictionary's sections
    /// and the blocks' digests as files, all synced, with the plain copy of a compressed
    /// input; then the manifest names them, and what the build `spilled` to make them. Returns
    /// what the files written hold of `memory`, where they are [held in memory](Self::in_memory).
    ///
    /// # Errors
    ///
    /// [`WriteError::Io`] when a file cannot be written; [`WriteError::Build`] when a
    /// section cannot be read or `memory` cannot hold the copy's buffer or the files.
    pub(crate) fn keep_keys<D: ByteSource>(
        &self,
        keys: &Keys<'_, D>,
        spilled: Taken,
        memory: &Memory,
    ) -> Result<Reservation, WriteError> {
        const PIECE: usize = 1 << 20;
        let in_memory = self.in_memory();
        let mut kept = Reservation::empty(memory, SCRATCH_IN_MEMORY, MemoryKind::Anonymous);
        let _held = memory
            .reserve("a kept file's copy", MemoryKind::Anonymous, widen(PIECE))
            .map_err(|e| WriteError::Build(e.into()))?;
        let mut buf = vec![0_u8; PIECE];
        let mut files = Vec::new();
        let blocks = keys.blocks();
        let sources = keys
            .dictionary()
            .sections()
            .map(|(name, s)| (name, s as &dyn ByteSource));
        for (name, source) in sources.chain([(BLOCKS.into(), blocks as &dyn ByteSource)]) {
            let path = self.dir.join(&*name);
            let mut file = self.store.create(&path).map_err(io_error(&path))?;
            let failed = |e| io_error(&path)(io::Error::other(e));
            let mut hasher = Xxh3::new();
            let mut at = 0;
            while at < source.len() {
                let n = usize::try_from((source.len() - at).min(widen(PIECE))).unwrap_or(0);
                if in_memory {
                    (kept.try_grow(widen(n))).map_err(|e| WriteError::Build(e.into()))?;
                }
                source
                    .read_at(at, &mut buf[..n])
                    .map_err(|e| WriteError::Build(BuildError::scratch_read(e)))?;
                file.write_at(at, &buf[..n]).map_err(failed)?;
                hasher.update(&buf[..n]);
                at += widen(n);
            }
            file.sync().map_err(failed)?;
            files.push(KeptFile {
                name: name.into_owned(),
                bytes: at,
                hash: format!("{:032x}", hasher.digest128()),
            });
        }
        let mut state = self.state();
        let copied: u64 = files.iter().map(|f| f.bytes).sum();
        let most = spilled.most.max(spilled.held + copied);
        let scratch = state.manifest.plain.as_ref().map_or(0, |f| f.bytes) + most;
        files.extend(state.manifest.plain.take());
        let counts = keys.counts();
        let rows = json!({"rows": counts.rows});
        let reading = rows.as_object().cloned().unwrap_or_default();
        state
            .manifest
            .done
            .retain(|d| d.phase != BuildPhase::Reading);
        state.manifest.done.push(Done {
            phase: BuildPhase::Reading,
            finished: now_ns().unwrap_or(0),
            elapsed_seconds: 0.0,
            detail: reading,
            layout: Map::new(),
            files: Vec::new(),
        });
        let detail = json!({
            "identifiers": keys.dictionary().len(),
            "rows": counts.rows,
            "invalid_rows": counts.invalid_rows,
            "invalid_nodes": counts.invalid_nodes,
            "loops": counts.loops,
            "remarks": manifest::remarks_json(&counts.remarks),
        });
        let detail = detail.as_object().cloned().unwrap_or_default();
        let spilled = (spilled.written, scratch);
        self.finish_phase(&mut state, BuildPhase::Identifiers, detail, files, spilled)?;
        Ok(kept)
    }

    /// The kept keys, opened within `memory` with the `header` bytes that the names of the
    /// input's header hold ([`TextReader::holds`]) and the files kept where they are held in
    /// memory, for a build that goes on with `threads` threads.
    ///
    /// # Errors
    ///
    /// [`WriteError::Build`] when `identifiers` is not kept, or a kept file cannot be
    /// read as it was written.
    pub fn keys<'m>(
        &self,
        threads: NonZeroUsize,
        memory: &'m Memory,
    ) -> Result<Keys<'m, F::Source>, WriteError> {
        let (files, detail) = {
            let state = self.state();
            let done = state
                .manifest
                .done
                .iter()
                .find(|d| d.phase == BuildPhase::Identifiers)
                .ok_or(WriteError::Build(BuildError::InputChanged))?;
            (done.files.clone(), done.detail.clone())
        };
        let kept = |name: &str| files.iter().any(|f| f.name == name);
        let section = |name: &str| {
            Ok(kept(name)
                .then(|| self.store.open_lookups(&self.dir.join(name)).ok())
                .flatten())
        };
        let dictionary = Dictionary::open(memory.accountant(), section)
            .and_then(Dictionary::mapped)
            .map_err(|e| WriteError::Build(e.into()))?;
        let blocks_path = self.dir.join(BLOCKS);
        let blocks = kept(BLOCKS)
            .then(|| self.store.open(&blocks_path).ok())
            .flatten()
            .ok_or_else(|| io_error(&blocks_path)(io::ErrorKind::NotFound.into()))?;
        let count = |key: &str| detail.get(key).and_then(Value::as_u64).unwrap_or(0);
        let counts = KeyCounts {
            rows: count("rows"),
            invalid_rows: count("invalid_rows"),
            invalid_nodes: count("invalid_nodes"),
            loops: count("loops"),
            remarks: manifest::remarks_of(&detail),
        };
        let scratch = self.held_in_memory();
        Keys::from_parts(dictionary, &blocks, counts, scratch, threads, memory)
            .map_err(WriteError::Build)
    }

    /// Keeps the committed graph at `partial` and its `report`, what `building` made, and what it
    /// `spilled`: the manifest names it.
    ///
    /// # Errors
    ///
    /// [`WriteError::Io`] when the graph cannot be read back or the manifest written.
    pub(crate) fn keep_graph(
        &self,
        partial: &Path,
        report: &Report,
        spilled: Taken,
    ) -> Result<(), WriteError> {
        let (bytes, hash) = graph_hash(&self.store, partial, None).map_err(io_error(partial))?;
        // A run of the same job from another directory finds it too.
        let partial = &super::canonical(partial);
        let mut state = self.state();
        let scratch = kept_bytes(&state.manifest) + spilled.most;
        state.manifest.partial = Some(partial.to_path_buf());
        let file = KeptFile {
            name: partial.display().to_string(),
            bytes,
            hash,
        };
        self.finish_phase(
            &mut state,
            BuildPhase::Building,
            report_json(report),
            vec![file],
            (spilled.written, scratch),
        )
        .map_err(WriteError::from)
    }

    /// The report of the kept graph, if `building` is kept.
    #[must_use]
    pub(crate) fn kept_graph(&self) -> Option<Report> {
        self.detail(BuildPhase::Building).map(|d| report_of(&d))
    }

    /// The job succeeded: removes its directory (step 4 of the protocol), then renames
    /// `partial` over `output`.
    ///
    /// # Errors
    ///
    /// [`WriteError::Io`] when the rename fails.
    pub fn succeed(&self, partial: &Path, output: &Path) -> Result<(), WriteError> {
        self.remove();
        self.store
            .persist(partial, output)
            .map_err(io_error(output))
    }

    /// The job succeeded with a graph in memory: removes its directory.
    pub(crate) fn succeed_in_memory(&self) {
        self.remove();
    }

    /// A clean stop: the files of the phase that was running are removed, the manifest
    /// records the stop, and the directory stays when it holds a finished phase or the whole
    /// plain copy of a compressed input (`docs/ux-contract.md` C-3). Returns what is left.
    #[must_use]
    pub fn stop(&self) -> Leftover {
        self.leave(&mut self.state())
    }

    /// The job failed: its directory is removed, unless `keep` and it holds a finished
    /// phase or the whole plain copy of a compressed input, which a run once the cause is
    /// fixed can use (C-8). Returns what is left.
    #[must_use]
    pub fn fail(&self, keep: bool) -> Leftover {
        let mut state = self.state();
        if !keep {
            state.manifest.done.clear();
            state.manifest.plain = None;
        }
        self.leave(&mut state)
    }

    fn leave(&self, state: &mut State<F>) -> Leftover {
        if let Some(partial) = state.manifest.partial.clone() {
            if !state
                .manifest
                .done
                .iter()
                .any(|d| d.phase == BuildPhase::Building)
            {
                let _ = self.store.remove_file(&partial);
                state.manifest.partial = None;
            }
        }
        let nothing = Leftover {
            kept: Vec::new(),
            copy: false,
            scratch: None,
            bytes: 0,
            partial: None,
        };
        if state.lock.is_none() {
            return nothing;
        }
        let kept: Vec<BuildPhase> = state.manifest.done.iter().map(|d| d.phase).collect();
        if kept.is_empty() && state.manifest.plain.is_none() {
            close(&self.store, &self.dir, state);
            return nothing;
        }
        state.manifest.stopped = Some(now_ns().unwrap_or(0));
        state.manifest.owner = None;
        if self
            .sweep(state)
            .and_then(|()| self.write_manifest(state))
            .is_err()
        {
            close(&self.store, &self.dir, state);
            return nothing;
        }
        state.lock = None;
        Leftover {
            kept,
            copy: state.manifest.copy().is_some(),
            scratch: Some(self.dir.clone()),
            bytes: kept_bytes(&state.manifest),
            partial: state.manifest.partial.clone(),
        }
    }

    /// Removes the directory; the partial graph stays, for the caller to name.
    fn remove(&self) {
        let mut state = self.state();
        state.manifest.partial = None;
        close(&self.store, &self.dir, &mut state);
    }
}

/// The bytes of the files that `manifest` names in the directory: all but the partial graph.
fn kept_bytes(manifest: &Manifest) -> u64 {
    let partial = manifest.partial.as_deref();
    (manifest.files())
        .filter(|f| Some(Path::new(&f.name)) != partial)
        .map(|f| f.bytes)
        .sum()
}

/// Removes the directory of a held job, unless it is closed already: its files, then
/// the manifest, then the lock and the directory itself (step 4 of the protocol). The
/// partial graph the manifest names is removed too.
fn close<F: Store>(store: &F, dir: &Path, state: &mut State<F>) {
    let Some(lock) = state.lock.take() else {
        return;
    };
    if let Some(partial) = state.manifest.partial.take() {
        let _ = store.remove_file(&partial);
    }
    let names = store.list(dir).unwrap_or_default();
    for name in names.iter().filter(|n| *n != MANIFEST && *n != LOCK) {
        let _ = store.remove_file(&dir.join(name));
    }
    let _ = store.remove_file(&dir.join(MANIFEST));
    unlock(store, dir, lock);
    state.leftover = store.remove_dir(dir).is_err();
}

/// Removes the lock file of `dir` and lets `lock` go.
fn unlock<F: Store>(store: &F, dir: &Path, lock: F::Lock) {
    if cfg!(unix) {
        // Removed while held: a run that opens it meanwhile finds its file gone when
        // it gets the lock, and takes the lock again on a new one (`Disk::lock`).
        let _ = store.remove_file(&dir.join(LOCK));
        drop(lock);
    } else {
        // Windows removes no file that is open.
        drop(lock);
        let _ = store.remove_file(&dir.join(LOCK));
    }
}

/// Writes the fingerprint `full` of the run that holds `dir` in [`HOLDER`].
fn mark<F: Store>(store: &F, dir: &Path, full: &str) -> Result<(), JobError> {
    let path = dir.join(HOLDER);
    let mut file = store.create(&path).map_err(job_io(&path))?;
    file.write_at(0, full.as_bytes())
        .map_err(|e| job_io(&path)(io::Error::other(e)))
}

impl<F: Store> Drop for Job<F> {
    /// A job dropped without [`Job::succeed`], [`Job::stop`] or [`Job::fail`] failed:
    /// nothing is kept.
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        close(&self.store, &self.dir, state);
        // Windows keeps a file that is mapped; Unix removes it.
        if cfg!(windows) && state.leftover {
            for name in self.store.list(&self.dir).unwrap_or_default() {
                let _ = self.store.remove_file(&self.dir.join(name));
            }
            let _ = self.store.remove_dir(&self.dir);
        }
    }
}

impl From<JobError> for WriteError {
    fn from(e: JobError) -> Self {
        match e {
            JobError::Io { path, error } => Self::Io { path, error },
            JobError::Busy(path) => Self::Io {
                path,
                error: io::Error::from(io::ErrorKind::ResourceBusy),
            },
            JobError::Stopped(_) => Self::Build(BuildError::Stopped),
        }
    }
}

/// The fingerprint of `digits` digits that the live run holding the directory wrote in
/// [`HOLDER`]. A run writes it just after it takes the lock, so a file that is missing
/// or not yet whole is read again for up to a second.
fn holder<F: Store>(store: &F, dir: &Path, digits: usize) -> Option<String> {
    for _ in 0..50 {
        let mark = store
            .open(&dir.join(HOLDER))
            .ok()
            .and_then(|s| read_all(&s))
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|m| m.len() == digits);
        if mark.is_some() {
            return mark;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    None
}

fn read_all<S: ByteSource>(source: &S) -> Option<Vec<u8>> {
    let mut bytes = vec![0; usize::try_from(source.len()).ok()?];
    source.read_at(0, &mut bytes).ok()?;
    Some(bytes)
}
