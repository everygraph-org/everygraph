// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a graph's edges are read ([`ReadMode`]), and [`ReadModes`]: a part of a file that
//! the engine streams in the read mode of its plan. The core defines them and never opens
//! a file: `everygraph_io::FileRange` is the native implementation.

use std::fmt;

use crate::ByteSource;

/// How the data part of a graph is read (`docs/ux-contract.md` § 3.2,
/// `regime.read_mode`). A result never depends on it (ADR 0014).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReadMode {
    /// In place, from memory: a memory map of the file, or bytes already in memory.
    Mapped,
    /// Streamed by positional reads through the page cache.
    Buffered,
    /// Streamed by positional reads around the page cache, into aligned buffers.
    Direct,
}

impl ReadMode {
    /// Every read mode.
    pub const ALL: [Self; 3] = [Self::Mapped, Self::Buffered, Self::Direct];

    /// Its name in the plan and the run's facts: `mapped`, `buffered` or `direct`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mapped => "mapped",
            Self::Buffered => "buffered",
            Self::Direct => "direct",
        }
    }

    /// The read mode of `name`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

impl fmt::Display for ReadMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why a stream cannot read a file direct, and reads it buffered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoDirect {
    /// Direct reads are used on Linux only: on macOS `F_NOCACHE` still serves cached
    /// pages, and on Windows direct reads drop them (ADR 0011).
    Platform,
    /// The file is on a file system held in memory (tmpfs, ramfs): every byte is cached.
    MemoryBacked,
    /// The file system refused a direct open, or a direct read of one aligned block.
    Refused,
    /// The file could not be opened again for direct reads (on Linux through
    /// `/proc/self/fd`, which a sandbox may not mount).
    Unopened,
}

impl NoDirect {
    /// Why, in the words of the plan.
    #[must_use]
    pub const fn why(self) -> &'static str {
        match self {
            Self::Platform => "this platform reads through the page cache",
            Self::MemoryBacked => "the graph file is on a file system held in memory",
            Self::Refused => "the file system refuses direct reads",
            Self::Unopened => "the graph file cannot be opened for direct reads",
        }
    }
}

/// A part of a file (the data part of a graph file) that the engine streams in the read
/// mode its plan gives. The caller makes it and hands it to the engine; it never reads it
/// itself, so every stream is read in the mode of a plan.
pub trait ReadModes: Sync {
    /// Bytes of the part the page cache holds now; `None` where the platform does not
    /// say.
    fn cached_bytes(&self) -> Option<u64>;

    /// Whether a stream of it can read direct, or why not.
    ///
    /// # Errors
    ///
    /// Why direct reads are not possible.
    fn direct(&self) -> Result<(), NoDirect>;

    /// The part as a stream in `mode`, and the read mode it reads in: [`ReadMode::Direct`]
    /// where [`direct`](Self::direct) allows it and `mode` asks for it, else
    /// [`ReadMode::Buffered`].
    fn stream(&self, mode: ReadMode) -> (&(dyn ByteSource + Sync), ReadMode);
}
