// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the machine has (`docs/ux-contract.md` P-2), the memory budget an operation
//! gets from it (P-11, P-16), and the accountant that holds the operation to it.

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, FileBytes, Memory, MemoryProbe, SystemMemory};
use everygraph_host::budget;
use everygraph_host::message::{self, Reserve, default_zero};
use everygraph_io::SystemMemoryProbe;
use serde_json::Value;

use crate::args::{Common, Given};
use crate::failure::{self, Failure};

/// The accountant of an operation under a budget of `bytes` on `threads` threads that
/// holds `files` through the system: the budget less the reserve (`docs/ux-contract.md`
/// P-21), so that the process stays within the budget, not only the ledger.
fn memory(bytes: u64, threads: NonZeroUsize, files: FileBytes) -> Memory {
    let ledger = everygraph_core::ledger_within(bytes, threads.get(), files);
    Memory::from(Arc::new(
        Budget::new(ledger).with_pages(everygraph_io::PAGES),
    ))
}

/// What a step of a command may not pass: its budget, and the machine's memory in all,
/// if known. A refusal names the first, and offers no budget above the second (P-16).
pub(crate) type Limits = (u64, Option<u64>);

/// Bytes of the file at `path`, as a map of it would hold; 0 when it cannot be read.
pub(crate) fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

/// What the machine has.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Machine {
    pub(crate) cores: usize,
    pub(crate) memory: Option<SystemMemory>,
}

impl Machine {
    pub(crate) fn probe() -> Self {
        Self {
            cores: everygraph_io::physical_cores().get(),
            memory: SystemMemoryProbe::new().probe().ok(),
        }
    }

    /// The memory in all, if known.
    pub(crate) fn total(&self) -> Option<u64> {
        self.memory.map(|m| m.total())
    }

    /// The budget of `common`: `--memory` or `EVERYGRAPH_MEMORY`, else the default on
    /// `threads`, the threads the command runs on (P-11,
    /// `SystemMemory::default_budget`), or no limit where the system reports no memory
    /// figure: these commands do not plan, so there is no smallest budget to take.
    ///
    /// # Errors
    ///
    /// A budget above the machine's memory in all is a usage error (P-16).
    pub(crate) fn budget(&self, common: &Common, threads: NonZeroUsize) -> Result<u64, Failure> {
        let threads = threads.get();
        let given = within(common.memory.as_ref(), self.memory.as_ref(), threads)?;
        Ok(
            budget::given_or_default(given, self.memory.as_ref(), threads)
                .unwrap_or(budget::NO_LIMIT),
        )
    }

    /// The budget of `common` and the accountant of a command under it on `threads`
    /// threads, with the file at `path` mapped ([`memory`]).
    ///
    /// # Errors
    ///
    /// As [`Machine::budget`]. A budget below the reserve of the command leaves its
    /// ledger nothing: it is refused first with that reserve, a lower bound, as `run`
    /// refuses a budget below the process's part (`message::below_reserve`; E11 of
    /// `design/preview/explain.md`).
    pub(crate) fn accountant(
        &self,
        common: &Common,
        threads: NonZeroUsize,
        path: &Path,
    ) -> Result<(u64, Memory), Failure> {
        let budget = self.budget(common, threads)?;
        let file = FileBytes::mapped(file_bytes(path));
        let reserve = |threads| everygraph_core::reserve(threads, file, 0);
        let needs = reserve(threads.get());
        if budget < needs {
            let default = (common.memory.is_none())
                .then_some(self.memory)
                .flatten()
                .and_then(|m| default_zero(&m, threads.get()));
            let refused = message::below_reserve(&Reserve {
                needs,
                on_one: reserve(1),
                threads: threads.get(),
                budget,
                machine: self.total(),
                default: default.as_deref(),
            });
            return Err(Failure::of(refused, failure::NO_MEMORY).on_existing_file());
        }
        Ok((budget, memory(budget, threads, file)))
    }

    /// The threads of `common`: `--threads`, or one per physical core (A5 of
    /// `design/preview/choices.md`).
    pub(crate) fn threads(&self, common: &Common) -> NonZeroUsize {
        common
            .threads
            .unwrap_or(NonZeroUsize::new(self.cores).unwrap_or(NonZeroUsize::MIN))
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
    use std::num::NonZeroUsize;

    use everygraph_core::SystemMemory;

    use super::{FileBytes, Machine, Reserve, message};
    use crate::args::Common;

    #[test]
    fn the_default_threads_are_the_physical_cores() {
        let machine = Machine {
            cores: 4,
            memory: None,
        };
        assert_eq!(machine.threads(&Common::default()).get(), 4);
        let given = Common {
            threads: NonZeroUsize::new(3),
            ..Common::default()
        };
        assert_eq!(machine.threads(&given).get(), 3);
    }

    /// `--memory` or a variable of `bytes`, as given.
    fn given(bytes: u64) -> Common {
        Common {
            memory: Some(crate::args::Given {
                bytes,
                text: "x".to_owned(),
                origin: everygraph_engine::planner::Origin::Argument,
            }),
            ..Common::default()
        }
    }

    /// P-11 and P-16 on stubbed figures: the default follows them on the command's
    /// threads, `--memory` is taken as given, and one above the machine is the host's
    /// usage error, with the default on the command's threads among its ways.
    #[test]
    fn the_default_budget_follows_the_figures_of_the_system() {
        let memory = SystemMemory::new(64 << 30, 20 << 30, None, None);
        let machine = Machine {
            cores: 4,
            memory: Some(memory),
        };
        let (four, one) = (NonZeroUsize::new(4).unwrap(), NonZeroUsize::MIN);
        let default = machine.budget(&Common::default(), four).unwrap();
        assert_eq!(default, memory.default_budget(4));
        assert_eq!(
            default,
            (20 << 30) - everygraph_core::reserve(4, FileBytes::NONE, 0)
        );
        let on_one = machine.budget(&Common::default(), one).unwrap();
        assert_eq!(on_one, memory.default_budget(1));
        assert_eq!(machine.budget(&given(30 << 30), four).unwrap(), 30 << 30);
        let above = given(65 << 30);
        let refused = machine.budget(&above, four).unwrap_err();
        assert_eq!(refused.status(), crate::failure::USAGE);
        let typed = above.memory.unwrap().typed();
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
        let budget = |bytes| container(limit).budget(&given(bytes), NonZeroUsize::MIN);
        for (asked, taken) in [
            (limit - 1, limit - 1),
            (limit, limit),
            (limit + 1, limit),
            (limit + page - 1, limit),
        ] {
            assert_eq!(budget(asked).ok(), Some(taken), "{asked}");
        }
        let refused = budget(limit + page).unwrap_err();
        assert_eq!(refused.status(), crate::failure::USAGE);
    }

    /// Where the system reports no memory figure, `info`, `export` and `verify` take no
    /// limit at their default: they do not plan, so there is no smallest budget to take.
    /// A budget given is taken as given.
    #[test]
    fn with_no_memory_figure_the_default_is_no_limit() {
        let machine = Machine {
            cores: 4,
            memory: None,
        };
        let four = NonZeroUsize::new(4).unwrap();
        assert_eq!(
            machine.budget(&Common::default(), four).unwrap(),
            everygraph_host::budget::NO_LIMIT
        );
        assert_eq!(machine.budget(&given(1 << 30), four).unwrap(), 1 << 30);
    }

    /// A machine of 16 cores, in a control group of `limit` bytes with all of it free.
    fn container(limit: u64) -> Machine {
        Machine {
            cores: 16,
            memory: Some(SystemMemory::new(
                64 << 30,
                60 << 30,
                Some(limit),
                Some(limit),
            )),
        }
    }

    /// A command whose budget does not hold its reserve on its threads is refused with
    /// the host's words for that reserve (`message::below_reserve`, whose words the host
    /// tests) and the exit status of memory. The command gives them its reserve on its
    /// threads and on one, its budget, the machine, and why a default is 0 only where
    /// the budget is the default, not where one is given. A command on one thread takes
    /// its default on one thread, not on the machine's cores: in a container of 45 MiB it
    /// has 28 MB, where the default on 16 threads is 0.
    #[test]
    fn a_budget_below_the_reserve_is_refused_with_the_figures_of_the_command() {
        let mib = 1_u64 << 20;
        let file = std::path::Path::new("no such file");
        let one = everygraph_core::reserve(1, FileBytes::NONE, 0);
        let roomy = container(45 * mib);
        assert_eq!(roomy.memory.unwrap().default_budget(16), 0);
        let budgeted = roomy.accountant(&Common::default(), NonZeroUsize::MIN, file);
        assert_eq!(
            budgeted.map(|(budget, _)| budget).ok(),
            Some(45 * mib - one)
        );
        let cases = [
            (1, 16, None),
            (1, 45, Some(17_000_000)),
            (16, 60, None),
            (16, 30, None),
            (16, 30, Some(20_000_000)),
            (16, 200, Some(30_000_000)),
            (16, 17, None),
        ];
        for (threads, limit, budget) in cases {
            let machine = container(limit * mib);
            let memory = machine.memory.unwrap();
            let common = budget.map_or_else(Common::default, given);
            let on = NonZeroUsize::new(threads).unwrap();
            let refused = machine.accountant(&common, on, file).err().unwrap();
            assert_eq!(refused.status(), crate::failure::NO_MEMORY);
            let default = budget
                .is_none()
                .then(|| message::default_zero(&memory, threads))
                .flatten();
            let expected = message::below_reserve(&Reserve {
                needs: everygraph_core::reserve(threads, FileBytes::NONE, 0),
                on_one: one,
                threads,
                budget: budget.unwrap_or_else(|| memory.default_budget(threads)),
                machine: Some(memory.total()),
                default: default.as_deref(),
            });
            assert_eq!(
                refused.document(),
                expected.document(),
                "{threads} threads in {limit} MiB"
            );
        }
    }

    #[test]
    fn the_accountant_of_the_command_allocates_from_its_own_pages() {
        let pages = super::memory(1 << 30, NonZeroUsize::MIN, FileBytes::NONE).pages();
        assert_eq!(pages.name(), everygraph_io::PAGES.name());
        assert!(std::ptr::addr_eq(
            pages.allocator(),
            everygraph_io::PAGES.allocator()
        ));
    }
}
