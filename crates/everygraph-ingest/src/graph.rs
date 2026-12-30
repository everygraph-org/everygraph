// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph that [`build`](crate::build) wrote, opened for reading: its out-adjacency,
//! its in-adjacency when the file holds one (a directed graph), its identifier
//! dictionary and what its provenance says (`docs/api-sketch.md` § 3.2).
//!
//! Opening reads the header, the table of contents, the record of the graph
//! (`everygraph_format::verify`, [`Depth::Quick`]) and the index of each adjacency, which is
//! held in memory under the budget. The data part, the statistics
//! (`docs/spec/eg-adjacency.md` § 3.3) and the dictionary's large arrays are read on demand
//! from the source, and each block of them is checked at its first read
//! (`docs/spec/eg-container.md` § 7).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_core::par::{self, ThreadsError};
use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryError, MemoryKind, ReadError, Reservation,
    SEGMENT_ALIGN, widen,
};
use everygraph_format::adjacency::{
    AdjacencyEvents, AdjacencyIndex, AdjacencyStats, DegreeProfile, EventPlaces, InLists,
    ListCounts, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
use everygraph_format::container::{self, Container, ContainerError, Entry, Kind, Section};
use everygraph_format::verify::{self, Depth};

use crate::build::{
    BuildError, IN_DATA, IN_EVENTS, IN_INDEX, IN_STATS, OUT_DATA, OUT_EVENTS, OUT_INDEX, OUT_STATS,
    open_index,
};
use crate::ids::{Dictionary, DictionaryError, NodeTypes};

/// The sections of the out-adjacency, in the order of [`Lists::names`].
const OUT: [&str; 4] = [OUT_INDEX, OUT_DATA, OUT_EVENTS, OUT_STATS];
/// Those of the in-adjacency.
const IN: [&str; 4] = [IN_INDEX, IN_DATA, IN_EVENTS, IN_STATS];

/// What the statistics of an adjacency are held as.
const STATISTICS: &str = "adjacency statistics";
/// What the events of an adjacency are held as.
const EVENTS: &str = "adjacency events";
/// What their places are held as.
pub const PLACES: &str = "places of events";

/// What opening a graph file takes in the ledger, piece by piece in the order that they are
/// opened: counted from the table of contents, the record of the graph and the heads of its
/// sections, before any of it is taken. So a budget that does not hold it is refused once,
/// with all of it, and no piece of an opening that fits is refused after another.
///
/// A piece of a damaged file may not be counted: its opening then says what is wrong.
#[derive(Clone, Debug, Default)]
pub struct Opening {
    /// What the pieces before keep.
    kept: Vec<(&'static str, u64)>,
    /// What is held where the most is.
    most: Vec<(&'static str, u64)>,
}

/// The bytes together.
fn sum(pieces: &[(&'static str, u64)]) -> u64 {
    pieces.iter().fold(0, |sum, (_, b)| sum.saturating_add(*b))
}

/// `pieces` with `bytes` more of `name`: those of one name are one, as a refusal names them.
fn add(pieces: &mut Vec<(&'static str, u64)>, name: &'static str, bytes: u64) {
    match pieces.iter_mut().find(|piece| piece.0 == name) {
        Some((_, held)) => *held = held.saturating_add(bytes),
        None => pieces.push((name, bytes)),
    }
}

impl Opening {
    /// The opening with a piece that takes `most` bytes while it is opened and keeps `kept`.
    #[must_use]
    pub fn with(mut self, name: &'static str, most: u64, kept: u64) -> Self {
        let mut now = self.kept.clone();
        add(&mut now, name, most);
        if sum(&now) > sum(&self.most) {
            self.most = now;
        }
        if kept > 0 {
            add(&mut self.kept, name, kept);
        }
        self
    }

    /// What is held together where the opening holds the most.
    #[must_use]
    pub fn most(&self) -> &[(&'static str, u64)] {
        &self.most
    }

    /// The bytes of [`most`](Self::most).
    #[must_use]
    pub fn peak(&self) -> u64 {
        sum(&self.most)
    }

    /// The bytes that it keeps for the open graph.
    #[must_use]
    pub fn kept(&self) -> u64 {
        sum(&self.kept)
    }

    /// With what checks the blocks of `file`: what [`Container::within`] takes.
    #[must_use]
    pub fn checks<S: ByteSource>(self, file: &Container<S>) -> Self {
        let held = file.checks_bytes();
        self.with(container::CHECKS, held, held)
    }

    /// With what checks the blocks of `file` and the index of each adjacency: what
    /// [`Graph::open`] takes.
    #[must_use]
    pub fn graph<S: ByteSource>(self, file: &Container<S>) -> Self {
        adjacencies(file).fold(self.checks(file), |opening, [index, ..]| {
            let len = file.get(index).map_or(0, |entry| entry.len);
            // The index starts at a multiple of the pages (`AdjacencyIndex::heap_bytes`).
            let held = len + widen(SEGMENT_ALIGN) - 1;
            opening.with("adjacency index", held, held)
        })
    }

    /// With the statistics of each adjacency of `file`: what [`Graph::stats`] and
    /// [`Graph::in_stats`] take.
    #[must_use]
    pub fn stats<S: ByteSource>(self, file: &Container<S>) -> Self {
        let nodes = Recorded::of(file).ok().and_then(|recorded| recorded.nodes);
        // Of any number of nodes, the counts per range are few.
        let kept = widen(DegreeProfile::heap_bytes_for(nodes.unwrap_or(u32::MAX)));
        // Whether a record can be used, or its counts are made again, only its read says.
        let most = widen(STATS_HEAP_BYTES);
        adjacencies(file).fold(self, |opening, _| opening.with(STATISTICS, most, kept))
    }

    /// With the events of each adjacency of `file` that has some: what [`Graph::events`] and
    /// [`Graph::in_events`] take.
    #[must_use]
    pub fn events<S: ByteSource>(self, file: &Container<S>) -> Self {
        adjacencies(file).fold(self, |opening, [_, _, events, _]| {
            let held = file.get(events).map_or(0, |entry| events_bytes(entry.len));
            opening.with(EVENTS, held, held)
        })
    }

    /// With the places of the events of each adjacency of `file` that has some
    /// ([`places_bytes`]), which a graph opened for calls keeps for its queries.
    #[must_use]
    pub fn places<S: ByteSource>(self, file: &Container<S>) -> Self {
        let held = places_bytes(file);
        self.with(PLACES, held, held)
    }

    /// With the check of the identifiers of `file` on one thread ([`Dictionary::verify`]),
    /// which are open for it alone.
    #[must_use]
    pub fn checked_identifiers<S: ByteSource>(self, file: &Container<S>) -> Self {
        let buffer = Dictionary::checking(|name| file.find(name));
        (self.identifiers(file)).with(crate::ids::CHECK, buffer.unwrap_or(0), 0)
    }

    /// With the identifiers of `file`: what [`Graph::dictionary`] takes.
    #[must_use]
    pub fn identifiers<S: ByteSource>(self, file: &Container<S>) -> Self {
        match Dictionary::opening(|name| file.find(name)) {
            Some((most, kept)) => self.with("identifiers", most, kept),
            None => self,
        }
    }
}

/// The sections of each adjacency that `file` holds, the out-adjacency first.
fn adjacencies<S: ByteSource>(file: &Container<S>) -> impl Iterator<Item = [&'static str; 4]> {
    [OUT, IN]
        .into_iter()
        .filter(|[index, ..]| file.get(index).is_some())
}

/// The most bytes that the places of the events of the adjacencies of `file` hold
/// ([`EventPlaces`]), from the lengths of their sections: 0 when no pair repeats.
pub fn places_bytes<S: ByteSource>(file: &Container<S>) -> u64 {
    let of = |[_, _, events, _]: [&str; 4]| match file.get(events) {
        // An entry takes a bit or more.
        Some(entry) => EventPlaces::bytes(entry.len.saturating_mul(8)),
        None => 0,
    };
    adjacencies(file).map(of).fold(0, u64::saturating_add)
}

/// What the events of a section of `len` bytes hold once they are decoded: their words and
/// their select samples.
fn events_bytes(len: u64) -> u64 {
    len.saturating_mul(2)
}

/// Why a graph file cannot be opened.
#[derive(Debug)]
#[non_exhaustive]
pub enum OpenError {
    /// The source failed to deliver bytes, or gave some that are not those that were written
    /// ([`ReadError::Damaged`]).
    Read(ReadError),
    /// The file is not a graph: the section it is in (`None` for the header and the table of
    /// contents) and what is wrong.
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
            ContainerError::Read(e) => e.into(),
            ContainerError::Memory(e) => e.into(),
            other => Self::Corrupt {
                section: None,
                what: other.to_string(),
            },
        }
    }
}

impl From<ReadError> for OpenError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<MemoryError> for OpenError {
    fn from(e: MemoryError) -> Self {
        match e {
            MemoryError::Budget(refused) => Self::Budget(refused),
            // The system refused what the budget had room for.
            e => Self::Read(ReadError::Backend(Box::new(e))),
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
        let index = open_index(file.source(), file.get(index_name), index_name, memory).map_err(
            |e| match e {
                BuildError::Budget(b) => OpenError::Budget(b),
                BuildError::Memory(e) => e.into(),
                BuildError::Container(e) => e.into(),
                other => corrupt(index_name, other),
            },
        )?;
        if file.get(data).map(|e| e.len) != Some(index.data_bytes()) {
            return Err(corrupt(data, "its length is not the one its index gives"));
        }
        Ok(Self { index, names })
    }

    /// The statistics of this adjacency, under `memory`: its [`record`], or the degree
    /// counts from the index.
    fn stats<S: ByteSource>(
        &self,
        file: &Container<S>,
        memory: &Memory,
    ) -> Result<Stats, OpenError> {
        let mut held = Reservation::empty(memory, STATISTICS, MemoryKind::Anonymous);
        let index = &self.index;
        let (profile, lists, in_lists) = match record(file, index, self.names, &mut held)? {
            Some(read) => {
                let (degrees, lists, in_lists) = read.into_parts();
                (degrees, Some(lists), Some(in_lists))
            }
            None => {
                held.try_resize(widen(STATS_HEAP_BYTES))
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

/// The `.stats` record of each adjacency of `file`, the out-adjacency first, before its index is
/// read: `None` where the file holds no such adjacency, or no record of it that this reader can
/// use. What they hold, a few kilobytes, is in no budget.
///
/// # Errors
///
/// As [`Graph::stats`].
pub fn stated<S: ByteSource>(
    file: &Container<S>,
) -> Result<[Option<AdjacencyStats>; 2], OpenError> {
    let of = |names| {
        let Some((bytes, len, binding)) = record_bytes(file, names)? else {
            return Ok(None);
        };
        AdjacencyStats::stated(&bytes[..len], &binding).map_err(|e| corrupt(names[3], e))
    };
    Ok([of(OUT)?, of(IN)?])
}

/// [`out_record`] of the adjacency whose sections `names` gives.
fn record<S: ByteSource>(
    file: &Container<S>,
    index: &AdjacencyIndex,
    names: [&'static str; 4],
    held: &mut Reservation,
) -> Result<Option<AdjacencyStats>, OpenError> {
    let Some((bytes, len, binding)) = record_bytes(file, names)? else {
        return Ok(None);
    };
    // The heap a record takes is the entries per range that the profile keeps.
    held.try_grow(widen(DegreeProfile::heap_bytes_for(index.nodes())))
        .map_err(OpenError::Budget)?;
    AdjacencyStats::parse(&bytes[..len], index, &binding).map_err(|e| corrupt(names[3], e))
}

/// The bytes of a `.stats` section, which are on the stack, how many they are, and what binds
/// them to the sections that they were counted from.
type RecordBytes = ([u8; MAX_SECTION_BYTES], usize, [u8; 32]);

/// Those of the adjacency whose sections `names` gives; `None` for a section that the file does
/// not hold, or that is of another kind or longer than any record.
fn record_bytes<S: ByteSource>(
    file: &Container<S>,
    [index, data, _, stats]: [&'static str; 4],
) -> Result<Option<RecordBytes>, OpenError> {
    let usable = |entry: &&Entry| {
        entry.kind == Kind::ADJACENCY_STATS && entry.len <= widen(MAX_SECTION_BYTES)
    };
    let Some(entry) = file.get(stats).filter(usable) else {
        return Ok(None);
    };
    let mut bytes = [0; MAX_SECTION_BYTES];
    let len = usize::try_from(entry.len).unwrap_or(0);
    file.section(stats)?.read_at(0, &mut bytes[..len])?;
    let hash = |name| file.get(name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(&hash(index), &hash(data));
    Ok(Some((bytes, len, binding)))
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
    /// The size of the in-lists, from the `.stats` section; `None` (not known) without one.
    pub in_lists: Option<InLists>,
    /// What the budget holds for them.
    pub held: Reservation,
}

/// What the record of a graph file says of its graph.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Recorded {
    /// The nodes, where it counts them.
    pub nodes: Option<u32>,
    /// Stored edges: every event counts.
    pub edges: u64,
    /// Whether the graph is directed.
    pub directed: bool,
    /// The weight column declared when the graph was read, if one was.
    pub weight: Option<String>,
    /// The time column declared when the graph was read, if one was.
    pub time: Option<String>,
}

impl Recorded {
    /// That of the graph of `file`, before any of it is opened.
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] for a file without a record of a graph; [`OpenError::Read`].
    pub fn of<S: ByteSource>(file: &Container<S>) -> Result<Self, OpenError> {
        let mut parameters = match file.graph_record() {
            Ok(record) => record.parameters,
            Err(e @ ContainerError::Read(_)) => return Err(e.into()),
            Err(e) => return Err(corrupt(OUT_INDEX, e)),
        };
        let mut given = |key: &str| {
            let missing = || corrupt(OUT_INDEX, format!("its record has no parameter {key}"));
            parameters.remove(key).ok_or_else(missing)
        };
        let directed = given("directed")?
            .parse()
            .map_err(|_| corrupt(OUT_INDEX, "directed is not true or false in its record"))?;
        let edges = given("counts.edges")?
            .parse()
            .map_err(|_| corrupt(OUT_INDEX, "counts.edges is not a count in its record"))?;
        Ok(Self {
            nodes: given("counts.nodes").ok().and_then(|n| n.parse().ok()),
            edges,
            directed,
            weight: parameters.remove("weight"),
            time: parameters.remove("time"),
        })
    }
}

/// A graph file, open.
pub struct Graph<S> {
    file: Container<S>,
    out: Lists,
    inn: Option<Lists>,
    recorded: Recorded,
}

impl<S> fmt::Debug for Graph<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graph")
            .field("nodes", &self.out.index.nodes())
            .field("edges", &self.recorded.edges)
            .field("directed", &self.recorded.directed)
            .finish_non_exhaustive()
    }
}

impl<S: ByteSource + Sync> Graph<S> {
    /// Opens the graph held by `source`, as [`of`](Self::of) the commit that it is now.
    ///
    /// # Errors
    ///
    /// As [`of`](Self::of), and [`OpenError::Corrupt`] for a source that is not a container.
    pub fn open(source: S, memory: &Memory) -> Result<Self, OpenError> {
        Self::of(Container::open(source)?, memory)
    }

    /// Opens the graph of the commit that `file` was opened at, with the index under
    /// `memory`: a commit since then changes nothing of it. Its parallel work runs on the
    /// call's pool ([`par::in_call`]).
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] for a file that is not a graph; [`OpenError::Read`] when the
    /// source fails, or is damaged where it is read, or no thread can be started;
    /// [`OpenError::Budget`] when an index does not fit.
    pub fn of(file: Container<S>, memory: &Memory) -> Result<Self, OpenError> {
        let report = par::in_call(|| verify::check(&file, Depth::Quick, memory))
            .map_err(no_thread)?
            .map_err(OpenError::Read)?;
        if let Some(p) = report.problems.into_iter().next() {
            return Err(OpenError::Corrupt {
                section: p.section,
                what: p.what,
            });
        }
        let file = file.within(memory)?;
        let recorded = Recorded::of(&file)?;
        let (out, inn) = par::in_call(|| {
            let out = Lists::open(&file, OUT, memory)?;
            let inn = match file.get(IN_INDEX) {
                Some(_) => Some(Lists::open(&file, IN, memory)?),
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
            recorded,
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
        self.recorded.edges
    }

    /// Whether the graph is directed.
    #[must_use]
    pub fn directed(&self) -> bool {
        self.recorded.directed
    }

    /// The weight column declared when the graph was read, if one was.
    #[must_use]
    pub fn weight(&self) -> Option<&str> {
        self.recorded.weight.as_deref()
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
    /// [`OpenError::Corrupt`] for a record that breaks a rule;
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

    /// The events of the out-adjacency, or with `inn` of the in-adjacency, for a reader of a
    /// few entries: read where they are, by their `places`, which the first call finds by one
    /// pass over them, while the others wait, and which hold what [`places_bytes`] counts. `None` as
    /// [`events`](Self::events) and [`in_events`](Self::in_events).
    ///
    /// # Errors
    ///
    /// [`OpenError::Corrupt`] as [`events`](Self::events), and for events without a place for
    /// each entry.
    pub fn few_events(
        &self,
        inn: bool,
        places: &Mutex<Option<Arc<EventPlaces>>>,
    ) -> Result<Option<AdjacencyEvents<'_>>, OpenError> {
        let lists = if inn {
            self.inn.as_ref()
        } else {
            Some(&self.out)
        };
        let Some(lists) = lists else {
            return Ok(None);
        };
        let Some((events, _)) = self.parsed_events(lists)? else {
            return Ok(None);
        };
        let mut places = places.lock().unwrap_or_else(PoisonError::into_inner);
        let found = match &*places {
            Some(found) => Arc::clone(found),
            None => {
                let found = EventPlaces::of(&events).map_err(|e| corrupt(lists.names[2], e))?;
                Arc::clone(places.insert(Arc::new(found)))
            }
        };
        Ok(Some(events.with_places(found)))
    }

    /// The index of the in-adjacency of a directed graph (ADR 0006); `None` when the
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
        let Some((events, len)) = self.parsed_events(lists)? else {
            return Ok(None);
        };
        let held = memory
            .reserve(EVENTS, MemoryKind::Anonymous, events_bytes(len))
            .map_err(OpenError::Budget)?;
        Ok(Some((events, held)))
    }

    /// The events of `lists`, of which only the header is read, and the bytes of their section.
    fn parsed_events<'a>(
        &'a self,
        lists: &'a Lists,
    ) -> Result<Option<(AdjacencyEvents<'a>, u64)>, OpenError> {
        if !lists.index.has_events() {
            return Ok(None);
        }
        let name = lists.names[2];
        let section = self
            .file
            .find(name)?
            .ok_or_else(|| corrupt(name, "missing, though the index announces it"))?;
        let bytes = section.in_memory()?;
        let bytes = bytes.ok_or_else(|| corrupt(name, "not held in memory"))?;
        let events = AdjacencyEvents::parse(bytes, &lists.index).map_err(|e| corrupt(name, e))?;
        Ok(Some((events, section.len())))
    }

    /// The types of node, from the headers of the identifier dictionary alone, held under
    /// `memory`. One without a name for a graph without types; none where no dictionary opens.
    ///
    /// # Errors
    ///
    /// Those of the reads of the headers; budget errors.
    pub fn node_types<'a>(&self, memory: &'a Memory) -> Result<NodeTypes<'a>, DictionaryError> {
        Dictionary::types_of(memory.accountant(), |name| self.file.find(name))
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
        let d = Dictionary::open(memory.accountant(), |name| self.file.find(name))?;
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
        let mut names: Vec<&str> = [&self.recorded.weight, &self.recorded.time]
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
