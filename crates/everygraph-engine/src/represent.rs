// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Derived representations (ADR 0032): what the engine builds from a graph file for a
//! call that needs it, as `LAGraph` builds the cached properties of a matrix. Each one is
//! a declaration ([`Derived`]): what it is built from, its counted work, how a kernel
//! reads it, whether a session keeps it, and its build. The planner and the session
//! iterate over the declarations: the planner supplies a representation from the graph
//! file, from what the session kept of an earlier call, or by a build of its own
//! ([`Supply`](crate::planner::Supply)); a session keeps what was built for later calls
//! while it fits (`run::Session`).
//!
//! The engine declares the forms of a graph's lists ([`DERIVED`]), which decide the lists
//! a kernel is given:
//!
//! - [`Representation::Raw`]: the raw copy of the out-lists, decoded into the budget (ADR 0004).
//! - [`Representation::InLists`]: the in-lists of a directed graph whose file does not hold them,
//!   transposed from its out-lists and encoded in memory as a graph file stores them.
//! - [`Representation::Projection`]: the undirected projection of a directed graph, merged from its
//!   out- and in-lists (`adjacency::merge`).
//! - [`Representation::Degrees`]: each node's degree in the projection, counted from both lists
//!   without building the projection (`adjacency::union_degrees`), a column of the call; it is
//!   not kept.
//!
//! An entry declares those that only its kernels understand
//! ([`operation::Derived`]), which come after them.
//!
//! The weights of [`Representation::Events`] and [`Representation::Property`] are read beside the
//! lists for each call (`crate::weights`), and are not declared here.

use std::fmt;

use everygraph_core::{
    AccessHint, MAX_SEGMENT_BYTES, Memory, MemoryError, MemoryKind, NodeArray, Reservation, index,
    par, usize_of, widen,
};
use everygraph_format::adjacency::{
    self, Adjacency, BATCH_ENTRIES, BATCH_NODES, Batch, EncodeError, List, ListError, SLACK,
    encode_within, encoder_bytes, index_bytes_bound, list_bytes_bound, merge, merge_bytes_bound,
    union_degrees,
};
use everygraph_kernels::edge_map::{Error, Raw, one_segment, one_segment_mut};
use everygraph_kernels::operation::{self, BuiltValue, Needs, Representation, Usage};

use crate::planner::{GraphFacts, InLists};

/// What the build of a form of the lists costs on a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Work {
    /// Bytes the representation holds once built.
    pub held: u64,
    /// The most the build holds, the representation included.
    pub peak: u64,
    /// Whether both are exact; else they are upper bounds.
    pub exact: bool,
    /// The arrays that it holds once built, each rounded to whole pages.
    pub held_arrays: u64,
    /// The arrays that only its build holds, each rounded to whole pages.
    pub arrays: u64,
    /// Bytes of compressed lists it reads.
    pub bytes_read: u64,
    /// The passes over the entries of those lists that it makes.
    pub passes: u64,
}

/// A derived representation, declared once (ADR 0032).
#[derive(Clone, Copy, Debug)]
pub struct Derived {
    /// Which.
    pub rep: Representation,
    /// Its name in a plan's document.
    pub name: &'static str,
    /// Whether it is a form of a directed graph's lists that holds the in-lists too: an
    /// undirected graph has none, and neither the raw copy nor a stream, which are of the
    /// out-lists alone, can stand beside it.
    pub both_ways: bool,
    /// What its build reads besides the out-lists, declared before it.
    pub from: Needs,
    /// The bytes of its data part in the graph file, when the file holds it.
    pub in_file: fn(&GraphFacts) -> Option<u64>,
    /// How a kernel reads it.
    pub read: Read,
    /// How a run builds it.
    pub built: Built,
}

impl Derived {
    /// How a session keeps it; `None` for a column of a call's result.
    #[must_use]
    pub fn kept(&self) -> Option<Kept> {
        match self.built {
            Built::Kept(kept) => Some(kept),
            Built::Column(_) => None,
        }
    }
}

/// How a run builds a derived representation.
#[derive(Clone, Copy, Debug)]
pub enum Built {
    /// In a stage of its own, for a session to keep.
    Kept(Kept),
    /// At this counted work in the last stage of the kernel's, for its call alone.
    Column(CountedWork),
}

/// The counted work of the build of a form of the lists: on the graph, on so many threads.
pub type CountedWork = fn(&GraphFacts, usize) -> Work;

/// How a kernel reads a derived representation.
#[derive(Clone, Copy, Debug)]
pub enum Read {
    /// In place of the graph file's out-lists, as the lists of a graph of these facts;
    /// `None`: the graph's own.
    Lists(Option<fn(&GraphFacts) -> GraphFacts>),
    /// Beside the out-lists, as lists of this size.
    Beside(fn(&GraphFacts) -> InLists),
    /// Not as lists: as a value of its input
    /// ([`KernelInput::own`](operation::KernelInput::own)), or never, a column that the
    /// engine adds to its result.
    Apart,
}

/// A derived representation that a session keeps, built in a stage of its own.
#[derive(Clone, Copy, Debug)]
pub struct Kept {
    /// Its phase, as progress shows it.
    pub phase: &'static str,
    /// What it does, as `explain` writes it.
    pub step: &'static str,
    /// What it holds once built, as a holder of a plan names it.
    pub holds: &'static str,
    /// The calls a session keeps it for, as `explain` writes them.
    pub reused_by: &'static str,
    /// The advice of its build's reads; `None`: the plan's.
    pub advice: Option<AccessHint>,
    /// Its build.
    pub build: Builder,
}

/// The build of a form of the lists.
pub type BuildLists = fn(&Adjacency<'_>, &[Adjacency<'_>], &Memory) -> Result<BuiltValue, Error>;

/// The build of a representation that a session keeps.
#[derive(Clone, Copy)]
pub enum Builder {
    /// Of a form of the lists, at this counted work: from the out-lists and the lists of
    /// each representation it is built from, in the order of the declarations, held in
    /// memory.
    Lists(CountedWork, BuildLists),
    /// Of one that an entry declares, as its declaration says.
    Own(&'static operation::Derived),
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Lists(..) => "Lists",
            Self::Own(_) => "Own",
        })
    }
}

/// Every form of the lists that the engine derives, each after those it is built from.
pub const DERIVED: [Derived; 4] = [
    Derived {
        rep: Representation::Raw,
        name: "raw",
        both_ways: false,
        from: Needs::OUT,
        in_file: |_| None,
        read: Read::Lists(None),
        built: Built::Kept(Kept {
            phase: "decoding",
            step: "decode the edges into memory",
            holds: "raw copy of the edges",
            reused_by: "searches",
            advice: Some(AccessHint::Sequential),
            build: Builder::Lists(raw_work, |out, _, memory| {
                let raw = Raw::decode(out, memory)?;
                let held = raw.held();
                Ok((Box::new(raw), held))
            }),
        }),
    },
    Derived {
        rep: Representation::InLists,
        name: "in_lists",
        both_ways: true,
        from: Needs::OUT,
        in_file: |g| g.inn.map(|i| i.data_bytes),
        read: Read::Beside(in_lists),
        built: Built::Kept(Kept {
            phase: "transposing",
            step: "transpose the edges into memory",
            holds: "edges turned around",
            reused_by: "calls",
            advice: None,
            build: Builder::Lists(in_lists_work, |out, _, memory| {
                Ok(built(transpose(out, memory)?))
            }),
        }),
    },
    Derived {
        rep: Representation::Projection,
        name: "projection",
        both_ways: true,
        from: Needs::OUT.with(Representation::InLists, Usage::Needs),
        in_file: |_| None,
        read: Read::Lists(Some(projection_graph)),
        built: Built::Kept(Kept {
            phase: "merging",
            step: "merge both directions into memory",
            holds: "edges of both directions merged",
            reused_by: "calls",
            advice: None,
            build: Builder::Lists(projection_work, |out, from, memory| {
                let inn = from
                    .first()
                    .ok_or(Error::Invalid("a projection without in-lists"))?;
                Ok(built(project(out, inn, memory)?))
            }),
        }),
    },
    Derived {
        rep: Representation::Degrees,
        name: "degrees",
        both_ways: true,
        from: Needs::OUT.with(Representation::InLists, Usage::Needs),
        in_file: |_| None,
        read: Read::Apart,
        built: Built::Column(degrees_work),
    },
];

impl From<&'static operation::Derived> for Derived {
    /// One that an entry declares, which a session keeps.
    fn from(d: &'static operation::Derived) -> Self {
        Self {
            rep: Representation::Own(d),
            name: d.name,
            both_ways: false,
            from: d.needs,
            in_file: |_| None,
            read: Read::Apart,
            built: Built::Kept(Kept {
                phase: d.phase,
                step: d.step,
                holds: d.holds,
                reused_by: d.reused_by,
                advice: None,
                build: Builder::Own(d),
            }),
        }
    }
}

/// Every representation that a call with these `needs` may read, each after those it is
/// built from: the forms of the lists, then those its entry declares.
pub(crate) fn declared(needs: &Needs) -> impl DoubleEndedIterator<Item = Derived> + use<> {
    let own = needs.declared().iter().map(|&d| Derived::from(d));
    DERIVED.into_iter().chain(own)
}

/// The declaration of `rep`, if it is a derived representation.
#[must_use]
pub fn derived(rep: Representation) -> Option<Derived> {
    match rep {
        Representation::Own(d) => Some(d.into()),
        _ => DERIVED.into_iter().find(|d| d.rep == rep),
    }
}

/// How a session keeps `rep`, a derived representation it keeps.
pub(crate) fn kept(rep: Representation) -> Kept {
    derived(rep)
        .and_then(|d| d.kept())
        .expect("a representation a plan holds is kept")
}

/// An encoded adjacency, as a session keeps it.
fn built(e: Encoded) -> BuiltValue {
    let held = e.held();
    (Box::new(e), held)
}

/// Nodes per task of the union degrees (`adjacency/merge.rs`, `GRAIN`), and no more than a task of
/// a merge has.
pub(crate) const MERGE_GRAIN: u64 = 1 << 12;

/// The offsets and targets of the copy (`edge_map::Raw`). A part of the targets ends at a
/// list, so two parts in a row hold more than `PART_ENTRIES` entries: with the offsets
/// there are at most twice as many arrays as full parts.
fn raw_work(g: &GraphFacts, _: usize) -> Work {
    let bytes = 8 * (u64::from(g.nodes) + 1) + 4 * g.entries;
    Work {
        held: bytes,
        peak: bytes,
        exact: true,
        held_arrays: 2 * g.entries.div_ceil(Raw::PART_ENTRIES).max(1),
        arrays: 0,
        bytes_read: g.data_bytes,
        passes: 1,
    }
}

/// The most that the in-lists of a graph of `nodes` nodes and `entries` entries take, where
/// its file has no statistics that count them: that section is optional
/// (`docs/spec/eg-adjacency.md` § 3.3). No list is longer than the nodes or the entries.
#[must_use]
pub fn in_lists_bound(nodes: u32, entries: u64) -> InLists {
    InLists {
        data_bytes: list_bytes_bound(entries),
        max_degree: u32::try_from(entries.min(nodes.into())).unwrap_or(u32::MAX),
    }
}

/// The size of the in-lists: the file's, else those that are built.
fn in_lists(g: &GraphFacts) -> InLists {
    g.inn.unwrap_or(g.in_size)
}

/// Its arrays first: the offsets (8 per node) and targets (4 per entry) of the transposed
/// lists, and a batch of the out-lists at a time ([`batch_of`]). Then, the batch freed, their
/// encoding: the index and the data part, which are all that stays.
fn in_lists_work(g: &GraphFacts, threads: usize) -> Work {
    let (n, inn) = (u64::from(g.nodes), in_lists(g));
    let arrays = 8 * (n + 1) + 4 * g.entries;
    let (entries, lists) = batch_of(g.nodes, g.entries, g.max_degree);
    let batch = Batch::bytes_for(entries, lists);
    let encoding = encoder_bytes(g.nodes, g.entries, inn.data_bytes, threads);
    Work {
        held: encoded_bytes(g.nodes, g.entries, inn.data_bytes),
        peak: arrays.saturating_add(batch.max(encoding)),
        exact: false,
        held_arrays: 0,
        // The offsets, the targets and the lists of a batch.
        arrays: 3,
        // It decodes the out-lists twice: it counts, then it fills.
        bytes_read: 2 * g.data_bytes,
        passes: 2,
    }
}

/// The room of the batch that [`transpose`] decodes a graph of these counts with: entries and
/// lists.
fn batch_of(nodes: u32, entries: u64, max_degree: u32) -> (u64, usize) {
    let most = BATCH_ENTRIES.max(max_degree.into()).min(entries);
    (most + widen(SLACK), usize_of(nodes.min(BATCH_NODES)))
}

/// The most bytes that the encoded lists of `nodes` nodes with `entries` entries hold, their data
/// part being of `data_bytes` bytes.
fn encoded_bytes(nodes: u32, entries: u64, data_bytes: u64) -> u64 {
    index_bytes_bound(nodes.into(), entries).saturating_add(data_bytes)
}

/// A list of the projection holds at most the entries of the node's two lists, so at most their
/// entries and their longest lists together. Its data are within [`merge_bytes_bound`].
#[must_use]
fn projection_graph(g: &GraphFacts) -> GraphFacts {
    let inn = in_lists(g);
    let (entries, data_bytes) = (2 * g.entries, g.data_bytes + inn.data_bytes);
    let lists = InLists {
        data_bytes: merge_bytes_bound(g.nodes, entries, data_bytes, g.union_growth),
        max_degree: g.max_degree.saturating_add(inn.max_degree),
    };
    GraphFacts {
        entries,
        data_bytes: lists.data_bytes,
        max_degree: lists.max_degree,
        directed: false,
        kept: false,
        held: 0,
        opened: 0,
        inn: None,
        // Its lists are symmetric.
        in_size: lists,
        ..g.clone()
    }
}

/// What the encoder of the merged lists holds, and a task's three lists on each thread; then the
/// data and the index.
fn projection_work(g: &GraphFacts, threads: usize) -> Work {
    let both = projection_graph(g);
    Work {
        held: encoded_bytes(g.nodes, both.entries, both.data_bytes),
        peak: merging(g, (both.entries, both.data_bytes), threads),
        exact: false,
        held_arrays: 0,
        arrays: 0,
        // It decodes both lists twice: it counts, then it fills.
        bytes_read: 2 * (g.data_bytes + in_lists(g).data_bytes),
        passes: 2,
    }
}

/// What the merge of the lists of `g` holds, at most, into lists of `entries` entries and
/// `data_bytes` bytes of data.
fn merging(g: &GraphFacts, (entries, data_bytes): (u64, u64), threads: usize) -> u64 {
    encoder_bytes(g.nodes, entries, data_bytes, threads).saturating_add(union_buffers(g, threads))
}

/// A task's lists on each thread, while [`projection_degrees`] counts; its column is
/// the call's. It reads both lists once.
fn degrees_work(g: &GraphFacts, threads: usize) -> Work {
    Work {
        held: 0,
        peak: union_buffers(g, threads),
        exact: false,
        held_arrays: 0,
        // The column.
        arrays: 1,
        bytes_read: g.data_bytes + in_lists(g).data_bytes,
        passes: 1,
    }
}

/// The most the tasks of a merge hold at once: per thread, both lists of a node, each
/// with its decoder's slack, and their union (`adjacency/merge.rs`, `unions`).
pub(crate) fn union_buffers(g: &GraphFacts, threads: usize) -> u64 {
    let inn = in_lists(g);
    let tasks = u64::from(g.nodes).div_ceil(MERGE_GRAIN).max(1);
    let lists = (u64::from(g.max_degree) + u64::from(inn.max_degree)) * 8 + 8 * SLACK as u64;
    (threads as u64).min(tasks) * lists
}

/// Whether the in-lists of `g` can be built: their offsets and targets each in one
/// segment, which only wasm32 limits (ADR 0002).
#[must_use]
pub(crate) fn transposable(g: &GraphFacts) -> bool {
    8 * (u64::from(g.nodes) + 1) <= MAX_SEGMENT_BYTES
        && g.entries.saturating_mul(4) <= MAX_SEGMENT_BYTES
}

/// An adjacency encoded in memory, and the reservation that holds its data part: the index holds
/// its own.
#[derive(Debug)]
pub(crate) struct Encoded {
    lists: adjacency::Encoded,
    held: Reservation,
}

impl Encoded {
    /// The lists.
    ///
    /// # Errors
    ///
    /// [`Error::Format`] if the data part is not of the index: it was made with it.
    pub(crate) fn adjacency(&self) -> Result<Adjacency<'_>, Error> {
        Adjacency::new(&self.lists.index, &self.lists.data).map_err(Error::Format)
    }

    /// Bytes it holds of its budget.
    #[must_use]
    pub(crate) fn held(&self) -> u64 {
        self.held.bytes() + self.lists.index.heap_bytes()
    }
}

/// `merge`'s and `encode`'s errors, as the kernels' errors.
pub(crate) fn encode_error(e: EncodeError) -> Error {
    match e {
        EncodeError::Budget(refused) => Error::Memory(refused.into()),
        EncodeError::OutOfMemory { bytes } => Error::Memory(MemoryError::AllocationFailed {
            purpose: "derived lists",
            bytes,
        }),
        EncodeError::Decode(e) => e.into(),
        EncodeError::Offsets(what) => Error::Invalid(what),
        EncodeError::NotIncreasing { .. } => Error::Invalid("a list that does not increase"),
        _ => Error::Invalid("the in-adjacency is not of the same graph"),
    }
}

/// The error of a list that does not decode or whose buffer does not fit, as the
/// kernels' error.
pub(crate) fn list_error(e: ListError) -> Error {
    encode_error(match e {
        ListError::Decode(e) => EncodeError::Decode(e),
        ListError::Budget(e) => EncodeError::Budget(e),
        ListError::OutOfMemory { bytes } => EncodeError::OutOfMemory { bytes },
    })
}

/// The in-lists of the directed graph whose out-lists are `out`, transposed and encoded
/// within `memory` (`in_lists_work`). A node's in-list holds the nodes with an entry for
/// it, in increasing order, as a graph file's in-adjacency does.
///
/// # Errors
///
/// [`Error::Memory`] when they do not fit; [`Error::Decode`] for damaged out-lists;
/// [`Error::Invalid`] for more entries than one segment holds.
fn transpose(out: &Adjacency<'_>, memory: &Memory) -> Result<Encoded, Error> {
    let lists = out.index();
    let n = lists.nodes();
    let nodes = usize_of(n);
    let entries = usize::try_from(lists.entries())
        .map_err(|_| Error::Invalid("more entries than the address space"))?;
    let mut offsets = NodeArray::try_from_fn(memory, "in-lists offsets", nodes + 1, |_| 0_u64)?;
    let mut targets = NodeArray::try_from_fn(memory, "in-lists targets", entries, |_| 0_u32)?;
    // A batch with room for the longest: a decode into it does not allocate.
    let longest = par::watched(lists.degrees(0..n)).max().unwrap_or(0);
    let (most, at_once) = batch_of(n, lists.entries(), longest);
    let bytes = Batch::bytes_for(most, at_once);
    let held = memory.reserve("in-lists batch", MemoryKind::Anonymous, bytes)?;
    let most = usize::try_from(most).map_err(|_| Error::Invalid("a list above memory"))?;
    let mut batch = Batch::default();
    batch.reserve(most, at_once);
    // Each out-list is read twice: once to count the in-degrees, once to place every
    // entry. Nodes come in increasing order, so each in-list is sorted as it is filled.
    for fill in [false, true] {
        let offsets = one_segment_mut(&mut offsets)?;
        let targets = one_segment_mut(&mut targets)?;
        let mut at = 0;
        while at < n {
            at = out.decode_nodes(at..n, index(BATCH_ENTRIES), &mut batch)?;
            for List {
                node: v,
                targets: list,
                ..
            } in batch.iter()
            {
                for &target in list {
                    let u = usize_of(target);
                    if u >= nodes {
                        return Err(Error::Target {
                            node: v.get(),
                            target,
                        });
                    }
                    if fill {
                        let slot = &mut offsets[u];
                        targets[index(*slot)] = v.get();
                        *slot += 1;
                    } else {
                        offsets[u + 1] += 1;
                    }
                }
            }
            par::advance(widen(batch.targets().len()));
        }
        if fill {
            // Each slot now holds the end of its list: the start of the next.
            offsets.copy_within(0..nodes, 1);
            offsets[0] = 0;
        } else {
            for v in par::watched(0..nodes) {
                offsets[v + 1] += offsets[v];
            }
        }
    }
    drop((batch, held));
    let encoded = encode_within(one_segment(&offsets)?, one_segment(&targets)?, memory);
    let (lists, held) = encoded.map_err(encode_error)?;
    Ok(Encoded { lists, held })
}

/// The undirected projection of a directed graph, merged in memory from its out-lists
/// `out` and its in-lists `inn` (`projection_work`).
///
/// # Errors
///
/// [`Error::Memory`] when it does not fit; the errors of a damaged adjacency.
fn project(out: &Adjacency<'_>, inn: &Adjacency<'_>, memory: &Memory) -> Result<Encoded, Error> {
    let (lists, held) = merge(out, inn, memory).map_err(encode_error)?;
    Ok(Encoded { lists, held })
}

/// The degree of each node of a directed graph in its undirected projection, from its
/// out-lists `out` and its in-lists `inn`, without building the projection.
///
/// # Errors
///
/// As [`project`].
pub(crate) fn projection_degrees(
    out: &Adjacency<'_>,
    inn: &Adjacency<'_>,
    memory: &Memory,
) -> Result<NodeArray<u32>, Error> {
    let n = usize_of(out.index().nodes());
    let mut values = NodeArray::try_from_fn(memory, "degrees", n, |_| 0_u32)?;
    union_degrees(out, inn, memory, one_segment_mut(&mut values)?).map_err(encode_error)?;
    Ok(values)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory, par};
    use everygraph_format::adjacency::{
        Adjacency, DegreeProfile, Encoded as Lists, encode, union_growth,
    };
    use everygraph_oracle::rng::SplitMix64;

    use super::{GraphFacts, InLists, in_lists_work, merging, project, projection_work, transpose};
    use crate::hints::Hints;

    /// A directed graph of `n` nodes with `d` random out-entries per node, and node 0
    /// with an entry for every other node and from every other node: the longest out-list
    /// and in-list are one node's.
    fn hub(n: u32, d: u32) -> Vec<Vec<u32>> {
        let mut rng = SplitMix64::new(7);
        let mut lists: Vec<Vec<u32>> = (0..n)
            .map(|v| {
                let mut l: Vec<u32> = (0..d).map(|_| rng.below_u32(n)).collect();
                l.push(0);
                l.retain(|&u| u != v);
                l
            })
            .collect();
        lists[0] = (1..n).collect();
        lists
    }

    /// A directed graph of `n` nodes, each with an entry for the `d` nodes after it, in a
    /// circle: every node has the longest out-list and the longest in-list.
    fn circle(n: u32, d: u32) -> Vec<Vec<u32>> {
        (0..n)
            .map(|v| (1..=d).map(|k| (v + k) % n).collect())
            .collect()
    }

    /// The out-lists `lists` and their in-lists, encoded.
    fn encoded(lists: &[Vec<u32>]) -> (Lists, Lists) {
        let csr = |lists: &[Vec<u32>]| {
            let mut offsets = vec![0_u64];
            let mut targets = Vec::new();
            for l in lists {
                let mut l = l.clone();
                l.sort_unstable();
                l.dedup();
                targets.extend(l);
                offsets.push(targets.len() as u64);
            }
            encode(&offsets, &targets).expect("lists")
        };
        let mut inn: Vec<Vec<u32>> = lists.iter().map(|_| Vec::new()).collect();
        for (v, l) in (0..).zip(lists) {
            for &u in l {
                inn[u as usize].push(v);
            }
        }
        (csr(lists), csr(&inn))
    }

    /// The facts of the graph whose out-lists are `out`, and whose in-lists, which the
    /// file does not hold, are the size of `inn`.
    fn facts(out: &Adjacency<'_>, inn: &Adjacency<'_>) -> GraphFacts {
        let longest = |a: &Adjacency<'_>| {
            let index = a.index();
            (0..index.nodes())
                .map(|v| index.degree(everygraph_core::NodeId::new(v)))
                .max()
                .unwrap_or(0)
        };
        let index = out.index();
        GraphFacts {
            path: None,
            bytes: 0,
            nodes: index.nodes(),
            edges: index.entries(),
            entries: index.entries(),
            data_bytes: index.data_bytes(),
            max_degree: longest(out),
            directed: true,
            repeats: false,
            kept: false,
            held: 0,
            opened: 0,
            inn: None,
            in_size: InLists {
                data_bytes: inn.index().data_bytes(),
                max_degree: longest(inn),
            },
            asked: None,
            union_growth: union_growth(&DegreeProfile::of(index)),
            hints: Hints::default(),
            times: false,
            in_memory: true,
            read_only: false,
            table_bytes: 0,
            stored: None,
        }
    }

    /// The peak of the budget that `build` reserves in, on `threads` threads.
    fn peak<T>(threads: usize, build: impl FnOnce(&Memory) -> T + Send) -> (u64, T)
    where
        T: Send,
    {
        let budget = Arc::new(Budget::unlimited());
        let memory = Memory::from(Arc::clone(&budget));
        let threads = std::num::NonZeroUsize::new(threads).expect("threads");
        let built = par::with_threads(threads, || build(&memory)).expect("threads");
        (budget.peak(), built)
    }

    /// The peak of the merge of the projection of `lists` on `threads` threads, the facts of the
    /// graph, and the entries and the bytes of data of the projection it made.
    fn merged(lists: &[Vec<u32>], threads: usize) -> (u64, GraphFacts, (u64, u64)) {
        let (out, inn) = encoded(lists);
        let a = Adjacency::new(&out.index, &out.data).expect("the out-lists");
        let b = Adjacency::new(&inn.index, &inn.data).expect("the in-lists");
        let (peak, made) = peak(threads, |memory| {
            let both = project(&a, &b, memory).expect("the projection");
            let index = both.adjacency().expect("its lists").index();
            (index.entries(), index.data_bytes())
        });
        (peak, facts(&a, &b), made)
    }

    /// Whether `peak` is within `counted` and not far from it.
    fn near(peak: u64, counted: u64) -> bool {
        peak <= counted && counted - peak <= peak / 8
    }

    /// The in-lists' build reserves what its counted work says, about, and never more: the
    /// source of truth is the budget's peak. What it leaves is within what the work says that
    /// it holds. On many nodes, where the encoding holds the most beside the lists, and on few
    /// with long lists, where the batch does.
    #[test]
    fn the_in_lists_build_reserves_its_counted_peak() {
        for lists in [hub(1 << 18, 4), circle(1 << 9, 1 << 8)] {
            let (out, inn) = encoded(&lists);
            let a = Adjacency::new(&out.index, &out.data).expect("the out-lists");
            let b = Adjacency::new(&inn.index, &inn.data).expect("the in-lists");
            let (peak, built) = peak(1, |memory| transpose(&a, memory));
            let (built, work) = (built.expect("built"), in_lists_work(&facts(&a, &b), 1));
            assert!(near(peak, work.peak), "{peak}: {work:?}");
            assert!(near(built.held(), work.held), "{}: {work:?}", built.held());
            assert!(built.lists == inn);
        }
    }

    /// The merge reserves what its counted work says, about, and never more, given the entries
    /// and the data of the projection it made, where one node has both the longest out-list and
    /// the longest in-list.
    #[test]
    fn the_projection_build_reserves_its_counted_peak() {
        let (peak, g, made) = merged(&hub(1 << 17, 4), 1);
        let counted = merging(&g, made, 1);
        assert!(near(peak, counted), "{peak} of {counted}");
        // Without them, from the counts of the two sides.
        let work = projection_work(&g, 1);
        assert!(
            counted <= work.peak && work.peak <= counted * 3 / 2,
            "{work:?}"
        );
    }

    /// The merge's tasks on several threads each hold their lists at once, and the counted work
    /// says so: on a graph where every node has the longest lists and there are eight tasks.
    #[test]
    fn the_projection_build_counts_the_lists_of_each_thread() {
        let (peak, g, made) = merged(&circle(1 << 15, 1 << 6), 4);
        let counted = merging(&g, made, 4);
        assert!(peak <= counted, "{peak} of {counted}");
        assert!(counted - merging(&g, made, 1) >= 3 * 8 * (4 << 6));
    }
}
