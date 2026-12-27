// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph that [`build`](crate::build) wrote, opened for reading: its out-adjacency,
//! its in-adjacency when the file holds one (a directed graph), its identifier
//! dictionary and what its provenance says (`docs/api-sketch.md` § 3.2).
//!
//! Opening reads the header, the table of contents, the small sections (each checked
//! against its hash: `everygraph_format::verify`, [`Depth::Fast`]) and the index of each
//! adjacency, which is held in memory under the budget. The data part, the statistics
//! (`docs/spec/eg-adjacency.md` § 3.3) and the dictionary's large arrays are read on
//! demand from the source.

use std::fmt;

use everygraph_core::par::{self, ThreadsError};
use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, ReadError, Reservation, widen,
};
use everygraph_format::adjacency::{
    AdjacencyEvents, AdjacencyIndex, AdjacencyStats, DegreeProfile, FormatError, InLists,
    ListCounts, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
use everygraph_format::container::{Container, ContainerError, Kind, Section};
use everygraph_format::verify::{Depth, verify};

use crate::build::{
    BuildError, IN_DATA, IN_EVENTS, IN_INDEX, IN_STATS, OUT_DATA, OUT_EVENTS, OUT_INDEX, OUT_STATS,
    PROVENANCE, read_section,
};
use crate::ids::{Dictionary, DictionaryError};

/// The sections of the out-adjacency, in the order of [`Lists::names`].
const OUT: [&str; 4] = [OUT_INDEX, OUT_DATA, OUT_EVENTS, OUT_STATS];

/// Why a graph file cannot be opened.
#[derive(Debug)]
#[non_exhaustive]
pub enum OpenError {
    /// The source failed to deliver bytes.
    Read(ReadError),
    /// The file is not a graph, or fails its quick integrity check: the section it is
    /// in (`None` for the header and the table of contents) and what is wrong.
    Corrupt {
        /// The section, if the problem is in one.
        section: Option<String>,
        /// What is wrong: one sentence, without a full stop.
        what: String,
    },
    /// The index of the out-adjacency does not fit the budget.
    Budget(InsufficientBudget),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => e.fmt(f),
            Self::Corrupt {
                section: Some(s),
                what,
            } => write!(f, "{s}: {what}"),
            Self::Corrupt {
                section: None,
                what,
            } => f.write_str(what),
            Self::Budget(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for OpenError {}

fn corrupt(section: &str, what: impl fmt::Display) -> OpenError {
    OpenError::Corrupt {
        section: Some(section.to_owned()),
        what: what.to_string(),
    }
}

impl From<ContainerError> for OpenError {
    fn from(e: ContainerError) -> Self {
        match e {
            ContainerError::Read(e) => Self::Read(e),
            other => Self::Corrupt {
                section: None,
                what: other.to_string(),
            },
        }
    }
}

/// A pool that could not be started: the system refused a thread, which a read reports
/// as a failure of the system.
fn no_thread(e: ThreadsError) -> OpenError {
    OpenError::Read(ReadError::Backend(Box::new(e)))
}

/// One adjacency of a graph file: its index, held in memory, and its section names.
struct Lists {
    index: AdjacencyIndex,
    _held: Reservation,
    /// Its index, data, events and statistics sections.
    names: [&'static str; 4],
}

impl Lists {
    fn open<S: ByteSource>(
        file: &Container<S>,
        names: [&'static str; 4],
        memory: &Memory,
    ) -> Result<Self, OpenError> {
        let [index_name, data, ..] = names;
        let mut held = Reservation::empty(memory, "adjacency index", MemoryKind::Anonymous);
        let bytes = read_section(file.source(), file.get(index_name), index_name, &mut held)
            .map_err(|e| match e {
                BuildError::Budget(b) => OpenError::Budget(b),
                BuildError::Container(ContainerError::Read(e)) => OpenError::Read(e),
                other => corrupt(index_name, other),
            })?;
        let index =
            AdjacencyIndex::parse(&bytes).map_err(|e: FormatError| corrupt(index_name, e))?;
        drop(bytes);
        let heap = u64::try_from(index.heap_bytes()).unwrap_or(u64::MAX);
        held.try_resize(heap).map_err(OpenError::Budget)?;
        if file.get(data).map(|e| e.len) != Some(index.data_bytes()) {
            return Err(corrupt(data, "its length is not the one its index gives"));
        }
        Ok(Self {
            index,
            _held: held,
            names,
        })
    }

    /// The statistics of this adjacency, under `memory`: its [`record`], or the degree
    /// counts from the index.
    fn stats<S: ByteSource>(
        &self,
        file: &Container<S>,
        memory: &Memory,
    ) -> Result<Stats, OpenError> {
        let mut held = Reservation::empty(memory, "adjacency statistics", MemoryKind::Anonymous);
        let index = &self.index;
        let (profile, lists, in_lists) = match record(file, index, self.names, &mut held)? {
            Some(read) => {
                let (degrees, lists, in_lists) = read.into_parts();
                (degrees, Some(lists), in_lists)
            }
            None => {
                held.try_grow(widen(STATS_HEAP_BYTES))
                    .map_err(OpenError::Budget)?;
                (DegreeProfile::of(index), None, None)
            }
        };
        held.try_resize(widen(profile.heap_bytes()))
            .map_err(OpenError::Budget)?;
        Ok(Stats {
            profile,
            lists,
            in_lists,
            held,
        })
    }
}

/// The `.stats` record of the out-adjacency of `file`, whose index is `index`, with what it
/// holds on the heap in `held`; `None` for a file without one that this reader can use
/// (another kind, version or length, or counted from other sections): the section is
/// optional (`docs/spec/eg-adjacency.md` § 3.3).
///
/// # Errors
///
/// As [`Graph::stats`].
pub fn out_record<S: ByteSource>(
    file: &Container<S>,
    index: &AdjacencyIndex,
    held: &mut Reservation,
) -> Result<Option<AdjacencyStats>, OpenError> {
    record(file, index, OUT, held)
}

/// [`out_record`] of the adjacency whose sections `names` gives.
fn record<S: ByteSource>(
    file: &Container<S>,
    index: &AdjacencyIndex,
    [index_name, data, _, stats]: [&'static str; 4],
    held: &mut Reservation,
) -> Result<Option<AdjacencyStats>, OpenError> {
    let Some(entry) = file.get(stats).filter(|entry| {
        entry.kind == Kind::ADJACENCY_STATS && entry.len <= widen(MAX_SECTION_BYTES)
    }) else {
        return Ok(None);
    };
    // Read on the stack: the heap a record read takes is the entries per range the profile
    // keeps.
    let mut buf = [0; MAX_SECTION_BYTES];
    let bytes = &mut buf[..usize::try_from(entry.len).unwrap_or(0)];
    file.source()
        .read_at(entry.offset, bytes)
        .map_err(OpenError::Read)?;
    held.try_grow(widen(DegreeProfile::heap_bytes_for(index.nodes())))
        .map_err(OpenError::Budget)?;
    let hash = |name| file.get(name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(&hash(index_name), &hash(data));
    AdjacencyStats::parse(bytes, index, &binding).map_err(|e| corrupt(stats, e))
}

/// The statistics of one adjacency of a graph file ([`Graph::stats`]).
#[derive(Debug)]
#[non_exhaustive]
pub struct Stats {
    /// The degree counts: from the `.stats` section, or, for a file without one that
    /// this reader can use, counted from the index. The same either way.
    pub profile: DegreeProfile,
    /// The loops and log-gap bits, from the `.stats` section; `None` without one.
    pub lists: Option<ListCounts>,
    /// The size of the in-lists, from a `.stats` section of version 2; `None` (not
    /// known) without one.
    pub in_lists: Option<InLists>,
    /// What the budget holds for them.
    pub held: Reservation,
}

/// A graph file, open.
pub struct Graph<S> {
    file: Container<S>,
    out: Lists,
    inn: Option<Lists>,
    directed: bool,
    edges: u64,
    weight: Option<String>,
    time: Option<String>,
}

impl<S> fmt::Debug for Graph<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graph")
            .field("nodes", &self.out.index.nodes())
            .field("edges", &self.edges)
            .field("directed", &self.directed)
            .finish_non_exhaustive()
    }
}

impl<S: ByteSource + Sync> Graph<S> {
    /// Opens the graph held by `source`, with the index under `memory`. Its parallel
    /// work runs on the call's pool ([`par::in_call`]).
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] for a file that is not a graph or fails the quick check;
    /// [`OpenError::Read`] when the source fails or no thread can be started;
    /// [`OpenError::Budget`] when an index does not fit.
    pub fn open(source: S, memory: &Memory) -> Result<Self, OpenError> {
        let report = par::in_call(|| verify(&source, Depth::Fast, memory))
            .map_err(no_thread)?
            .map_err(OpenError::Read)?;
        if let Some(p) = report.problems.into_iter().next() {
            return Err(OpenError::Corrupt {
                section: p.section,
                what: p.what,
            });
        }
        let file = Container::open(source)?;
        let provenance = file.read_provenance(PROVENANCE).map_err(|e| match e {
            ContainerError::Read(e) => OpenError::Read(e),
            other => corrupt(PROVENANCE, other),
        })?;
        let parameter = |key: &str| {
            provenance
                .parameters
                .get(key)
                .ok_or_else(|| corrupt(PROVENANCE, format!("no parameter {key}")))
        };
        let directed = parameter("directed")?
            .parse()
            .map_err(|_| corrupt(PROVENANCE, "directed is not true or false"))?;
        let edges = parameter("counts.edges")?
            .parse()
            .map_err(|_| corrupt(PROVENANCE, "counts.edges is not a count"))?;
        let (out, inn) = par::in_call(|| {
            let out = Lists::open(&file, OUT, memory)?;
            let inn = match file.get(IN_INDEX) {
                Some(_) => Some(Lists::open(
                    &file,
                    [IN_INDEX, IN_DATA, IN_EVENTS, IN_STATS],
                    memory,
                )?),
                None => None,
            };
            Ok::<_, OpenError>((out, inn))
        })
        .map_err(no_thread)??;
        let agree = |i: &AdjacencyIndex, o: &AdjacencyIndex| {
            (i.nodes(), i.entries(), i.has_events()) == (o.nodes(), o.entries(), o.has_events())
        };
        if inn.as_ref().is_some_and(|i| !agree(&i.index, &out.index)) {
            return Err(corrupt(
                IN_INDEX,
                "its nodes, entries or events flag are not the out-adjacency's",
            ));
        }
        Ok(Self {
            file,
            out,
            inn,
            directed,
            edges,
            weight: provenance.parameters.get("weight").cloned(),
            time: provenance.parameters.get("time").cloned(),
        })
    }

    /// Nodes.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.out.index.nodes()
    }

    /// Stored edges: every event counts (`docs/api-sketch.md` § 3.2, `num_edges`).
    #[must_use]
    pub fn edges(&self) -> u64 {
        self.edges
    }

    /// Whether the graph is directed.
    #[must_use]
    pub fn directed(&self) -> bool {
        self.directed
    }

    /// The weight column declared when the graph was read, if one was.
    #[must_use]
    pub fn weight(&self) -> Option<&str> {
        self.weight.as_deref()
    }

    /// The index of the out-adjacency: the lists of an undirected graph.
    #[must_use]
    pub fn index(&self) -> &AdjacencyIndex {
        &self.out.index
    }

    /// The statistics of the out-adjacency (`docs/spec/eg-adjacency.md` § 3.3), read
    /// under `memory`: from its `.stats` section, or for a file without one that this
    /// reader can use, the degree counts from one pass over the index.
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] for a version-1 record that breaks a rule;
    /// [`OpenError::Read`] when the source fails; [`OpenError::Budget`] when the counts
    /// do not fit.
    pub fn stats(&self, memory: &Memory) -> Result<Stats, OpenError> {
        self.out.stats(&self.file, memory)
    }

    /// The data part of the out-adjacency.
    ///
    /// # Errors
    ///
    /// None for a file that [`open`](Self::open) accepted; the container's error
    /// otherwise.
    pub fn data(&self) -> Result<Section<'_, S>, ContainerError> {
        self.file.section(self.out.names[1])
    }

    /// The number of events of each entry of the out-adjacency, from its `.events`
    /// section, with the reservation under `memory` of the sequence it decodes when first
    /// read (twice the section: its words and their select samples); `None` when no pair
    /// repeats, so that every entry has one event.
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] for a section that is not the index's, or that is not
    /// held in memory (a map or a heap buffer); [`OpenError::Budget`] when the sequence
    /// does not fit.
    pub fn events(
        &self,
        memory: &Memory,
    ) -> Result<Option<(AdjacencyEvents<'_>, Reservation)>, OpenError> {
        self.events_of(&self.out, memory)
    }

    /// The index of the in-adjacency of a directed graph (DESIGN D6); `None` when the
    /// file does not hold one: an undirected graph, or one built without it.
    #[must_use]
    pub fn in_index(&self) -> Option<&AdjacencyIndex> {
        self.inn.as_ref().map(|l| &l.index)
    }

    /// As [`stats`](Self::stats), for the in-adjacency; `None` when the file holds no
    /// in-adjacency.
    ///
    /// # Errors
    ///
    /// As for [`stats`](Self::stats).
    pub fn in_stats(&self, memory: &Memory) -> Result<Option<Stats>, OpenError> {
        self.inn
            .as_ref()
            .map(|l| l.stats(&self.file, memory))
            .transpose()
    }

    /// The data part of the in-adjacency.
    ///
    /// # Errors
    ///
    /// [`ContainerError::NoSuchSection`] when the file holds no in-adjacency.
    pub fn in_data(&self) -> Result<Section<'_, S>, ContainerError> {
        self.file
            .section(self.inn.as_ref().map_or(IN_DATA, |l| l.names[1]))
    }

    /// As [`events`](Self::events), for the in-adjacency; `None` as well when the file
    /// holds no in-adjacency.
    ///
    /// # Errors
    ///
    /// As [`events`](Self::events).
    pub fn in_events(
        &self,
        memory: &Memory,
    ) -> Result<Option<(AdjacencyEvents<'_>, Reservation)>, OpenError> {
        self.inn
            .as_ref()
            .map_or(Ok(None), |l| self.events_of(l, memory))
    }

    fn events_of<'a>(
        &'a self,
        lists: &'a Lists,
        memory: &Memory,
    ) -> Result<Option<(AdjacencyEvents<'a>, Reservation)>, OpenError> {
        if !lists.index.has_events() {
            return Ok(None);
        }
        let name = lists.names[2];
        let entry = self
            .file
            .get(name)
            .ok_or_else(|| corrupt(name, "missing, though the index announces it"))?;
        let bytes = self
            .file
            .source()
            .slice(entry.offset..entry.offset + entry.len)
            .ok_or_else(|| corrupt(name, "not held in memory"))?;
        let held = memory
            .reserve(
                "adjacency events",
                MemoryKind::Anonymous,
                entry.len.saturating_mul(2),
            )
            .map_err(OpenError::Budget)?;
        let events = AdjacencyEvents::parse(bytes, &lists.index).map_err(|e| corrupt(name, e))?;
        Ok(Some((events, held)))
    }

    /// The identifier dictionary, whose resident part is held under `memory`.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Corrupt`] for a dictionary that does not match the adjacency;
    /// budget and read errors.
    pub fn dictionary<'a>(
        &'a self,
        memory: &'a Memory,
    ) -> Result<Dictionary<'a, Section<'a, S>>, DictionaryError> {
        let d = Dictionary::open(memory.accountant(), |name| self.file.section(name).ok())?;
        if d.len() != self.nodes() {
            return Err(DictionaryError::Corrupt(
                "the dictionary and the adjacency differ in nodes",
            ));
        }
        Ok(d)
    }

    /// The edge columns declared when the graph was read, each once, in name order: its
    /// weight and its time. The columns the build derives from them (a pair's sum, its
    /// first and last time) and the edge count of each pair are not named.
    #[must_use]
    pub fn edge_columns(&self) -> Vec<&str> {
        let mut names: Vec<&str> = [&self.weight, &self.time]
            .into_iter()
            .filter_map(Option::as_deref)
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The container.
    #[must_use]
    pub fn container(&self) -> &Container<S> {
        &self.file
    }
}
