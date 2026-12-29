// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Work that makes no choice: the opening of a graph file, and the commands that run no
//! operation. What it holds is known before any of it is taken, and it runs on one thread, so
//! the budget that its refusal names is the smallest that works.

use std::sync::Arc;

use everygraph_core::{
    Budget, Claim, FileBytes, PROCESS_RESERVE, SystemMemory, ledger_within, reserve,
};

use super::document::{free_for_none, largest};
use super::{
    Breakdown, Cause, Change, NamedBudget, Origin, PlanHolder, Refusal, RefusedAt, Request,
    RunNeeds, Shortfall, Stage, Way, WayNote, raise_to_given, total,
};

/// What work whose memory is known goes before: a run, which is planned once the work is done and
/// may need more.
#[derive(Clone, Debug)]
pub enum Before {
    /// The graph is opened for it. The refusal of the run, as the file tells what it needs
    /// before it is open; `None` where it does not.
    Opening(Option<Box<Refusal>>),
    /// The nodes that it is given are read.
    Nodes,
    /// The input of a read is opened and sampled.
    Input,
}

/// The budgets that open a graph, which takes `needs` bytes, for a run that `ahead` refuses: those
/// that it names, for the graph and the run, else what the opening needs.
fn opening(needs: u64, ahead: Option<&Refusal>) -> Vec<Way> {
    let named = ahead.map_or(&[][..], |ahead| &ahead.ways_forward);
    let budgets = named.iter().filter_map(|way| {
        let Change::Budget {
            memory: Some(run), ..
        } = way.change
        else {
            return None;
        };
        let run_needs = match way.note {
            WayNote::Smallest { .. } => RunNeeds::This,
            WayNote::Enough(_) => RunNeeds::Less,
            WayNote::AtLeast(_) => RunNeeds::More,
            _ => return None,
        };
        Some(Way::budget(run.max(needs), WayNote::Opens(run_needs)))
    });
    let mut ways: Vec<Way> = budgets.collect();
    if ways.is_empty() {
        ways.push(Way::budget(needs, WayNote::Opens(RunNeeds::More)));
    }
    ways
}

/// Work whose memory is known before it starts.
#[derive(Clone, Debug)]
pub struct Fixed {
    /// What does it: a command, `open`, or the operation that the graph is opened for.
    pub operation: &'static str,
    /// What it holds in the ledger together, where it holds the most.
    pub holds: Vec<(&'static str, u64)>,
    /// What it holds of its files through the system.
    pub files: FileBytes,
    /// The run that it is done for, if it is for one.
    pub before: Option<Before>,
}

impl Fixed {
    /// What it holds, with the memory outside the ledger.
    fn stage(&self) -> Stage {
        let holders = self.holds.iter();
        let holders = holders.map(|&(name, bytes)| PlanHolder::exact(name, bytes));
        Stage::new(super::OPENING, holders.collect(), 1, self.files)
    }

    /// The smallest budget that it works in.
    #[must_use]
    pub fn smallest(&self) -> u64 {
        self.stage().bytes
    }

    /// What `work` gives in the budget `asked`, or in the process's, inside `root`, the process's
    /// ledger, which holds `own` bytes of what this holds already. The rest is taken of the ledger in
    /// one step, before any of the work, so no other call takes it from under that; what is left of
    /// it once the work is done goes back.
    ///
    /// # Errors
    ///
    /// Its refusal, before any of the work, on a machine of `memory`: for what the other graphs and
    /// calls hold, where that is why.
    pub fn within<T>(
        &self,
        asked: Option<(u64, Origin)>,
        (root, own): (&Arc<Budget>, u64),
        memory: Option<SystemMemory>,
        work: impl FnOnce(&Arc<Budget>) -> T,
    ) -> Result<T, Box<Refusal>> {
        let (budget, from) = asked.unwrap_or((u64::MAX, Origin::Default));
        let ledger = total(self.holds.iter().map(|&(_, bytes)| bytes));
        let claim = Claim {
            ledger: ledger.saturating_sub(own),
            reserve: (self.smallest() - PROCESS_RESERVE).saturating_sub(ledger),
        };
        let inside = loop {
            let request = Request {
                memory: asked,
                ..Request::default()
            };
            let request = request.within(root, own);
            if let Some(refused) = self.refusal((budget, from), &request, memory) {
                return Err(Box::new(refused));
            }
            raise_to_given(root, asked);
            // Another call may take it from under this step: then this looks again.
            if let Ok(inside) =
                Budget::within(root, ledger_within(budget, 1, FileBytes::NONE), claim)
            {
                break Arc::new(inside);
            }
        };
        let made = work(&inside);
        inside.settle(reserve(0, FileBytes::NONE, inside.used()) - PROCESS_RESERVE);
        Ok(made)
    }

    /// Its refusal in a budget of `budget` bytes, which came `from` there, within what the
    /// ledger that `request` was planned in leaves it ([`Request::within`]), on a machine of
    /// `memory`, before any of it is taken; `None` where it fits.
    #[must_use]
    pub fn refusal(
        &self,
        (budget, from): (u64, Origin),
        request: &Request,
        memory: Option<SystemMemory>,
    ) -> Option<Refusal> {
        let budget = request.room.map_or(budget, |room| budget.min(room));
        let stage = self.stage();
        let needs = stage.bytes;
        if needs <= budget {
            return None;
        }
        let machine = memory.map(|m| m.total());
        let beyond_machine = machine.is_some_and(|m| needs > m);
        let smallest = WayNote::Smallest {
            counted: false,
            threads: None,
        };
        let ways = match &self.before {
            _ if beyond_machine => vec![Way::machine(needs, WayNote::None)],
            None => vec![Way::budget(needs, smallest)],
            Some(Before::Opening(ahead)) => opening(needs, ahead.as_deref()),
            Some(Before::Nodes) => vec![Way::budget(needs, WayNote::HoldsNodes)],
            Some(Before::Input) => vec![Way::budget(needs, WayNote::AtLeastToOpen)],
        };
        let named = self.before.as_ref().map(|before| match before {
            Before::Opening(_) => NamedBudget::Opening,
            Before::Nodes => NamedBudget::Nodes,
            Before::Input => NamedBudget::Input,
        });
        let shortfall = Shortfall {
            needs_bytes: needs,
            at_most_bytes: None,
            threads: 1,
            parts: Some(Breakdown::Holders(largest(&stage, true))),
            named,
            counting: None,
            on_disk: false,
            budget_bytes: budget,
            elsewhere_bytes: None,
            free_bytes: free_for_none(memory, budget, from),
            smallest_budget_bytes: self.before.is_none().then_some(needs),
            beyond_machine,
            nodes: 0,
            bytes_each: 0,
        };
        let refusal = Refusal::new(
            "InsufficientBudget",
            self.operation,
            Cause::Budget,
            Some(shortfall),
            machine,
            ways,
            RefusedAt::Before,
        );
        Some(refusal.beside(request))
    }
}
