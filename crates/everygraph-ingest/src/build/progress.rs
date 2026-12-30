// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The phases of a build, and where it says how far it is ([`Progress`]).

use std::num::NonZeroUsize;

use everygraph_core::InsufficientBudget;

use super::{BuildError, Cut, Identifiers, MappedRows, Transposition};
#[cfg(doc)]
use super::{check, keys, lists};

/// The phases of a build (`docs/ux-contract.md` § 4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuildPhase {
    /// The input read once, for the identifier dictionary, and the plain copy of a compressed one
    /// made before it. Counts bytes of the input, and of the copy.
    Reading,
    /// The dictionary built. Counts distinct identifiers.
    Identifiers,
    /// The items, the buckets and the lists. Counts rounds.
    Building,
    /// The written file read back and checked ([`check`]). Counts the bytes read of it.
    Checking,
}

impl BuildPhase {
    /// The name printed in progress lines.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reading => "reading",
            Self::Identifiers => "identifiers",
            Self::Building => "building",
            Self::Checking => "checking",
        }
    }
}

/// What a build runs on. At a checkpoint its caller may lower the threads, and what they
/// held outside the ledger is then the ledger's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resources {
    /// Its threads: a pool of that many is made for each part of the build that has work
    /// for them.
    pub threads: NonZeroUsize,
    /// Its ledger in all, in bytes.
    pub ledger: u64,
}

/// Where a build says how far it is, and where its caller decides at each checkpoint
/// whether and on what it goes on. The events come from any thread; the decisions are
/// asked between two parts of the build, when no thread of it runs.
pub trait Progress: Sync {
    /// `phase` starts; `total` is its count when known. Called again for a phase that runs, once
    /// its count is known: what is done of it stays.
    fn begin(&self, phase: BuildPhase, total: Option<u64>) {
        let _ = (phase, total);
    }

    /// `done` more of `phase`'s count are done.
    fn advance(&self, phase: BuildPhase, done: u64) {
        let _ = (phase, done);
    }

    /// `phase` ended, having made `made`: rows read, identifiers, buckets, sections
    /// checked.
    fn end(&self, phase: BuildPhase, made: u64) {
        let _ = (phase, made);
    }

    /// Whether the caller asked the build to stop. Asked once per block of input, once per
    /// batch of a block and once per round of lists; the build then ends with [`BuildError::Stopped`].
    fn stopped(&self) -> bool {
        false
    }

    /// Returns once the caller has taken every event sent before, so that a stop it
    /// asks for in answer to one of them is seen by the next [`Progress::stopped`].
    /// Asked before a phase ends, since what follows keeps the phase's result. A caller
    /// that takes each event as it is sent has nothing to do.
    fn settle(&self) {}

    /// The build starts a part: it has reserved nothing for it and read nothing of its
    /// input. Called before [`keys`] reads the input, and again before [`lists`] does,
    /// whose keys may come from another run.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] when the build's plan does not fit its budget: the build
    /// ends with [`BuildError::Budget`] before any work.
    fn admit(&self) -> Result<(), InsufficientBudget> {
        Ok(())
    }

    /// The budget did not hold what the build reads its input in on the threads it has: the
    /// runs of their tables, in scratch held in memory, or the bitmap of integer
    /// identifiers. Whether it reads it again on `threads` threads, fewer than those, the
    /// room of the others given to its ledger; where not, it ends with
    /// [`BuildError::Budget`].
    fn fewer_threads(&self, threads: NonZeroUsize) -> bool {
        let _ = threads;
        false
    }

    /// The build has read its input and collected its distinct identifiers, its first
    /// checkpoint (`docs/ux-contract.md` P-22): it has found what `read` gives, and holds
    /// nothing yet that depends on them beyond what it held to collect them. Or it goes on
    /// from the dictionary that another run kept.
    ///
    /// Called once, during [`BuildPhase::Identifiers`] before the dictionary is built, or
    /// before [`BuildPhase::Building`] where it was kept; and once more, with figures that
    /// hold whatever the identifiers, when the dictionary then fails on its budget after
    /// `read` gave figures that rest on the identifiers' hashes
    /// ([`crate::ids::Collected::likely`]): its refusal then ends the build in place of
    /// that failure.
    ///
    /// A budget that did not hold the bitmap of integer identifiers beside the blocks read
    /// comes here too, the identifiers counted without it: `read` then gives what the build
    /// takes in a budget that holds the bitmap, which this one does not on the threads that
    /// read them. Refused there, the identifiers are read once more on
    /// [one thread](Self::fewer_threads), which holds the bitmap in a smaller budget: where
    /// it does, `read` comes a last time, with the identifiers that it counted.
    ///
    /// The answer is the threads the build goes on with, those of `read` or fewer. On
    /// fewer it reads its input again where what it holds of the first read is more than
    /// they collect.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] when the build does not reach its cut in its budget with
    /// what it found: it ends with [`BuildError::Budget`], having reserved nothing more.
    fn identifiers(&self, read: &Identifiers<'_>) -> Result<NonZeroUsize, InsufficientBudget> {
        Ok(read.threads())
    }

    /// The build is at its cut, its checkpoint (`docs/ux-contract.md` P-22): it has
    /// counted what `cut` gives, and holds nothing yet that depends on its budget beyond
    /// what it held to count. Called once, during [`BuildPhase::Building`]. The answer says
    /// what the build goes on with, the threads of `cut` or fewer, and what it does with the
    /// rows its counting pass kept mapped.
    ///
    /// # Errors
    ///
    /// [`BuildError::Budget`] when the build does not fit its budget with what it counted, and
    /// [`BuildError::Scratch`] when a disk has no room for its [files](Cut::files): it ends,
    /// having reserved and written nothing more.
    fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
        Ok((cut.resources(), MappedRows::Keep))
    }

    /// The transposition that writes the in-adjacency of a directed graph is at its cut,
    /// the build's second checkpoint: it has read the out-adjacency and counted what
    /// `cut` gives, and holds nothing yet that depends on its budget beyond what it held
    /// to count. Called once, during [`BuildPhase::Building`], after
    /// [`checkpoint`](Self::checkpoint). The answer says what the build goes on with, the
    /// threads of `cut` or fewer.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] when the transposition does not fit the budget with what it
    /// counted: the build ends with [`BuildError::Budget`], having reserved nothing more.
    fn transposition(&self, cut: &Transposition<'_>) -> Result<Resources, InsufficientBudget> {
        Ok(cut.resources())
    }
}

/// A [`Progress`] that ignores everything.
#[derive(Clone, Copy, Debug, Default)]
pub struct Silent;

impl Progress for Silent {}
