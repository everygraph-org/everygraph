// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The scratch space of a build: records that do not fit the memory are appended to runs, and
//! each run is read back once.

use std::sync::Mutex;

use everygraph_core::{ByteSink, Memory, MemoryError, SegVec, widen};

use super::{BuildError, invalid};
use crate::egmap::EgmapError;

/// The bytes that a thread gathers of a run before it writes them, and the least where there
/// are many runs.
pub(super) const BUFFER: usize = 1 << 16;
pub(super) const LEAST_BUFFER: usize = 1 << 12;
/// The bytes of a run that are read at once.
pub(super) const PIECE: usize = 1 << 20;

/// The scratch space: its sink, and how much of it is given away.
#[derive(Debug)]
pub(super) struct Scratch<K> {
    pub(super) sink: K,
    end: u64,
}

impl<K: ByteSink> Scratch<K> {
    pub(super) fn new(sink: K) -> Self {
        Self { sink, end: 0 }
    }

    /// The start of `bytes` bytes that nothing else has.
    pub(super) fn take(&mut self, bytes: u64) -> u64 {
        let base = self.end;
        self.end += bytes;
        base
    }
}

/// A run of bytes in the scratch space, to which threads append in any order.
#[derive(Debug)]
pub(super) struct Run {
    base: u64,
    /// The bytes that it has room for, and those that it holds.
    room: u64,
    held: Mutex<u64>,
}

impl Run {
    pub(super) fn new<K: ByteSink>(scratch: &mut Scratch<K>, room: u64) -> Self {
        Self {
            base: scratch.take(room),
            room,
            held: Mutex::new(0),
        }
    }

    /// Appends `bytes`.
    ///
    /// # Panics
    ///
    /// If they are more than its room, which the caller counts.
    pub(super) fn append<K: ByteSink>(
        &self,
        scratch: &Mutex<&mut Scratch<K>>,
        bytes: &[u8],
    ) -> Result<(), BuildError> {
        let at = {
            let mut held = locked(&self.held);
            let at = *held;
            *held += widen(bytes.len());
            assert!(*held <= self.room, "a run larger than its room");
            at
        };
        let mut scratch = locked(scratch);
        Ok(scratch
            .sink
            .write_at(self.base + at, bytes)
            .map_err(EgmapError::from)?)
    }

    /// Calls `f` with its bytes, in pieces of whole records of `record` bytes.
    pub(super) fn read<K: ByteSink>(
        &self,
        scratch: &Scratch<K>,
        memory: &Memory,
        record: usize,
        mut f: impl FnMut(&[u8]) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let held = *locked(&self.held);
        let mut buffer = buffer(memory, piece(record))?;
        let mut at = 0;
        while at < held {
            let len = usize::try_from(held - at).map_or(piece(record), |l| l.min(piece(record)));
            buffer.try_resize(len, 0)?;
            let room = buffer.as_mut_slice().unwrap_or_default();
            let read = scratch.sink.read_at(self.base + at, room);
            read.map_err(EgmapError::from)?;
            f(room)?;
            at += widen(len);
        }
        Ok(())
    }
}

/// The bytes that [`Run::read`] reads at once of records of `record` bytes.
pub(super) const fn piece(record: usize) -> usize {
    PIECE / record * record
}

/// An empty buffer with room for `bytes`, in one segment.
pub(super) fn buffer(memory: &Memory, bytes: usize) -> Result<SegVec<u8>, MemoryError> {
    let mut buffer = SegVec::new(memory, "map runs");
    buffer.try_reserve(bytes)?;
    Ok(buffer)
}

/// What a buffer of one segment holds.
pub(super) fn held(buffer: &SegVec<u8>) -> &[u8] {
    buffer.as_slice().unwrap_or_default()
}

/// What a lock guards: no thread that held it goes on after a panic.
pub(super) fn locked<T: ?Sized>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Records of one length, appended by one thread and read in their order: in a run of the
/// scratch space, or in memory.
#[derive(Debug)]
pub(super) struct Records {
    memory: Memory,
    record: usize,
    /// The bytes that are gathered.
    gathered: usize,
    /// The last of them.
    buffer: SegVec<u8>,
    before: Before,
}

#[derive(Debug)]
enum Before {
    Held(Vec<SegVec<u8>>),
    Spilled(Run),
}

impl Records {
    /// Records of `record` bytes, of which there are at most `most`: in `scratch`, or without
    /// one in memory.
    pub(super) fn new<K: ByteSink>(
        memory: &Memory,
        scratch: Option<&mut Scratch<K>>,
        record: usize,
        most: u64,
    ) -> Result<Self, BuildError> {
        let gathered = Self::gathered(record, most);
        Ok(Self {
            memory: memory.clone(),
            record,
            gathered,
            buffer: buffer(memory, gathered)?,
            before: match scratch {
                None => Before::Held(Vec::new()),
                Some(scratch) => Before::Spilled(Run::new(scratch, most * widen(record))),
            },
        })
    }

    /// The bytes that are gathered of at most `most` records of `record` bytes.
    fn gathered(record: usize, most: u64) -> usize {
        let all = usize::try_from(most).unwrap_or(usize::MAX);
        (BUFFER / record).min(all) * record
    }

    /// The most bytes that at most `most` records of `record` bytes hold beside a scratch
    /// space, and in memory.
    pub(super) fn bytes(record: usize, most: u64) -> [u64; 2] {
        let gathered = widen(Self::gathered(record, most));
        [
            gathered,
            most.saturating_mul(widen(record)).saturating_add(gathered),
        ]
    }

    /// Appends one record; `scratch` is that of [`new`](Self::new).
    pub(super) fn push<K: ByteSink>(
        &mut self,
        scratch: Option<&mut Scratch<K>>,
        record: &[u8],
    ) -> Result<(), BuildError> {
        if self.buffer.len() == self.gathered {
            match (&mut self.before, scratch) {
                (Before::Spilled(run), Some(scratch)) => {
                    run.append(&Mutex::new(scratch), held(&self.buffer))?;
                    self.buffer.clear();
                }
                (Before::Held(pieces), _) => {
                    let next = buffer(&self.memory, self.gathered)?;
                    pieces.push(std::mem::replace(&mut self.buffer, next));
                }
                (Before::Spilled(_), None) => return Err(invalid("no scratch space")),
            }
        }
        Ok(self.buffer.try_extend_from_slice(record)?)
    }

    /// Calls `f` with the records in pieces, each of whole ones.
    pub(super) fn read<K: ByteSink>(
        &self,
        scratch: Option<&Scratch<K>>,
        mut f: impl FnMut(&[u8]) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        match (&self.before, scratch) {
            (Before::Held(pieces), _) => pieces.iter().try_for_each(|p| f(held(p)))?,
            (Before::Spilled(run), Some(scratch)) => {
                run.read(scratch, &self.memory, self.record, &mut f)?;
            }
            (Before::Spilled(_), None) => return Err(invalid("no scratch space")),
        }
        f(held(&self.buffer))
    }
}
