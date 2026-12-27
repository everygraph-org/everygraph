// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text the package prints and its exceptions say, from the renderer the command
//! line shares (`everygraph_host::render`, `docs/ux-contract.md` H-0), in the Python
//! surface and the `plain` rendering, and the sizes the package reads and writes.

use everygraph_host::explain;
use everygraph_host::message::{self as catalogue, Call, LastLine, Problem, Shortfall, Way};
use everygraph_host::progress::Reached;
use everygraph_host::render::{Event, MadeReport, Surface, render};
use everygraph_host::text::{self, Style, WIDTH};
use everygraph_ingest::text::LeadingZeros;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::Value;

/// The text of `events` as Python prints it.
pub(crate) fn python(events: &[Event<'_>]) -> String {
    render(events, Surface::Python, Style::PLAIN, WIDTH)
}

fn json(text: &str) -> PyResult<Value> {
    serde_json::from_str(text).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// The headline of an operation on a graph from its plan document, and with `long` its
/// plan block (§ 3.4).
#[pyfunction]
pub(crate) fn plan_text(document: &str, long: bool) -> PyResult<String> {
    let document = json(document)?;
    Ok(python(&[Event::Plan {
        document: &document,
        long,
    }]))
}

/// Whether the operation of the plan document `document` is long (P-3,
/// `everygraph_host::render::long`): its plan block and phase lines are printed.
#[pyfunction]
pub(crate) fn long(document: &str) -> PyResult<bool> {
    Ok(everygraph_host::render::long(&json(document)?))
}

/// The line of a phase that ended: done in `seconds`, or kept when `None` (§ 4.2).
#[pyfunction]
#[pyo3(signature = (name, detail, seconds))]
pub(crate) fn phase_line(name: &str, detail: &str, seconds: Option<f64>) -> String {
    python(&[Event::Phase {
        name,
        detail,
        seconds,
    }])
}

/// How far a running phase is, as its event (§ 4.6) and its line on a terminal say it:
/// its `fraction`, `pass`, `rate`, `eta_seconds`, and the line, of `unit`, `done` of
/// `total`, and `items` for the rate, in `seconds`.
#[pyfunction]
#[pyo3(signature = (name, unit, done, total, items, seconds))]
pub(crate) fn running(
    name: &str,
    unit: &str,
    done: f64,
    total: Option<f64>,
    items: f64,
    seconds: f64,
) -> Running {
    let reached = Reached {
        unit,
        done,
        total,
        items,
        seconds,
    };
    (
        reached.fraction(),
        reached.pass(),
        reached.rate(),
        reached.seconds_left(),
        python(&[Event::Redrawn, Event::Running { name, reached }]),
    )
}

/// What [`running`] gives: the pass is its index and how many there are.
type Running = (
    Option<f64>,
    Option<(f64, Option<f64>)>,
    Option<f64>,
    Option<f64>,
    String,
);

/// What clears the running line, before other text takes its place.
#[pyfunction]
pub(crate) fn redrawn() -> String {
    python(&[Event::Redrawn])
}

/// The stop block of the `stopped` object of a stop event (§ 5.4).
#[pyfunction]
pub(crate) fn stop_text(stopped: &str, written: &str) -> PyResult<String> {
    let stopped = json(stopped)?;
    Ok(python(&[Event::Stopped {
        stopped: &stopped,
        written,
    }]))
}

/// The text of an exception from its error document (M-3), with no line end after its
/// last line, which says what was `kept`, or that nothing was written, or nothing changed.
#[pyfunction]
#[pyo3(signature = (document, written, kept=None))]
pub(crate) fn error_text(document: &str, written: bool, kept: Option<String>) -> PyResult<String> {
    let document = json(document)?;
    let left = match kept {
        Some(line) => LastLine::Kept(line),
        None if written => LastLine::Written,
        None => LastLine::Changed,
    };
    let text = python(&[Event::Error {
        document: &document,
        left: &left,
    }]);
    Ok(text.trim_end_matches('\n').to_owned())
}

/// The text of a warning (§ 6.2), on one line with no line end.
#[pyfunction]
pub(crate) fn warning_text(message: &str, why: &str, continuing: &str) -> String {
    let ways: [Way; 0] = [];
    let text = python(&[Event::Warning {
        message,
        why,
        ways: &ways,
        continuing,
    }]);
    text.trim_end_matches('\n').to_owned()
}

/// What a read made (G-11): its name, its facts, its time, what was dropped and merged,
/// and the graph file it can be opened from again.
#[pyfunction]
#[pyo3(signature = (name, facts, seconds, dropped, merged, file))]
pub(crate) fn made_text(
    name: String,
    facts: Vec<String>,
    seconds: f64,
    dropped: Vec<String>,
    merged: u64,
    file: Option<String>,
) -> String {
    let made = MadeReport {
        name,
        facts,
        seconds,
        dropped,
        merged,
        file,
    };
    python(&[Event::Made(&made)])
}

/// `n` and its noun, singular for one.
#[pyfunction]
pub(crate) fn counted(n: u64, one: &str, many: &str) -> String {
    text::counted(n, one, many)
}

/// An exact size or a budget (§ 2.6).
#[pyfunction]
pub(crate) fn size(bytes: u64) -> String {
    text::size(bytes)
}

/// The words of the column that weighs the pairs (`design/DECISIONS.md`).
#[pyfunction]
pub(crate) fn weighted_by(column: &str) -> String {
    explain::weighted_by(column)
}

/// A duration (§ 2.6).
#[pyfunction]
pub(crate) fn duration(seconds: f64) -> String {
    text::duration(seconds)
}

/// The bytes of a size as it is typed (`docs/api-sketch.md` § 2.3), or `None`.
#[pyfunction]
pub(crate) fn parse_size(text: &str) -> Option<u64> {
    text::parse_size(text)
}

/// The error document of an engine error `class` with its `fields`
/// (`NativeError(class, fields)`, `Refusal` for a plan's refusal) from the catalogue the
/// command line shares, for the call `call` of `operation` on `graph` (the name the
/// messages give it) on a machine of `machine` bytes.
#[pyfunction]
#[pyo3(signature = (class, fields, operation, call, graph, machine))]
pub(crate) fn message(
    class: &str,
    fields: &str,
    operation: &str,
    call: &str,
    graph: &str,
    machine: Option<u64>,
) -> PyResult<String> {
    let f = json(fields)?;
    let text = |key: &str| f[key].as_str().unwrap_or_default().to_owned();
    let bytes = |key: &str| f[key].as_u64().unwrap_or(0);
    let call = Call(call.to_owned());
    let held = f["held_elsewhere_bytes"]
        .as_u64()
        .map(|held| (held, bytes("process_budget_bytes")));
    let subject = format!("{operation}()");
    let shortfall = Shortfall {
        subject: &subject,
        step: &text("step"),
        needs: bytes("needs_bytes"),
        available: bytes("available_bytes"),
        budget: bytes("budget_bytes"),
        machine,
        scratch_in_memory: bytes("scratch_in_memory") != 0,
        held_elsewhere: held,
        when: f["when"].as_str(),
        default: None,
    };
    let message = match (class, f["kind"].as_str()) {
        ("Refusal", _) => {
            let mut document = json(&text("document"))?;
            // The engine's verdicts on the disk and the machine, which the fields may
            // give beside the document, stand for its own.
            for key in ["on_disk", "beyond_machine"] {
                if let Some(verdict) = f[key].as_u64() {
                    document["cause"][key] = (verdict != 0).into();
                }
            }
            let refused = catalogue::Refused {
                document: &document,
                held_elsewhere: held,
                operation,
                graph,
            };
            catalogue::refused(Surface::Python, &refused)
        }
        ("InsufficientBudget", Some("process")) => catalogue::process(Surface::Python, &shortfall),
        ("InsufficientBudget", Some("overrun")) => catalogue::overrun(
            Surface::Python,
            &Shortfall {
                step: f["operation"].as_str().unwrap_or(operation),
                ..shortfall
            },
            f["counted_bytes"].as_u64(),
            f["path"].as_str(),
            &call,
        ),
        ("InsufficientBudget", _) => catalogue::budget(Surface::Python, &shortfall, &call),
        ("CorruptFile", _) => {
            let path = f["path"].as_str().unwrap_or("the graph");
            catalogue::corrupt(path, &text("why"), f["section"].as_str())
        }
        ("OutputExists", _) => {
            catalogue::output_exists(&text("path"), text("holds") == "other graph", &call)
        }
        ("InvalidInput", Some("rows")) => {
            let problems: Vec<Problem> = f["problems"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| Problem {
                    line: p["line"].as_u64().unwrap_or(0),
                    problem: p["problem"].as_str().unwrap_or_default().to_owned(),
                    column: p["column"].as_str().map(str::to_owned),
                    excerpt: p["excerpt"].as_str().unwrap_or_default().to_owned(),
                })
                .collect();
            let (invalid, lines) = (bytes("invalid_rows"), bytes("rows_checked"));
            let zeros = LeadingZeros {
                rows: bytes("zero_rows"),
                identifiers: bytes("zero_identifiers"),
            };
            catalogue::invalid_rows(&text("file"), &problems, invalid, lines, zeros, &call)
        }
        ("InvalidInput", Some("matrix market")) => {
            catalogue::matrix_market(&text("file"), &text("reason"))
        }
        ("InvalidInput", Some("two kinds")) => catalogue::two_kinds(&text("file"), &text("reason")),
        ("InvalidInput", Some("changed")) => catalogue::changed(&text("file")),
        ("InvalidInput", Some("keys")) => {
            let examples: Vec<String> = f["examples"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|k| k.as_str().map(str::to_owned))
                .collect();
            catalogue::invalid_keys(&text("file"), &examples, bytes("invalid_rows"), &call)
        }
        ("InvalidInput", Some("clash")) => {
            catalogue::column_clash(&text("file"), &text("column"), &call)
        }
        ("InvalidInput", Some("short header")) => {
            catalogue::short_header(&text("file"), &text("reason"), &text("column"))
        }
        ("InvalidInput", _) if f["column"].is_string() => catalogue::unknown_column(
            &text("file"),
            &text("reason"),
            &text("column"),
            f["header"].as_str(),
        ),
        ("InvalidInput", _) => catalogue::unreadable(&text("file"), &text("reason")),
        ("Unsupported", Some("parquet")) => catalogue::parquet(Surface::Python, &text("file")),
        ("Unsupported", _) => catalogue::unsupported(
            Surface::Python,
            operation,
            graph,
            &text("reason"),
            Vec::new(),
        ),
        ("UnknownNode", _) => {
            let of = f["given"].as_u64().map(|given| (bytes("unknown"), given));
            catalogue::unknown_node(&text("node"), graph, of)
        }
        ("EverygraphError", Some("busy")) => catalogue::busy(),
        _ => catalogue::internal(&text("message")),
    };
    Ok(message.document().to_string())
}

/// What the warning that a result could not be kept in `file`, for `why`, says, and what
/// happens now (§ 6.2).
#[pyfunction]
pub(crate) fn unkept(file: &str, why: &str) -> (String, &'static str) {
    catalogue::unkept(Surface::Python, file, why)
}

/// The error document of a budget of `bytes`, given as `given`, above the machine's
/// `total` (P-16), with what is `free` now and the `default` budget.
#[pyfunction]
pub(crate) fn budget_above_machine(
    given: &str,
    bytes: u64,
    total: u64,
    free: u64,
    default: u64,
) -> String {
    catalogue::budget_above_machine(given, bytes, total, free, default)
        .document()
        .to_string()
}
