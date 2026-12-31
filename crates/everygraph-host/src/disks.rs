// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether the disks of a step have room for what it writes (`docs/ux-contract.md` P-5). What was
//! counted of its files refuses it, and what is estimated of them warns.

use std::path::Path;

use everygraph_core::Sure;
use everygraph_ingest::build::{Files, Room};
use everygraph_ingest::native::{self, Spec};
use everygraph_io::table::FileSize;

use crate::build::directory;
use crate::message::{self, Estimate, NoRoom, Places, Shortage, Warning};

/// Where a build writes: the folder of its scratch, and its graph file.
#[derive(Clone, Copy, Debug)]
pub struct Disks<'a> {
    /// The folder that the directory of its job goes in.
    pub scratch: &'a Path,
    /// Its graph file; `None` where that goes to memory.
    pub output: Option<&'a Path>,
}

/// When a build checks its disks.
#[derive(Clone, Copy, Debug)]
pub enum When<'a> {
    /// Before the work of this job.
    Before(&'a Spec),
    /// Once this job has its plain text.
    Copied(&'a Spec),
    /// At its cut, for the files that it writes from there on.
    Counted,
}

impl Disks<'_> {
    /// Checks the disks for the files of a build, which take `room`: the refusal where even their
    /// least does not fit, a warning where what is likely does not. What a stopped run of the job
    /// left there is room for its files, and one that kept its identifiers is checked at its cut
    /// alone. Where the system does not say what is free, nothing is said.
    ///
    /// # Errors
    ///
    /// The refusal.
    pub fn check(&self, room: &Room, when: When<'_>) -> Result<Vec<Warning>, NoRoom> {
        let left = match when {
            When::Before(spec) | When::Copied(spec) => {
                match native::left(self.scratch, spec, self.output) {
                    Some(left) => left,
                    None => return Ok(Vec::new()),
                }
            }
            When::Counted => Files::default(),
        };
        refused(room.least.map(|files| self.short(files.beside(left))))?;
        let still = !matches!(when, When::Before(_));
        let short = self.short(room.likely.beside(left));
        Ok((short.iter())
            .map(|short| short.warning("ingest", Estimate::About, still))
            .collect())
    }

    /// The disks that `files` do not fit.
    fn short(&self, files: Files) -> Vec<Shortage> {
        let scratch = || self.scratch.to_path_buf();
        let short = match self.output {
            Some(output) if everygraph_io::same_disk(self.scratch, directory(output)) => {
                let both = Places::Both {
                    scratch: (scratch(), files.scratch),
                    file: (output.to_path_buf(), files.output),
                };
                [short(both, self.scratch, files.both), None]
            }
            output => [
                short(Places::Scratch(scratch()), self.scratch, files.scratch),
                output.and_then(|output| short_of_file(output, files.output)),
            ],
        };
        short.into_iter().flatten().collect()
    }
}

/// Checks, before the work of `step`, that the disk of the file at `path` has room for it: the
/// refusal where it has less than the `least` that the file takes, a warning where it has less than
/// the `most`.
///
/// # Errors
///
/// The refusal.
pub fn check_file(
    step: &str,
    path: &Path,
    (least, most): FileSize,
) -> Result<Option<Warning>, NoRoom> {
    refused(least.map(|least| short_of_file(path, least)))?;
    Ok(may_fill(step, path, most, false))
}

/// The warning that the disk of the file at `path`, which `step` is about to write, or `still`
/// writes, may have no room for it: it takes `most` bytes at the most.
#[must_use]
pub fn may_fill(step: &str, path: &Path, most: u64, still: bool) -> Option<Warning> {
    Some(short_of_file(path, most)?.warning(step, Estimate::UpTo, still))
}

/// The warning that the disk of the folder `at` may have no room for the scratch that `step` is about
/// to write there: `most` bytes at the most.
pub(crate) fn scratch_may_fill(step: &str, at: &Path, most: u64) -> Option<Warning> {
    let short = short(Places::Scratch(at.to_path_buf()), at, most)?;
    Some(short.warning(step, Estimate::UpTo, false))
}

/// The warning that the disk of the file at `path` may have no room for the bytes that a map adds to
/// it: about `most` at the most.
pub(crate) fn may_not_grow(path: &Path, most: u64) -> Option<Warning> {
    let free = everygraph_io::storage(directory(path))?.free_bytes?;
    (most > free).then(|| message::may_not_grow(path, most, free))
}

/// What `files`, of so many `bytes`, lack on the disk of the folder `at`; `None` where they fit, or
/// where the system does not say what is free.
fn short(files: Places, at: &Path, bytes: u64) -> Option<Shortage> {
    let free = everygraph_io::storage(at)?.free_bytes?;
    (bytes > free).then_some(Shortage {
        files,
        needs: bytes,
        free,
    })
}

/// [`short`] of the file at `path`.
fn short_of_file(path: &Path, bytes: u64) -> Option<Shortage> {
    short(Places::File(path.to_path_buf()), directory(path), bytes)
}

/// The refusal of the first of `short`. A file system that compresses its files may hold them in
/// fewer bytes: there nothing is refused.
fn refused(short: Sure<impl IntoIterator<Item = Shortage>>) -> Result<(), NoRoom> {
    let as_they_are = |short: &Shortage| {
        let folders = match &short.files {
            Places::Scratch(folder) => [Some(&**folder), None],
            Places::File(file) => [Some(directory(file)), None],
            Places::Both { scratch, file } => [Some(&*scratch.0), Some(directory(&file.0))],
        };
        !folders.into_iter().flatten().any(everygraph_io::compresses)
    };
    let sure = short.map(|short| short.into_iter().filter(as_they_are));
    NoRoom::of(sure).map_or(Ok(()), Err)
}
