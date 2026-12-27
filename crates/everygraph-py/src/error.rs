// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors of the engine, as `NativeError(class, fields)`: the class of
//! `docs/api-sketch.md` § 2.7 and the facts its message is made from. Every message comes
//! from the catalogue the command line shares (`text::message`). Errors of the operating
//! system are raised as Python's own `OSError` subclasses, by their kind
//! (`docs/api-sketch.md` § 2.7).

use std::path::Path;

use everygraph_core::{InsufficientBudget, MemoryError};
use everygraph_ingest::build::BuildError;
use everygraph_ingest::graph::OpenError;
use everygraph_ingest::ids::DictionaryError;
use everygraph_ingest::native::WriteError;
use everygraph_ingest::text::{Format, TextError};
use everygraph_kernels::edge_map::Error as KernelError;
use pyo3::exceptions::{PyException, PyOSError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

pyo3::create_exception!(
    _native,
    NativeError,
    PyException,
    "An engine error: (class, fields)."
);

/// One field of an error.
pub(crate) enum Value {
    Text(String),
    Texts(Vec<String>),
    Count(u64),
    /// Invalid rows: file, line, problem, column, excerpt (the `problems` of
    /// `docs/ux-contract.md` § 6.1).
    Problems(Vec<(String, u64, String, Option<String>, String)>),
}

/// An error class and its facts.
pub(crate) struct Failure {
    class: &'static str,
    fields: Vec<(&'static str, Value)>,
}

impl Failure {
    pub(crate) fn new(class: &'static str) -> Self {
        Self {
            class,
            fields: Vec::new(),
        }
    }

    pub(crate) fn with(mut self, key: &'static str, value: Value) -> Self {
        self.fields.push((key, value));
        self
    }

    pub(crate) fn text(self, key: &'static str, value: impl ToString) -> Self {
        self.with(key, Value::Text(value.to_string()))
    }

    pub(crate) fn count(self, key: &'static str, value: u64) -> Self {
        self.with(key, Value::Count(value))
    }

    /// The Python exception.
    pub(crate) fn into_err(self, py: Python<'_>) -> PyErr {
        let class = self.class;
        match self.fields(py) {
            Ok(fields) => NativeError::new_err((class, fields.unbind())),
            Err(e) => e,
        }
    }

    fn fields(self, py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
        let fields = PyDict::new(py);
        for (key, value) in self.fields {
            match value {
                Value::Text(t) => fields.set_item(key, t)?,
                Value::Texts(t) => fields.set_item(key, t)?,
                Value::Count(c) => fields.set_item(key, c)?,
                Value::Problems(rows) => {
                    let rows = rows
                        .into_iter()
                        .map(|(file, line, problem, column, excerpt)| {
                            let row = PyDict::new(py);
                            row.set_item("file", file)?;
                            row.set_item("line", line)?;
                            row.set_item("problem", problem)?;
                            row.set_item("column", column)?;
                            row.set_item("excerpt", excerpt)?;
                            Ok(row)
                        });
                    fields.set_item(key, rows.collect::<PyResult<Vec<_>>>()?)?;
                }
            }
        }
        Ok(fields)
    }
}

/// What a planned operation can fail with: an engine error, or one of the system.
pub(crate) enum Fail {
    Engine(Failure),
    Os(std::io::Error, String),
}

impl Fail {
    /// The same failure once the call's work has begun: a refusal for memory is then at a
    /// checkpoint (`docs/ux-contract.md` P-22).
    pub(crate) fn begun(self) -> Self {
        match self {
            Self::Engine(f) if f.class == "InsufficientBudget" => {
                f.text("when", "checkpoint").into()
            }
            other => other,
        }
    }

    /// The same failure, whose last line says what was `kept` for the same call again
    /// (`docs/ux-contract.md` C-8).
    pub(crate) fn kept(self, line: Option<String>) -> Self {
        match (self, line) {
            (Self::Engine(f), Some(line)) => f.text("kept_line", line).into(),
            (other, _) => other,
        }
    }

    pub(crate) fn into_err(self, py: Python<'_>) -> PyErr {
        match self {
            Self::Engine(f) => f.into_err(py),
            Self::Os(e, path) => {
                let err = PyErr::from(system(e));
                let message = format!("{path}: {}", err.value(py));
                match err.get_type(py).call1((message,)) {
                    Ok(value) => PyErr::from_value(value),
                    Err(_) => PyOSError::new_err(path),
                }
            }
        }
    }
}

impl From<Failure> for Fail {
    fn from(f: Failure) -> Self {
        Self::Engine(f)
    }
}

/// A step that the budget `budget` cannot hold.
pub(crate) fn budget(refused: &InsufficientBudget, budget: u64) -> Failure {
    Failure::new("InsufficientBudget")
        .text("step", refused.purpose)
        .count("needs_bytes", refused.needed)
        .count("available_bytes", refused.available)
        .count("budget_bytes", budget)
}

fn memory(e: MemoryError, budget_bytes: u64) -> Failure {
    match e {
        MemoryError::Budget(refused) => budget(&refused, budget_bytes),
        other => Failure::new("EverygraphError").text("message", other),
    }
}

/// `e` with the kind of the first error of its chain of causes whose kind says more
/// than `Other`, so that Python raises its own subclass of `OSError`
/// (`FileNotFoundError`, `PermissionError`, …), whatever wrapped it.
fn system(e: std::io::Error) -> std::io::Error {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(&e);
    while let Some(err) = next {
        next = match err.downcast_ref::<std::io::Error>() {
            Some(io) if io.kind() != std::io::ErrorKind::Other => {
                return std::io::Error::new(io.kind(), e.to_string());
            }
            Some(io) => io
                .get_ref()
                .map(|inner| inner as &(dyn std::error::Error + 'static)),
            None => err.source(),
        };
    }
    e
}

/// `input` is a Parquet file, which a read does not take yet.
pub(crate) fn parquet(input: &Path) -> Fail {
    Failure::new("Unsupported")
        .text("kind", "parquet")
        .text("file", input.display().to_string())
        .into()
}

/// A failure of the text reader on `input`, which reads within `budget_bytes`.
pub(crate) fn text(input: &Path, budget_bytes: u64, e: TextError) -> Fail {
    let file = input.display().to_string();
    match e {
        TextError::Budget(refused) => budget(&refused, budget_bytes).into(),
        TextError::Read(cause) => Fail::Os(std::io::Error::other(cause), file),
        TextError::InvalidRows(summary) => {
            let problems = summary
                .problems
                .iter()
                .map(|p| {
                    let excerpt = String::from_utf8_lossy(&p.excerpt).into_owned();
                    (
                        file.clone(),
                        p.line,
                        p.to_string(),
                        p.column.clone(),
                        excerpt,
                    )
                })
                .collect();
            Failure::new("InvalidInput")
                .text("kind", "rows")
                .text("file", file)
                .with("problems", Value::Problems(problems))
                .count("invalid_rows", summary.invalid_rows)
                .count("rows_checked", summary.lines)
                .count("zero_rows", summary.leading_zeros.rows)
                .count("zero_identifiers", summary.leading_zeros.identifiers)
                .into()
        }
        TextError::Format(Format::MatrixMarket) => Failure::new("InvalidInput")
            .text("kind", "matrix market")
            .text("file", file)
            .text("reason", &e)
            .into(),
        TextError::Format(Format::TwoKinds) => Failure::new("InvalidInput")
            .text("kind", "two kinds")
            .text("file", file)
            .text("reason", &e)
            .into(),
        TextError::UnknownColumn {
            ref name,
            ref header,
        } => Failure::new("InvalidInput")
            .text("file", file)
            .text("column", name)
            .text("header", header.join(", "))
            .text("reason", &e)
            .into(),
        TextError::NoHeader { ref name } => Failure::new("InvalidInput")
            .text("file", file)
            .text("column", name)
            .text("reason", &e)
            .into(),
        TextError::BeyondColumns { position, .. } => Failure::new("InvalidInput")
            .text("kind", "short header")
            .text("file", file)
            .text("column", format!("column {position}"))
            .text("reason", &e)
            .into(),
        other => Failure::new("InvalidInput")
            .text("file", file)
            .text("reason", other)
            .into(),
    }
}

/// A failure of the build of `input` under `budget`; `in_memory` says that its scratch is
/// held there (P-18).
pub(crate) fn write(input: &Path, budget_bytes: u64, in_memory: bool, e: WriteError) -> Fail {
    match e {
        WriteError::Io { path, error } => Fail::Os(error, path.display().to_string()),
        WriteError::Build(e) => build(input, budget_bytes, in_memory, e),
        WriteError::Withdrawn => Failure::new("EverygraphError")
            .text("message", "Stopped.")
            .into(),
    }
}

/// A reservation that the ledger refused is a refusal at a checkpoint: the build has
/// started (`docs/ux-contract.md` P-22).
fn build(input: &Path, budget_bytes: u64, in_memory: bool, e: BuildError) -> Fail {
    match e {
        BuildError::Budget(refused)
        | BuildError::Text(TextError::Budget(refused))
        | BuildError::Memory(MemoryError::Budget(refused)) => (budget(&refused, budget_bytes)
            .text("kind", "overrun"))
        .text("operation", "ingest")
        .count("scratch_in_memory", in_memory.into())
        .into(),
        BuildError::Text(e) => text(input, budget_bytes, e),
        BuildError::Memory(e) => memory(e, budget_bytes).into(),
        BuildError::InputChanged => Failure::new("InvalidInput")
            .text("kind", "changed")
            .text("file", input.display())
            .into(),
        BuildError::InvalidKeys(keys) => Failure::new("InvalidInput")
            .text("kind", "keys")
            .text("file", input.display())
            .with(
                "examples",
                Value::Texts(keys.first.iter().map(|k| k.key.clone()).collect()),
            )
            .count("invalid_rows", keys.count)
            .into(),
        BuildError::Scratch(e) | BuildError::ScratchRead(e) => {
            Fail::Os(e, "the scratch files".into())
        }
        BuildError::ColumnClash(name) => Failure::new("InvalidInput")
            .text("kind", "clash")
            .text("file", input.display())
            .text("column", name)
            .into(),
        BuildError::Format(e) => Failure::new("CorruptFile").text("why", e).into(),
        BuildError::Container(e) => Failure::new("CorruptFile").text("why", e).into(),
        other => Failure::new("EverygraphError")
            .text("message", format!("The build failed: {other}."))
            .into(),
    }
}

/// A graph file that cannot be opened.
pub(crate) fn open(path: &Path, e: OpenError, budget_bytes: u64) -> Fail {
    match e {
        OpenError::Read(e) => Fail::Os(std::io::Error::other(e), path.display().to_string()),
        OpenError::Budget(refused) => budget(&refused, budget_bytes).into(),
        OpenError::Corrupt { section, what } => {
            let f = Failure::new("CorruptFile")
                .text("path", path.display())
                .text("why", what);
            match section {
                Some(s) => f.text("section", s).into(),
                None => f.into(),
            }
        }
        other => Failure::new("CorruptFile")
            .text("path", path.display())
            .text("why", other)
            .into(),
    }
}

/// A dictionary that fails.
pub(crate) fn dictionary(e: DictionaryError, budget_bytes: u64) -> Failure {
    match e {
        DictionaryError::Budget(refused) => budget(&refused, budget_bytes),
        other => Failure::new("CorruptFile")
            .text("section", "ids")
            .text("why", other),
    }
}

/// A kernel that fails, in `operation`.
pub(crate) fn kernel(operation: &str, e: KernelError, budget_bytes: u64) -> Failure {
    match e {
        KernelError::Memory(e) => memory(e, budget_bytes),
        e @ (KernelError::Decode(_) | KernelError::Format(_) | KernelError::Target { .. }) => {
            Failure::new("CorruptFile")
                .text("section", "adjacency.out")
                .text("why", e)
        }
        other => Failure::new("EverygraphError")
            .text("message", format!("{operation}() failed: {other}.")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use everygraph_core::{InsufficientBudget, MemoryError};
    use everygraph_ingest::build::BuildError;
    use everygraph_ingest::native::WriteError;
    use everygraph_ingest::text::TextError;

    use super::{Fail, Value};

    /// Memory refused to a read raises `InsufficientBudget` with the read's budget. To
    /// its text reader before any work it says nothing of when. To its build, in every
    /// error that carries it, it is a run past its plan, of the operation `ingest`; and
    /// to what else a read does once it has begun, a refusal at a checkpoint (P-22).
    #[test]
    fn memory_refused_to_a_read_says_whether_its_work_had_begun() {
        let refused = InsufficientBudget::new("layout sample", 3_000_000, 1_000_000);
        let input = Path::new("edges.csv.zst");
        let build = |e| super::write(input, 20_000_000, false, WriteError::Build(e));
        let text = || super::text(input, 20_000_000, TextError::Budget(refused));
        for (fail, key, value) in [
            (text(), "when", None),
            (text().begun(), "when", Some("checkpoint")),
            (build(BuildError::Budget(refused)), "kind", Some("overrun")),
            (
                build(BuildError::Text(TextError::Budget(refused))),
                "kind",
                Some("overrun"),
            ),
            (
                build(BuildError::Memory(MemoryError::Budget(refused))),
                "kind",
                Some("overrun"),
            ),
        ] {
            let Fail::Engine(failure) = fail else {
                panic!("an operating-system error");
            };
            assert_eq!(failure.class, "InsufficientBudget");
            let field = |key| failure.fields.iter().find(|(k, _)| *k == key);
            assert!(matches!(
                field("budget_bytes"),
                Some((_, Value::Count(20_000_000)))
            ));
            let said = |key| match field(key) {
                Some((_, Value::Text(t))) => Some(t.as_str()),
                _ => None,
            };
            assert_eq!(said(key), value);
            let overrun = said("kind").is_some();
            assert_eq!(said("operation"), overrun.then_some("ingest"));
        }
    }
}
