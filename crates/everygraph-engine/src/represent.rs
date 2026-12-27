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
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use everygraph_core::{
    AccessHint, MAX_SEGMENT_BYTES, Memory, MemoryError, MemoryKind, NodeArray, NodeId, Reservation,
    par,
};
use everygraph_format::adjacency::{
    Adjacency, AdjacencyIndex, BLOCK_ENTRIES, BLOCK_NODES, Batch, EncodeError, ListError, SLACK,
    encode, index_bytes_bound, merge, record_bytes, union_degrees,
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
                Ok(encoded(transpose(out, memory)?))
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
                Ok(encoded(project(out, inn, memory)?))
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
fn encoded(e: Encoded) -> BuiltValue {
    let held = e.held();
    (Box::new(e), held)
}

/// Nodes per task of a merge and of the union degrees (`adjacency/merge.rs`, `GRAIN`).
pub(crate) const MERGE_GRAIN: u64 = 1 << 12;

/// Nodes per task of the count of the in-lists' record bytes.
const RECORDS: NonZeroUsize = NonZeroUsize::new(1 << 14).unwrap();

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

/// The in-lists a file does not hold, before they are built: their size as the graph's
/// statistics count it ([`GraphFacts::in_size`]); where they do not, no list longer than the
/// graph's nodes or entries, and records of at most
/// [`record_bound`](everygraph_format::adjacency::record_bound) bytes, `⌈d/4⌉ + 4d` for
/// a list of `d` entries.
#[must_use]
pub fn in_lists_bound(g: &GraphFacts) -> InLists {
    let n = u64::from(g.nodes);
    g.in_size.unwrap_or(InLists {
        data_bytes: 4 * g.entries + g.entries.div_ceil(4) + n,
        max_degree: u32::try_from(g.entries.min(n)).unwrap_or(u32::MAX),
    })
}

/// The size of the in-lists: the file's, else those that are built.
fn in_lists(g: &GraphFacts) -> InLists {
    g.inn.unwrap_or_else(|| in_lists_bound(g))
}

/// Its arrays first: the offsets (8 per node) and targets (4 per entry) of the transposed
/// lists, and the out-lists of one index block, decoded at a time into a batch with the
/// decoders' slack and the ends of each list (a block holds at most `BLOCK_ENTRIES`
/// entries or one list, and at most `BLOCK_NODES` nodes, and no more than the graph).
/// Then, the batch freed, their encoding: the records' lengths (8 per node), the data
/// part and the index. Then the data part and the index, parsed beside its bytes
/// ([`parsed`]).
fn in_lists_work(g: &GraphFacts, _: usize) -> Work {
    let (n, inn) = (u64::from(g.nodes), in_lists(g));
    let index = index_bytes_bound(n, g.entries, inn.data_bytes).unwrap_or(u64::MAX);
    let arrays = 8 * (n + 1) + 4 * g.entries;
    let entries = u64::from(g.max_degree).max(BLOCK_ENTRIES).min(g.entries) + SLACK as u64;
    let lists = n.min(BLOCK_NODES as u64);
    let block = Batch::bytes_for(1, 0) as u64 * entries + Batch::bytes_for(0, 1) as u64 * lists;
    let encoding = (arrays + 8 * (n + 1) + inn.data_bytes).saturating_add(index);
    let held = inn.data_bytes.saturating_add(index.saturating_mul(3));
    Work {
        held,
        peak: (arrays + block).max(encoding).max(held),
        exact: false,
        held_arrays: 0,
        // The offsets, the targets and a block's lists.
        arrays: 3,
        // It decodes the out-lists twice: it counts, then it fills.
        bytes_read: 2 * g.data_bytes,
        passes: 2,
    }
}

/// A list of the projection holds at most the entries of the node's two lists, so at
/// most their entries and their longest lists together. A record codes its first entry
/// from the node and each other entry as a gap from the one before it
/// (`docs/spec/eg-adjacency.md` § 1). In the union every entry keeps a gap no longer than
/// in its own list, but one: the first entry of the list that starts later becomes a gap
/// from an entry of the other list, at most 4 bytes where it took at least 1. So the
/// projection's data is at most both data parts and 3 bytes a node.
#[must_use]
fn projection_graph(g: &GraphFacts) -> GraphFacts {
    let (n, inn) = (u64::from(g.nodes), in_lists(g));
    GraphFacts {
        entries: 2 * g.entries,
        data_bytes: g.data_bytes + inn.data_bytes + 3 * n,
        max_degree: g.max_degree.saturating_add(inn.max_degree),
        directed: false,
        kept: false,
        held: 0,
        opened: 0,
        inn: None,
        in_size: None,
        ..g.clone()
    }
}

/// The entry and byte offsets (16 per node), the data, the index while it is built, and
/// a task's three lists on each thread; then the data, the index, and its parse beside
/// it ([`project`]), which holds more than the merge where the index is most of it.
fn projection_work(g: &GraphFacts, threads: usize) -> Work {
    let n = u64::from(g.nodes);
    let both = projection_graph(g);
    let index = index_bytes_bound(n, both.entries, both.data_bytes).unwrap_or(u64::MAX);
    let merging = merging(n, &both, union_buffers(g, threads));
    let held = both.data_bytes.saturating_add(index.saturating_mul(3));
    Work {
        held,
        peak: merging.max(held),
        exact: false,
        held_arrays: 0,
        arrays: 0,
        // It decodes both lists twice: it counts, then it fills.
        bytes_read: 2 * (g.data_bytes + in_lists(g).data_bytes),
        passes: 2,
    }
}

/// What a merge of `n` nodes into lists of the counts of `both` holds while it writes
/// them, its tasks holding `buffers`: the entry and byte offsets (8 + 8 per node and one
/// more), the data and the index's room (`adjacency/merge.rs`).
fn merging(n: u64, both: &GraphFacts, buffers: u64) -> u64 {
    let index = index_bytes_bound(n, both.entries, both.data_bytes).unwrap_or(u64::MAX);
    (16 * (n + 1) + both.data_bytes + buffers).saturating_add(index)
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

/// An adjacency encoded in memory: its index, parsed, its data part, and the reservation
/// that holds both.
#[derive(Debug)]
pub(crate) struct Encoded {
    index: AdjacencyIndex,
    data: Vec<u8>,
    held: Reservation,
}

impl Encoded {
    /// The lists.
    ///
    /// # Errors
    ///
    /// [`Error::Format`] if the data part is not of the index: it was made from it.
    pub(crate) fn adjacency(&self) -> Result<Adjacency<'_>, Error> {
        Adjacency::new(&self.index, &self.data).map_err(Error::Format)
    }

    /// Bytes it holds of its budget.
    #[must_use]
    pub(crate) fn held(&self) -> u64 {
        self.held.bytes()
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
        EncodeError::Decode(e) => Error::Decode(e),
        EncodeError::Offsets(what) => Error::Invalid(what),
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

/// The adjacency whose encoding is `index` and `data`, held by `held`, with its index
/// parsed beside its bytes, then alone.
fn parsed(index: &[u8], data: Vec<u8>, mut held: Reservation) -> Result<Encoded, Error> {
    let bytes = index.len() as u64;
    held.try_grow(2 * bytes)
        .map_err(|e| Error::Memory(e.into()))?;
    let index = AdjacencyIndex::parse(index).map_err(Error::Format)?;
    held.shrink((2 * bytes).saturating_sub(index.heap_bytes() as u64));
    Ok(Encoded { index, data, held })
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
    let index = out.index();
    let n = index.nodes();
    let nodes = everygraph_core::usize_of(n);
    let entries = usize::try_from(index.entries())
        .map_err(|_| Error::Invalid("more entries than the address space"))?;
    let mut offsets = NodeArray::try_from_fn(memory, "in-lists offsets", nodes + 1, |_| 0_u64)?;
    let mut targets = NodeArray::try_from_fn(memory, "in-lists targets", entries, |_| 0_u32)?;
    // A block's lists, decoded at a time into a batch reserved for the longest block in
    // entries and in nodes: a decode into it does not allocate.
    let (mut most, mut lists) = (0, 0);
    for b in 0..index.blocks() {
        let r = index.block_nodes(b);
        let span = index.entry_offset(NodeId::new(r.end)).get()
            - index.entry_offset(NodeId::new(r.start)).get();
        most = most.max(span);
        lists = lists.max(r.len());
    }
    let most = usize::try_from(most)
        .map_err(|_| Error::Invalid("a block above memory"))?
        .saturating_add(SLACK);
    let _block = memory.reserve(
        "in-lists block",
        MemoryKind::Anonymous,
        Batch::bytes_for(most, lists) as u64,
    )?;
    let mut batch = Batch::default();
    batch.reserve(most, lists);
    // Each out-list is read twice: once to count the in-degrees, once to place every
    // entry. Nodes come in increasing order, so each in-list is sorted as it is filled.
    for fill in [false, true] {
        let offsets = one_segment_mut(&mut offsets)?;
        let targets = one_segment_mut(&mut targets)?;
        for b in 0..index.blocks() {
            let block = index.block_nodes(b);
            let mut at = block.start;
            while at < block.end {
                at = out.decode_nodes(at..block.end, usize::MAX, &mut batch)?;
                let mut read = 0;
                for (v, list) in batch.iter() {
                    read += list.len() as u64;
                    for &target in list {
                        let u = everygraph_core::usize_of(target);
                        if u >= nodes {
                            return Err(Error::Target {
                                node: v.get(),
                                target,
                            });
                        }
                        if fill {
                            let slot = &mut offsets[u];
                            targets[usize::try_from(*slot).unwrap_or(usize::MAX)] = v.get();
                            *slot += 1;
                        } else {
                            offsets[u + 1] += 1;
                        }
                    }
                }
                par::advance(read);
            }
        }
        if fill {
            // Each slot now holds the end of its list: the start of the next.
            offsets.copy_within(0..nodes, 1);
            offsets[0] = 0;
        } else {
            for v in 0..nodes {
                offsets[v + 1] += offsets[v];
            }
        }
    }
    drop((batch, _block));
    let offsets_slice = one_segment(&offsets)?;
    let targets_slice = one_segment(&targets)?;
    // The exact data part, as the plan counts it from the statistics: one pass over the
    // sorted in-lists.
    let at = |t: usize| usize::try_from(offsets_slice[t]).unwrap_or(usize::MAX);
    let (total, increasing) = (AtomicU64::new(0), AtomicBool::new(true));
    par::for_each_range(nodes, RECORDS, |range| {
        let bytes = |t: usize| {
            let node = u32::try_from(t).ok()?;
            record_bytes(node, &targets_slice[at(t)..at(t + 1)])
        };
        match range.map(bytes).sum::<Option<u64>>() {
            Some(bytes) => _ = total.fetch_add(bytes, Ordering::Relaxed),
            None => increasing.store(false, Ordering::Relaxed),
        }
    });
    if !increasing.into_inner() {
        return Err(Error::Invalid("an in-list that is not increasing"));
    }
    let data_bytes = total.into_inner();
    let index_bound =
        index_bytes_bound(u64::from(n), index.entries(), data_bytes).unwrap_or(u64::MAX);
    // `encode` writes the records' lengths, the data part and the index outside the
    // budget: they are reserved beside it first, and the reservation then shrinks to
    // what it made.
    let mut held = memory.reserve(
        "in-lists",
        MemoryKind::Anonymous,
        (8 * (u64::from(n) + 1) + data_bytes).saturating_add(index_bound),
    )?;
    let encoded = encode(offsets_slice, targets_slice).map_err(encode_error)?;
    drop((offsets, targets));
    held.shrink(
        held.bytes()
            .saturating_sub((encoded.data.len() + encoded.index.len()) as u64),
    );
    parsed(&encoded.index, encoded.data, held)
}

/// The undirected projection of a directed graph, merged in memory from its out-lists
/// `out` and its in-lists `inn` (`projection_work`).
///
/// # Errors
///
/// [`Error::Memory`] when it does not fit; the errors of a damaged adjacency.
fn project(out: &Adjacency<'_>, inn: &Adjacency<'_>, memory: &Memory) -> Result<Encoded, Error> {
    let (merged, held) = merge(out, inn, memory).map_err(encode_error)?;
    par::advance(2 * (out.index().entries() + inn.index().entries()));
    parsed(&merged.index, merged.data, held)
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
    let n = everygraph_core::usize_of(out.index().nodes());
    let mut values = NodeArray::try_from_fn(memory, "degrees", n, |_| 0_u32)?;
    union_degrees(out, inn, memory, one_segment_mut(&mut values)?).map_err(encode_error)?;
    Ok(values)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory, par};
    use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, Encoded as Lists, encode};
    use everygraph_oracle::rng::SplitMix64;

    use super::{
        GraphFacts, InLists, MERGE_GRAIN, in_lists_work, merging, project, transpose, union_buffers,
    };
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
            in_size: Some(InLists {
                data_bytes: inn.index().data_bytes(),
                max_degree: longest(inn),
            }),
            hints: Hints::default(),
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

    /// The peak of the merge of the projection of `lists` on `threads` threads; and the
    /// facts of the graph, with the counts of the projection it made.
    fn merged(lists: &[Vec<u32>], threads: usize) -> (u64, GraphFacts, GraphFacts) {
        let (out, inn) = encoded(lists);
        let out_index = AdjacencyIndex::parse(&out.index).expect("an index");
        let in_index = AdjacencyIndex::parse(&inn.index).expect("an index");
        let a = Adjacency::new(&out_index, &out.data).expect("the out-lists");
        let b = Adjacency::new(&in_index, &inn.data).expect("the in-lists");
        let g = facts(&a, &b);
        let (peak, built) = peak(threads, |memory| {
            let both = project(&a, &b, memory).expect("the projection");
            let index = both.adjacency().expect("its lists").index().clone();
            (index.entries(), index.data_bytes())
        });
        let both = GraphFacts {
            entries: built.0,
            data_bytes: built.1,
            ..g.clone()
        };
        (peak, g, both)
    }

    /// The counted work of the in-lists' build is what its reservations reach, to the
    /// byte, where the data part is known and the encoding holds the most: the source of
    /// truth is the budget's peak.
    #[test]
    fn the_in_lists_build_reserves_its_counted_peak() {
        let (out, inn) = encoded(&hub(1 << 18, 4));
        let out_index = AdjacencyIndex::parse(&out.index).expect("an index");
        let in_index = AdjacencyIndex::parse(&inn.index).expect("an index");
        let a = Adjacency::new(&out_index, &out.data).expect("the out-lists");
        let b = Adjacency::new(&in_index, &inn.data).expect("the in-lists");
        let g = facts(&a, &b);
        let (peak, built) = peak(1, |memory| transpose(&a, memory).map(|e| e.held()));
        let work = in_lists_work(&g, 1);
        assert_eq!(peak, work.peak, "{work:?}");
        assert!(built.expect("built") <= work.held, "{work:?}");
    }

    /// The merge's counted work, on the counts of the projection it made, is what its
    /// reservations reach, to the byte, where one node has both the longest out-list and
    /// the longest in-list: the source of truth is the budget's peak.
    #[test]
    fn the_projection_build_reserves_its_counted_peak() {
        let (peak, g, both) = merged(&hub(1 << 15, 4), 1);
        let n = u64::from(g.nodes);
        assert_eq!(peak, merging(n, &both, union_buffers(&g, 1)));
    }

    /// The merge's tasks on several threads each hold their lists at once: on a graph
    /// where every node has the longest lists and there are 64 tasks, the merge on four
    /// threads holds more than on one, and no more than its counted work on four.
    #[test]
    fn the_projection_build_counts_the_lists_of_each_thread() {
        let lists = circle(u32::try_from(64 * MERGE_GRAIN).expect("nodes"), 8);
        let (peak, g, both) = merged(&lists, 4);
        let n = u64::from(g.nodes);
        assert!(peak <= merging(n, &both, union_buffers(&g, 4)));
        assert!(peak > merging(n, &both, union_buffers(&g, 1)));
    }
}
