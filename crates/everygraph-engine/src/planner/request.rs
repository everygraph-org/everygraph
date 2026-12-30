// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a plan is made from: what was asked, and what the graph file and the machine say.

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{
    AccessHint, Budget, FileBytes, NoDirect, NodeId, PROCESS_RESERVE, ReadMode, ReadModes,
    Rounding, Storage, SystemMemory, widen,
};
use everygraph_format::adjacency::{AdjacencyIndex, DegreeProfile, InLists, union_growth};
use everygraph_kernels::operation::{Call, Holds, Regime, Representation, Shape};

#[cfg(doc)]
use super::{Plan, Stage};
use crate::hints::Hints;
use crate::represent::in_lists_bound;
use crate::weights::{PairColumns, Weighs};

/// Where a setting came from (`origin` of `docs/ux-contract.md` § 3.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The call's argument, or the command's option.
    Argument,
    /// The value given when the graph was opened.
    Graph,
    /// `EVERYGRAPH_MEMORY` or `EVERYGRAPH_THREADS`.
    Environment,
    /// The built-in default.
    Default,
}

/// Where the kernels read lists from (ADR 0004).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// The compressed adjacency of the graph file.
    Compressed,
    /// A raw copy decoded into the budget, kept by the session.
    Raw,
}

/// What the machine has (P-2), as `everygraph_io` probes it.
#[derive(Clone, Copy, Debug)]
pub struct Machine {
    /// Physical cores.
    pub cores: NonZeroUsize,
    /// Hardware threads.
    pub hardware_threads: NonZeroUsize,
    /// Memory, if it could be read.
    pub memory: Option<SystemMemory>,
    /// The storage of the graph file, if it could be read.
    pub storage: Option<Storage>,
    /// How the page backend of the run's budget rounds a block (`Pages::rounding`): the
    /// plan adds the most it can add to the arrays it counts.
    pub pages: Rounding,
}

/// What the graph file says about the graph, without a pass over its edges: its
/// indexes and the statistics of its adjacencies (`docs/spec/eg-adjacency.md` § 3.3).
#[derive(Clone, Debug)]
pub struct GraphFacts {
    /// The file, as it was named; `None` for a graph in memory.
    pub path: Option<String>,
    /// Bytes of the file.
    pub bytes: u64,
    /// Nodes.
    pub nodes: u32,
    /// Stored edges: every event counts.
    pub edges: u64,
    /// Entries of the adjacency the kernels read.
    pub entries: u64,
    /// Bytes of its compressed data part.
    pub data_bytes: u64,
    /// The longest list.
    pub max_degree: u32,
    /// Whether the graph is directed.
    pub directed: bool,
    /// Whether some pair repeats: the entries have events.
    pub repeats: bool,
    /// Whether the file serves this operation's result: `run::kept`, the lookup that
    /// `run::execute` serves it by.
    pub kept: bool,
    /// Bytes the open graph file holds of the same budget for the whole run: its
    /// adjacency indexes and their statistics, which `everygraph_ingest::graph::Graph`
    /// and its `Stats` keep reserved, the values of its blocks (`Container::within`), and the
    /// nodes that the call was given (`Args::nodes_bytes`). `of` and `with_in` set those of the
    /// adjacencies they read.
    pub held: u64,
    /// The most the budget held while the file was opened: `Graph::open` holds the indexes, and
    /// counts the lists that a file without statistics does not. A smallest budget below it
    /// cannot open the graph. 0 when the caller does not count the opening.
    pub opened: u64,
    /// The in-adjacency of a directed graph, when the file holds one.
    pub inn: Option<InLists>,
    /// The size of the in-lists, which building them makes when the file does not hold them:
    /// as the out-adjacency's statistics count it, else at most ([`in_lists_bound`]).
    pub in_size: InLists,
    /// Of a query that reads the lists of the nodes it is given alone, what the index says of
    /// those ([`with_asked`](Self::with_asked)); `None` counts it as if it read them all.
    pub asked: Option<AskedLists>,
    /// What the lists can grow by when each is joined with one in the other direction
    /// ([`union_growth`]).
    pub union_growth: u64,
    /// What the file's kept results say of the graph ([`Hints::of`]); unknown when the
    /// caller does not read them.
    pub hints: Hints,
    /// Whether its edges have times.
    pub times: bool,
    /// Whether the graph was never written: the process holds its bytes, which have page
    /// tables and no index of the page cache, and no stream reads them. `of` says a
    /// file, the side that counts more: the caller of a graph in memory says so.
    pub in_memory: bool,
    /// Whether the file cannot be written: no result is kept in it.
    pub read_only: bool,
    /// Bytes of the file's table of contents, which the commit of a result writes again;
    /// 0 when the caller does not count it.
    pub table_bytes: u64,
    /// What the data part of the file offers a stream; `None` where the caller offers
    /// none, and for a graph in memory.
    pub stored: Option<Stored>,
}

/// The lists of the nodes that a query is given, in the out-adjacency and in the in-adjacency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AskedLists {
    /// Their entries, a node given twice counted twice.
    pub entries: [u64; 2],
    /// The entries of the longest.
    pub longest: [u32; 2],
}

/// What the data part of a graph file offers a stream ([`ReadModes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stored {
    /// Bytes of it the page cache holds, where the platform says.
    pub cached: Option<u64>,
    /// Whether a stream can read it direct, or why not.
    pub direct: Result<(), NoDirect>,
}

impl Stored {
    /// What `part` offers now.
    #[must_use]
    pub fn of(part: &dyn ReadModes) -> Self {
        Self {
            cached: part.cached_bytes(),
            direct: part.direct(),
        }
    }
}

/// What a plan reads of the index of an adjacency.
#[derive(Clone, Copy, Debug)]
pub struct IndexFacts {
    /// Bytes of the lists.
    pub data_bytes: u64,
    /// Whether the entries have events.
    pub events: bool,
    /// Bytes that the index holds.
    pub held: u64,
}

impl From<&AdjacencyIndex> for IndexFacts {
    fn from(index: &AdjacencyIndex) -> Self {
        Self {
            data_bytes: index.data_bytes(),
            events: index.has_events(),
            held: index.heap_bytes(),
        }
    }
}

impl IndexFacts {
    /// Bytes the open file holds for the index and the statistics of its adjacency.
    fn held_with(self, degrees: &DegreeProfile) -> u64 {
        self.held + widen(degrees.heap_bytes())
    }
}

impl GraphFacts {
    /// The facts of the out-adjacency of a graph file of `bytes` bytes at `path` with
    /// `edges` edges: its index, and the degree counts of its statistics, which a file
    /// without them counts from the index (`everygraph_ingest::graph::Graph::stats`).
    #[must_use]
    pub fn of(
        index: impl Into<IndexFacts>,
        degrees: &DegreeProfile,
        path: Option<String>,
        bytes: u64,
        edges: u64,
    ) -> Self {
        let index = index.into();
        Self {
            path,
            bytes,
            nodes: degrees.nodes(),
            edges,
            entries: degrees.entries(),
            data_bytes: index.data_bytes,
            max_degree: degrees.max_degree(),
            directed: false,
            repeats: index.events,
            kept: false,
            held: index.held_with(degrees),
            opened: 0,
            inn: None,
            in_size: in_lists_bound(degrees.nodes(), degrees.entries()),
            asked: None,
            union_growth: union_growth(degrees),
            hints: Hints::default(),
            times: false,
            in_memory: false,
            read_only: false,
            table_bytes: 0,
            stored: None,
        }
    }

    /// The same graph, with `pairs`, the columns of its file, which the open file holds too.
    #[must_use]
    pub fn with_pairs(mut self, pairs: &PairColumns) -> Self {
        self.held = self.held.saturating_add(pairs.held());
        self.hints.pairs = Arc::clone(pairs.columns());
        self.times = pairs.names().time.is_some();
        self
    }

    /// The same graph, its in-lists as large as its statistics `counted` them, when the file
    /// has them.
    #[must_use]
    pub fn with_in_size(self, counted: Option<InLists>) -> Self {
        Self {
            in_size: counted.unwrap_or(self.in_size),
            ..self
        }
    }

    /// The same graph, with `index` as its in-adjacency, of the degree counts
    /// `degrees`, which the open file holds too.
    #[must_use]
    pub fn with_in(self, index: impl Into<IndexFacts>, degrees: &DegreeProfile) -> Self {
        let index = index.into();
        Self {
            inn: Some(InLists {
                data_bytes: index.data_bytes,
                max_degree: degrees.max_degree(),
            }),
            union_growth: self.union_growth.min(union_growth(degrees)),
            held: self.held.saturating_add(index.held_with(degrees)),
            ..self
        }
    }

    /// The same graph, for a plan of `call`, whose lists in `out`, and in `inn` when the file
    /// holds the in-lists, their indexes tell. A node that the graph does not have has none.
    #[must_use]
    pub fn with_asked(
        self,
        call: &Call,
        out: &AdjacencyIndex,
        inn: Option<&AdjacencyIndex>,
    ) -> Self {
        let given = call.needs(self.directed).is_ok_and(|n| n.reads_given());
        let mut asked = AskedLists::default();
        for v in call.args().given().filter(|&v| given && v < self.nodes) {
            let v = NodeId::new(v);
            let inn = match inn {
                Some(inn) => inn.degree(v),
                None if self.directed => self.in_size.max_degree,
                None => 0,
            };
            for (at, degree) in [out.degree(v), inn].into_iter().enumerate() {
                asked.entries[at] = asked.entries[at].saturating_add(degree.into());
                asked.longest[at] = asked.longest[at].max(degree);
            }
        }
        Self {
            asked: given.then_some(asked),
            ..self
        }
    }

    /// The shape of this graph, by which the result of a call on it is declared: the one place
    /// that says it.
    #[must_use]
    pub fn shape(&self) -> Shape {
        Shape {
            directed: self.directed,
            in_lists: self.has_in(),
            repeats: Weighs::edges(self) != Weighs::One,
            weight: self.hints.pairs.iter().any(|c| c.declared),
            time: self.times,
        }
    }

    /// Whether the kernels can read the in-lists of this graph.
    pub(super) fn has_in(&self) -> bool {
        self.directed && self.inn.is_some()
    }
}

/// What a call does with the result that the graph's file keeps for it. It is in no key: it
/// changes no value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    /// It is served the result that the file has, and keeps there the one it computes.
    #[default]
    Keep,
    /// It computes its result, and neither reads nor writes one in the file.
    Apart,
    /// It computes its result, and keeps it in place of the one that the file has.
    Again,
}

/// Choices made by the caller instead of the planner: every choice can be forced. A
/// forced choice that does not fit is refused like any other.
#[derive(Clone, Copy, Debug, Default)]
pub struct Force {
    /// The regime.
    pub regime: Option<Regime>,
    /// The decode tier.
    pub tier: Option<Tier>,
    /// The access advice of every phase.
    pub advice: Option<AccessHint>,
    /// Exactly these threads, where `threads` is the most the planner may use.
    pub threads: Option<NonZeroUsize>,
    /// The read mode of a streamed plan; a stream that cannot read direct reads
    /// buffered, and the plan says why.
    pub read_mode: Option<ReadMode>,
}

/// What was asked, besides the operation.
#[derive(Clone, Debug, Default)]
pub struct Request {
    /// The memory budget and where it came from; `None`: the default (P-11,
    /// `SystemMemory::default_budget`), or where the platform reports no memory figure,
    /// the smallest budget that fits the plan on the threads it chooses.
    pub memory: Option<(u64, Origin)>,
    /// The most threads and where that came from; `None`: the physical cores.
    pub threads: Option<(NonZeroUsize, Origin)>,
    /// The representations the session holds.
    pub held: Vec<Held>,
    /// What the earlier runs of the session left held of the graph file through the
    /// system (`run::Session`): every plan counts at least this in its reserve.
    pub left: FileBytes,
    /// Bytes the process's ledger holds for other graphs and calls: the page cache
    /// cannot use them (ADR 0031, step 2).
    pub elsewhere: u64,
    /// The most the process's ledger can give the call, with what it holds already for
    /// the call's graph and session and the process's part of the reserve, which the
    /// plan counts: the budget is at most this. `None`: the call has the ledger alone.
    pub room: Option<u64>,
    /// What the run counted at its checkpoint ([`Plan::counted`]): the plan has a count
    /// left only for what this leaves open. `None` before the run.
    pub counted: Option<RunCounts>,
    /// Bytes the caller takes in the same ledger once the run is done, beside the
    /// result: the rows a command prints. The plan counts them in a stage after the run
    /// ([`Stage::name`] `result`), where the run's working memory is free.
    pub after: u64,
    /// Bytes that the call writes once the run is done to the disk of the graph's file:
    /// an output there, which the caller has checked against its free bytes. They go
    /// first: the result is kept in what they leave.
    pub output: u64,
    /// What it does with the result that the file keeps.
    pub keep: Keep,
    /// Choices forced by the caller.
    pub force: Force,
}

/// Raises the limit of `root`, the process's ledger, to the budget that a call `asked` for, where
/// that is more and its caller gave it: a default is what the process has.
pub fn raise_to_given(root: &Budget, asked: Option<(u64, Origin)>) {
    if let Some((asked, _)) = asked.filter(|&(_, from)| from != Origin::Default) {
        root.raise_to(asked);
    }
}

impl Request {
    /// The same request, of a call inside the process's ledger `root`, which holds
    /// `own` bytes already for the call's graph and its session: the call plans against
    /// what the ledger has left (ADR 0031, "The guarantee of memory"). A budget given above
    /// the ledger's limit counts as the limit: [`raise_to_given`] raises it when the call is
    /// admitted.
    #[must_use]
    pub fn within(self, root: &Budget, own: u64) -> Self {
        // The root holds the process's part of the reserve once; every plan counts it.
        let elsewhere = root
            .used()
            .saturating_sub(own.saturating_add(PROCESS_RESERVE));
        let given = self.memory.filter(|&(_, from)| from != Origin::Default);
        let limit = given.map_or(root.limit(), |(asked, _)| asked.max(root.limit()));
        Self {
            elsewhere,
            room: Some(limit.saturating_sub(elsewhere)),
            ..self
        }
    }
}

/// What a run counted at its checkpoint, and how it reads ([`Plan::counted`]).
#[derive(Clone, Debug)]
pub struct RunCounts {
    /// What each holder named here holds from here on: the plan takes the least of each as
    /// no less than the holder's own.
    pub(super) holders: Vec<(&'static str, Holds)>,
    /// For the plan of the run as it runs, the read window of its stream, which its readers
    /// keep: 0 when it does not stream. `None` for the plan of a run that begins again.
    pub(super) window: Option<usize>,
    /// Whether the run builds what its entry declares of its own for the call alone.
    pub(super) own_alone: bool,
    /// The threads that the call was forced to: the plan of a run as it runs is forced to
    /// those of the run.
    pub(super) forced: Option<NonZeroUsize>,
}

/// A representation that a session holds, and so counts in every plan
/// (`run::Session`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// Which.
    pub rep: Representation,
    /// Bytes it holds of the budget.
    pub bytes: u64,
    /// Whether it is of this graph; another graph's is dropped first.
    pub usable: bool,
}
