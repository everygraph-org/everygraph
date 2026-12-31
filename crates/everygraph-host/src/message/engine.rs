// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The engine's refusals and the operations it cannot run, worded from the data of
//! their documents.

use std::num::NonZeroUsize;

use everygraph_engine::CallError;
use everygraph_engine::planner::{CannotRun, Refusal};
use everygraph_engine::run::Call as Operation;
use everygraph_kernels::operation::{Literal, Param, Type, Value as Arg};
use serde_json::{Map, Value, json};

use super::{Message, Way, class};
use crate::render::Surface;
use crate::text::{
    count, counted, listed, parse_size, printable, python_string, rough_count, rough_size, size,
    size_up, times, to_f64, typed,
};

/// `reason` as a sentence: its first letter capitalized, and a full stop.
fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    format!("{}{}.", first.unwrap_or_default(), chars.as_str())
}

/// The name of `operation` as `surface` writes it: `pagerank`, `pagerank()`.
fn named(surface: Surface, operation: &str) -> String {
    match surface {
        Surface::Command => operation.to_owned(),
        Surface::Python => format!("{operation}()"),
    }
}

/// An operation that `graph` cannot run, for `reason`, with its `ways` forward.
#[must_use]
pub fn unsupported(
    surface: Surface,
    operation: &str,
    graph: &str,
    reason: &str,
    ways: Vec<Way>,
) -> Message {
    let headline = format!("{} cannot be done on {graph}.", named(surface, operation));
    Message::new("Unsupported", headline)
        .why(vec![sentence(reason)])
        .key("operation", operation)
        .key("reason", reason)
        .ways(ways)
}

/// The call that a refusal's ways forward write again, in Python.
#[derive(Clone, Copy, Debug)]
pub enum PythonCall<'a> {
    /// An operation: its ways name the parameters every call gives and the flags it
    /// sets (`g.bfs(source, memory="6GB")`).
    Call(&'a Operation),
    /// A read or an opening, as it was written in Python: `eg.read("edges.csv")`.
    Written(&'a str),
}

impl<'a> PythonCall<'a> {
    /// The call that a larger budget is given to where `op` was refused: `op`, or for a query, which
    /// takes none, the `opening` of its graph.
    pub(crate) fn of(op: &'a Operation, opening: &'a str) -> Self {
        if op.entry().is_query() {
            Self::Written(opening)
        } else {
            Self::Call(op)
        }
    }

    /// The whole call: `g.pagerank()`, `g.bfs(source)`.
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::Call(call) => format!("g.{}({})", call.name(), python(call, &[]).join(", ")),
            Self::Written(call) => call.to_owned(),
        }
    }

    /// The call with the arguments that a way gives, each `name=value`.
    pub(super) fn with(self, arguments: &[String]) -> String {
        (arguments.iter()).fold(self.text(), |call, kw| super::Call(call).with(kw))
    }
}

/// The keyword of a Python call that sets the flag `p` to `value`, against its default:
/// `name=True`, or `name=False` for a flag on by default.
fn sets(p: &Param, value: &Arg) -> Option<String> {
    let on = p.default == Some(Literal::Bool(true));
    match value {
        Arg::Bool(b) if p.ty == Type::Bool && *b != on => {
            Some(format!("{}={}", p.name, if *b { "True" } else { "False" }))
        }
        _ => None,
    }
}

/// What the Python call of `call` gives before its keywords, but the parameters `left`
/// names: the entry's flag, the parameters every call gives, by name, and the flags it
/// sets.
fn python(call: &Operation, left: &[&str]) -> Vec<String> {
    let mut given = Vec::new();
    if let Some(flag) = call.entry().flag.filter(|f| !left.contains(f)) {
        given.push(format!("{flag}=True"));
    }
    for (p, value) in call.args().iter() {
        if left.contains(&p.name) {
            continue;
        }
        if p.default.is_none() {
            given.push(p.name.to_owned());
        } else {
            given.extend(sets(p, value));
        }
    }
    given
}

/// The call that opens the graph file `graph`, whose `memory=` is the budget of what takes none
/// itself: a query, or a table that is written. Without a file, the read that made the graph.
#[must_use]
pub fn opening(graph: Option<&str>) -> String {
    graph.map_or_else(
        || "eg.read(path)".to_owned(),
        |graph| format!("eg.open({})", python_string(graph)),
    )
}

/// The error document of the refusal `r` of `op` on the graph of the file `graph`, whose ways
/// forward are calls that take a budget.
#[must_use]
pub fn refused_call(r: &Refusal, op: &Operation, graph: Option<&str>) -> Value {
    refused_document(r, PythonCall::of(op, &opening(graph)))
}

/// The error document of the engine's refusal `r` (§ 6.1), with its words, for a call
/// asked as `asked`.
///
/// # Panics
///
/// Never: the engine's error document is JSON.
#[must_use]
pub fn refused_document(r: &Refusal, asked: PythonCall<'_>) -> Value {
    let document = serde_json::from_str(&r.to_json()).expect("a refusal document is JSON");
    refusal(&document, asked)
}

/// What the plain copy of a compressed input showed, on which its build is planned again.
#[derive(Clone, Copy, Debug)]
pub struct PlainCopy {
    /// Its bytes.
    pub bytes: u64,
    /// The bytes that the first plan guessed.
    pub guessed_bytes: u64,
    /// Its rows, by the sample of it.
    pub rows: u64,
    /// The rows that the first plan guessed.
    pub guessed_rows: u64,
}

/// The error document of the refusal `r` of a read asked as `asked`: its `cause` says what
/// the `copy` of its input, as the call names it, showed, if that is why.
///
/// # Panics
///
/// Never: the engine's error document is JSON.
#[must_use]
pub fn refused_read(
    r: &Refusal,
    asked: PythonCall<'_>,
    copy: Option<(String, PlainCopy)>,
) -> Value {
    let mut document: Value =
        serde_json::from_str(&r.to_json()).expect("a refusal document is JSON");
    if let Some((input, copy)) = copy {
        document["cause"]["copy"] = json!({
            "input": input,
            "bytes": copy.bytes,
            "guessed_bytes": copy.guessed_bytes,
            "rows": copy.rows,
            "guessed_rows": copy.guessed_rows,
        });
    }
    refusal(&document, asked)
}

/// The error document of a refusal, from the engine's (`Refusal::to_json`), for a call
/// asked as `asked`: its `message`, its `why`, its `ways_forward`, and the `reason` of
/// an operation that cannot run, written from its `cause` and its figures.
#[must_use]
pub fn refusal(engine: &Value, asked: PythonCall<'_>) -> Value {
    let (message, why) = words(engine);
    let ways: Vec<Value> = (array(&engine["cause"]["ways"]).iter())
        .map(|w| way(w, asked).document())
        .collect();
    let mut out = Map::new();
    for (key, value) in engine.as_object().into_iter().flatten() {
        if key == "changed" {
            out.insert("ways_forward".into(), ways.clone().into());
        }
        out.insert(key.clone(), value.clone());
        match key.as_str() {
            "error" => {
                out.insert("message".into(), message.clone().into());
                out.insert("why".into(), why.clone().into());
            }
            "operation" if engine.get("reason").is_none() => {
                out.insert("reason".into(), why.clone().into());
            }
            _ => {}
        }
    }
    Value::Object(out)
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn figure(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// The line under a result made on `on` threads, fewer than the `asked`, which needed
/// `need` bytes.
#[must_use]
pub fn threads_note(on: NonZeroUsize, asked: NonZeroUsize, need: Option<u64>) -> String {
    let need = need.map_or_else(String::new, |n| {
        format!(": all {asked} need {}", size_up(n))
    });
    format!("ran on {on} of {asked} threads{need}")
}

/// The words of `n` threads: `1 thread`, `16 threads`.
pub(super) fn threads(n: u64) -> String {
    counted(n, "thread", "threads")
}

/// The headline and the reason of the engine's refusal `d` (P-13, P-16, P-22, T-5).
fn words(d: &Value) -> (String, String) {
    let cause = &d["cause"];
    let operation = d["operation"]
        .as_str()
        .or(d["step"].as_str())
        .unwrap_or_default();
    match cause["code"].as_str().unwrap_or_default() {
        "budget" => {
            let counted = at_count(d);
            let copied = copy(d, ". ", operation);
            let headline = if counted || copied.is_some() {
                "Not enough memory to go on."
            } else {
                "Not enough memory for this step."
            };
            let (needs, budget) = needs(d);
            let subject = copied.map_or_else(|| operation.to_owned(), |copied| capital(&copied));
            let mut why = format!("{subject} {needs}.");
            if let Some(later) = later(d) {
                why.push_str(&format!(" {later}"));
            }
            match d["machine_memory_bytes"].as_u64() {
                Some(m) if cause["beyond_machine"] == true => why.push_str(&format!(
                    " The budget is {budget}, and this machine has {} of memory in all, so no \
                     budget on it is enough.",
                    rough_size(m)
                )),
                _ => why.push_str(&match cause["free_bytes"].as_u64() {
                    Some(free) => format!(
                        " The default budget is {budget}: the {} free now is less than the \
                         process's reserve.",
                        rough_size(free)
                    ),
                    None if cause["elsewhere"].is_object() => {
                        format!(" {budget} are left for it. {}", elsewhere(cause))
                    }
                    None => format!(" The budget is {budget}."),
                }),
            }
            if cause["on_disk"] == true && !counted {
                why.push_str(" The edges stay on disk either way.");
            }
            (headline.to_owned(), why)
        }
        "above_machine" => (
            "The memory budget is more than this machine has.".to_owned(),
            more_than_machine(
                "The budget",
                figure(&cause["asked_bytes"]),
                figure(&d["machine_memory_bytes"]),
            ),
        ),
        "not_kept" => (
            format!("The kept result of {operation} is not in this file."),
            "the plan was made for a kept result that the file does not hold".to_owned(),
        ),
        _ => {
            let code = cause["cannot"].as_str().unwrap_or_default();
            let reason = match (d["reason"].as_str(), d["column"].as_str()) {
                (Some(reason), _) => reason.to_owned(),
                (None, Some(asked)) if code == "no_property" => {
                    no_weight(asked, array(&cause["columns"]))
                }
                _ => because(code).to_owned(),
            };
            let message = match d["column"].as_str() {
                Some(column) if d["error"] == "InvalidInput" => {
                    format!("Cannot use {} as a weight: {reason}.", printable(column))
                }
                _ => format!("{operation} cannot be done on this graph."),
            };
            (message, reason)
        }
    }
}

/// Why a graph has no weight in the column `asked`: the names of its columns that can be
/// one, nearest first, the first few of many.
fn no_weight(asked: &str, columns: &[Value]) -> String {
    const SHOWN: usize = 5;
    let (shown, rest) = columns.split_at(columns.len().min(SHOWN));
    let mut names: Vec<String> = (shown.iter())
        .filter_map(Value::as_str)
        .map(printable)
        .collect();
    if !rest.is_empty() {
        names.push(format!(
            "{} more",
            count(everygraph_core::widen(rest.len()))
        ));
    }
    if names.is_empty() {
        return "the graph has no column that can be a weight".to_owned();
    }
    format!(
        "the graph has no column {} that can be a weight; it has {}",
        printable(asked),
        listed(&names)
    )
}

/// Whether the refusal `d` came at a checkpoint where the run counted what it needs
/// (P-22). A refusal at a checkpoint that names the parts of what it needs counted
/// nothing: it is the plan of a sample, of a read admitted again once the plain copy of
/// its compressed input is written. It has the words of a refusal before any work, and
/// its `when` says where it came.
fn at_count(d: &Value) -> bool {
    d["when"] == "checkpoint" && d["cause"]["parts"].is_null()
}

/// What the plain copy of the read refused as `d` showed, in words that end with `subject`,
/// whose need follows: `the plain copy of edges.csv.gz holds 1.2 GB, more than the 400 MB its
/// plan guessed`, then `so`, where it holds more than the first plan guessed.
fn copy(d: &Value, so: &str, subject: &str) -> Option<String> {
    let copy = d["cause"]["copy"].as_object()?;
    let more = |figure_of: &str, words: fn(u64) -> String| {
        let [is, guessed] =
            [figure_of, &format!("guessed_{figure_of}")].map(|key| copy.get(key).map_or(0, figure));
        let more = is > guessed && words(is) != words(guessed);
        more.then(|| format!("more than the {} its plan guessed", words(guessed)))
    };
    let input = copy["input"].as_str().unwrap_or_default();
    let bytes = size(figure(&copy["bytes"]));
    let rows = |n| format!("~{}", rough_count(n));
    Some(if let Some(more) = more("bytes", size) {
        format!("the plain copy of {input} holds {bytes}, {more}{so}{subject}")
    } else if let Some(more) = more("rows", rows) {
        let rows = rows(figure(&copy["rows"]));
        format!("the plain copy of {input} holds {bytes} in {rows} rows, {more}{so}{subject}")
    } else {
        format!("on the plain copy of {input}, which holds {bytes}, {subject}")
    })
}

/// `text` with its first letter in capitals.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// By what a run says what it needs, at a count of `checkpoint`: `now its kept lists are
/// counted`, or `by what it has counted so far` where more counts follow, for this may be any
/// of them but the last.
pub(super) fn by_count(checkpoint: &Value) -> String {
    if checkpoint["then"].is_null() {
        format!("now {} are counted", its(checkpoint))
    } else {
        "by what it has counted so far".to_owned()
    }
}

/// What a kernel counts first, as `checkpoint` names it, as its own: `its first quotient
/// graph`.
fn its(checkpoint: &Value) -> String {
    let first = checkpoint["counts"].as_str().unwrap_or_default();
    format!("its {}", first.strip_prefix("the ").unwrap_or(first))
}

/// What is said of a call that is not deterministic, of which any run needs at most `bytes`.
pub(super) fn at_most_in_any(bytes: u64) -> String {
    format!(
        "What it counts changes from run to run, and {} is enough for any",
        size(bytes)
    )
}

/// What the refusal `d` for a budget says of what is not counted yet, as a sentence; `None`
/// when all is.
fn later(d: &Value) -> Option<String> {
    let cause = &d["cause"];
    let checkpoint = &cause["checkpoint"];
    Some(match cause["named"].as_str() {
        Some("out_adjacency") => "The in-adjacency is counted once that is written.".to_owned(),
        // Nothing is enough while a type of node is still to be read.
        Some("identifiers") if cause["at_most_bytes"].is_null() => {
            "Those of the next type of node are read after them.".to_owned()
        }
        Some("identifiers") => "The size of the largest lists is known only after them.".to_owned(),
        Some("first_count") => format!(
            "The size of {} is known only late in the run.",
            checkpoint["then"].as_str().unwrap_or("the rest")
        ),
        Some("this_run") => format!("{}.", at_most_in_any(figure(&cause["at_most_bytes"]))),
        _ => format!(
            "Once {} counted, it needs at most {}.",
            if checkpoint["then"].is_null() {
                "they are"
            } else {
                "it is"
            },
            size(cause["at_most_bytes"].as_u64()?)
        ),
    })
}

/// What the other graphs and calls of the process hold, as a sentence, where the `cause` of a
/// refusal says that they leave it its budget.
fn elsewhere(cause: &Value) -> String {
    let held = &cause["elsewhere"];
    format!(
        "Other graphs and calls of this process hold {} of its budget of {}.",
        size(figure(&held["held_bytes"])),
        size(figure(&held["process_budget_bytes"]))
    )
}

/// What a refusal for a budget says the plan needs, after the operation's name
/// (`needs 238 MB on 16 threads: …`), and its budget, as `d` names them.
fn needs(d: &Value) -> (String, String) {
    let cause = &d["cause"];
    let (bytes, budget) = (figure(&d["needs_bytes"]), figure(&d["budget_bytes"]));
    let Some(named) = cause["named"].as_str() else {
        let on = || threads(figure(&cause["threads"]));
        let words = if at_count(d) {
            format!("needs {}, now counted exactly", size(bytes))
        } else {
            let needs = match &cause["checkpoint"] {
                Value::Null => format!("needs {} on {}", size(bytes), on()),
                first => format!(
                    "needs at least {} on {} to count {}",
                    size(bytes),
                    on(),
                    its(first)
                ),
            };
            format!("{needs}: {}", parts_words(&cause["parts"], d))
        };
        return (words, size(budget));
    };
    let (needs, budget) = apart(bytes, budget);
    let words = match named {
        "opening" => format!(
            "needs at least {needs} to open the graph: {}",
            parts_words(&cause["parts"], d)
        ),
        "input" => format!(
            "needs at least {needs} to open its input: {}",
            parts_words(&cause["parts"], d)
        ),
        "nodes" => format!(
            "needs at least {needs} for the nodes that it was given: {}",
            parts_words(&cause["parts"], d)
        ),
        "out_adjacency" => {
            format!("needs at least {needs} for its out-adjacency, now counted exactly")
        }
        "identifiers" => format!("needs at least {needs}, now its identifiers are read"),
        "first_count" => format!("needs at least {needs}, {}", by_count(&cause["checkpoint"])),
        "this_run" => match &cause["checkpoint"] {
            Value::Null => format!("needs {needs} in this run"),
            first => format!("needs at least {needs} in this run, {}", by_count(first)),
        },
        _ => format!("needs {needs}, now counted exactly"),
    };
    (words, budget)
}

/// What a plan's needs are made of, in the words of P-13: the per-node state with its
/// arithmetic, and the rest; or the holders the plan names, with their counts, and the
/// rest.
fn parts_words(parts: &Value, d: &Value) -> String {
    let needs = figure(&d["needs_bytes"]);
    if let Some(state) = parts["state_bytes"].as_u64() {
        let what = match parts["with"].as_str() {
            Some("raw") => "per-node state and the raw copy of the edges",
            Some("projection") => "per-node state and the edges of both directions merged",
            Some("in_lists") => "per-node state and the edges turned around",
            _ => "per-node state",
        };
        let arithmetic = &d["arithmetic"];
        let mut text = format!(
            "{} for {what} ({} nodes × {} bytes)",
            size(state),
            count(figure(&arithmetic["count"])),
            figure(&arithmetic["bytes_each"])
        );
        // The rest of what it needs: the readers' buffers, what the open graph and the
        // session hold, and the reserve.
        let rest = needs.saturating_sub(state);
        if rest > 0 {
            text.push_str(&format!(
                ", and {} for buffers and the graph's indexes",
                size(rest)
            ));
        }
        return text;
    }
    let holders = array(&parts["holders"]);
    let mut words: Vec<String> = holders
        .iter()
        .map(|h| {
            let bytes = figure(&h["bytes"]);
            let name = h["name"].as_str().unwrap_or_default();
            match h["count"].as_u64().zip(h["each_bytes"].as_u64()) {
                Some((n, each)) => format!("{} for the {name} ({})", size(bytes), times(n, each)),
                None => format!("{} for the {name}", size(bytes)),
            }
        })
        .collect();
    let named: u64 = holders.iter().map(|h| figure(&h["bytes"])).sum();
    let rest = needs.saturating_sub(named);
    if rest > 0 {
        words.push(format!("{} for the rest", size(rest)));
    }
    listed(&words)
}

/// Why `given`, a budget of `bytes`, is refused on a machine of `total` bytes (P-16): the
/// two never read alike.
pub(super) fn more_than_machine(given: &str, bytes: u64, total: u64) -> String {
    let (asked, has) = if rough_size(bytes) == rough_size(total) {
        apart(bytes, total)
    } else {
        (size(bytes), rough_size(total))
    };
    format!("{given} asks for {asked}; this machine has {has} of memory in all.")
}

/// `a` and `b` as sizes (§ 2.6), with as many more decimals as they need to read apart.
pub(super) fn apart(a: u64, b: u64) -> (String, String) {
    let (mut x, mut y) = (size(a), size(b));
    let unit = [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1000, "kB"),
    ]
    .into_iter()
    .find(|&(scale, _)| a.max(b) >= scale);
    if let Some((scale, unit)) = unit {
        for decimals in 1..=scale.ilog10() {
            if x != y {
                break;
            }
            let decimals = usize::try_from(decimals).unwrap_or(0);
            let at = |n: u64| format!("{:.decimals$} {unit}", to_f64(n) / to_f64(scale));
            (x, y) = (at(a), at(b));
        }
    }
    (x, y)
}

/// Why an operation cannot run, for a reason of the engine's own (`cause.cannot`).
#[must_use]
pub fn because(code: &str) -> &'static str {
    match code {
        "segmented" => {
            "its state of one value per node or per entry is above 1 GiB, which this target \
             cuts into segments that the kernels do not read"
        }
        "no_bound" => "it holds state of no memory bound, which a stable operation may not do",
        "no_property" => {
            "it weighs each pair by a column that this graph does not hold, or whose values \
             are not one number for each pair"
        }
        "negative_weights" => "it has negative values",
        "nan_weights" => "it has NaN values",
        "infinite_weights" => "it has infinite values",
        "weights_too_large" => "it has a total too large to sum",
        "weights_too_small" => "it has a total too small to sum",
        "weights_too_far_apart" => "it has values too far apart",
        "no_raw_copy" => {
            "a raw copy needs its offsets in one segment and every list within one part, \
             which on this target hold at most 1 GiB, and this graph has more nodes or a \
             longer list"
        }
        "no_raw_in" => {
            "a raw copy holds the out-lists only, and on a directed graph this operation \
             reads the in-lists too"
        }
        "raw_streamed" => "the raw copy is decoded into memory, so it cannot be streamed",
        "no_stream_in" => {
            "the streamed regime reads the out-lists only, and on a directed graph this \
             operation reads the in-lists too"
        }
        "no_regime" => "the operation does not run in this regime",
        "no_transpose" => {
            "on a directed graph it needs the in-adjacency, which this file does not hold, \
             and building it needs its offsets and entries each in one segment"
        }
        "no_built_weights" => {
            "on a directed graph it counts the edges of each pair along the in-adjacency, \
             which this file does not hold; in-lists built from the out-lists have no events"
        }
        "lacks_in_lists" => {
            "on a directed graph it needs the in-adjacency, which these lists do not include"
        }
        "lacks_projection" => {
            "on a directed graph it reads the undirected projection, which `execute` merges"
        }
        "lacks_property" => "it reads an edge property, which these lists do not include",
        _ => "",
    }
}

/// Why a call of an operation could not be made.
#[must_use]
pub fn call_error(e: &CallError) -> String {
    match e {
        CallError::Operation(name) => format!("no operation {name}"),
        CallError::Flags(a, b) => format!("{a} and {b} select two operations: set one"),
        CallError::Args(e) => e.to_string(),
    }
}

/// Why an operation cannot run: its entry's reason, or the engine's own.
#[must_use]
pub fn cannot(c: CannotRun) -> &'static str {
    match c {
        CannotRun::Declared(u) => u.reason,
        other => because(other.code()),
    }
}

/// A way forward of the engine's refusal (`cause.ways`), worded for a call asked as
/// `asked`.
fn way(w: &Value, asked: PythonCall<'_>) -> Way {
    let change = &w["change"];
    let (command, python) = match change["kind"].as_str().unwrap_or_default() {
        "budget" => {
            let memory = change["memory_bytes"].as_u64().map(typed);
            let threads = change["threads"].as_u64();
            let command: Vec<String> = [
                memory.as_ref().map(|m| format!("--memory {m}")),
                threads.map(|t| format!("--threads {t}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            let python: Vec<String> = [
                memory.as_ref().map(|m| format!("memory=\"{m}\"")),
                threads.map(|t| format!("threads={t}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            (command.join(" "), asked.with(&python))
        }
        "machine" => {
            // The figure rounded up as a budget is, written as a size (`84 GB`).
            let bytes = figure(&change["memory_bytes"]);
            let at_least = format!(
                "a machine with at least {} of memory",
                rough_size(parse_size(&typed(bytes)).unwrap_or(bytes))
            );
            (at_least.clone(), at_least)
        }
        "default" => (
            "leave out --memory".to_owned(),
            "leave out memory=".to_owned(),
        ),
        "later" => {
            return Way::phrase(
                "run it again when another call has ended, or with fewer graphs open",
                "",
            );
        }
        "scratch_on_disk" => {
            return super::memory::on_disk(&asked.with(&["temp_dir=\"DIR\"".to_owned()]));
        }
        "lighter" => lighter(change, asked),
        _ => instead(&change["parameters"], asked),
    };
    let mut note = note(&w["note"]);
    if let Some(then) = then(&w["then"]) {
        note = format!("{note}; {then}");
    }
    let way = Way::new(&command, &python, &note);
    match w["needs_bytes"].as_u64() {
        Some(bytes) => way.needs(bytes),
        None => way,
    }
}

/// The way of the lighter value of a parameter (`cause.ways[].change`), for a call.
fn lighter(change: &Value, asked: PythonCall<'_>) -> (String, String) {
    if !matches!(asked, PythonCall::Call(_)) {
        return (String::new(), String::new());
    }
    let parameter = change["parameter"].as_str().unwrap_or_default();
    let (cli, py) = match &change["value"] {
        Value::String(c) => (c.clone(), format!("\"{c}\"")),
        x => (number(x), number(x)),
    };
    (
        format!("--{} {cli}", parameter.replace('_', "-")),
        asked.with(&[format!("{parameter}={py}")]),
    )
}

/// The call with the parameters `set` (`cause.ways[].change.parameters`), or its flag
/// left out. The `weight` of `docs/api-sketch.md` § 2.4 is spelled as each interface
/// takes it: `--no-weight` and `weight=False` for pairs.
fn instead(set: &Value, asked: PythonCall<'_>) -> (String, String) {
    let flag = match asked {
        PythonCall::Call(call) => call.entry().flag,
        PythonCall::Written(_) => None,
    };
    let set = set.as_object().cloned().unwrap_or_default();
    let mut given = Vec::new();
    let mut command = Vec::new();
    for (name, value) in &set {
        let option = name.replace('_', "-");
        let (cli, py) = match value {
            Value::Bool(false) if Some(name.as_str()) == flag => {
                (format!("leave out --{option}"), None)
            }
            Value::Bool(b) => (
                if *b {
                    format!("--{option}")
                } else {
                    format!("--no-{option}")
                },
                Some(format!("{name}={}", if *b { "True" } else { "False" })),
            ),
            Value::String(c) if c == "pairs" && name == "weight" => {
                ("--no-weight".to_owned(), Some("weight=False".to_owned()))
            }
            // It can be a name that the graph file holds.
            Value::String(c) => (
                crate::text::option(&option, c),
                Some(format!("{name}={}", python_string(c))),
            ),
            Value::Null => (format!("leave out --{option}"), None),
            x => {
                let x = number(x);
                (format!("--{option} {x}"), Some(format!("{name}={x}")))
            }
        };
        command.push(cli);
        given.extend(py);
    }
    let python = match asked {
        PythonCall::Written(_) => asked.with(&given),
        PythonCall::Call(call) => {
            let changed: Vec<&str> = set.keys().map(String::as_str).collect();
            let arguments = [python(call, &changed), given].concat();
            format!("g.{}({})", call.name(), arguments.join(", "))
        }
    };
    (command.join(" "), python)
}

/// A number of a document, as Rust writes it: `0.000001`, not `1e-6`.
fn number(v: &Value) -> String {
    match (v.as_u64(), v.as_i64(), v.as_f64()) {
        (Some(n), _, _) => n.to_string(),
        (None, Some(n), _) => n.to_string(),
        (None, None, Some(x)) => x.to_string(),
        _ => v.to_string(),
    }
}

/// What a way forward gives (`cause.ways[].note`).
fn note(n: &Value) -> String {
    let on = || threads(figure(&n["threads"]));
    match n["kind"].as_str().unwrap_or_default() {
        "free" => "what is free now".to_owned(),
        "default" => format!("the default: {} now", size(figure(&n["bytes"]))),
        "least" if n["threads"].is_u64() => format!("the least it needs ({})", on()),
        "least" => "the least it needs".to_owned(),
        "least_for_all" => format!("the least for all {}", on()),
        "smallest" => {
            let mut text = "the smallest budget that works".to_owned();
            if n["counted"] == true {
                text.push_str(" for this graph");
            }
            if n["threads"].is_u64() {
                text.push_str(&format!(" ({})", on()));
            }
            text
        }
        "opens" => {
            let run = match n["run_needs"].as_str() {
                Some("this") => "the run needs about this",
                Some("less") => "about enough for the run",
                _ => "the run may need more",
            };
            format!("opens the graph; {run}")
        }
        "holds_nodes" => "holds the nodes; the run may need more".to_owned(),
        "at_least_to_open" => "at least this; opening the input may need more".to_owned(),
        "enough" => match n["then"].as_str() {
            Some(left) => format!("enough, whatever the size of {left}"),
            None => "enough for sure".to_owned(),
        },
        "at_least" => format!(
            "at least this; it may be refused again {}",
            n["then"].as_str().map_or_else(
                || "once it has counted".to_owned(),
                |left| format!("at {left}")
            )
        ),
        "for_all" => format!("the budget for all {}", on()),
        "gives" => n["words"].as_str().unwrap_or_default().to_owned(),
        _ => String::new(),
    }
}

/// What a run may still need beyond a way forward (`cause.ways[].then`).
fn then(t: &Value) -> Option<String> {
    Some(match t["kind"].as_str()? {
        "unbounded" => format!(
            "the {} need more, by the graph",
            t["holder"].as_str().unwrap_or("rest")
        ),
        "per_node" => "the per-node state needs more, by the input".to_owned(),
        "in_adjacency" => {
            "the in-adjacency is counted once the out-adjacency is written".to_owned()
        }
        _ => return None,
    })
}

/// What the words of a plan's refusal are made from, beyond its document.
#[derive(Clone, Copy, Debug)]
pub struct Refused<'a> {
    /// The refusal's error document, with its words ([`refusal`]).
    pub document: &'a Value,
    /// The operation.
    pub operation: &'a str,
    /// The graph, as the surface names it.
    pub graph: &'a str,
}

/// A plan's refusal, on `surface`: its document, with the headline and why of
/// `surface` (story 8 of `docs/api-sketch.md` for a budget in Python).
#[must_use]
pub fn refused(surface: Surface, r: &Refused<'_>) -> Message {
    let d = r.document;
    let text = |key: &str| d[key].as_str().unwrap_or_default().to_owned();
    let mut message = Message::new(class(&text("error")), text("message"))
        .why(vec![text("why")])
        .ways(array(&d["ways_forward"]).iter().map(Way::of).collect());
    if let Value::Object(keys) = d {
        for (key, value) in keys {
            if !matches!(
                key.as_str(),
                "schema" | "error" | "message" | "why" | "ways_forward" | "changed"
            ) {
                message = message.key(key, value.clone());
            }
        }
    }
    match (message.class, surface) {
        ("Unsupported", _) => {
            let reason = d["reason"].as_str().unwrap_or(&text("why")).to_owned();
            let keys = std::mem::take(&mut message.keys);
            let ways = std::mem::take(&mut message.ways);
            let mut out = unsupported(surface, r.operation, r.graph, &reason, ways);
            for (key, value) in keys {
                out.keys.entry(key).or_insert(value);
            }
            out
        }
        // Its headline says why.
        ("InvalidInput", _) => {
            message.why.clear();
            message
        }
        ("InsufficientBudget", Surface::Python) => {
            let cause = &d["cause"];
            let machine = d["machine_memory_bytes"].as_u64();
            let counted = at_count(d);
            let lead = if let Some(seen) = copy(d, ", so ", "it") {
                format!("{}() cannot go on: {seen}", r.operation)
            } else if counted {
                format!("{}() cannot go on: it", r.operation)
            } else {
                format!("{}()", r.operation)
            };
            let beside = cause["elsewhere"].is_object();
            let budget = size(figure(&d["budget_bytes"]));
            let budget = match beside {
                true => format!("{budget} are left for it"),
                false => format!("the budget is {budget}"),
            };
            message.headline = format!("{lead} {}; {budget}.", needs(d).0);
            let mut after = Vec::from_iter(later(d));
            if let (Some(machine), true) = (machine, cause["beyond_machine"] == true) {
                after.push(format!(
                    "This machine has {} of memory in all, so no budget on it is enough.",
                    rough_size(machine)
                ));
            }
            if cause["on_disk"] == true && !counted {
                after.push("The edges stay on disk either way.".to_owned());
            }
            if beside {
                after.push(elsewhere(cause));
            }
            message.why = if after.is_empty() {
                Vec::new()
            } else {
                vec![after.join(" ")]
            };
            message
        }
        _ => message,
    }
}
