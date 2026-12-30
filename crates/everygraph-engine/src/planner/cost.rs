// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The cost model: the memory a call reserves, from its entry's counted work
//! (`everygraph_kernels::operation::Work`), the builders of the representations it needs
//! (`crate::represent`), and what the framework holds for any kernel: the readers'
//! buffers and the drivers' partial values.
//!
//! **Memory** is an upper bound of what the run reserves against its budget, and of what
//! the open graph file holds beside it ([`GraphFacts::held`](super::GraphFacts::held)), when every
//! holder of the entry has a bound (an elastic one counted at its least, which takes more
//! only when the budget has room). A frontier has room for every node from the start
//! (`Plan::node_list`), so it never grows.
//! The readers' buffers are the edge-map framework's decode batches, one per worker. The
//! bound is checked against `Budget::peak` on the oracle corpus for every entry
//! (`tests/planner/bits.rs`).
//!
//! The memory is a list of holders ([`PlanHolder`]) for each stage of the run
//! ([`StageCost`]): each build before the kernel, and each stage that the entry declares of
//! its work. The representations are counted from their declarations
//! (`represent::declared`), in their order, with no code for any one of them.

use std::borrow::Cow;
use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{AccessHint, MAX_SEGMENT_BYTES, Rounding};
use everygraph_format::container::{result_room, writing_bytes};
use everygraph_kernels::edge_map::{
    Compressed, Error, FRONTIER_GRAIN, PART_ENTRIES, RUN_ENTRIES, Raw, Settings, Traversed as Done,
    blocks,
};
use everygraph_kernels::operation::{
    Access, Call, Counts, Holder, Holds, Lists, Needs, Pass, ROWS, Representation, SUM, Stage,
    Times, Work,
};

use super::choose::Supplies;
use super::{Estimate, GraphFacts, InLists, PlanHolder, Regime, Supply, Tier};
use crate::represent::{Builder, Built, Derived, Kept, Read, union_buffers};
use crate::weights::{self, Weighs};

// ---- Memory -------------------------------------------------------------------------

/// The memory of one call on one graph, its phase and how it reads.
#[derive(Clone, Debug)]
pub(super) struct Cost {
    /// The phase's name: the operation's.
    pub phase: &'static str,
    /// How the run reads: by frontiers when its kernel or a build does, or by name.
    pub access: Access,
    /// Nodes.
    pub nodes: u64,
    /// The representations the run builds first, unless it serves a kept result.
    pub builds: Vec<Build>,
    /// The stages of the kernel's phase, in order: one at least.
    pub stages: Vec<StageCost>,
    /// The representations that they hold, built first or kept by the session, in the order
    /// of their declarations.
    pub held: Vec<HeldRep>,
    /// Bytes of the result kept in the graph file, read into arrays.
    pub output: u64,
    /// The most that the graph file grows by to keep it.
    pub room: u64,
    /// Bytes of the compressed data parts the run reads from the file.
    pub data: u64,
    /// The edge bytes the kernel reads ([`Reader::reads`]).
    pub reads: Option<Estimate>,
    /// The first holder without a bound, and the purposes its reservations are made
    /// under; `None` when every holder of the kernel has a bound.
    pub unknown: Option<(&'static str, &'static [&'static str])>,
    /// The most the elastic holders write to scratch.
    pub scratch: u64,
}

/// A representation a run may build before its kernel.
#[derive(Clone, Debug)]
pub(super) struct Build {
    /// Which.
    pub rep: Representation,
    /// The edge bytes it reads.
    pub reads: Option<Estimate>,
    /// What its stage holds.
    pub stage: StageCost,
}

/// A representation that the kernel's phase holds.
#[derive(Clone, Copy, Debug)]
pub(super) struct HeldRep {
    /// Which.
    pub rep: Representation,
    /// What it holds.
    pub holder: PlanHolder,
    /// The most that rounding its arrays to pages adds; 0 when the session kept it, whose
    /// count is rounded.
    pub pages: u64,
    /// Whether the run holds it to its end and the session keeps it; else the run frees
    /// what its stages no longer read.
    pub kept: bool,
}

/// What a stage of a run holds in the ledger, besides what every stage holds.
#[derive(Clone, Debug)]
pub(super) struct StageCost {
    /// Its name.
    pub name: &'static str,
    /// What it does, for `explain`.
    pub step: &'static str,
    /// How it reads.
    pub access: Access,
    /// The holders its entry declares for it, and the drivers' partial values.
    pub state: Vec<PlanHolder>,
    /// The readers' buffers (P-14's fixed buffers), and the buffers of a column built in
    /// the stage.
    pub buffers: u64,
    /// The readers of the out-lists at once: those of a stream (`streamed`), which reads
    /// no other lists.
    pub readers: u64,
    /// The bytes each reader holds, when `buffers` is the readers' alone; else 0.
    pub per_reader: u64,
    /// The most that writing the result to the graph file holds: once the kernel is done, in
    /// the place of `buffers`.
    pub writer: u64,
    /// The representations it holds.
    pub held: Vec<PlanHolder>,
    /// The most the page backend adds to the arrays above by rounding their blocks to
    /// whole pages (`Rounding::most`), as the ledger counts them. What the session kept
    /// is counted rounded.
    pub pages: u64,
    /// Its passes over the lists.
    pub passes: Times,
    /// What they read of the lists in the graph file: nothing of a raw copy, nor of lists that
    /// were built in memory.
    pub file: FileReads,
}

/// What passes read of the lists in the graph file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileReads {
    /// The bytes of the out-lists and of the in-lists that they read; 0 for those that they do
    /// not.
    pub lists: [u64; 2],
    /// Those passes.
    pub passes: Times,
    /// The bytes that they read in all, at the most; `None` when the structure of the graph sets
    /// their number.
    pub most: Option<u64>,
}

impl FileReads {
    const NONE: Self = Self {
        lists: [0; 2],
        passes: Times::exactly(0),
        most: Some(0),
    };

    /// What `passes` over these `lists` of the file read.
    fn of(lists: [u64; 2], passes: Times) -> Self {
        let bytes = lists[0].saturating_add(lists[1]);
        if bytes == 0 || passes == Times::exactly(0) {
            return Self::NONE;
        }
        let most = match passes {
            Times::Between(_, high) => Some(high.saturating_mul(bytes)),
            Times::Open(_) => None,
        };
        Self {
            lists,
            passes,
            most,
        }
    }

    /// What these passes read, and then `more`.
    fn then(self, more: Self) -> Self {
        let ([out, inn], [more_out, more_in]) = (self.lists, more.lists);
        Self {
            lists: [out.max(more_out), inn.max(more_in)],
            passes: self.passes.then(more.passes),
            most: self.most.zip(more.most).map(|(a, b)| a.saturating_add(b)),
        }
    }
}

/// What a cost is counted on: the graph, where the run reads what a pair of it weighs, the
/// threads of the run, the tier it reads, how the page backend rounds a block, and what the
/// holders that the run has counted at its checkpoint hold from there on.
#[derive(Clone, Copy, Debug)]
pub(super) struct On<'a> {
    pub graph: &'a GraphFacts,
    pub weighs: Weighs<'a>,
    pub threads: NonZeroUsize,
    pub tier: Tier,
    pub pages: Rounding,
    pub counted: Option<&'a [(&'static str, Holds)]>,
}

impl Cost {
    /// The cost of `call`, which `needs` what it says, on what `on` says, with the
    /// derived representations of `supplies`. Each stage holds, besides its own state,
    /// every representation the run takes from the session or has built before it; of one
    /// of this call alone, what the kernel's stage says is left.
    pub(super) fn of(call: &Call, needs: &Needs, on: &On<'_>, supplies: &Supplies) -> Self {
        let On { graph, pages, .. } = *on;
        let mut data = graph.data_bytes;
        let mut held: Vec<HeldRep> = supplies.kept().collect();
        let mut builds: Vec<Build> = Vec::new();
        let mut columns = Vec::new();
        for (d, supply) in supplies.iter() {
            match (supply, d.built) {
                (Supply::Held, _) => {}
                (Supply::File, _) => data += (d.in_file)(graph).unwrap_or(0),
                (_, Built::Column(work)) => columns.push(work(graph, on.threads.get())),
                (_, Built::Kept(kept)) => {
                    let made = Made::of(d, &kept, on, supplies);
                    let mut stage = made.stage;
                    stage.hold(&held);
                    builds.push(Build {
                        rep: d.rep,
                        reads: made.reads,
                        stage,
                    });
                    held.push(HeldRep {
                        rep: d.rep,
                        holder: made.held,
                        pages: made.pages,
                        kept: supply == Supply::Build,
                    });
                }
            }
        }
        let reader = Reader::of(needs, on, supplies);
        let counts = &reader.counts;
        let work = call.work(counts);
        // A holder the run has counted at its checkpoint holds what it said there; before,
        // its kernel has the checkpoint ahead. A count is no less than the holder's least:
        // the bytes a run holds until its checkpoint (`Plan::counting_bytes`) are then a
        // lower bound of the plan of whatever it counts, so a refusal before any work
        // never refuses a run that would have fitted.
        let counted = |name| {
            on.counted?
                .iter()
                .find(|(n, _)| *n == name)
                .map(|&(_, holds)| holds)
        };
        let ahead = call.entry().checkpoint.is_some() && on.counted.is_none();
        let plan = |h: &Holder| match counted(h.name) {
            Some(holds) => PlanHolder::counted(h.name, holds, h.least(counts)),
            None => PlanHolder::of(h, counts, ahead),
        };
        let alone = held.iter().any(|h| !h.kept);
        let stage = |s: &Stage| {
            let words = (s.name.unwrap_or(call.name()), s.step);
            let left = s.left_of_own.iter().filter(|_| alone);
            let holders: Vec<Holder> = s.holders.iter().chain(left).copied().collect();
            let mut stage = reader.stage(words, &holders, plan, (s.readers, s.adds), &s.passes);
            stage.hold((held.iter()).filter(|h| h.kept || s.left_of_own.is_none()));
            stage
        };
        let mut stages: Vec<StageCost> = work.stages.iter().map(stage).collect();
        // A column is built once the kernel is done, in its last stage: it holds its
        // buffers beside the readers'.
        if let Some(last) = stages.last_mut() {
            for work in columns {
                last.buffers += work.peak;
                last.per_reader = 0;
                last.pages += pages.most(work.arrays);
            }
        }
        let output = call.result(graph.shape());
        let room = result_room(
            graph.table_bytes,
            output.columns.len() as u64,
            graph.nodes.into(),
            output.bytes(graph.nodes),
        );
        if let Some(last) = stages
            .last_mut()
            .filter(|_| output.stored && graph.path.is_some())
        {
            last.writer = writing_bytes(room);
        }
        let open = |h: &&Holder| counted(h.name).is_none();
        let scratch = |s: &Stage| -> u64 {
            let open = s.holders.iter().filter(open);
            open.map(|h| h.scratch(counts)).fold(0, u64::saturating_add)
        };
        let every = builds.iter().map(|b| &b.stage).chain(&stages);
        Self {
            phase: call.name(),
            access: every.map(|s| s.access).max().unwrap_or(Access::Scan),
            nodes: graph.nodes.into(),
            // A kept column, and the validity of a nullable one, is read into an array.
            output: output.bytes(graph.nodes)
                + rows_of_query(call, &work, counts)
                + pages.most(2 * output.columns.len() as u64),
            room,
            // A run whose kernel reads only what its session kept reads no lists.
            data: if work.passes().next().is_none() && builds.is_empty() {
                0
            } else {
                data
            },
            reads: reader.reads(work.passes()),
            unknown: (work.holders().filter(open))
                .find(|h| h.most.is_none())
                .map(|h| (h.name, h.purposes)),
            scratch: work.stages.iter().map(scratch).max().unwrap_or(0),
            builds,
            stages,
            held,
        }
    }

    /// The stage of the kernel's phase that holds the most state.
    pub(super) fn largest(&self) -> &StageCost {
        (self.stages.iter().rev())
            .max_by_key(|s| s.bytes())
            .expect("a kernel's work has a stage")
    }

    /// What the run reads of the lists in the graph file.
    pub(super) fn file(&self) -> FileReads {
        let every = self.builds.iter().map(|b| &b.stage).chain(&self.stages);
        every.map(|s| s.file).fold(FileReads::NONE, FileReads::then)
    }

    /// The most state that a stage of the kernel's phase holds until the next count.
    pub(super) fn counting_bytes(&self) -> u64 {
        let counting = |s: &StageCost| {
            let holders = s.state.iter().chain(&s.held);
            holders.map(PlanHolder::counting).sum::<u64>() + s.pages
        };
        self.stages.iter().map(counting).max().unwrap_or(0)
    }

    /// What the elastic holders of one of its stages take, at the most, beyond their least
    /// when the budget has room.
    pub(super) fn more(&self) -> u64 {
        self.stages.iter().map(StageCost::more).max().unwrap_or(0)
    }

    /// The representations that the session keeps of the run.
    pub(super) fn kept(&self) -> impl Iterator<Item = &HeldRep> {
        self.held.iter().filter(|h| h.kept)
    }
}

/// The most bytes of the rows that the query `call` gives, of the `work` on lists of these
/// `counts`: their number is known at its end. 0 for a kernel.
fn rows_of_query(call: &Call, work: &Work, counts: &Counts) -> u64 {
    let mut holders = work.holders().filter(|_| call.entry().is_query());
    let rows = holders.find(|h| h.name == ROWS);
    rows.and_then(|h| h.most(counts)).unwrap_or(0)
}

/// What the build of a representation costs, for a session to keep it.
struct Made {
    /// The edge bytes it reads.
    reads: Option<Estimate>,
    /// Its stage, without what the run held before it.
    stage: StageCost,
    /// The representation, once built.
    held: PlanHolder,
    /// The most that the pages of its arrays add.
    pages: u64,
}

impl Made {
    /// The build of `d`, which a session keeps as `kept` says, on what `on` says, in a run
    /// with the representations of `supplies`.
    fn of(d: &Derived, kept: &Kept, on: &On<'_>, supplies: &Supplies) -> Self {
        let words = (kept.phase, kept.step);
        match kept.build {
            Builder::Lists(work, _) => {
                let work = work(on.graph, on.threads.get());
                let holder = |bytes| {
                    if work.exact {
                        PlanHolder::exact(kept.holds, bytes)
                    } else {
                        PlanHolder::upper(kept.holds, bytes)
                    }
                };
                let pages = on.pages.most(work.held_arrays);
                let ([out, in_lists], passes) =
                    (in_file(on, supplies), Times::exactly(work.passes));
                let reads_in = d.from.uses(Representation::InLists);
                Self {
                    reads: Some(Estimate::exact(work.bytes_read)),
                    stage: StageCost {
                        held: vec![holder(work.peak + on.pages.most(work.arrays))],
                        pages,
                        passes,
                        file: FileReads::of([out, if reads_in { in_lists } else { 0 }], passes),
                        ..StageCost::empty(words)
                    },
                    held: holder(work.held),
                    pages,
                }
            }
            Builder::Own(own) => {
                let reader = Reader::of(&d.from, on, supplies);
                let work = (own.work)(&reader.counts);
                let plan = |h: &Holder| PlanHolder::of(h, &reader.counts, false);
                let drives = (work.readers, work.adds);
                let stage = reader.stage(words, &work.holders, plan, drives, &work.passes);
                Self {
                    reads: reader.reads(&work.passes),
                    stage,
                    held: plan(&work.held),
                    pages: (on.pages).most(work.held.blocks(&reader.counts, on.pages.from)),
                }
            }
        }
    }
}

/// The bytes of the out-lists of the graph file, and of its in-lists where a run with the
/// representations of `supplies` reads them there.
fn in_file(on: &On<'_>, supplies: &Supplies) -> [u64; 2] {
    let from = supplies.get(Representation::InLists);
    let inn = on.graph.inn.filter(|_| from == Some(Supply::File));
    [on.graph.data_bytes, inn.map_or(0, |i| i.data_bytes)]
}

/// What reads lists in a run: its kernel, or the build of a representation that an entry
/// declares. It reads the lists that a run gives to a reader of its needs.
struct Reader<'a> {
    on: &'a On<'a>,
    /// The graph of the lists it reads: the graph's own, or that of a representation read
    /// in their place.
    graph: Cow<'a, GraphFacts>,
    /// The in-lists it reads beside them.
    inn: Option<InLists>,
    /// Whether they hold both directions of a directed graph.
    merged: bool,
    /// Whether they are those of the graph file.
    from_file: bool,
    /// Bytes of the compressed data parts of the file that hold those lists: its out-lists, and
    /// its in-lists.
    data: [u64; 2],
    counts: Counts,
    /// Where it reads the weights and the numbers of edges of its entries as its scan goes
    /// on.
    streamed: [Weighs<'a>; 2],
    /// Whether it reads the weight or the times of its entries.
    columns: bool,
}

impl<'a> Reader<'a> {
    /// The reader that `needs` what it says, in a run with the representations of
    /// `supplies`.
    fn of(needs: &Needs, on: &'a On<'a>, supplies: &Supplies) -> Self {
        let mut graph = Cow::Borrowed(on.graph);
        let mut inn = None;
        let mut from_file = on.tier == Tier::Compressed;
        for (d, supply) in supplies.iter().filter(|(d, _)| needs.uses(d.rep)) {
            match d.read {
                Read::Lists(Some(facts)) => {
                    graph = Cow::Owned(facts(on.graph));
                    from_file = supply == Supply::File;
                }
                Read::Beside(lists) => inn = Some(lists(on.graph)),
                Read::Lists(None) | Read::Apart => {}
            }
        }
        // Lists read in place of the graph's hold both directions.
        let merged = matches!(graph, Cow::Owned(_));
        let inn = inn.filter(|_| !merged);
        let [out, in_lists] = in_file(on, supplies);
        let reads_in = merged || needs.uses(Representation::InLists);
        // A query reads the lists of the nodes it is given: those of one node in both
        // directions are together the longest that it merges.
        let asked = on.graph.asked.map(|asked| {
            let ([out, of_inn], [longest, in_longest]) = (asked.entries, asked.longest);
            match inn {
                Some(_) => (
                    out.saturating_add(of_inn),
                    longest.saturating_add(in_longest),
                ),
                None => (out, longest),
            }
        });
        let (entries, max_degree) = asked.unwrap_or((graph.entries, graph.max_degree));
        Self {
            data: [out, if reads_in { in_lists } else { 0 }],
            counts: Counts {
                nodes: graph.nodes,
                entries,
                max_degree,
                directed: graph.directed,
                in_lists: inn.is_some(),
                weighted: on.weighs.read_by(needs, merged),
                repeats: graph.shape().repeats,
                workers: on.threads.get() as u64,
            },
            streamed: [
                (Representation::Values, on.weighs),
                (Representation::EdgeCounts, Weighs::edges(on.graph)),
            ]
            .map(|(rep, from)| if needs.uses(rep) { from } else { Weighs::One }),
            columns: needs.reads_pairs() && (graph.shape().weight || graph.shape().time),
            on,
            graph,
            inn,
            merged,
            from_file,
        }
    }

    /// Of the data parts, the bytes that a pass over `lists` reads: none for in-lists that the
    /// file does not hold.
    fn bytes(&self, lists: Lists) -> [u64; 2] {
        let [out, inn] = self.data;
        let apart = self.on.graph.directed && !self.merged;
        match lists {
            Lists::Out if apart => [out, 0],
            Lists::In if apart => [0, inn],
            _ => self.data,
        }
    }

    /// The edge bytes that `passes` over its lists read, as whole passes over the data
    /// parts that hold them; `high` is a bound. None on the raw copy. `None` for a search:
    /// a bottom-up step scans the lists again at each level, so its levels set its passes.
    fn reads<'p>(&self, passes: impl IntoIterator<Item = &'p Pass>) -> Option<Estimate> {
        if self.on.tier == Tier::Raw {
            return Some(Estimate::exact(0));
        }
        let (mut fewest, mut most) = (0_u64, 0_u64);
        for pass in passes {
            let Times::Between(low, high) = pass.times else {
                return None;
            };
            // In-lists built from the out-lists have as many entries.
            let bytes = match self.bytes(pass.lists) {
                [0, 0] => self.data[0],
                [out, inn] => out.saturating_add(inn),
            };
            fewest = fewest.saturating_add(low.saturating_mul(bytes));
            most = most.saturating_add(high.saturating_mul(bytes));
        }
        Some(Estimate {
            value: most,
            low: fewest,
            high: most,
            basis: "model",
        })
    }

    /// The stage of this reader, of these `words`, its name and its step: `holders`, each
    /// planned by `plan`, with `readers` readers a worker on each list, in `passes` whose
    /// bodies add up values of at most `adds` bytes.
    fn stage(
        &self,
        words: (&'static str, &'static str),
        holders: &[Holder],
        plan: impl Fn(&Holder) -> PlanHolder,
        (readers, adds): (u64, u64),
        passes: &[Pass],
    ) -> StageCost {
        if Access::of(passes) == Access::Named {
            return self.named(words, holders.iter().map(plan).collect(), passes);
        }
        let (graph, threads) = (&*self.graph, self.on.threads.get() as u64);
        let n = u64::from(graph.nodes);
        // A reader per task running at once: the tasks of a scan hold `chunk_entries`
        // entries each but the last, and a frontier runs in runs of `RUN_ENTRIES`
        // entries or fewer (`runs` below).
        let tasks = graph.entries / Settings::default().chunk_entries.max(1) + 1;
        let groups = n.div_ceil(FRONTIER_GRAIN as u64) + 1;
        // A long list of `push_with` is a run of its own, so it adds a run before and
        // after it: at most two per `PART_ENTRIES` entries.
        let runs = 2 * (graph.entries + n) / RUN_ENTRIES as u64
            + 2 * graph.entries / PART_ENTRIES as u64
            + groups;
        let access = Access::of(passes);
        let pieces = if access == Access::Mixed { runs } else { 0 };
        let readers = readers * threads.min(tasks.max(pieces).max(1));
        // A plan of the out-lists and one of the in-lists each keep their readers.
        let per_reader = match self.on.tier {
            Tier::Compressed => {
                reader_bytes(graph, graph.max_degree)
                    + (self.inn).map_or(0, |i| reader_bytes(graph, i.max_degree))
            }
            Tier::Raw => 0,
        };
        // Each driver call holds one partial value per reduction block, of at most `adds`
        // bytes. `PageRank` keeps its exact sums per worker (`Plan::scan_keep`). Each plan,
        // of the out-lists and of the in-lists, holds the start of each block (4 bytes) and
        // the end.
        let plans = 1 + u64::from(self.inn.is_some());
        let blocks = u64::from(blocks(graph.nodes));
        let mut partials = blocks * adds + plans * (blocks + 1) * 4;
        // A frontier driver holds, per group, its result, and for a group that waits for
        // the waves its index, its count of runs and where its runs start; per run, its
        // range, its end while it is cut and the index of a long list (`Plan::drive`,
        // `Plan::cut`). The `2 * result` per run is the slack for two results per run: in
        // the first wave of `push_with`, a run's result beside the one the wave's map
        // returns. A frontier holds at most every node: two consecutive runs of a group
        // hold more than `RUN_ENTRIES` entries and nodes, so a frontier of `m` entries is
        // cut into at most `2 (m + n) / RUN_ENTRIES` runs, two more per long list and one
        // more per group (`runs` above).
        // A driver over a node set (`Plan::frontier_set`, `Plan::push_set`) drives one
        // group per call, a call per task at once and no more tasks than groups: its calls
        // hold partial values within the same bound. Its tasks are not partial values:
        // their list and their sums are a holder of the kernel, "node set tasks"
        // (`NodeSet::task_bytes`, from `TASK_WORDS` and the node count).
        if access == Access::Mixed {
            let result = size_of::<Option<(u64, Done)>>()
                .max(size_of::<Option<Result<(u64, Done), Error>>>());
            let result = result as u64 + (adds - SUM);
            let run = 2 * result + (size_of::<Range<usize>>() + 4 + 8) as u64;
            let group = result + 3 * size_of::<usize>() as u64;
            partials += runs * run + groups * group;
        }
        let mut state: Vec<PlanHolder> = holders.iter().map(plan).collect();
        state.push(PlanHolder::upper("partial values", partials));
        let threads = self.on.threads.get();
        // A worker reads from one column at a time.
        let streamed = self
            .streamed
            .map(|from| weights::buffers(from, threads, None));
        let streamed = streamed.into_iter().max().unwrap_or(0);
        if streamed > 0 {
            state.push(PlanHolder::upper("weight buffers", streamed));
        }
        if self.counts.weighted {
            let lists = self.merged.then(|| union_buffers(self.on.graph, threads));
            // They are given back before the kernel holds the rest of its state, so they
            // count for what they hold above it.
            let rest = state.iter().filter(|h| h.name != weights::WEIGHTS);
            let buffers = weights::buffers(self.on.weighs, threads, lists)
                .saturating_sub(rest.map(PlanHolder::counting).sum());
            if buffers > 0 {
                state.push(PlanHolder::upper("weight buffers", buffers));
            }
        }
        let blocks = |h: &Holder| h.blocks(&self.counts, self.on.pages.from);
        let file = passes.iter().filter(|_| self.from_file);
        let file = file.map(|p| FileReads::of(self.bytes(p.lists), p.times));
        StageCost {
            access,
            state,
            buffers: readers * per_reader,
            readers,
            per_reader,
            writer: 0,
            pages: self.on.pages.most(holders.iter().map(blocks).sum()),
            passes: Times::of(passes),
            file: file.fold(FileReads::NONE, FileReads::then),
            ..StageCost::empty(words)
        }
    }
}

impl Reader<'_> {
    /// The stage of a query, of these `words`, which holds `state`: on the thread that runs it,
    /// a reader of the out-lists and one of the in-lists, and one column at a time. It starts no
    /// edge map, whose plan and partial values it does not hold.
    fn named(
        &self,
        words: (&'static str, &'static str),
        mut state: Vec<PlanHolder>,
        passes: &[Pass],
    ) -> StageCost {
        let graph = &*self.graph;
        let [out, inn] = match graph.asked {
            Some(asked) => asked.longest,
            None => [graph.max_degree, self.inn.map_or(0, |inn| inn.max_degree)],
        };
        let beside = self.inn.map_or(0, |_| reader_bytes(graph, inn));
        let column = |w: &Weighs<'_>| matches!(w, Weighs::Column(_));
        if self.columns || self.streamed.iter().any(column) {
            let reader = PlanHolder::upper("weight buffers", weights::READER_BYTES);
            state.push(reader);
        }
        let file = FileReads::of(self.bytes(Lists::All), Times::of(passes));
        let buffers = reader_bytes(graph, out) + beside;
        StageCost {
            access: Access::Named,
            state,
            buffers,
            readers: 1,
            per_reader: buffers,
            passes: Times::of(passes),
            file: if self.from_file {
                file
            } else {
                FileReads::NONE
            },
            ..StageCost::empty(words)
        }
    }
}

/// The passes of a phase of these `stages`, when their number is set and it ends with the
/// last ([`Phase::passes`](super::Phase::passes)).
pub(super) fn passes<'a>(stages: impl IntoIterator<Item = &'a StageCost>) -> Option<u64> {
    let (mut passes, mut last) = (0, 0);
    for stage in stages {
        let Times::Between(low, high) = stage.passes else {
            return None;
        };
        if low != high {
            return None;
        }
        (passes, last) = (passes + low, low);
    }
    (last > 0).then_some(passes)
}

impl StageCost {
    /// The stage of these `words`, its name and its step, that holds and reads nothing.
    fn empty((name, step): (&'static str, &'static str)) -> Self {
        Self {
            name,
            step,
            access: Access::Scan,
            state: Vec::new(),
            buffers: 0,
            readers: 0,
            per_reader: 0,
            writer: 0,
            held: Vec::new(),
            pages: 0,
            passes: Times::exactly(0),
            file: FileReads::NONE,
        }
    }

    /// Holds `held` too, before what it holds.
    fn hold<'h>(&mut self, held: impl IntoIterator<Item = &'h HeldRep>) {
        let own = std::mem::take(&mut self.held);
        for h in held {
            self.held.push(h.holder);
            self.pages += h.pages;
        }
        self.held.extend(own);
    }

    /// What the plan counts for its own holders ([`PlanHolder::planned`]).
    pub(super) fn state_bytes(&self) -> u64 {
        self.state.iter().map(PlanHolder::planned).sum()
    }

    /// Its state: its own and the representations it holds, with the pages their arrays
    /// are rounded to.
    pub(super) fn bytes(&self) -> u64 {
        self.state_bytes() + self.held_bytes() + self.pages
    }

    /// What the plan counts for the representations it holds.
    pub(super) fn held_bytes(&self) -> u64 {
        self.held.iter().map(PlanHolder::planned).sum()
    }

    /// What the elastic holders take beyond their least when the budget has room.
    fn more(&self) -> u64 {
        self.state
            .iter()
            .filter(|h| h.elastic)
            .map(|h| h.most.map_or(0, |most| most - h.least))
            .sum()
    }

    /// What the writer of the result holds more than the readers did.
    fn beyond_readers(&self) -> u64 {
        self.writer.saturating_sub(self.buffers)
    }

    /// What it holds in the ledger: its own holders, the readers' buffers, the
    /// representations, and the pages their arrays are rounded to.
    pub(super) fn holders(&self) -> Vec<PlanHolder> {
        let mut holders = self.state.clone();
        holders.push(
            PlanHolder::upper("read buffers", self.buffers)
                .times(self.buffers / self.per_reader.max(1), self.per_reader),
        );
        holders.push(PlanHolder::upper("write buffers", self.beyond_readers()));
        holders.extend(&self.held);
        holders.push(PlanHolder::upper(PAGE_ROUNDING, self.pages));
        holders
    }
}

/// The holder of the pages that a stage's arrays are rounded to.
pub(super) const PAGE_ROUNDING: &str = "page rounding";

/// `cost` with the readers of a stream (`Compressed::streamed`, the streamed regime) in place
/// of decode readers, and their window: half of what `budget` leaves beside the open
/// file, the state and the readers' smallest size, shared among them, in the stage that
/// leaves the least; or the window `reads` of a run under way, whose readers keep it.
pub(super) fn streamed(
    mut cost: Cost,
    graph: &GraphFacts,
    budget: u64,
    reads: Option<usize>,
) -> (Cost, usize) {
    let batch = Settings::default().batch_entries;
    let each = |window| {
        Compressed::reader_bytes(
            graph.nodes,
            graph.entries,
            graph.data_bytes,
            graph.max_degree,
            window,
            batch,
        )
    };
    let left = budget.saturating_sub(graph.held);
    let window = |s: &StageCost| {
        // What the readers hold besides their windows comes first.
        let left = left
            .saturating_sub(s.bytes())
            .saturating_sub(s.readers.saturating_mul(each(0)));
        Compressed::window_for(left, usize::try_from(s.readers).unwrap_or(usize::MAX))
    };
    let stages = || cost.builds.iter().map(|b| &b.stage).chain(&cost.stages);
    // A run that reads no lists has a window too: what its largest stage leaves.
    let reads_none = stages().all(|s| s.readers == 0);
    let window = reads.unwrap_or_else(|| {
        let read = stages().filter(|s| s.readers > 0 || reads_none);
        let windows = read.map(window).min();
        windows.expect("a kernel's work has a stage")
    });
    let builds = cost.builds.iter_mut().map(|b| &mut b.stage);
    for s in builds.chain(&mut cost.stages) {
        s.per_reader = each(window);
        s.buffers = s.readers.saturating_mul(s.per_reader);
    }
    (cost, window)
}

/// The most one decode reader of the framework holds on lists of `graph` whose longest has
/// `max_degree` entries.
fn reader_bytes(graph: &GraphFacts, max_degree: u32) -> u64 {
    let batch = Settings::default().batch_entries;
    Compressed::batch_bytes(graph.nodes, graph.entries, max_degree, batch)
}

/// Whether the state a call that `needs` what it says holds on `graph` is in one
/// segment: one value per node, and one weight per entry when it reads them as `weighs`
/// says, of both directions in a projection. Only wasm32 limits it (ADR 0002).
pub(super) fn one_segment(graph: &GraphFacts, needs: &Needs, weighs: Weighs<'_>) -> bool {
    let projection = graph.directed && needs.uses(Representation::Projection);
    let weights = match weighs.read_by(needs, projection) {
        true if projection => 16,
        true => 8,
        false => 0,
    };
    8 * (u64::from(graph.nodes) + 1) <= MAX_SEGMENT_BYTES
        && graph.entries.saturating_mul(weights) <= MAX_SEGMENT_BYTES
}

/// Whether `graph` has a raw copy: its offsets in one segment, and every list within
/// one part of the targets (`Raw`). Only wasm32 limits either (ADR 0002).
pub(super) fn raw_fits(graph: &GraphFacts) -> bool {
    8 * (u64::from(graph.nodes) + 1) <= MAX_SEGMENT_BYTES
        && u64::from(graph.max_degree) <= Raw::PART_ENTRIES
}

/// Threads for `graph`, at most `cap`: one per task of the framework's partition
/// (`Settings::chunk_entries`), so that no thread starts without work.
pub(super) fn threads(graph: &GraphFacts, cap: NonZeroUsize) -> NonZeroUsize {
    let tasks = graph
        .entries
        .div_ceil(Settings::default().chunk_entries)
        .max(1);
    NonZeroUsize::new(cap.get().min(usize::try_from(tasks).unwrap_or(usize::MAX)))
        .unwrap_or(NonZeroUsize::MIN)
}

/// The advice for a phase in `regime` (ADR 0011): a graph that fits is warmed; a stream's
/// phase is shown as read in order, the advice its source gives itself before scans; a
/// phase of random access only (`random`) whose working set exceeds what the budget leaves
/// (`room`) gets `MADV_RANDOM`; a phase that scans, alone or between frontiers, keeps the
/// kernel's read-ahead. No kernel reads at random alone, so no plan has `MADV_RANDOM`.
pub fn advice(random: bool, regime: Regime, working_set: u64, room: u64) -> AccessHint {
    match regime {
        Regime::InMemory => AccessHint::WillNeed,
        // The stream advises its own reads, by phase (`Compressed::streamed`).
        Regime::Streamed => AccessHint::Sequential,
        _ if random && working_set > room => AccessHint::Random,
        _ => AccessHint::Normal,
    }
}
