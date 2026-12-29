// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Work that makes no choice: the opening of a graph file, and the commands that run no
//! operation. What it holds is known before any of it is taken, and it runs on one thread, so
//! the budget that its refusal names is the smallest that works.

use everygraph_core::{FileBytes, SystemMemory};

use super::document::{free_for_none, largest};
use super::{
    Breakdown, Cause, NamedBudget, Origin, PlanHolder, Refusal, RefusedAt, Shortfall, Stage, Way,
    WayNote,
};

/// Work whose memory is known before it starts.
#[derive(Clone, Debug)]
pub struct Fixed {
    /// What does it: a command, `open`, or the operation that the graph is opened for.
    pub operation: &'static str,
    /// What it holds in the ledger together, where it holds the most.
    pub holds: Vec<(&'static str, u64)>,
    /// What it holds of its files through the system.
    pub files: FileBytes,
    /// Whether it opens the graph for work that is planned once it is open, which may need
    /// more.
    pub opens: bool,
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

    /// Its refusal in a budget of `budget` bytes, which came `from` there, on a machine of
    /// `memory`, before any of it is taken; `None` where it fits.
    #[must_use]
    pub fn refusal(
        &self,
        (budget, from): (u64, Origin),
        memory: Option<SystemMemory>,
    ) -> Option<Refusal> {
        let stage = self.stage();
        let needs = stage.bytes;
        if needs <= budget {
            return None;
        }
        let machine = memory.map(|m| m.total());
        let beyond_machine = machine.is_some_and(|m| needs > m);
        let note = if self.opens {
            WayNote::Opens
        } else {
            WayNote::Smallest {
                counted: false,
                threads: None,
            }
        };
        let way = if beyond_machine {
            Way::machine(needs, WayNote::None)
        } else {
            Way::budget(needs, note)
        };
        let shortfall = Shortfall {
            needs_bytes: needs,
            at_most_bytes: None,
            threads: 1,
            parts: Some(Breakdown::Holders(largest(&stage, true))),
            named: self.opens.then_some(NamedBudget::Opening),
            counting: None,
            on_disk: false,
            budget_bytes: budget,
            free_bytes: free_for_none(memory, budget, from),
            smallest_budget_bytes: (!self.opens).then_some(needs),
            beyond_machine,
            nodes: 0,
            bytes_each: 0,
        };
        Some(Refusal::new(
            "InsufficientBudget",
            self.operation,
            Cause::Budget,
            Some(shortfall),
            machine,
            vec![way],
            RefusedAt::Before,
        ))
    }
}
