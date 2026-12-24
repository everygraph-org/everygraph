// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sinks: where graphs and spill files are written.
//!
//! Three shapes, one per way the lab wrote files, and one for formats updated in place:
//!
//! - [`AppendSink`]: one writer, front to back, through a large buffer.
//! - [`BlockWriter`]: a file of known length filled in place by many threads, in aligned
//!   blocks, after preallocating it. In the lab, 32 threads `pwrite`-ing into one output
//!   file did not scale (FINDINGS § B1); this writer is the proposed fix and has not
//!   been measured yet.
//! - [`SpillLogs`]: sharded temporary logs for an out-of-core build, read back as
//!   [`FileSource`]s. Through the page cache, never direct: for small appending temp
//!   writes `O_DIRECT` cost 74.6–81.4 s against 33.2–45.3 s (Friendster, 8 GB budget;
//!   FINDINGS § B1).
//! - [`FileSink`]: a file read and written at any offset, with durable syncs: the
//!   [`ByteSink`] of the `.eg` container's update protocol
//!   (`docs/spec/eg-container.md` § 8).

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;

use everygraph_core::{ByteSink, ByteSource, ReadError, SEGMENT_ALIGN, WriteError};

use crate::claim::{Claim, Use};
use crate::written::{WRITE_PIECE, Written};
use crate::{Bounce, FileSource, backend_error, check_bounds, sys};

/// The two header blocks of a container (`docs/spec/eg-container.md` § 2).
const HEADER_BLOCKS: u64 = 8192;

/// Buffer of an [`AppendSink`]: 1 MiB.
pub(crate) const APPEND_BUFFER: usize = 1 << 20;

/// A file written front to back through a 1 MiB buffer. It counts what was written, so
/// that a format writer can record offsets as it goes.
///
/// It refuses a file that a live [`MmapSource`](crate::MmapSource) of this process maps (see there), and
/// the file cannot be mapped until the sink is finished or dropped.
#[derive(Debug)]
pub struct AppendSink {
    /// The file holds the sink's claim (`Written`).
    out: BufWriter<ScratchFile>,
    position: u64,
}

/// A file written front to back by one writer, through the caller's buffer: a spill
/// file. Its bytes not yet on the drive count as memory the process holds, and are
/// written back when the room beside the ledger asks for it (the module `written` of
/// this crate). Every sink of this crate counts its file the same way.
#[derive(Debug)]
pub struct ScratchFile(Written);

impl ScratchFile {
    /// The most heap that one holds beside the value itself, which no ledger sees: an
    /// owner whose files grow in number with its input reserves it for each.
    pub const HEAP_BYTES: usize = Written::HEAP_BYTES;

    /// Writes through `file`.
    #[must_use]
    pub fn new(file: File) -> Self {
        Self(Written::new(file, None))
    }

    /// The file, once what was written is on the drive when a memory limit needs it.
    /// A spill file without a name that is dropped instead takes its pages with it.
    ///
    /// # Errors
    ///
    /// The writeback failed.
    pub fn into_file(self) -> io::Result<File> {
        self.0.into_file()
    }
}

impl Write for ScratchFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.file().write(&buf[..buf.len().min(WRITE_PIECE)])?;
        self.0.wrote(n)?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.file().flush()
    }
}

impl AppendSink {
    /// Creates `path`, or truncates it.
    ///
    /// # Errors
    ///
    /// The file cannot be created, or a live `MmapSource` of this process maps it
    /// ([`io::ErrorKind::ResourceBusy`]; nothing is truncated then).
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        let (file, claim) =
            open_claimed(OpenOptions::new().write(true), path.as_ref(), Use::Write)?;
        file.set_len(0)?;
        Ok(Self::with_claim(file, claim))
    }

    /// Appends to `file` from its current position; [`position`](Self::position) counts
    /// from 0 regardless.
    ///
    /// # Errors
    ///
    /// The file's identity cannot be read, or a live `MmapSource` of this process maps
    /// it ([`io::ErrorKind::ResourceBusy`]).
    pub fn from_file(file: File) -> io::Result<Self> {
        let claim = Claim::take(&file, Use::Write)?;
        Ok(Self::with_claim(file, claim))
    }

    fn with_claim(file: File, claim: Claim) -> Self {
        let file = ScratchFile(Written::new(file, Some(claim)));
        Self {
            out: BufWriter::with_capacity(APPEND_BUFFER, file),
            position: 0,
        }
    }

    /// Bytes written so far.
    #[must_use]
    pub const fn position(&self) -> u64 {
        self.position
    }

    /// Flushes the buffer and syncs the file, which then leaves the count of written
    /// pages; returns the bytes written. For a writer that keeps the sink to the end.
    #[cfg(feature = "tables")]
    pub(crate) fn sync(&mut self) -> io::Result<u64> {
        self.out.flush()?;
        self.out.get_ref().0.sync()?;
        Ok(self.position)
    }

    /// Flushes the buffer and returns the file, for the caller to `sync_all` if the
    /// output must be durable. From here on the file may be mapped; the caller must not
    /// write through the returned handle while it is.
    ///
    /// # Errors
    ///
    /// The final write failed.
    pub fn finish(self) -> io::Result<File> {
        self.out
            .into_inner()
            .map_err(io::IntoInnerError::into_error)
            .and_then(ScratchFile::into_file)
    }
}

impl Write for AppendSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.out.write(buf)?;
        self.position += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// A file of a length known in advance, written in place by any number of threads at
/// once, in blocks of [`SEGMENT_ALIGN`] bytes.
///
/// The file is preallocated when it is created (`fallocate` on Linux; elsewhere it is
/// extended to its length). Every write starts at a multiple of the block size and
/// covers whole blocks, except the write that ends the file. In direct mode
/// ([`create`](Self::create) with `direct`) blocks bypass the page cache; a block
/// whose bytes are aligned in memory ([`AlignedBuf`](everygraph_core::AlignedBuf))
/// goes to the device without a copy.
/// The rules are the same in both modes, so a caller can switch between them freely.
///
/// Like [`AppendSink`], it refuses a file that a live [`MmapSource`](crate::MmapSource) of this process
/// maps, and holds the file against mapping until it is finished.
#[derive(Debug)]
pub struct BlockWriter {
    /// With the writer's claim.
    file: Written,
    len: u64,
    direct: bool,
}

impl BlockWriter {
    /// Creates (or truncates) `path` and preallocates `len` bytes. With `direct`, the
    /// writes bypass the page cache where the platform and file system allow it
    /// ([`is_direct`](Self::is_direct)).
    ///
    /// # Errors
    ///
    /// The file cannot be created or preallocated (for example, the disk is full), or a
    /// live `MmapSource` of this process maps it ([`io::ErrorKind::ResourceBusy`];
    /// nothing is truncated then).
    pub fn create(path: impl AsRef<Path>, len: u64, direct: bool) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let (file, claim, direct) = if direct {
            options.create(true).truncate(false);
            let (file, direct) = sys::open_uncached(&options, path.as_ref())?;
            let claim = Claim::take(&file, Use::Write)?;
            (file, claim, direct)
        } else {
            let (file, claim) = open_claimed(&mut options, path.as_ref(), Use::Write)?;
            (file, claim, false)
        };
        // Truncate only once the claim is held: no map can exist from here on.
        file.set_len(0)?;
        sys::preallocate(&file, len)?;
        Ok(Self {
            file: Written::new(file, Some(claim)),
            len,
            direct,
        })
    }

    /// Length of the file being written.
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file has length 0.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether writes bypass the page cache.
    #[must_use]
    pub const fn is_direct(&self) -> bool {
        self.direct
    }

    /// Writes `data` at `offset`. Several threads may write disjoint ranges at once.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] if `offset` is not a multiple of
    /// [`SEGMENT_ALIGN`], if `data` is not a whole number of blocks and does not end the
    /// file, or if it would end past the file's length; otherwise the write failed.
    pub fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        let align = SEGMENT_ALIGN as u64;
        let end = offset.checked_add(data.len() as u64);
        let ends_file = end == Some(self.len);
        if !offset.is_multiple_of(align)
            || end.is_none_or(|end| end > self.len)
            || (!data.len().is_multiple_of(SEGMENT_ALIGN) && !ends_file)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "block write of {} bytes at offset {offset} into a file of {} bytes is not \
                     aligned to {SEGMENT_ALIGN}-byte blocks or does not fit",
                    data.len(),
                    self.len
                ),
            ));
        }
        let aligned_in_memory = data.as_ptr().align_offset(SEGMENT_ALIGN) == 0;
        if !self.direct {
            // Pieces of whole blocks: `WRITE_PIECE` is a multiple of the block size.
            let mut at = offset;
            for piece in data.chunks(WRITE_PIECE) {
                sys::write_all_at(self.file.file(), piece, at)?;
                self.file.wrote(piece.len())?;
                at += piece.len() as u64;
            }
            return Ok(());
        }
        if aligned_in_memory && data.len().is_multiple_of(SEGMENT_ALIGN) {
            return sys::write_all_at(self.file.file(), data, offset);
        }
        // Direct and not aligned in memory, or the last partial block: copy into an
        // aligned buffer, padding the last block with zeros (`finish` cuts it off).
        let mut bounce = Bounce::new();
        let bounce = &mut bounce.0[..];
        let mut at = offset;
        for piece in data.chunks(bounce.len()) {
            let padded = piece.len().next_multiple_of(SEGMENT_ALIGN);
            bounce[..piece.len()].copy_from_slice(piece);
            bounce[piece.len()..padded].fill(0);
            sys::write_all_at(self.file.file(), &bounce[..padded], at)?;
            at += piece.len() as u64;
        }
        Ok(())
    }

    /// Sets the file to its exact length (a padded last block is cut off) and returns
    /// it, for the caller to `sync_all` if the output must be durable.
    ///
    /// # Errors
    ///
    /// The length cannot be set, or the writeback failed.
    pub fn finish(self) -> io::Result<File> {
        self.file.file().set_len(self.len)?;
        self.file.into_file()
    }
}

/// A file read and written in place, at any offset, by one writer: the
/// [`ByteSink`] that `everygraph_format::container::Writer` commits through.
///
/// [`sync`](ByteSink::sync) is `fsync` (`File::sync_all`: data and length). Writes go
/// straight to the file (`pwrite`), unbuffered: the container writes sections in
/// pieces the caller chose, and a commit in a few large writes.
///
/// **One writer at a time, across processes** (`design/DECISIONS.md`, "A second writer
/// on a graph file is refused"). The sink holds an exclusive lock on its file for as
/// long as it lives, and a second `FileSink` on the file, in this process or another,
/// is refused at once with [`io::ErrorKind::ResourceBusy`]; nothing waits. The sink
/// releases the lock when it is dropped, and the operating system when the process
/// dies, so a crash never leaves a stale lock. On Unix it is `File::try_lock` (`flock`), which
/// is **advisory**: a program that does not take it (an editor, `cp`, `dd`) is not
/// stopped; where the platform has no such lock (`File::try_lock` is `Unsupported`), only
/// the guard within the process remains. On Windows it is the share mode of the open
/// (not `File::try_lock`, whose mandatory lock would stop readers too): no other handle
/// may open the file for writing while the sink is open, whichever program asks.
/// Within the process no other sink of this crate may open the file either.
///
/// **Replacing the file.** The lock is on the open file, not on its name. A sink that
/// finds the file at its path replaced while it opens opens it again; one that is open
/// when the file is replaced by a rename writes to the old file, and its commits are
/// lost. So an in-place compaction holds a `FileSink` on the original until [`persist`]
/// has returned.
///
/// **Memory maps.** The sink may be open on a file that a live [`MmapSource`](crate::MmapSource) of this
/// process maps, and the file may be mapped while it is: each write or length change
/// that would reach a mapped range is refused ([`io::ErrorKind::ResourceBusy`]). A container's commit touches only its header
/// blocks and the bytes from the committed end on, so it goes through beside a map of
/// `8192 … committed end`, and on Unix fails beside a whole-file map (on Windows there
/// is no guard). Other processes are not guarded (see `MmapSource`).
///
/// **Windows and maps of other processes.** Windows refuses to shorten a file that
/// another process maps. The sink then takes a [`set_len`](ByteSink::set_len) to 8192
/// bytes or more for a container's cut of its uncommitted tail, and leaves the bytes
/// past the new length in place (the container allows them, spec § 7). Any user of a
/// `FileSink` that shortens a file to 8192 bytes or more gets that behaviour too; a
/// shorter length, and [`create`](Self::create), fail with the system's error.
#[derive(Debug)]
pub struct FileSink {
    /// With the sink's claim.
    file: Locked,
    len: u64,
}

impl FileSink {
    /// Creates `path`, or empties it — at once and without a sync. Never point it at
    /// a live `NAME.eg`: write a new graph or a compacted copy to a temporary name and
    /// [`persist`] it over the old one.
    ///
    /// # Errors
    ///
    /// The file cannot be created; another `FileSink` holds it, in this process or
    /// another, or another sink of this process writes it, or a live `MmapSource` of
    /// this process maps any of it ([`io::ErrorKind::ResourceBusy`]; nothing is
    /// truncated then).
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = open_alone(
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false),
            path.as_ref(),
        )?;
        let len = file.0.file().metadata()?.len();
        let mut sink = Self { file, len };
        sink.resize(0, false)?;
        Ok(sink)
    }

    /// Opens the existing file `path` for reading and writing; nothing is changed.
    ///
    /// # Errors
    ///
    /// The file cannot be opened; another `FileSink` holds it, in this process or
    /// another, or another sink of this process writes it
    /// ([`io::ErrorKind::ResourceBusy`]).
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = open_alone(OpenOptions::new().read(true).write(true), path.as_ref())?;
        let len = file.0.file().metadata()?.len();
        Ok(Self { file, len })
    }

    /// Sets the length, unless that would cut off or extend into a mapped range.
    ///
    /// With `tail_cut`, the container's cut of what lies past its new committed end
    /// (`docs/spec/eg-container.md` § 8, step 1): Windows refuses to shorten a file that
    /// another process maps, and the bytes past `len` then stay in the file, never read
    /// through the sink, until a later cut succeeds. A container allows a file longer
    /// than its committed end (§ 7). Any other refused shortening is an error.
    fn resize(&mut self, len: u64, tail_cut: bool) -> io::Result<()> {
        let file = self.file.0.file();
        match self
            .file
            .0
            .claim()
            .guard(self.len.min(len)..u64::MAX, || file.set_len(len))
        {
            Err(e) if tail_cut && sys::is_user_mapped(&e) && file.metadata()?.len() > len => {}
            result => result?,
        }
        self.len = len;
        Ok(())
    }
}

/// Opens `path` with `options` for a [`FileSink`]: held alone in this process, and
/// locked against writers in other processes.
///
/// A file replaced by a rename between the open and the lock (an in-place compaction,
/// [`persist`]) is not the file at `path` any more, and a commit to it would be lost: so
/// on Unix the locked file must still be the one at `path`, by device and inode, or it
/// is opened again.
fn open_alone(options: &mut OpenOptions, path: &Path) -> io::Result<Locked> {
    let refused = |who: String| {
        io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!("{}: {who}; run again once it has finished", path.display()),
        )
    };
    sys::lock_options(options);
    for _ in 0..3 {
        let file = options.open(path).map_err(|e| {
            if sys::is_sharing_violation(&e) {
                refused("another program has this file open".to_owned())
            } else {
                e
            }
        })?;
        #[cfg(all(test, unix))]
        tests::opened(path);
        let claim = Claim::take(&file, Use::WriteAlone)?;
        if !sys::try_lock(&file)? {
            let who = sys::lock_holder(&file).map_or_else(
                || "another process is writing this file".to_owned(),
                |pid| format!("process {pid} is writing this file"),
            );
            return Err(refused(who));
        }
        let file = Locked(Written::new(file, Some(claim)));
        if sys::same_file(file.0.file(), path)? {
            return Ok(file);
        }
    }
    Err(refused(
        "the file was replaced while it was being opened".to_owned(),
    ))
}

/// A file under the lock of [`sys::try_lock`], which is released when this is dropped.
/// Closing the file is not enough: the lock lasts while any copy of the open file does,
/// and a child process that another thread is starting holds a copy of every open file
/// until its `exec`.
#[derive(Debug)]
struct Locked(Written);

impl Drop for Locked {
    fn drop(&mut self) {
        sys::unlock(self.0.file());
    }
}

impl ByteSource for FileSink {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        check_bounds(offset, buf.len(), self.len)?;
        sys::read_exact_at(self.file.0.file(), buf, offset).map_err(backend_error)
    }
}

impl ByteSink for FileSink {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(WriteError::TooLarge { len: u64::MAX })?;
        if data.is_empty() && end > self.len {
            // A write of nothing past the end still extends the sink (the contract).
            return self.resize(end, false).map_err(write_error);
        }
        let written = &self.file.0;
        written
            .claim()
            .guard(offset..end, || {
                let mut at = offset;
                for piece in data.chunks(WRITE_PIECE) {
                    sys::write_all_at(written.file(), piece, at)?;
                    written.wrote(piece.len())?;
                    at += piece.len() as u64;
                }
                Ok(())
            })
            .map_err(write_error)?;
        self.len = self.len.max(end);
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        // A container's committed end is past its header blocks (spec § 2, § 8): only a
        // cut at or past them can be its tail cut. `Writer::create` empties the file
        // first, and that must fail if the file is mapped.
        let tail_cut = len >= HEADER_BLOCKS;
        self.resize(len, tail_cut).map_err(write_error)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.file.0.sync().map_err(write_error)
    }
}

fn write_error(error: io::Error) -> WriteError {
    WriteError::Backend(Box::new(error))
}

/// Opens `path` with `options`, creating it if needed but not truncating it, and claims
/// it for writing: a file that a live map holds is refused before anything changes.
fn open_claimed(
    options: &mut OpenOptions,
    path: &Path,
    used_for: Use,
) -> io::Result<(File, Claim)> {
    let file = options.create(true).truncate(false).open(path)?;
    let claim = Claim::take(&file, used_for)?;
    Ok((file, claim))
}

/// Gives the file `partial` the name `destination`, replacing what had that name, and
/// makes the new name durable: the last step of writing a graph (`NAME.eg.partial` →
/// `NAME.eg`, ux-contract C-1) or of a compaction. At every instant `destination` is
/// either the old file or the new one, whole.
///
/// A writer that holds the old file open keeps writing to it after the rename, and its
/// commits are lost. So a compaction in place holds a [`FileSink`] on `destination`
/// (which refuses every other writer) from before it reads the original until this
/// function has returned.
///
/// The caller has made the file's content durable first (a container's commit does).
/// Both paths must be on the same file system. On Unix the rename is `rename(2)` and
/// the directory holding `destination` is then synced, which is what makes the rename
/// itself survive a power cut. On Windows the rename is `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING` (std's `rename`); std offers no write-through flag and
/// no way to sync a directory there, so the rename is durable only once NTFS commits
/// its journal (a power cut just after may leave the old file under the name; never a
/// mixture). `MOVEFILE_WRITE_THROUGH` would not change that: Microsoft documents it as
/// flushing a move done as a copy and a delete, between volumes, and both paths here
/// are on one volume. Calling it would need a foreign function of our own.
///
/// # Errors
///
/// The rename failed (nothing changed), or the directory could not be synced (the
/// rename happened; it may not survive a power cut).
pub fn persist(partial: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    let destination = destination.as_ref();
    std::fs::rename(partial.as_ref(), destination)?;
    #[cfg(unix)]
    {
        let dir = match destination.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        let dir = File::open(dir)?;
        #[cfg(test)]
        tests::renamed(&dir);
        dir.sync_all()?;
    }
    Ok(())
}

/// Sharded temporary logs: append-only files that an out-of-core build spills into and
/// reads back.
///
/// Each shard is one temporary file behind its own lock, so workers appending to
/// different shards do not wait for each other; a worker is expected to batch its
/// records and append large pieces, as the lab's ingest did (8 MiB per spill chunk).
/// The files are deleted by the operating system when the last handle to them closes
/// (unlinked at creation on Unix), so nothing is left behind, even after a crash.
#[derive(Debug)]
pub struct SpillLogs {
    shards: Vec<Mutex<AppendSink>>,
}

impl SpillLogs {
    /// Creates `shards` empty logs in `dir`.
    ///
    /// # Errors
    ///
    /// A file cannot be created in `dir`.
    pub fn create(dir: impl AsRef<Path>, shards: usize) -> io::Result<Self> {
        let shards = (0..shards)
            .map(|_| {
                Ok(Mutex::new(AppendSink::from_file(sys::create_temp(
                    dir.as_ref(),
                )?)?))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self { shards })
    }

    /// Number of shards.
    #[must_use]
    pub fn shards(&self) -> usize {
        self.shards.len()
    }

    /// Appends `bytes` to shard `shard`.
    ///
    /// # Errors
    ///
    /// The write failed, or a thread panicked while appending to this shard (its
    /// contents are then unknown).
    ///
    /// # Panics
    ///
    /// If `shard` is not below [`shards`](Self::shards).
    pub fn append(&self, shard: usize, bytes: &[u8]) -> io::Result<()> {
        self.shards[shard]
            .lock()
            .map_err(|_| io::Error::other("a writer panicked while appending to this spill shard"))?
            .write_all(bytes)
    }

    /// Flushes every shard and returns them, in shard order, as sources to read back.
    /// Each file is deleted when its source is dropped.
    ///
    /// # Errors
    ///
    /// A final write failed, or a writer had panicked (see [`append`](Self::append)).
    pub fn finish(self) -> io::Result<Vec<FileSource>> {
        self.shards
            .into_iter()
            .map(|shard| {
                let sink = shard.into_inner().map_err(|_| {
                    io::Error::other("a writer panicked while appending to this spill shard")
                })?;
                FileSource::from_file(sink.finish()?)
            })
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::MetadataExt as _;
    use std::path::PathBuf;

    use super::*;
    use crate::test_dir::TestDir;

    /// The path over which the hook of `open_alone` renames another file, once.
    static RENAME_OVER: Mutex<Option<PathBuf>> = Mutex::new(None);

    /// The directories that `persist` syncs, by device and inode, while a test watches.
    static SYNCED: Mutex<Option<Vec<(u64, u64)>>> = Mutex::new(None);

    /// Called by `open_alone` between the open and the lock.
    pub(super) fn opened(path: &Path) {
        let mut over = RENAME_OVER.lock().unwrap();
        if over.as_deref() == Some(path) {
            *over = None;
            let new = path.with_extension("new");
            std::fs::write(&new, b"new").unwrap();
            std::fs::rename(new, path).unwrap();
        }
    }

    /// Called by `persist` between the rename and the sync of the directory.
    pub(super) fn renamed(dir: &File) {
        if let Some(synced) = SYNCED.lock().unwrap().as_mut() {
            let meta = dir.metadata().unwrap();
            synced.push((meta.dev(), meta.ino()));
        }
    }

    /// A file renamed over the path between the open and the lock of a `FileSink` (an
    /// in-place compaction's `persist`) is not the file the sink updates: it opens the
    /// path again and holds the file now there, by device and inode.
    #[test]
    fn a_sink_holds_the_file_renamed_over_its_path_between_the_open_and_the_lock() {
        let dir = TestDir::new("renamed-over");
        let path = dir.join("graph");
        std::fs::write(&path, b"old").unwrap();
        *RENAME_OVER.lock().unwrap() = Some(path.clone());
        let sink = FileSink::open(&path).unwrap();
        assert_eq!(*RENAME_OVER.lock().unwrap(), None, "the hook ran");
        let (held, named) = (
            sink.file.0.file().metadata().unwrap(),
            path.metadata().unwrap(),
        );
        assert_eq!((held.dev(), held.ino()), (named.dev(), named.ino()));
    }

    /// Once the rename is done, a power cut loses it unless the directory that holds the
    /// destination is on the drive: `persist` syncs that directory, not the working one.
    #[test]
    fn persist_syncs_the_directory_of_the_destination() {
        let dir = TestDir::new("persist-sync");
        std::fs::write(dir.join("partial"), b"x").unwrap();
        *SYNCED.lock().unwrap() = Some(Vec::new());
        persist(dir.join("partial"), dir.join("done")).unwrap();
        let synced = SYNCED.lock().unwrap().take().unwrap();
        let meta = dir.metadata().unwrap();
        assert_eq!(synced, [(meta.dev(), meta.ino())]);
        assert_eq!(std::fs::read(dir.join("done")).unwrap(), b"x");
    }

    /// A copy of the open file, the one a child process holds between its `fork` and its
    /// `exec`, does not keep the lock once the sink is dropped. (Windows children inherit
    /// no handle that std opens.)
    #[test]
    fn a_dropped_sink_leaves_no_lock_on_a_copy_of_its_file() {
        let dir = TestDir::new("lock-copy");
        let path = dir.join("graph");
        let sink = FileSink::create(&path).unwrap();
        let copy = sink.file.0.file().try_clone().unwrap();
        drop(sink);
        FileSink::open(&path).unwrap();
        drop(copy);
    }
}
