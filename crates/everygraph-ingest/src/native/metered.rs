// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a build takes of its scratch: the bytes that it writes, and those that it holds, which
//! count against the budget on a file system held in memory (`docs/ux-contract.md` P-18).

use std::io::{self, Write};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use everygraph_core::{
    AccessHint, ByteSource, InsufficientBudget, Memory, MemoryKind, ReadError, Reservation, widen,
};

use crate::ids::Scratch;
use crate::text::SCRATCH_IN_MEMORY;

/// The files of `scratch`, each counted from its first byte until it is dropped, and reserved
/// before it is written where they are held in memory. A write that the budget does not hold fails
/// with its refusal, which the build gives as its own (`From<io::Error> for BuildError`).
pub(crate) struct Metered<'a, Sc> {
    scratch: &'a Sc,
    files: Files,
}

/// What files of the scratch took since they were last asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The bytes written to them.
    pub(crate) written: u64,
    /// The most that they held at once.
    pub(crate) most: u64,
    /// What they hold now.
    pub(crate) held: u64,
}

/// What the files hold together.
#[derive(Clone)]
struct Files(Arc<Mutex<Held>>);

struct Held {
    taken: Taken,
    /// The bytes [set aside](Scratch::set_aside) for the files.
    aside: u64,
    /// The more of the two; `None` for scratch on a disk.
    reserved: Option<Reservation>,
}

impl Files {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Held {
    /// Reserves `files` bytes of files and `aside` set aside for them.
    fn hold(&mut self, files: u64, aside: u64) -> Result<(), InsufficientBudget> {
        if let Some(reserved) = &mut self.reserved {
            reserved.try_resize(files.max(aside))?;
        }
        (self.taken.held, self.aside) = (files, aside);
        self.taken.most = self.taken.most.max(files);
        Ok(())
    }
}

impl<'a, Sc> Metered<'a, Sc> {
    /// The files of `scratch`, reserved in `memory` if there is one.
    pub(crate) fn new(scratch: &'a Sc, memory: Option<&Memory>) -> Self {
        let empty = |memory| Reservation::empty(memory, SCRATCH_IN_MEMORY, MemoryKind::Anonymous);
        let files = Files(Arc::new(Mutex::new(Held {
            taken: Taken::default(),
            aside: 0,
            reserved: memory.map(empty),
        })));
        Self { scratch, files }
    }

    /// What the files took since this was last asked, or since the first.
    #[cfg(feature = "native")]
    pub(crate) fn taken(&self) -> Taken {
        let taken = &mut self.files.lock().taken;
        let now = *taken;
        (taken.written, taken.most) = (0, now.held);
        now
    }
}

impl<Sc: Scratch> Scratch for Metered<'_, Sc> {
    type Source = Counted<Sc::Source>;
    type Writer = Counted<Sc::Writer>;

    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer> {
        let file = self.scratch.create(purpose)?;
        let part = Part {
            files: self.files.clone(),
            bytes: 0,
        };
        Ok(Counted { file, part })
    }

    fn seal(&self, writer: Self::Writer) -> io::Result<Self::Source> {
        let Counted { file, part } = writer;
        let file = self.scratch.seal(file)?;
        Ok(Counted { file, part })
    }

    fn in_memory(&self) -> Option<u64> {
        self.files.lock().reserved.as_ref().map(Reservation::bytes)
    }

    fn set_aside(&self, bytes: u64) -> Result<(), InsufficientBudget> {
        let mut held = self.files.lock();
        let files = held.taken.held;
        held.hold(files, bytes)
    }
}

/// A file of the scratch, written or read back, and its part of what they hold.
pub(crate) struct Counted<T> {
    file: T,
    part: Part,
}

/// The bytes of one of `files`, given back with it.
struct Part {
    files: Files,
    bytes: u64,
}

impl Drop for Part {
    fn drop(&mut self) {
        let mut held = self.files.lock();
        let (files, aside) = (held.taken.held - self.bytes, held.aside);
        held.hold(files, aside).expect("no more than it held");
    }
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let bytes = widen(buf.len());
        let mut held = self.part.files.lock();
        let (files, aside) = (held.taken.held + bytes, held.aside);
        held.hold(files, aside).map_err(io::Error::other)?;
        held.taken.written += bytes;
        drop(held);
        self.part.bytes += bytes;
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl<S: ByteSource> ByteSource for Counted<S> {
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
