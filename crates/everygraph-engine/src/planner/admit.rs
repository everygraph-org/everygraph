// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Admission (ADR 0031, "The guarantee of memory" and step 1): what an admitted plan may hold
//! is taken from the process's ledger before any work, as `DuckDB`'s buffer
//! manager reserves memory for an operator and Spark's memory manager grants execution
//! memory to a task. Two calls admitted at once cannot both get memory that only one can
//! have, and a call that was admitted is not refused later because another call took its
//! memory. There is no arbiter between calls: a call that the ledger cannot serve plans
//! again against what the ledger has left, and runs on that plan or is refused before
//! any work.
//!
//! What is taken is the whole of what the plan counts and the ledger does not hold
//! yet: its peak when the plan runs ([`Band::Run`]), its budget when the plan is decided
//! at its checkpoint ([`Band::Checkpoint`]), where what the run needs is not known
//! before. At its checkpoint the run lowers the reservation to the plan of what it
//! counted, and the ledger has the rest for other calls. Every caller admits through
//! [`Plan::admit`], into a ledger made by [`process_ledger`]; none computes a claim.
//!
//! The reserve in it (`docs/ux-contract.md` P-21) is memory that the process holds
//! during the call and no reservation counts, so the ledger holds it from the admission:
//! the freed blocks and the written bytes that the process keeps never take its room. It
//! is the reserve of the most that the run can take within its budget, not of its peak:
//! an elastic holder (strong components' pairs) grows past the claim, and the page tables
//! of what it takes then have their room.

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{
    Budget, Claim, FileBytes, InsufficientBudget, Memory, MemoryAccountant, MemoryKind,
    PROCESS_RESERVE, Pages, ledger_within, reserve,
};
use everygraph_kernels::operation::Holds;

use super::{Force, Held, Plan, Request, RunCounts, enough_for_any, plan};
use crate::run::Session;

/// How a plan is admitted (ADR 0031, step 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// Its peak is within the budget: it runs.
    Run,
    /// What it holds until its next count is within the budget, and its peak is not or it
    /// has a holder of no bound: it runs to that count, and is decided there.
    Checkpoint,
    /// It is refused.
    Refused,
}

/// The ledger of a process whose budget is `budget` bytes, its buffers on `pages`. It
/// holds the process's own part of the reserve (`docs/ux-contract.md` P-21) once, for as
/// long as the process runs: every plan counts that part, and no call claims it.
///
/// # Errors
///
/// [`InsufficientBudget`] when the budget is less than that part: every call would be
/// refused.
pub fn process_ledger(budget: u64, pages: Pages) -> Result<Arc<Budget>, InsufficientBudget> {
    let root = Budget::new(budget).with_pages(pages);
    root.try_reserve("the process itself", MemoryKind::Anonymous, PROCESS_RESERVE)?;
    Ok(Arc::new(root))
}

/// The claim of a run that is granted `granted` bytes in all and can take up to `most`, on
/// `threads` threads that hold `files` through the system, where the process's ledger
/// already holds its own part of the reserve and `beside` bytes that the run counts: the
/// most that the run's ledger can hold of what it is granted, and the reserve beside the
/// most it can take.
pub(super) fn claim(
    [granted, most]: [u64; 2],
    beside: u64,
    threads: NonZeroUsize,
    files: FileBytes,
) -> Claim {
    let within = |bytes| ledger_within(bytes, threads.get(), files);
    let ledger = within(granted);
    debug_assert!(
        beside <= ledger,
        "the run counts what the ledger holds of it"
    );
    Claim {
        ledger: ledger.saturating_sub(beside),
        reserve: most.saturating_sub(within(most).saturating_add(PROCESS_RESERVE)),
    }
}

/// The part of a run's reserve for the `files` that it holds through the system, which its
/// session holds.
pub(super) fn file_part(files: FileBytes) -> u64 {
    reserve(0, files, 0) - PROCESS_RESERVE
}

/// What an admitted call holds of the process's ledger: the budget of its run, with its
/// claim. Dropping it gives the ledger what is left of the claim; what the call still
/// holds (its result, a representation its session keeps) stays reserved, with its page
/// tables. The threads of the run have ended. What it read of the graph file through the
/// system stays while the file is open: its session holds that ([`Plan::admit`]).
#[derive(Debug)]
pub struct Grant {
    plan: Plan,
    budget: Arc<Budget>,
    beside: u64,
}

impl Grant {
    /// The plan that was admitted: the plan asked for, or when another call took its
    /// memory meanwhile, the plan of the same call in what the ledger had left.
    #[must_use]
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The budget of the run.
    #[must_use]
    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }

    /// The accountant of the run.
    #[must_use]
    pub fn memory(&self) -> Memory {
        Memory::from(Arc::clone(&self.budget))
    }

    /// The most the plan's holders held in the ledger so far: the peak of the run's
    /// budget, and what the ledger held beside it for the open graph and the session.
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.budget.peak().saturating_add(self.beside)
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        let ledger = self.budget.used().saturating_add(self.beside);
        let left = reserve(0, FileBytes::NONE, ledger);
        self.budget.settle(left - PROCESS_RESERVE);
    }
}

impl Plan {
    /// Admits the run of this plan into `root`, the process's ledger, which already
    /// holds the process's part of the reserve, the open graph's indexes and what
    /// `session` keeps: reserves what the plan counts beyond those before any work, after
    /// `session` has dropped what the plan drops. A budget the caller asked for above
    /// the ledger's limit raises the limit first (P-17).
    ///
    /// The part of the reserve for the graph file (the page tables of what is read through
    /// its map, and the page cache's index) goes to `session`, which holds it once for all
    /// its runs until it is dropped, as the process does until the file is closed. The
    /// budget of the run gets the rest.
    ///
    /// When the ledger does not have the claim, another graph or call took it since the
    /// plan was made: the call is planned again in what the ledger had left, and that
    /// plan is admitted, or is refused.
    ///
    /// The session drops before the ledger reserves, and nothing holds the ledger
    /// between the two: another call can take the bytes a drop gave back. The call is
    /// then planned again like any other, and what its session dropped stays dropped,
    /// also when that plan is refused: a later call builds it again.
    ///
    /// # Errors
    ///
    /// The plan that is refused, before any work: this plan, or the plan of the same
    /// call in what the ledger has left. Its [`refusal`](Plan::refusal) names the
    /// smallest budget that fits, and its document is the plan document of the call.
    pub fn admit(&self, root: &Arc<Budget>, session: &mut Session) -> Result<Grant, Box<Self>> {
        let mut plan = self.clone();
        let before = session.file_bytes();
        // Each round plans in strictly less than the round before: it ends admitted, or
        // refused at the latest below the smallest budget of the call.
        loop {
            if plan.refusal.is_some() {
                // No more than before: the session gives back what it took for the run.
                let _ = session.hold_files(root, before.min(session.file_bytes()));
                return Err(Box::new(plan));
            }
            if let Some((asked, _)) = plan.request.memory {
                root.raise_to(asked);
            }
            session.drop_for(&plan);
            let kept = session.held_bytes();
            let beside = plan.graph.held.saturating_add(kept);
            let limit = plan.ledger().saturating_sub(beside);
            let admitted = session
                .hold_files(root, file_part(plan.files))
                .and_then(|()| Budget::within(root, limit, plan.claim(kept)));
            match admitted {
                Ok(budget) => {
                    return Ok(Grant {
                        plan,
                        budget: Arc::new(budget),
                        beside,
                    });
                }
                Err(refused) => {
                    let held = beside
                        .saturating_add(session.file_bytes())
                        .saturating_add(PROCESS_RESERVE);
                    plan = plan.within(refused.available.saturating_add(held));
                }
            }
        }
    }

    /// What the run of this plan claims of the process's ledger while its session keeps
    /// `kept` bytes: all that the plan counts and the ledger does not hold yet for the
    /// open graph, the session, the graph file and the process's part of the reserve. The plan's peak,
    /// and the reserve of the most that the run can take: its [high](Self::high_bytes), within
    /// its budget. Its whole budget when it is decided at a count.
    fn claim(&self, kept: u64) -> Claim {
        let decided = self.band() == Band::Checkpoint || self.counts_anew();
        let [granted, most] = if decided {
            [self.budget; 2]
        } else {
            let high = self.high_bytes().unwrap_or(self.budget);
            [self.peak_bytes(), high.min(self.budget)]
        };
        let beside = self.graph.held.saturating_add(kept);
        let claim = claim([granted, most], beside, self.threads, self.files);
        Claim {
            reserve: claim.reserve.saturating_sub(file_part(self.files)),
            ..claim
        }
    }

    /// Lowers the claim of the run in `memory` to this plan, the plan of the run with
    /// what it counted at its checkpoint, while its session keeps `kept` bytes beside
    /// what the run built: the ledger gets the rest of the claim back at once, for other
    /// calls. The claim of a run that is decided again at its next count stays whole; so
    /// does that of a plan with a holder of no bound left, which does not bound the run.
    pub(crate) fn trim(&self, memory: &Memory, kept: u64) {
        if self.bounded() {
            memory.accountant().trim_claim(self.claim(kept));
        }
    }

    /// Makes the claim of the run in `memory`, which holds nothing now, that of this plan, on
    /// which it begins again while its session keeps `kept` bytes: what the reserve of its
    /// threads was is its ledger's.
    pub(crate) fn claim_again(&self, memory: &Memory, kept: u64) {
        self.trim(memory, kept);
        let beside = self.graph.held.saturating_add(kept);
        memory
            .accountant()
            .raise_to(self.ledger().saturating_sub(beside));
    }

    /// What the session keeps once it has dropped what this plan drops.
    fn held(&self) -> Vec<Held> {
        let kept = self.request.held.iter().filter(|h| !self.drops(h.rep));
        kept.copied().collect()
    }

    /// The plan of the same call when the process's ledger can give it `room` bytes at
    /// most, and its session has dropped what this plan drops.
    fn within(&self, room: u64) -> Self {
        let was = self.request.room.unwrap_or(self.budget);
        let request = Request {
            // What the call lost, the others hold.
            elsewhere: self
                .request
                .elsewhere
                .saturating_add(was.saturating_sub(room)),
            room: Some(room.min(self.budget.saturating_sub(1))),
            held: self.held(),
            ..self.request.clone()
        };
        self.again(&request)
    }

    /// The run of this plan at a count, where its kernel `counted` what each holder named
    /// there holds from there on: the same function plans it again. First as it runs: on the
    /// threads and with the regime, the tier, the read mode and the read window it runs with,
    /// and beside all that its session keeps since it was admitted, for a run under way drops
    /// nothing. When that does not fit, afresh: on any threads the call may take, and alone,
    /// without what its session keeps and the run does not read. That plan fits, and the run
    /// [begins again](Self::begins_again) on it; or it is the refusal at the checkpoint. A
    /// least below a holder's own counts as its own.
    #[must_use]
    #[expect(
        clippy::iter_cloned_collect,
        reason = "a name and a count for each holder the kernel counted: a handful"
    )]
    pub fn counted(&self, counted: &[(&'static str, Holds)]) -> Self {
        let counts = RunCounts {
            holders: counted.iter().copied().collect(),
            window: Some(self.window),
            own_alone: self.own_alone,
            forced: self.request.force.threads,
        };
        let goes_on = self.counted_as(counts.clone(), self.held(), Some(self.threads));
        if goes_on.fits() {
            return goes_on;
        }
        self.counted_afresh(&counts, counts.forced)
    }

    /// Whether the run that counted what this plan was made with goes on with it, as it runs.
    #[must_use]
    pub fn goes_on(&self) -> bool {
        let counted = self.request.counted.as_ref();
        self.fits() && counted.is_some_and(|c| c.window.is_some())
    }

    /// Whether it begins again on it.
    #[must_use]
    pub fn begins_again(&self) -> bool {
        self.fits() && self.request.counted.is_some() && !self.goes_on()
    }

    /// Whether it begins again on it, and counts anew: what a call that is not deterministic
    /// counts changes from run to run.
    fn counts_anew(&self) -> bool {
        self.begins_again() && !self.call.deterministic()
    }

    /// The bytes that are enough for the run of this plan, whatever it counts from here on, on
    /// the fewest threads that it may begin again on. For a call that is not deterministic,
    /// those that are enough for any of its runs.
    #[must_use]
    pub fn enough_bytes(&self) -> u64 {
        let (request, counts) = (&self.request, self.request.counted.as_ref());
        let forced = counts.map_or(request.force.threads, |c| c.forced);
        let fewest = forced.unwrap_or(NonZeroUsize::MIN);
        match counts.filter(|_| self.call.deterministic()) {
            Some(counts) => self.counted_afresh(counts, Some(fewest)).peak_bytes(),
            None => enough_for_any(&self.call, &self.graph, &self.machine, request, fewest),
        }
    }

    /// Whether a count may still refuse the run that goes on with this plan, or begins again on
    /// it: whether its budget holds less than [what is enough](Self::enough_bytes).
    #[must_use]
    pub fn may_be_refused(&self) -> bool {
        let decided = self.band() == Band::Checkpoint || self.counts_anew();
        decided && self.enough_bytes() > self.budget
    }

    /// The plan of a run that begins again with its `counts`, on these threads or on any,
    /// without what its session keeps and the run does not read.
    fn counted_afresh(&self, counts: &RunCounts, threads: Option<NonZeroUsize>) -> Self {
        let mut held = self.held();
        held.retain(|h| self.reads_kept(h.rep));
        let counts = RunCounts {
            window: None,
            ..counts.clone()
        };
        self.counted_as(counts, held, threads)
    }

    /// The plan of the run at its checkpoint with its `counts`, beside what its session keeps,
    /// `held`, on these `threads` or on any, in the budget that it was admitted with: where that is
    /// what other calls leave, its refusal is for what they hold. It reads the file as before: what
    /// it read through the page cache left an index there, which a direct read would not lose.
    fn counted_as(
        &self,
        counts: RunCounts,
        held: Vec<Held>,
        threads: Option<NonZeroUsize>,
    ) -> Self {
        let request = Request {
            memory: Some((self.budget, self.budget_from)),
            held,
            counted: Some(counts),
            force: Force {
                regime: Some(self.regime),
                tier: Some(self.tier),
                threads,
                read_mode: Some(self.read_mode),
                ..self.request.force
            },
            ..self.request.clone()
        };
        self.again(&request)
    }

    /// The plan of the same call on the same graph and machine, as `request` asks.
    fn again(&self, request: &Request) -> Self {
        // A budget above the machine was refused when this plan was made, and no
        // request made here asks for more.
        plan(&self.call, &self.graph, &self.machine, request)
            .expect("a budget this plan already had")
    }
}
