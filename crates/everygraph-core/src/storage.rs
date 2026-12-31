// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Storage`]: what holds a file, as the planner needs to know it (`docs/ux-contract.md`
//! P-2). The core defines it and never probes it: `everygraph_io::storage` reads it. And
//! [`Sure`]: what of a file is counted before it is written.

/// The storage of a directory: whether it is memory, and the bytes free there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Storage {
    /// Whether the file system is held in memory (`tmpfs`, `ramfs`): its files are
    /// memory (P-18).
    pub memory_backed: bool,
    /// Bytes a process can still write there; `None` when the file system does not say
    /// how large it is (a `tmpfs` without a limit, some FUSE and overlay mounts). The
    /// room is then unknown, not 0: a plan refuses nothing and leaves nothing out for
    /// room there, and its document gives `null`.
    pub free_bytes: Option<u64>,
}

/// What was counted, where the same may also be estimated: the bytes that a step surely writes.
/// Only for these is a call refused by the room of its disk (`docs/ux-contract.md` P-5), and what
/// is estimated has another type, so that no estimate refuses a call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sure<T>(T);

impl<T> Sure<T> {
    /// `what`, of which no part is an estimate, nor what a buffer may still hold.
    #[must_use]
    pub const fn counted(what: T) -> Self {
        Self(what)
    }

    /// What `f` makes of it, where that is as sure.
    #[must_use]
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Sure<U> {
        Sure(f(self.0))
    }

    /// It, as any other figure.
    #[must_use]
    pub fn get(self) -> T {
        self.0
    }
}
