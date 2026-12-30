// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether the disks of a build have room for what it writes (`docs/ux-contract.md` P-5).

use std::io;
use std::path::Path;

use everygraph_ingest::build::{Files, Room};
use everygraph_ingest::native::{self, Spec};

use crate::build::directory;
use crate::message::{Known, Message, PythonCall, Shortage, Warning};

const INGEST: &str = "ingest";

/// Where a build writes: the folder of its scratch, and its graph file.
#[derive(Clone, Copy, Debug)]
pub struct Disks<'a> {
    /// The folder that the directory of its job goes in.
    pub scratch: &'a Path,
    /// Its graph file; `None` where that goes to memory.
    pub output: Option<&'a Path>,
}

impl Disks<'_> {
    /// Checks the disks before the work of the job `spec`, whose files take `room`: the refusal
    /// where even the least does not fit, a warning where the most does not. What a run of the
    /// same job left there is room for its files. Where the system does not say what is free,
    /// nothing is said. `asked` is the call in Python, which the ways of the refusal write again.
    ///
    /// # Errors
    ///
    /// The refusal.
    pub fn check(
        &self,
        room: &Room,
        spec: &Spec,
        asked: PythonCall<'_>,
    ) -> Result<Vec<Warning>, Box<Message>> {
        let left = native::left(self.scratch, spec, self.output);
        if let Some(short) = self.short(room.least, left, Known::AtLeast).first() {
            return Err(Box::new(short.refusal(INGEST, Some((asked, "out")))));
        }
        let next = "It counts again once its input is read, and stops there if it does not fit.";
        let (files, known) = match room.most {
            Some(most) => (most, Known::UpTo),
            None => (room.likely, Known::About),
        };
        let may_be_short = self.short(files, left, known);
        Ok((may_be_short.iter())
            .map(|short| short.warning(INGEST, next))
            .collect())
    }

    /// Checks the disks again once the job `spec` has its plain text, of whose sample `room` is.
    ///
    /// # Errors
    ///
    /// One whose cause is the [`Shortage`], where even the least does not fit.
    pub fn check_copied(&self, room: &Room, spec: &Spec) -> io::Result<()> {
        let left = native::left(self.scratch, spec, self.output);
        full(self.short(room.least, left, Known::AtLeast))
    }

    /// Checks the disks at the cut of a build, for the files that it still writes, `room`.
    ///
    /// # Errors
    ///
    /// As [`check_copied`](Self::check_copied).
    pub fn check_counted(&self, room: &Room) -> io::Result<()> {
        full(self.short(room.least, Files::default(), Known::Counted))
    }

    /// The disks that `files` do not fit, beside `left` of them that are there.
    fn short(&self, files: Files, left: Files, known: Known) -> Vec<Shortage> {
        let files = files.beside(left);
        let of_scratch = free(self.scratch)
            .and_then(|free| Shortage::of_scratch(self.scratch, files.scratch, free, known));
        let of_file = self
            .output
            .and_then(|path| short_of_file(path, files.output, known));
        let short: Vec<_> = of_scratch.into_iter().chain(of_file).collect();
        if !short.is_empty() {
            return short;
        }
        let both = || {
            let path = self.output?;
            let free = free(self.scratch)?;
            let one = everygraph_io::same_disk(self.scratch, directory(path));
            (one && files.both > free).then(|| Shortage {
                scratch: Some((self.scratch.to_path_buf(), files.scratch)),
                file: Some((path.to_path_buf(), files.output)),
                needs: files.both,
                free,
                known,
            })
        };
        both().into_iter().collect()
    }
}

/// The bytes free on the disk of the folder `at`, where the system says it.
fn free(at: &Path) -> Option<u64> {
    everygraph_io::storage(at)?.free_bytes
}

/// What the file at `path`, of so many `bytes`, lacks on its disk; `None` where it fits, or where
/// the system does not say what is free.
#[must_use]
pub fn short_of_file(path: &Path, bytes: u64, known: Known) -> Option<Shortage> {
    Shortage::of_file(path, bytes, free(directory(path))?, known)
}

/// The error of the first of `short`, as of a disk that is full: what the job finished is kept.
fn full(short: Vec<Shortage>) -> io::Result<()> {
    match short.into_iter().next() {
        Some(short) => Err(io::Error::new(io::ErrorKind::StorageFull, short)),
        None => Ok(()),
    }
}
