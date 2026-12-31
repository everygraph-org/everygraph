// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of memory: a budget that cannot hold a step, the process or a
//! command, and a budget above the machine.

use everygraph_core::{FileBytes, reserve};
use everygraph_engine::planner::rounded_down;
use everygraph_io::{PeakKind, ProcessPeak};
use serde_json::Value;

use super::engine::{apart, more_than_machine};
use super::input::report;
use super::{Call, MEMORY_VARIABLE, Message, Way};
use crate::render::Surface;
use crate::text::{command, parse_size, rough_size, size, typed};

/// The note of a process that peaked at `peak`, as its system counts it, above its
/// `budget`, in which the run held `held` at most, as its ledger counts it: the rest are
/// pages of the graph file `file` that the system can drop. Said only when it is true:
/// the pages of the file that the process holds resident, `file_pages`, are no less than
/// the rest, the peak beyond what the run held. `None` when the peak is within the
/// budget, is not of resident pages, or the file's pages cannot be counted
/// ([`crate::GraphFile::resident`], read only past the budget).
#[must_use]
pub fn memory_note(
    peak: ProcessPeak,
    file_pages: impl FnOnce() -> Option<u64>,
    (held, budget): (u64, u64),
    file: &str,
) -> Option<String> {
    if peak.kind != PeakKind::Resident || peak.bytes <= budget {
        return None;
    }
    (peak.bytes.saturating_sub(file_pages()?) <= held).then(|| {
        format!(
            "the process peaked at {} resident: the run held {}, within its {} budget; the \
             rest are pages of {file} that the system can drop",
            size(peak.bytes),
            size(held),
            size(budget)
        )
    })
}

/// The least budget a way forward offers when it is not a smallest that the planner
/// counted: what a refused reservation, or the machine, says is only a bound.
const LEAST_OFFERED: u64 = 100_000_000;

/// The note of a budget that is only a bound.
const AT_LEAST: &str = "at least this; the whole run may need more";

/// What opens a small graph beside the process, which its reserve does not count.
const OPENING: u64 = 1 << 20;

/// The least budget for a step that needs `bytes`, and the least where the machine does not
/// have that one: the reserve of the process and one thread (P-21), which every budget that
/// works holds.
pub(super) fn for_a_step(bytes: u64) -> [u64; 2] {
    [LEAST_OFFERED, reserve(1, FileBytes::NONE, 0)].map(|floor| bytes.max(floor))
}

/// [`for_a_step`] of a reserve of `bytes`, which is exact: with room to open a small graph.
fn for_the_process(bytes: u64) -> [u64; 2] {
    let least = bytes.max(reserve(1, FileBytes::NONE, 0));
    [least.saturating_add(OPENING), least]
}

/// The first of `budgets` that a machine of `machine` bytes of memory in all has, as a way
/// forward types it (`100MB`): one above the machine is a usage error (P-16), so it is never
/// offered. On a machine that has neither, the error is the phrase that names the machine
/// the first one needs.
fn offered(budgets: [u64; 2], machine: Option<u64>) -> Result<String, String> {
    let size_of = |budget: &str| parse_size(budget).unwrap_or(budgets[0]);
    let [least, small] = budgets.map(typed);
    let machine_bytes = rough_size(size_of(&least));
    [least, small]
        .into_iter()
        .find(|budget| machine.is_none_or(|m| size_of(budget) <= m))
        .ok_or_else(|| format!("a machine with at least {machine_bytes} of memory"))
}

/// A step that the budget could not hold: a reservation the ledger refused.
#[derive(Clone, Copy, Debug)]
pub struct Shortfall<'a> {
    /// What asked, as the surface names it: `The build`, `pagerank`, `pagerank()`.
    pub subject: &'a str,
    /// What the step holds.
    pub step: &'a str,
    /// Bytes the step needs.
    pub needs: u64,
    /// Bytes of the budget left when it asked.
    pub available: u64,
    /// The budget.
    pub budget: u64,
    /// The machine's memory in all, if known.
    pub machine: Option<u64>,
    /// The scratch of a run is held in memory, so it counts against the budget (P-18).
    pub scratch_in_memory: bool,
    /// `checkpoint` when the run had started (P-22).
    pub when: Option<&'a str>,
}

/// A step in Python that the budget cannot hold (P-13 to P-15); `call` is the call of its ways
/// forward.
///
/// A refused reservation does not give the smallest budget that would work: only that
/// it is more than what was spent before this step and this step's need. So the
/// document's `smallest_budget_bytes` is `null`, and the way forward says "at least".
#[must_use]
pub fn budget(s: &Shortfall<'_>, call: &Call) -> Message {
    let bytes = at_least(s);
    let left = format!(
        "{} of the budget was left when it was asked for.",
        size(s.available)
    );
    let way = budget_way(bytes, for_a_step(bytes), s.machine, (call, AT_LEAST));
    refused_step(s, way).why(vec![left])
}

/// The least budget that holds the step refused in `s`: what was spent before it, its
/// need, and the page tables of the larger ledger, which the reserve counts
/// (`everygraph_core::reserve`). At most a byte above the least, so that the step it
/// names is never refused again.
fn at_least(s: &Shortfall<'_>) -> u64 {
    let more = s.needs.saturating_sub(s.available);
    let tables = reserve(0, FileBytes::NONE, more) - reserve(0, FileBytes::NONE, 0);
    s.budget.saturating_add(more).saturating_add(tables)
}

/// The refusal of the step `s`, with its way forward.
fn refused_step(s: &Shortfall<'_>, way: Way) -> Message {
    let headline = format!(
        "{} needs {} for {}; the budget is {}.",
        s.subject,
        size(s.needs),
        s.step,
        size(s.budget)
    );
    let mut message = Message::new("InsufficientBudget", headline)
        .ways(vec![way])
        .key("step", s.step)
        .key("needs_bytes", s.needs)
        .key("budget_bytes", s.budget)
        .key("smallest_budget_bytes", Value::Null);
    if let Some(when) = s.when {
        message = message.key("when", when);
    }
    message
}

/// The way of a budget of at least `bytes`, one of `budgets` on a machine of `machine`
/// bytes, which `call` takes in Python, with its note.
pub(super) fn budget_way(
    bytes: u64,
    budgets: [u64; 2],
    machine: Option<u64>,
    (call, note): (&Call, &str),
) -> Way {
    match offered(budgets, machine) {
        Ok(budget) => {
            let python = call.with(&format!("memory=\"{budget}\""));
            Way::new(&format!("--memory {budget}"), &python, note).needs(bytes)
        }
        Err(machine) => Way::phrase(&machine, ""),
    }
}

/// The way of scratch held in memory (P-18): a directory on a disk, which the call `python`
/// gives.
pub(super) fn on_disk(python: &str) -> Way {
    let note = "scratch on a disk, not in memory";
    Way::new("--temp-dir DIR", python, note)
}

/// What the plan of a run counted, which held more.
#[derive(Clone, Copy, Debug)]
pub struct Counted {
    /// The bytes.
    pub bytes: u64,
    /// Whether the statistics of the graph's file are wrong, by which it counted
    /// (`everygraph_engine::run::RunError::BeyondPlan`).
    pub by_wrong_statistics: bool,
}

/// A run that needs more than its plan counted, on `surface`: a reservation past its
/// plan `s` that the ledger refused during the run (P-22). `s.step` names the operation.
/// The run needs at least what it held and asked for; `counted` is what its plan counted,
/// when the plan has a bound: then the graph's statistics are wrong, and `verify --deep`
/// on `graph` checks them, or the plan is, which is ours to repair. The least that works is
/// not known, so `smallest_budget_bytes` is null; and where the scratch is held in memory,
/// what the run still writes there would ask for more, so that the way forward is a disk
/// (P-18).
#[must_use]
pub fn overrun(
    surface: Surface,
    s: &Shortfall<'_>,
    counted: Option<Counted>,
    graph: Option<&str>,
    call: &Call,
) -> Message {
    let held = s.budget.saturating_sub(s.available).saturating_add(s.needs);
    // With no figure of a plan beside them, these two are all it says.
    let (least, budget) = match counted {
        Some(_) => (size(held), size(s.budget)),
        None => apart(held, s.budget),
    };
    let mut needs = match s.scratch_in_memory {
        true => format!(
            "{} keeps its scratch in memory, and at this point it needs at least {least}",
            s.subject
        ),
        false => format!("{} needs at least {least}", s.subject),
    };
    let mut ways = vec![if s.scratch_in_memory {
        on_disk(&call.with("temp_dir=\"DIR\""))
    } else {
        let bytes = at_least(s);
        budget_way(bytes, for_a_step(bytes), s.machine, (call, AT_LEAST))
    }];
    if let Some(counted) = counted {
        needs.push_str(&format!(
            ", more than its plan counted ({})",
            size(counted.bytes)
        ));
        if !counted.by_wrong_statistics {
            ways.push(report());
        } else {
            needs.push_str(": the graph's statistics do not match its data");
        }
        if let Some(graph) = graph.filter(|_| counted.by_wrong_statistics) {
            let verify = command("verify", graph, &["--deep"]);
            ways.push(Way::new(
                &verify,
                &verify,
                "checks the statistics against the data",
            ));
        }
    }
    // What the read still writes there, no sample bounds.
    let unknown = s
        .scratch_in_memory
        .then_some("What the rest of the input adds is not known.");
    let (headline, why) = match surface {
        Surface::Command => {
            let budget = format!("The budget is {budget}.");
            let why = [Some(&*format!("{needs}.")), unknown, Some(&budget)];
            let why = why.into_iter().flatten().collect::<Vec<_>>().join(" ");
            ("Not enough memory to go on.".to_owned(), vec![why])
        }
        Surface::Python => (
            format!("{needs}; the budget is {budget}."),
            unknown.map(str::to_owned).into_iter().collect(),
        ),
    };
    Message::new("InsufficientBudget", headline)
        .why(why)
        .ways(ways)
        .key("step", s.step)
        .key("needs_bytes", held)
        .key("budget_bytes", s.budget)
        .key("smallest_budget_bytes", Value::Null)
        .key("when", "checkpoint")
}

/// Memory that the system did not give a run within its budget (P-22), on `surface`: `bytes`
/// that `subject`, the operation `step`, asked for, for `purpose`. What it would give is not
/// known, so the way names no budget.
#[must_use]
pub fn not_given(
    surface: Surface,
    (subject, step): (&str, &str),
    (purpose, bytes): (&str, u64),
    budget: u64,
) -> Message {
    let what = format!(
        "{subject} asked for {} for {purpose}, within its budget of {}, and the system did not \
         give it.",
        size(bytes),
        size(budget)
    );
    let (headline, why) = match surface {
        Surface::Command => ("Not enough memory to go on.".to_owned(), vec![what]),
        Surface::Python => (what, Vec::new()),
    };
    let way = "free some memory, or give a smaller budget";
    Message::new("InsufficientBudget", headline)
        .why(why)
        .ways(vec![Way::phrase(way, "")])
        .key("step", step)
        .key("needs_bytes", bytes)
        .key("budget_bytes", budget)
        .key("smallest_budget_bytes", Value::Null)
        .key("when", "checkpoint")
}

/// A budget larger than the machine's memory in all (P-16), given as `given`
/// (`--memory 80GB`, `memory='80GB'`, `EVERYGRAPH_MEMORY=80GB`): a usage error before
/// any plan. Its ways change the setting that gave the budget: the option, or the
/// variable on both surfaces.
#[must_use]
pub fn budget_above_machine(
    given: &str,
    bytes: u64,
    total: u64,
    free: u64,
    default: u64,
) -> Message {
    let variable = given
        .strip_prefix(MEMORY_VARIABLE)
        .is_some_and(|rest| rest.starts_with('='));
    let default = format!("the default: {} now", size(default));
    let leave_out = if variable {
        let words = format!("leave out {MEMORY_VARIABLE}");
        Way::new(&words, &words, &default)
    } else {
        Way::new("leave out --memory", "leave out memory=", &default)
    };
    Message::new(
        "UsageError",
        "The memory budget is more than this machine has.",
    )
    .why(vec![more_than_machine(given, bytes, total)])
    .ways(vec![free_now(free, total, variable), leave_out])
}

/// The way of P-16 that types what is free now, on a machine of `total` bytes with
/// `free` of them free, as the option or, when the budget came from it, as the
/// `variable`: `free` rounded down, so that it is never more than is free. With less
/// free than the reserve of the process and one thread (P-21), which every budget that
/// works holds, the way is the least budget offered ([`for_the_process`]), and says that it
/// is a lower bound.
fn free_now(free: u64, total: u64, variable: bool) -> Way {
    let memory = |budget: &str, note: &str| {
        if variable {
            let set = format!("{MEMORY_VARIABLE}={budget}");
            return Way::new(&set, &set, note);
        }
        let python = format!("memory=\"{budget}\"");
        Way::new(&format!("--memory {budget}"), &python, note)
    };
    let within = rounded_down(free);
    if within >= reserve(1, FileBytes::NONE, 0) {
        return memory(&typed(within), "what is free now");
    }
    match offered(for_the_process(0), Some(total)) {
        Ok(budget) => memory(&budget, AT_LEAST),
        Err(machine) => Way::phrase(&machine, ""),
    }
}

/// The process's own reserve that the budget of a Python process cannot hold (P-21): the
/// refusal of [`budget`] with `Everygraph` as its subject, whose budget [`MEMORY_VARIABLE`]
/// sets. The reserve is exact, so the smallest budget of the process is known: the reserve.
#[must_use]
pub fn process(s: &Shortfall<'_>) -> Message {
    let smallest = s.budget.saturating_sub(s.available).saturating_add(s.needs);
    let budgets = for_the_process(smallest);
    let everygraph = Shortfall {
        subject: "Everygraph",
        ..*s
    };
    let way = budget_way(smallest, budgets, s.machine, (&Call::default(), AT_LEAST));
    let mut message = refused_step(&everygraph, way);
    for way in &mut message.ways {
        if let Some(typed) = way.command.strip_prefix("--memory ") {
            way.python = format!("{MEMORY_VARIABLE}={typed}");
        }
    }
    let reserve = "It is what the process itself takes, whatever it does.";
    let message = message.why(vec![reserve.to_owned()]);
    message.key("smallest_budget_bytes", smallest)
}
