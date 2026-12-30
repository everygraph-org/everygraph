// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an operation costs.

use std::ops::Range as Span;

use crate::edge_map::{PART_ENTRIES, Reduce, Traversed as Done, WAVE};

/// The counts the counted work is a formula of: what the graph file's index says, and
/// the workers of the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Nodes.
    pub nodes: u32,
    /// Entries of the lists the kernel reads.
    pub entries: u64,
    /// The longest of those lists.
    pub max_degree: u32,
    /// Whether the graph is directed.
    pub directed: bool,
    /// Whether the run reads the in-lists of a directed graph.
    pub in_lists: bool,
    /// Whether the run reads a weight per entry of its lists: its call weighs a pair by
    /// its number of edges or by a column, and some pair may weigh other than 1.
    pub weighted: bool,
    /// Whether some pair has more than one edge, and the file says how many.
    pub repeats: bool,
    /// The threads that run the kernel.
    pub workers: u64,
}

impl Counts {
    /// Bytes of a `NodeSet`: a word per 64 nodes, then levels of marks, each a word per
    /// 64 words of the level below, up to a level of one word (`edge_map::node`).
    #[must_use]
    pub fn node_set(&self) -> u64 {
        let mut words = u64::from(self.nodes).div_ceil(64);
        let mut level = words.div_ceil(64);
        loop {
            words += level;
            if level <= 1 {
                break 8 * words;
            }
            level = level.div_ceil(64);
        }
    }

    /// What `EdgeMap::push_set` holds for the long lists of a round: their list, a node for
    /// each list of more than `PART_ENTRIES` entries; and for one wave, their copy (no
    /// more entries than the longest list, or `WAVE`), and a range and a result per part.
    #[must_use]
    pub fn long_lists(&self) -> u64 {
        let lists = (self.entries / (PART_ENTRIES as u64 + 1)).min(self.nodes.into());
        let entries = u64::from(self.max_degree).max(WAVE as u64);
        let parts = 2 * entries / PART_ENTRIES as u64 + 1;
        let part = size_of::<(usize, Span<usize>)>() + size_of::<Option<(u64, Done)>>();
        4 * lists + 4 * entries + parts * part as u64
    }
}

/// Bytes as a formula of [`Counts`]: per node, per entry of the lists read, per worker,
/// and besides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bytes {
    /// Per node.
    pub per_node: u64,
    /// Per entry of the lists read.
    pub per_entry: u64,
    /// Per worker.
    pub per_worker: u64,
    /// Besides.
    pub fixed: u64,
}

impl Bytes {
    /// None.
    pub const ZERO: Self = Self {
        per_node: 0,
        per_entry: 0,
        per_worker: 0,
        fixed: 0,
    };

    /// `bytes` per node.
    #[must_use]
    pub const fn nodes(bytes: u64) -> Self {
        Self {
            per_node: bytes,
            ..Self::ZERO
        }
    }

    /// `bytes` besides.
    #[must_use]
    pub const fn fixed(bytes: u64) -> Self {
        Self {
            fixed: bytes,
            ..Self::ZERO
        }
    }

    /// The same, and `bytes` per entry.
    #[must_use]
    pub const fn and_entries(self, bytes: u64) -> Self {
        Self {
            per_entry: bytes,
            ..self
        }
    }

    /// The same, and `bytes` per worker.
    #[must_use]
    pub const fn and_workers(self, bytes: u64) -> Self {
        Self {
            per_worker: bytes,
            ..self
        }
    }

    /// The same, and `bytes` besides.
    #[must_use]
    pub const fn and(self, bytes: u64) -> Self {
        Self {
            fixed: bytes,
            ..self
        }
    }

    /// Its value on a graph of `counts`.
    #[must_use]
    pub fn of(&self, counts: &Counts) -> u64 {
        self.per_node
            .saturating_mul(u64::from(counts.nodes))
            .saturating_add(self.per_entry.saturating_mul(counts.entries))
            .saturating_add(self.per_worker.saturating_mul(counts.workers))
            .saturating_add(self.fixed)
    }

    /// Its value on a graph of `counts` as one count times the bytes of each, when it has
    /// one term: per node, per entry or per worker, and nothing besides.
    #[must_use]
    pub fn term(&self, counts: &Counts) -> Option<(u64, u64)> {
        match (self.per_node, self.per_entry, self.per_worker, self.fixed) {
            (b, 0, 0, 0) if b > 0 => Some((u64::from(counts.nodes), b)),
            (0, b, 0, 0) if b > 0 => Some((counts.entries, b)),
            (0, 0, b, 0) if b > 0 => Some((counts.workers, b)),
            _ => None,
        }
    }

    /// The most blocks of `from` bytes or more that these bytes are held in, on a graph of
    /// `counts`: the blocks a page backend rounds (`everygraph_core::Rounding`). An array
    /// sized by the nodes or the entries holds at least a byte per node or entry, so
    /// there are at most `per_node + per_entry` of them; the rest holds at most one
    /// block per `from` bytes, and so do all the bytes.
    #[must_use]
    pub fn blocks(&self, counts: &Counts, from: u64) -> u64 {
        let from = from.max(1);
        let rest = self
            .per_worker
            .saturating_mul(counts.workers)
            .saturating_add(self.fixed);
        let sized = self
            .per_node
            .saturating_add(self.per_entry)
            .saturating_add(rest / from);
        (self.of(counts) / from).min(sized)
    }
}

/// One holder of an operation's state (ADR 0031, step 1): the bytes it needs at the
/// least, the bytes it can reach, and whether it works in less than those. An exact
/// holder needs all it reaches: its `least` is its `most`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    /// What it holds.
    pub name: &'static str,
    /// The bytes it needs at the least.
    pub least: Bytes,
    /// The bytes it can reach; `None` when no bound is known before the run. A stable
    /// entry has no such holder.
    pub most: Option<Bytes>,
    /// When it works in less than `most` (it spills or shrinks), the most it then writes
    /// to scratch; `None` when it can need all it reaches.
    pub elastic: Option<Bytes>,
    /// The purposes its reservations are made under. An exact holder's bytes are their
    /// peaks (`Budget::report`). The reservations of a holder without a bound are left
    /// out when the others are checked; one that names none leaves the run unchecked: its
    /// state is not counted yet.
    pub purposes: &'static [&'static str],
}

impl Holder {
    /// `bytes`, exactly, reserved under `purposes`.
    #[must_use]
    pub const fn exact(
        name: &'static str,
        bytes: Bytes,
        purposes: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            least: bytes,
            most: Some(bytes),
            elastic: None,
            purposes,
        }
    }

    /// At most `bytes`; at the least none, unless [`at_least`](Self::at_least) says
    /// more.
    #[must_use]
    pub const fn upper(name: &'static str, bytes: Bytes) -> Self {
        Self {
            name,
            least: Bytes::ZERO,
            most: Some(bytes),
            elastic: None,
            purposes: &[],
        }
    }

    /// The same, needing at least `bytes`.
    #[must_use]
    pub const fn at_least(self, bytes: Bytes) -> Self {
        Self {
            least: bytes,
            ..self
        }
    }

    /// At least `least`, at most `most` in memory, and when it has less, at most
    /// `scratch` on disk.
    #[must_use]
    pub const fn elastic(
        name: &'static str,
        least: Bytes,
        most: Bytes,
        scratch: Bytes,
        purposes: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            least,
            most: Some(most),
            elastic: Some(scratch),
            purposes,
        }
    }

    /// No bound, reserved under `purposes`.
    #[must_use]
    pub const fn unknown(name: &'static str, purposes: &'static [&'static str]) -> Self {
        Self {
            name,
            least: Bytes::ZERO,
            most: None,
            elastic: None,
            purposes,
        }
    }

    /// The bytes it needs at the least on a graph of these counts.
    #[must_use]
    pub fn least(&self, counts: &Counts) -> u64 {
        self.least.of(counts)
    }

    /// The bytes it can reach on a graph of these counts, never below its least; `None`
    /// without a bound.
    #[must_use]
    pub fn most(&self, counts: &Counts) -> Option<u64> {
        self.most.map(|m| m.of(counts).max(self.least(counts)))
    }

    /// The most blocks of `from` bytes or more it holds on a graph of these counts
    /// ([`Bytes::blocks`]).
    #[must_use]
    pub fn blocks(&self, counts: &Counts, from: u64) -> u64 {
        let least = self.least.blocks(counts, from);
        self.most
            .map_or(least, |m| m.blocks(counts, from).max(least))
    }

    /// The most it writes to scratch on a graph of these counts.
    #[must_use]
    pub fn scratch(&self, counts: &Counts) -> u64 {
        self.elastic.map_or(0, |s| s.of(counts))
    }
}

/// How a kernel reads its lists (ADR 0011).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    /// Whole passes in node order.
    Scan,
    /// The lists of nodes by name, one at a time, on one thread: a query.
    Named,
    /// Frontiers by random access, and scans.
    Mixed,
}

impl Access {
    /// How `passes` read: by frontiers when one does, by name when they do.
    #[must_use]
    pub fn of<'a>(passes: impl IntoIterator<Item = &'a Pass>) -> Self {
        let access = passes.into_iter().map(|p| p.access);
        access.max().unwrap_or(Self::Scan)
    }
}

/// How many times a pass reads the lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Times {
    /// Whole passes: the fewest and the most, a bound for a convergence kernel.
    Between(u64, u64),
    /// As the graph's structure sets, in words for `explain`: a search's levels read
    /// only their frontiers.
    Open(&'static str),
}

impl Times {
    /// Exactly `n` whole passes.
    #[must_use]
    pub const fn exactly(n: u64) -> Self {
        Self::Between(n, n)
    }

    /// All `passes`: their sum, or the first that the structure sets.
    #[must_use]
    pub fn of<'a>(passes: impl IntoIterator<Item = &'a Pass>) -> Self {
        let times = passes.into_iter().map(|p| p.times);
        times.fold(Self::exactly(0), Self::then)
    }

    /// These passes, then `more`: their sum, or the first that the structure sets.
    #[must_use]
    pub fn then(self, more: Self) -> Self {
        match (self, more) {
            (Self::Between(low, high), Self::Between(a, b)) => {
                Self::Between(low.saturating_add(a), high.saturating_add(b))
            }
            (open @ Self::Open(_), _) | (_, open) => open,
        }
    }
}

/// Which of the lists that a kernel is given a pass of it reads. The lists of an undirected
/// graph, and those of a projection, are of both directions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lists {
    /// All of them, or as many: a bound.
    All,
    /// The out-lists of a directed graph.
    Out,
    /// Its in-lists.
    In,
}

/// One pass of a kernel over its lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
    /// What it computes.
    pub what: &'static str,
    /// How it reads.
    pub access: Access,
    /// How often.
    pub times: Times,
    /// What it reads.
    pub lists: Lists,
}

impl Pass {
    /// `what`, by whole scans in node order, `times`.
    #[must_use]
    pub const fn scan(what: &'static str, times: Times) -> Self {
        Self {
            what,
            access: Access::Scan,
            times,
            lists: Lists::All,
        }
    }

    /// `what`, by frontiers and scans, `times`.
    #[must_use]
    pub const fn mixed(what: &'static str, times: Times) -> Self {
        Self {
            what,
            access: Access::Mixed,
            times,
            lists: Lists::All,
        }
    }

    /// `what`, by the lists of nodes by name.
    #[must_use]
    pub const fn named(what: &'static str) -> Self {
        Self {
            what,
            access: Access::Named,
            times: Times::Open("the nodes given set the lists it reads"),
            lists: Lists::All,
        }
    }

    /// The same pass, over `lists` alone.
    #[must_use]
    pub const fn over(self, lists: Lists) -> Self {
        Self { lists, ..self }
    }
}

/// The counted work of a call on a graph of given counts: its stages, in the order a run
/// goes through them. Its memory is that of its largest stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    /// At least one.
    pub stages: Vec<Stage>,
}

/// The bytes of a count or of a sum of floats ([`Stage::adds`]).
pub const SUM: u64 = size_of::<u64>() as u64;

/// A stage of a kernel's work: the holders it holds at once, and the passes it makes
/// meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    /// Its name in a plan (`^[a-z]{1,11}$`), which no other stage of the run has; `None`:
    /// the operation's.
    pub name: Option<&'static str>,
    /// What it does, as `explain` writes it: `compute ranks`.
    pub step: &'static str,
    /// The holders of its state. One that lives through several stages is a holder of
    /// each, under one name.
    pub holders: Vec<Holder>,
    /// The readers each worker holds on each list it reads.
    pub readers: u64,
    /// Its passes over the lists it reads, in order.
    pub passes: Vec<Pass>,
    /// The bytes of the largest value that its bodies add up (`edge_map::Reduce`): a scan
    /// holds one for each reduction block. A count or a sum has [`SUM`].
    pub adds: u64,
    /// What is left of the representations that the entry declares ([`Needs::own`]) when no
    /// session keeps them: `None`, all of them. A stage that says less reads no more of
    /// them, and no later stage does.
    ///
    /// [`Needs::own`]: super::Needs::own
    pub left_of_own: Option<Holder>,
}

impl Work {
    /// Work of one stage, named after its operation, which does `step`.
    #[must_use]
    pub fn one(step: &'static str, holders: Vec<Holder>, readers: u64, passes: Vec<Pass>) -> Self {
        Self {
            stages: vec![Stage {
                name: None,
                step,
                holders,
                readers,
                passes,
                adds: SUM,
                left_of_own: None,
            }],
        }
    }

    /// The same, whose bodies add up values of type `A` at the largest ([`Stage::adds`]).
    #[must_use]
    pub fn adding<A: Reduce>(mut self) -> Self {
        for stage in &mut self.stages {
            stage.adds = stage.adds.max(size_of::<A>() as u64);
        }
        self
    }

    /// The holders of its stages, in order.
    pub fn holders(&self) -> impl Iterator<Item = &Holder> {
        self.stages.iter().flat_map(|s| &s.holders)
    }

    /// The passes of its stages, in order.
    pub fn passes(&self) -> impl Iterator<Item = &Pass> {
        self.stages.iter().flat_map(|s| &s.passes)
    }

    /// How it reads: by frontiers when one pass does.
    #[must_use]
    pub fn access(&self) -> Access {
        Access::of(self.passes())
    }

    /// All its passes: their sum, or the first that the structure sets.
    #[must_use]
    pub fn times(&self) -> Times {
        Times::of(self.passes())
    }
}
