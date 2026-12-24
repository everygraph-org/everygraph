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
//! The memory is a list of holders ([`PlanHolder`]) for the kernel's phase
//! ([`Cost::holders`]), and one for each build before it ([`Build::holds`]): the planner
//! makes each a stage. The representations are counted from their declarations
//! (`represent::DERIVED`), in their order, with no code for any one of them.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{AccessHint, MAX_SEGMENT_BYTES, Rounding, widen};
use everygraph_format::adjacency::{Batch, SLACK};
use everygraph_kernels::edge_map::{
    Compressed, Error, FRONTIER_GRAIN, PART_ENTRIES, RUN_ENTRIES, Raw, Settings, Traversed as Done,
    block_nodes, blocks,
};
use everygraph_kernels::operation::{Access, Call, Counts, Needs, Representation, Shape, Times};

use super::choose::Supplies;
use super::{GraphFacts, InLists, PlanHolder, Regime, Supply, Tier};
use crate::represent::{self, Built, Read};

// ---- Memory -------------------------------------------------------------------------

/// The memory of one call on one graph, its phase and how it reads.
#[derive(Clone, Debug)]
pub(super) struct Cost {
    /// The phase's name: the operation's.
    pub phase: &'static str,
    /// What the kernel does, for `explain`.
    pub step: &'static str,
    /// How it reads.
    pub access: Access,
    /// Nodes.
    pub nodes: u64,
    /// The kernel's holders, as its entry declares them, and the drivers' partial
    /// values.
    pub kernel: Vec<PlanHolder>,
    /// The readers' buffers (P-14's fixed buffers), and the buffers of a build inside the
    /// kernel's phase.
    pub buffers: u64,
    /// The readers of the out-lists at once: those of a stream (`streamed`), which reads
    /// no other lists.
    pub readers: u64,
    /// The bytes each reader holds, when `buffers` is the readers' alone; else 0.
    pub per_reader: u64,
    /// The representations the kernel's phase holds, built first or kept by the session,
    /// in the order of their declarations.
    pub held: Vec<(Representation, PlanHolder)>,
    /// Bytes of the result kept in the graph file.
    pub output: u64,
    /// The most the page backend adds to the arrays above by rounding their blocks to
    /// whole pages (`Rounding::most`), as the ledger counts them.
    pub pages: u64,
    /// The part of `pages` that the raw copy's arrays take, which every stage that holds
    /// the copy counts; 0 on the compressed lists.
    pub copy_pages: u64,
    /// Bytes of the compressed data parts the run reads from the file.
    pub data: u64,
    /// The kernel's passes over the lists.
    pub passes: Times,
    /// The first holder without a bound, and the purposes its reservations are made
    /// under; `None` when every holder of the kernel has a bound.
    pub unknown: Option<(&'static str, &'static [&'static str])>,
    /// The most the elastic holders write to scratch.
    pub scratch: u64,
    /// The representations the run builds first, unless it serves a kept result.
    pub builds: Vec<Build>,
}

/// A representation a run may build before its kernel.
#[derive(Clone, Debug)]
pub(super) struct Build {
    /// Which.
    pub rep: Representation,
    /// Its counted work.
    pub work: Built,
    /// What its stage holds in the ledger, besides what every stage holds.
    pub holds: Vec<PlanHolder>,
}

/// What a cost is counted on: the graph, the threads of the run, the tier it reads, how
/// the page backend rounds a block, and the bytes of the holders the run has counted at
/// its checkpoint, each taken as exact and as no less than the holder's least.
#[derive(Clone, Copy, Debug)]
pub(super) struct On<'a> {
    pub graph: &'a GraphFacts,
    pub threads: NonZeroUsize,
    pub tier: Tier,
    pub pages: Rounding,
    pub counted: Option<&'a [(&'static str, u64)]>,
}

impl Cost {
    /// The cost of `call`, which `needs` what it says, on what `on` says, with the
    /// derived representations of `supplies`. A run on the raw copy reads it alone: it
    /// reads no other representation (such a plan is refused); a run on the compressed
    /// lists reads every other one supplied.
    pub(super) fn of(call: &Call, needs: &Needs, on: &On<'_>, supplies: &Supplies) -> Self {
        let On {
            graph,
            threads,
            tier,
            pages,
            ..
        } = *on;
        let in_counts = graph
            .inn
            .unwrap_or_else(|| represent::in_lists_bound(graph));
        let mut held: Vec<(Representation, PlanHolder)> = Vec::new();
        let mut builds = Vec::new();
        let mut data = graph.data_bytes;
        let mut lists = None;
        let mut beside = false;
        let mut columns = Vec::new();
        // The raw copy's offsets and the parts of its targets (`Raw::decode`). A part ends
        // at a list, so two parts in a row hold more than `PART_ENTRIES` entries.
        let copy_pages = match tier {
            Tier::Raw => pages.most(2 * graph.entries.div_ceil(Raw::PART_ENTRIES).max(1)),
            Tier::Compressed => 0,
        };
        let read = supplies
            .iter()
            .filter(|(d, _)| (d.rep == Representation::Raw) == (tier == Tier::Raw));
        for (d, supply) in read {
            let work = (d.work)(graph, threads.get(), in_counts);
            match d.read {
                Read::Lists(facts) => lists = facts.map(|f| f(graph, in_counts)),
                Read::Beside => beside = true,
                Read::Column => columns.push((work, d.arrays)),
            }
            if supply == Supply::File {
                data += (d.in_file)(graph).unwrap_or(0);
            } else if d.kept.is_some() {
                if supply == Supply::Build {
                    // Its stage holds what it is built from, and its build.
                    let mut holds: Vec<PlanHolder> = held
                        .iter()
                        .filter(|(rep, _)| d.from.contains(rep))
                        .map(|&(_, h)| h)
                        .collect();
                    let peak = work.peak + pages.most(d.arrays);
                    holds.push(PlanHolder::built(d.rep, peak, &work));
                    holds.push(PlanHolder::upper(PAGE_ROUNDING, copy_pages));
                    builds.push(Build {
                        rep: d.rep,
                        work,
                        holds,
                    });
                }
                held.push((d.rep, PlanHolder::built(d.rep, work.held, &work)));
            }
        }
        // A kernel that reads a representation in place of the lists reads it as a graph
        // of its own; else it reads the in-lists beside the lists when they are supplied.
        let mut cost = match &lists {
            Some(both) => Self::lists(call, needs, &On { graph: both, ..*on }, None),
            None => Self::lists(call, needs, on, beside.then_some(in_counts)),
        };
        // A column built in the kernel's phase holds its buffers beside the readers'.
        for (work, arrays) in columns {
            cost.buffers += work.peak;
            cost.per_reader = 0;
            cost.pages += pages.most(arrays);
        }
        Self {
            held,
            builds,
            data,
            pages: cost.pages + copy_pages,
            copy_pages,
            ..cost
        }
    }

    /// The cost of `call` on the out-lists of the graph of `on`, and on the in-lists
    /// `inn` when it reads them.
    fn lists(call: &Call, needs: &Needs, on: &On<'_>, inn: Option<InLists>) -> Self {
        let On {
            graph,
            threads,
            tier,
            pages,
            counted,
        } = *on;
        let n = u64::from(graph.nodes);
        let counts = Counts {
            nodes: graph.nodes,
            entries: graph.entries,
            max_degree: graph.max_degree,
            directed: graph.directed,
            in_lists: inn.is_some(),
            repeats: graph.repeats && needs.reads(Representation::Events),
            workers: threads.get() as u64,
        };
        let work = call.work(&counts);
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
        let access = work.access();
        let pieces = if access == Access::Mixed { runs } else { 0 };
        let workers = (threads.get() as u64).min(tasks.max(pieces).max(1));
        // A plan of the out-lists and one of the in-lists each keep their readers.
        let reader = match tier {
            Tier::Compressed => {
                reader_bytes(graph, graph.max_degree)
                    + inn.map_or(0, |i| reader_bytes(graph, i.max_degree))
            }
            Tier::Raw => 0,
        };
        // Each driver call holds one partial value per reduction block; the planner counts
        // 8 bytes per block, a count or a float sum. SCC's accumulator is 16 bytes, so its
        // partial values are counted at half their size.
        // `PageRank` keeps its exact sums per worker (`Plan::scan_keep`). Each plan, of the
        // out-lists and of the in-lists, holds the start of each block (4 bytes) and the end.
        let plans = 1 + u64::from(inn.is_some());
        let mut partials =
            u64::from(blocks(graph.nodes)) * 8 + plans * (u64::from(blocks(graph.nodes)) + 1) * 4;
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
            let run = 2 * result + size_of::<Range<usize>>() + 4 + 8;
            let group = result + 3 * size_of::<usize>();
            partials += runs * run as u64 + groups * group as u64;
        }
        let output = call.result(Shape {
            directed: graph.directed,
            in_lists: inn.is_some(),
        });
        // A holder the run has counted at its checkpoint holds exactly that; before, its
        // kernel has the checkpoint ahead. A count is no less than the holder's least:
        // the bytes a run holds until its checkpoint (`Plan::counting_bytes`) are then a
        // lower bound of the plan of whatever it counts, so a refusal before any work
        // never refuses a run that would have fitted.
        let count = |name| counted?.iter().find(|(n, _)| *n == name).map(|(_, b)| *b);
        let ahead = call.entry().checkpoint.is_some() && counted.is_none();
        let mut kernel: Vec<PlanHolder> = work
            .holders
            .iter()
            .map(|h| {
                count(h.name).map_or_else(
                    || PlanHolder::of(h, &counts, ahead),
                    |b| PlanHolder::exact(h.name, b.max(h.least(&counts))),
                )
            })
            .collect();
        kernel.push(PlanHolder::upper("partial values", partials));
        Self {
            phase: call.name(),
            access,
            nodes: n,
            kernel,
            buffers: work.readers * workers * reader,
            readers: work.readers * workers,
            per_reader: reader,
            held: Vec::new(),
            // A kept column, and the validity of a nullable one, is read into an array.
            output: output.bytes(graph.nodes) + pages.most(2 * output.columns.len() as u64),
            pages: pages.most(work.blocks(&counts, pages.from)),
            copy_pages: 0,
            data: graph.data_bytes,
            passes: work.times(),
            unknown: work
                .holders
                .iter()
                .find(|h| h.most.is_none() && count(h.name).is_none())
                .map(|h| (h.name, h.purposes)),
            scratch: work
                .holders
                .iter()
                .filter(|h| count(h.name).is_none())
                .map(|h| h.scratch(&counts))
                .fold(0, u64::saturating_add),
            builds: Vec::new(),
            step: work.step,
        }
    }

    /// What the plan counts for the kernel's holders ([`PlanHolder::planned`]).
    pub(super) fn kernel_bytes(&self) -> u64 {
        self.kernel.iter().map(PlanHolder::planned).sum()
    }

    /// What the elastic holders take beyond their least when the budget has room.
    pub(super) fn more(&self) -> u64 {
        self.kernel
            .iter()
            .filter(|h| h.elastic)
            .map(|h| h.most.map_or(0, |most| most - h.least))
            .sum()
    }

    /// The state: the kernel's and the representations it holds, with the pages their
    /// arrays are rounded to.
    pub(super) fn state(&self) -> u64 {
        self.kernel_bytes() + self.held_bytes() + self.pages
    }

    /// What the plan counts for the representations the kernel's phase holds.
    pub(super) fn held_bytes(&self) -> u64 {
        self.held.iter().map(|(_, h)| h.planned()).sum()
    }

    /// What the kernel's phase holds in the ledger: the kernel's holders, the readers'
    /// buffers, the representations it reads, and the pages their arrays are rounded to.
    pub(super) fn holders(&self) -> Vec<PlanHolder> {
        let mut phase = self.kernel.clone();
        phase.push(
            PlanHolder::upper("read buffers", self.buffers)
                .times(self.buffers / self.per_reader.max(1), self.per_reader),
        );
        phase.extend(self.held.iter().map(|&(_, h)| h));
        phase.push(PlanHolder::upper(PAGE_ROUNDING, self.pages));
        phase
    }
}

/// The holder of the pages that a stage's arrays are rounded to.
pub(super) const PAGE_ROUNDING: &str = "page rounding";

/// `cost` with the readers of a stream (`Compressed::streamed`, the streamed regime) in place
/// of decode readers, and their window: half of what `budget` leaves beside the open
/// file, the state and the readers' smallest size, shared among them; or the window
/// `reads` of a run under way, whose readers keep it.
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
    // What the readers hold besides their windows comes first.
    let fixed = cost.readers.saturating_mul(each(0));
    let left = budget
        .saturating_sub(graph.held.saturating_add(cost.state()))
        .saturating_sub(fixed);
    let readers = usize::try_from(cost.readers).unwrap_or(usize::MAX);
    let window = reads.unwrap_or_else(|| Compressed::window_for(left, readers));
    cost.per_reader = each(window);
    cost.buffers = cost.readers.saturating_mul(cost.per_reader);
    (cost, window)
}

/// The most one decode reader of the framework holds (`compressed.rs`, `DecodeReader`) on
/// lists of `graph` whose longest has `max_degree` entries: its usual batch and, while
/// it grows for a long list, the new buffer beside the old, each with the ends of up to
/// a block's lists.
fn reader_bytes(graph: &GraphFacts, max_degree: u32) -> u64 {
    // A batch holds no more entries than the graph has. Its entries are counted here, as
    // `Batch::bytes_for` counts them, so that a batch a 32-bit target cannot address
    // has a size too.
    let usual = widen(Settings::default().batch_entries).min(graph.entries) + widen(SLACK);
    let longest = usual.max(u64::from(max_degree).min(graph.entries) + widen(SLACK));
    let lists = (block_nodes(graph.nodes) as usize).max(FRONTIER_GRAIN);
    2 * widen(Batch::bytes_for(0, lists)) + (usual + longest) * widen(size_of::<u32>())
}

/// Whether the state a call that `needs` what it says holds on `graph` is in one
/// segment: one value per node, and one weight per entry when it reads them. Only
/// wasm32 limits it (ADR 0002).
pub(super) fn one_segment(graph: &GraphFacts, needs: &Needs) -> bool {
    let weighted = needs.reads(Representation::Events) || needs.reads(Representation::Property);
    8 * (u64::from(graph.nodes) + 1) <= MAX_SEGMENT_BYTES
        && (!weighted || graph.entries.saturating_mul(8) <= MAX_SEGMENT_BYTES)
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

/// The advice for a phase in `regime` (ADR 0029): a graph that fits is warmed; a phase
/// of random access only (`random`) whose working set exceeds what the budget leaves
/// (`room`) gets `MADV_RANDOM`; a stream's phase is shown as read in order, the advice its
/// source gives itself before scans; a phase that scans, alone or between frontiers, keeps
/// the kernel's read-ahead; a stream reads in order. Every kernel of this crate scans,
/// so only the first, the second and the last case occur for them.
pub fn advice(random: bool, regime: Regime, working_set: u64, room: u64) -> AccessHint {
    match regime {
        Regime::InMemory => AccessHint::WillNeed,
        // The stream advises its own reads, by phase (`Compressed::streamed`).
        Regime::Streamed => AccessHint::Sequential,
        _ if random && working_set > room => AccessHint::Random,
        _ => AccessHint::Normal,
    }
}
