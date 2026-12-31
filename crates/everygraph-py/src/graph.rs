// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph for Python (`docs/api-sketch.md` § 3.2): a `.eg` file mapped by its stable
//! range, or the bytes of a graph built in memory. Its whole-graph algorithms are
//! planned and run with the interpreter released, in one session per graph
//! (`run::Session`). Every graph and every call holds its memory in the one ledger of
//! the process ([`root`]; ADR 0031, "The guarantee of memory"): a graph within the budget it
//! was opened with, a call within the budget of its plan, which it claims from the root
//! before any work. Results stay in their call's budget until Python lets go of them.

use std::collections::HashMap;
use std::fs::File;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use arrow_array::ArrayRef;
use arrow_array::builder::{
    BinaryBuilder, FixedSizeBinaryBuilder, Int8Builder, Int16Builder, Int32Builder, Int64Builder,
    StringBuilder, UInt8Builder, UInt16Builder, UInt32Builder, UInt64Builder,
};
use arrow_schema::{ArrowError, DataType};
use everygraph_core::{Budget, ByteSource, Memory, MemorySource, NodeId};
use everygraph_engine::planner::{self, Before, Fixed, Origin, Refusal, RefusedAt};
use everygraph_engine::run::{Call, Session};
use everygraph_format::container::{Container, Section};
use everygraph_host::budget::{self, NO_LIMIT};
use everygraph_host::explain::explain;
use everygraph_host::message::{self, Message, PythonCall, Way};
use everygraph_host::render::Surface;
use everygraph_host::table::Nodes;
use everygraph_host::text::python_string;
use everygraph_host::{FileError, GraphFile, MapError, Opens};
use everygraph_ingest::graph::Graph as Opened;
use everygraph_ingest::ids::{
    Dictionary, DictionaryError, Found, IdColumnType, Key, Named, OwnedKey,
};
use everygraph_kernels::operation::{NodeList, NodeSetBuilder, Representation, Shown, Type, Value};
use everygraph_kernels::result::Fact;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use crate::error::{self, Fail, Failure};
use crate::kernels::{self, CallOptions};
use crate::operations;
use crate::run::{Event, TICK, run};
use crate::source::Bytes;
use crate::table::{NULL, Table};

/// How a refusal names a graph that has no file.
const IN_MEMORY: &str = "(in memory)";

static ROOT: OnceLock<Arc<Budget>> = OnceLock::new();

/// The ledger of the process: its limit is the process budget, set by
/// [`process_budget`] when a graph or a call first needs it, and raised to any larger
/// budget given to a call or a build once it fits. It holds the process's own part of
/// the reserve once (P-21), so that no call claims it again. Its large buffers are on
/// pages of their own (ADR 0031).
///
/// # Panics
///
/// If the package did not set the process budget first.
pub(crate) fn root() -> &'static Arc<Budget> {
    ROOT.get()
        .expect("the package sets the process budget first")
}

/// The ledger of the process in a test, without a limit.
#[cfg(test)]
pub(crate) fn test_root() -> &'static Arc<Budget> {
    ROOT.get_or_init(|| planner::process_ledger(NO_LIMIT, everygraph_io::PAGES).unwrap())
}

/// Sets the process budget, the first time only: `bytes` (`EVERYGRAPH_MEMORY`, which
/// the package reads and passes), or the default now on the physical cores. Returns it,
/// `None` when the process has none ([`NO_LIMIT`]).
///
/// # Errors
///
/// `InsufficientBudget` when it is less than the process's own part of the reserve:
/// every call would be refused.
#[pyfunction]
pub(crate) fn process_budget(py: Python<'_>, bytes: Option<u64>) -> PyResult<Option<u64>> {
    let limit = |root: &Budget| Some(root.limit()).filter(|&l| l != NO_LIMIT);
    if let Some(root) = ROOT.get() {
        return Ok(limit(root));
    }
    use everygraph_core::MemoryProbe;
    let memory = everygraph_io::SystemMemoryProbe::new().probe().ok();
    let cores = everygraph_io::physical_cores().get();
    let bytes = budget::given_or_default(bytes, memory.as_ref(), cores).unwrap_or(NO_LIMIT);
    let root = planner::process_ledger(bytes, everygraph_io::PAGES).map_err(|refused| {
        error::budget(&refused, bytes)
            .text("kind", "process")
            .into_err(py)
    })?;
    Ok(limit(ROOT.get_or_init(|| root)))
}

/// A budget of `limit` bytes inside the process's ledger.
pub(crate) fn budget(limit: u64) -> Arc<Budget> {
    let root = root();
    Arc::new(Budget::within(root, limit, 0).expect("a budget that claims nothing is never refused"))
}

/// What a graph and its results share.
pub(crate) struct Shared {
    file: GraphFile<Bytes>,
    /// The budget as it was given, and where it came from: `budget` is that less the reserve (P-21).
    given: Option<(u64, Origin)>,
    budget: Arc<Budget>,
    memory: Memory,
    ids: IdColumnType,
    /// Whether it has types of node.
    has_types: bool,
    /// The session, lent to one call at a time.
    sessions: Sessions,
}

/// What opens a graph: its budget and where that came from, `None` for the process's; and its
/// call, as the ways forward of a refusal write it again.
#[derive(Clone, Copy)]
pub(crate) struct Opener<'a> {
    pub(crate) operation: &'static str,
    pub(crate) memory: Option<(u64, Origin)>,
    pub(crate) call: PythonCall<'a>,
    /// Whether work of the call went before.
    pub(crate) when: RefusedAt,
}

impl Opener<'_> {
    /// Its budget in bytes.
    fn limit(&self) -> u64 {
        self.memory.map_or(NO_LIMIT, |(limit, _)| limit)
    }

    /// What `work` gives in its budget once it has all that it `takes` of the ledger of the process,
    /// which holds `own` bytes of that already ([`Fixed::within`]).
    fn with<T>(
        &self,
        takes: &Fixed,
        own: u64,
        work: impl FnOnce(&Arc<Budget>) -> T,
    ) -> Result<T, Failure> {
        let machine = everygraph_host::machine(None);
        (takes.within(self.memory, (root(), own), machine.memory, work)).map_err(|refused| {
            let refused = Refusal {
                when: self.when,
                ..*refused
            };
            kernels::refused(&refused, self.call)
        })
    }
}

impl Shared {
    /// Opens the graph of `file` for `by`, whose budget takes all that this needs before any of it is
    /// read: the file open on the `disk`, at its path, or a graph in memory.
    pub(crate) fn open(
        file: Container<Bytes>,
        disk: Option<(PathBuf, File)>,
        by: Opener<'_>,
    ) -> Result<Self, Fail> {
        let name = disk
            .as_ref()
            .map_or_else(|| PathBuf::from(IN_MEMORY), |(p, _)| p.clone());
        let limit = by.limit();
        let opens = Opens {
            calls: true,
            identifiers: true,
            ..Opens::default()
        };
        let takes = opens.planned(&file, by.operation, disk.is_none());
        by.with(&takes, 0, |budget| {
            let memory = Memory::from(Arc::clone(budget));
            let file = GraphFile::open(file, disk, &memory).map_err(|e| match e {
                FileError::Open(e) => error::open(&name, e, limit),
                FileError::Io(e) => Fail::Os(e, name.display().to_string()),
            })?;
            let (ids, has_types) = {
                let dictionary = file.graph().dictionary(&memory);
                let dictionary =
                    dictionary.map_err(|e| error::dictionary(file.path(), e, limit))?;
                (dictionary.column(), dictionary.has_types())
            };
            Ok(Self {
                file,
                given: by.memory,
                budget: Arc::clone(budget),
                memory,
                ids,
                has_types,
                sessions: Sessions::default(),
            })
        })?
    }

    /// The graph, opened for calls.
    pub(crate) fn opened(&self) -> &GraphFile<Bytes> {
        &self.file
    }

    /// The graph file.
    pub(crate) fn file(&self) -> &Opened<Bytes> {
        self.file.graph()
    }

    /// The budget the graph was opened with: its indexes, and what its tables derive (`sizes`).
    pub(crate) fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Bytes that budget holds now: the graph's indexes.
    pub(crate) fn held(&self) -> u64 {
        self.budget.used()
    }

    /// The most bytes that budget has held.
    pub(crate) fn peak(&self) -> u64 {
        self.budget.peak()
    }

    /// The limit of that budget, as it was given.
    pub(crate) fn budget_bytes(&self) -> u64 {
        self.given.map_or(NO_LIMIT, |(limit, _)| limit)
    }

    /// The `.eg` file, or `None` for a graph in memory.
    pub(crate) fn path(&self) -> Option<&Path> {
        self.file.path()
    }

    /// Nodes, as a row count.
    pub(crate) fn nodes(&self) -> usize {
        self.file().nodes() as usize
    }

    /// Whether it has types of node.
    pub(crate) fn has_types(&self) -> bool {
        self.has_types
    }

    /// The nodes of the type `asked` for, of a table whose rows are nodes where `by_node`.
    pub(crate) fn of_type(&self, asked: &str, by_node: bool) -> Result<Range<u32>, Fail> {
        let dictionary = self.file().dictionary(&self.memory);
        let dictionary = dictionary.map_err(|e| Fail::from(self.unread(e)))?;
        let named = dictionary.of_type(asked).filter(|_| by_node);
        named.map(Named::nodes).ok_or_else(|| {
            let types: Vec<_> = dictionary.types().collect();
            error::document(&message::no_node_type(asked, by_node.then_some(&types)))
        })
    }

    /// The names of the types of `ids`, as [`keys`](Self::keys) gives their identifiers.
    pub(crate) fn types(
        &self,
        ids: impl ExactSizeIterator<Item = u32>,
    ) -> Result<ArrayRef, ArrowError> {
        let unread = |e: DictionaryError| ArrowError::ExternalError(e.into());
        let dictionary = self.file().dictionary(&self.memory).map_err(unread)?;
        let mut names = StringBuilder::new();
        for id in ids {
            names.append_option(match id {
                NULL => None,
                id => dictionary.type_of(NodeId::new(id)).map_err(unread)?,
            });
        }
        Ok(Arc::new(names.finish()))
    }

    /// The Arrow type of the identifiers: the type of the input column.
    pub(crate) fn id_type(&self) -> DataType {
        match self.ids {
            IdColumnType::Int { bits: 8 } => DataType::Int8,
            IdColumnType::Int { bits: 16 } => DataType::Int16,
            IdColumnType::Int { bits: 32 } => DataType::Int32,
            IdColumnType::Int { .. } => DataType::Int64,
            IdColumnType::UInt { bits: 8 } => DataType::UInt8,
            IdColumnType::UInt { bits: 16 } => DataType::UInt16,
            IdColumnType::UInt { bits: 32 } => DataType::UInt32,
            IdColumnType::UInt { .. } => DataType::UInt64,
            IdColumnType::Binary => DataType::Binary,
            IdColumnType::FixedBinary { width } => DataType::FixedSizeBinary(i32::from(width)),
            _ => DataType::Utf8,
        }
    }

    /// The identifiers of `ids` (dense ids; [`NULL`] is null), as an array of
    /// [`id_type`](Self::id_type), each appended as it is read back. An error of
    /// the dictionary is in the error of Arrow, as it is.
    pub(crate) fn keys(
        &self,
        ids: impl ExactSizeIterator<Item = u32>,
    ) -> Result<ArrayRef, ArrowError> {
        let unread = |e: DictionaryError| ArrowError::ExternalError(e.into());
        let dictionary = self.file().dictionary(&self.memory).map_err(unread)?;
        let mut keys = ids.map(|id| match id {
            NULL => Ok(None),
            id => dictionary.key(NodeId::new(id)).map(Some).map_err(unread),
        });
        let narrow = || ArrowError::CastError("an identifier wider than its column".to_owned());
        macro_rules! ints {
            ($builder:ty, $variant:ident) => {{
                let mut b = <$builder>::new();
                for key in &mut keys {
                    match key? {
                        Some(OwnedKey::$variant(v)) => {
                            b.append_value(v.try_into().map_err(|_| narrow())?);
                        }
                        _ => b.append_null(),
                    }
                }
                Arc::new(b.finish()) as ArrayRef
            }};
        }
        Ok(match self.id_type() {
            DataType::Int8 => ints!(Int8Builder, Int),
            DataType::Int16 => ints!(Int16Builder, Int),
            DataType::Int32 => ints!(Int32Builder, Int),
            DataType::Int64 => ints!(Int64Builder, Int),
            DataType::UInt8 => ints!(UInt8Builder, UInt),
            DataType::UInt16 => ints!(UInt16Builder, UInt),
            DataType::UInt32 => ints!(UInt32Builder, UInt),
            DataType::UInt64 => ints!(UInt64Builder, UInt),
            DataType::FixedSizeBinary(width) => {
                let mut b = FixedSizeBinaryBuilder::new(width);
                for key in &mut keys {
                    match key? {
                        Some(OwnedKey::Bytes(v)) => b.append_value(v)?,
                        _ => b.append_null(),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::Binary => {
                let mut b = BinaryBuilder::new();
                for key in &mut keys {
                    match key? {
                        Some(OwnedKey::Bytes(v)) => b.append_value(v),
                        _ => b.append_null(),
                    }
                }
                Arc::new(b.finish())
            }
            _ => {
                let mut b = StringBuilder::new();
                for key in &mut keys {
                    match key? {
                        Some(OwnedKey::Text(t)) => b.append_value(t),
                        Some(other) => b.append_value(other.to_string()),
                        None => b.append_null(),
                    }
                }
                Arc::new(b.finish())
            }
        })
    }

    /// The names of `ids`, which are text, for a person to read; `None` for [`NULL`].
    pub(crate) fn shown(
        &self,
        ids: impl Iterator<Item = u32>,
    ) -> Result<Vec<Option<String>>, DictionaryError> {
        let nodes = Nodes::new(self.file().dictionary(&self.memory)?);
        let ids: Vec<Option<u32>> = ids.map(|id| (id != NULL).then_some(id)).collect();
        let names = nodes.ids(ids.iter().copied())?;
        let rows = ids.iter().enumerate();
        Ok(rows
            .map(|(j, id)| id.and_then(|_| names.shown(j).last()))
            .collect())
    }

    /// What `work` gives of the `given` nodes of the call `operation` in its budget `memory`, which
    /// takes all that they need beside the graph before any of them is looked up: as `rows`, 4 bytes
    /// each, else a set.
    fn with_nodes<T>(
        &self,
        (given, rows): (usize, bool),
        operation: &str,
        memory: Option<(u64, Origin)>,
        work: impl FnOnce(&Arc<Budget>) -> T,
    ) -> Result<T, Failure> {
        let entry = everygraph_engine::operation(operation, []);
        let query = entry.is_some_and(everygraph_kernels::operation::Entry::is_query);
        let call = if query {
            self.opening()
        } else {
            format!("g.{operation}()")
        };
        let (nodes, given) = (self.file().nodes(), given as u64);
        let most = if rows {
            given * size_of::<u32>() as u64
        } else {
            NodeSetBuilder::bytes(nodes, u32::try_from(given).unwrap_or(u32::MAX)).0
        };
        let by = Opener {
            operation: entry.map_or("run", |entry| entry.name),
            memory,
            call: PythonCall::Written(&call),
            when: RefusedAt::Before,
        };
        self.beside(by, &[("nodes given", most)], Some(Before::Nodes), work)
    }

    /// The call that opens this graph, whose `memory=` is the budget of what takes none itself: a
    /// query, or a table that is written.
    fn opening(&self) -> String {
        let path = self.path().map(|path| path.display().to_string());
        message::opening(path.as_deref())
    }

    /// The error document of the refusal `r` of `op`, whose ways forward are calls that take a
    /// budget.
    pub(crate) fn refused(&self, r: &planner::Refusal, op: &Call) -> serde_json::Value {
        let path = self.path().map(|path| path.display().to_string());
        message::refused_call(r, op, path.as_deref())
    }

    /// What `work`, which writes a table of this graph from what it `holds`, gives in the budget that
    /// the graph was opened with, once that has room for all of it.
    pub(crate) fn with_table<T>(
        &self,
        holds: &[(&'static str, u64)],
        work: impl FnOnce(&Arc<Budget>) -> T,
    ) -> Result<T, Failure> {
        let call = self.opening();
        let by = Opener {
            operation: "write",
            memory: self.given,
            call: PythonCall::Written(&call),
            when: RefusedAt::Before,
        };
        self.beside(by, holds, None, work)
    }

    /// What `work` gives in the budget of `by` once it has all that it `holds` beside the open graph,
    /// for what comes after it if it is done `before` that.
    fn beside<T>(
        &self,
        by: Opener<'_>,
        holds: &[(&'static str, u64)],
        before: Option<Before>,
        work: impl FnOnce(&Arc<Budget>) -> T,
    ) -> Result<T, Failure> {
        let own = self.held();
        let data = self.opened().facts().data_bytes;
        let file = self.file().container().source().len();
        let takes = Fixed {
            operation: by.operation,
            holds: [&[("open graph", own)], holds].concat(),
            files: planner::opened_files(file, data, self.path().is_none()),
            before,
        };
        by.with(&takes, own, work)
    }

    /// The error of a call that the dictionary of the graph failed.
    pub(crate) fn unread(&self, e: DictionaryError) -> Failure {
        error::dictionary(self.path(), e, self.budget_bytes())
    }

    /// The refusal of a table of nodes, a result of `operation`, that leaves as data, where a name is
    /// not UTF-8.
    pub(crate) fn names_not_utf8(&self, operation: &str) -> Result<Option<Message>, Failure> {
        let unread = |e| self.unread(e);
        let nodes = Nodes::new(self.file().dictionary(&self.memory).map_err(unread)?);
        let record =
            (self.file().container().graph_record()).map_err(|e| error::stored(self.path(), e))?;
        let Some((first, count)) = nodes.not_utf8(&record).map_err(unread)? else {
            return Ok(None);
        };
        let path = self.path().map(|path| path.display().to_string());
        let mut entries =
            (everygraph_engine::operations().into_iter()).chain(everygraph_engine::queries());
        let entry = entries.find(|entry| entry.name == operation);
        Ok(Some(message::names_not_utf8(
            (operation, path.as_deref().unwrap_or("this graph")),
            &record.inputs,
            (&first, count),
            entry.zip(path.as_deref()),
        )))
    }

    /// The dictionary of the identifiers.
    fn dictionary(&self, py: Python<'_>) -> PyResult<Dictionary<'_, Section<'_, Bytes>>> {
        (self.file().dictionary(&self.memory)).map_err(|e| self.unread(e).into_err(py))
    }

    /// The dense id of `key`, a text, bytes or an integer, or the name of a type and one of those, in
    /// `dictionary`, the graph's; `None` when no node has it, as none has Python's `None`. One that
    /// nodes of several types have is refused.
    fn lookup(
        &self,
        dictionary: &Dictionary<'_, Section<'_, Bytes>>,
        key: &Bound<'_, PyAny>,
    ) -> PyResult<Option<u32>> {
        let py = key.py();
        let (of_type, key) = match key.extract::<(String, Bound<'_, PyAny>)>() {
            Ok((of_type, key)) => (Some(of_type), key),
            Err(_) => (None, key.clone()),
        };
        if key.is_none() {
            return Ok(None);
        }
        let find = |key: Key<'_>| dictionary.find_in(of_type.as_deref(), key);
        let found = if let Ok(text) = key.extract::<&str>() {
            find(Key::Bytes(text.as_bytes()))
        } else if let Ok(bytes) = key.extract::<&[u8]>() {
            find(Key::Bytes(bytes))
        } else if let Ok(v) = key.extract::<u64>() {
            find(Key::UInt(v))
        } else if let Ok(v) = key.extract::<i64>() {
            find(Key::Int(v))
        } else {
            // As it is written. A text that is not Unicode is no node.
            match key.str()?.to_str() {
                Ok(text) => find(Key::Bytes(text.as_bytes())),
                Err(_) => Ok(Found::Unknown),
            }
        };
        match found.map_err(|e| self.unread(e).into_err(py))? {
            Found::Unknown => Ok(None),
            Found::Node(id) => Ok(Some(id.get())),
            Found::Several(types) => {
                let (node, literal) = (key.str()?.to_string(), key.repr()?.to_string());
                let ways = types.iter().map(|of_type| {
                    let python = format!("({}, {literal})", python_string(of_type));
                    Way::new(&format!("{of_type}:{node}"), &python, "")
                });
                let file = self.path().and_then(Path::file_name);
                let graph = file.map_or("this graph".into(), |name| name.to_string_lossy());
                let several = message::several_nodes(&node, &types, &graph, ways.collect());
                Err(error::document(&several).into_err(py))
            }
        }
    }

    /// The node `key` of `dictionary`, the graph's.
    fn node(
        &self,
        dictionary: &Dictionary<'_, Section<'_, Bytes>>,
        key: &Bound<'_, PyAny>,
    ) -> PyResult<u32> {
        let found = self.lookup(dictionary, key)?;
        found.ok_or_else(|| match named(key) {
            Ok(name) => (Failure::new("UnknownNode").text("node", name)).into_err(key.py()),
            Err(e) => e,
        })
    }

    /// The nodes of `keys` of `dictionary`, the graph's, for the call `operation` in the budget `memory`, held in the ledger of
    /// the process once its budget has room for them, or only counted where it is a `dry_run`; and
    /// how many of `keys` are not in the graph. With `rows` they are a row for each of `keys` in
    /// their order, of nulls where no node has it; else a set, in which each must be a node.
    fn nodes_given(
        &self,
        dictionary: &Dictionary<'_, Section<'_, Bytes>>,
        keys: &Bound<'_, PyList>,
        rows: bool,
        operation: &str,
        (memory, dry_run): (Option<(u64, Origin)>, bool),
    ) -> PyResult<(NodeList, usize)> {
        let py = keys.py();
        let (mut unknown, mut first, mut failed) = (0, None, None);
        let ids = keys.iter().map(|key| {
            let found = match failed {
                None => self.lookup(dictionary, &key),
                Some(_) => Ok(None),
            };
            let id = found.unwrap_or_else(|e| {
                failed = Some(e);
                None
            });
            if id.is_none() {
                unknown += 1;
                first.get_or_insert(key);
            }
            id
        });
        let nodes = if dry_run {
            let found = ids.flatten().count();
            NodeList::counted(if rows {
                keys.len()
            } else {
                found.min(self.nodes())
            } as u64)
        } else {
            let made = self.with_nodes((keys.len(), rows), operation, memory, |budget| {
                let memory = Memory::from(Arc::clone(budget));
                if rows {
                    return NodeList::new(ids.map(|id| id.unwrap_or(NULL)), &memory);
                }
                let mut set = NodeSetBuilder::new(dictionary.len(), &memory)?;
                ids.flatten().for_each(|id| set.insert(id));
                set.finish()
            });
            let made = made.map_err(|e| e.into_err(py))?;
            made.map_err(|e| error::memory(e, root().limit()).into_err(py))?
        };
        if let Some(e) = failed {
            return Err(e);
        }
        match first {
            Some(key) if !rows => Err(Failure::new("UnknownNode")
                .text("node", named(&key)?)
                .count("unknown", unknown as u64)
                .count("given", keys.len() as u64)
                .into_err(py)),
            _ => Ok((nodes, unknown)),
        }
    }
}

/// A graph.
#[pyclass(frozen, module = "everygraph._native")]
pub(crate) struct Graph(pub(crate) Arc<Shared>);

/// The node `key` as a message names it: `film:1` where its type was given.
fn named<'py>(key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    match key.extract::<(Bound<'_, PyAny>, Bound<'_, PyAny>)>() {
        Ok((of_type, key)) => of_type.add(":")?.add(key.str()?),
        Err(_) => Ok(key.str()?.into_any()),
    }
}

/// A budget in bytes and where it came from, as the package gives it: `None` where the system
/// reports no memory figure.
type Asked = (Option<u64>, String);

/// The budget of `memory` bytes that came `from` there, as the planner takes it.
fn budget_from(memory: Option<u64>, from: &str) -> Option<(u64, Origin)> {
    memory.map(|memory| (memory, kernels::origin(from)))
}

/// Opens the graph file at `path` with the budget `memory`, for `call`, as its caller wrote it.
#[pyfunction]
pub(crate) fn open(py: Python<'_>, path: PathBuf, memory: Asked, call: &str) -> PyResult<Graph> {
    let by = Opener {
        operation: "open",
        memory: budget_from(memory.0, &memory.1),
        call: PythonCall::Written(call),
        when: RefusedAt::Before,
    };
    let opened = py.detach(|| open_path(&path, by));
    opened
        .map(|s| Graph(Arc::new(s)))
        .map_err(|e| e.into_err(py))
}

/// Opens the graph file at `path`, mapped by its stable range (`docs/spec/eg-container.md`
/// § 11), so that a commit by another writer never changes a mapped byte, as
/// [`Shared::open`].
pub(crate) fn open_path(path: &Path, by: Opener<'_>) -> Result<Shared, Fail> {
    let (on, file) = everygraph_host::map(path).map_err(|e| match e {
        MapError::Io(e) => Fail::Os(e, path.display().to_string()),
        MapError::Container(e) => match message::not_opened(&path.display().to_string(), &e) {
            Some(message) => error::document(&message),
            None => error::open(path, e.into(), by.limit()),
        },
    })?;
    Shared::open(file, Some((path.to_path_buf(), on)), by)
}

/// A graph of the bytes `bytes`, built in memory, as [`Shared::open`].
pub(crate) fn in_memory(bytes: Vec<u8>, by: Opener<'_>) -> Result<Shared, Fail> {
    let file = Container::open(Bytes::Memory(MemorySource::new(bytes)));
    let file = file.map_err(|e| error::open(Path::new(IN_MEMORY), e.into(), by.limit()))?;
    Shared::open(file, None, by)
}

/// The session of a graph, lent to one call at a time: a call on another Python thread
/// waits for it, with the interpreter released and asking for signals, so that each plan
/// counts the raw copy the session holds.
pub(crate) struct Sessions {
    slot: Mutex<Option<Session>>,
    given: Condvar,
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            slot: Mutex::new(Some(Session::new())),
            given: Condvar::new(),
        }
    }
}

impl Sessions {
    /// The session, once no other call holds it.
    ///
    /// # Errors
    ///
    /// The exception of a signal that came while it waited.
    fn take(&self, py: Python<'_>) -> PyResult<Lent<'_>> {
        let slot = || self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = slot().take();
        while session.is_none() {
            session = py.detach(|| {
                let waited = self.given.wait_timeout_while(slot(), TICK, |s| s.is_none());
                waited.unwrap_or_else(PoisonError::into_inner).0.take()
            });
            if session.is_none() {
                py.check_signals()?;
            }
        }
        Ok(Lent {
            sessions: self,
            session,
        })
    }
}

/// A session lent to a call, given back when the call lets go of it.
pub(crate) struct Lent<'a> {
    sessions: &'a Sessions,
    session: Option<Session>,
}

impl std::ops::Deref for Lent<'_> {
    type Target = Session;
    fn deref(&self) -> &Session {
        self.session.as_ref().expect("lent until dropped")
    }
}

impl std::ops::DerefMut for Lent<'_> {
    fn deref_mut(&mut self) -> &mut Session {
        self.session.as_mut().expect("lent until dropped")
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let mut slot = self
            .sessions
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = self.session.take();
        self.sessions.given.notify_one();
    }
}

/// How the package asks a call to run: the budget and its origin, the most threads and
/// their origin (`argument`, `graph`, `environment`, `default`), whether only to plan,
/// whether it uses the results that the file keeps, whether it computes one again, and the
/// choices a test forces ([`kernels::force`]).
#[derive(FromPyObject)]
pub(crate) struct CallArgs(
    Option<u64>,
    String,
    Option<NonZeroUsize>,
    String,
    bool,
    bool,
    bool,
    Option<HashMap<String, String>>,
);

impl Shared {
    /// Plans `op` as `run` asks and, unless only to plan, takes its memory from the
    /// process's ledger; then sends the plan document to `on_event` (`plan`, its text):
    /// the plan that runs, or the plan that is refused, which is the plan of what the
    /// ledger had left when another call took the memory meanwhile (`docs/ux-contract.md`
    /// § 3.6, G-16). It returns the plan for a dry run, refuses one that does not fit, or
    /// runs it within its budget on its threads. Then `on_event` gets each phase as it
    /// begins (`begin`), the last as it ends (`end`), or a kept phase (`kept`), with the
    /// seconds since the start and the budget's peak. The result is the table, or `None`
    /// for a dry run, with what its `meta` gains: `plan` and `plan_text` always, and
    /// `unkept`, why a result could not be kept in the file; for a table also
    /// `unconverged`, the text of the warning of a run that did not converge, or `None`.
    fn call<'py>(
        self: &Arc<Self>,
        py: Python<'py>,
        op: &Call,
        run_as: &CallArgs,
        on_event: &Bound<'py, PyAny>,
        typed: Option<&serde_json::Value>,
    ) -> PyResult<(Option<Table>, Bound<'py, PyDict>)> {
        let CallArgs(memory, memory_from, threads, threads_from, dry_run, keep, again, force) =
            run_as;
        let given_in = memory_from
            .starts_with("eg.")
            .then_some(memory_from.as_str());
        let force = match force {
            Some(fields) => kernels::force(fields).map_err(PyValueError::new_err)?,
            None => planner::Force::default(),
        };
        let asked = CallOptions {
            memory: budget_from(*memory, memory_from),
            threads: threads.map(|t| (t, kernels::origin(threads_from))),
            keep: match (keep, again) {
                (false, _) => planner::Keep::Apart,
                (true, true) => planner::Keep::Again,
                (true, false) => planner::Keep::Keep,
            },
            force,
            dry_run: *dry_run,
        };
        // The call's time starts once no other call holds the graph: the wait is not its
        // own (P-20).
        let mut session = self.sessions.take(py)?;
        let mut clock = everygraph_io::CallClock::start();
        // The call takes all its plan counts from the process's ledger at once, or is
        // refused before any work. Other Python threads go on meanwhile: the events of
        // the pairs are counted from the file, and the admission can wait for written
        // files to reach the drive.
        let planned = py.detach(|| {
            let mut parts = kernels::parts(self, op)?;
            let plan = kernels::plan(self, op, &parts, &session, asked)?;
            if !*dry_run && plan.refusal().is_none() {
                kernels::open_parts(self, &mut parts, asked)?;
            }
            let admitted = (!*dry_run).then(|| plan.admit(root(), &mut session));
            Ok((parts, plan, admitted))
        });
        let (parts, plan, admitted) = planned.map_err(|e: error::Failure| e.into_err(py))?;
        let info = PyDict::new(py);
        let mut note = |plan: &planner::Plan| {
            let mut doc = everygraph_host::document::plan(plan);
            let nodes = typed
                .and_then(serde_json::Value::as_object)
                .into_iter()
                .flatten();
            everygraph_host::document::typed(&mut doc, nodes.map(|(k, v)| (k.as_str(), v.clone())));
            let document = doc.to_string();
            info.set_item("plan", &document)?;
            info.set_item("plan_text", explain(&doc, Surface::Python, true, given_in))?;
            // The user's progress function runs here: not the engine's fixed cost.
            clock.leave_out(|| on_event.call1(("plan", &document, None::<u64>, 0.0, 0)))?;
            PyResult::Ok(doc)
        };
        let Some(admitted) = admitted else {
            note(&plan)?;
            return Ok((None, info));
        };
        // The `plan` event comes after the admission: it is of the plan that was admitted
        // or refused, also when another call took memory meanwhile.
        let grant = match admitted {
            Ok(grant) => grant,
            Err(refused) => {
                note(&refused)?;
                let refusal = refused.refusal().expect("a plan that was not admitted");
                return Err(kernels::refusal(refusal, &self.refused(refusal, op)).into_err(py));
            }
        };
        let doc = note(grant.plan())?;
        for warning in everygraph_host::message::of_plan(&doc) {
            let (document, text) = crate::text::warning(&warning);
            clock.leave_out(|| on_event.call1(("warning", document, text, 0.0, 0)))?;
        }
        let plan = grant.plan();
        let budget = grant.budget();
        let last = plan.phases().last().map_or(op.name(), |p| p.name);
        let stored = AtomicBool::new(false);
        let out = run(
            py,
            NonZeroUsize::MIN,
            || budget.peak(),
            on_event,
            |events| {
                if plan.kept() {
                    events.send(Event::Kept(last));
                }
                let out = kernels::execute(
                    self,
                    plan,
                    &parts,
                    &mut session,
                    (budget, &grant.memory()),
                    (events, &clock),
                );
                if let Ok((_, unkept)) = &out {
                    stored.store(plan.stored() && unkept.is_none(), Ordering::Relaxed);
                    if !plan.kept() {
                        events.send(Event::End(last, 0));
                    }
                }
                out
            },
        );
        let (peak, kept) = (grant.peak(), plan.kept());
        drop(grant);
        drop(session);
        let out = out.inspect_err(|_| {
            // A stop asked for while the result was being kept: the package's stop event
            // and block name what the file now holds (C-3).
            if stored.load(Ordering::Relaxed) {
                let kept = (vec![op.name()], None::<String>, 0, None::<String>);
                let _ = on_event.call_method1("left", kept);
            }
        });
        let (out, unkept) = out?.map_err(|e| e.into_err(py))?;
        if let Some(why) = unkept {
            info.set_item("unkept", why)?;
        }
        let table = match out.rows {
            None => Table::per_node(Arc::clone(self), out.columns, Some(out.first)),
            Some(rows) => Table::new(Arc::clone(self), rows, out.columns, Some(out.first)),
        };
        note_facts(&info, out.facts)?;
        info.set_item("detail", out.detail)?;
        info.set_item("unconverged", out.unconverged)?;
        info.set_item("run", out.run)?;
        info.set_item("estimate", out.estimate)?;
        info.set_item(
            "projection",
            op.needs(self.file().directed())
                .is_ok_and(|n| n.reads(Representation::Projection)),
        )?;
        info.set_item("weight", op.weight())?;
        info.set_item("peak_memory_bytes", peak)?;
        info.set_item("cached", kept)?;
        Ok((Some(table), info))
    }
}

/// Puts `facts` in `info`, each by its name.
fn note_facts(info: &Bound<'_, PyDict>, facts: Vec<(&'static str, Fact)>) -> PyResult<()> {
    for (name, fact) in facts {
        match fact {
            Fact::Count(c) => info.set_item(name, c)?,
            Fact::Real(x) => info.set_item(name, x)?,
            Fact::Bool(b) => info.set_item(name, b)?,
        }
    }
    Ok(())
}

/// What a call returns: its table (`None` for a dry run) and what its `meta` gains.
type Called<'py> = PyResult<(Option<Table>, Bound<'py, PyDict>)>;

#[pymethods]
impl Graph {
    /// Nodes.
    #[getter]
    fn num_nodes(&self) -> u32 {
        self.0.file().nodes()
    }

    /// Stored edges: every event counts.
    #[getter]
    fn num_edges(&self) -> u64 {
        self.0.file().edges()
    }

    /// Whether the graph is directed.
    #[getter]
    fn directed(&self) -> bool {
        self.0.file().directed()
    }

    /// The lines that say how its table was read: its first line, and its direction.
    fn reading(&self) -> String {
        let file = self.0.file();
        let record = file.container().graph_record();
        let parameters = record.map(|record| record.parameters).unwrap_or_default();
        everygraph_host::reading::graph_text(&parameters, file.directed())
    }

    /// The types of node, by their names: `None` for a graph without.
    #[getter]
    fn node_types(&self, py: Python<'_>) -> PyResult<Option<Vec<String>>> {
        if !self.0.has_types() {
            return Ok(None);
        }
        let types: Vec<_> = (self.0.dictionary(py)?.types())
            .map(str::to_owned)
            .collect();
        Ok(Some(types))
    }

    /// The `.eg` file, or `None` for a graph in memory.
    #[getter]
    fn file(&self) -> Option<PathBuf> {
        self.0.path().map(Path::to_path_buf)
    }

    /// Where the budget's buffers come from, and whether that is `everygraph_io::PAGES`.
    #[getter]
    fn pages(&self) -> (&'static str, bool) {
        let pages = everygraph_core::MemoryAccountant::pages(self.0.budget.as_ref());
        (pages.name(), pages.name() == everygraph_io::PAGES.name())
    }

    /// Bytes of the graph: the file, or what is held in memory.
    #[getter]
    fn bytes(&self) -> u64 {
        self.0.file().container().source().len()
    }

    /// One row per node, in graph order: `node`.
    fn nodes(&self) -> Table {
        Table::per_node(Arc::clone(&self.0), Vec::new(), None)
    }

    /// The answer of the query `name` of the registry with `params`, as [`run`](Self::run) takes
    /// them, in the budget `memory`: its table, and what its `meta` gains. A set of nodes is a
    /// list; one that is not in the graph is then a row of nulls, or no row, and `unknown` counts
    /// it. `cut` is how the answer was cut short, or `None`: its document, its footer and the text
    /// of its warning.
    fn query<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        params: &Bound<'py, PyDict>,
        memory: Asked,
    ) -> PyResult<(Table, Bound<'py, PyDict>)> {
        let graph = &self.0;
        let memory = budget_from(memory.0, &memory.1);
        let mut unknown = None;
        // Opened once: that reads a bit for each node or more.
        let dictionary = graph.dictionary(py)?;
        let call = operations::call(name, params, None, |_, ty, value| {
            let Some(keys) = value.cast::<PyList>().ok().filter(|_| ty == Type::Nodes) else {
                return graph.node(&dictionary, value).map(Value::Node);
            };
            let (nodes, missing) =
                graph.nodes_given(&dictionary, keys, true, name, (memory, false))?;
            *unknown.get_or_insert(0) += missing;
            Ok(Value::Nodes(nodes))
        })?;
        drop(dictionary);
        // The rows that its limit leaves are the first by the order that it declares.
        let by = call.result(graph.opened().shape()).first;
        let call = call.showing(Shown { by, rows: None });
        // The session of the graph has the in-lists that a call built where its file has none. No
        // other query waits for a run of the graph that has it.
        let directed = graph.file().directed();
        let builds = directed && graph.file().in_index().is_none();
        let builds =
            builds && (call.needs(directed)).is_ok_and(|n| n.uses(Representation::InLists));
        let mut lent = builds.then(|| graph.sessions.take(py)).transpose()?;
        let mut own = Session::new();
        let session = match &mut lent {
            Some(lent) => &mut **lent,
            None => &mut own,
        };
        let answer = if builds {
            // As a long call, whose events are none: this thread waits for signals.
            let no_events = py.None().into_bound(py);
            run(
                py,
                NonZeroUsize::MIN,
                || 0,
                &no_events,
                |events| kernels::answer(graph, &call, memory, session, (events.watch(), None)),
            )?
        } else {
            // This thread computes, so it is the one that asks Python for signals.
            let looks = Mutex::new((Instant::now(), None));
            let stop = || {
                let mut looks = looks.lock().unwrap_or_else(PoisonError::into_inner);
                let (last, raised) = &mut *looks;
                if raised.is_none() && last.elapsed() >= TICK {
                    *last = Instant::now();
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method alone is not general over the lifetime of the attachment"
                    )]
                    let signals = Python::attach(|py| py.check_signals());
                    *raised = signals.err();
                }
                raised.is_some()
            };
            let answer = py.detach(|| {
                kernels::answer(
                    graph,
                    &call,
                    memory,
                    session,
                    (&Arc::default(), Some(&stop)),
                )
            });
            if let (_, Some(raised)) = looks.into_inner().unwrap_or_else(PoisonError::into_inner) {
                return Err(raised);
            }
            answer
        };
        drop(lent);
        let (out, peak) = answer.map_err(|e| e.into_err(py))?;
        let info = PyDict::new(py);
        note_facts(&info, out.facts)?;
        if let Some(unknown) = unknown {
            info.set_item("unknown", unknown)?;
        }
        info.set_item("cut", out.cut)?;
        info.set_item("run", out.run)?;
        info.set_item("peak_memory_bytes", peak)?;
        let rows = out.rows.unwrap_or_default();
        let table = Table::new(Arc::clone(graph), rows, out.columns, Some(out.first));
        Ok((table, info))
    }

    /// The operation `name` of the registry with `params`, each a value of its type there: a
    /// node by its identifier, nodes as a list of theirs, a choice by its name, `None` for a value
    /// left unset, a weight as `True`, `False` or a column's name. The parameter that selects
    /// the rows of the result gives those rows, and `unknown` says how many are of no node.
    /// `typed` holds each node parameter as the plan shows it, as a JSON object.
    #[pyo3(signature = (name, params, run, on_event, typed=None))]
    fn run<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        params: &Bound<'py, PyDict>,
        run: CallArgs,
        on_event: Bound<'py, PyAny>,
        typed: Option<&str>,
    ) -> Called<'py> {
        let selects = everygraph_engine::operation(name, []).and_then(|entry| entry.rows);
        let mut unknown = None;
        let given = (budget_from(run.0, &run.1), run.4);
        let call = operations::call(name, params, self.0.file().weight(), |param, ty, value| {
            let dictionary = self.0.dictionary(py)?;
            if ty == Type::Node {
                return self.0.node(&dictionary, value).map(Value::Node);
            }
            let rows = selects == Some(param);
            let (nodes, missing) =
                self.0
                    .nodes_given(&dictionary, value.cast()?, rows, name, given)?;
            if rows {
                unknown = Some(missing);
            }
            Ok(Value::Nodes(nodes))
        })?;
        let typed = typed
            .map(serde_json::from_str::<serde_json::Value>)
            .transpose()
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let (table, info) = self.0.call(py, &call, &run, &on_event, typed.as_ref())?;
        if let Some(unknown) = unknown {
            info.set_item("unknown", unknown)?;
        }
        let rows = call.entry().rows.and_then(|p| match call.args().value(p) {
            Some(Value::Nodes(ids)) => Some(ids),
            _ => None,
        });
        match (table, rows) {
            (Some(table), Some(ids)) => Ok((Some(table.take(ids)?), info)),
            (table, _) => Ok((table, info)),
        }
    }
}
