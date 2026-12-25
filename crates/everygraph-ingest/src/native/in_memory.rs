// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Scratch on a file system held in memory, which counts against the budget
//! (`docs/ux-contract.md` P-18).

use std::io::{self, Write};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use everygraph_core::{
    AccessHint, ByteSource, InsufficientBudget, Memory, MemoryKind, ReadError, Reservation, widen,
};

use crate::ids::Scratch;
use crate::text::SCRATCH_IN_MEMORY;

/// The files of `scratch`, each reserved before it is written and until it is dropped where
/// they are held in memory. A write that the budget does not hold fails with its refusal,
/// which the build gives as its own (`From<io::Error> for BuildError`).
pub(crate) struct InMemory<'a, Sc> {
    scratch: &'a Sc,
    /// `None` for scratch on a disk.
    files: Option<Files>,
}

/// What the files hold together.
#[derive(Clone)]
struct Files(Arc<Mutex<Held>>);

struct Held {
    /// The bytes of the files, and those [set aside](Scratch::set_aside) for them: the more
    /// of the two is reserved.
    files: u64,
    aside: u64,
    reserved: Reservation,
}

impl Files {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Held {
    /// Reserves `files` bytes of files and `aside` set aside for them.
    fn hold(&mut self, files: u64, aside: u64) -> Result<(), InsufficientBudget> {
        self.reserved.try_resize(files.max(aside))?;
        (self.files, self.aside) = (files, aside);
        Ok(())
    }
}

impl<'a, Sc> InMemory<'a, Sc> {
    /// The files of `scratch`, reserved in `memory` if there is one.
    pub(crate) fn new(scratch: &'a Sc, memory: Option<&Memory>) -> Self {
        let files = memory.map(|memory| {
            Files(Arc::new(Mutex::new(Held {
                files: 0,
                aside: 0,
                reserved: Reservation::empty(memory, SCRATCH_IN_MEMORY, MemoryKind::Anonymous),
            })))
        });
        Self { scratch, files }
    }
}

impl<Sc: Scratch> Scratch for InMemory<'_, Sc> {
    type Source = Reserved<Sc::Source>;
    type Writer = Reserved<Sc::Writer>;

    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer> {
        let file = self.scratch.create(purpose)?;
        let part = self.files.clone().map(|files| Part { files, bytes: 0 });
        Ok(Reserved { file, part })
    }

    fn seal(&self, writer: Self::Writer) -> io::Result<Self::Source> {
        let Reserved { file, part } = writer;
        let file = self.scratch.seal(file)?;
        Ok(Reserved { file, part })
    }

    fn in_memory(&self) -> Option<u64> {
        self.files.as_ref().map(|f| f.lock().reserved.bytes())
    }

    fn set_aside(&self, bytes: u64) -> Result<(), InsufficientBudget> {
        self.files.as_ref().map_or(Ok(()), |files| {
            let mut held = files.lock();
            let files = held.files;
            held.hold(files, bytes)
        })
    }
}

/// A file of the scratch, written or read back, and its part of what they hold.
pub(crate) struct Reserved<T> {
    file: T,
    part: Option<Part>,
}

/// The bytes of one of `files`, given back with it.
struct Part {
    files: Files,
    bytes: u64,
}

impl Drop for Part {
    fn drop(&mut self) {
        let mut held = self.files.lock();
        let (files, aside) = (held.files - self.bytes, held.aside);
        held.hold(files, aside).expect("no more than it held");
    }
}

impl<W: Write> Write for Reserved<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(part) = &mut self.part {
            let bytes = widen(buf.len());
            let mut held = part.files.lock();
            let (files, aside) = (held.files + bytes, held.aside);
            held.hold(files, aside).map_err(io::Error::other)?;
            part.bytes += bytes;
        }
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl<S: ByteSource> ByteSource for Reserved<S> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.file.read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.file.as_slice()
    }

    fn slice(&self, range: Range<u64>) -> Option<&[u8]> {
        self.file.slice(range)
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        self.file.advise(range, hint);
    }
}
