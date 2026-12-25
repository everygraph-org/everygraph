// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The engine's refusals and the operations it cannot run, worded from the data of
//! their documents.

use std::num::NonZeroUsize;

use everygraph_engine::CallError;
use everygraph_engine::planner::{CannotRun, Refusal};
use everygraph_engine::run::Call as Operation;
use everygraph_kernels::operation::{Literal, Param, Type, Value as Arg};
use serde_json::{Map, Value, json};

use super::memory::held_elsewhere;
use super::{Call, Message, Way, class};
use crate::render::Surface;
use crate::text::{
    count, counted, parse_size, printable, python_string, rough_size, shell_word, size, times,
    to_f64, typed,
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

/// A weight column that `operation` cannot read yet on `graph`: the column `column`,
/// named or declared by the graph; `call` is the call in Python.
#[must_use]
pub fn weight_unsupported(
    surface: Surface,
    operation: &str,
    graph: &str,
    column: &str,
    call: &Call,
) -> Message {
    let reason = format!("the operations do not read weight columns yet, and {column} is one");
    let ways = vec![Way::new(
        "--no-weight",
        &call.with("weight=False"),
        "every connected pair counts 1",
    )];
    unsupported(surface, operation, graph, &reason, ways)
}

/// The call that a refusal's ways forward write again, in Python.
#[derive(Clone, Copy, Debug)]
pub enum PythonCall<'a> {
    /// An operation: its ways name the parameters every call gives and the flags it
    /// sets (`g.bfs(source, memory="6GB")`).
    Call(&'a Operation),
    /// A read, as it was asked in Python: `eg.read("edges.csv")`.
    Read(&'a str),
}

impl PythonCall<'_> {
    /// How its Python call starts, before the keyword a way adds: `g.pagerank(`,
    /// `g.bfs(source, `, `eg.read("edges.csv", `.
    fn prefix(self) -> String {
        match self {
            Self::Call(call) => {
                let mut text = format!("g.{}(", call.name());
                for given in python(call, &[]) {
                    text.push_str(&given);
                    text.push_str(", ");
                }
                text
            }
            Self::Read(read) => format!("{}, ", read.trim_end_matches(')')),
        }
    }

    /// The whole call: `g.pagerank()`, `g.bfs(source)`.
    #[must_use]
    pub fn text(self) -> String {
        format!("{})", self.prefix().trim_end_matches(", "))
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

/// The plain copy of a compressed input, larger than its plan guessed.
#[derive(Clone, Copy, Debug)]
pub struct PlainCopy<'a> {
    /// The compressed input, as the call named it.
    pub input: &'a str,
    /// Bytes of the plain copy.
    pub bytes: u64,
    /// Bytes of plain text the first plan guessed.
    pub guessed: u64,
}

/// The error document of the refusal `r` of a read asked as `asked`: its `cause` says what
/// the `copy` of its input showed, if that is why (R2 of `design/preview/refusals.md`), and
/// that its scratch is held `in_memory`, for which a disk is the first way forward (P-18).
///
/// # Panics
///
/// Never: the engine's error document is JSON.
#[must_use]
pub fn refused_read(
    r: &Refusal,
    asked: PythonCall<'_>,
    copy: Option<PlainCopy<'_>>,
    in_memory: bool,
) -> Value {
    let mut document: Value =
        serde_json::from_str(&r.to_json()).expect("a refusal document is JSON");
    if let Some(copy) = copy {
        document["cause"]["copy"] = json!({
            "input": copy.input,
            "bytes": copy.bytes,
            "guessed_bytes": copy.guessed,
        });
    }
    if in_memory {
        document["cause"]["scratch_in_memory"] = true.into();
    }
    refusal(&document, asked)
}

/// The error document of a refusal, from the engine's (`Refusal::to_json`), for a call
/// asked as `asked`: its `message`, its `why`, its `ways_forward`, and the `reason` of
/// an operation that cannot run, written from its `cause` and its figures.
#[must_use]
pub fn refusal(engine: &Value, asked: PythonCall<'_>) -> Value {
    let (message, why) = words(engine);
    let disk = (engine["cause"]["scratch_in_memory"] == true)
        .then(|| super::memory::on_disk(&format!("{}temp_dir=\"DIR\")", asked.prefix())));
    let of_plan = array(&engine["cause"]["ways"]).iter();
    let ways: Vec<Value> = (disk.into_iter())
        .chain(of_plan.map(|w| way(w, asked)))
        .map(|w| w.document())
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
/// `need` bytes (O8 of `design/preview/operations.md`).
#[must_use]
pub fn threads_note(on: NonZeroUsize, asked: NonZeroUsize, need: Option<u64>) -> String {
    let need = need.map_or_else(String::new, |n| format!(": all {asked} need {}", size(n)));
    format!("ran on {on} of {asked} threads{need}")
}

/// The words of `n` threads: `1 thread`, `16 threads`.
fn threads(n: u64) -> String {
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
            let copy = copy(d);
            let headline = if counted || copy.is_some() {
                "Not enough memory to go on."
            } else {
                "Not enough memory for this step."
            };
            let (needs, budget) = needs(d);
            let mut why = match (lists(d), copy) {
                (Some(lists), _) => format!("{}:\n{operation} {needs}.", capital(&lists)),
                (None, Some(copy)) => format!("{}. {operation} {needs}.", capital(&copy)),
                (None, None) => format!("{operation} {needs}."),
            };
            match cause["named"].as_str() {
                Some("out_adjacency") => {
                    why.push_str(" The in-adjacency is counted once that is written.");
                }
                Some("identifiers") => {
                    why.push_str(" The size of the largest lists is known only after them.");
                }
                _ => {}
            }
            match d["machine_memory_bytes"].as_u64() {
                Some(m) if cause["beyond_machine"] == true => why.push_str(&format!(
                    " The budget is {budget}, and this machine has {} of memory in all, so no \
                     budget on it is enough.",
                    rough_size(m)
                )),
                _ => why.push_str(&format!(" The budget is {budget}.")),
            }
            if cause["on_disk"] == true && !counted {
                why.push_str(" The edges stay on disk either way.");
            }
            (headline.to_owned(), why)
        }
        "above_machine" => (
            "The memory budget is more than this machine has.".to_owned(),
            format!(
                "The budget asks for {}; this machine has {} of memory in all.",
                size(figure(&cause["asked_bytes"])),
                rough_size(figure(&d["machine_memory_bytes"]))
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
                    format!("Cannot use {column} as a weight: {reason}.")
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
        .map(str::to_owned)
        .collect();
    if !rest.is_empty() {
        names.push(format!(
            "{} more",
            count(everygraph_core::widen(rest.len()))
        ));
    }
    let last = names.pop();
    let held = match (names.is_empty(), last) {
        (_, None) => return "the graph has no column that can be a weight".to_owned(),
        (true, Some(one)) => one,
        (false, Some(last)) => format!("{} and {last}", names.join(", ")),
    };
    format!("the graph has no column {asked} that can be a weight; it has {held}")
}

/// Whether the refusal `d` came at a checkpoint where the run counted what it needs
/// (P-22). A refusal at a checkpoint that names the parts of what it needs counted
/// nothing: it is the plan of a sample, of a read admitted again once the plain copy of
/// its compressed input is written. It has the words of a refusal before any work, and
/// its `when` says where it came.
fn at_count(d: &Value) -> bool {
    d["when"] == "checkpoint" && d["cause"]["parts"].is_null()
}

/// What the plain copy of the read refused as `d` showed, in words (R2 of
/// `design/preview/refusals.md`): `the plain copy of edges.csv.gz holds 1.2 GB, more
/// than the 400 MB its plan guessed`.
fn copy(d: &Value) -> Option<String> {
    let copy = d["cause"]["copy"].as_object()?;
    Some(format!(
        "the plain copy of {} holds {}, more than the {} its plan guessed",
        copy["input"].as_str().unwrap_or_default(),
        size(figure(&copy["bytes"])),
        size(figure(&copy["guessed_bytes"]))
    ))
}

/// What the run of the refusal `d` counted at its checkpoint, in words (E10 of
/// `design/preview/explain.md`): `the forward lists of 1,134,890 nodes hold 2,987,624
/// entries`.
fn lists(d: &Value) -> Option<String> {
    let counted = &d["cause"]["counted"];
    let lists = counted["lists"].as_str().filter(|_| at_count(d))?;
    Some(format!(
        "{lists} of {} hold {}",
        self::counted(figure(&counted["nodes"]), "node", "nodes"),
        self::counted(figure(&counted["entries"]), "entry", "entries")
    ))
}

/// `text` with its first letter in capitals.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// What a refusal for a budget says the plan needs, after the operation's name
/// (`needs 238 MB on 16 threads: …`), and its budget, as `d` names them.
fn needs(d: &Value) -> (String, String) {
    let cause = &d["cause"];
    let (bytes, budget) = (figure(&d["needs_bytes"]), figure(&d["budget_bytes"]));
    let Some(named) = cause["named"].as_str() else {
        let words = if at_count(d) {
            format!("needs {}, now counted exactly", size(bytes))
        } else {
            format!(
                "needs {} on {}: {}",
                size(bytes),
                threads(figure(&cause["threads"])),
                parts_words(&cause["parts"], d)
            )
        };
        return (words, size(budget));
    };
    let (needs, budget) = apart(bytes, budget);
    let words = match named {
        "out_adjacency" => {
            format!("needs at least {needs} for its out-adjacency, now counted exactly")
        }
        "identifiers" => format!("needs at least {needs}, now its identifiers are read"),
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
    match words.split_last() {
        Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => words.concat(),
    }
}

/// `a` and `b` as sizes (§ 2.6), with as many more decimals as they need to read apart.
fn apart(a: u64, b: u64) -> (String, String) {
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
    let prefix = asked.prefix();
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
            (command.join(" "), format!("{prefix}{})", python.join(", ")))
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
        format!("{}{parameter}={py})", asked.prefix()),
    )
}

/// The call with the parameters `set` (`cause.ways[].change.parameters`), or its flag
/// left out. The `weight` of `docs/api-sketch.md` § 2.4 is spelled as each interface
/// takes it: `--no-weight` and `weight=False` for pairs.
fn instead(set: &Value, asked: PythonCall<'_>) -> (String, String) {
    let PythonCall::Call(call) = asked else {
        return (String::new(), String::new());
    };
    let flag = call.entry().flag;
    let set = set.as_object().cloned().unwrap_or_default();
    let changed: Vec<&str> = set.keys().map(String::as_str).collect();
    let mut given = python(call, &changed);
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
                format!("--{option} {}", printable(&shell_word(c))),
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
    (
        command.join(" "),
        format!("g.{}({})", call.name(), given.join(", ")),
    )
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
        "works" => format!("a budget that works for this graph ({})", on()),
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
        "largest_lists" => {
            "the size of the largest lists is known only after the identifiers".to_owned()
        }
        _ => return None,
    })
}

/// What the words of a plan's refusal are made from, beyond its document.
#[derive(Clone, Copy, Debug)]
pub struct Refused<'a> {
    /// The refusal's error document, with its words ([`refusal`]).
    pub document: &'a Value,
    /// What the other graphs and calls of the process hold, of the process's budget.
    pub held_elsewhere: Option<(u64, u64)>,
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
    let mut message = Message::new(class(&text("error")), text("message")).why(vec![text("why")]);
    if let Value::Object(keys) = d {
        for (key, value) in keys {
            if !matches!(
                key.as_str(),
                "schema" | "error" | "message" | "why" | "changed"
            ) {
                message = message.key(key, value.clone());
            }
        }
    }
    match (message.class, surface) {
        ("Unsupported", _) => {
            let reason = d["reason"].as_str().unwrap_or(&text("why")).to_owned();
            let keys = std::mem::take(&mut message.keys);
            let mut out = unsupported(surface, r.operation, r.graph, &reason, Vec::new());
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
            let lead = if let Some(seen) = lists(d).or_else(|| copy(d)) {
                format!("{}() cannot go on: {seen}, so it", r.operation)
            } else if counted {
                format!("{}() cannot go on: it", r.operation)
            } else {
                format!("{}()", r.operation)
            };
            message.headline = format!(
                "{lead} {}; the budget is {}.",
                needs(d).0,
                size(d["budget_bytes"].as_u64().unwrap_or(0))
            );
            let mut after = Vec::new();
            if let (Some(machine), true) = (machine, cause["beyond_machine"] == true) {
                after.push(format!(
                    "This machine has {} of memory in all, so no budget on it is enough.",
                    rough_size(machine)
                ));
            }
            if cause["on_disk"] == true && !counted {
                after.push("The edges stay on disk either way.".to_owned());
            }
            if let Some(held) = held_elsewhere(r.held_elsewhere) {
                after.push(held);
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
