// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the machine has (`docs/ux-contract.md` P-2), the memory budget an operation
//! gets from it (P-11, P-16), and the accountant that holds the operation to it.

use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, MemoryProbe, SystemMemory};
use everygraph_engine::planner::{Fixed, Origin, Refusal, Request};
use everygraph_host::budget;
use everygraph_host::message::{self, PythonCall};
use everygraph_io::SystemMemoryProbe;
use serde_json::Value;

use crate::args::Given;
use crate::failure::{self, Failure};

/// What a step of a command may not pass: its budget, and the machine's memory in all,
/// if known. A refusal names the first, and offers no budget above the second (P-16).
pub(crate) type Limits = (u64, Option<u64>);

/// The budget of a command that runs no operation, on one thread: `export`, `info` and
/// `verify`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budgeted {
    pub(crate) bytes: u64,
    pub(crate) from: Origin,
    pub(crate) memory: Option<SystemMemory>,
}

impl Budgeted {
    /// The accountant of `work` on the file at `path`: the budget less the reserve
    /// (`docs/ux-contract.md` P-21), so that the process stays within the budget, not only the
    /// ledger.
    ///
    /// # Errors
    ///
    /// The refusal of a budget that does not hold it, before any of it is taken.
    pub(crate) fn admit(&self, work: &Fixed, path: &Path) -> Result<Arc<Budget>, Failure> {
        if let Some(refused) = self.refusal(work, path) {
            return Err(refused);
        }
        let ledger = everygraph_core::ledger_within(self.bytes, 1, work.files);
        Ok(Arc::new(
            Budget::new(ledger).with_pages(everygraph_io::PAGES),
        ))
    }

    /// The refusal of `work`, when the budget does not hold it.
    pub(crate) fn refused(&self, work: &Fixed) -> Option<Refusal> {
        work.refusal((self.bytes, self.from), &Request::default(), self.memory)
    }

    /// The same, of `work` on the file at `path`, as the command says it.
    pub(crate) fn refusal(&self, work: &Fixed, path: &Path) -> Option<Failure> {
        let refusal = self.refused(work)?;
        // These commands have no form in Python.
        let refused = failure::refused(&refusal, PythonCall::Written(""), path);
        Some(refused.on_existing_file())
    }

    /// The budget as the planner takes it: `None` for the default.
    pub(crate) fn asked(&self) -> Option<(u64, Origin)> {
        (self.from != Origin::Default).then_some((self.bytes, self.from))
    }

    /// What its steps may not pass.
    pub(crate) fn limits(&self) -> Limits {
        (self.bytes, self.memory.map(|m| m.total()))
    }
}

/// What the machine has for such a command.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Machine {
    pub(crate) memory: Option<SystemMemory>,
}

impl Machine {
    pub(crate) fn probe() -> Self {
        Self {
            memory: SystemMemoryProbe::new().probe().ok(),
        }
    }

    /// The budget of a command that runs no operation: `given`, from `--memory` or
    /// `EVERYGRAPH_MEMORY`, else the default on its one thread (P-11,
    /// `SystemMemory::default_budget`), or no limit where the system reports no memory figure:
    /// what such a command needs is known before its work, and is refused before it.
    ///
    /// # Errors
    ///
    /// A budget above the machine's memory in all is a usage error (P-16).
    pub(crate) fn budget(&self, given: Option<&Given>) -> Result<Budgeted, Failure> {
        let taken = within(given, self.memory.as_ref(), 1)?;
        let bytes = budget::given_or_default(taken, self.memory.as_ref(), 1);
        Ok(Budgeted {
            bytes: bytes.unwrap_or(budget::NO_LIMIT),
            from: given.map_or(Origin::Default, |given| given.origin),
            memory: self.memory,
        })
    }
}

/// The bytes of the budget `given` on the machine, which states `memory`
/// ([`budget::on_machine`]).
///
/// # Errors
///
/// One larger than the machine is a usage error before any plan (P-16), with the default on
/// `threads` threads among its ways.
pub(crate) fn within(
    given: Option<&Given>,
    memory: Option<&SystemMemory>,
    threads: usize,
) -> Result<Option<u64>, Failure> {
    let (Some(given), Some(memory)) = (given, memory) else {
        return Ok(given.map(|g| g.bytes));
    };
    let taken = budget::on_machine(given.bytes, memory.total()).ok_or_else(|| {
        let message = message::budget_above_machine(
            &given.typed(),
            given.bytes,
            memory.total(),
            memory.available(),
            memory.default_budget(threads),
        );
        Failure::of(message, failure::USAGE)
    })?;
    Ok(Some(taken))
}

/// Where a run ran, as its run facts name it (ADR 0035, decision 8): the system, and what
/// the kernel held for the process's control group as the run started, so that a
/// figure of the kernel's at its end is read as growth over its start.
pub(crate) struct RanOn {
    system: Value,
    kernel_start: Value,
}

impl RanOn {
    /// Taken at the start of a run that reads `data`, with its scratch in `scratch`, on
    /// pages of `page_bytes`.
    pub(crate) fn now(data: &Path, scratch: Option<&Path>, page_bytes: u64) -> Self {
        Self {
            kernel_start: everygraph_host::kernel_json(),
            system: everygraph_host::system_json(data, scratch, page_bytes),
        }
    }

    /// Adds `system` and `kernel_start` to the run facts `run`.
    pub(crate) fn put(&self, run: &mut Value) {
        run["system"] = self.system.clone();
        run["kernel_start"] = self.kernel_start.clone();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use everygraph_core::{FileBytes, PROCESS_RESERVE, SystemMemory};
    use everygraph_engine::planner::{Fixed, Origin};

    use super::{Machine, message};
    use crate::args::Given;
    use crate::failure;

    /// `--memory` or a variable of `bytes`, as given.
    fn given(bytes: u64) -> Given {
        Given {
            bytes,
            text: "x".to_owned(),
            origin: Origin::Argument,
        }
    }

    /// A machine of 64 GiB, with 60 of them free, in a control group of `limit` bytes with all
    /// of it free.
    fn container(limit: u64) -> Machine {
        let memory = SystemMemory::new(64 << 30, 60 << 30, Some(limit), Some(limit));
        Machine {
            memory: Some(memory),
        }
    }

    /// P-11 and P-16 on stubbed figures: the default follows them on the one thread of the
    /// command, a budget is taken as given, and one above the machine is the host's usage
    /// error, with that default among its ways.
    #[test]
    fn the_default_budget_follows_the_figures_of_the_system() {
        let memory = SystemMemory::new(64 << 30, 20 << 30, None, None);
        let machine = Machine {
            memory: Some(memory),
        };
        let default = machine.budget(None).unwrap();
        assert_eq!(default.from, Origin::Default);
        assert_eq!(
            default.bytes,
            (20 << 30) - everygraph_core::reserve(1, FileBytes::NONE, 0)
        );
        assert_eq!(default.limits(), (default.bytes, Some(64 << 30)));
        let asked = machine.budget(Some(&given(30 << 30))).unwrap();
        assert_eq!((asked.bytes, asked.from), (30 << 30, Origin::Argument));
        let above = given(65 << 30);
        let refused = machine.budget(Some(&above)).unwrap_err();
        assert_eq!(refused.status(), failure::USAGE);
        let (typed, default) = (above.typed(), default.bytes);
        let expected = message::budget_above_machine(&typed, 65 << 30, 64 << 30, 20 << 30, default);
        assert_eq!(refused.document(), expected.document());
    }

    /// P-16: Linux cuts the limit of a container down to whole pages, so its owner's figure
    /// may be above it by less than one. That budget is the limit; one a page above it is
    /// refused.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_budget_equal_to_the_limit_of_a_container_as_it_was_written_is_the_limit() {
        let page = everygraph_io::PAGES.rounding().page;
        let limit = 400_000_000 / page * page;
        let budget = |bytes| container(limit).budget(Some(&given(bytes)));
        for (asked, taken) in [
            (limit - 1, limit - 1),
            (limit, limit),
            (limit + 1, limit),
            (limit + page - 1, limit),
        ] {
            assert_eq!(budget(asked).unwrap().bytes, taken, "{asked}");
        }
        let refused = budget(limit + page).unwrap_err();
        assert_eq!(refused.status(), failure::USAGE);
    }

    /// Where the system reports no memory figure, a command that runs no operation has no
    /// limit at its default. A budget given is taken as given.
    #[test]
    fn with_no_memory_figure_the_default_is_no_limit() {
        let machine = Machine { memory: None };
        let budget = |given| machine.budget(given).unwrap().bytes;
        assert_eq!(budget(None), everygraph_host::budget::NO_LIMIT);
        assert_eq!(budget(Some(&given(1 << 30))), 1 << 30);
    }

    /// A command is refused before it takes anything, with the smallest budget that holds it,
    /// its work and the process; where the default is 0, for the memory free is less than the
    /// process takes, that is why (P-11). At that budget its ledger holds the work and not a
    /// byte more, in the pages of the process.
    #[test]
    fn a_command_is_refused_with_the_smallest_budget_that_holds_it() {
        let path = Path::new("g.eg");
        let work = Fixed {
            operation: "info",
            holds: vec![("adjacency index", 3_000_000)],
            files: FileBytes::mapped(1 << 30),
            before: None,
        };
        let smallest = everygraph_core::budget_for(3_000_000, 1, work.files);
        let roomy = container(1 << 30);
        for budget in [1, PROCESS_RESERVE, smallest - 1] {
            let asked = roomy.budget(Some(&given(budget))).unwrap();
            let refused = asked.admit(&work, path).unwrap_err();
            assert_eq!(refused.status(), failure::NO_MEMORY);
            let document = refused.document();
            assert_eq!(document["smallest_budget_bytes"], smallest, "{document}");
            assert_eq!(document["budget_bytes"], budget, "{document}");
        }
        let asked = roomy.budget(Some(&given(smallest))).unwrap();
        let ledger = asked.admit(&work, path).unwrap();
        assert_eq!(ledger.limit(), 3_000_000);
        let pages = everygraph_core::Memory::from(ledger).pages();
        assert_eq!(pages.name(), everygraph_io::PAGES.name());

        let full = container(17_000_000);
        let refused = full.budget(None).unwrap().admit(&work, path).unwrap_err();
        let document = refused.document();
        assert_eq!(document["budget_bytes"], 0, "{document}");
        assert_eq!(document["cause"]["free_bytes"], 17_000_000, "{document}");
    }
}
