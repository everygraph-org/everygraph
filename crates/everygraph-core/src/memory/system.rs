// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the operating system states about memory, and the default budget of a process
//! from it (`docs/ux-contract.md` P-11, ADR 0031).

use std::io;

use super::{FileBytes, reserve};

/// The most of the memory a process may use that its default budget takes: four fifths
/// (P-11).
const SHARE: (u64, u64) = (4, 5);

/// What the default budget leaves available to the rest of the machine (P-11).
const ROOM: u64 = 1 << 30;

/// What the operating system states about memory, as read by a [`MemoryProbe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SystemMemory {
    /// Physical memory of the machine, in bytes.
    pub machine_total: u64,
    /// Physical memory the operating system could give now without swapping, the page
    /// cache it can drop counted in (Linux's `MemAvailable`), in bytes.
    pub machine_available: u64,
    /// The tightest limit of the container, control group or job object the process
    /// runs in, if any, in bytes.
    pub limit: Option<u64>,
    /// Bytes still free under that limit (the limit minus what the group already
    /// uses, at the level that leaves the least). Equal to `limit` when unknown.
    pub limit_available: Option<u64>,
    /// An estimate of how far apart two readings of `limit_available` are though nothing
    /// changed, in bytes: 0 where the system says it exactly
    /// ([`with_limit_apart`](Self::with_limit_apart)).
    pub limit_apart: u64,
    /// The commit charge the system has left, in bytes, on a system that commits memory
    /// when it is allocated (Windows): an allocation beyond it fails at once.
    pub commit_available: Option<u64>,
    /// The anonymous memory that this process has in physical pages, in bytes: the figures
    /// of what is available leave it out already. 0 when unknown.
    pub resident: u64,
}

impl SystemMemory {
    /// Describes what a probe found on a system that does not charge commits. Probes
    /// outside this crate build the value with this function, because the struct may
    /// gain fields.
    #[must_use]
    pub const fn new(
        machine_total: u64,
        machine_available: u64,
        limit: Option<u64>,
        limit_available: Option<u64>,
    ) -> Self {
        Self {
            machine_total,
            machine_available,
            limit,
            limit_available,
            limit_apart: 0,
            commit_available: None,
            resident: 0,
        }
    }

    /// The same, where two readings of what the limit leaves are about `bytes` apart.
    #[must_use]
    pub const fn with_limit_apart(self, bytes: u64) -> Self {
        Self {
            limit_apart: bytes,
            ..self
        }
    }

    /// The same, on a system whose commit charge has `bytes` left.
    #[must_use]
    pub const fn with_commit(mut self, bytes: u64) -> Self {
        self.commit_available = Some(bytes);
        self
    }

    /// The same, for a process that has `bytes` of anonymous memory in physical pages.
    #[must_use]
    pub const fn with_resident(mut self, bytes: u64) -> Self {
        self.resident = bytes;
        self
    }

    /// The most memory the process could ever have: the machine's, or the limit when
    /// it is lower. A budget above it is a usage error (ux-contract P-16).
    #[must_use]
    pub fn total(&self) -> u64 {
        self.limit
            .map_or(self.machine_total, |limit| limit.min(self.machine_total))
    }

    /// The memory the process can take now: the least of the machine's, what the limit
    /// leaves and the commit charge left. A budget above it is honoured with a warning
    /// (P-17).
    #[must_use]
    pub fn available(&self) -> u64 {
        [self.limit_available.or(self.limit), self.commit_available]
            .into_iter()
            .flatten()
            .fold(self.machine_available, u64::min)
    }

    /// An estimate of how far apart two readings of [`available`](Self::available) are
    /// though nothing changed: 0 but where the limit decides it.
    #[must_use]
    pub fn available_apart(&self) -> u64 {
        match self.limit_available {
            Some(left) if left <= self.available() => self.limit_apart,
            _ => 0,
        }
    }

    /// The default budget of a process that works on `threads` threads (P-11): the
    /// smallest of
    ///
    /// - a share of the memory the process may use ([`total`](Self::total));
    /// - what the machine has available, of physical memory and of commit charge, less the
    ///   room of the other processes: 1 GiB, but at most half of what is available. A
    ///   system starts to swap before nothing is available;
    /// - what the process's limit leaves, all of it: the peak of every plan holds its own
    ///   [`reserve`] (P-21), which no run measured under a limit spent (ADR 0031).
    ///
    /// So the default is never above what is available when it is taken. It is 0 when that
    /// is less than the reserve.
    ///
    /// ```
    /// use everygraph_core::SystemMemory;
    ///
    /// let gib = 1 << 30;
    /// // Nearly all of the memory is available: the share of it.
    /// let idle = SystemMemory::new(64 * gib, 60 * gib, None, None);
    /// assert_eq!(idle.default_budget(8), 64 * gib / 5 * 4);
    /// // A busy one: what is available, less the room of the others.
    /// let busy = SystemMemory::new(64 * gib, 20 * gib, None, None);
    /// assert_eq!(busy.default_budget(8), 19 * gib);
    /// ```
    #[must_use]
    pub fn default_budget(&self, threads: usize) -> u64 {
        if self.available() < reserve(threads, FileBytes::NONE, 0) {
            return 0;
        }
        let share = u128::from(self.total()) * u128::from(SHARE.0) / u128::from(SHARE.1);
        let share = u64::try_from(share).unwrap_or(u64::MAX);
        let machine = self
            .commit_available
            .map_or(self.machine_available, |c| c.min(self.machine_available));
        share
            .min(machine - ROOM.min(machine / 2))
            .min(self.available())
    }
}

/// Reads what the operating system states about memory. The core defines the interface
/// and never implements it: the figures come from operating-system files and calls
/// (`/proc`, cgroups, Mach, the Windows API) or from browser APIs.
/// `everygraph_io::SystemMemoryProbe` reads them on Linux, macOS and Windows.
pub trait MemoryProbe {
    /// Reads the memory figures now.
    ///
    /// # Errors
    ///
    /// The probe could not read or understand what the system reports, or the platform
    /// reports nothing. A probe never guesses a value it could not read.
    fn probe(&self) -> io::Result<SystemMemory>;
}
