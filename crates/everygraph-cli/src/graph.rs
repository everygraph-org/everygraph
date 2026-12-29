// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opening a graph file for the commands that read one: the committed part is mapped
//! by range (`docs/spec/eg-container.md` § 11), so that a result committed meanwhile,
//! by this process or another, never touches what is mapped.

use std::fs::File;
use std::path::Path;

use everygraph_core::{Memory, ReadError};
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_format::verify::{Lost, lost_commit};
use everygraph_host::text::command;
use everygraph_host::{FileError, GraphFile, MapError, message};
use everygraph_ingest::graph::{Graph, OpenError};
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::{FileSource, MmapSource};

use crate::failure::{self, Failure};
use crate::machine::Limits;
use crate::render::count;

/// The file at `path`, held open, and its committed part, mapped
/// (`everygraph_host::map`).
fn map(path: &Path) -> Result<(File, MmapSource), Failure> {
    everygraph_host::map(path).map_err(|e| match e {
        MapError::Io(e) => failure::io("read", path, &e).on_existing_file(),
        MapError::Container(e) => container_error(path, &e),
    })
}

/// The container of the file at `path`, on a map of its committed part.
///
/// # Errors
///
/// `IoError` when the file cannot be read; `CorruptFile` when it is not a container.
pub(crate) fn container(path: &Path) -> Result<Container<MmapSource>, Failure> {
    let (_, map) = map(path)?;
    Container::open(map).map_err(|e| container_error(path, &e))
}

/// The newest commit of the file at `path`, where it is lost or may be: its header blocks and
/// what follows its committed part are read again, which no map of that part holds.
///
/// # Errors
///
/// As [`container`].
pub(crate) fn lost(path: &Path) -> Result<Option<Lost>, Failure> {
    let source =
        FileSource::open(path).map_err(|e| failure::io("read", path, &e).on_existing_file())?;
    let file = Container::open(source).map_err(|e| container_error(path, &e))?;
    lost_commit(&file).map_err(|e| read_error(path, &e))
}

/// What a file did that lost its newest commit, `generation` where that is known.
pub(crate) fn has_lost(generation: Option<u64>) -> String {
    match generation {
        Some(lost) => format!("has lost its newest commit, generation {}", count(lost)),
        None => "may have lost its newest commit".to_owned(),
    }
}

/// The graph file at `path`, its index held under `memory`, within `limits`.
///
/// # Errors
///
/// As [`container`]; `CorruptFile` when the graph's sections are not valid;
/// `InsufficientBudget` when its index does not fit.
pub(crate) fn open(
    path: &Path,
    memory: &Memory,
    limits: Limits,
) -> Result<Graph<MmapSource>, Failure> {
    let (_, map) = map(path)?;
    Graph::open(map, memory).map_err(|e| open_error(path, e, limits))
}

/// The graph file at `path`, opened for a call under `memory`, within `limits`, with
/// its statistics and the file held open for the streams of a plan.
///
/// # Errors
///
/// As [`open`].
pub(crate) fn for_call(
    path: &Path,
    memory: &Memory,
    limits: Limits,
) -> Result<GraphFile<MmapSource>, Failure> {
    let (file, map) = map(path)?;
    GraphFile::open(map, Some((path.to_path_buf(), file)), memory).map_err(|e| match e {
        FileError::Open(e) => open_error(path, e, limits),
        FileError::Io(e) => failure::io("read", path, &e).on_existing_file(),
    })
}

/// The failure of a read of the graph file at `path`: of bytes that are not those that were
/// written, or of the system.
pub(crate) fn read_error(path: &Path, e: &ReadError) -> Failure {
    match e {
        ReadError::Damaged { section } => failure::corrupt(path, e).key("section", &**section),
        e => failure::io("read", path, &std::io::Error::other(e.to_string())).on_existing_file(),
    }
}

/// The failure of the identifiers of the graph file at `path`.
pub(crate) fn dictionary_error(path: &Path, e: &DictionaryError) -> Failure {
    match e {
        DictionaryError::Read(e) => read_error(path, e),
        e => failure::corrupt(path, e),
    }
}

/// The failure for a graph file that cannot be opened within `limits`.
pub(crate) fn open_error(path: &Path, e: OpenError, limits: Limits) -> Failure {
    match e {
        OpenError::Read(e) => read_error(path, &e),
        OpenError::Budget(e) => failure::memory("Opening the graph", limits, &e).on_existing_file(),
        OpenError::Corrupt {
            section: Some(ref section),
            ..
        } => failure::corrupt(path, &e).key("section", &**section),
        other => failure::corrupt(path, &other),
    }
}

/// The identifiers of `graph`, the graph file at `path`, held under `memory`, within
/// `limits`.
///
/// # Errors
///
/// `InsufficientBudget` when they do not fit; `CorruptFile` when they cannot be read.
pub(crate) fn dictionary<'g>(
    graph: &'g Graph<MmapSource>,
    path: &Path,
    memory: &'g Memory,
    limits: Limits,
) -> Result<Dictionary<'g, Section<'g, MmapSource>>, Failure> {
    graph.dictionary(memory).map_err(|e| match e {
        DictionaryError::Budget(refused) => {
            failure::memory("Opening the identifiers", limits, &refused).on_existing_file()
        }
        e => dictionary_error(path, &e),
    })
}

/// The failure for a container that cannot be opened or read.
pub(crate) fn container_error(path: &Path, e: &ContainerError) -> Failure {
    let file = path.display().to_string();
    if let Some(message) = message::not_opened(&file, e) {
        return Failure::of(message, failure::DAMAGED).on_existing_file();
    }
    match e {
        ContainerError::Read(e) => read_error(path, e),
        ContainerError::NoSuchSection(_) => Failure::new(
            "CorruptFile",
            format!("{file} holds no graph."),
            failure::DAMAGED,
        )
        .about(path)
        .ways(vec![(
            command("verify", &file, &[]),
            "what the file holds".into(),
        )])
        .on_existing_file(),
        other => failure::corrupt(path, other),
    }
}
