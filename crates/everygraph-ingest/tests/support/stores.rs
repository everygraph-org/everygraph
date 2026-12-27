// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Stores of a job for the tests that run it hundreds of times: files whose syncs
//! reach no disk. What a sync makes durable is the business of the crash model
//! (`tests/all/crash.rs`) and of `everygraph_io::faults`; here a real sync
//! would only add minutes.

use std::io;
use std::path::Path;

use everygraph_core::{ByteSink, ByteSource, ReadError, WriteError};
use everygraph_ingest::native::{Disk, ReadBack, Store};
use everygraph_io::FileSink;

/// A file whose sync does nothing.
pub struct Unsynced(pub FileSink);

impl ByteSource for Unsynced {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.0.read_at(offset, buf)
    }
}

impl ByteSink for Unsynced {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.0.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.0.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        Ok(())
    }
}

/// [`Disk`] with no sync: files [`Unsynced`], renames without a sync of the directory.
#[derive(Clone, Copy, Debug, Default)]
pub struct Quick;

impl Store for Quick {
    type File = Unsynced;
    type Source = ReadBack;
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

    fn create(&self, path: &Path) -> io::Result<Unsynced> {
        Ok(Unsynced(Disk.create(path)?))
    }

    fn open(&self, path: &Path) -> io::Result<ReadBack> {
        Disk.open(path)
    }

    fn open_lookups(&self, path: &Path) -> io::Result<ReadBack> {
        Disk.open_lookups(path)
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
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

/// [`Quick`] that says it is held in memory: what a job then reserves is told on every
/// system.
#[derive(Clone, Copy, Debug, Default)]
pub struct InMemory;

impl Store for InMemory {
    type File = Unsynced;
    type Source = ReadBack;
    type Lock = <Disk as Store>::Lock;

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        Quick.create_dir(path)
    }

    fn owned(&self, path: &Path) -> bool {
        Quick.owned(path)
    }

    fn lock(&self, path: &Path) -> io::Result<Option<Self::Lock>> {
        Quick.lock(path)
    }

    fn create(&self, path: &Path) -> io::Result<Unsynced> {
        Quick.create(path)
    }

    fn open(&self, path: &Path) -> io::Result<ReadBack> {
        Quick.open(path)
    }

    fn open_lookups(&self, path: &Path) -> io::Result<ReadBack> {
        Quick.open_lookups(path)
    }

    fn in_memory(&self, _: &Path) -> bool {
        true
    }

    fn persist(&self, from: &Path, to: &Path) -> io::Result<()> {
        Quick.persist(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        Quick.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        Quick.remove_dir(path)
    }

    fn list(&self, path: &Path) -> io::Result<Vec<String>> {
        Quick.list(path)
    }
}
