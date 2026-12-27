// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of memory: a budget that cannot hold a step, the process or a
//! command, and a budget above the machine.

use everygraph_core::{FileBytes, SystemMemory, reserve};
use everygraph_engine::planner::rounded_down;
use everygraph_io::{PeakKind, ProcessPeak};
use serde_json::Value;

use super::engine::apart;
use super::{Call, MEMORY_VARIABLE, Message, Way};
use crate::render::Surface;
use crate::text::{command, counted, parse_size, rough_size, size, typed};

/// The note of a process that peaked at `peak`, as its system counts it, above its
/// `budget`, in which the run held `held` at most, as its ledger counts it: the rest are
/// pages of the graph file `file` that the system can drop
/// (`design/preview/friction.md`, F2). Said only when it is true: the pages of the file
/// that the process holds resident, `file_pages`, are no less than the rest, the peak
/// beyond what the run held. `None` when the peak is within the budget, is not of
/// resident pages, or the file's pages cannot be counted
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
fn for_a_step(bytes: u64) -> [u64; 2] {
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
    /// What the other graphs and calls of the process hold, of the process's budget
    /// (ADR 0031, "Promise 2").
    pub held_elsewhere: Option<(u64, u64)>,
    /// `checkpoint` when the run had started (P-22).
    pub when: Option<&'a str>,
    /// What the subject needs and why the default budget is 0, when the budget is the
    /// default and that is why it is too small ([`default_zero`]): it stands in place
    /// of the figures of `needs` and `budget`.
    pub default: Option<&'a str>,
}

/// Why the default budget is 0 on `threads` threads, on a system that states `memory`
/// (P-11, `SystemMemory::default_budget`), or `None` when it is not 0.
#[must_use]
pub fn default_zero(memory: &SystemMemory, threads: usize) -> Option<String> {
    (memory.default_budget(threads) == 0).then(|| {
        format!(
            "{} for the process's reserve on {}. The default budget is 0 B: the {} free \
             now is less than the process's reserve",
            size(reserve(threads, FileBytes::NONE, 0)),
            counted(threads as u64, "thread", "threads"),
            rough_size(memory.available()),
        )
    })
}

/// A step that the budget cannot hold (P-13 to P-15), on `surface`; `call` is the call
/// of its ways forward in Python.
///
/// A refused reservation does not give the smallest budget that would work: only that
/// it is more than what was spent before this step and this step's need. So the
/// document's `smallest_budget_bytes` is `null`, and the way forward says "at least".
#[must_use]
pub fn budget(surface: Surface, s: &Shortfall<'_>, call: &Call) -> Message {
    let bytes = at_least(s);
    let way = at_least_way(bytes, for_a_step(bytes), s.machine, call);
    refused_step(surface, s, way)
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

/// [`budget`], with its way forward.
fn refused_step(surface: Surface, s: &Shortfall<'_>, way: Way) -> Message {
    let held = held_elsewhere(s.held_elsewhere);
    let (headline, why) = match surface {
        Surface::Command => (
            "Not enough memory for this step.".to_owned(),
            {
                // At a default that says why it is too small, the reason stands in
                // the sentence, with the one figure P-11's rule uses (E11 of
                // `design/preview/explain.md`).
                let (needs, budget) = match s.default {
                    Some(why) => (format!("{} needs {why}.", s.subject), None),
                    None => (
                        format!("{} needs {} for {}.", s.subject, size(s.needs), s.step),
                        Some(format!(
                            "The budget is {}, and {} of it was left.",
                            size(s.budget),
                            size(s.available)
                        )),
                    ),
                };
                [Some(needs), budget, held]
            }
            .into_iter()
            .flatten()
            .collect(),
        ),
        Surface::Python => {
            let left = format!(
                "{} of the budget was left when it was asked for.",
                size(s.available)
            );
            (
                format!(
                    "{} needs {} for {}; the budget is {}.",
                    s.subject,
                    size(s.needs),
                    s.step,
                    size(s.budget)
                ),
                vec![
                    [Some(left), held]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" "),
                ],
            )
        }
    };
    let mut message = Message::new("InsufficientBudget", headline)
        .why(why)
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
/// bytes, which `call` takes in Python.
fn at_least_way(bytes: u64, budgets: [u64; 2], machine: Option<u64>, call: &Call) -> Way {
    match offered(budgets, machine) {
        Ok(budget) => {
            let python = call.with(&format!("memory=\"{budget}\""));
            Way::new(&format!("--memory {budget}"), &python, AT_LEAST).needs(bytes)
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

/// A run that needs more than its plan counted, on `surface`: a reservation past its
/// plan `s` that the ledger refused during the run (P-22, R1 of
/// `design/preview/refusals.md`). `s.step` names the operation. The run needs at least
/// what it held and asked for; `counted` is what its plan counted, when the plan has a
/// bound: then the graph's statistics are wrong, and `verify --deep` on `graph` checks
/// them. The least that works is not known, so `smallest_budget_bytes` is null; and where
/// the scratch is held in memory, what the run still writes there would ask for more, so
/// that the way forward is a disk (P-18).
#[must_use]
pub fn overrun(
    surface: Surface,
    s: &Shortfall<'_>,
    counted: Option<u64>,
    graph: Option<&str>,
    call: &Call,
) -> Message {
    let held = s.budget.saturating_sub(s.available).saturating_add(s.needs);
    // With no figure of a plan beside them, these two are all it says.
    let (least, budget) = match counted {
        Some(_) => (size(held), size(s.budget)),
        None => apart(held, s.budget),
    };
    let mut needs = format!("{} needs at least {least}", s.subject);
    let mut ways = vec![if s.scratch_in_memory {
        on_disk(&call.with("temp_dir=\"DIR\""))
    } else {
        let bytes = at_least(s);
        at_least_way(bytes, for_a_step(bytes), s.machine, call)
    }];
    if let Some(counted) = counted {
        needs.push_str(&format!(
            ", more than its plan counted ({}): the graph's statistics do not match its data",
            size(counted)
        ));
        if let Some(graph) = graph {
            let verify = command("verify", graph, &["--deep"]);
            ways.push(Way::new(
                &verify,
                &verify,
                "checks the statistics against the data",
            ));
        }
    }
    let (headline, why) = match surface {
        Surface::Command => (
            "Not enough memory to go on.".to_owned(),
            vec![format!("{needs}. The budget is {budget}.")],
        ),
        Surface::Python => (format!("{needs}; the budget is {budget}."), Vec::new()),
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

/// A budget larger than the machine's memory in all (P-16), given as `given`
/// (`--memory 80GB`, `memory='80GB'`, `EVERYGRAPH_MEMORY=80GB`): a usage error before
/// any plan. Its ways change the setting that gave the budget: the option, or the
/// variable on both surfaces (R3 of `design/preview/refusals.md`).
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
    .why(vec![format!(
        "{given} asks for {}; this machine has {} of memory in all.",
        size(bytes),
        rough_size(total)
    )])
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

/// What the other graphs and calls of the process hold of its budget, when they hold
/// anything (ADR 0031, "Promise 2").
pub(super) fn held_elsewhere(held: Option<(u64, u64)>) -> Option<String> {
    held.filter(|&(held, _)| held > 0).map(|(held, process)| {
        format!(
            "Other graphs and calls of this process hold {} of its budget of {}.",
            size(held),
            size(process)
        )
    })
}

/// The process's own reserve that its budget cannot hold (P-21), on `surface`: the
/// refusal of [`budget`] with `Everygraph` as its subject, whose budget Python sets
/// with [`MEMORY_VARIABLE`]. The reserve is exact, so the smallest budget of the
/// process is known: the reserve.
#[must_use]
pub fn process(surface: Surface, s: &Shortfall<'_>) -> Message {
    let smallest = s.budget.saturating_sub(s.available).saturating_add(s.needs);
    let budgets = for_the_process(smallest);
    let mut message = refused_step(
        surface,
        &Shortfall {
            subject: "Everygraph",
            ..*s
        },
        at_least_way(smallest, budgets, s.machine, &Call::default()),
    );
    for way in &mut message.ways {
        if let Some(typed) = way.command.strip_prefix("--memory ") {
            way.python = format!("{MEMORY_VARIABLE}={typed}");
        }
    }
    // What is left of the budget says nothing here: nothing was spent before. A default of
    // 0 says its reason in the sentence instead (E11 of `design/preview/explain.md`).
    if s.default.is_none() {
        let reserve = "It is what the process itself takes, whatever it does.".to_owned();
        match surface {
            Surface::Command => message.why.truncate(1),
            Surface::Python => message.why.clear(),
        }
        message.why.push(reserve);
    }
    message.key("smallest_budget_bytes", smallest)
}

/// The reserve of a command that does not plan (`info`, `export`, `verify`), which its
/// budget cannot hold (P-21): the process, the command's threads, and the page tables
/// and the page cache's index of its mapped file.
#[derive(Clone, Copy, Debug)]
pub struct Reserve<'a> {
    /// The reserve on the command's threads.
    pub needs: u64,
    /// The reserve on one thread.
    pub on_one: u64,
    /// The command's threads.
    pub threads: usize,
    /// The budget.
    pub budget: u64,
    /// The machine's memory in all, if known.
    pub machine: Option<u64>,
    /// Why the budget, the default, is 0 ([`default_zero`]).
    pub default: Option<&'a str>,
}

/// The refusal of a command whose budget does not hold its reserve, on the command line.
/// The command does not plan: the reserve is a lower bound, not the smallest budget that
/// works, so `smallest_budget_bytes` is null and the way says "at least". On one thread
/// the words are those of the process's own reserve ([`process`]). On more, the reserve
/// is said with its threads, and one thread is the first way forward where the machine
/// has its reserve: with its budget, or alone when the budget given holds it.
#[must_use]
pub fn below_reserve(r: &Reserve<'_>) -> Message {
    let shortfall = Shortfall {
        subject: "Everygraph",
        step: "the process itself",
        needs: r.needs,
        available: r.budget,
        budget: r.budget,
        machine: r.machine,
        scratch_in_memory: false,
        held_elsewhere: None,
        when: None,
        default: r.default,
    };
    let mut message = process(Surface::Command, &shortfall);
    if r.threads > 1 {
        let on = counted(r.threads as u64, "thread", "threads");
        message.why = vec![match r.default {
            Some(why) => format!("Everygraph needs {why}."),
            None => format!(
                "Everygraph needs {} for the process's reserve on {on}. The budget is {}.",
                size(r.needs),
                size(r.budget)
            ),
        }];
        let memory = |budget: &str, threads: &str, bytes: u64| {
            Way::new(&format!("--memory {budget}{threads}"), "", AT_LEAST).needs(bytes)
        };
        let [on_one, on_all] =
            [r.on_one, r.needs].map(|bytes| offered(for_the_process(bytes), r.machine));
        message.ways = match &on_one {
            Ok(_) if r.budget >= r.on_one => {
                let note = format!("the least it needs on 1 thread is {}", size(r.on_one));
                vec![Way::new("--threads 1", "", &note).needs(r.on_one)]
            }
            Ok(budget) => vec![memory(budget, " --threads 1", r.on_one)],
            Err(machine) => vec![Way::phrase(machine, "")],
        };
        if let (Ok(_), Ok(budget)) = (on_one, on_all) {
            message.ways.push(memory(&budget, "", r.needs));
        }
    }
    message.key("smallest_budget_bytes", Value::Null)
}
