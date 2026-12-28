// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The stages of a run, the holders of each, and its phases.

use everygraph_core::{AccessHint, FileBytes};
use everygraph_kernels::operation::{Bytes, Counts, Holds};

#[cfg(doc)]
use super::Request;

/// An estimate of a count of bytes: a value, an interval, and its basis (ux-contract
/// P-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    /// The value.
    pub value: u64,
    /// The interval's lower end.
    pub low: u64,
    /// The interval's upper end, a bound.
    pub high: u64,
    /// `exact`, `sampled` or `model`.
    pub basis: &'static str,
}

impl Estimate {
    pub(super) fn exact(value: u64) -> Self {
        Self {
            value,
            low: value,
            high: value,
            basis: "exact",
        }
    }
}

/// One phase of a plan: its name as progress shows it, whether a stored result serves
/// it, the edge bytes it reads and the advice its reads get.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phase {
    /// The name (`^[a-z]{1,11}$`).
    pub name: &'static str,
    /// Served by a stored result (P-12): it reads no edges.
    pub kept: bool,
    /// The bytes of compressed edges it reads: the counted work of `docs/ux-contract.md`
    /// § 1, "long operation". `None` for a search, whose passes its levels set.
    pub bytes_read: Option<Estimate>,
    /// The passes over the entries of its lists that it makes, when its declaration sets
    /// their number and it ends with the last; `None` for a phase that ends when it has
    /// converged, or that works on after its passes.
    pub passes: Option<u64>,
    /// How its reads are advised.
    pub advice: AccessHint,
}

/// A holder of a plan's memory (`holders` of `docs/ux-contract.md` § 3.6): the kernel's,
/// as its registry entry declares them, and the planner's own (the open graph's indexes,
/// the readers' buffers, the representations built or kept, the reserve). It belongs to
/// one [`Stage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanHolder {
    /// What it holds.
    pub name: &'static str,
    /// The bytes it needs at the least.
    pub least: u64,
    /// The bytes it can reach; `None` when no bound is known before the run.
    pub most: Option<u64>,
    /// Whether it works in less than `most`: it spills to scratch or shrinks.
    pub elastic: bool,
    /// Whether it gives its memory back to a plan that needs it: an elastic holder, or a
    /// representation the session keeps beside the run, which a plan it does not fit
    /// beside drops.
    pub reclaimable: bool,
    /// Whether the run holds only its least until its next count: a holder of an entry with
    /// a checkpoint ahead that is not exact, of which the kernel reserves nothing before,
    /// whether it says there what it counted for it or not; or one that the last count left
    /// open.
    pub(super) counted: bool,
    /// Whether the ledger holds it before the run begins: the open graph's indexes, a
    /// representation the session keeps. The run's own budget does not count it.
    pub(super) before: bool,
    /// The count and the bytes of each, when its figure is one count times a size: the
    /// threads' read buffers, a value per node.
    pub(super) each: Option<(u64, u64)>,
    /// Whether its figure grows with the nodes alone, or not at all: not with the
    /// entries or the threads.
    pub(super) per_node: bool,
}

impl PlanHolder {
    /// Exactly `bytes`.
    pub(super) fn exact(name: &'static str, bytes: u64) -> Self {
        Self {
            name,
            least: bytes,
            most: Some(bytes),
            elastic: false,
            reclaimable: false,
            counted: false,
            before: false,
            each: None,
            per_node: true,
        }
    }

    /// At most `bytes`; no least is known.
    pub(super) fn upper(name: &'static str, bytes: u64) -> Self {
        Self {
            least: 0,
            ..Self::exact(name, bytes)
        }
    }

    /// The holder of an entry, on a graph of `counts`; of a run with a `checkpoint`
    /// ahead, before which its kernel reserves no holder that is not exact.
    pub(super) fn of(
        h: &everygraph_kernels::operation::Holder,
        counts: &Counts,
        checkpoint: bool,
    ) -> Self {
        let (least, most) = (h.least(counts), h.most(counts));
        let grows = |b: &Bytes| b.per_entry > 0 || b.per_worker > 0;
        let each = h.most.and_then(|b| b.term(counts)).filter(|&(n, each)| {
            (least == 0 || Some(least) == most) && n.checked_mul(each) == most
        });
        Self {
            name: h.name,
            least,
            most,
            elastic: h.elastic.is_some(),
            reclaimable: h.elastic.is_some(),
            counted: checkpoint && most != Some(least),
            before: false,
            each,
            per_node: !grows(&h.least) && !h.most.as_ref().is_some_and(grows),
        }
    }

    /// The holder `name` of a run that counted that it `holds` this from there on, and no
    /// less than `least`.
    pub(super) fn counted(name: &'static str, holds: Holds, least: u64) -> Self {
        let (least, most) = (holds.least.max(least), holds.most.max(least));
        Self {
            least,
            most: Some(most),
            counted: least < most,
            ..Self::exact(name, 0)
        }
    }

    /// The same, as `count` items of `each` bytes when that is its figure.
    pub(super) fn times(self, count: u64, each: u64) -> Self {
        Self {
            each: (each > 0 && count.checked_mul(each) == self.most).then_some((count, each)),
            ..self
        }
    }

    /// The bytes a plan counts for it: its most, or its least when it works in less or
    /// has no bound.
    #[must_use]
    pub fn planned(&self) -> u64 {
        match self.most {
            Some(most) if !self.elastic => most,
            _ => self.least,
        }
    }

    /// The bytes it holds until the run's next count: its least when the kernel reserves
    /// the rest only after, else what the plan counts for it.
    pub(super) fn counting(&self) -> u64 {
        if self.counted {
            self.least
        } else {
            self.planned()
        }
    }
}

/// A stage of a run (ADR 0031, step 1): a moment of it, with the holders it holds
/// together. The plan's peak is its largest stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    /// Its name: `opening` for the opening of the graph file, `result` for what is held
    /// once the run is done ([`Request::after`]), else the name of the phase it is
    /// (`transposing`, the operation's).
    pub name: &'static str,
    /// Its holders, the memory outside the ledger (P-21) last.
    pub holders: Vec<PlanHolder>,
    /// The bytes the plan counts for it: what it counts for each holder in the ledger
    /// ([`PlanHolder::planned`]), and the memory outside the ledger beside those.
    pub bytes: u64,
    /// The bytes it holds until the run's next count: as `bytes`, with each holder of the
    /// entry that is not exact at its least. `bytes`, in a run without a count ahead.
    pub counting: u64,
}

impl Stage {
    /// The stage `name` that holds `ledger` in the ledger, and beside it the reserve of a
    /// call on `threads` threads that holds `files` through the system. Holders of no
    /// bytes are left out.
    pub(super) fn new(
        name: &'static str,
        mut ledger: Vec<PlanHolder>,
        threads: usize,
        files: FileBytes,
    ) -> Self {
        ledger.retain(|h| h.most != Some(0));
        let reserve = |bytes| everygraph_core::reserve(threads, files, bytes);
        let planned = total(ledger.iter().map(PlanHolder::planned));
        let counting = total(ledger.iter().map(PlanHolder::counting));
        let outside = PlanHolder {
            least: reserve(total(ledger.iter().map(|h| h.least))),
            most: most(&ledger).map(reserve),
            ..PlanHolder::exact("memory outside the ledger", 0)
        };
        ledger.push(outside);
        Self {
            name,
            holders: ledger,
            bytes: everygraph_core::budget_for(planned, threads, files),
            counting: everygraph_core::budget_for(counting, threads, files),
        }
    }

    /// The bytes it needs at the least: its holders' least together.
    #[must_use]
    pub fn least(&self) -> u64 {
        total(self.holders.iter().map(|h| h.least))
    }

    /// The bytes it can reach: its holders' most together; `None` when one has no
    /// bound.
    #[must_use]
    pub fn most(&self) -> Option<u64> {
        most(&self.holders)
    }
}

/// The name of the stage that opens the graph file.
pub(super) const OPENING: &str = "opening";

/// The name of the stage after the run: the caller holds the result and what it takes
/// beside it ([`Request::after`]).
pub(super) const RESULT: &str = "result";

/// Bytes together.
pub(super) fn total(bytes: impl Iterator<Item = u64>) -> u64 {
    bytes.fold(0, u64::saturating_add)
}

/// The most `holders` can reach together; `None` when one has no bound.
fn most(holders: &[PlanHolder]) -> Option<u64> {
    holders
        .iter()
        .try_fold(0, |sum: u64, h| Some(sum.saturating_add(h.most?)))
}
