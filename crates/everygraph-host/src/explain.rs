// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text of `explain` and `--dry-run` (`docs/ux-contract.md` § 3.4), drawn from the
//! plan document (§ 3.6) alone: the headline, the `fits` and `plan` lines, the step
//! table, the stages block, the `why`, `reads` and `threads` lines, what a run measured,
//! and a refusal's ways forward.

use std::fmt::Write as _;

use serde_json::Value;

use crate::render::Surface;
use crate::text::{
    self, WIDTH, count, duration, figure, printable, size, way_note, wrap, wrap_clauses,
};

/// The columns of the stages block: a holder's count starts at the first, every figure
/// ends at the second.
const COUNT_AT: usize = 33;
const FIGURE_END: usize = 70;

/// Where the value of a labelled line starts, and its next lines.
const VALUE_AT: usize = 11;

/// The text of `explain` for the plan document `doc` on `surface`, without a final line
/// break. With `unicode` false, the figures of the stages use `<=` and `...`, aligned as
/// they are, for a stream whose writer turns the other symbols (§ 2.3). `given_in` names
/// where a budget of the origin `graph` was given (`eg.open`, `eg.read`). On the command
/// line a refused plan has no ways forward: the refusal that follows it gives them.
#[must_use]
pub fn explain(doc: &Value, surface: Surface, unicode: bool, given_in: Option<&str>) -> String {
    let plan = Doc {
        doc,
        surface,
        unicode,
        given_in,
    };
    let mut out = String::new();
    plan.write(&mut out);
    out
}

/// A plan document as `explain` reads it.
struct Doc<'a> {
    doc: &'a Value,
    surface: Surface,
    unicode: bool,
    given_in: Option<&'a str>,
}

/// The line `label` (`plan`, `why`, …, or empty for a line that goes on under the value)
/// with `value`, broken at a clause and gone on under the value.
fn labelled(out: &mut String, label: &str, value: &str) {
    let first = format!("  {label:<width$}", width = VALUE_AT - 2);
    let _ = writeln!(out, "{}", wrap_clauses(&first, VALUE_AT, value, WIDTH));
}

/// A holder of the document's `holders`.
struct Holder<'a> {
    name: &'a str,
    least: u64,
    most: Option<u64>,
    elastic: bool,
    counted: bool,
    each: Option<(u64, u64)>,
}

impl<'a> Holder<'a> {
    fn of(h: &'a Value) -> Self {
        Self {
            name: h["name"].as_str().unwrap_or_default(),
            least: bytes(&h["least_bytes"]),
            most: h["most_bytes"].as_u64(),
            elastic: h["elastic"].as_bool() == Some(true),
            counted: h["counted"].as_bool() == Some(true),
            each: h["count"].as_u64().zip(h["each_bytes"].as_u64()),
        }
    }

    /// The bytes a plan counts for it: its most, or its least when it works in less or
    /// has no bound.
    fn planned(&self) -> u64 {
        match self.most {
            Some(most) if !self.elastic => most,
            _ => self.least,
        }
    }
}

fn bytes(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// A parameter's value as the call gave it.
fn parameter(v: &Value) -> String {
    match (v.as_u64(), v.as_f64(), v.as_str()) {
        (Some(n), _, _) => n.to_string(),
        (None, Some(x), _) => x.to_string(),
        (None, None, Some(s)) => s.to_owned(),
        _ => v.to_string(),
    }
}

/// The advice of a phase, in words.
fn advice(name: &str) -> &'static str {
    match name {
        "sequential" => "read in order",
        "random" => "random, no read-ahead",
        "will_need" => "read-ahead asked",
        _ => "default read-ahead",
    }
}

/// A parameter as the headline shows it, for its value as a plan's document or the record
/// of a result has it: its name with its value, its name alone when it is set to true
/// (`strong`), or the column that weighs the pairs ([`weighted_by`]).
#[must_use]
pub fn shown_parameter(name: &str, v: &Value) -> String {
    if v.as_str() == Some("true") || v.as_bool() == Some(true) {
        return printable(name);
    }
    match weight_column(name, v) {
        Some(column) => weighted_by(column),
        None => printable(&format!("{name} {}", parameter(v))),
    }
}

/// The words that say which column of the edges a result is weighted by.
#[must_use]
pub fn weighted_by(column: &str) -> String {
    format!("weighted by {}", printable(column))
}

/// The column that the parameter `name` takes, when it is a weight of one.
fn weight_column<'v>(name: &str, v: &'v Value) -> Option<&'v str> {
    let column = || v.as_str()?.strip_prefix("column ");
    (name == "weight").then(column)?
}

/// The count behind a holder's figure, when it is one count times a size: `16 × 4.2 MB`.
fn times(h: &Holder<'_>) -> Option<String> {
    h.each.map(|(n, b)| text::times(n, b))
}

/// One row of the stages block: `name` from column `indent`, `count` from [`COUNT_AT`],
/// `figure` up to [`FIGURE_END`]. A name too long for its column takes a line of its own
/// when a count follows it.
fn row(out: &mut String, indent: usize, name: &str, count: &str, figure: &str) {
    let mut left = format!("{:indent$}{name}", "");
    if !count.is_empty() {
        if left.chars().count() >= COUNT_AT {
            let _ = writeln!(out, "{left}");
            left.clear();
        }
        left = format!("{left:<COUNT_AT$}{count}");
    }
    let width = left.chars().count() + figure.chars().count();
    let pad = FIGURE_END.saturating_sub(width).max(1);
    let _ = writeln!(out, "{left}{:pad$}{figure}", "");
}

impl Doc<'_> {
    fn holders(&self) -> impl Iterator<Item = (&str, Holder<'_>)> {
        array(&self.doc["holders"])
            .iter()
            .map(|h| (h["stage"].as_str().unwrap_or_default(), Holder::of(h)))
    }

    /// Whether every holder has a bound.
    fn bounded(&self) -> bool {
        self.holders().all(|(_, h)| h.most.is_some())
    }

    /// The largest stage's figure, and the largest stage's counting figure.
    fn peak(&self, key: &str) -> u64 {
        array(&self.doc["stages"])
            .iter()
            .map(|s| bytes(&s[key]))
            .max()
            .unwrap_or(0)
    }

    /// A size from `low` to `high`, as a range (`1.3 GB … 8.1 GB`).
    fn range(&self, low: u64, high: u64) -> String {
        let to = if self.unicode { "…" } else { "..." };
        format!("{} {to} {}", size(low), size(high))
    }

    /// A holder's figure: exact, `≤` a bound with no known least, or a range. Empty
    /// without a bound.
    fn figure(&self, h: &Holder<'_>) -> String {
        let at_most = if self.unicode { "≤" } else { "<=" };
        match h.most {
            None => "no bound".to_owned(),
            Some(most) if most == h.least => size(most),
            Some(most) if h.least == 0 => format!("{at_most} {}", size(most)),
            Some(most) => self.range(h.least, most),
        }
    }

    fn write(&self, out: &mut String) {
        let d = self.doc;
        self.headline(out);
        self.fits(out);
        let regime = &d["regime"];
        let refusal = &d["refusal"];
        if refusal.is_null() {
            let words = match regime["name"].as_str() {
                Some("in_memory") => "in memory",
                Some("mapped") => "edges on disk, read as needed",
                _ => "edges on disk, read in passes",
            };
            let reason = regime["reason"].as_str().unwrap_or_default();
            labelled(out, "plan", &format!("{words} — {reason}"));
            known(out, &d["graph"]);
            let notes = [
                &regime["read_again"]["reason"],
                &d["output"]["unkept"]["reason"],
            ];
            for note in notes.into_iter().filter_map(Value::as_str) {
                labelled(out, "note", note);
            }
        }
        out.push('\n');
        steps(out, array(&d["steps"]));
        out.push('\n');
        self.stages(out);
        let state = &d["state"];
        let (held, nodes) = (bytes(&state["bytes"]), bytes(&d["graph"]["nodes"]));
        // A plan without a bound says its state per node, as the holder of no bound
        // explains the rest.
        if state["per_node"].as_bool() == Some(true) || !self.bounded() {
            labelled(
                out,
                "why",
                &format!(
                    "{} nodes × {} bytes = {} of state",
                    count(nodes),
                    held / nodes.max(1),
                    size(held)
                ),
            );
        } else {
            labelled(
                out,
                "why",
                &format!("{} of state, counted per holder above", size(held)),
            );
        }
        let edges = size(bytes(&regime["working_bytes"]));
        let edges = match (regime["name"].as_str(), regime["resident"].as_str()) {
            (Some("in_memory"), Some("budget")) => {
                format!("the edges ({edges}) fit the memory budget")
            }
            (Some("in_memory"), _) => {
                format!("the edges ({edges}) are read from the page cache, beside the budget")
            }
            (Some("streamed"), _) => format!(
                "the edges ({edges}) stay on disk and are read in passes, {} at a time",
                size(bytes(&regime["window_bytes"]))
            ),
            _ => format!("the edges ({edges}) stay on disk and are read as needed"),
        };
        labelled(out, "", &edges);
        // P-11: the default of a machine that reports no memory figure.
        if d["budget"]["memory_from"] == "default" && d["machine"]["memory_bytes"].is_null() {
            labelled(
                out,
                "",
                "the budget is the smallest that fits: the system reports no memory figure",
            );
        }
        labelled(
            out,
            "reads",
            &format!(
                "{} · {}",
                regime["read_mode"].as_str().unwrap_or_default(),
                regime["read_mode_reason"].as_str().unwrap_or_default()
            ),
        );
        self.threads(out);
        measured(out, &d["measured"]);
        if !refusal.is_null() && self.surface == Surface::Python {
            self.ways(out, array(&refusal["ways_forward"]));
        }
    }

    /// The headline: the operation, the graph, the parameters set away from their
    /// defaults, and the weight column, also when it is the default; broken after a comma
    /// past 80 columns.
    fn headline(&self, out: &mut String) {
        let d = self.doc;
        let name = d["graph"]["path"]
            .as_str()
            .map_or("the graph", |p| p.rsplit(['/', '\\']).next().unwrap_or(p));
        let mut names: Vec<&str> = array(&d["given"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let weighs = weight_column("weight", &d["parameters"]["weight"]).is_some();
        if weighs && !names.contains(&"weight") {
            names.push("weight");
        }
        let params: Vec<String> = names
            .into_iter()
            .filter_map(|n| d["parameters"].get(n).map(|v| shown_parameter(n, v)))
            .collect();
        let operation = d["operation"].as_str().unwrap_or_default();
        let mut line = format!("Plan for {operation}() on {name}");
        if !params.is_empty() {
            let _ = write!(line, " — {}", params.join(", "));
        }
        let _ = writeln!(out, "{}", wrap_clauses("", 2, &line, WIDTH));
    }

    /// The `threads` line: the threads, `forced` when they are, and each phase's advice,
    /// broken after a comma and gone on under the first phase.
    fn threads(&self, out: &mut String) {
        let d = self.doc;
        let forced = array(&d["forced"]).iter().any(|f| f == "threads");
        let first = format!(
            "  threads  {}{} · reads: ",
            bytes(&d["budget"]["threads"]),
            if forced { ", forced" } else { "" }
        );
        let reads: Vec<String> = array(&d["phases"])
            .iter()
            .map(|p| {
                let name = p["name"].as_str().unwrap_or_default();
                format!(
                    "{name} {}",
                    advice(p["advice"].as_str().unwrap_or_default())
                )
            })
            .collect();
        let indent = first.chars().count();
        out.push_str(&wrap_clauses(&first, indent, &reads.join(", "), WIDTH));
    }

    /// A refused plan's ways forward, as Python calls: each note broken under itself.
    fn ways(&self, out: &mut String, ways: &[Value]) {
        out.push_str("\n\n  Ways forward:");
        for w in ways {
            let note = w["note"].as_str().unwrap_or_default();
            let call = w["python"].as_str().unwrap_or_default();
            let len = call.chars().count();
            let start = 4 + len.max(29) + 1;
            let note = way_note(start, 34, note, WIDTH);
            let gap = if note.starts_with('\n') {
                0
            } else {
                start - 4 - len
            };
            let _ = write!(out, "\n    {call}{}{note}", " ".repeat(gap));
        }
    }

    /// Where the budget came from, as the `fits` line ends: where to change it.
    fn origin(&self) -> String {
        match (self.doc["budget"]["memory_from"].as_str(), self.surface) {
            (Some("default"), _) => " (default)".to_owned(),
            (Some("argument"), Surface::Command) => " (--memory)".to_owned(),
            (Some("argument"), Surface::Python) => " (memory=)".to_owned(),
            (Some("environment"), _) => " (EVERYGRAPH_MEMORY)".to_owned(),
            (Some("graph"), _) => self
                .given_in
                .map_or_else(String::new, |at| format!(" ({at})")),
            _ => String::new(),
        }
    }

    /// The `fits` line: the peak against the budget, with where the budget came from;
    /// for a plan decided after counting, what counting holds and the most after, filled
    /// to 80 columns.
    fn fits(&self, out: &mut String) {
        let d = self.doc;
        let budget = size(bytes(&d["budget"]["memory_bytes"]));
        let from = self.origin();
        let peak = size(self.peak("bytes"));
        let refusal = &d["refusal"];
        let checkpoint = &d["checkpoint"];
        let disk = refusal["error"] == "InsufficientDisk";
        let memory = refusal["needs_bytes"].as_u64().filter(|_| !disk);
        let value = match (refusal.is_null(), checkpoint["counts"].as_str()) {
            (true, _) if !self.bounded() => {
                format!("peak at least {peak} of {budget} budget{from}: no bound")
            }
            (true, Some(what)) => {
                let counting = size(self.peak("counting_bytes"));
                let count = format!("{counting} of {budget} budget{from} to count {what},");
                let decided = match checkpoint["then"].as_str() {
                    Some(left) => format!("it is counted, and again at {left}"),
                    None => "they are counted".to_owned(),
                };
                let then = format!("then up to {peak}: decided once {decided}");
                // Two lines, broken after the count; filled to 80 where the first passes.
                let text = if VALUE_AT + count.chars().count() <= WIDTH {
                    let under = " ".repeat(VALUE_AT);
                    let then = wrap(&under, VALUE_AT, &then, WIDTH);
                    format!("  fits     {count}\n{then}")
                } else {
                    wrap("  fits     ", VALUE_AT, &format!("{count} {then}"), WIDTH)
                };
                let _ = writeln!(out, "{text}");
                return;
            }
            (true, None) => format!("peak {peak} of {budget} budget{from}"),
            (false, _) => match memory {
                Some(needs) => {
                    let least = if refusal["cause"]["checkpoint"].is_null() {
                        ""
                    } else {
                        "at least "
                    };
                    format!("no — needs {least}{}, the budget is {budget}", size(needs))
                }
                None => format!("no — {}", refusal["why"].as_str().unwrap_or_default()),
            },
        };
        labelled(out, "fits", &value);
    }

    /// The stages block: each stage with its figure, the peak marked, and each holder
    /// of a stage that holds more than the opened file, with its count and figure.
    fn stages(&self, out: &mut String) {
        let stages = array(&self.doc["stages"]);
        let peak = self.peak("bytes");
        let at_peak = stages.iter().position(|s| bytes(&s["bytes"]) == peak);
        out.push_str("  stages\n");
        for (i, s) in stages.iter().enumerate() {
            let stage = s["name"].as_str().unwrap_or_default();
            let name = if Some(i) == at_peak {
                format!("{stage}, at its peak")
            } else {
                stage.to_owned()
            };
            let holders: Vec<Holder<'_>> = self
                .holders()
                .filter(|(of, _)| *of == stage)
                .map(|(_, h)| h)
                .collect();
            let (total, counting) = (bytes(&s["bytes"]), bytes(&s["counting_bytes"]));
            let figure = if holders.iter().any(|h| h.most.is_none()) {
                format!("at least {}", size(total))
            } else if counting < total {
                self.range(counting, total)
            } else {
                size(total)
            };
            row(out, 4, &name, "", &figure);
            // The memory outside the ledger is the stage's last holder.
            let Some((_, ledger)) = holders.split_last() else {
                continue;
            };
            if stage == "opening" {
                continue;
            }
            for h in ledger {
                let ranged = h.least > 0 && h.most.is_some_and(|m| m > h.least);
                let count = if h.counted && ranged {
                    Some("counted first".to_owned())
                } else {
                    times(h)
                };
                row(
                    out,
                    6,
                    h.name,
                    count.as_deref().unwrap_or(""),
                    &self.figure(h),
                );
            }
            let held = ledger
                .iter()
                .map(Holder::planned)
                .fold(0, u64::saturating_add);
            row(
                out,
                6,
                "outside the ledger",
                "reserve",
                &size(total.saturating_sub(held)),
            );
        }
        out.push('\n');
    }
}

/// The step table: each column as wide as its longest entry in this plan, two spaces
/// apart; a row that passes 80 columns puts its work on the next line, under the step.
fn steps(out: &mut String, steps: &[Value]) {
    let text = |s: &Value, key: &str| s[key].as_str().unwrap_or_default().to_owned();
    let rows: Vec<[String; 4]> = steps
        .iter()
        .map(|s| {
            let memory = s["memory_bytes"]
                .as_u64()
                .map_or_else(|| "—".to_owned(), size);
            [text(s, "step"), text(s, "where"), memory, text(s, "work")]
        })
        .collect();
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (step, place, memory) = (width(0), width(1), width(2));
    for (i, [what, at, held, work]) in rows.iter().enumerate() {
        let n = i + 1;
        let row = format!("  {n}  {what:<step$}  {at:<place$}  {held:>memory$}");
        if work.is_empty() {
            let _ = writeln!(out, "{}", row.trim_end());
        } else if row.chars().count() + 2 + work.chars().count() <= WIDTH {
            let _ = writeln!(out, "{row}  {work}");
        } else {
            let under = format!("  {n}  ").chars().count();
            let _ = writeln!(out, "{row}");
            let _ = writeln!(out, "{}", wrap(&" ".repeat(under), under, work, WIDTH));
        }
    }
}

/// The `known` line: each count that a kept result gives, with the result; none without
/// one.
fn known(out: &mut String, graph: &Value) {
    let largest = &graph["hints"]["largest_component"];
    let Some(nodes) = largest["nodes"].as_u64() else {
        return;
    };
    let operation = largest["from"]
        .as_str()
        .and_then(|from| from.split('/').nth(1))
        .unwrap_or("components");
    let share = largest["share"].as_f64().unwrap_or(0.0) * 100.0;
    labelled(
        out,
        "known",
        &format!(
            "largest component {} nodes ({share:.2}%), from {operation}()",
            count(nodes)
        ),
    );
}

/// The lines of the `measured` part (P-20), each after a line break; none for a run
/// that was not timed.
fn measured(out: &mut String, m: &Value) {
    let Some(elapsed) = m["elapsed_seconds"].as_f64() else {
        return;
    };
    let mut facts = Vec::new();
    if let Some(p) = m["passes"].as_u64() {
        facts.push(format!("{p} {}", if p == 1 { "pass" } else { "passes" }));
    }
    if let Some(read) = m["bytes_read"].as_u64() {
        let mut read = format!("{} read", size(read));
        if let Some(rate) = m["read_bytes_per_second"].as_f64() {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a rate in bytes per second, rounded for print"
            )]
            let rate = rate.round() as u64;
            let _ = write!(read, " at {}/s", size(rate));
        }
        facts.push(read);
    }
    let compute = m["compute_seconds_per_gb"].as_f64();
    if let Some(c) = compute {
        facts.push(format!("{} core-s per GB", figure(c)));
    }
    if !facts.is_empty() {
        let _ = write!(out, "\n  measured {}", facts.join(" · "));
    }
    if compute.is_some() {
        out.push_str("\n           core-s per GB: processor seconds for each GB read");
    }
    for c in array(&m["changes"]) {
        let _ = write!(
            out,
            "\n  changes  from pass {}, {}",
            bytes(&c["pass"]),
            c["what"].as_str().unwrap_or_default()
        );
    }
    let _ = write!(out, "\n  elapsed  {}", duration(elapsed));
}
