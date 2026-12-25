// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A build's progress through its checkpoints (P-22).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{Budget, InsufficientBudget, Memory};
use everygraph_ingest::build::{BuildPhase, Cut, Identifiers, MappedRows, Progress, Transposition};

use super::{BuildPlan, INGEST};
use crate::planner::{Refusal, Stage, total};

/// A build's progress through its checkpoints (P-22): the events of the caller's
/// progress, and at the cut the plan of the build with what it counted
/// ([`BuildPlan::counted`]), at the transposition's cut the plan of the transposition
/// ([`BuildPlan::transposed`]). When that plan fits, the build's claim on the process's
/// ledger is lowered to it (at the cut only when no transposition follows); when it does
/// not, the build ends there, and [`refusal`](Self::refusal) says why. A build whose plan
/// does not fit its budget ends before its first read, with the plan's refusal.
pub struct Checkpoint<'a> {
    plan: &'a BuildPlan,
    memory: &'a Memory,
    progress: &'a dyn Progress,
    identified: OnceLock<BuildPlan>,
    /// The plan with figures of the identifiers that hold whatever they are, made when
    /// the build failed on its budget after `identified`, which rests on their hashes.
    replanned: OnceLock<BuildPlan>,
    counted: OnceLock<BuildPlan>,
    transposed: OnceLock<BuildPlan>,
    /// The build's own budget and its peak when the build reached its last cut, when
    /// the checkpoint reads it ([`Checkpoint::measuring`]).
    measured: Option<(&'a Budget, AtomicU64)>,
}

impl<'a> Checkpoint<'a> {
    /// The checkpoint of the build `plan`, admitted into `memory`, whose events go to
    /// `progress`.
    #[must_use]
    pub fn new(plan: &'a BuildPlan, memory: &'a Memory, progress: &'a dyn Progress) -> Self {
        Self {
            plan,
            memory,
            progress,
            identified: OnceLock::new(),
            replanned: OnceLock::new(),
            counted: OnceLock::new(),
            transposed: OnceLock::new(),
            measured: None,
        }
    }

    /// The refusal at a checkpoint, when the build did not fit with what it counted; or
    /// the refusal of the plan, before any work, when the build was run in a budget its
    /// plan does not fit ([`Progress::admit`]).
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        (self.transposed.get().and_then(BuildPlan::refusal))
            .or_else(|| self.counted.get()?.refusal())
            .or_else(|| self.identified()?.refusal())
            .or_else(|| self.plan.refusal())
    }

    /// The plan of the build with what its read found, once it has read its input; when
    /// its dictionary then failed on its budget, with what holds whatever the
    /// identifiers.
    #[must_use]
    pub fn identified(&self) -> Option<&BuildPlan> {
        self.replanned.get().or_else(|| self.identified.get())
    }

    /// Whether the build was planned again with what holds whatever its identifiers,
    /// its dictionary having failed on its budget: identifiers chosen against the hash
    /// bring a build here, and others only where they fall beyond one of the plan's
    /// bounds, each four standard deviations above.
    #[must_use]
    pub fn replanned(&self) -> bool {
        self.replanned.get().is_some()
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

    /// The same checkpoint, which also reads the peak of `budget`, the build's own
    /// budget, at each cut, for [`run_bytes`](Self::run_bytes).
    #[must_use]
    pub fn measuring(self, budget: &'a Budget) -> Self {
        Self {
            measured: Some((budget, AtomicU64::new(0))),
            ..self
        }
    }

    /// Reads the peak of the build's budget at a cut.
    fn at_cut(&self) {
        if let Some((budget, at_cut)) = &self.measured {
            at_cut.store(budget.peak(), Ordering::Relaxed);
        }
    }

    /// The bytes the build's own budget holds at the most, as the build's plans count
    /// them: the estimate beside the peak of that budget in a read's result
    /// (`docs/ux-contract.md` P-9). Until its cut a build has no bound, and its plan
    /// counts the whole ledger ([`BuildPlan::run_bytes`]). The plan made at a cut counts
    /// what the build holds from there on. So, once the build has reached a cut of a
    /// checkpoint that is [`measuring`](Self::measuring), it is the larger of the peak
    /// read at the last cut and what the plan made there counts ahead, each holder at
    /// its most.
    #[must_use]
    pub fn run_bytes(&self) -> u64 {
        let last = self.transposed.get().or_else(|| self.counted.get());
        let (Some(last), Some((_, at_cut))) = (last, &self.measured) else {
            return self.plan.run_bytes();
        };
        let ahead = last.most_in_ledger(1).unwrap_or(u64::MAX);
        ahead
            .max(at_cut.load(Ordering::Relaxed))
            .min(self.plan.ledger())
    }
}

impl std::fmt::Debug for Checkpoint<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checkpoint")
            .field(
                "identified",
                &self.identified.get().map(BuildPlan::peak_bytes),
            )
            .field(
                "replanned",
                &self.replanned.get().map(BuildPlan::peak_bytes),
            )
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

    fn identifiers(&self, read: &Identifiers) -> Result<(), InsufficientBudget> {
        let mut first = false;
        let mut identified = self.identified.get_or_init(|| {
            first = true;
            self.plan.identified(read)
        });
        if first {
            debug_assert!(
                self.plan.ledger().saturating_sub(read.available())
                    <= identified.stages.first().map_or(0, Stage::least),
                "what the ledger holds once the identifiers are collected is in its stage"
            );
        } else {
            identified = self.replanned.get_or_init(|| self.plan.identified(read));
        }
        if identified.fits() {
            return Ok(());
        }
        Err(self.short(identified))
    }

    fn checkpoint(&self, cut: &Cut<'_>) -> Result<MappedRows, InsufficientBudget> {
        self.at_cut();
        let counted = self.counted.get_or_init(|| self.read().counted(cut));
        debug_assert_eq!(
            self.plan.ledger().checked_sub(cut.available()),
            counted.stages.get(1).map(|s| total(
                s.holders
                    .split_last()
                    .map_or(&[][..], |(_, ledger)| ledger)
                    .iter()
                    .filter(|h| h.name != "page rounding")
                    .map(|h| h.least)
            )),
            "the counting stage is what the ledger held at the cut"
        );
        if counted.fits() {
            // The transposition that writes an in-adjacency is decided at its own cut:
            // until then the claim stays whole.
            if !cut.in_adjacency() {
                self.trim(counted);
            }
            return Ok(counted.rows);
        }
        Err(self.short(counted))
    }

    fn transposition(&self, cut: &Transposition<'_>) -> Result<(), InsufficientBudget> {
        self.at_cut();
        let transposed = self.transposed.get_or_init(|| self.read().transposed(cut));
        debug_assert_eq!(
            self.plan.ledger().checked_sub(cut.available()),
            transposed.stages.get(1).map(|s| total(
                s.holders
                    .split_last()
                    .map_or(&[][..], |(_, ledger)| ledger)
                    .iter()
                    .filter(|h| h.name != "page rounding")
                    .map(|h| h.least)
            )),
            "the transposition's counting stage is what the ledger held at its cut"
        );
        if transposed.fits() {
            self.trim(transposed);
            return Ok(());
        }
        Err(self.short(transposed))
    }
}

impl Checkpoint<'_> {
    /// The plan of the build with what its read found, or before it.
    fn read(&self) -> &BuildPlan {
        self.identified.get().unwrap_or(self.plan)
    }

    /// Lowers the build's claim to what `plan`, the plan at its last cut, holds from there:
    /// every holder is exact, so the build takes nothing beyond it.
    fn trim(&self, plan: &BuildPlan) {
        debug_assert!(
            (plan.stages.iter().skip(1)).all(|s| s.most() == Some(s.bytes)),
            "a holder of the build can still grow after its last cut"
        );
        let claim = plan.claim(plan.ahead_bytes());
        self.memory.accountant().trim_claim(claim);
    }

    /// The refusal of the build's ledger at a checkpoint whose plan, `plan`, does not fit.
    fn short(&self, plan: &BuildPlan) -> InsufficientBudget {
        let available = self.memory.available();
        let short = plan.peak_bytes().saturating_sub(plan.budget);
        InsufficientBudget::new(INGEST, available.saturating_add(short), available)
    }
}
