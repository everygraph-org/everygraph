// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Everygraph on a host operating system: what the command line and Python share around
//! the four calls of `everygraph_engine::run` (`kept`, `planner::plan`, `Plan::admit`,
//! `execute`), in one copy. The engine reads no file and probes no machine; this crate
//! does both for it.
//!
//! - [`map`]: the committed part of a file, mapped by its stable range
//!   (`docs/spec/eg-container.md` § 11), so that a commit by another writer never
//!   changes a mapped byte.
//! - [`GraphFile`]: an open graph, its statistics held in its budget, what the planner
//!   reads of it, and the file held open for the streams of a plan.
//! - [`DataParts`]: the data parts a call reads and the events it counts, its lists as
//!   `run::execute` reads them, and its plan within the process's ledger.
//! - [`machine`]: what the machine has (P-2), probed when a call is planned.
//! - [`keep`]: a result committed to its file, under the identity of the graph it was
//!   computed on.
//! - [`phases`]: the map of a graph, made in four phases that its file keeps.
//! - [`build`]: the build of a text edge list, in the steps both surfaces call in their
//!   own order; [`disks`]: whether its files have room; [`budget`]: the budget where the user
//!   gave none.
//! - [`reading`]: how a table was read where its file may say otherwise, which its graph says
//!   too.
//! - [`table`]: a table written to a file, for `--out` and Python's `Table.write`.
//! - [`text`], [`message`], [`document`], [`render`] and [`explain`]: the text both
//!   surfaces print, from one renderer (`docs/ux-contract.md` H-0): numbers, sizes and
//!   symbols, errors and their ways forward, the words of the plan and error documents,
//!   plans and the text of `explain`, progress lines, stops and what was made. The
//!   engine writes no text: its documents hold data, and each word is drawn from them.

#![forbid(unsafe_code)]

pub mod budget;
pub mod build;
pub mod disks;
pub mod document;
pub mod explain;
pub mod message;
mod opening;
pub mod phases;
pub mod progress;
pub mod reading;
pub mod render;
pub mod serve;
pub mod table;
pub mod text;

use std::fs::File;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use everygraph_core::{
    Budget, ByteSource, Memory, MemoryError, MemoryKind, MemoryProbe, NoDirect, ReadError,
    ReadModes, Reservation, par,
};
use everygraph_format::adjacency::AdjacencyEvents;
use everygraph_format::container::{Container, ContainerError, Provenance, Section, Writer};
use everygraph_ingest::graph::{self, Graph, OpenError, Opening, Recorded, Stats};
use everygraph_io::{FileRange, FileSink, FileSource, MmapSource};
use everygraph_kernels::edge_map::Error as KernelError;
use everygraph_kernels::operation::{Needs, Representation, Shape};
use everygraph_kernels::result::EdgeNames;

use everygraph_engine::hints::Hints;
use everygraph_engine::planner::{
    self, GraphFacts, IndexFacts, Keep, Machine, Plan, Refusal, Request,
};
use everygraph_engine::run::{self, Call, FileAdjacency, RunError, Session, Table};
use everygraph_engine::weights::PairColumns;
use everygraph_format::adjacency::{DegreeProfile, EventPlaces, InLists};

pub use opening::{Opens, facts_ahead, refused_ahead};

/// Why the file at a path could not be mapped.
#[derive(Debug)]
pub enum MapError {
    /// It cannot be opened or mapped.
    Io(io::Error),
    /// It is not a committed container.
    Container(ContainerError),
}

/// Refuses, before it is opened, what is at `path` and is no file: a directory, a pipe, a
/// socket and a device, also the pipe that `-` names for other programs. They have no
/// length and cannot be read twice, and to open a pipe waits for its writer.
///
/// # Errors
///
/// [`io::ErrorKind::IsADirectory`] and [`io::ErrorKind::NotSeekable`].
pub fn no_file(path: &Path) -> io::Result<()> {
    let stream = |what| {
        let why = format!("it is {what}, and only a file can be read");
        Err(io::Error::new(io::ErrorKind::NotSeekable, why))
    };
    match std::fs::metadata(path) {
        Ok(at) if at.is_dir() => Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            "it is a directory",
        )),
        Ok(at) => stream_of(at.file_type()).map_or(Ok(()), stream),
        Err(_) if path == "-" => stream("a pipe"),
        Err(_) => Ok(()),
    }
}

/// What is of the kind `kind` and is no file: a pipe, a socket or a device, such as a
/// terminal.
#[cfg(unix)]
fn stream_of(kind: std::fs::FileType) -> Option<&'static str> {
    use std::os::unix::fs::FileTypeExt;
    let kinds = [
        (kind.is_fifo(), "a pipe"),
        (kind.is_socket(), "a socket"),
        (kind.is_char_device() || kind.is_block_device(), "a device"),
    ];
    kinds.into_iter().find_map(|(is, what)| is.then_some(what))
}

#[cfg(not(unix))]
fn stream_of(_: std::fs::FileType) -> Option<&'static str> {
    None
}

/// The file at `path`, held open, and the commit that it is now, on a map of its committed
/// part: its header and its table of contents are read here once, so that a commit by
/// another writer changes nothing of what is read of it from here on.
///
/// # Errors
///
/// [`MapError::Io`] for a file that cannot be read (a directory and a pipe included);
/// [`MapError::Container`] for one that is not a committed container, and for one that ends
/// before its committed part does: [`ReadError::OutOfBounds`].
pub fn map<S>(path: &Path) -> Result<(File, Container<S>), MapError>
where
    S: ByteSource + From<MmapSource>,
{
    let file = no_file(path)
        .and_then(|()| File::open(path))
        .map_err(MapError::Io)?;
    let probe = file
        .try_clone()
        .and_then(FileSource::from_file)
        .map_err(MapError::Io)?;
    let source_len = probe.len();
    let commit = Container::open(probe).map_err(MapError::Container)?;
    let range = commit.stable_range();
    if range.end > source_len {
        let cut = ReadError::OutOfBounds {
            offset: range.start,
            len: range.end - range.start,
            source_len,
        };
        return Err(MapError::Container(ContainerError::Read(cut)));
    }
    let map = MmapSource::from_file_range(&file, range).map_err(MapError::Io)?;
    let commit = commit.with_source(map.into());
    Ok((file, commit.map_err(MapError::Container)?))
}

/// The variable that makes [`machine`] plan for pages of its size in bytes, as a Unix
/// host with that page size: the golden transcripts of the command set it, so that the
/// plans they print are the same on every platform. Not for users.
pub const TEST_PAGE_VARIABLE: &str = "EVERYGRAPH_TEST_PAGE";

/// The system a run ran on, as its record names it (ADR 0035, decision 8): the facts of
/// [`everygraph_io::System`] for a run that reads `data` and writes its scratch in
/// `scratch`, and the page of `page_bytes` that its plan rounds to. A fact the system
/// does not give is null.
#[must_use]
pub fn system_json(data: &Path, scratch: Option<&Path>, page_bytes: u64) -> serde_json::Value {
    let s = everygraph_io::System::probe(data, scratch);
    serde_json::json!({
        "kernel": s.kernel,
        "page_bytes": page_bytes,
        "data_fs": s.data_fs,
        "scratch_fs": s.scratch_fs,
        "cgroup": s.cgroup,
        "limit_bytes": s.limit_bytes,
        "alone": s.alone,
    })
}

/// What the kernel holds for the process's control group now
/// ([`everygraph_io::KernelHeld`]): `pagetables`, `slab_reclaimable` and `kernel`; null
/// outside cgroup v2.
#[must_use]
pub fn kernel_json() -> serde_json::Value {
    everygraph_io::KernelHeld::now().map_or(serde_json::Value::Null, |k| {
        serde_json::json!({
            "pagetables": k.pagetables,
            "slab_reclaimable": k.slab_reclaimable,
            "kernel": k.kernel,
        })
    })
}

/// What the machine has (P-2): the cores and the memory this process may use, and the
/// storage of the file or directory at `path`. The page rounding is
/// [`TEST_PAGE_VARIABLE`]'s where it is set.
#[must_use]
pub fn machine(path: Option<&Path>) -> Machine {
    let real = everygraph_io::PAGES.rounding();
    let asked = std::env::var(TEST_PAGE_VARIABLE).ok();
    Machine {
        cores: everygraph_io::physical_cores(),
        hardware_threads: std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
        memory: everygraph_io::SystemMemoryProbe::new().probe().ok(),
        storage: path.and_then(everygraph_io::storage),
        pages: asked.and_then(|v| test_page(&v, real)).unwrap_or(real),
    }
}

/// The rounding of a page of `text` bytes: a power of two from `real`'s page up to
/// `LARGE_BLOCK`, else `None`. A plan then counts at least what the ledger rounds (the
/// two agree, or the plan is larger) and stays far from overflow.
fn test_page(text: &str, real: everygraph_core::Rounding) -> Option<everygraph_core::Rounding> {
    let large = everygraph_core::widen(everygraph_io::LARGE_BLOCK);
    let page = text.parse::<u64>().ok()?;
    (page.is_power_of_two() && (real.page..=large).contains(&page))
        .then_some(everygraph_core::Rounding { from: large, page })
}

/// A graph opened for calls: the graph of a `.eg` file, or of bytes in memory.
#[expect(
    missing_debug_implementations,
    reason = "the graph and its statistics have no `Debug`"
)]
pub struct GraphFile<S: ByteSource> {
    graph: Graph<S>,
    /// The statistics of its adjacencies, which the planner reads, held in its budget.
    _stats: (Stats, Option<Stats>),
    /// Its columns with a number per pair, held in its budget.
    pairs: PairColumns,
    /// Where the events of the entries of its out- and of its in-adjacency are, once a query
    /// asked for some.
    places: [Mutex<Option<Arc<EventPlaces>>>; 2],
    _places_held: Reservation,
    /// What the planner reads of it, but whether it keeps a result and what the page
    /// cache holds.
    facts: GraphFacts,
    path: Option<PathBuf>,
    /// The file, held open, and its data part for the streams of a plan; `None` for a
    /// graph in memory.
    disk: Option<(File, FileRange)>,
}

/// Why a graph could not be opened for calls.
#[derive(Debug)]
pub enum FileError {
    /// The graph cannot be read, or its indexes do not fit.
    Open(OpenError),
    /// Its data part cannot be read from the file.
    Io(io::Error),
}

impl From<OpenError> for FileError {
    fn from(e: OpenError) -> Self {
        Self::Open(e)
    }
}

impl<S: ByteSource + Sync> GraphFile<S> {
    /// Opens the graph of `file` under `memory`: that of the file `disk`, its path and the
    /// file held open ([`map`]), or a graph in memory.
    ///
    /// # Errors
    ///
    /// [`FileError::Open`] as [`Graph::of`] and [`Graph::stats`];
    /// [`FileError::Io`] when the data part cannot be read from the file.
    pub fn open(
        file: Container<S>,
        disk: Option<(PathBuf, File)>,
        memory: &Memory,
    ) -> Result<Self, FileError> {
        let graph = Graph::of(file, memory)?;
        // A file without statistics counts its degrees in one parallel pass.
        let (stats, in_stats) =
            par::in_call(|| Ok::<_, OpenError>((graph.stats(memory)?, graph.in_stats(memory)?)))
                .map_err(|e| OpenError::Read(ReadError::Backend(Box::new(e))))??;
        let pairs = PairColumns::of(graph.container(), memory).map_err(|e| match e {
            RunError::Kernel(KernelError::Memory(MemoryError::Budget(e))) => OpenError::Budget(e),
            RunError::Stored(e) => e.into(),
            e => OpenError::Read(ReadError::Backend(e.to_string().into())),
        })?;
        let inn = graph.in_index().zip(in_stats.as_ref());
        let mut facts = facts_of(
            graph.container(),
            (graph.directed(), graph.edges()),
            disk.as_ref().map(|(path, _)| path.as_path()),
            (graph.index().into(), &stats.profile, stats.in_lists),
            inn.map(|(index, stats)| (index.into(), &stats.profile)),
        )
        .with_pairs(&pairs);
        let places = graph::places_bytes(graph.container());
        let places = memory.reserve(graph::PLACES, MemoryKind::Anonymous, places);
        let places_held = places.map_err(OpenError::Budget)?;
        facts.held += graph.container().held_bytes() + places_held.bytes();
        let (path, disk) = match disk {
            Some((path, file)) => {
                let data = graph.data().map_err(OpenError::from)?;
                let start = data.offset();
                let range =
                    FileRange::new(&file, start..start + data.len()).map_err(FileError::Io)?;
                (Some(path), Some((file, range)))
            }
            None => (None, None),
        };
        Ok(Self {
            graph,
            _stats: (stats, in_stats),
            pairs,
            places: Default::default(),
            _places_held: places_held,
            facts,
            path,
            disk,
        })
    }

    /// The events of the out-adjacency, or with `inn` of the in-adjacency, for a query
    /// ([`Graph::few_events`]).
    fn few_events(&self, inn: bool) -> Result<Option<AdjacencyEvents<'_>>, OpenError> {
        self.graph.few_events(inn, &self.places[usize::from(inn)])
    }

    /// What it calls the weight of its edges, and the type of their times.
    #[must_use]
    pub fn edge_names(&self) -> EdgeNames {
        self.pairs.names()
    }

    /// The graph.
    pub fn graph(&self) -> &Graph<S> {
        &self.graph
    }

    /// The shape of the graph, by which the result of a call on it is declared.
    #[must_use]
    pub fn shape(&self) -> Shape {
        self.facts.shape()
    }

    /// The `.eg` file, or `None` for a graph in memory.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What the planner reads of the graph.
    pub fn facts(&self) -> &GraphFacts {
        &self.facts
    }

    /// The data part in the file, which a streamed plan reads in its read mode.
    pub fn stream(&self) -> Option<&FileRange> {
        self.disk.as_ref().map(|(_, range)| range)
    }

    /// The file read again by positional reads, for the results committed after it was
    /// mapped: the same file, even if its path names another now.
    pub fn reread(&self) -> Option<FileSource> {
        let (file, _) = self.disk.as_ref()?;
        FileSource::from_file(file.try_clone().ok()?).ok()
    }

    /// The bytes of the file's pages that the process holds resident through its maps:
    /// pages the system can drop and read again. `None` for a graph in memory, for a
    /// file held in memory (tmpfs, ramfs), whose pages the system cannot drop, and where
    /// the system does not count them or does not say what holds the file.
    pub fn resident(&self) -> Option<u64> {
        let (file, range) = self.disk.as_ref()?;
        if range.direct() == Err(NoDirect::MemoryBacked) {
            return None;
        }
        mapped_resident(file)
    }
}

/// What the planner reads of the graph of `file`, `directed` or not and of so many edges: the file
/// at `path`, or a graph in memory; from the index and the degree counts of its out-adjacency, with
/// the size of its in-lists where they say it, and of its in-adjacency where it has one.
fn facts_of<S: ByteSource>(
    file: &Container<S>,
    (directed, edges): (bool, u64),
    path: Option<&Path>,
    (out, degrees, in_lists): (IndexFacts, &DegreeProfile, Option<InLists>),
    inn: Option<(IndexFacts, &DegreeProfile)>,
) -> GraphFacts {
    let shown = path.map(|path| path.display().to_string());
    let facts = GraphFacts {
        directed,
        in_memory: path.is_none(),
        ..GraphFacts::of(out, degrees, shown, file.source().len(), edges)
    }
    .with_in_size(in_lists);
    match inn {
        Some((index, degrees)) => facts.with_in(index, degrees),
        None => facts,
    }
}

/// The plan of `op` on `machine` as `request` asks, from `facts` and from what `file`, the graph
/// at `path` or in memory, says of its results now; its data part offers `stream`.
fn plan_of<S: ByteSource>(
    file: &Container<S>,
    mut facts: GraphFacts,
    (path, stream): (Option<&Path>, Option<&FileRange>),
    (op, request): (&Call, &Request),
    machine: &Machine,
) -> Result<Plan, PlanError> {
    if op.entry().is_query() {
        // It is kept in no file, reads no stream, and no result says anything of its size.
        return planner::plan(op, &facts, machine, request).map_err(PlanError::Refused);
    }
    let (directed, nodes) = (facts.directed, facts.nodes);
    facts.stored = stream.map(|stream| planner::Stored::of(stream));
    facts.hints = Hints {
        pairs: std::mem::take(&mut facts.hints.pairs),
        ..Hints::of(file, directed, nodes).map_err(|e| PlanError::Run(RunError::Stored(e)))?
    };
    let kept = match request.keep {
        Keep::Keep => run::kept(file, op, directed, nodes).map_err(PlanError::Run)?,
        Keep::Apart | Keep::Again => None,
    };
    facts.kept = kept.is_some();
    facts.read_only = path.is_some_and(read_only);
    facts.table_bytes = file.table_bytes();
    planner::plan(op, &facts, machine, request)
        .map(|plan| plan.with_measured(kept))
        .map_err(PlanError::Refused)
}

/// [`GraphFile::resident`] of `file`, from `/proc/self/smaps`: the maps of its device and
/// inode, whose resident pages less those copied on write. On Linux only, where a file
/// held in memory is told from one on a disk.
#[cfg(target_os = "linux")]
fn mapped_resident(file: &File) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().ok()?;
    // The device as `smaps` writes it: its major and minor numbers in hexadecimal, from
    // the encoding of `st_dev` (glibc's `gnu_dev_major` and `gnu_dev_minor`).
    let dev = metadata.dev();
    let major = ((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0xfff);
    let minor = ((dev >> 12) & 0xffff_ff00) | (dev & 0xff);
    let device = format!("{major:02x}:{minor:02x}");
    let smaps = std::fs::read_to_string("/proc/self/smaps").ok()?;
    resident_in(&smaps, &device, &metadata.ino().to_string())
}

#[cfg(not(target_os = "linux"))]
fn mapped_resident(_: &File) -> Option<u64> {
    None
}

/// The resident bytes, less those copied on write, of the maps of `device` and `inode`
/// in the text of `smaps`; `None` when no map is of them.
#[cfg(target_os = "linux")]
fn resident_in(smaps: &str, device: &str, inode: &str) -> Option<u64> {
    let (mut found, mut ours) = (false, false);
    let (mut resident, mut copied) = (0_u64, 0_u64);
    for line in smaps.lines() {
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else { continue };
        match first.strip_suffix(':') {
            // A map's first line: its range, permissions, offset, device and inode.
            None => {
                ours = words.nth(2) == Some(device) && words.next() == Some(inode);
                found |= ours;
            }
            Some(field @ ("Rss" | "Anonymous")) if ours => {
                let kib = words.next()?.parse::<u64>().ok()?;
                let sum = if field == "Rss" {
                    &mut resident
                } else {
                    &mut copied
                };
                *sum += kib << 10;
            }
            Some(_) => {}
        }
    }
    found.then(|| resident.saturating_sub(copied))
}

/// The events of an adjacency, opened, with the reservation that holds what a kernel decodes of
/// them; a query decodes nothing.
type Opened<'a> = (AdjacencyEvents<'a>, Option<Reservation>);

/// The data parts of a graph's adjacencies, the file's results as they are now, and the
/// events of the entries that a call counts, which it opens once it is planned
/// ([`open`](Self::open)).
#[expect(
    missing_debug_implementations,
    reason = "a set of borrows; the data parts have no `Debug`"
)]
pub struct DataParts<'a, S: ByteSource> {
    file: &'a GraphFile<S>,
    /// The budget of a graph opened for this one call.
    call: Option<&'a Budget>,
    results: Option<Container<S>>,
    out: Section<'a, S>,
    inn: Option<Section<'a, S>>,
    /// How the call counts the events of each entry, if it does.
    counted: Option<Counted>,
    events: [Option<Opened<'a>>; 2],
}

/// How a call counts the events of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Counted {
    /// Of every entry, from the sequence of them all, decoded.
    All,
    /// Of a few entries, where they are in the file; `inn` those of the in-lists too.
    Few {
        /// Whether it reads the in-lists.
        inn: bool,
    },
}

impl<'a, S: ByteSource + Sync> DataParts<'a, S> {
    /// The parts of `file` that `op` reads, which take no memory yet. `results` is the same
    /// file read again ([`GraphFile::reread`]), for the results committed since it was opened;
    /// another graph written over it keeps none of this one.
    ///
    /// # Errors
    ///
    /// [`OpenError`] for a damaged data part.
    pub fn of(
        file: &'a GraphFile<S>,
        results: Option<Container<S>>,
        op: &Call,
    ) -> Result<Self, OpenError> {
        let graph = &file.graph;
        let needs = op.needs(graph.directed()).ok();
        let counted = needs.filter(Needs::counts_edges).map(|needs| {
            if op.entry().is_query() {
                let inn = needs.uses(Representation::InLists);
                Counted::Few { inn }
            } else {
                Counted::All
            }
        });
        let results = results.filter(|c| {
            matches!(
                (c.graph_identity(), graph.container().graph_identity()),
                (Ok(a), Ok(b)) if a == b
            )
        });
        Ok(Self {
            file,
            call: None,
            results,
            out: graph.data()?,
            inn: graph.in_index().map(|_| graph.in_data()).transpose()?,
            counted,
            events: [None, None],
        })
    }

    /// Opens under `memory` what the run of the call holds beside the graph, which its plan
    /// counts ([`held`](Self::held)): the events, and what checks the results.
    ///
    /// # Errors
    ///
    /// [`OpenError`] for events that are damaged, and for what does not fit.
    pub fn open(&mut self, memory: &Memory) -> Result<(), OpenError> {
        if let Some(results) = self.results.take() {
            self.results = Some(results.within(memory)?);
        }
        let graph = &self.file.graph;
        self.events = match self.counted {
            None => [None, None],
            Some(Counted::All) => [graph.events(memory)?, graph.in_events(memory)?]
                .map(|opened| opened.map(|(events, held)| (events, Some(held)))),
            Some(Counted::Few { inn }) => {
                let of_out = self.file.few_events(false)?;
                let of_inn = if inn {
                    self.file.few_events(true)?
                } else {
                    None
                };
                [of_out, of_inn].map(|events| events.map(|events| (events, None)))
            }
        };
        Ok(())
    }

    /// The same parts, of a graph opened for this one call in `budget`: its plan counts
    /// the most `budget` held so far, the opening of the graph included
    /// ([`GraphFacts::opened`]), and as held for the whole call ([`GraphFacts::held`]) all it
    /// holds now, the graph's and what the caller holds beside it.
    #[must_use]
    pub fn one_call(self, budget: &'a Budget) -> Self {
        Self {
            call: Some(budget),
            ..self
        }
    }

    /// Bytes that [`open`](Self::open) takes.
    #[must_use]
    pub fn held(&self) -> u64 {
        let events = if self.counted == Some(Counted::All) {
            Opening::default()
                .events(self.file.graph.container())
                .kept()
        } else {
            0
        };
        let results = self.results.as_ref().map_or(0, Container::checks_bytes);
        events + results
    }

    /// The lists as `run::execute` reads them.
    pub fn lists(&self) -> FileAdjacency<'_, S> {
        let graph = &self.file.graph;
        FileAdjacency {
            file: self.results.as_ref().unwrap_or(graph.container()),
            index: graph.index(),
            data: self.out.data_part(),
            stream: self.file.stream().map(|s| s as &dyn ReadModes),
            inn: graph
                .in_index()
                .zip(self.inn.as_ref())
                .map(|(i, d)| (i, d.data_part())),
            events: [0, 1].map(|i| self.events[i].as_ref().map(|(e, _)| e)),
            pairs: Some(&self.file.pairs),
            directed: graph.directed(),
        }
    }

    /// The plan of `op` as `request` asks, for `session`, the graph's session, inside
    /// `root`, the process's ledger, which holds `own` bytes for the graph, the session and
    /// the nodes of `op` already, on `machine`; with what the run that made the result it serves
    /// measured.
    ///
    /// # Errors
    ///
    /// [`PlanError::Run`] for a damaged table of results; [`PlanError::Refused`] for a
    /// budget above the machine (P-16).
    pub fn plan(
        &self,
        op: &Call,
        session: &Session,
        request: Request,
        (root, own): (&Budget, u64),
        machine: &Machine,
    ) -> Result<Plan, PlanError> {
        let lists = self.lists();
        let graph = &self.file.graph;
        let mut facts = (self.file.facts.clone()).with_asked(op, graph.index(), graph.in_index());
        match self.call {
            Some(budget) => {
                facts.opened = budget.peak();
                facts.held = budget.used();
            }
            None => facts.held += self.held() + op.args().nodes_bytes(),
        }
        // A call plans against what the process's ledger has left, beside what this graph
        // and its session hold already, which the plan counts (ADR 0031, "The guarantee of
        // memory").
        let request = session.request(&lists, request).within(root, own);
        let on = (self.file.path(), self.file.stream());
        plan_of(lists.file, facts, on, (op, &request), machine)
    }
}

/// Whether the system refuses this process a write to the file at `path`: it is opened for
/// one, and nothing is written. A file that another writer holds is not refused so.
fn read_only(path: &Path) -> bool {
    use io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
    let opened = File::options().write(true).open(path);
    opened.is_err_and(|e| matches!(e.kind(), PermissionDenied | ReadOnlyFilesystem))
}

/// Why a call could not be planned.
#[derive(Debug)]
pub enum PlanError {
    /// The file's table of results cannot be read.
    Run(RunError),
    /// The budget asked for is more than the machine has (P-16).
    Refused(Box<Refusal>),
}

/// Commits `output`, the result of `op` on the graph of `file`, computed from `started`
/// on, to the file at its path, unless it holds another graph now, or other values of a
/// column that the result was computed from. The provenance names this engine.
///
/// # Errors
///
/// Why the result could not be kept, in words; the file then has its length of before
/// ([`Writer::poison`]). A file that another writer holds is refused at once, with what
/// `FileSink::open` says of it: nothing waits (`docs/api-sketch.md` § 2.9).
pub fn keep<S: ByteSource + Sync>(
    file: &GraphFile<S>,
    op: &Call,
    output: &Table,
    started: Option<i64>,
    memory: &Memory,
) -> Result<(), String> {
    let path = file.path().ok_or("the graph is not in a file")?;
    let graph = file
        .graph
        .container()
        .graph_identity()
        .map_err(|e| e.to_string())?;
    let sink = FileSink::open(path).map_err(|e| e.to_string())?;
    let writer = Writer::update(sink).map_err(|e| e.to_string())?;
    let mut writer = writer.within(memory);
    let mut columns = output.inputs.iter();
    let replaced_by = if writer.graph_identity().ok() != Some(graph) {
        Some("another graph")
    } else if !columns.all(|(name, read)| writer.column_digest(name).is_ok_and(|d| d == *read)) {
        Some("a file with other values of a column that the result read")
    } else {
        None
    };
    if let Some(other) = replaced_by {
        return Err(format!(
            "{} was replaced by {other} while the result was computed",
            path.display()
        ));
    }
    let about = Provenance {
        engine: phases::engine(),
        started,
        finished: everygraph_io::now_ns(),
        ..Provenance::default()
    };
    let directed = file.graph.directed();
    let kept = par::in_call(|| {
        run::store(&mut writer, op, (graph, directed), &about, output, memory)
            .map_err(|e| e.to_string())?;
        writer.commit().map(drop).map_err(|e| e.to_string())
    });
    let kept = kept.map_err(|e| e.to_string()).flatten();
    if kept.is_err() {
        // Also when it is the memory that failed, between two sections.
        writer.poison();
    }
    kept
}

#[cfg(test)]
mod tests {
    use everygraph_core::Rounding;

    /// The resident pages of a file are those of the maps of its device and inode, less
    /// the pages copied on write; another file's maps, of the same inode on another
    /// device, and the other fields do not count. A file with no map has none counted.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_resident_pages_of_a_file_are_those_of_its_maps() {
        let smaps = "\
7f00-7f10 r--s 00000000 103:02 42                         /data/g.eg
Size:                 64 kB
Rss:                  48 kB
Pss:                  48 kB
Anonymous:             0 kB
VmFlags: rd sh mr mw me ms sd
7f20-7f30 rw-p 00010000 103:02 42                         /data/g.eg
Rss:                  12 kB
Anonymous:             4 kB
7f40-7f50 r--p 00000000 103:03 42                         /other/lib.so
Rss:                1000 kB
Anonymous:             0 kB
7f60-7f70 rw-p 00000000 00:00 0
Rss:                2000 kB
";
        assert_eq!(super::resident_in(smaps, "103:02", "42"), Some(56 << 10));
        assert_eq!(super::resident_in(smaps, "103:02", "43"), None);
    }

    /// The simulated page only makes a plan larger: it is a power of two from the real
    /// page up to `LARGE_BLOCK`; 2^63, which overflowed a plan's sums, and a page below
    /// the real one, which the ledger would round above the plan, are ignored.
    #[test]
    fn a_test_page_is_a_power_of_two_from_the_real_page_to_a_large_block() {
        let real = Rounding {
            from: 128 << 10,
            page: 4096,
        };
        let page = |text: &str| super::test_page(text, real).map(|r| r.page);
        for (text, expected) in [
            ("16384", Some(16384)),
            ("4096", Some(4096)),
            ("131072", Some(131_072)),
            ("262144", None),
            ("9223372036854775808", None),
            ("1099511627776", None),
            ("1", None),
            ("2048", None),
            ("12288", None),
            ("", None),
            ("16KB", None),
        ] {
            assert_eq!(page(text), expected, "{text:?}");
        }
        assert_eq!(super::test_page("16384", real).unwrap().from, 128 << 10);
    }
}
