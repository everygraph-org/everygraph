// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors of the engine, as `NativeError(class, fields)`: the class of
//! `docs/api-sketch.md` § 2.7 and the facts its message is made from. Every message comes
//! from the catalogue the command line shares (`text::message`). Errors of the operating
//! system are raised as Python's own `OSError` subclasses, by their kind
//! (`docs/api-sketch.md` § 2.7).

use std::path::Path;
use std::sync::Arc;

use everygraph_core::{InsufficientBudget, MemoryError, ReadError};
use everygraph_format::container::ContainerError;
use everygraph_host::build::{Asked, unread};
use everygraph_host::message::{self, Message, Written};
use everygraph_ingest::build::BuildError;
use everygraph_ingest::graph::OpenError;
use everygraph_ingest::ids::DictionaryError;
use everygraph_ingest::native::WriteError;
use everygraph_ingest::text::TextError;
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
    Count(u64),
}

/// An error class and its facts.
pub(crate) struct Failure {
    pub(crate) class: &'static str,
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
                Value::Count(c) => fields.set_item(key, c)?,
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
                // As on the engine's errors. With `filename` set and no number of the system,
                // Python would write `[Errno None] None` in the place of the text.
                let named = err.get_type(py).call1((message,)).and_then(|value| {
                    value.setattr("path", &path)?;
                    Ok(value)
                });
                match named {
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

pub(crate) fn memory(e: MemoryError, budget_bytes: u64) -> Failure {
    match e {
        MemoryError::Budget(refused) => budget(&refused, budget_bytes),
        // Within the budget, by the system.
        MemoryError::AllocationFailed { purpose, bytes } => Failure::new("InsufficientBudget")
            .text("kind", "not_given")
            .text("step", purpose)
            .count("needs_bytes", bytes)
            .count("budget_bytes", budget_bytes),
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

/// The error of the system on `path`, which `step` writes: the refusal of its disk when that is
/// full.
pub(crate) fn unwritten(step: &str, path: &Path, e: std::io::Error) -> Fail {
    match message::disk_full(step, Written::File(path), &e) {
        Some(full) => document(&full),
        None => Fail::Os(e, path.display().to_string()),
    }
}

/// The error `message` of the catalogue, whose document both surfaces have as it is.
pub(crate) fn document(message: &Message) -> Fail {
    Failure::new(message.class)
        .text("document", message.document())
        .into()
}

/// A failure of the build that was `asked` for under `budget`; `scratch` is the folder of its
/// scratch files, and whether memory holds it (P-18).
pub(crate) fn write(
    asked: &Asked,
    budget_bytes: u64,
    scratch: (&Path, bool),
    e: WriteError,
) -> Fail {
    match e {
        WriteError::Io { path, error } => unwritten("ingest", &path, error),
        WriteError::Build(e) => build(asked, budget_bytes, Some(scratch), e),
        WriteError::Withdrawn => Failure::new("EverygraphError")
            .text("message", "Stopped.")
            .into(),
    }
}

/// A reservation that the ledger refused is a refusal at a checkpoint: the build has
/// started (`docs/ux-contract.md` P-22).
pub(crate) fn build(
    asked: &Asked,
    budget_bytes: u64,
    scratch: Option<(&Path, bool)>,
    e: BuildError,
) -> Fail {
    if let Some(message) = message::invalid_input(&e, asked, budget_bytes) {
        return document(&message);
    }
    let e = match unread(e, asked) {
        Ok((path, e)) => return Fail::Os(e, path.display().to_string()),
        Err(e) => e,
    };
    match e {
        BuildError::Budget(refused)
        | BuildError::Text(TextError::Budget(refused))
        | BuildError::Memory(MemoryError::Budget(refused)) => (budget(&refused, budget_bytes)
            .text("kind", "overrun"))
        .text("operation", "ingest")
        .count(
            "scratch_in_memory",
            scratch.is_some_and(|(_, in_memory)| in_memory).into(),
        )
        .into(),
        BuildError::Memory(e) => memory(e, budget_bytes).text("operation", "ingest").into(),
        BuildError::Scratch(e) | BuildError::ScratchRead(e) => {
            let folder = scratch.map(|(folder, _)| folder);
            let full = folder.and_then(|at| message::disk_full("ingest", Written::Scratch(at), &e));
            match (full, folder) {
                (Some(full), _) => document(&full),
                (None, Some(folder)) => Fail::Os(e, folder.display().to_string()),
                (None, None) => Fail::Os(e, "the scratch files".into()),
            }
        }
        BuildError::Format(e) => Failure::new("CorruptFile").text("why", e).into(),
        BuildError::Container(e) => Failure::new("CorruptFile").text("why", e).into(),
        other => Failure::new("EverygraphError")
            .text("message", format!("The build failed: {other}."))
            .into(),
    }
}

/// A graph, of the file at `path` if it is in one, that is damaged, as `why` says.
pub(crate) fn corrupt(path: Option<&Path>, why: impl ToString) -> Failure {
    let f = Failure::new("CorruptFile").text("why", why);
    match path {
        Some(path) => f.text("path", path.display()),
        None => f,
    }
}

/// [`corrupt`] in `section`, whose bytes are not those that were written.
fn damaged(path: Option<&Path>, section: Arc<str>) -> Failure {
    let f = |e: ReadError| corrupt(path, e);
    f(ReadError::Damaged {
        section: Arc::clone(&section),
    })
    .text("section", section)
}

/// A graph file that cannot be opened.
pub(crate) fn open(path: &Path, e: OpenError, budget_bytes: u64) -> Fail {
    match e {
        OpenError::Read(ReadError::Damaged { section }) => damaged(Some(path), section).into(),
        OpenError::Read(e) => Fail::Os(std::io::Error::other(e), path.display().to_string()),
        OpenError::Budget(refused) => budget(&refused, budget_bytes).into(),
        OpenError::Corrupt { section, what } => {
            let f = corrupt(Some(path), what);
            match section {
                Some(s) => f.text("section", s).into(),
                None => f.into(),
            }
        }
        other => corrupt(Some(path), other).into(),
    }
}

/// The dictionary of the graph of the file at `path`, if it is in one, that fails.
pub(crate) fn dictionary(path: Option<&Path>, e: DictionaryError, budget_bytes: u64) -> Failure {
    match e {
        DictionaryError::Budget(refused) => budget(&refused, budget_bytes),
        DictionaryError::AllocationFailed { bytes } => memory(
            MemoryError::AllocationFailed {
                purpose: "the identifiers",
                bytes,
            },
            budget_bytes,
        ),
        DictionaryError::Read(ReadError::Damaged { section }) => damaged(path, section),
        other => corrupt(path, other).text("section", "ids"),
    }
}

/// What the graph of the file at `path`, if it is in one, keeps of a result, that fails.
pub(crate) fn stored(path: Option<&Path>, e: ContainerError) -> Failure {
    match e {
        ContainerError::Read(ReadError::Damaged { section }) => damaged(path, section),
        e => corrupt(path, e).text("section", "results"),
    }
}

/// A kernel that fails, in `operation`, on the graph of the file at `path`, if it is in one.
pub(crate) fn kernel(
    operation: &str,
    path: Option<&Path>,
    e: KernelError,
    budget_bytes: u64,
) -> Failure {
    match e {
        KernelError::Memory(e) => memory(e, budget_bytes),
        KernelError::Read(ReadError::Damaged { section }) => damaged(path, section),
        e @ (KernelError::Decode(_) | KernelError::Format(_) | KernelError::Target { .. }) => {
            corrupt(path, e).text("section", "adjacency.out")
        }
        other => Failure::new("EverygraphError")
            .text("message", format!("{operation}() failed: {other}.")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use everygraph_core::{InsufficientBudget, MemoryError};
    use everygraph_engine::planner::{Origin, RefusedAt};
    use everygraph_host::message::PythonCall;
    use everygraph_ingest::build::BuildError;
    use everygraph_ingest::native::WriteError;
    use everygraph_ingest::text::TextError;

    use super::{Fail, Value};
    use crate::graph::{Opener, test_root};
    use crate::read::open_written;

    /// Memory refused to a read raises `InsufficientBudget` with the read's budget. To its
    /// build, in every error that carries it, it is a run past its plan, of the operation
    /// `ingest`; and to what else a read does once it has begun, a refusal at a checkpoint
    /// (P-22).
    #[test]
    fn memory_refused_to_a_read_says_whether_its_work_had_begun() {
        let refused = InsufficientBudget::new("layout sample", 3_000_000, 1_000_000);
        let input = &super::Asked {
            path: "edges.csv.zst".into(),
            ..super::Asked::default()
        };
        let build = |e| {
            super::write(
                input,
                20_000_000,
                (Path::new("scratch"), false),
                WriteError::Build(e),
            )
        };
        let other = || Fail::from(super::budget(&refused, 20_000_000));
        for (fail, key, value) in [
            (other(), "when", None),
            (other().begun(), "when", Some("checkpoint")),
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
            // The system's, within the budget.
            (
                build(BuildError::Memory(MemoryError::AllocationFailed {
                    purpose: "read buffers",
                    bytes: 1 << 20,
                })),
                "kind",
                Some("not_given"),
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

    /// The file that a read wrote stays when its opening is refused for memory, and the last
    /// line says so; an opening that fails for another reason has no such line.
    #[test]
    fn a_refused_opening_of_what_was_written_says_that_it_is_there() {
        let dir = std::env::temp_dir().join(format!("everygraph-written-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("g.eg");
        // A graph without the identifiers of its nodes: it does not open in any budget.
        let graph = everygraph_fixtures::file::undirected(&[0, 1, 2], &[1, 0]);
        std::fs::write(&file, graph.into_sink().into_inner()).unwrap();
        let said = "g.eg is written: open it with a larger budget.";
        test_root();
        for (bytes, class, kept) in [(1, "Refusal", Some(said)), (1 << 30, "CorruptFile", None)] {
            let by = Opener {
                operation: "ingest",
                memory: Some((bytes, Origin::Argument)),
                call: PythonCall::Written("eg.read()"),
                when: RefusedAt::Checkpoint,
            };
            let opened = open_written(&file, by);
            let Err(Fail::Engine(failure)) = opened else {
                panic!("an error of the engine");
            };
            let line = failure.fields.iter().find_map(|(key, value)| match value {
                Value::Text(line) if *key == "kept_line" => Some(line.as_str()),
                _ => None,
            });
            assert_eq!((failure.class, line), (class, kept));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
