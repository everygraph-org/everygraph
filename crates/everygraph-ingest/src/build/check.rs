// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The check of a built graph ([`check`]).

use std::alloc::Allocator;

use everygraph_core::{ByteSource, Memory, MemoryError, MemoryKind, Reservation, widen};
use everygraph_format::adjacency::lines::{AdjacencyIndex, IndexError};
use everygraph_format::adjacency::{AdjacencyEvents, FormatError};
use everygraph_format::container::{Container, ContainerError, Entry, HASH_CHUNK, Kind};

use super::{
    BuildError, IN_DATA, IN_EVENTS, IN_INDEX, Names, OUT, OUT_EVENTS, Progress, Stoppable,
    transpose,
};
use crate::ids::{Dictionary, DictionaryError};

/// What [`check`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Checked {
    /// Sections whose bytes match their hash: all of them.
    pub sections: usize,
    /// Nodes of the out-adjacency and of the dictionary.
    pub nodes: u32,
    /// Entries of the out-adjacency.
    pub entries: u64,
    /// Stored events, when the graph has a `.events` section.
    pub events: Option<u64>,
    /// Whether the file holds the in-adjacency.
    pub in_adjacency: bool,
}

/// Reads a graph file back and checks it: every section against its hash, the index of
/// the out-adjacency, its `.events` section whole when the index announces one (and
/// none otherwise, under any name of kind 5), and the dictionary's sections, which
/// must have as many keys as the adjacency has nodes. An in-adjacency is checked the
/// same way, and must have the nodes, the entries and the events of the out-adjacency
/// (`docs/spec/eg-adjacency.md` § 5); that it is the transpose is for
/// `everygraph_format::verify`.
///
/// # Errors
///
/// [`BuildError::Container`] when the file or a section is damaged,
/// [`BuildError::Format`] for an invalid adjacency, [`BuildError::Dictionary`] for an
/// invalid dictionary, [`BuildError::Budget`] when the index does not fit `memory`,
/// [`BuildError::Stopped`] when `progress` asked to stop (checked at every read).
pub fn check<S: ByteSource>(
    source: S,
    memory: &Memory,
    progress: &dyn Progress,
) -> Result<Checked, BuildError> {
    let source = Stoppable { source, progress };
    check_all(source, memory).map_err(|e| {
        if progress.stopped() {
            BuildError::Stopped
        } else {
            e
        }
    })
}

fn check_all<S: ByteSource>(source: S, memory: &Memory) -> Result<Checked, BuildError> {
    let file = Container::open(source)?;
    {
        let _buffer = memory.reserve("checking", MemoryKind::Anonymous, widen(HASH_CHUNK))?;
        file.verify_all()?;
    }
    let stray = file.entries().iter().any(|e| {
        (e.kind == Kind::ADJACENCY_EVENTS) != (&*e.name == OUT_EVENTS || &*e.name == IN_EVENTS)
    });
    if stray {
        return Err(FormatError::Invalid(
            "a section of kind 5 that is not adjacency.out.events or adjacency.in.events",
        )
        .into());
    }
    let (nodes, entries, events) = check_adjacency(&file, OUT, memory)?;
    let in_adjacency = file.get(IN_INDEX).is_some() || file.get(IN_DATA).is_some();
    if in_adjacency && check_adjacency(&file, transpose::IN, memory)? != (nodes, entries, events) {
        return Err(FormatError::Invalid(
            "the in-adjacency differs from the out-adjacency in nodes, entries or events",
        )
        .into());
    }
    let dictionary = Dictionary::open(memory.accountant(), |name| file.section(name).ok())
        .map_err(|e| match e {
            // The sections are the file's, not the scratch's.
            DictionaryError::Read(e) => ContainerError::Read(e).into(),
            e => BuildError::from(e),
        })?;
    if dictionary.len() != nodes {
        return Err(
            DictionaryError::Corrupt("the dictionary and the adjacency differ in nodes").into(),
        );
    }
    Ok(Checked {
        sections: file.entries().len(),
        nodes,
        entries,
        events,
        in_adjacency,
    })
}

/// The nodes, entries and stored events (with a `.events` section) of the adjacency
/// `names`, whose index and `.events` section are checked.
fn check_adjacency<S: ByteSource>(
    file: &Container<S>,
    names: Names,
    memory: &Memory,
) -> Result<(u32, u64, Option<u64>), BuildError> {
    let index = open_index(file.source(), file.get(names.index), names.index, memory)?;
    let data = file
        .get(names.data)
        .ok_or_else(|| ContainerError::NoSuchSection(names.data.into()))?;
    if data.len != index.data_bytes() {
        return Err(FormatError::Length {
            expected: index.data_bytes(),
            actual: data.len,
        }
        .into());
    }
    let events = match (index.has_events(), file.get(names.events)) {
        (true, entry @ Some(_)) => {
            let mut held = Reservation::empty(memory, "checking", MemoryKind::Anonymous);
            let bytes = read_section(file.source(), entry, names.events, &mut held)?;
            let events = AdjacencyEvents::parse(&bytes, &index)?;
            events.check()?;
            Some(events.events())
        }
        (false, None) => None,
        _ => {
            return Err(
                FormatError::Invalid("index flag bit 1 and the .events section disagree").into(),
            );
        }
    };
    Ok((index.nodes(), index.entries(), events))
}

/// The index in section `name` of the container in `source` (`entry` its entry), held in
/// `memory`.
pub(super) fn open_index<R: ByteSource>(
    source: &R,
    entry: Option<&Entry>,
    name: &str,
    memory: &Memory,
) -> Result<AdjacencyIndex, BuildError> {
    let entry = entry.ok_or_else(|| ContainerError::NoSuchSection(name.into()))?;
    AdjacencyIndex::open(source, entry, memory).map_err(|e| match e {
        IndexError::Read(e) => ContainerError::Read(e).into(),
        IndexError::Damaged => ContainerError::Damaged { name: name.into() }.into(),
        IndexError::Memory(e) => e.into(),
        IndexError::Format(e) => e.into(),
    })
}

/// Section `name` of the container in `source` (`entry` its entry) read whole into
/// memory, for which `held` grows by three times its length: the bytes and what a parser
/// builds beside them (the copy of an `.events` sequence, a column's layout). The
/// bytes come from the pages of `held`'s accountant, so a large section is given back to
/// the system, or kept for reuse inside the ledger, when it is dropped.
pub(crate) fn read_section<R: ByteSource>(
    source: &R,
    entry: Option<&Entry>,
    name: &str,
    held: &mut Reservation,
) -> Result<Vec<u8, &'static (dyn Allocator + Sync)>, BuildError> {
    let entry = entry.ok_or_else(|| ContainerError::NoSuchSection(name.into()))?;
    let len = usize::try_from(entry.len).map_err(|_| BuildError::TooLarge("a section"))?;
    held.try_grow(entry.len.saturating_mul(3))?;
    let mut bytes = Vec::new_in(held.memory().pages().allocator());
    bytes
        .try_reserve_exact(len)
        .map_err(|_| MemoryError::AllocationFailed {
            purpose: "a section read whole",
            bytes: entry.len,
        })?;
    bytes.resize(len, 0);
    source
        .read_at(entry.offset, &mut bytes)
        .map_err(|e| BuildError::Container(ContainerError::Read(e)))?;
    Ok(bytes)
}
