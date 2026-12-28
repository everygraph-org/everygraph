// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The warnings (`docs/ux-contract.md` § 6.2) of a plan and of the counts of its run: what a
//! run will not do as its user expects, while it goes on.

use std::sync::{Mutex, PoisonError};

use everygraph_engine::planner::Plan;
use serde_json::{Value, json};

use super::Way;
use super::disk::will_not_keep;
use super::engine::{at_most_in_any, figure, is_counted};
use crate::render::base_name;
use crate::text::{count, rough_size, size, size_up, typed};

/// A warning, as both surfaces give it (M-8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Warning {
    /// Its code in the `warning` event (§ 4.6); empty for one that no event carries.
    pub code: &'static str,
    /// What, in one sentence.
    pub message: String,
    /// Its consequence, or why; empty where the message says it.
    pub why: String,
    /// What stands over its ways, `Ways forward` when it is empty.
    pub heading: &'static str,
    /// What avoids it.
    pub ways: Vec<Way>,
    /// What happens now; empty where the message says it.
    pub continuing: String,
}

impl Warning {
    /// The keys of its `warning` event.
    #[must_use]
    pub fn document(&self) -> Value {
        let said = |text: &str| Some(text.to_owned()).filter(|t| !t.is_empty());
        json!({
            "code": self.code,
            "message": self.message,
            "why": said(&self.why),
            "ways_forward": self.ways.iter().map(Way::document).collect::<Vec<_>>(),
            "continuing": said(&self.continuing),
        })
    }
}

/// What happens after a warning that stops nothing.
const GOES_ON: &str = "The run goes on. Ctrl-C stops it safely.";

/// What the plan document `doc`, with its words, warns of before its work (P-5, M-9): a
/// result that is not kept, a file that is read again.
#[must_use]
pub fn of_plan(doc: &Value) -> Vec<Warning> {
    let unkept = will_not_keep(doc).map(|message| Warning {
        code: "read-only",
        message,
        ..Warning::default()
    });
    unkept.into_iter().chain(reads_again(doc)).collect()
}

/// What a run says at its counts (P-22). That it may still need more than its budget, and that
/// it reads its file again, it says once: a run that begins again counts again what it counted.
#[derive(Debug)]
pub struct AtCounts {
    /// The codes of what it said.
    said: Mutex<Vec<&'static str>>,
}

impl AtCounts {
    /// Of the run of `plan`, whose own warnings ([`of_plan`]) were said before.
    #[must_use]
    pub fn of(plan: &Plan) -> Self {
        let before = plan.read_again().map(|_| "read-again");
        Self {
            said: Mutex::new(Vec::from_iter(before)),
        }
    }

    /// What it says at a count that it does not end at, where it follows the plan `now` in
    /// place of `was`: that it begins again, that it may still need more than its budget, that
    /// it reads its file again from here on.
    #[must_use]
    pub fn say(&self, was: &Plan, now: &Plan) -> Vec<Warning> {
        let doc = crate::document::plan(now);
        let begun = now.begins_again().then(|| begins_again(was, now));
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let new = (open(now, &doc).into_iter().chain(reads_again(&doc)))
            .filter(|w| !said.contains(&w.code))
            .collect::<Vec<_>>();
        said.extend(new.iter().map(|w| w.code));
        begun.into_iter().chain(new).collect()
    }
}

/// The run begins again on the plan `now`: what it counted does not fit its budget as it ran,
/// by the plan `was`.
fn begins_again(was: &Plan, now: &Plan) -> Warning {
    let (before, after) = (was.threads(), now.threads());
    let name = now.call().name();
    let message = if after < before {
        let threads = super::engine::threads(after.get() as u64);
        format!(
            "{name} begins again on {threads}: what it counted does not fit its budget on \
             {before}."
        )
    } else {
        format!("{name} begins again in less memory: what it counted does not fit its budget.")
    };
    Warning {
        code: "begins-again",
        message,
        ..Warning::default()
    }
}

/// The run of the plan `now`, of the document `doc`, may still be refused at a count: its
/// budget holds less than what is enough on any threads.
fn open(now: &Plan, doc: &Value) -> Option<Warning> {
    if !now.may_be_refused() {
        return None;
    }
    let most = now.enough_bytes();
    let beyond = doc["machine"]["memory_bytes"]
        .as_u64()
        .is_some_and(|machine| most > machine);
    let budget = size(now.budget());
    let budget = if beyond {
        format!(
            "The budget is {budget}, and {} are more than this machine has.",
            size(most)
        )
    } else {
        format!("The budget is {budget}.")
    };
    let (needs, note) = if now.call().deterministic() {
        let checkpoint = doc.get("checkpoint")?;
        let left = checkpoint["then"].as_str()?;
        let needs = format!(
            "It needs at least {}, now {}, and at most {}, by the size of {left}",
            size(now.counting_bytes()),
            is_counted(checkpoint),
            size(most)
        );
        (needs, format!("enough, whatever the size of {left}"))
    } else {
        (at_most_in_any(most), "enough for sure".to_owned())
    };
    let enough = typed(most);
    let way = Way::new(
        &format!("--memory {enough}"),
        &format!("memory=\"{enough}\""),
        &note,
    );
    Some(Warning {
        code: "memory-open",
        message: format!(
            "{} may need more than its budget, late in the run.",
            now.call().name()
        ),
        why: format!("{needs}. {budget}"),
        heading: "To be sure",
        ways: if beyond { Vec::new() } else { vec![way] },
        continuing: GOES_ON.to_owned(),
    })
}

/// How often the run of `again` (`regime.read_again`) reads the edges, when that is known:
/// whether exactly so often, or at the most, and the bytes that it reads so.
fn passes(again: &Value) -> Option<(bool, u64, u64)> {
    let passes = again["passes"].as_object()?;
    let of = |key: &str| passes.get(key).map_or(0, figure);
    Some((of("low") == of("high"), of("high"), of("bytes")))
}

/// `file does not fit in memory beside this run: it is read many times`, or as often as is
/// known.
fn is_read(doc: &Value, again: &Value) -> String {
    let often = match passes(again) {
        Some((true, n, _)) => format!("{} times", count(n)),
        Some((false, n, _)) => format!("up to {} times", count(n)),
        None => "many times".to_owned(),
    };
    format!(
        "{} does not fit in memory beside this run: it is read {often}",
        base_name(doc["graph"]["path"].as_str().unwrap_or("the graph"))
    )
}

/// The one line of a plan whose run reads its file again (`regime.read_again.reason`);
/// `None` for one that reads it once, or in passes by its plan.
pub(crate) fn read_again(doc: &Value) -> Option<String> {
    let again = doc["regime"].get("read_again")?;
    let missing = size_up(figure(&again["missing_bytes"]));
    let read = passes(again).map_or_else(String::new, |(exact, _, read)| {
        let most = if exact { "" } else { " at most" };
        format!(", {}{most}", rough_size(read))
    });
    Some(format!(
        "{}{read}; with {missing} more free, once",
        is_read(doc, again)
    ))
}

/// The warning of the same.
fn reads_again(doc: &Value) -> Option<Warning> {
    let again = doc["regime"].get("read_again")?;
    let bytes = |key: &str| figure(&again[key]);
    let read = passes(again).map_or_else(String::new, |(exact, n, read)| {
        let most = if exact { "" } else { "up to " };
        format!(": {most}{} passes read {}", count(n), rough_size(read))
    });
    let free = match bytes("free_bytes") {
        0 => "nothing is".to_owned(),
        free => format!("{} are", size(free)),
    };
    Some(Warning {
        code: "read-again",
        message: format!("{}.", is_read(doc, again)),
        why: format!(
            "The run holds {}, the edges take {}, and {free} free for them{read}.",
            size(bytes("holds_bytes")),
            size(bytes("edges_bytes")),
        ),
        heading: "Faster",
        ways: vec![Way::phrase(
            &format!(
                "with {} more free on the machine, or in the container's limit",
                size_up(bytes("missing_bytes"))
            ),
            "",
        )],
        continuing: GOES_ON.to_owned(),
    })
}
