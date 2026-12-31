// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A build's progress through its checkpoints (P-22).

use std::fmt;
use std::io;
use std::num::NonZeroUsize;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{Budget, FileBytes, InsufficientBudget, MemoryAccountant};
use everygraph_ingest::build::{
    BuildError, BuildPhase, Cut, Identifiers, MAX_TYPES, MappedRows, Progress, Resources, Room,
    Transposition,
};

use super::{BuildPlan, INGEST, claim};
use crate::planner::{Refusal, Stage, total};

/// A build's progress through its checkpoints (P-22): the events of the caller's
/// progress, and at each checkpoint the plan of the build with what it found until there
/// ([`BuildPlan::identified`], [`BuildPlan::counted`], [`BuildPlan::transposed`]). The
/// build goes on with the threads of that plan: where they are fewer, what the others held
/// beside the build's own budget goes to that budget. At the last cut the build's claim on
/// the process's ledger is lowered to the plan. When a plan does not fit, the build ends
/// there, and [`refusal`](Self::refusal) says why. A build whose plan does not fit its
/// budget ends before its first read, with the plan's refusal.
pub struct Checkpoint<'a> {
    plan: &'a BuildPlan,
    /// The build's own budget.
    budget: &'a Budget,
    progress: &'a dyn Progress,
    /// The check of the disks at the cut ([`with_disks`](Self::with_disks)).
    disks: Option<&'a Disks<'a>>,
    /// The plans made of the identifiers, in order, for each set of the dictionary: there is one
    /// for each type of node, made one after the other. The first of a set is of what the
    /// read found. One follows a refusal when a single thread then counted them exactly; one
    /// follows a plan that fits when the build then failed on its budget, with figures that hold
    /// whatever the identifiers are, for the first rests on their hashes.
    identified: [[OnceLock<Box<BuildPlan>>; 3]; MAX_TYPES],
    counted: OnceLock<BuildPlan>,
    transposed: OnceLock<BuildPlan>,
    /// The peak of `budget` when the build reached its last cut.
    at_cut: AtomicU64,
}

/// Says whether the disks have room for the files that a build still writes.
type Disks<'a> = dyn Fn(&Room) -> io::Result<()> + Sync + 'a;

impl<'a> Checkpoint<'a> {
    /// The checkpoint of the build `plan`, admitted into `budget`, whose events go to
    /// `progress`.
    #[must_use]
    pub fn new(plan: &'a BuildPlan, budget: &'a Budget, progress: &'a dyn Progress) -> Self {
        Self {
            plan,
            budget,
            progress,
            disks: None,
            identified: std::array::from_fn(|_| Default::default()),
            counted: OnceLock::new(),
            transposed: OnceLock::new(),
            at_cut: AtomicU64::new(0),
        }
    }

    /// The same, that asks `disks` at the cut of the build whether there is room for the files
    /// that it still writes ([`Cut::files`]); an error of it ends the build.
    #[must_use]
    pub fn with_disks(self, disks: &'a Disks<'a>) -> Self {
        Self {
            disks: Some(disks),
            ..self
        }
    }

    /// The refusal at a checkpoint, when the build did not fit with what it counted; or
    /// the refusal of the plan, before any work, when the build was run in a budget its
    /// plan does not fit ([`Progress::admit`]).
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        self.last().refusal()
    }

    /// The last plan of the build: made at the last checkpoint it reached, or the plan it
    /// was admitted with. It says what threads the build goes on with.
    #[must_use]
    pub fn last(&self) -> &BuildPlan {
        (self.transposed.get())
            .or_else(|| self.counted.get())
            .or_else(|| self.identified())
            .unwrap_or(self.plan)
    }

    /// The last plan of the build with what its read found, once it has read its input.
    #[must_use]
    pub fn identified(&self) -> Option<&BuildPlan> {
        self.identified
            .iter()
            .flatten()
            .rev()
            .find_map(OnceLock::get)
            .map(Box::as_ref)
    }

    /// Whether the build was planned again with what holds whatever its identifiers,
    /// its dictionary having failed on its budget: identifiers chosen against the hash
    /// bring a build here, and others only where they fall beyond one of the plan's
    /// bounds, each four standard deviations above.
    #[must_use]
    pub fn replanned(&self) -> bool {
        self.identified.iter().any(|of_set| {
            let plans = of_set.each_ref().map(OnceLock::get);
            (plans.windows(2)).any(|p| matches!(p, [Some(before), Some(_)] if before.fits()))
        })
    }

    /// The plan of the build with what it counted, once it has reached its cut.
    #[must_use]
    pub fn counted(&self) -> Option<&BuildPlan> {
        self.counted.get()
    }

    /// The plan of the transposition with what it counted, once it has reached its cut.
    #[must_use]
    pub fn transposed(&self) -> Option<&BuildPlan> {
        self.transposed.get()
    }

    /// The bytes the build's own budget holds at the most, as the build's plans count
    /// them: the estimate beside the peak of that budget in a read's result
    /// (`docs/ux-contract.md` P-9). Until its cut a build has no bound, and its plan
    /// counts the whole budget, as [`BuildPlan::run_bytes`] does. The plan made at a cut
    /// counts what the build holds from there on: once the build has passed a cut, this is
    /// the larger of the peak read at the last cut and what the plan made there counts
    /// ahead, each holder at its most.
    #[must_use]
    pub fn run_bytes(&self) -> u64 {
        let last = self.last();
        if self.counted.get().is_none() || !last.fits() {
            return self.budget.limit();
        }
        let ahead = last.most_in_ledger(1).unwrap_or(u64::MAX);
        ahead
            .max(self.at_cut.load(Ordering::Relaxed))
            .min(self.budget.limit())
    }
}

impl fmt::Debug for Checkpoint<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Checkpoint")
            .field("identified", &self.identified().map(BuildPlan::peak_bytes))
            .field("counted", &self.counted.get().map(BuildPlan::peak_bytes))
            .field(
                "transposed",
                &self.transposed.get().map(BuildPlan::peak_bytes),
            )
            .finish_non_exhaustive()
    }
}

impl Progress for Checkpoint<'_> {
    fn begin(&self, phase: BuildPhase, total: Option<u64>) {
        self.progress.begin(phase, total);
    }

    fn advance(&self, phase: BuildPhase, done: u64) {
        self.progress.advance(phase, done);
    }

    fn end(&self, phase: BuildPhase, made: u64) {
        self.progress.end(phase, made);
    }

    fn stopped(&self) -> bool {
        self.progress.stopped()
    }

    fn settle(&self) {
        self.progress.settle();
    }

    fn admit(&self) -> Result<(), InsufficientBudget> {
        if self.plan.fits() {
            return Ok(());
        }
        Err(self.short(self.plan))
    }

    fn fewer_threads(&self, threads: NonZeroUsize) -> bool {
        self.go_on_with(self.last().budget, threads);
        true
    }

    fn identifiers(&self, read: &Identifiers<'_>) -> Result<NonZeroUsize, InsufficientBudget> {
        // A dictionary kept by another run is there whole: its last set is the last read.
        let of_set = &self.identified[read.set()];
        let [first, .., last] = of_set;
        let made = first.get().is_some();
        let next = of_set.iter().find(|plan| plan.get().is_none());
        let identified = next.unwrap_or(last);
        let identified = identified.get_or_init(|| Box::new(self.last().identified(read)));
        debug_assert!(
            made || identified.threads != read.threads()
                || self.budget.limit().saturating_sub(read.available())
                    <= identified.stages.first().map_or(0, Stage::least),
            "what the ledger holds once the identifiers are collected is in its stage"
        );
        self.decided(identified)?;
        Ok(identified.threads)
    }

    fn checkpoint(&self, cut: &Cut<'_>) -> Result<(Resources, MappedRows), BuildError> {
        self.at_cut.store(self.budget.peak(), Ordering::Relaxed);
        let last = self.last();
        let counted = self.counted.get_or_init(|| last.counted(cut));
        counted.assert_counting(cut.resources(), cut.available());
        self.decided(counted)?;
        if let Some(disks) = self.disks {
            let on = counted.resources();
            disks(&cut.files(on.threads.get(), on.ledger, counted.rows))?;
        }
        // The transposition that writes an in-adjacency is decided at its own cut: until
        // then the claim stays whole.
        if !cut.in_adjacency() {
            self.trim(counted);
        }
        Ok((counted.resources(), counted.rows))
    }

    fn transposition(&self, cut: &Transposition<'_>) -> Result<Resources, InsufficientBudget> {
        self.at_cut.store(self.budget.peak(), Ordering::Relaxed);
        let last = self.last();
        let transposed = self.transposed.get_or_init(|| last.transposed(cut));
        transposed.assert_counting(cut.resources(), cut.available());
        self.decided(transposed)?;
        self.trim(transposed);
        Ok(transposed.resources())
    }
}

impl BuildPlan {
    /// What the build goes on with.
    fn resources(&self) -> Resources {
        Resources {
            threads: self.threads,
            ledger: self.ledger(),
        }
    }

    /// The counting stage of a plan made at a cut, on the threads that counted, is what
    /// the ledger held there: `on`, of which `available` bytes were free.
    fn assert_counting(&self, on: Resources, available: u64) {
        debug_assert!(
            self.threads != on.threads
                || on.ledger.checked_sub(available)
                    == self.stages.get(1).map(|s| total(
                        s.holders
                            .split_last()
                            .map_or(&[][..], |(_, ledger)| ledger)
                            .iter()
                            .filter(|h| h.name != "page rounding")
                            .map(|h| h.least)
                    )),
            "the counting stage is what the ledger held at the cut"
        );
    }
}

impl Checkpoint<'_> {
    /// The build goes on with `plan`, made at a checkpoint, on its threads; or it is
    /// refused there.
    fn decided(&self, plan: &BuildPlan) -> Result<(), InsufficientBudget> {
        if plan.fits() {
            self.go_on_with(plan.budget, plan.threads);
            return Ok(());
        }
        Err(self.short(plan))
    }

    /// The build goes on within `granted` bytes on `threads` threads, no more than before:
    /// what the others held beside its budget is its budget's.
    fn go_on_with(&self, granted: u64, threads: NonZeroUsize) {
        let ledger = everygraph_core::ledger_within(granted, threads.get(), FileBytes::NONE);
        if ledger > self.budget.limit() {
            self.budget.trim_claim(claim(granted, threads));
            self.budget.raise_to(ledger);
        }
    }

    /// Lowers the build's claim to what `plan`, the plan at its last cut, holds from there:
    /// every holder is exact, so the build takes nothing beyond it.
    fn trim(&self, plan: &BuildPlan) {
        debug_assert!(
            (plan.stages.iter().skip(1)).all(|s| s.most() == Some(s.bytes)),
            "a holder of the build can still grow after its last cut"
        );
        self.budget
            .trim_claim(claim(plan.ahead_bytes(), plan.threads));
    }

    /// The refusal of the build's ledger where `plan` does not fit.
    fn short(&self, plan: &BuildPlan) -> InsufficientBudget {
        let available = self.budget.available();
        let short = plan.peak_bytes().saturating_sub(plan.budget);
        InsufficientBudget::new(INGEST, available.saturating_add(short), available)
    }
}
