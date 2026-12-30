// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A build from a file on a native build (feature `native`, which brings in
//! `everygraph-io`): the job that keeps finished phases in its scratch directory and
//! continues from them ([`Job`]), the name of the graph made from an input, the
//! identity of an input and whether a file already holds its graph, and the build
//! written so that no graph file is ever half-written (`docs/ux-contract.md` § 5).

mod job;
pub(crate) mod metered;

pub use job::{
    Call, Copied, Disk, Job, JobError, Leftover, Locked, PhaseWrite, ReadBack, Restart,
    ResumePoint, Spec, StaleScratch, Store, left, others, written,
};
use metered::Metered;

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use everygraph_core::{ByteSource, Memory, MemoryError, MemoryKind, MemorySource, par};
use everygraph_format::columns::ColumnError;
use everygraph_format::container::{Container, ContainerError, Input, Provenance};
use everygraph_format::identity::DigestError;
use everygraph_io::{FileSource, ScratchFile, now_ns};

use crate::build::{self, BuildError, BuildOptions, BuildPhase, Checked, Keys, Progress, Report};
use crate::ids::Scratch;
use crate::table::EdgeTable;
use crate::text::{PlainCopy, SCRATCH_IN_MEMORY, TextError, TextReader};

/// Spill files in a directory. On Unix every file is unlinked as soon as it is made, so
/// a hard stop leaves none behind. A [`Job`] spills in its own directory; on its own, a
/// `JobScratch` is a directory `.everygraph-NAME` removed on drop, for work that keeps
/// nothing between runs.
#[derive(Debug)]
pub struct JobScratch {
    dir: PathBuf,
    next: AtomicU64,
    remove: bool,
}

impl JobScratch {
    /// Creates `.everygraph-NAME` in `root`, or takes over the one a stopped run left.
    ///
    /// # Errors
    ///
    /// The directory cannot be made.
    pub fn create(root: &Path, name: &str) -> io::Result<Self> {
        let dir = root.join(format!(".everygraph-{name}"));
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            other => other?,
        }
        Ok(Self {
            dir,
            next: AtomicU64::new(0),
            remove: true,
        })
    }

    /// Spills in `dir`, a job's directory, which the job removes.
    fn within(dir: PathBuf) -> Self {
        Self {
            dir,
            next: AtomicU64::new(0),
            remove: false,
        }
    }

    /// The directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for JobScratch {
    fn drop(&mut self) {
        if self.remove {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Scratch for JobScratch {
    type Source = FileSource;
    type Writer = ScratchFile;

    /// A run stopped between making a file and unlinking it leaves the file behind under
    /// a name this run would use again; such a name is skipped, and the directory's
    /// removal, or the next run of its job, takes the file.
    fn create(&self, purpose: &'static str) -> io::Result<ScratchFile> {
        loop {
            let i = self.next.fetch_add(1, Ordering::Relaxed);
            let path = self
                .dir
                .join(format!("{i:08}-{}", purpose.replace(' ', "-")));
            let file = match File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                other => other?,
            };
            // Elsewhere an open file cannot be unlinked; the directory's removal takes it.
            #[cfg(unix)]
            std::fs::remove_file(&path)?;
            return Ok(ScratchFile::new(file));
        }
    }

    /// Positional reads, which hold no page table: a map of the file would hold 1/511 of
    /// the bytes read through it until it is dropped (`everygraph_core::reserve`). A
    /// build through a [`Job`] looks no record up in a scratch file: it looks its
    /// identifiers up in the kept dictionary ([`Job::keys`]), which is mapped.
    fn seal(&self, file: ScratchFile) -> io::Result<FileSource> {
        FileSource::from_file(file.into_file()?)
    }
}

/// Where a job that writes no file keeps its scratch: a directory of this user only, so
/// that no other user can name it or plant a link there. The user's cache directory
/// (`$XDG_CACHE_HOME`, `~/.cache`, or `%LOCALAPPDATA%`) holds `everygraph`; without
/// one, the system's temporary directory holds `everygraph-UID`, made private.
///
/// # Errors
///
/// The directory cannot be made, or it is a link, another user's, or (in the temporary
/// directory) open to others.
pub fn user_root() -> io::Result<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from));
    user_root_in(cache.as_deref(), &std::env::temp_dir())
}

/// [`user_root`] given the cache directory, if any, and the temporary directory.
fn user_root_in(cache: Option<&Path>, temp: &Path) -> io::Result<PathBuf> {
    if let Some(cache) = cache {
        let dir = cache.join("everygraph");
        let made = std::fs::create_dir_all(cache).and_then(|()| match Disk.create_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        });
        if made.is_ok() && Disk.owned(&dir) {
            return Ok(dir);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
        let dir = temp.join(format!(
            "everygraph-{}",
            rustix::process::geteuid().as_raw()
        ));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let private = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.mode() & 0o777 == 0o700);
        if Disk.owned(&dir) && private {
            return Ok(dir);
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a private directory of this user", dir.display()),
        ))
    }
    #[cfg(not(unix))]
    {
        let dir = temp.join("everygraph");
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

/// Whether the same command can use the finished phases once the cause of `e` is fixed
/// (`docs/ux-contract.md` C-8): a disk or a quota that is full, wherever in its chain of causes, or
/// a budget that did not hold the build, since a job is the same job at every budget (R-4).
#[must_use]
pub fn recoverable(e: &WriteError) -> bool {
    if let WriteError::Build(
        BuildError::Budget(_)
        | BuildError::Text(TextError::Budget(_))
        | BuildError::Memory(MemoryError::Budget(_)),
    ) = e
    {
        return true;
    }
    let mut cause: Option<&(dyn std::error::Error + 'static)> = match e {
        WriteError::Build(e) => Some(e),
        WriteError::Io { error, .. } => Some(error),
        WriteError::Withdrawn => None,
    };
    while let Some(e) = cause {
        let full = |io: &io::Error| {
            use io::ErrorKind::{QuotaExceeded, StorageFull};
            matches!(io.kind(), StorageFull | QuotaExceeded)
        };
        if e.downcast_ref().is_some_and(full) {
            return true;
        }
        cause = e.source();
    }
    false
}

/// `NAME.eg` beside the input, `NAME` being its name without the extensions an edge
/// list may have (`transfers.csv.gz` → `transfers.eg`; `docs/api-sketch.md` § 2.7).
#[must_use]
pub fn default_output(input: &Path) -> PathBuf {
    const EXTENSIONS: [&str; 10] = [
        "gz", "zst", "txt", "csv", "tsv", "edges", "el", "edgelist", "ssv", "parquet",
    ];
    let mut name = input
        .file_name()
        .map_or_else(|| "graph".to_owned(), |n| n.to_string_lossy().into_owned());
    while let Some((stem, ext)) = name.rsplit_once('.') {
        if stem.is_empty() || !EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            break;
        }
        name = stem.to_owned();
    }
    input.with_file_name(format!("{name}.eg"))
}

/// The identifier of a job (`docs/ux-contract.md` R-4, G-19): the first 16 hexadecimal
/// digits of its [`fingerprint`], of `parts`.
#[must_use]
pub fn job_id<S: AsRef<str>>(parts: &[S]) -> String {
    format!("{:016x}", fingerprint(parts) >> 64)
}

/// A job's fingerprint (`docs/ux-contract.md` R-4): XXH3-128 of `parts` joined by NUL
/// bytes. The parts are what names the work: the operation, the input, the output and
/// every option that changes the result, never the budget or the threads. The hash
/// names scratch directories, so it does not change across releases.
#[must_use]
pub fn fingerprint<S: AsRef<str>>(parts: &[S]) -> u128 {
    let joined: Vec<&str> = parts.iter().map(AsRef::as_ref).collect();
    xxhash_rust::xxh3::xxh3_128(joined.join("\0").as_bytes())
}

/// `path` made absolute, with `.` and `..` resolved and links followed: the file's own
/// name, so that two spellings of one file are one input or one output. A path that does
/// not exist yet is resolved through its directory. On Windows it has the prefix `\\?\` only
/// where it needs it: a path that is long, on the network or with a reserved name.
#[must_use]
pub fn canonical(path: &Path) -> PathBuf {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| through_directory(path));
    dunce::simplified(&real).to_path_buf()
}

/// `path`, which does not exist, in its directory with links followed. The prefix of the
/// directory stays, since the name may need it.
fn through_directory(path: &Path) -> PathBuf {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match (std::fs::canonicalize(dir), path.file_name()) {
        (Ok(dir), Some(name)) => dir.join(name),
        _ => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// Bytes hashed at each end of an input for its identity (R-6, a placeholder value).
const SAMPLE_BYTES: u64 = 1 << 20;

/// The input file at `path`, opened for the build's reader (through the page cache:
/// it is read once, front to back, and then again only for the rows of a sample), and
/// its identity (`docs/ux-contract.md` R-6), which the build's provenance records: the last
/// part of its [`canonical`] path, since the graph file is shared and says nothing of the
/// folders of who built it, its size, its modification time, and XXH3-128 of its first and
/// last MiB, taken from the source the build reads.
///
/// # Errors
///
/// The file cannot be opened or read.
pub fn open_input(path: &Path) -> io::Result<(FileSource, Input)> {
    let source = FileSource::open(path)?;
    let len = source.len();
    let head = len.min(SAMPLE_BYTES);
    let tail_start = len.saturating_sub(SAMPLE_BYTES).max(head);
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    let mut buf = vec![0_u8; usize::try_from(SAMPLE_BYTES).unwrap_or(usize::MAX)];
    for range in [0..head, tail_start..len] {
        let n = usize::try_from(range.end - range.start).unwrap_or(0);
        source
            .read_at(range.start, &mut buf[..n])
            .map_err(io::Error::other)?;
        hasher.update(&buf[..n]);
    }
    let modified = std::fs::metadata(path)?
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    let path = canonical(path);
    let identity = Input {
        name: path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        bytes: len,
        modified,
        algorithm: "xxh3-128-first-last-1MiB".into(),
        digest: hasher.digest128().to_le_bytes().to_vec(),
    };
    Ok((source, identity))
}

/// What a file at the output's path holds, before a build writes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Nothing: there is no file.
    Nothing,
    /// The graph that the build would make: built from this input, unchanged, with these
    /// parameters. It is the cache (`docs/api-sketch.md` § 2.7).
    Same,
    /// Another graph, or a graph file that another version of Everygraph wrote.
    OtherGraph,
    /// Something Everygraph did not write, or a file that cannot be read.
    NotOurs,
}

/// What the file at `output` holds for a build of `input` with `parameters`
/// ([`build::parameters`]): the same graph when its input is `input` and every
/// parameter a build records is the same, those given and those not given (a weight
/// column). Only a path that does not exist holds [`Held::Nothing`]: a file that cannot
/// be opened is [`Held::NotOurs`], and is never replaced unasked. So is what is no file,
/// which is not opened: to open a pipe waits for its writer.
#[must_use]
pub fn held(output: &Path, input: &Input, parameters: &BTreeMap<String, String>) -> Held {
    match std::fs::metadata(output) {
        Ok(at) if at.is_file() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Held::Nothing,
        _ => return Held::NotOurs,
    }
    let file = match FileSource::open(output).map(Container::open) {
        Ok(Ok(file)) => file,
        Ok(Err(ContainerError::UnsupportedVersion { .. })) => return Held::OtherGraph,
        _ => return Held::NotOurs,
    };
    let Ok(stored) = file.graph_record() else {
        return Held::OtherGraph;
    };
    let same_input = stored.inputs.first().is_some_and(|i| {
        (&i.name, i.bytes, i.modified, &i.algorithm, &i.digest)
            == (
                &input.name,
                input.bytes,
                input.modified,
                &input.algorithm,
                &input.digest,
            )
    });
    let same_parameters = build::PARAMETERS
        .into_iter()
        .all(|k| stored.parameters.get(k) == parameters.get(k));
    if same_input && same_parameters {
        Held::Same
    } else {
        Held::OtherGraph
    }
}

/// Why a build to a file failed.
#[derive(Debug)]
pub enum WriteError {
    /// The build failed; nothing was written under the output's name.
    Build(BuildError),
    /// The caller withdrew the graph before it took its name: nothing was written.
    Withdrawn,
    /// A file could not be made, written or renamed.
    Io {
        /// The file.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
}

impl From<BuildError> for WriteError {
    fn from(e: BuildError) -> Self {
        Self::Build(e)
    }
}

impl From<TextError> for WriteError {
    fn from(e: TextError) -> Self {
        Self::Build(e.into())
    }
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> WriteError + '_ {
    move |error| WriteError::Io {
        path: path.to_path_buf(),
        error,
    }
}

/// The error `e` of the build of the graph file `path`: one of that file where the system did not
/// write it.
fn unwritten(path: &Path, e: BuildError) -> WriteError {
    use everygraph_core::WriteError::Backend;
    let cause = match e {
        BuildError::Container(ContainerError::Write(Backend(cause)))
        | BuildError::Column(ColumnError::Container(ContainerError::Write(Backend(cause))))
        | BuildError::Digest(DigestError::Container(ContainerError::Write(Backend(cause)))) => {
            cause
        }
        e => return WriteError::Build(e),
    };
    // The sink's own words say nothing beside those of the system.
    io_error(path)(match cause.downcast() {
        Ok(of_system) => *of_system,
        Err(cause) => io::Error::other(cause),
    })
}

/// A copy of the parts that a plan samples ([`Sample::within`](crate::build::Sample)) of the
/// text of the compressed `reader`, `bytes` bytes long, for a text whose copy
/// [`Job::plain_copy`] could not hold in memory: decompressed again up to the last of them,
/// and held in `memory`. Read from it, the sample is the one of the whole copy, which it
/// counts too.
///
/// # Errors
///
/// [`WriteError::Build`] when the input cannot be decompressed within `memory`, or
/// `progress` asked to stop.
pub fn sampled_copy<S: ByteSource + Sync>(
    reader: &TextReader<S>,
    bytes: u64,
    memory: &Memory,
    progress: &dyn Progress,
) -> Result<PlainCopy<ReadBack>, WriteError> {
    let copy = reader.sampled_copy(bytes, memory, &|| progress.stopped())?;
    let copy = copy.ok_or(WriteError::Build(BuildError::Stopped))?;
    Ok(copy.map(ReadBack::Parts))
}

/// Where [`write()`] puts the graph.
#[derive(Clone, Copy, Debug)]
pub enum Output<'a> {
    /// A file: written as `PATH.partial`, checked, then renamed to `PATH`.
    File(&'a Path),
    /// Bytes in memory.
    Memory,
}

/// What [`write()`] made.
#[derive(Debug)]
pub enum Written {
    /// The file, and its bytes.
    File(PathBuf, u64),
    /// The bytes of the graph.
    Memory(Vec<u8>),
}

/// Removes `PATH.partial` unless the job keeps it.
struct Partial<'a, F: Store>(&'a F, Option<PathBuf>);

impl<F: Store> Drop for Partial<'_, F> {
    fn drop(&mut self) {
        if let Some(path) = self.1.take() {
            let _ = self.0.remove_file(&path);
        }
    }
}

/// Builds the graph of the rows of `table` for `job`, from the phases it keeps on:
/// [`build::keys`] unless `identifiers` is kept, then [`build::lists`] unless `building`
/// is kept, each kept as it finishes. The graph is committed with `provenance`, read
/// back and checked ([`build::check`], the phase `checking`), and put at `output`. A
/// file is written as `PATH.partial` and renamed over `PATH` only once checked and only
/// if `keep()` says so, asked just before, once `progress` has taken every event
/// ([`Progress::settle`]); a failure or a withdrawal at any point leaves a file already
/// at `PATH` as it was. A phase whose end `progress` was sent is kept in `job`; a stop
/// asked for at an event before that end keeps nothing of it. What the build spills
/// goes to `scratch`: the job's own, or in a test one that fails on purpose. Where the
/// job's directory is on a file system held in memory, all that is written there is
/// reserved in `memory` too (`docs/ux-contract.md` P-18). The parts of the build that have
/// work for its threads run in pools it makes for them.
///
/// A provenance that says when the build `started` says when it `finished`: once its
/// last section is written, whatever the caller set there. One that records no time
/// records none, so that the same input gives the same bytes.
///
/// The caller ends the job when this fails: [`Job::stop`] for
/// [`BuildError::Stopped`], [`Job::fail`] otherwise. On success the job's directory is
/// gone.
///
/// # Errors
///
/// [`WriteError::Build`] for a failure of the build or of the check;
/// [`WriteError::Withdrawn`] when `keep()` said no; [`WriteError::Io`] when a file
/// cannot be made, kept or renamed.
#[expect(
    clippy::too_many_arguments,
    reason = "a build's inputs, its job, its sink and its caller's gate"
)]
pub fn write<E: EdgeTable, Sc: Scratch, F: Store>(
    table: &E,
    options: &BuildOptions,
    memory: &Memory,
    scratch: &Sc,
    job: &Job<F>,
    output: Output<'_>,
    provenance: Provenance,
    progress: &dyn Progress,
    keep: &dyn Fn() -> bool,
) -> Result<(Written, Report, Checked), WriteError> {
    let scratch = &Metered::new(scratch, job.in_memory().then_some(memory));
    let checked = |threads, source: &(dyn Fn() -> Result<Checked, BuildError> + Sync)| {
        build::go_on(progress)?;
        // The keys, which held them until here, are given back.
        let kept = job.held_in_memory().unwrap_or(0);
        let _kept = (memory.reserve(SCRATCH_IN_MEMORY, MemoryKind::Anonymous, kept))
            .map_err(BuildError::Budget)?;
        let checked = par::with_threads(threads, source).map_err(BuildError::from)??;
        Ok::<_, WriteError>(checked)
    };
    // Asked once the caller has taken every event, the last one included.
    let named = || {
        progress.settle();
        keep()
    };
    let keys = || -> Result<Keys<'_, F::Source>, WriteError> {
        if job.kept(BuildPhase::Identifiers) {
            table.hold_in(memory).map_err(BuildError::from)?;
            let mut keys = job.keys(options.threads, memory)?;
            keys.decide(memory, progress)?;
            return Ok(keys);
        }
        let keys = build::keys(table, options, memory, scratch, progress)?;
        let threads = keys.threads();
        let kept = job.keep_keys(&keys, scratch.taken(), memory)?;
        drop((keys, kept));
        job.keys(threads, memory)
    };

    match output {
        Output::Memory => {
            let keys = keys()?;
            let sink = MemorySource::new(Vec::new());
            let unfinished = build::lists(table, &keys, options, memory, scratch, sink, progress)?;
            drop(keys);
            let threads = unfinished.threads();
            let (sink, report) = unfinished.commit(Provenance {
                finished: provenance.started.and_then(|_| now_ns()),
                ..provenance
            })?;
            let bytes = sink.into_inner();
            let done = checked(threads, &|| {
                build::check(MemorySource::new(&bytes[..]), memory, progress)
            })?;
            if !named() {
                return Err(WriteError::Withdrawn);
            }
            job.succeed_in_memory();
            Ok((Written::Memory(bytes), report, done))
        }
        Output::File(path) => {
            let partial_path = everygraph_io::partial(path);
            let mut threads = options.threads;
            let report = match job.kept_graph() {
                Some(report) => report,
                None => {
                    let keys = keys()?;
                    let store = job.store();
                    let sink = store.create(&partial_path).map_err(io_error(path))?;
                    let mut partial = Partial(store, Some(partial_path.clone()));
                    let unfinished =
                        build::lists(table, &keys, options, memory, scratch, sink, progress)
                            .map_err(|e| unwritten(path, e))?;
                    drop(keys);
                    threads = unfinished.threads();
                    let provenance = Provenance {
                        finished: provenance.started.and_then(|_| now_ns()),
                        ..provenance
                    };
                    let (sink, report) =
                        (unfinished.commit(provenance)).map_err(|e| unwritten(path, e))?;
                    drop(sink);
                    job.keep_graph(&partial_path, &report, scratch.taken())?;
                    partial.1 = None;
                    report
                }
            };
            let written = job
                .store()
                .open(&partial_path)
                .map_err(io_error(&partial_path))?;
            let done = checked(threads, &|| build::check(&written, memory, progress))?;
            drop(written);
            if !named() {
                return Err(WriteError::Withdrawn);
            }
            job.succeed(&partial_path, path)?;
            let bytes = std::fs::metadata(path).map_or(0, |m| m.len());
            Ok((Written::File(path.to_path_buf(), bytes), report, done))
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// The form of the path of each file, one that exists and one that does not, and that it
    /// opens the file. The truth is the rule of Windows: a long path, or one with the name of a
    /// device, may mean the same file only with the prefix. On the network it stays too.
    #[test]
    fn a_path_has_the_prefix_only_where_it_needs_it() {
        // `CARGO_TARGET_TMPDIR` is set only for integration tests.
        let exe = std::env::current_exe().unwrap();
        let held = everygraph_oracle::scratch::Dir::new(exe.parent().unwrap(), "eg-canonical");
        let verbatim = std::fs::canonicalize(held.path()).unwrap();
        let text = verbatim.to_str().unwrap();
        let drive = text.strip_prefix(r"\\?\").unwrap();
        // The share of a drive that every Windows has for its administrators.
        let share = format!(r"\\localhost\{}", drive.replacen(':', "$", 1));
        let long = verbatim.join("a".repeat(150)).join("b".repeat(150));
        std::fs::create_dir_all(&long).unwrap();

        for (dir, name, prefix) in [
            (Path::new(drive), "e.eg", None),
            (verbatim.as_path(), "e.eg", None),
            (long.as_path(), "e.eg", Some(r"\\?\")),
            (verbatim.as_path(), "con.eg", Some(r"\\?\")),
            (Path::new(&share), "e.eg", Some(r"\\?\UNC\localhost\")),
        ] {
            let file = dir.join(name);
            let new = canonical(&file);
            std::fs::write(&file, name).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let found = canonical(&file);
            assert_eq!(new, found, "the same before the file exists and after");
            let found_text = found.to_str().unwrap();
            match prefix {
                Some(prefix) => assert!(found_text.starts_with(prefix), "{found_text}"),
                None => assert_eq!(found, Path::new(drive).join(name)),
            }
            assert_eq!(std::fs::read_to_string(&found).unwrap(), name);
            std::fs::remove_file(&found).unwrap();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A job without an output directory gets a directory of its user only: never a
    /// link, never one open to others.
    #[test]
    fn the_user_root_is_private_or_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        // The build directory, not the system's temporary one: `CARGO_TARGET_TMPDIR` is
        // set only for integration tests.
        let exe = std::env::current_exe().unwrap();
        let held = everygraph_oracle::scratch::Dir::new(exe.parent().unwrap(), "eg-user-root");
        let dir = held.path().to_path_buf();
        let cache = dir.join("cache");
        assert_eq!(
            user_root_in(Some(&cache), &dir).unwrap(),
            cache.join("everygraph")
        );
        let temp = dir.join("tmp");
        std::fs::create_dir(&temp).unwrap();
        let made = user_root_in(None, &temp).unwrap();
        let mode = std::fs::metadata(&made).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(user_root_in(None, &temp).is_err(), "open to others");
        std::fs::remove_dir(&made).unwrap();
        std::os::unix::fs::symlink(&dir, &made).unwrap();
        assert!(user_root_in(None, &temp).is_err(), "a link");
    }
}
