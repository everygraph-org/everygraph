// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text the package prints and its exceptions say, from the renderer the command
//! line shares (`everygraph_host::render`, `docs/ux-contract.md` H-0), in the Python
//! surface and the `plain` rendering, and the sizes the package reads and writes.

use everygraph_host::explain;
use everygraph_host::message::{self as catalogue, Call, LastLine, Shortfall, Warning};
use everygraph_host::progress::{FromDisk, Reached};
use everygraph_host::render::{Event, MadeReport, Surface, render};
use everygraph_host::text::{self, Style, WIDTH};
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
/// plan block.
#[pyfunction]
pub(crate) fn plan_text(document: &str, long: bool) -> PyResult<String> {
    let document = json(document)?;
    Ok(python(&[Event::Plan {
        document: &document,
        long,
    }]))
}

/// The `needs` line of the plan document `document`, of a build planned again.
#[pyfunction]
pub(crate) fn needs_text(document: &str) -> PyResult<String> {
    Ok(python(&[Event::Needs(&json(document)?)]))
}

/// Whether the operation of the plan document `document` is long
/// (`everygraph_host::render::long`): its plan block and phase lines are printed.
#[pyfunction]
pub(crate) fn long(document: &str) -> PyResult<bool> {
    Ok(everygraph_host::render::long(&json(document)?))
}

/// The line of a phase that ended: done in `seconds`, or kept when `None`.
#[pyfunction]
#[pyo3(signature = (name, detail, seconds))]
pub(crate) fn phase_line(name: &str, detail: &str, seconds: Option<f64>) -> String {
    python(&[Event::Phase {
        name,
        detail,
        seconds,
    }])
}

/// How far a running phase is, as its event and its line on a terminal say it: its
/// `fraction`, `pass`, `rate`, `eta_seconds`, and the line, of `unit`, `done` of `total`,
/// and `items` for the rate, in `seconds`; and of a run that reads its file again, what it has
/// read `from_disk` and the bytes of the edges.
#[pyfunction]
#[pyo3(signature = (name, unit, done, total, items, seconds, from_disk=None))]
pub(crate) fn running(
    name: &str,
    unit: &str,
    done: f64,
    total: Option<f64>,
    items: f64,
    seconds: f64,
    from_disk: Option<(u64, u64)>,
) -> Running {
    let reached = Reached {
        unit,
        done,
        total,
        items,
        seconds,
        from_disk: from_disk.map(|(read, edges)| FromDisk { read, edges }),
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

/// The bytes that the process has read from the disk so far, where the system says.
#[pyfunction]
pub(crate) fn disk_read() -> Option<u64> {
    everygraph_io::disk_read()
}

/// What clears the running line, before other text takes its place.
#[pyfunction]
pub(crate) fn redrawn() -> String {
    python(&[Event::Redrawn])
}

/// The stop block of the `stopped` object of a stop event.
#[pyfunction]
pub(crate) fn stop_text(stopped: &str, written: &str) -> PyResult<String> {
    let stopped = json(stopped)?;
    Ok(python(&[Event::Stopped {
        stopped: &stopped,
        written,
    }]))
}

/// The text of an exception from its error document, with no line end after its last line,
/// which says what was `kept`, or that nothing was written, or nothing changed.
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

/// A warning as Python has it: the keys of its event, as a document, and its text, on one
/// line with no line end.
pub(crate) fn warning(warning: &Warning) -> (String, String) {
    let text = python(&[Event::Warning(warning)]);
    let document = warning.document().to_string();
    (document, text.trim_end_matches('\n').to_owned())
}

/// The format of a graph file that this version opened, and what to expect of it.
#[pyfunction]
pub(crate) fn format_of_file() -> String {
    everygraph_host::text::format_of_file()
}

/// What a read made: its name, its facts, its time, what was dropped and what was changed
/// (`everygraph_host::render::changes`), what was merged, and the graph file it can be
/// opened from again.
#[pyfunction]
#[pyo3(signature = (name, facts, seconds, changes, merged, file))]
pub(crate) fn made_text(
    name: String,
    facts: Vec<String>,
    seconds: f64,
    changes: (Vec<String>, Vec<String>),
    merged: u64,
    file: Option<String>,
) -> String {
    let (dropped, notes) = changes;
    let made = MadeReport {
        name,
        facts,
        seconds,
        dropped,
        notes,
        merged,
        file,
        ..MadeReport::default()
    };
    python(&[Event::Made(&made)])
}

/// `n` and its noun, singular for one.
#[pyfunction]
pub(crate) fn counted(n: u64, one: &str, many: &str) -> String {
    text::counted(n, one, many)
}

/// An exact size or a budget.
#[pyfunction]
pub(crate) fn size(bytes: u64) -> String {
    text::size(bytes)
}

/// The words of the column that weighs the pairs.
#[pyfunction]
pub(crate) fn weighted_by(column: &str) -> String {
    explain::weighted_by(column)
}

/// A duration.
#[pyfunction]
pub(crate) fn duration(seconds: f64) -> String {
    text::duration(seconds)
}

/// The bytes of a size as it is typed, or `None`.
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
    // An error that brings its document has it from where it was met; a plan's refusal is
    // worded here.
    if let (false, Some(document)) = (class == "Refusal", f["document"].as_str()) {
        return Ok(document.to_owned());
    }
    let text = |key: &str| f[key].as_str().unwrap_or_default().to_owned();
    let bytes = |key: &str| f[key].as_u64().unwrap_or(0);
    let call = Call(call.to_owned());
    let subject = format!("{operation}()");
    let shortfall = Shortfall {
        subject: &subject,
        step: &text("step"),
        needs: bytes("needs_bytes"),
        available: bytes("available_bytes"),
        budget: bytes("budget_bytes"),
        machine,
        scratch_in_memory: bytes("scratch_in_memory") != 0,
        when: f["when"].as_str(),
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
                operation,
                graph,
            };
            catalogue::refused(Surface::Python, &refused)
        }
        ("InsufficientBudget", Some("process")) => catalogue::process(&shortfall),
        ("InsufficientBudget", Some("overrun")) => catalogue::overrun(
            Surface::Python,
            &Shortfall {
                step: f["operation"].as_str().unwrap_or(operation),
                ..shortfall
            },
            f["counted_bytes"].as_u64().map(|bytes| catalogue::Counted {
                bytes,
                by_wrong_statistics: f["by_wrong_statistics"] == 1,
            }),
            f["path"].as_str(),
            &call,
        ),
        ("InsufficientBudget", Some("not_given")) => {
            let step = f["operation"].as_str().unwrap_or(operation);
            let asked = (shortfall.step, shortfall.needs);
            catalogue::not_given(Surface::Python, (&subject, step), asked, shortfall.budget)
        }
        ("InsufficientBudget", _) => catalogue::budget(&shortfall, &call),
        ("CorruptFile", _) => {
            let path = f["path"].as_str();
            let named = path.unwrap_or("the graph");
            let mut message = catalogue::corrupt(named, &text("why"), f["section"].as_str());
            if path.is_none() {
                message.keys.remove("path");
            }
            message
        }
        ("OutputExists", _) => {
            catalogue::output_exists(&text("path"), text("holds") == "other graph", &call)
        }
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

/// The [`warning`] that a result could not be kept in `file`, for `why`.
#[pyfunction]
pub(crate) fn unkept(file: &str, why: String) -> (String, String) {
    warning(&catalogue::unkept(Surface::Python, file, why))
}

/// The one of `names` that `asked` was meant to be, if one is near.
#[pyfunction]
pub(crate) fn nearest(asked: &str, names: Vec<String>) -> Option<String> {
    let near = everygraph_engine::nearest::nearest(asked, names.iter().map(String::as_str));
    near.map(str::to_owned)
}

/// The budget that one of `bytes` is on a machine of `total`, or `None` above it.
#[pyfunction]
pub(crate) fn budget_on_machine(bytes: u64, total: u64) -> Option<u64> {
    everygraph_host::budget::on_machine(bytes, total)
}

/// The error document of a budget of `bytes`, given as `given`, above the machine's
/// `total`, with what is `free` now and the `default` budget.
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
