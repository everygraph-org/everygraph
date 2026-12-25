// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Storage`]: what holds a file, as the planner needs to know it (`docs/ux-contract.md`
//! P-2). The core defines it and never probes it: `everygraph_io::storage` reads it on
//! Linux.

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
