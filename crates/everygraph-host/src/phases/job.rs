// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The steps of a map: each opens the graph's file, makes its phase in the budget, and commits it.

use std::fmt::Write as _;
use std::fs::File;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_community::hierarchy::{self, Hierarchy, HierarchyError};
use everygraph_community::map::measure;
use everygraph_community::map::{self, StoredMap};
use everygraph_core::{
    Budget, FileBytes, InsufficientBudget, Memory, MemoryError, NodeArray, NodeId, budget_for,
    ledger_within, par, reserve,
};
use everygraph_engine::planner::{self, Fixed, GraphFacts, Machine, Origin, Plan, Request};
use everygraph_engine::run::{self, Call, RunError, Session};
use everygraph_format::container::{Container, ContainerError, FACTS, Input, Provenance, Writer};
use everygraph_ingest::graph::{OpenError, Recorded};
use everygraph_ingest::ids::DictionaryError;
use everygraph_io::{FileSink, MmapSource};
use everygraph_kernels::edge_map::{Compressed, Error, Settings, Source, one_segment};
use everygraph_kernels::operation::{Args, Entry, Kernel, KernelInput};
use everygraph_map::builder::{self, BuildError, LeftOut};
use everygraph_map::egmap::{EgmapError, NodeType};
use everygraph_map::layout;

use super::kept::SHAPE;
use super::keys::{Keys, Said};
use super::private::{private, read_as};
use super::{Asked, Follow, Found, Held, LINKS, Phase, Short, Why, engine};
use crate::build::directory;
use crate::disks::scratch_may_fill;
use crate::message::{Written, disk_full};
use crate::table::Partial;
use crate::{DataParts, FileError, GraphFile, Opens, PlanError};

/// What stopped a step: the ledger, which the step turns into a [`Short`], or the rest.
#[derive(Debug)]
pub(super) enum Fault {
    Ledger(InsufficientBudget),
    Why(Why),
}

impl From<Why> for Fault {
    fn from(why: Why) -> Self {
        Self::Why(why)
    }
}

impl From<InsufficientBudget> for Fault {
    fn from(e: InsufficientBudget) -> Self {
        Self::Ledger(e)
    }
}

impl From<MemoryError> for Fault {
    fn from(e: MemoryError) -> Self {
        match e {
            MemoryError::Budget(e) => Self::Ledger(e),
            e => HierarchyError::Graph(Error::Memory(e)).into(),
        }
    }
}

impl From<HierarchyError> for Fault {
    fn from(e: HierarchyError) -> Self {
        match e {
            HierarchyError::Graph(Error::Memory(MemoryError::Budget(e))) => Self::Ledger(e),
            e => Self::Why(Why::Broken(e)),
        }
    }
}

impl From<ContainerError> for Fault {
    fn from(e: ContainerError) -> Self {
        HierarchyError::from(e).into()
    }
}

impl From<BuildError> for Fault {
    fn from(e: BuildError) -> Self {
        match e {
            BuildError::Memory(e) => e.into(),
            BuildError::Graph(e) => e.into(),
            BuildError::Map(EgmapError::Memory(e)) => e.into(),
            BuildError::Map(e) => Self::Why(Why::Map(e)),
            _ => Self::Why(Why::Stopped),
        }
    }
}

impl From<par::ThreadsError> for Fault {
    fn from(e: par::ThreadsError) -> Self {
        Self::Why(Why::Threads(e))
    }
}

/// The record of a result that a phase began to make at `started`, with the column that its key
/// names among its inputs.
fn record(started: Option<i64>, inputs: &[Input]) -> Provenance {
    Provenance {
        engine: engine(),
        started,
        finished: everygraph_io::now_ns(),
        inputs: inputs.to_vec(),
        ..Provenance::default()
    }
}

/// A map being made.
pub(super) struct Job<'a> {
    pub(super) asked: &'a Asked<'a>,
    pub(super) machine: &'a Machine,
    pub(super) root: &'a Arc<Budget>,
    pub(super) follow: &'a dyn Follow,
    /// The file whose phases are kept: the graph's, or a copy of one that cannot be written.
    pub(super) file: PathBuf,
}

/// The graph's file, open for a phase.
pub(super) struct Opened {
    file: GraphFile<MmapSource>,
    pub(super) keys: Keys,
    /// What it holds.
    budget: Arc<Budget>,
    memory: Memory,
    /// What the process holds of it through the system.
    files: FileBytes,
}

impl Opened {
    pub(super) fn container(&self) -> &Container<MmapSource> {
        self.file.graph().container()
    }

    pub(super) fn facts(&self) -> &GraphFacts {
        self.file.facts()
    }

    /// The communities that the file keeps.
    pub(super) fn communities(&self) -> Result<Hierarchy<'_, MmapSource>, HierarchyError> {
        let found = Hierarchy::find(self.container(), &self.keys.communities)?;
        found.ok_or_else(|| HierarchyError::Invalid(NONE_KEPT.into()))
    }

    /// Whether the file has the tree.
    pub(super) fn has_tree(&self) -> Result<bool, HierarchyError> {
        Ok(StoredMap::find(self.container(), &self.keys.tree)?.is_some())
    }

    /// The tree that the map is made from.
    pub(super) fn tree(&self) -> Result<StoredMap<'_, MmapSource>, HierarchyError> {
        let found = StoredMap::find(self.container(), &self.keys.tree)?;
        found.ok_or_else(|| HierarchyError::Invalid(NONE_KEPT.into()))
    }
}

impl Job<'_> {
    fn budget(&self) -> u64 {
        let given = self.asked.memory.map_or(u64::MAX, |(given, _)| given);
        given.min(self.root.limit())
    }

    pub(super) fn workers(&self) -> usize {
        let most = self.asked.threads.map(|(threads, _)| threads);
        most.unwrap_or(self.machine.cores).get()
    }

    /// The writer of the file of the phases, whose lock no other program has.
    fn writer(&self, memory: &Memory) -> Result<Writer<FileSink>, Fault> {
        let sink = FileSink::open(&self.file).map_err(|e| Why::File(self.file.clone(), e))?;
        let writer = Writer::update(sink)?.within(memory);
        Ok(writer)
    }

    /// Commits what `writer` was given.
    fn commit(&self, mut writer: Writer<FileSink>) -> Result<(), Fault> {
        self.follow.writes(true);
        Ok(par::in_call(|| writer.commit().map(drop))??)
    }

    /// The step that a refusal of the ledger stopped in `memory` cannot say the smallest budget:
    /// only that it is more than what it held, with what it asked for.
    fn at_least(&self, refused: &InsufficientBudget) -> Short {
        let more = refused.needed.saturating_sub(refused.available);
        let tables = reserve(0, FileBytes::NONE, more) - reserve(0, FileBytes::NONE, 0);
        let budget = self.budget();
        Short {
            needs: budget.saturating_add(more).saturating_add(tables),
            exact: false,
            budget,
        }
    }

    /// Why `phase` ended, for who asked: a write that failed for its disk is told as that.
    pub(super) fn why(&self, fault: Fault, phase: Option<Phase>) -> Why {
        let why = match fault {
            Fault::Ledger(refused) => return Why::Short(self.at_least(&refused)),
            Fault::Why(why) => why,
        };
        let step = phase.map_or("map", Phase::name);
        let full = match &why {
            Why::Broken(e) => disk_full(step, Written::File(&self.file), e),
            Why::Map(e) => disk_full(step, Written::File(self.asked.out), e),
            Why::File(path, e) => disk_full(step, Written::File(path), e),
            _ => None,
        };
        full.map_or(why, |message| Why::Full(Box::new(message)))
    }

    /// Opens the graph's file as it is now.
    pub(super) fn open(&self) -> Result<Opened, Fault> {
        let (on, container) = crate::map(&self.file).map_err(Why::Unmapped)?;
        self.opening(&on, &container)?;
        let budget = Budget::within(self.root, self.root.limit(), 0)
            .expect("a budget that claims nothing is never refused");
        let budget = Arc::new(budget);
        let memory = Memory::from(Arc::clone(&budget));
        let files = Opens::default().planned(&container, "map", false).files;
        let disk = Some((self.file.clone(), on));
        let file = GraphFile::open(container, disk, &memory).map_err(|e| match e {
            FileError::Open(OpenError::Budget(e)) => Fault::Ledger(e),
            e => Why::Unopened(e).into(),
        })?;
        let about = (file.graph().weight(), file.shape().repeats);
        let keys = Keys::of(file.graph().container(), about, self.asked.no_weight)?;
        Ok(Opened {
            keys,
            file,
            budget,
            memory,
            files,
        })
    }

    /// Whether the graph opens in the budget. Its refusal says too, as the file tells it, what the
    /// next call needs: that of the communities, or of the tree where the file keeps them.
    fn opening(&self, on: &File, container: &Container<MmapSource>) -> Result<(), Fault> {
        let opens = Opens {
            calls: true,
            ..Opens::default()
        };
        let fixed = opens.planned(container, "map", false);
        if fixed.smallest() <= self.budget() {
            return Ok(());
        }
        let request = Request {
            room: Some(self.budget()),
            ..self.request(self.workers())
        };
        let recorded = Recorded::of(container).unwrap_or_default();
        let ahead = (&recorded, &opens.opening(container));
        let ahead = match crate::facts_ahead(container, &self.file, ahead) {
            None => None,
            Some(facts) => {
                let about = (recorded.weight.as_deref(), facts.shape().repeats);
                let keys = Keys::of(container, about, self.asked.no_weight)?;
                let kept = match self.asked.again {
                    true => Vec::new(),
                    false => keys.kept(container)?,
                };
                let call = Job::next(&kept).map(|phase| keys.by.call(entry(phase)));
                call.and_then(|call| {
                    let on = (self.file.as_path(), on);
                    crate::refused_ahead(container, facts, on, (&call, &request), self.machine)
                })
            }
        };
        let fixed = Fixed {
            before: Some(planner::Before::Opening(ahead.map(Box::new))),
            ..fixed
        };
        let from = self.asked.memory.map_or(Origin::Default, |(_, from)| from);
        let refused = fixed.refusal((self.budget(), from), &request, self.machine.memory);
        refused.map_or(
            Ok(()),
            |refused| Err(Why::Refused(Box::new(refused)).into()),
        )
    }

    /// The first phase that is a call and is not `kept`; `None` where both are.
    pub(super) fn next(kept: &[Phase]) -> Option<Phase> {
        let calls = [Phase::Communities, Phase::Hierarchy];
        calls.into_iter().find(|phase| !kept.contains(phase))
    }

    /// What a call on `workers` threads at the most is asked for with.
    pub(super) fn request(&self, workers: usize) -> Request {
        let fewer = NonZeroUsize::new(workers).filter(|_| workers < self.workers());
        Request {
            memory: self.asked.memory,
            threads: (fewer.map(|fewer| (fewer, Origin::Default))).or(self.asked.threads),
            keep: planner::Keep::Apart,
            ..Request::default()
        }
    }

    /// What `make` makes on the most threads, or on fewer where the ledger refuses it: each takes
    /// more, and a step without a bound finds that out as it works. It is told the threads that it
    /// may have, and says how many it had.
    pub(super) fn on_fewer<T>(
        &self,
        make: impl Fn(&mut usize) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        let mut workers = self.workers();
        loop {
            match make(&mut workers) {
                Err(Fault::Ledger(_)) if workers > 1 => workers /= 2,
                made => return made,
            }
        }
    }

    /// Plans the call of `entry` on the graph of `opened`, and gives it to `then` with its lists.
    pub(super) fn planned<T>(
        &self,
        opened: &Opened,
        call: &Call,
        request: Request,
        then: impl FnOnce(&DataParts<'_, MmapSource>, &Plan, Session) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        let mut parts = DataParts::of(&opened.file, None, call).map_err(unopened)?;
        parts.open(&opened.memory).map_err(unopened)?;
        let parts = parts.one_call(&opened.budget);
        let session = Session::new();
        let own = opened.budget.used() + session.ledger_bytes();
        let plan = parts.plan(call, &session, request, (self.root, own), self.machine);
        let plan = plan.map_err(|e| match e {
            PlanError::Run(e) => Why::Run(e),
            PlanError::Refused(refused) => Why::Refused(refused),
        })?;
        then(&parts, &plan, session)
    }

    /// Runs a phase that reads what a call of `entry` reads: the communities, or the tree of the
    /// partition that the file keeps, and commits what it made. It takes `workers` threads at the
    /// most, and says there how many it took.
    pub(super) fn call(
        &self,
        phase: Phase,
        workers: &mut usize,
    ) -> Result<Option<hierarchy::Kept>, Fault> {
        let opened = self.open()?;
        let keys = &opened.keys;
        let call = keys.by.call(entry(phase));
        let request = self.request(*workers);
        self.planned(&opened, &call, request, |parts, plan, mut session| {
            *workers = plan.threads().get();
            let grant = plan.admit(self.root, &mut session).map_err(|plan| {
                let refused = plan.refusal().expect("a plan that was not admitted");
                Why::Refused(Box::new(refused.clone()))
            })?;
            let held = grant.memory();
            let file = opened.container();
            let weight = keys.by.weight().map(|weight| weight.input(file));
            let kernel = Kept {
                writer: Mutex::new(self.writer(&held)?),
                keys,
                inputs: weight.transpose()?.flatten().into_iter().collect(),
                started: everygraph_io::now_ns(),
                partition: partition(&opened, phase, &held)?,
            };
            let follow = run::Follow {
                stop: None,
                begin: &|phase, pass| self.follow.reads(phase, pass),
                counted: &|was, now| self.follow.counted(was, now),
                clock: None,
                watch: self.follow.watch(),
            };
            let lists = parts.lists();
            let ran =
                run::execute_with(grant.plan(), &lists, &held, &mut session, &follow, &kernel);
            let made = ran.map_err(|e| match e {
                RunError::Stopped => Fault::Why(Why::Stopped),
                RunError::Refused(refused) => Why::Refused(refused).into(),
                // The tree has no bound: its plan counts what the communities hold.
                RunError::BeyondPlan { refused, .. } if phase != Phase::Communities => {
                    Fault::Ledger(refused)
                }
                e => Why::Run(e).into(),
            })??;
            self.commit(
                kernel
                    .writer
                    .into_inner()
                    .unwrap_or_else(PoisonError::into_inner),
            )?;
            Ok(made)
        })
    }

    /// Counts what the map counts in the groups of the tree, where the file does not keep it.
    pub(super) fn count(&self) -> Result<(), Fault> {
        let opened = self.open()?;
        let keys = &opened.keys;
        let file = opened.container();
        let missing = keys.uncounted(file)?;
        if missing.is_empty() {
            return Ok(());
        }
        let tree = opened.tree()?;
        let started = everygraph_io::now_ns();
        // The tree is whole in the file: a stop loses this alone.
        self.follow.writes(false);
        self.on_fewer(|workers| {
            let memory = self.beside(&opened, *workers);
            let mut writer = self.writer(&memory)?;
            for (of, key) in &missing {
                let made = with_threads(*workers, || {
                    let settings = Settings::default();
                    measure::measure(file, &tree, of, &memory, settings)
                })??;
                measure::store(&mut writer, key, &record(started, &[]), &made)?;
            }
            self.commit(writer)
        })
    }

    /// Lays out the tree.
    pub(super) fn lay_out(&self) -> Result<(), Fault> {
        let opened = self.open()?;
        let keys = &opened.keys;
        let graph = opened.file.graph();
        let tree = opened.tree()?;
        let facts = opened.file.facts();
        let data = graph.data()?;
        let lists = Compressed::mapped(graph.index(), &data).map_err(HierarchyError::from)?;
        let settings = lists.settings();
        let reader = Compressed::batch_bytes(
            facts.nodes,
            facts.entries,
            facts.max_degree,
            settings.batch_entries,
        );
        let shape = levels_and_groups(&tree, &self.beside(&opened, 1))?;
        let started = everygraph_io::now_ns();
        let (plan, memory, workers) = self.fitting(&opened, |memory, workers| {
            Ok(layout::Plan::new(&tree, memory, workers, reader, 0)?)
        })?;
        let made = with_threads(workers, || {
            layout::build(&tree, &lists, facts.directed, &memory, settings, &plan)
        })??;
        let mut writer = self.writer(&memory)?;
        let mut about = record(started, &[]);
        about.parameters = (SHAPE.iter().zip([shape.0, shape.1]))
            .map(|(name, value)| (format!("{FACTS}{name}"), value.to_string()))
            .collect();
        layout::store(&mut writer, &keys.layout, &about, &tree, &made)?;
        self.commit(writer)
    }

    /// Writes the map file in what is `held` of it, which takes its name once it is whole.
    pub(super) fn write(&self, texts: &Said, mut held: Held) -> Result<Vec<LeftOut>, Fault> {
        let opened = self.open()?;
        let keys = &opened.keys;
        let graph = opened.file.graph();
        let names = graph.dictionary(&opened.memory).map_err(|e| match e {
            DictionaryError::Budget(e) => Fault::Ledger(e),
            e => Why::Unnamed(e).into(),
        })?;
        let watch = self.follow.watch();
        let weight = keys.by.counted();
        let types: Vec<_> = (names.types())
            .filter_map(|name| names.of_type(name))
            .map(|named| NodeType {
                name: named.name().unwrap_or_default().to_owned(),
                nodes: named.nodes().len() as u64,
            })
            .collect();
        let request = builder::Request {
            file: opened.container(),
            lists: graph.index(),
            tree: &keys.tree,
            counted: std::slice::from_ref(&weight),
            weight: &weight,
            layers: &[],
            label: None,
            stored: self.file == self.asked.graph,
            names: &|node, text| {
                let key = names.key(NodeId::new(node));
                let key = key.map_err(|e| HierarchyError::Invalid(e.to_string()))?;
                let _ = write!(text, "{key}");
                Ok(())
            },
            types: &types,
            search: true,
            name: &texts.name,
            description: &texts.description,
            attribution: &texts.credit,
            engine: &engine(),
            seed: 0,
            stop: &|| watch.stopped(),
        };
        let (plan, memory, workers) = self.fitting(&opened, |memory, workers| {
            Ok(builder::Plan::new(&request, memory, workers)?)
        })?;
        let partial = everygraph_io::partial(self.asked.out);
        let links = beside(&partial, LINKS);
        let low = scratch_may_fill(Phase::Tiles.name(), directory(&links), plan.scratch);
        low.iter().for_each(|warning| self.follow.warns(warning));
        let mut links = match plan.scratch {
            0 => None,
            _ => {
                let sink = private(&links).and_then(|()| FileSink::create(&links));
                let sink = sink.map_err(|e| Why::File(links.clone(), e))?;
                Some((sink, Partial(Some(links))))
            }
        };
        let scratch = links.as_mut().map(|(sink, _)| sink);
        let left_out = with_threads(workers, || {
            builder::build(&request, &memory, &plan, &mut held.0, scratch)
        })??;
        self.follow.writes(true);
        let (sink, mut guard) = held;
        drop(sink);
        let out = self.asked.out;
        (read_as(self.asked.graph, &partial).and_then(|()| everygraph_io::persist(&partial, out)))
            .map_err(|e| Why::File(out.to_path_buf(), e))?;
        guard.0 = None;
        Ok(left_out)
    }

    /// The room of a step on `workers` threads, beside what `opened` holds.
    pub(super) fn beside(&self, opened: &Opened, workers: usize) -> Memory {
        let ledger = ledger_within(self.budget(), workers, opened.files);
        let left = ledger.saturating_sub(opened.budget.used());
        let budget = Budget::within(self.root, left, 0);
        Memory::from(Arc::new(
            budget.expect("a claim of nothing is never refused"),
        ))
    }

    /// What `plan` gives on the most threads that fit, with the memory that it was made for.
    fn fitting<P>(
        &self,
        opened: &Opened,
        plan: impl Fn(&Memory, usize) -> Result<P, Fault>,
    ) -> Result<(P, Memory, usize), Fault> {
        let on = |workers| {
            let memory = self.beside(opened, workers);
            Ok::<_, Fault>((plan(&memory, workers)?, memory, workers))
        };
        // Each thread takes more, so those that fit are the first of them.
        let (mut fits, mut no) = (0, self.workers() + 1);
        let mut found = None;
        while fits + 1 < no {
            let next = if no > self.workers() {
                no - 1
            } else {
                fits.midpoint(no)
            };
            match on(next) {
                Ok(made) => (fits, found) = (next, Some(made)),
                Err(Fault::Ledger(refused)) if next == 1 => {
                    let held = opened.budget.used().saturating_add(refused.needed);
                    return Err(Why::Short(Short {
                        needs: budget_for(held, 1, opened.files),
                        exact: true,
                        budget: self.budget(),
                    })
                    .into());
                }
                Err(Fault::Ledger(_)) => no = next,
                Err(e) => return Err(e),
            }
        }
        Ok(found.expect("one thread fits, or the step was refused"))
    }

    /// What the tree of the file has: its levels below the whole graph, and its groups.
    pub(super) fn shape(&self) -> Result<Found, Fault> {
        let opened = self.open()?;
        let tree = opened.tree()?;
        let memory = self.beside(&opened, 1);
        let (levels, groups) = levels_and_groups(&tree, &memory)?;
        Ok(Found::Hierarchy(levels, groups))
    }
}

/// The levels of the groups of `tree`, below the whole graph, and their number.
fn levels_and_groups(
    tree: &StoredMap<'_, MmapSource>,
    memory: &Memory,
) -> Result<(u32, u32), Fault> {
    let mut depths = tree.parents(memory)?;
    let mut most = 0;
    // A parent comes before its children.
    for region in 1..depths.len() {
        let depth = depths[depths[region] as usize] + 1;
        depths[region] = depth;
        most = most.max(depth);
    }
    Ok((most, tree.regions() - 1))
}

/// The communities that the tree of `phase` is made of, held in `memory`: none for the phase that
/// finds them.
fn partition(
    opened: &Opened,
    phase: Phase,
    memory: &Memory,
) -> Result<Option<NodeArray<u32>>, Fault> {
    Ok(match phase {
        Phase::Communities => None,
        _ => Some(opened.communities()?.membership(1, memory)?),
    })
}

/// What another program took from the file between two phases.
const NONE_KEPT: &str = "what an earlier phase of the map made is no longer in the file";

/// The operation whose needs those of `phase` are: the tree reads what the communities read.
pub(super) fn entry(phase: Phase) -> &'static Entry {
    match phase {
        Phase::Communities => &hierarchy::KEPT,
        _ => &hierarchy::FOUND,
    }
}

/// `work` on `workers` threads.
fn with_threads<T: Send>(
    workers: usize,
    work: impl FnOnce() -> T + Send,
) -> Result<T, par::ThreadsError> {
    par::with_threads(
        NonZeroUsize::new(workers).unwrap_or(NonZeroUsize::MIN),
        work,
    )
}

/// The path `path` with `ending` after it.
pub(super) fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(ending);
    path.into()
}

fn unopened(e: OpenError) -> Fault {
    match e {
        OpenError::Budget(e) => Fault::Ledger(e),
        e => Why::Unopened(FileError::Open(e)).into(),
    }
}

/// The kernel of a phase: it finds what the phase makes, and writes it to the graph's file.
struct Kept<'a> {
    writer: Mutex<Writer<FileSink>>,
    keys: &'a Keys,
    inputs: Vec<Input>,
    started: Option<i64>,
    /// The communities that the tree is made of; `None` to find them.
    partition: Option<NodeArray<u32>>,
}

impl Kernel<Result<Option<hierarchy::Kept>, HierarchyError>> for Kept<'_> {
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Result<Option<hierarchy::Kept>, HierarchyError>, Error> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let about = || record(self.started, &self.inputs);
        let made = match &self.partition {
            None => {
                let to = (&mut *writer, &self.keys.communities, &about as _);
                hierarchy::keep(args, lanes, memory, to).map(Some)
            }
            Some(partition) => {
                let to = (&mut *writer, &self.keys.tree, &about as _);
                let of = (one_segment(partition)?, &self.keys.options);
                map::keep(lanes, memory, of, to).map(|()| None)
            }
        };
        match made {
            // The run counts it, and says what its plan does not hold.
            Err(HierarchyError::Graph(e)) => Err(e),
            made => Ok(made),
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_format::container::Kind;

    use super::super::{Planned, Texts};
    use super::*;

    #[derive(Default)]
    struct Quiet(Arc<par::Watch>);

    impl Follow for Quiet {
        fn planned(&self, _: &Planned<'_>) -> bool {
            true
        }

        fn ends(&self, _: Found, _: bool) {}

        fn watch(&self) -> &Arc<par::Watch> {
            &self.0
        }
    }

    /// The communities that a tree is made of, and what is written to the graph's file, are held in
    /// the memory of the phase: where that is nothing, both are refused. A step has the most threads
    /// that fit, and in the ledger of those what the open file leaves.
    #[test]
    fn what_a_phase_reads_and_writes_is_in_its_memory() {
        let graph = std::env::current_exe().unwrap();
        let graph = graph.with_file_name("the-memory-of-a-phase.eg");
        let bytes = everygraph_fixtures::file::undirected(&[0, 1, 2], &[1, 0]);
        std::fs::write(&graph, bytes.into_sink().into_inner()).unwrap();
        let asked = Asked {
            graph: &graph,
            out: &graph.with_extension("egmap"),
            no_weight: false,
            again: false,
            memory: None,
            threads: NonZeroUsize::new(5).map(|five| (five, Origin::Argument)),
            texts: Texts::default(),
        };
        let job = Job {
            asked: &asked,
            machine: &crate::machine(None),
            root: &Arc::new(Budget::new(1 << 32)),
            follow: &Quiet::default(),
            file: graph.clone(),
        };
        job.call(Phase::Communities, &mut 1).unwrap();
        let opened = job.open().unwrap();
        let nothing = Memory::from(Arc::new(Budget::new(0)));
        let read = partition(&opened, Phase::Hierarchy, &nothing);
        assert!(matches!(read, Err(Fault::Ledger(_))));
        let mut writer = job.writer(&nothing).unwrap();
        let wrote = writer.add_section("results/x", Kind::RESULT, b"x", None);
        assert!(matches!(wrote, Err(ContainerError::Memory(_))));
        let step = |memory: &Memory, workers| match workers {
            ..=3 => Ok(memory.available()),
            _ => Err(InsufficientBudget::new("step", 1, 0).into()),
        };
        let (left, _, workers) = job.fitting(&opened, step).unwrap();
        assert_eq!(workers, 3);
        let held = opened.budget.used();
        assert!(held > 0);
        assert_eq!(held + left, ledger_within(job.budget(), 3, opened.files));
    }
}
