// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opening a graph file for the commands that read one: the committed part is mapped
//! by range (`docs/spec/eg-container.md` § 11), so that a result committed meanwhile,
//! by this process or another, never touches what is mapped.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{Budget, InsufficientBudget, Memory, ReadError};
use everygraph_engine::planner::Fixed;
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_format::verify::{Lost, lost_commit};
use everygraph_host::text::command;
use everygraph_host::{FileError, GraphFile, MapError, message};
use everygraph_ingest::graph::{Graph, OpenError};
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::{FileSource, MmapSource};

use crate::failure::{self, Failure};
use crate::machine::{Budgeted, Limits};
use crate::render::count;

/// The file at `path`, held open, and its committed part, mapped
/// (`everygraph_host::map`).
pub(crate) fn map(path: &Path) -> Result<(File, MmapSource), Failure> {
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

/// The graph file at `path` for a command that runs no operation, in the budget `asked`:
/// opened once that holds `work`, what the command takes of the file; with the accountant.
///
/// # Errors
///
/// As [`container`]; `CorruptFile` when the graph's sections are not valid;
/// `InsufficientBudget` before anything is opened.
pub(crate) fn open(
    path: &Path,
    asked: &Budgeted,
    work: impl FnOnce(&Container<&MmapSource>) -> Fixed,
) -> Result<(Graph<MmapSource>, Arc<Budget>), Failure> {
    let (_, map) = map(path)?;
    let file = Container::open(&map).map_err(|e| container_error(path, &e))?;
    let budget = asked.admit(&work(&file), path)?;
    let graph = Graph::open(map, &Memory::from(Arc::clone(&budget)))
        .map_err(|e| open_error(path, e, asked.limits()))?;
    Ok((graph, budget))
}

/// The graph file at `path`, held open as `file` for the streams of a plan and mapped as
/// `map`, opened for a call under `memory`, which holds its opening, with its statistics.
///
/// # Errors
///
/// As [`open`].
pub(crate) fn for_call(
    path: &Path,
    (file, map): (File, MmapSource),
    memory: &Memory,
    limits: Limits,
) -> Result<GraphFile<MmapSource>, Failure> {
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

/// The failure for a graph file that cannot be opened within `limits`, which hold what its
/// opening counted.
pub(crate) fn open_error(path: &Path, e: OpenError, limits: Limits) -> Failure {
    match e {
        OpenError::Read(e) => read_error(path, &e),
        OpenError::Budget(e) => past_opening(limits, &e),
        OpenError::Corrupt {
            section: Some(ref section),
            ..
        } => failure::corrupt(path, &e).key("section", &**section),
        other => failure::corrupt(path, &other),
    }
}

/// The refusal of a piece of the opening of a graph within `limits`, which hold all that it
/// counted.
pub(crate) fn past_opening(limits: Limits, e: &InsufficientBudget) -> Failure {
    failure::overrun("The opening of the graph", limits, e, None, false).on_existing_file()
}

/// The identifiers of `graph`, the graph file at `path`, held under `memory`, within
/// `limits`.
///
/// # Errors
///
/// `CorruptFile` when they cannot be read.
pub(crate) fn dictionary<'g>(
    graph: &'g Graph<MmapSource>,
    path: &Path,
    memory: &'g Memory,
    limits: Limits,
) -> Result<Dictionary<'g, Section<'g, MmapSource>>, Failure> {
    graph.dictionary(memory).map_err(|e| match e {
        DictionaryError::Budget(refused) => past_opening(limits, &refused),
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

#[cfg(test)]
pub(crate) mod tests {
    use super::{Graph, Memory, MmapSource, Path};

    /// The graph file at `path`, open in memory without a limit.
    pub(crate) fn opened(path: &Path) -> Graph<MmapSource> {
        Graph::open(super::map(path).unwrap().1, &Memory::unlimited()).unwrap()
    }
}
