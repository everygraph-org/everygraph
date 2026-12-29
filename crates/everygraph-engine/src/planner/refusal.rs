// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A plan that cannot run, as data: why, and the ways forward (`docs/ux-contract.md` § 6.1).

use std::num::NonZeroUsize;

use everygraph_kernels::operation::{Counting, Literal, Representation, Unsupported, Value};

use super::Request;
use crate::weights::BadWeights;

/// A way forward of a refusal (ux-contract M-5, P-14, P-15), as data: what it changes,
/// what it gives and what it needs. `everygraph-host` words it on each surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    /// What it changes.
    pub change: Change,
    /// What it gives.
    pub note: WayNote,
    /// What the run may still need beyond it, said after the note.
    pub then: StillNeeds,
    /// What it needs, when it is a budget.
    pub needs_bytes: Option<u64>,
}

impl Way {
    /// A budget of `bytes`, which gives `note`.
    pub(super) fn budget(bytes: u64, note: WayNote) -> Self {
        Self {
            change: Change::Budget {
                memory: Some(bytes),
                threads: None,
            },
            note,
            then: StillNeeds::Nothing,
            needs_bytes: Some(bytes),
        }
    }

    /// The same, with `then` after its note.
    pub(super) fn then(self, then: StillNeeds) -> Self {
        Self { then, ..self }
    }

    /// A machine with at least `bytes` of memory, which gives `note`.
    pub(super) fn machine(bytes: u64, note: WayNote) -> Self {
        Self {
            change: Change::Machine(bytes),
            note,
            then: StillNeeds::Nothing,
            needs_bytes: Some(bytes),
        }
    }
}

/// What a way forward changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The budget, the threads, or both.
    Budget {
        /// The budget in bytes.
        memory: Option<u64>,
        /// The threads.
        threads: Option<NonZeroUsize>,
    },
    /// A machine with at least this many bytes of memory.
    Machine(u64),
    /// The default budget: no budget given.
    Default,
    /// The scratch on a disk, not on a file system held in memory (P-18).
    ScratchOnDisk,
    /// Nothing: the same call when another one has ended.
    Later,
    /// The lighter value of this parameter, which its entry declares.
    Lighter(&'static str, Literal),
    /// The call with these parameters.
    Parameters(Vec<(&'static str, Value)>),
}

impl Change {
    /// The bytes of the budget that it gives.
    fn budget(&self) -> Option<u64> {
        match self {
            Self::Budget { memory, .. } => *memory,
            _ => None,
        }
    }
}

/// What a way forward gives (P-14, P-15, P-16, P-22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayNote {
    /// Nothing to say.
    None,
    /// The memory free now.
    Free,
    /// The default budget, this many bytes now.
    Default(u64),
    /// The least the run needs, on this many threads when it says.
    Least(Option<usize>),
    /// The least the run needs on all its threads, this many.
    LeastForAll(usize),
    /// The smallest budget that works, for this graph when the run `counted` it, on this
    /// many threads when it says.
    Smallest {
        /// Whether the run counted what it needs at a checkpoint.
        counted: bool,
        /// The threads.
        threads: Option<usize>,
    },
    /// The budget opens the graph for a run that is planned once it is open.
    Opens(RunNeeds),
    /// The smallest budget that holds the nodes that a call is given, which is planned then.
    HoldsNodes,
    /// The least that opening the input of a read needs, by what it has read of it: the rest may
    /// need more, and the read is planned then.
    AtLeastToOpen,
    /// Enough whatever is still to be counted: `None` before the run counts anything, else
    /// what is left to count, in the words of its entry (`the second`).
    Enough(Option<&'static str>),
    /// The least that gets the run to its next count, where it may be refused again: as
    /// [`Enough`](Self::Enough). For a call that is not deterministic, what one run needed.
    AtLeast(Option<&'static str>),
    /// The budget for all the threads the run takes, this many.
    ForAll(usize),
    /// What the entry says the change gives.
    Gives(&'static str),
}

/// What a run needs, beside a budget that opens its graph, as the file tells it before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunNeeds {
    /// More, it may be.
    More,
    /// About this.
    This,
    /// About this or less: it counts what it needs.
    Less,
}

/// What a run may still need beyond a way forward, or count after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StillNeeds {
    /// Nothing.
    Nothing,
    /// Its holders of no bound need more, by the graph: the first one, when it is named.
    Unbounded(Option<&'static str>),
    /// A build's per-node state needs more, by the input.
    PerNode,
    /// A build counts its in-adjacency once its out-adjacency is written.
    InAdjacency,
    /// A build knows the size of its largest lists only after its identifiers.
    LargestLists,
}

/// A plan that cannot run, or a budget that cannot be asked for, as data: the error
/// document of ux-contract § 6.1 without its words ([`Refusal::to_json`]), which
/// `everygraph-host` writes.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    /// `InsufficientBudget`; `UsageError` for a budget above the machine (P-16);
    /// `InvalidInput` for a column with values that a weight may not have; `Unsupported`
    /// for an operation this graph or version cannot run.
    pub error: &'static str,
    /// The operation.
    pub operation: &'static str,
    /// Why.
    pub cause: Cause,
    /// The column of the edges that it is about, when its call names one that it cannot
    /// weigh a pair by.
    pub column: Option<String>,
    /// When the graph does not hold that column, the names of those that it has and the
    /// call can read, the nearest first.
    pub columns: Vec<String>,
    /// For `InsufficientBudget`: what does not fit.
    pub shortfall: Option<Shortfall>,
    /// The machine's memory in all, if known.
    pub machine_memory_bytes: Option<u64>,
    /// What would work (P-15).
    pub ways_forward: Vec<Way>,
    /// When it was decided (P-22).
    pub when: RefusedAt,
    /// The document's `cause`, as JSON: what a log of the refusal records.
    pub why: String,
}

impl Refusal {
    /// The same refusal, of work that may need more than was counted: a budget that it names as the
    /// smallest is the least that the work needs.
    #[must_use]
    pub fn at_least(mut self) -> Self {
        for way in &mut self.ways_forward {
            if let WayNote::Smallest { .. } = way.note {
                way.note = WayNote::AtLeast(None);
            }
        }
        self
    }

    /// The same refusal for a call that `request` bounds by what the other graphs and calls of
    /// the process leave: it can wait for one to end, or take a budget that has room for them
    /// too, since a budget goes above that of the process
    /// ([`Plan::admit`](super::Plan::admit)). One whose own budget is less is as it was.
    pub(super) fn beside(mut self, request: &Request) -> Self {
        let elsewhere = request.elsewhere;
        let Some(shortfall) = &mut self.shortfall else {
            return self;
        };
        if elsewhere == 0 || request.room != Some(shortfall.budget_bytes) {
            return self;
        }
        shortfall.elsewhere_bytes = Some(elsewhere);
        if shortfall.beyond_machine {
            return self;
        }
        let more = |bytes: &mut Option<u64>| {
            *bytes = bytes.map(|bytes| bytes.saturating_add(elsewhere));
        };
        more(&mut shortfall.smallest_budget_bytes);
        let machine = self.machine_memory_bytes;
        self.ways_forward.retain_mut(|way| {
            if let Change::Budget { memory, .. } = &mut way.change {
                more(memory);
                more(&mut way.needs_bytes);
            }
            let budget = way.change.budget();
            budget.is_none_or(|bytes| machine.is_none_or(|machine| bytes <= machine))
        });
        let later = Way {
            change: Change::Later,
            note: WayNote::None,
            then: StillNeeds::Nothing,
            needs_bytes: None,
        };
        self.ways_forward.insert(0, later);
        self
    }
}

/// Why a plan cannot run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cause {
    /// It does not fit its budget: its [`Shortfall`] says by how much.
    Budget,
    /// The budget asked for is more than the machine has in all (P-16).
    AboveMachine {
        /// The budget asked for.
        asked: u64,
        /// The memory free now.
        free: u64,
        /// The default budget now.
        default: u64,
    },
    /// The operation cannot run on this graph, or in this version.
    Cannot(CannotRun),
    /// The plan serves a kept result that the file does not hold: it was made for
    /// another file, or `run::kept` did not find it.
    NotKept,
}

/// Why an operation cannot run (`Unsupported` of ux-contract § 6.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CannotRun {
    /// Its entry says why, and the way forward (`Call::needs`).
    Declared(Unsupported),
    /// Its state of one value per node or per entry is above 1 GiB, which this target
    /// cuts into segments that the kernels do not read (wasm32, ADR 0002).
    Segmented,
    /// It holds state of no memory bound, which a stable operation may not do: a defect
    /// of its entry.
    NoBound,
    /// It weighs a pair by a column that the graph file does not hold per pair, or whose
    /// values are not numbers that this version reads.
    NoProperty,
    /// It weighs a pair by a column with values that a weight may not have.
    BadWeights(BadWeights),
    /// A forced raw copy needs its offsets in one segment and every list within one
    /// part (`Raw::decode`).
    NoRawCopy,
    /// A forced raw copy holds the out-lists only, and it reads the in-lists too.
    NoRawIn,
    /// A forced raw copy is decoded into memory, so it cannot be streamed.
    RawStreamed,
    /// A forced streamed regime reads the out-lists only, and it reads the in-lists too.
    NoStreamIn,
    /// A forced regime is not one it runs in.
    NoRegime,
    /// It needs the in-adjacency, which the file does not hold, and building it needs its
    /// offsets and entries each in one segment.
    NoTranspose,
    /// It weighs the pairs along the in-adjacency, which the file does not hold; in-lists
    /// built from the out-lists have no events and no columns.
    NoBuiltWeights,
    /// It needs the in-adjacency, which the lanes given to `run::run` lack.
    LacksInLists,
    /// It reads the undirected projection, which `run::execute` merges and `run::run`
    /// does not.
    LacksProjection,
    /// It reads an edge property, which the lanes given to `run::run` lack.
    LacksProperty,
}

impl CannotRun {
    /// Its name in a document (`cause.cannot`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Declared(_) => "declared",
            Self::Segmented => "segmented",
            Self::NoBound => "no_bound",
            Self::NoProperty => "no_property",
            Self::BadWeights(BadWeights::Negative) => "negative_weights",
            Self::BadWeights(BadWeights::NaN) => "nan_weights",
            Self::BadWeights(BadWeights::Infinite) => "infinite_weights",
            Self::BadWeights(BadWeights::TooLarge) => "weights_too_large",
            Self::BadWeights(BadWeights::TooSmall) => "weights_too_small",
            Self::BadWeights(BadWeights::TooFarApart) => "weights_too_far_apart",
            Self::NoRawCopy => "no_raw_copy",
            Self::NoRawIn => "no_raw_in",
            Self::RawStreamed => "raw_streamed",
            Self::NoStreamIn => "no_stream_in",
            Self::NoRegime => "no_regime",
            Self::NoTranspose => "no_transpose",
            Self::NoBuiltWeights => "no_built_weights",
            Self::LacksInLists => "lacks_in_lists",
            Self::LacksProjection => "lacks_projection",
            Self::LacksProperty => "lacks_property",
        }
    }
}

/// When a refusal is decided (`when` of `docs/ux-contract.md` § 6.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RefusedAt {
    /// Before any work.
    #[default]
    Before,
    /// At the checkpoint of the run, from what it counted. The graph file is unchanged.
    Checkpoint,
}

/// What a plan needs that the budget does not have (P-13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortfall {
    /// All the plan needs on its threads: the state, the readers' buffers, and what the
    /// open graph and the session hold. With a count ahead, what it holds until there.
    pub needs_bytes: u64,
    /// With a count ahead, the most that it can need once all is counted; for a call that is
    /// not deterministic, at any count, the most that any run of it can. `None` when
    /// `needs_bytes` is all.
    pub at_most_bytes: Option<u64>,
    /// The threads the call would take: before any work, what it needs is on them.
    pub threads: usize,
    /// What it needs, before any work; `None` at a checkpoint, where it is what the run
    /// counted.
    pub parts: Option<Breakdown>,
    /// At the opening of a graph and at a checkpoint, what the budgets it names are; `None` for
    /// the exact smallest of an operation or a command.
    pub(crate) named: Option<NamedBudget>,
    /// With a count ahead, what the kernel counts, in words.
    pub counting: Option<Counting>,
    /// Whether the edges stay on disk, whatever the budget.
    pub on_disk: bool,
    /// The budget.
    pub budget_bytes: u64,
    /// What the other graphs and calls of the process hold, where that leaves the call its
    /// budget (ADR 0031, "The guarantee of memory").
    pub elsewhere_bytes: Option<u64>,
    /// The memory free now, when the budget is the default and that leaves it nothing (P-11).
    pub free_bytes: Option<u64>,
    /// The exact smallest budget that fits, on one thread (P-14), also when the machine
    /// has less; `None` when no plan knows it: a count is ahead, what the call counts changes
    /// from run to run, or a holder has no bound. With what others hold, where they leave the
    /// call its budget.
    pub smallest_budget_bytes: Option<u64>,
    /// Whether this machine has less memory in all than the least the plan needs, so
    /// that no budget on it is enough.
    pub beyond_machine: bool,
    /// The nodes of the arithmetic.
    pub nodes: u64,
    /// The bytes each node needs, rounded down: `nodes × bytes_each` is most of the
    /// state.
    pub bytes_each: u64,
}

/// What a plan needs, in the terms of P-13.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Breakdown {
    /// Per-node state of this many bytes, which `nodes × bytes_each` of the shortfall
    /// says, with the representation the run holds, and the rest.
    PerNode {
        /// The state.
        bytes: u64,
        /// The representation it holds beside: the raw copy, the projection, the
        /// in-lists.
        with: Option<Representation>,
    },
    /// The largest holders of the largest stage, and the rest.
    Holders(Vec<Part>),
}

/// One holder that a refusal names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// What it holds.
    pub name: &'static str,
    /// The bytes the plan counts for it.
    pub bytes: u64,
    /// The count and the bytes of each, when its figure is one count times a size.
    pub each: Option<(u64, u64)>,
}

/// What the budgets of a refusal are, where it does not know all that the run needs, or the run
/// has counted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NamedBudget {
    /// The exact smallest that opens the graph for a run that is planned once it is open.
    Opening,
    /// The exact smallest that holds the nodes of a call beside the open graph.
    Nodes,
    /// The least that opening the input of a read needs, and its sample, by what was read of it.
    Input,
    /// The exact smallest that works: every stage of the build is counted.
    Exact,
    /// The least the out-adjacency needs, at the first cut of a build whose
    /// transposition makes a cut of its own once the out-adjacency is written.
    OutAdjacency,
    /// The least that goes on once the input's identifiers are collected: the build then
    /// completes, or is refused at the cut, which alone knows its largest lists.
    Identifiers,
    /// The least that goes on once an operation has counted first, and what is enough whatever
    /// it counts next.
    FirstCount,
    /// What this run of an operation needed, which another run of the same call may pass, for
    /// it is not deterministic; and what is enough for any.
    ThisRun,
}
