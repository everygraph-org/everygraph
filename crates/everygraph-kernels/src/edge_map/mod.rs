// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The edge-map framework (ADR 0012). A kernel body is written once, as a closure over
//! one node and its list. It runs over every [`Source`]: raw arrays, the compressed
//! format in the heap, memory-mapped or streamed, and filtered views of either. It runs
//! in many short calls.
//!
//! # Drivers
//!
//! A [`EdgeMap`] binds a source to the work partition and to a pool of per-worker readers.
//! Its drivers call the body:
//!
//! - [`EdgeMap::scan`] calls it for every node that passes a filter, with the node's list
//!   (pull, scan-shaped). Lists are decoded or read in batches of about
//!   [`Settings::batch_entries`] entries before the body runs on them. A compressed
//!   source decodes only the records of the nodes that pass.
//! - [`EdgeMap::vertices`] calls it for every node, with its degree, without its list.
//! - [`EdgeMap::scan_until`] is a scan whose body reads each list from its start, in
//!   pieces, and may stop early (bottom-up BFS stops at the first parent). A compressed
//!   source then decodes a prefix of each list, and the rest only when the body asks.
//! - [`EdgeMap::frontier`] calls it for the nodes of a frontier, with their lists, by random
//!   access (push, traversal-shaped). Consecutive nodes are decoded together. If
//!   [`Settings::prefetch`] is set, the frontier's byte ranges are advised first.
//!   [`EdgeMap::frontier_serial_with`] runs on the calling thread. `EdgeMap::frontier_set`
//!   reads the frontier straight from a [`NodeSet`], in tasks cut by its marked words;
//!   `EdgeMap::push_set` may also cut a long list into parts that run in parallel, for
//!   bodies whose updates commute.
//!
//! The body of a scan receives a [`Row`]: the node, its list, and the list's first entry,
//! which indexes per-entry columns (weights) with [`Row::entries`]. It receives a
//! [`Worker`] too: the kernel's per-worker scratch ([`EdgeMap::scan_with`]), and random
//! access to the list of another node ([`ListAccess::get`]).
//!
//! The body writes per-node outputs through `out`, any [`Split`]: a `&mut [T]` of one
//! value per node, or a tuple of them. Each task gets the part of `out` for its own
//! nodes, indexed from 0, so the writes need no atomics. A body returns `()`, or
//! [`ControlFlow<Error>`] if it can fail ([`Flow`]): an error stops the pass, and the
//! driver returns it.
//!
//! # Frontiers and buckets
//!
//! Above the drivers, the frontier layer holds the loops of the frontier kernels:
//!
//! - a [`Frontier`] holds the nodes of a round in a node set and collects those of the
//!   next in another; [`Frontier::rounds`] runs a round and swaps the two, while the
//!   rounds have nodes;
//! - a [`Traversal`] takes steps that push along out-lists or pull along in-lists, as
//!   the frontier's size favours, for kernels whose answer is the same either way;
//! - [`Buckets`] order nodes by an integer key that goes down (peeling, bucketed
//!   shortest paths), and [`Buckets::pop`] makes the nodes of the smallest key a
//!   frontier.
//!
//! [`NodeCells::unite`] is the union-find of the kernels that join components.
//!
//! # Nodes
//!
//! A plan exists only inside [`EdgeMap::with`]. Its node ids are [`Node`]s of its own
//! brand. Every list is checked to be in range when it is decoded or read. Per-node state
//! made from the plan ([`PerNode`], [`NodeCells`], [`NodeSet`]) is indexed by these nodes
//! without bounds checks. Module `node` gives the proof.
//!
//! # Determinism
//!
//! Every driver returns a reduction: a [`Reduce`] value that the body adds to through
//! `&mut A`. The result does not depend on the thread count, the chunk size, the batch
//! size or the source (ADR 0014):
//!
//! - **Reduction blocks.** The nodes are cut into fixed blocks of at most
//!   [`EdgeMap::block_nodes`] nodes, which end early past the entries of four times that
//!   many nodes of average degree: a function of the graph's offsets alone, the same for every source.
//!   One worker adds the values of one block in node order, from [`Reduce::ZERO`]. The
//!   calling thread then adds the blocks' values in block order. A parallel task holds
//!   whole blocks (about [`Settings::chunk_entries`] entries). So no reduction follows a
//!   task, a batch or a thread, and a block of hubs is no longer than its share of the
//!   entries and one list (GBBS and Ligra cut their tasks by edges too).
//! - **Frontiers.** [`EdgeMap::frontier`] cuts the frontier into groups of
//!   [`FRONTIER_GRAIN`] nodes, and each group into runs of about [`RUN_ENTRIES`] entries
//!   by the degrees of its nodes. `EdgeMap::frontier_set` cuts a set into tasks of
//!   `TASK_WORDS` marked words, each a frontier of its own. `EdgeMap::push_set` also makes
//!   a list of more than [`PART_ENTRIES`] entries a run of its own, read after the
//!   tasks, cut into parts at multiples of [`PART_ENTRIES`]. The cuts depend on the
//!   frontier and the degrees alone; the values of parts, runs, groups and tasks add in
//!   frontier order, the long lists of `EdgeMap::push_set` last.
//! - **Outputs.** The one task that owns a node writes its outputs.
//! - **Lists are whole**, except in the parts of `EdgeMap::push_set` and the pieces of
//!   [`EdgeMap::scan_until`]. A batch, a read buffer or a task never cuts a list. So a
//!   node's own sum over its list runs in one call of the body.
//! - **Floats.** A body's own sums start from `+0.0`; `Iterator::sum` starts from
//!   `-0.0`. A body with several lanes (the four of the `PageRank` gather)
//!   fixes their number in its code, not by target feature. No result goes through
//!   `f64::max`, which may return either zero. A pull and a push form of one kernel add
//!   in different orders, so they are not interchangeable.
//! - **Global scalars** (a dangling mass, a residual, a total) reduce into
//!   [`ExactSum`]: its value does not depend on how the values are grouped, so it does
//!   not rely on the reduction blocks either (`docs/spec/numerics.md`, R6).
//!   No float reduces through the blocks: there is no [`Reduce`] for `f32` or `f64`.
//!   The blocks are a choice of this version, cut by node count; integers and
//!   [`ExactSum`] give the same value however they are cut (ADR 0014).
//! - **Views.** A [`View`] hands out the same lists, in the same ids, as a mask and
//!   materialized, so the two forms share their blocks too.
//!
//! Shared state that bodies change (atomics, [`NodeCells`]) is the kernel's affair. The
//! kernels of [`crate::proof`] give results that do not depend on the order in which racing
//! updates land.
//!
//! # Work counters
//!
//! [`EdgeMap::work`] counts the lists and entries that the drivers and [`ListAccess::get`]
//! handed to bodies. The counts depend only on the graph, the kernel and its filters,
//! if the filters read only state that is fixed during the step (BFS: a node's own
//! depth). A filter that reads state other tasks change (Afforest's giant component)
//! makes the counts vary, as the work does.
//!
//! # Memory
//!
//! The readers' buffers, the blocks' partial values, a frontier's runs and results, and
//! the copies and parts of its long lists are reserved against the plan's [`Memory`], and
//! a reader frees a buffer that a long list grew when it goes back to the pool. Two
//! things are bounded instead (ADR 0035, decision 1). A scan has at most 4,096 tasks
//! (`MAX_TASKS`): their list and a scan's pieces stay below 1 MiB, within the process's
//! part of the reserve. The pools of readers and of scratch values hold a value for
//! each worker that runs a task, of at most 16 KiB (`MAX_POOLED`, checked when a driver
//! is compiled), and at most three such values a worker while a pool grows: within the
//! thread's part of the reserve (`docs/ux-contract.md` P-21). A value's own buffers are
//! reserved, as a reader's are. This holds while no body starts parallel work: a worker
//! that waits for it could take a task of the same driver, and a second value.
//!
//! # `unsafe`
//!
//! This is the crate's `unsafe` module (CONTRIBUTING.md, "`unsafe`"). The brand and the
//! unchecked indexing are in `node.rs`. The drivers here turn the lists that a [`Source`]
//! guarantees into nodes. The sources state the guarantee in their `unsafe impl`: `Raw`
//! hands out slices of the arrays it checked once, borrowed or owned; `Compressed` the
//! lists of its decode batch, checked after each decode; a `View` each filtered list
//! from its reader's buffer, checked after it is written, or its `Raw` copy.
//!
//! Why safe code is not enough: kernels index per-node state with the targets of lists
//! many times per entry, and the compiler cannot see that they are in range. Each
//! source checks its lists once, in the memory it hands them out from, and a `Node<'g>`
//! carries the proof (a generative lifetime brand, as in `GhostCell`). The bounds checks
//! cost up to a third of the time of WCC (`docs/FINDINGS.md`, "Constants of the code").
//! `Raw` over a memory map relies also on the invariant of `everygraph-io`'s `src/sys/`:
//! no writer changes a mapped file.
//!
//! Miri test: `MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-ignore-leaks" cargo +nightly miri
//! test -p everygraph-kernels --lib edge_map::`, and `everygraph-memtest`'s `--test
//! readers` (the readers' heap against their reservations, on threads). The unit tests
//! drive `scan`, `scan_until`, `frontier`, `frontier_set`, `push_set`, `vertices` and
//! random access over `Raw` (borrowed, and owned in parts), `Compressed` (in memory,
//! and streamed in windows) and `View` (as a mask, and materialized) built in memory,
//! with a corrupt list. The brand's `compile_fail` doc tests run on nightly (`cargo +nightly test -p
//! everygraph-kernels --doc`), which checks their error code.
//!
//! [`ControlFlow<Error>`]: std::ops::ControlFlow
//! [`ExactSum`]: everygraph_core::ExactSum

#![allow(unsafe_code)]

mod body;
mod buckets;
mod compressed;
mod error;
mod frontier;
mod node;
mod push;
mod reduce;
mod scan;
mod source;
mod view;

use std::fmt;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

pub(crate) use everygraph_core::index as ix;
use everygraph_core::{Memory, NodeArray, SegVec};

pub use body::{Flow, ListAccess, Row, Worker, all};
pub use buckets::Buckets;
pub use compressed::{Compressed, CompressedReader};
pub use error::Error;
pub(crate) use frontier::traversal_tasks;
pub use frontier::{Frontier, Traversal};
pub use node::{Node, NodeCells, NodeList, NodeSet, PerNode, ids};
pub use reduce::{Reduce, Split, Traversed};
pub use source::{Raw, Source};
pub use view::{View, ViewForm, ViewReader};

use node::Brand;

/// Nodes of a frontier per group of [`EdgeMap::frontier`]: a group is cut into runs by
/// entries, and the frontier's partial reductions are taken over its runs.
pub const FRONTIER_GRAIN: usize = GRAIN.get();
const GRAIN: NonZeroUsize = NonZeroUsize::new(256).expect("non-zero");

/// The most that the tasks of the passes over `sets` node sets of the `nodes` nodes of a
/// graph hold, under "node set tasks": the list of tasks each set keeps (a start and a
/// sum per `TASK_WORDS` words of the set, and one more), and the values of the tasks of
/// one call of `EdgeMap::frontier_set` or `EdgeMap::push_set` with a sum of type `A`.
#[must_use]
pub fn set_tasks_bytes<A>(nodes: u32, sets: u64) -> u64 {
    sets * NodeSet::task_list_bytes(nodes)
        + NodeSet::task_bytes(nodes, size_of::<(Result<A, Error>, u64)>())
}

/// Entries of a frontier run, about: a run of [`EdgeMap::frontier`] ends before the node
/// that would take it past this many entries (a node counts its degree plus one). A run
/// is one task, so a body that does little per entry keeps the work per task of a group
/// of [`FRONTIER_GRAIN`] nodes of degree up to 127: a fork costs more than such a body
/// (`docs/FINDINGS.md`, "Constants of the code").
pub const RUN_ENTRIES: usize = 1 << 15;

/// Entries of a part of a long list: `EdgeMap::push_set` cuts a list of more entries into
/// parts at multiples of it. `PASGAL` cuts lists at 1,024 entries, Parallel-KCore at 128.
/// Under Miri 64, so that a test graph
/// small enough to interpret still has lists of several parts.
pub const PART_ENTRIES: usize = PART.get();
const PART: NonZeroUsize = NonZeroUsize::new(if cfg!(miri) { 64 } else { 1024 }).expect("non-zero");

/// Entries of the first piece of a list in [`EdgeMap::scan_until`], or all of them if the
/// list is shorter. A multiple of four, the codec's group of words.
pub const PREFIX: usize = 16;

/// Most tasks of a scan. A task holds about [`Settings::chunk_entries`] entries, or a
/// share of the entries large enough that the tasks are no more than this: the task
/// list (8 bytes a task) and a scan's pieces (`EdgeMap::run`, about 100 bytes a task)
/// then hold less than 1 MiB on every graph. Below 2^28 entries no graph has more tasks
/// than this at the default chunk; at 256 threads each still has 16 tasks.
const MAX_TASKS: u32 = 1 << 12;

/// Most bytes of a value in a pool of readers or of scratch values (module
/// documentation, "Memory").
const MAX_POOLED: usize = 16 << 10;

/// Fewest nodes in a full reduction block.
const MIN_BLOCK: u32 = 64;
/// Most nodes in a reduction block.
const MAX_BLOCK: u32 = 4096;
/// About this many full blocks per graph, between the two bounds.
const BLOCKS: u32 = 4096;
/// A reduction block ends early past the entries of this many full blocks of nodes of
/// average degree. Higher ends fewer blocks early: each block costs its start, a seek of
/// the source and a partial value. 4 keeps a block of hubs short on the graphs
/// measured.
const HUB_BLOCKS: u32 = 4;

/// Entries of the long lists that `EdgeMap::push_set` holds copied out at a time, if the
/// longest list of the frontier is shorter: 256 KiB of nodes.
pub(crate) const WAVE: usize = 1 << 16;

/// What a kernel meets when state is cut into segments: only on wasm32, for an array
/// above 1 GiB (ADR 0002), which the planner refuses first.
pub(super) const SEGMENTS: Error = Error::Invalid(
    "state of more than one segment: on this target an array above 1 GiB is cut into \
     segments, which the kernels do not read",
);

/// An array whose values may be in one segment: a [`NodeArray`], or a [`SegVec`].
pub trait Segmented {
    /// The values.
    type Item;
    /// The values as one slice, if they are in one segment.
    fn whole(&self) -> Option<&[Self::Item]>;
    /// The values as one mutable slice, if they are in one segment.
    fn whole_mut(&mut self) -> Option<&mut [Self::Item]>;
}

impl<T> Segmented for NodeArray<T> {
    type Item = T;
    fn whole(&self) -> Option<&[T]> {
        self.as_slice()
    }
    fn whole_mut(&mut self) -> Option<&mut [T]> {
        self.as_mut_slice()
    }
}

impl<T: Copy> Segmented for SegVec<T> {
    type Item = T;
    fn whole(&self) -> Option<&[T]> {
        self.as_slice()
    }
    fn whole_mut(&mut self) -> Option<&mut [T]> {
        self.as_mut_slice()
    }
}

/// The values of `v` as one slice, as the drivers take per-node state. An array is
/// always one slice on 64-bit targets (ADR 0002).
///
/// # Errors
///
/// [`Error::Invalid`] if `v` has more than one segment: on wasm32, above 1 GiB.
pub fn one_segment<V: Segmented>(v: &V) -> Result<&[V::Item], Error> {
    v.whole().ok_or(SEGMENTS)
}

/// As [`one_segment`], mutable.
///
/// # Errors
///
/// As [`one_segment`].
pub fn one_segment_mut<V: Segmented>(v: &mut V) -> Result<&mut [V::Item], Error> {
    v.whole_mut().ok_or(SEGMENTS)
}

/// How a [`EdgeMap`] cuts and reads. None of it changes a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Entries per parallel task, about. A task is at least one reduction block, and a
    /// scan has at most 4,096 tasks: on a graph of more entries, a task holds more.
    pub chunk_entries: u64,
    /// Entries per decoded or read batch, about. A batch holds at least one list.
    pub batch_entries: usize,
    /// Advise the source of a frontier's byte ranges before it reads them: for cold or
    /// out-of-core storage. On a warm memory map it costs system calls for nothing.
    pub prefetch: bool,
    /// Run the tasks of every second scan in reverse order. Tasks run in any order
    /// already, so results do not change. On a stream larger than the page cache, the
    /// next scan then starts with the pages the last one read last, which are still
    /// cached (Grafu's "elevator" order, ASPLOS 2024).
    pub alternate: bool,
}

impl Default for Settings {
    /// Tasks of 2^16 entries and batches of 8,192 entries (`docs/FINDINGS.md`, "Storage
    /// and node orders"); no prefetch; scans in node order.
    fn default() -> Self {
        Self {
            chunk_entries: 1 << 16,
            batch_entries: 8192,
            prefetch: false,
            alternate: false,
        }
    }
}

/// A reader of the pool, and the second reader for [`ListAccess::get`].
struct Slot<R> {
    reader: R,
    side: Option<R>,
}

/// A source with its work partition and its pool of readers: what the drivers run on.
/// Made by [`EdgeMap::with`]; `'g` is its brand (see [`Node`]).
pub struct EdgeMap<'s, 'g, S: Source> {
    source: &'s S,
    brand: Brand<'g>,
    block: u32,
    /// The most entries of a reduction block before its last list.
    block_entries: u64,
    /// The first node of each reduction block, then the node count: made by the first
    /// driver call, so that a call reads no offset to find its blocks.
    starts: OnceLock<NodeArray<u32>>,
    /// The first node and the first reduction block of each parallel task, in order,
    /// then the node count and the block count: a task holds whole blocks.
    tasks: Vec<(u32, u32)>,
    batch: usize,
    /// Lists per call of a reader, at most: a block, or a frontier run.
    lists: usize,
    prefetch: bool,
    alternate: bool,
    /// Scans run so far: [`EdgeMap::scans`], and [`Settings::alternate`].
    scans: AtomicU64,
    /// Readers that no task holds. A task takes one or makes one, and gives it back.
    pool: Mutex<Vec<Slot<S::Reader>>>,
    memory: Memory,
    /// [`Traversed`]: lists, entries.
    work: [AtomicU64; 2],
}

impl<S: Source> fmt::Debug for EdgeMap<'_, '_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("nodes", &self.source.nodes())
            .field("block", &self.block)
            .field("tasks", &(self.tasks.len() - 1))
            .field("batch", &self.batch)
            .finish_non_exhaustive()
    }
}

/// The most nodes in a reduction block of a graph of `n` nodes: about 4096 blocks of
/// that many, a power of two between 64 and 4096.
#[must_use]
pub fn block_nodes(n: u32) -> u32 {
    n.div_ceil(BLOCKS)
        .next_power_of_two()
        .clamp(MIN_BLOCK, MAX_BLOCK)
}

/// The most reduction blocks of a graph of `n` nodes, `⌈n / b⌉ + ⌈n / 4b⌉ − 1` for blocks
/// of at most `b` nodes ([`block_nodes`]), so at most `1.25 · ⌈n / b⌉`. Besides the last,
/// a block ends after `b` nodes, at most `⌊(n − 1) / b⌋` such blocks, or past
/// `4 · b · m / n` of the `m` entries, fewer than `n / 4b` such blocks. A driver call
/// holds one partial value per block.
#[must_use]
pub fn blocks(n: u32) -> u32 {
    let b = block_nodes(n);
    (n.div_ceil(b) + n.div_ceil(HUB_BLOCKS * b)).saturating_sub(1)
}

/// The most entries of a reduction block of `source` before its last list: those of
/// [`HUB_BLOCKS`] times [`block_nodes`] nodes of average degree.
fn block_entries(source: &impl Source) -> u64 {
    let n = source.nodes();
    let entries =
        u128::from(source.entries()) * u128::from(block_nodes(n)) * u128::from(HUB_BLOCKS);
    u64::try_from(entries.div_ceil(u128::from(n.max(1)))).unwrap_or(u64::MAX)
}

/// The end of the reduction block of `source` that starts at node `start`, whose list
/// starts at entry `at`, and the entry the end's list starts at. The block ends after
/// `block` nodes, or after the node whose list takes it past `most` entries, whichever
/// comes first. So a block of nodes of average degree holds them all, and a block of
/// hubs ends early. Counts of the index only: the blocks are the same for every source
/// of the graph.
fn block_end(source: &impl Source, block: u32, most: u64, start: u32, at: u64) -> (u32, u64) {
    let cap = start.saturating_add(block).min(source.nodes());
    let limit = at.saturating_add(most);
    let to = source.entry_offset(cap);
    if to <= limit {
        return (cap, to);
    }
    // The first node after `start` whose list starts past `limit`, by bisection: offsets
    // do not fall.
    let (mut lo, mut hi) = (start + 1, cap);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if source.entry_offset(mid) > limit {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    (
        lo,
        if lo == cap {
            to
        } else {
            source.entry_offset(lo)
        },
    )
}

/// Takes a value from `pool`, or makes one.
/// A value of no size (no scratch, the reader of [`Raw`]) is made, not pooled: frontier
/// runs are short, and every worker would take the one lock.
fn take<T>(pool: &Mutex<Vec<T>>, make: impl FnOnce() -> T) -> T {
    if size_of::<T>() == 0 {
        return make();
    }
    let taken = pool.lock().unwrap_or_else(PoisonError::into_inner).pop();
    taken.unwrap_or_else(make)
}

/// Gives a value back to `pool`.
fn give<T>(pool: &Mutex<Vec<T>>, value: T) {
    const {
        assert!(
            size_of::<T>() <= MAX_POOLED,
            "a pooled value above MAX_POOLED"
        );
    };
    if size_of::<T>() == 0 {
        return;
    }
    pool.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(value);
}

impl<'s, S: Source> EdgeMap<'s, '_, S> {
    /// Cuts `source` into tasks and calls `f` with the plan. Readers are made when they
    /// are first needed, each reserved against `memory`.
    ///
    /// The plan, and every [`Node`] and per-node state made from it, exist only inside
    /// `f`. Their brand `'g` is new for each call, so the nodes of one plan cannot index
    /// the state of another. This compiles, inside one plan:
    ///
    /// ```
    /// # use std::sync::Mutex;
    /// # use std::sync::atomic::Ordering::Relaxed;
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, NodeList, Raw, Settings};
    /// # let (offsets, targets, values) = ([0_u64, 0], [0_u32; 0], [1.0_f64]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// # let leak = Mutex::new(None);
    /// let id = EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     let v = a.node(0).unwrap();
    ///     assert_eq!(a.per_node(&values).unwrap()[v], 1.0);
    ///     assert!(a.node_set(&m).unwrap().insert(v));
    ///     a.node_cells(&m).unwrap().store(v, v, Relaxed);
    ///     let mut list = NodeList::new(&m);
    ///     list.push(v).unwrap();
    ///     a.frontier(list.as_slice().unwrap(), |(): &mut (), _, _| ()).unwrap();
    ///     *leak.lock().unwrap() = Some(v.get());
    ///     v.get()
    /// });
    /// # assert_eq!(id, 0);
    /// ```
    ///
    /// Each of the following uses a node of plan `a` in plan `b`, or outside its plan,
    /// and does not compile:
    ///
    /// ```compile_fail,E0521
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    /// # let (offsets, targets, values) = ([0_u64, 0], [0_u32; 0], [1.0_f64]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     let v = a.node(0).unwrap();
    ///     EdgeMap::with(&csr, &m, Settings::default(), |b| {
    ///         let _ = b.per_node(&values).unwrap()[v];
    ///     });
    /// });
    /// ```
    ///
    /// ```compile_fail,E0521
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     let v = a.node(0).unwrap();
    ///     EdgeMap::with(&csr, &m, Settings::default(), |b| {
    ///         b.node_set(&m).unwrap().insert(v);
    ///     });
    /// });
    /// ```
    ///
    /// ```compile_fail,E0521
    /// # use std::sync::atomic::Ordering::Relaxed;
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     let v = a.node(0).unwrap();
    ///     EdgeMap::with(&csr, &m, Settings::default(), |b| {
    ///         b.node_cells(&m).unwrap().store(v, v, Relaxed);
    ///     });
    /// });
    /// ```
    ///
    /// ```compile_fail,E0521
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{NodeList, EdgeMap, Raw, Settings};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     let mut list = NodeList::new(&m);
    ///     list.push(a.node(0).unwrap()).unwrap();
    ///     EdgeMap::with(&csr, &m, Settings::default(), |b| {
    ///         b.frontier(list.as_slice().unwrap(), |(): &mut (), _, _| ()).unwrap();
    ///     });
    /// });
    /// ```
    ///
    /// ```compile_fail,E0521
    /// # use std::sync::Mutex;
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// # let leak = Mutex::new(None);
    /// EdgeMap::with(&csr, &m, Settings::default(), |a| {
    ///     *leak.lock().unwrap() = Some(a.node(0).unwrap());
    /// });
    /// ```
    ///
    /// ```compile_fail
    /// # use everygraph_core::Memory;
    /// # use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    /// # let (offsets, targets) = ([0_u64, 0], [0_u32; 0]);
    /// # let csr = Raw::new(&offsets, &targets).unwrap();
    /// # let m = Memory::unlimited();
    /// let v = EdgeMap::with(&csr, &m, Settings::default(), |a| a.node(0).unwrap());
    /// ```
    pub fn with<R>(
        source: &'s S,
        memory: &Memory,
        settings: Settings,
        f: impl for<'g> FnOnce(EdgeMap<'s, 'g, S>) -> R,
    ) -> R {
        f(EdgeMap::new(source, memory, settings))
    }

    /// As [`with`](Self::with), with two sources over the same nodes, such as the out-
    /// and the in-adjacency of a directed graph. The two plans share the brand `'g`, so
    /// a node of one indexes the state of the other.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if the two sources do not have the same node count.
    pub fn with_pair<T: Source, R>(
        source: &'s S,
        other: &'s T,
        memory: &Memory,
        settings: Settings,
        f: impl for<'g> FnOnce(EdgeMap<'s, 'g, S>, EdgeMap<'s, 'g, T>) -> R,
    ) -> Result<R, Error> {
        if source.nodes() != other.nodes() {
            return Err(Error::Invalid("two adjacencies with different node counts"));
        }
        Ok(f(
            EdgeMap::new(source, memory, settings),
            EdgeMap::new(other, memory, settings),
        ))
    }
}

impl<'s, 'g, S: Source> EdgeMap<'s, 'g, S> {
    fn new(source: &'s S, memory: &Memory, settings: Settings) -> Self {
        let n = source.nodes();
        let (block, most) = (block_nodes(n), block_entries(source));
        let (mut start, mut at, mut count) = (0, source.entry_offset(0), 0);
        // Every task but the last holds `chunk` entries or more.
        let chunk = settings
            .chunk_entries
            .max((source.entry_offset(n) - at).div_ceil(MAX_TASKS.into()))
            .max(1);
        let mut tasks = Vec::new();
        while start < n {
            tasks.push((start, count));
            let limit = at.saturating_add(chunk);
            loop {
                (start, at) = block_end(source, block, most, start, at);
                count += 1;
                if start == n || at >= limit {
                    break;
                }
            }
        }
        tasks.push((n, count));
        Self {
            source,
            brand: Brand::default(),
            block,
            block_entries: most,
            starts: OnceLock::new(),
            tasks,
            batch: settings.batch_entries.max(1),
            lists: ix(block.into()).max(FRONTIER_GRAIN),
            prefetch: settings.prefetch,
            alternate: settings.alternate,
            scans: AtomicU64::new(0),
            pool: Mutex::new(Vec::new()),
            memory: memory.clone(),
            work: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    /// The source.
    #[must_use]
    pub fn source(&self) -> &'s S {
        self.source
    }

    /// Number of nodes.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.source.nodes()
    }

    /// The most nodes in a reduction block, a function of the node count alone.
    #[must_use]
    pub fn block_nodes(&self) -> u32 {
        self.block
    }

    /// The number of reduction blocks.
    pub(crate) fn block_count(&self) -> u32 {
        self.tasks.last().map_or(0, |t| t.1)
    }

    /// What the drivers and [`ListAccess::get`] handed to bodies so far (module
    /// documentation, "Work counters").
    #[must_use]
    pub fn work(&self) -> Traversed {
        Traversed {
            lists: self.work[0].load(Ordering::Relaxed),
            entries: self.work[1].load(Ordering::Relaxed),
        }
    }

    /// The scans run so far: the passes over the lists, of every node or of those that
    /// pass a filter. A frontier is not a scan.
    #[must_use]
    pub fn scans(&self) -> u64 {
        self.scans.load(Ordering::Relaxed)
    }

    fn count(&self, work: Traversed) {
        self.work[0].fetch_add(work.lists, Ordering::Relaxed);
        self.work[1].fetch_add(work.entries, Ordering::Relaxed);
    }

    /// Node `id`, if it is one.
    #[must_use]
    pub fn node(&self, id: u32) -> Option<Node<'g>> {
        // SAFETY: `id` is below the node count, checked here.
        (id < self.nodes()).then(|| unsafe { Node::new_unchecked(id) })
    }

    /// The degree of `v`.
    #[must_use]
    pub fn degree(&self, v: Node<'g>) -> u32 {
        self.source.degree(v.get())
    }

    /// `values`, one per node, indexed by the plan's nodes without bounds checks.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if `values` is shorter than the node count.
    pub fn per_node<'a, T>(&self, values: &'a [T]) -> Result<PerNode<'a, 'g, T>, Error> {
        PerNode::new(values, self.nodes())
            .ok_or(Error::Invalid("per-node values: fewer than the nodes"))
    }

    /// Cell `v` holding `v`, for every node: a union-find's parents.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the cells do not fit in the budget.
    pub fn node_cells(&self, memory: &Memory) -> Result<NodeCells<'g>, Error> {
        NodeCells::identity(memory, self.nodes())
    }

    /// An empty list with room for every node of the plan, so that it holds any set of
    /// them without growing: a frontier.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the list does not fit in the budget.
    pub fn node_list(&self, memory: &Memory) -> Result<NodeList<'g>, Error> {
        NodeList::with_room(memory, "node list", self.nodes())
    }

    /// The empty set of the plan's nodes.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the set does not fit in the budget.
    pub fn node_set(&self, memory: &Memory) -> Result<NodeSet<'g>, Error> {
        NodeSet::empty(memory, self.nodes())
    }

    fn new_reader(&self) -> Result<S::Reader, Error> {
        self.source.reader(&self.memory, self.batch, self.lists)
    }

    /// Runs `f` with a slot of the pool, or a new one, and gives it back.
    fn with_slot<R>(
        &self,
        f: impl FnOnce(&mut Slot<S::Reader>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let taken = if size_of::<S::Reader>() == 0 {
            None
        } else {
            self.pool
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop()
        };
        let mut slot = match taken {
            Some(slot) => slot,
            None => Slot {
                reader: self.new_reader()?,
                side: None,
            },
        };
        let result = f(&mut slot);
        self.source.idle(&mut slot.reader);
        if let Some(side) = &mut slot.side {
            self.source.idle(side);
        }
        if size_of::<S::Reader>() != 0 {
            give(&self.pool, slot);
        }
        result
    }

    /// The first node and the first reduction block of each task of a scan, then the
    /// node count and the block count.
    pub(crate) fn tasks(&self) -> &[(u32, u32)] {
        &self.tasks
    }

    /// The first node of each reduction block, then the node count: `block_count() + 1`
    /// values, found once per plan and held in its ledger until the plan ends.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if they do not fit in the budget.
    pub(crate) fn block_starts(&self) -> Result<&[u32], Error> {
        if let Some(starts) = self.starts.get() {
            return one_segment(starts);
        }
        let n = self.nodes();
        let len = ix(self.block_count().into()) + 1;
        let mut starts = NodeArray::try_from_fn(&self.memory, "edge-map block starts", len, |_| 0)?;
        let (mut start, mut at) = (0, self.source.entry_offset(0));
        for s in &mut one_segment_mut(&mut starts)?[1..] {
            (start, at) = block_end(self.source, self.block, self.block_entries, start, at);
            *s = start;
        }
        debug_assert_eq!(start, n, "the blocks cover the nodes");
        one_segment(self.starts.get_or_init(|| starts))
    }
}

/// The nodes of the blocks that `starts` begins, which ends with the end of the last.
fn span(starts: &[u32]) -> Range<u32> {
    starts[0]..starts[starts.len() - 1]
}

/// The blocks that `starts` begins, which ends with the end of the last.
fn ranges(starts: &[u32]) -> impl Iterator<Item = Range<u32>> + '_ {
    starts.windows(2).map(|w| w[0]..w[1])
}

#[cfg(test)]
mod tests;
