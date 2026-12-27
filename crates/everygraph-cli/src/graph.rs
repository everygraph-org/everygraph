// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opening a graph file for the commands that read one: the committed part is mapped
//! by range (`docs/spec/eg-container.md` § 11), so that a result committed meanwhile,
//! by this process or another, never touches what is mapped.

use std::fs::File;
use std::path::Path;

use everygraph_core::{Memory, ReadError};
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_host::text::command;
use everygraph_host::{FileError, GraphFile, MapError};
use everygraph_ingest::graph::{Graph, OpenError};
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::MmapSource;

use crate::failure::{self, Failure};
use crate::machine::Limits;
use everygraph_ingest::native;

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

/// The failure for a graph file that cannot be opened within `limits`.
fn open_error(path: &Path, e: OpenError, limits: Limits) -> Failure {
    match e {
        OpenError::Read(e) => {
            failure::io("read", path, &std::io::Error::other(e.to_string())).on_existing_file()
        }
        OpenError::Budget(e) => failure::memory("Opening the graph", limits, &e).on_existing_file(),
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
        e => failure::corrupt(path, &e),
    })
}

/// The failure for a container that cannot be opened or read.
pub(crate) fn container_error(path: &Path, e: &ContainerError) -> Failure {
    match e {
        ContainerError::Read(ReadError::Backend(e)) => {
            failure::io("read", path, &std::io::Error::other(e.to_string())).on_existing_file()
        }
        ContainerError::NotAContainer | ContainerError::NotCommitted => Failure::new(
            "CorruptFile",
            format!("{} is not an Everygraph graph file.", path.display()),
            failure::DAMAGED,
        )
        .ways(vec![if path.extension().is_some_and(|e| e == "eg") {
            (
                command("verify", &path.display().to_string(), &[]),
                "what the file holds".into(),
            )
        } else {
            (
                command("ingest", &path.display().to_string(), &[]),
                format!(
                    "if it is a file of edges: builds {}",
                    native::default_output(path).display()
                ),
            )
        }])
        .on_existing_file(),
        ContainerError::NoSuchSection(_) => Failure::new(
            "CorruptFile",
            format!("{} holds no graph.", path.display()),
            failure::DAMAGED,
        )
        .ways(vec![(
            command("verify", &path.display().to_string(), &[]),
            "what the file holds".into(),
        )])
        .on_existing_file(),
        other => failure::corrupt(path, other),
    }
}
