// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opening a graph file for the commands that read one: the committed part is mapped
//! by range (`docs/spec/eg-container.md` § 11), so that a result committed meanwhile,
//! by this process or another, never touches what is mapped.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use everygraph_core::{Budget, Memory, MemoryError, ReadError};
use everygraph_engine::planner::Fixed;
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_format::verify::{Lost, lost_commit};
use everygraph_host::text::command;
use everygraph_host::{FileError, GraphFile, MapError, message};
use everygraph_ingest::graph::{Graph, OpenError};
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::{FileSink, FileSource, MmapSource};

use crate::failure::{self, Failure};
use crate::machine::{Budgeted, Limits};
use crate::render::count;

/// The file at `path`, held open, and the commit that it is now, mapped
/// (`everygraph_host::map`).
///
/// # Errors
///
/// `IoError` when the file cannot be read; `CorruptFile` when it is not a container.
pub(crate) fn map(path: &Path) -> Result<(File, Container<MmapSource>), Failure> {
    everygraph_host::map(path).map_err(|e| unmapped(path, e))
}

/// The failure for a graph file that cannot be mapped.
pub(crate) fn unmapped(path: &Path, e: MapError) -> Failure {
    match e {
        MapError::Io(e) => failure::io("read", path, &e).on_existing_file(),
        MapError::Container(e) => container_error(path, &e),
    }
}

/// The newest commit of a file, as a reader that no writer knows of finds it.
#[derive(Debug, PartialEq)]
pub(crate) enum Newest {
    Whole,
    Lost(Lost),
    /// What a lost commit leaves is what one leaves that is not done yet, and another program
    /// may be writing to the file.
    Unsettled,
}

/// What nobody checked of a file whose newest commit is [`Newest::Unsettled`].
pub(crate) const UNSETTLED: &str = "the newest commit (another program may be writing to the file)";

/// How long a commit is waited for before it is looked for again: some syncs of a drive.
const COMMITS: Duration = Duration::from_millis(250);

/// The newest commit of the file at `path`, which this process writes through `held` or only
/// reads (`docs/spec/eg-container.md` § 11): its header blocks and what follows its committed
/// part are read again, which no map of that part holds.
///
/// # Errors
///
/// As [`map`].
pub(crate) fn newest(path: &Path, held: Option<&FileSink>) -> Result<Newest, Failure> {
    let look = || {
        let source =
            FileSource::open(path).map_err(|e| failure::io("read", path, &e).on_existing_file())?;
        let file = Container::open(source).map_err(|e| container_error(path, &e))?;
        lost_commit(&file).map_err(|e| read_error(path, &e))
    };
    let alone = || held.map_or_else(|| everygraph_io::nobody_writes(path), FileSink::is_locked);
    settled(look, alone, || std::thread::sleep(COMMITS))
}

/// The newest commit that `look` finds: lost when it finds the same after `alone` has said that
/// nobody writes to the file. Else it looks again after `wait`, and what is then not whole is
/// not settled.
fn settled<E>(
    mut look: impl FnMut() -> Result<Option<Lost>, E>,
    alone: impl FnOnce() -> bool,
    wait: impl FnOnce(),
) -> Result<Newest, E> {
    let Some(first) = look()? else {
        return Ok(Newest::Whole);
    };
    let alone = alone();
    if !alone {
        wait();
    }
    Ok(match look()? {
        None => Newest::Whole,
        Some(again) if alone && again == first => Newest::Lost(again),
        Some(_) => Newest::Unsettled,
    })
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
/// As [`map`]; `CorruptFile` when the graph's sections are not valid;
/// `InsufficientBudget` before anything is opened.
pub(crate) fn open(
    path: &Path,
    asked: &Budgeted,
    work: impl FnOnce(&Container<MmapSource>) -> Fixed,
) -> Result<(Graph<MmapSource>, Arc<Budget>), Failure> {
    let (_, file) = map(path)?;
    let budget = asked.admit(&work(&file), path)?;
    let graph = Graph::of(file, &Memory::from(Arc::clone(&budget)))
        .map_err(|e| open_error(path, e, asked.limits()))?;
    Ok((graph, budget))
}

/// The graph file at `path`, held open as `on` for the streams of a plan and mapped as
/// `file` ([`map`]), opened for a call under `memory`, which holds its opening, with its
/// statistics.
///
/// # Errors
///
/// As [`open`].
pub(crate) fn for_call(
    path: &Path,
    (on, file): (File, Container<MmapSource>),
    memory: &Memory,
    limits: Limits,
) -> Result<GraphFile<MmapSource>, Failure> {
    GraphFile::open(file, Some((path.to_path_buf(), on)), memory).map_err(|e| match e {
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

/// The failure for a graph file that cannot be opened within `limits`, which hold what its
/// opening counted.
pub(crate) fn open_error(path: &Path, e: OpenError, limits: Limits) -> Failure {
    match e {
        OpenError::Read(e) => read_error(path, &e),
        OpenError::Budget(e) => past_opening(limits, e),
        OpenError::Corrupt {
            section: Some(ref section),
            ..
        } => failure::corrupt(path, &e).key("section", &**section),
        other => failure::corrupt(path, &other),
    }
}

/// The refusal of a piece of the opening of a graph within `limits`, which hold all that it
/// counted.
pub(crate) fn past_opening(limits: Limits, e: impl Into<MemoryError>) -> Failure {
    failure::memory("The opening of the graph", limits, &e.into(), false).on_existing_file()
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
    let unread = |e| unread(path, limits, e);
    graph.dictionary(memory).map_err(unread)
}

/// The failure of the identifiers of the graph file at `path`, which the opening of the graph
/// counted within `limits`.
pub(crate) fn unread(path: &Path, limits: Limits, e: DictionaryError) -> Failure {
    let e = match e {
        DictionaryError::Budget(refused) => MemoryError::Budget(refused),
        DictionaryError::AllocationFailed { bytes } => MemoryError::AllocationFailed {
            purpose: "the identifiers",
            bytes,
        },
        DictionaryError::Read(e) => return read_error(path, &e),
        e => return failure::corrupt(path, &e),
    };
    past_opening(limits, e)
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
    use everygraph_core::MemorySource;
    use everygraph_format::container::{Kind, Writer};

    use super::*;

    /// The graph file at `path`, open in memory without a limit.
    pub(crate) fn opened(path: &Path) -> Graph<MmapSource> {
        Graph::of(super::map(path).unwrap().1, &Memory::unlimited()).unwrap()
    }

    /// A commit is lost when it is found twice with nobody at the file. One that is whole at the
    /// second look was being written, one that is another then is of a writer that came since,
    /// and one found twice beside a writer, or where nothing tells if there is one, is not
    /// settled. Only what a writer may be at is waited for.
    #[test]
    fn a_commit_is_lost_when_it_is_found_twice_with_nobody_at_the_file() {
        let lost = |generation| {
            let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
            for name in (0..generation).map(|i| i.to_string()) {
                w.add_section(&name, Kind::PRIVATE, b"x", None).unwrap();
                w.commit().unwrap();
            }
            let mut bytes = w.into_sink().into_inner();
            // The header block of the last commit.
            bytes[4096 * usize::from(generation % 2 == 0)..][..4096].fill(0);
            let file = Container::open(MemorySource::new(bytes)).unwrap();
            lost_commit(&file).unwrap().unwrap()
        };
        let (two, three) = (lost(2), lost(3));
        assert_eq!((two.generation, three.generation), (Some(2), Some(3)));
        for (looks, alone, found, waits) in [
            (vec![None], true, Newest::Whole, false),
            (
                vec![Some(&two), Some(&two)],
                true,
                Newest::Lost(two.clone()),
                false,
            ),
            (vec![Some(&two), None], true, Newest::Whole, false),
            (
                vec![Some(&two), Some(&three)],
                true,
                Newest::Unsettled,
                false,
            ),
            (vec![Some(&two), None], false, Newest::Whole, true),
            (vec![Some(&two), Some(&two)], false, Newest::Unsettled, true),
        ] {
            let (mut looks, mut waited) = (looks.into_iter(), false);
            let look = || Ok::<_, ()>(looks.next().unwrap().cloned());
            assert_eq!(settled(look, || alone, || waited = true), Ok(found));
            assert_eq!((looks.next(), waited), (None, waits));
        }
    }
}
