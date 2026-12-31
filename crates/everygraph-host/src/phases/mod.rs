// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The map of a graph, in the four phases that the command line and Python run: the communities, the
//! hierarchy, the layout and the tiles (`docs/api-sketch.md` § 3.8).
//!
//! - **What a phase makes is committed to the graph's file before the next begins,** under a key of
//!   all that it depends on. So a map that was stopped, refused or killed goes on from there, and its
//!   bytes are those of one that was not. The tiles are the map file, which takes its name once it is
//!   whole.
//! - **Each phase opens the file again** and holds the memory of its own work, no more: what the
//!   phase before held is free.
//! - **A phase that does not fit is refused before it works,** in the budget that the whole map was
//!   given. The hierarchy has no bound yet (#1034): what it is refused is known when it is asked for,
//!   and it then runs again on fewer threads, each of which takes more.
//! - **The unfinished map is held from the first phase to the last,** so no other run makes it
//!   meanwhile. Only the user reads what is unfinished, and who reads the graph reads its map.

mod job;
mod kept;
mod keys;
mod private;
mod shown;

use std::cell::RefCell;
use std::fs::File;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_community::hierarchy::HierarchyError;
use everygraph_core::{Budget, par};
use everygraph_engine::planner::{self, Machine, Origin, Plan, Refusal};
use everygraph_engine::run::RunError;
use everygraph_ingest::ids::DictionaryError;
use everygraph_io::{FileSink, FileSource};
use everygraph_map::builder::LeftOut;
use everygraph_map::egmap::{EgmapError, MapReader, Metadata};

use crate::build::directory;
use crate::disks::{may_not_grow, scratch_may_fill};
use crate::message::{Message, Warning, phases_unkept};
use crate::table::Partial;
use crate::{FileError, MapError};
use job::{Fault, Job, beside, entry};
pub use kept::{KeptMap, kept_maps, version};
use keys::{Said, is_current, there};
use private::private;
pub use shown::Planned;
use shown::grows;

/// The engine, as a file names what wrote it.
pub(crate) fn engine() -> String {
    format!("everygraph {}", env!("CARGO_PKG_VERSION"))
}

/// Where the map of the graph file `graph` is, but where another place is asked for.
#[must_use]
pub fn map_of(graph: &Path) -> PathBuf {
    graph.with_extension("egmap")
}

/// Whether the file at `path` is in the way of a map: it is there and is none. A map that is damaged
/// or of another version is one.
#[must_use]
pub fn is_in_the_way(path: &Path) -> bool {
    path.exists()
        && FileSource::open(path).map_or(true, |file| {
            matches!(MapReader::open(file), Err(EgmapError::Foreign(_)))
        })
}

/// The files that a map at `out` is made in, that of the map itself the last. One that was killed
/// leaves them, and they are of no use to the next.
fn unfinished(out: &Path) -> [PathBuf; 3] {
    let partial = everygraph_io::partial(out);
    [beside(&partial, LINKS), beside(&partial, COPY), partial]
}

/// What the name of the scratch file of the links ends with, after that of the unfinished map, and
/// that of the copy of a graph whose file cannot be written.
const LINKS: &str = ".links";
const COPY: &str = ".eg";

/// A phase of a map, in the order in which they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// The communities of the graph, with all their levels.
    Communities,
    /// The tree of the groups that the map draws, and what is counted in each and between them.
    Hierarchy,
    /// Where each group and each node is.
    Layout,
    /// The map file.
    Tiles,
}

impl Phase {
    /// The four.
    pub const ALL: [Self; 4] = [
        Self::Communities,
        Self::Hierarchy,
        Self::Layout,
        Self::Tiles,
    ];

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Communities => "communities",
            Self::Hierarchy => "hierarchy",
            Self::Layout => "layout",
            Self::Tiles => "tiles",
        }
    }
}

/// What a phase made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// The communities, and their modularity at resolution 1.
    Communities(u32, f64),
    /// The levels of the groups, and the groups.
    Hierarchy(u32, u32),
    /// The layout.
    Layout,
    /// The tiles of the map.
    Tiles(u64),
}

impl Found {
    /// The phase that made it.
    #[must_use]
    pub fn phase(self) -> Phase {
        match self {
            Self::Communities(..) => Phase::Communities,
            Self::Hierarchy(..) => Phase::Hierarchy,
            Self::Layout => Phase::Layout,
            Self::Tiles(_) => Phase::Tiles,
        }
    }
}

/// The texts of a map, each `None` where nobody gave it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Texts<'a> {
    /// Its name.
    pub name: Option<&'a str>,
    /// One line on what it shows.
    pub description: Option<&'a str>,
    /// Where its data comes from.
    pub credit: Option<&'a str>,
}

/// What a map is asked for with.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    /// The graph's file.
    pub graph: &'a Path,
    /// The map file.
    pub out: &'a Path,
    /// Whether each pair counts 1, whatever the graph has.
    pub no_weight: bool,
    /// Whether the phases that the file keeps run again.
    pub again: bool,
    /// Its budget and where that came from; `None` for the default.
    pub memory: Option<(u64, Origin)>,
    /// The most threads and where that came from; `None` for the physical cores.
    pub threads: Option<(NonZeroUsize, Origin)>,
    /// Its texts.
    pub texts: Texts<'a>,
}

/// Who follows a map as it is made.
pub trait Follow: Sync {
    /// Called once, before any work and with a plan that fits. Says whether the work begins.
    fn planned(&self, planned: &Planned<'_>) -> bool;

    /// A phase begins.
    fn begins(&self, _: Phase) {}

    /// A pass of the call of a phase begins, which reads so many entries.
    fn reads(&self, _: &planner::Phase, _: u64) {}

    /// The call of a phase goes on with another plan, after a count.
    fn counted(&self, _was: &Plan, _now: &Plan) {}

    /// These files are of this map alone from here on, and of no use without it.
    fn holds(&self, _: [PathBuf; 3]) {}

    /// Whether what a phase made is being written, from here on: it is whole or not there.
    fn writes(&self, _: bool) {}

    /// A phase ended, or what it made was `kept` in the graph's file already.
    fn ends(&self, found: Found, kept: bool);

    /// What a person has to know as the map is made.
    fn warns(&self, _: &Warning) {}

    /// Counts the entries that the calls read, and stops them.
    fn watch(&self) -> &Arc<par::Watch>;
}

/// How a map ended.
#[derive(Debug)]
pub enum Ended {
    /// The plan was all that was asked for.
    Planned,
    /// The map was there, and of this graph as it is.
    Current(Made),
    /// It was made.
    Made(Made),
}

/// A map file.
#[derive(Debug)]
pub struct Made {
    /// Its bytes.
    pub bytes: u64,
    /// Its tiles.
    pub tiles: u64,
    /// What it says of itself.
    pub metadata: Metadata,
    /// The communities, and the levels and the number of the groups; `None` of a map that was there.
    pub counts: Option<(u32, u32, u32)>,
    /// The phases that did not run.
    pub kept: Vec<Phase>,
    /// What it was asked for and has not.
    pub left_out: Vec<LeftOut>,
    /// The name of the map that it took the place of, where that was of other data: of another
    /// graph, or of this one as it was.
    pub replaced: Option<String>,
}

/// Why a map was not made.
#[derive(Debug)]
pub struct Halted {
    /// The phase that did not end; `None` before the first.
    pub phase: Option<Phase>,
    /// The phases that the graph's file has now.
    pub kept: Vec<Phase>,
    /// Why.
    pub why: Why,
}

/// Why a phase did not end.
#[derive(Debug)]
pub enum Why {
    /// The planner refused its call, before any work.
    Refused(Box<Refusal>),
    /// It does not fit the budget.
    Short(Short),
    /// The disk of a file filled as it was written: the message of that.
    Full(Box<Message>),
    /// The graph's file could not be mapped.
    Unmapped(MapError),
    /// The graph could not be opened.
    Unopened(FileError),
    /// The identifiers of its nodes could not be read.
    Unnamed(DictionaryError),
    /// Its call failed.
    Run(RunError),
    /// The file at this path could not be read or written.
    File(PathBuf, io::Error),
    /// What the graph's file keeps, or what the phase made of it, breaks a rule.
    Broken(HierarchyError),
    /// The map could not be written, or the one that is there could not be read.
    Map(EgmapError),
    /// The threads could not be started.
    Threads(par::ThreadsError),
    /// It was asked to stop.
    Stopped,
}

/// What a phase needs that its budget does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Short {
    /// The smallest budget that it works in, or the least that it can be.
    pub needs: u64,
    /// Whether it is the smallest budget; else the phase may need more.
    pub exact: bool,
    /// The budget.
    pub budget: u64,
}

/// The unfinished map, which no other run writes, and what removes it.
type Held = (FileSink, Partial);

/// Makes the map that is `asked` for, or what is missing of it, on `machine`, within `root`, the
/// ledger of the process; followed by `follow`.
///
/// # Errors
///
/// Why it was not made, with the phase that did not end and the phases that the graph's file keeps:
/// the same call goes on from there. A map that was there is as it was.
pub fn make(
    asked: &Asked<'_>,
    (root, machine): (&Arc<Budget>, &Machine),
    follow: &dyn Follow,
) -> Result<Ended, Halted> {
    planner::raise_to_given(root, asked.memory);
    let mut job = Job {
        asked,
        machine,
        root,
        follow,
        file: asked.graph.to_path_buf(),
    };
    let (mut at, mut kept) = (None, Vec::new());
    let made = job.all(&mut at, &mut kept);
    made.map_err(|fault| Halted {
        phase: at,
        why: job.why(fault, at),
        kept: if job.file == asked.graph {
            kept
        } else {
            Vec::new()
        },
    })
}

impl Job<'_> {
    /// The phases that the file does not keep, each told to `at` as it begins and put in `kept` once
    /// the file has it.
    fn all(&mut self, at: &mut Option<Phase>, kept: &mut Vec<Phase>) -> Result<Ended, Fault> {
        let (texts, current, keeps, replaced, adds) = {
            let opened = self.open()?;
            let (file, keys) = (opened.container(), &opened.keys);
            let there = there(self.asked.out);
            let (graph, weight) = (file.graph_identity()?, keys.by.shown());
            let replaced = (there.as_ref().map(MapReader::metadata))
                .filter(|map| map.source.is_of(graph.as_bytes()) != Some(true))
                .map(|map| map.name.clone());
            let there =
                there.filter(|map| is_current(&map.metadata().source, graph.as_bytes(), &weight));
            let texts = Said::of(self.asked, there.as_ref().map(MapReader::metadata), file);
            let current = there.filter(|map| texts.are_of(map.metadata()));
            let keeps = match self.asked.again {
                true => Vec::new(),
                false => keys.kept(file)?,
            };
            let current = current.filter(|_| !self.asked.again);
            let adds = grows(opened.facts(), &keeps);
            (texts, current, keeps, replaced, adds)
        };
        if let Some(map) = current {
            return Ok(Ended::Current(self.made(&map)));
        }
        *kept = keeps;
        *at = Phase::ALL.get(kept.len()).copied();
        if !self.shown(kept)? {
            return Ok(Ended::Planned);
        }
        let held = RefCell::new(Some(self.hold()?));
        let _copy = self.writable(adds)?;
        let had = kept.clone();
        let mut ran = |job: &Self, phase: Phase, work: &dyn Fn() -> Result<Found, Fault>| {
            let was = had.contains(&phase);
            *at = Some(phase);
            if !was {
                job.follow.begins(phase);
            }
            let found = work()?;
            if !was && phase != Phase::Tiles {
                kept.push(phase);
            }
            job.follow.ends(found, was);
            Ok::<_, Fault>(found)
        };
        let has = |phase| had.contains(&phase);
        let found = ran(self, Phase::Communities, &|| {
            if has(Phase::Communities) {
                return self.communities();
            }
            let kept = self.call(Phase::Communities, &mut self.workers())?;
            let kept = kept.expect("the communities of a run that finds them");
            Ok(Found::Communities(kept.count, kept.modularity))
        })?;
        let tree = ran(self, Phase::Hierarchy, &|| {
            if !has(Phase::Hierarchy) {
                if self.asked.again || !self.has_tree()? {
                    self.on_fewer(|workers| self.call(Phase::Hierarchy, workers))?;
                }
                self.count()?;
            }
            self.shape()
        })?;
        ran(self, Phase::Layout, &|| {
            if !has(Phase::Layout) {
                self.lay_out()?;
            }
            Ok(Found::Layout)
        })?;
        let written = RefCell::new(None);
        ran(self, Phase::Tiles, &|| {
            let held = held.take().expect("the map is held until it is written");
            let left_out = self.write(&texts, held)?;
            let source = FileSource::open(self.asked.out);
            let source = source.map_err(|e| Why::File(self.asked.out.to_path_buf(), e))?;
            let map = MapReader::open(source).map_err(Why::Map)?;
            let tiles = map.tile_count();
            written.replace(Some((map, left_out)));
            Ok(Found::Tiles(tiles))
        })?;
        let (map, left_out) = written.into_inner().expect("the tiles are written");
        let counts = match (found, tree) {
            (Found::Communities(count, _), Found::Hierarchy(levels, groups)) => {
                Some((count, levels, groups))
            }
            _ => None,
        };
        Ok(Ended::Made(Made {
            counts,
            kept: had,
            left_out,
            replaced,
            ..self.made(&map)
        }))
    }

    fn made(&self, map: &MapReader<FileSource>) -> Made {
        let bytes = std::fs::metadata(self.asked.out).map_or(0, |file| file.len());
        Made::of(map, bytes)
    }

    /// Whether the work begins, once its plan was shown.
    fn shown(&self, keeps: &[Phase]) -> Result<bool, Fault> {
        let opened = self.open()?;
        let shown = |plan: Option<&Plan>| {
            self.follow.planned(&Planned {
                plan,
                keeps,
                weight: &opened.keys.by.shown(),
                no_weight: self.asked.no_weight,
                graph: opened.facts(),
                can_keep: !crate::read_only(&self.file),
                grows: grows(opened.facts(), keeps),
            })
        };
        let Some(phase) = Job::next(keeps) else {
            return Ok(shown(None));
        };
        let call = opened.keys.by.call(entry(phase));
        let request = self.request(self.workers());
        self.planned(&opened, &call, request, |_, plan, _| match plan.refusal() {
            Some(refused) => Err(Why::Refused(Box::new(refused.clone())).into()),
            None => Ok(shown(Some(plan))),
        })
    }

    /// The communities that the file keeps.
    fn communities(&self) -> Result<Found, Fault> {
        let opened = self.open()?;
        let found = opened.communities()?;
        let table = found.table(1, &self.beside(&opened, 1))?;
        Ok(Found::Communities(found.count(1)?, table.modularity(1.0)))
    }

    /// Whether the file has the tree, which may have been stopped before it was counted.
    fn has_tree(&self) -> Result<bool, Fault> {
        let opened = self.open()?;
        Ok(opened.has_tree()?)
    }

    /// Takes the file that the map is written in, for all of its phases, and removes what a map that
    /// was killed left beside it.
    fn hold(&self) -> Result<Held, Fault> {
        let files = unfinished(self.asked.out);
        let [links, copy, partial] = &files;
        let held = private(partial).and_then(|()| FileSink::create(partial));
        // It is the map that a person asked for.
        let held = held.map_err(|e| Why::File(self.asked.out.to_path_buf(), e))?;
        let held = (held, Partial(Some(partial.clone())));
        for left in [links, copy] {
            match std::fs::remove_file(left) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(Why::File(left.clone(), e).into());
                }
                _ => {}
            }
        }
        self.follow.holds(files);
        Ok(held)
    }

    /// Where the graph's file cannot be written, the phases go to a copy of it beside the map, which
    /// is removed once the map is made. Its disk may have no room for the bytes that they `add`.
    fn writable(&mut self, add: u64) -> Result<Option<Partial>, Fault> {
        let warns = |low: Option<_>| low.iter().for_each(|low| self.follow.warns(low));
        if !crate::read_only(&self.file) {
            warns(may_not_grow(&self.file, add));
            return Ok(None);
        }
        let graph = self.asked.graph.display().to_string();
        self.follow.warns(&phases_unkept(&graph));
        let copy = beside(&everygraph_io::partial(self.asked.out), COPY);
        let bytes = std::fs::metadata(&self.file).map_or(0, |file| file.len());
        warns(scratch_may_fill(
            "map",
            directory(&copy),
            bytes.saturating_add(add),
        ));
        let guard = Partial(Some(copy.clone()));
        // Not `fs::copy`, which copies who can read and write it.
        let copied = File::open(&self.file).and_then(|mut from| {
            private(&copy)?;
            io::copy(&mut from, &mut File::options().write(true).open(&copy)?)
        });
        copied.map_err(|e| Why::File(copy.clone(), e))?;
        self.file = copy;
        Ok(Some(guard))
    }
}
