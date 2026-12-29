// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Node ids that are known to be in range, and the per-node state they index without
//! bounds checks: [`Node`], [`PerNode`], [`NodeCells`], [`NodeSet`], [`NodeList`].
//!
//! # Why `unsafe`
//!
//! Every list a [`Source`](super::Source) hands out is checked to name only nodes below
//! the node count. Kernels then index per-node arrays with those targets many times per
//! entry, and the compiler cannot see that the targets are in range. The bounds checks
//! cost up to a third of the time of WCC (`docs/FINDINGS.md`, "Constants of the code").
//! So the proof that a target is in range is carried in its type, and indexing with it
//! skips the check.
//!
//! # The proof
//!
//! A [`EdgeMap`](super::EdgeMap) exists only inside [`EdgeMap::with`](super::EdgeMap::with). That
//! call gives the plan a new lifetime `'g`. The lifetime is invariant, and no other plan
//! has it (a generative brand, as in `GhostCell`). Only that plan makes a `Node<'g>`:
//! from a checked list, from a checked id ([`EdgeMap::node`](super::EdgeMap::node)), or from a
//! range of its nodes. So the id of a `Node<'g>` is below the plan's node count `n`.
//!
//! - A `PerNode<'_, 'g, T>` holds at least `n` values.
//! - A `NodeCells<'g>` holds exactly `n` cells in one segment, and each cell holds a
//!   `Node<'g>`.
//! - A `NodeSet<'g>` has a bit for each of the `n` nodes, in one segment.
//!
//! So indexing one of them with a `Node<'g>` is in bounds. A node of another plan has
//! another brand, and the code does not compile.

use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Index, Range};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use everygraph_core::{Memory, MemoryKind, NodeArray, SegVec, par};

use super::{Error, SEGMENTS, ix};

/// The brand: an invariant lifetime.
pub(crate) type Brand<'g> = PhantomData<fn(&'g ()) -> &'g ()>;

/// Words or cells per task when state is made, cleared or listed in parallel.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 12).expect("non-zero");

/// A node of the graph of one [`EdgeMap`](super::EdgeMap): an id below its node count.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Node<'g> {
    id: u32,
    brand: Brand<'g>,
}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.id.fmt(f)
    }
}

impl<'g> Node<'g> {
    /// A node of the plan of brand `'g`.
    ///
    /// # Safety
    ///
    /// `id` is below the node count of that plan.
    pub(crate) const unsafe fn new_unchecked(id: u32) -> Self {
        Self {
            id,
            brand: PhantomData,
        }
    }

    /// The id.
    #[inline]
    #[must_use]
    pub const fn get(self) -> u32 {
        self.id
    }

    /// The id as an index into memory.
    #[inline]
    #[must_use]
    pub fn index(self) -> usize {
        ix(self.id.into())
    }
}

/// The nodes `range` of the plan of brand `'g`.
///
/// # Safety
///
/// `range.end` is at most that plan's node count.
pub(crate) unsafe fn node_range<'g>(range: Range<u32>) -> impl Iterator<Item = Node<'g>> {
    // SAFETY: every id of the range is below its end, which the caller bounds by `n`.
    range.map(|id| unsafe { Node::new_unchecked(id) })
}

/// A range of indices below a node count, as node ids.
fn range_u32(r: Range<usize>) -> Range<u32> {
    let id = |x| u32::try_from(x).expect("below a node count");
    id(r.start)..id(r.end)
}

/// `list` as nodes of the plan of brand `'g`.
///
/// # Safety
///
/// Every element of `list` is below that plan's node count.
#[inline]
pub(crate) unsafe fn as_nodes<'a, 'g>(list: &'a [u32]) -> &'a [Node<'g>] {
    // SAFETY: `Node` is `repr(transparent)` over `u32` (its other field is a
    // zero-sized `PhantomData`), so the two slices have the same layout; the caller
    // guarantees the invariant of every element.
    unsafe { std::slice::from_raw_parts(list.as_ptr().cast::<Node<'g>>(), list.len()) }
}

/// The ids of `nodes`.
#[must_use]
pub fn ids<'a>(nodes: &'a [Node<'_>]) -> &'a [u32] {
    // SAFETY: the same layout, as in `as_nodes`; a `u32` has no invariant.
    unsafe { std::slice::from_raw_parts(nodes.as_ptr().cast::<u32>(), nodes.len()) }
}

/// Per-node values of the plan of brand `'g`: a slice of at least its node count,
/// indexed by its nodes without bounds checks. Made by
/// [`EdgeMap::per_node`](super::EdgeMap::per_node).
pub struct PerNode<'a, 'g, T> {
    values: &'a [T],
    brand: Brand<'g>,
}

impl<T> Clone for PerNode<'_, '_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for PerNode<'_, '_, T> {}

impl<T> fmt::Debug for PerNode<'_, '_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PerNode")
            .field("len", &self.values.len())
            .finish()
    }
}

impl<'a, 'g, T> PerNode<'a, 'g, T> {
    /// `values` for the plan of brand `'g`, whose node count is `n`; `None` if it is
    /// shorter than `n`. Callers pass the plan's own count.
    pub(crate) fn new(values: &'a [T], n: u32) -> Option<Self> {
        (values.len() as u64 >= u64::from(n)).then_some(Self {
            values,
            brand: PhantomData,
        })
    }

    /// The values.
    #[must_use]
    pub fn as_slice(&self) -> &'a [T] {
        self.values
    }
}

impl<'g, T> Index<Node<'g>> for PerNode<'_, 'g, T> {
    type Output = T;

    #[inline]
    fn index(&self, v: Node<'g>) -> &T {
        // SAFETY: `v` is below the plan's node count (`Node`'s invariant), which is at
        // most `values.len()` (checked in `new`).
        unsafe { self.values.get_unchecked(v.index()) }
    }
}

/// One atomic cell per node of the plan of brand `'g`, each holding a node of that
/// plan: parents of a union-find, for example. Loading a cell gives a [`Node`], so the
/// value can index again without a check. A view over a [`NodeArray`], which holds the
/// cells and their reservation.
pub struct NodeCells<'g> {
    /// One atomic per node, in one segment (`identity`). Every value is a `Node<'g>`.
    cells: NodeArray<AtomicU32>,
    brand: Brand<'g>,
}

impl fmt::Debug for NodeCells<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeCells")
            .field("len", &self.cells.len())
            .finish()
    }
}

impl<'g> NodeCells<'g> {
    /// Cell `v` holding `v`, for the `n` nodes of the plan of brand `'g`, made in
    /// parallel and reserved against `memory`. Callers pass the plan's own count.
    pub(crate) fn identity(memory: &Memory, n: u32) -> Result<Self, Error> {
        let cells = NodeArray::try_from_fn(memory, "node cells", ix(n.into()), |i| {
            AtomicU32::new(u32::try_from(i).expect("below n"))
        })?;
        assert_eq!(cells.len(), ix(n.into()), "one cell per node");
        cells.as_slice().ok_or(SEGMENTS)?;
        Ok(Self {
            cells,
            brand: PhantomData,
        })
    }

    #[inline]
    fn cell(&self, v: Node<'g>) -> &AtomicU32 {
        // SAFETY: the cells are one segment (`identity`), and they do not change after.
        let cells = unsafe { self.cells.as_slice().unwrap_unchecked() };
        // SAFETY: `v` is below the plan's node count (`Node`'s invariant), the number of
        // cells (`identity`).
        unsafe { cells.get_unchecked(v.index()) }
    }

    /// The node in cell `v`.
    #[inline]
    #[must_use]
    pub fn load(&self, v: Node<'g>, order: Ordering) -> Node<'g> {
        // SAFETY: every value ever stored in a cell is a `Node<'g>` (`identity` stores
        // ids below `n`, `store` and `compare_exchange` take nodes), and a load returns
        // one of the values stored in that cell.
        unsafe { Node::new_unchecked(self.cell(v).load(order)) }
    }

    /// Puts `x` in cell `v`.
    #[inline]
    pub fn store(&self, v: Node<'g>, x: Node<'g>, order: Ordering) {
        self.cell(v).store(x.get(), order);
    }

    /// Replaces `current` by `new` in cell `v` if it holds `current`; returns what it
    /// held.
    ///
    /// # Errors
    ///
    /// What cell `v` held instead of `current`.
    #[inline]
    pub fn compare_exchange(
        &self,
        v: Node<'g>,
        current: Node<'g>,
        new: Node<'g>,
        order: Ordering,
    ) -> Result<Node<'g>, Node<'g>> {
        let wrap = |id| {
            // SAFETY: as in `load`: the value was in the cell.
            unsafe { Node::new_unchecked(id) }
        };
        self.cell(v)
            .compare_exchange(current.get(), new.get(), order, Ordering::Relaxed)
            .map(wrap)
            .map_err(wrap)
    }

    /// Joins the sets of `x` and `y` in the union-find whose parents the cells hold:
    /// Rem's algorithm with splicing, lock-free by CAS (Patwary, Blair and Manne, SEA
    /// 2010; `ConnectIt`'s UF-Rem-CAS). A parent only goes down, so a root is the
    /// smallest node of its tree, whatever order concurrent joins land in.
    #[inline]
    pub fn unite(&self, mut x: Node<'g>, mut y: Node<'g>) {
        loop {
            let (mut px, mut py) = (
                self.load(x, Ordering::Relaxed),
                self.load(y, Ordering::Relaxed),
            );
            if px == py {
                return;
            }
            if px < py {
                (x, y, px, py) = (y, x, py, px);
            }
            if x == px {
                if self.compare_exchange(x, x, py, Ordering::Relaxed).is_ok() {
                    return;
                }
            } else {
                let _ = self.compare_exchange(x, px, py, Ordering::Relaxed);
                x = px;
            }
        }
    }

    /// Points every cell at the end of its chain (`v → cell v → …` until a cell holds
    /// itself), in parallel: a union-find's path compression.
    pub fn flatten(&self) {
        par::for_each_range(self.cells.len(), GRAIN, |r| {
            // SAFETY: `r` is within the cells, one per node.
            for v in unsafe { node_range(range_u32(r)) } {
                loop {
                    let p = self.load(v, Ordering::Relaxed);
                    let pp = self.load(p, Ordering::Relaxed);
                    if p == pp {
                        break;
                    }
                    self.store(v, pp, Ordering::Relaxed);
                }
            }
        });
    }

    /// The ids in the cells.
    #[must_use]
    pub(crate) fn into_ids(self) -> NodeArray<AtomicU32> {
        self.cells
    }
}

/// A set of nodes of the plan of brand `'g` that workers add to concurrently: a
/// frontier, the nodes found in a step, a view's mask. Listing it gives its nodes in
/// increasing order, whatever order they were added in.
///
/// Workers add nodes through `&self`; every pass that lists, clears or keeps nodes takes
/// `&mut self`, so it sees every insert that finished before it.
///
/// The set has a bit per node, and marks that say which words of those bits may hold a
/// node. Listing, clearing and the other passes visit only the marks and the marked
/// words: on the calling thread while few words are marked, else in parallel tasks of
/// `TASK_WORDS` marked words each. A pass of more than one task makes the list of the
/// tasks, which takes 12 bytes per `TASK_WORDS` words of the set, from the set's budget
/// under "node set tasks" (`task_list_bytes`); the set keeps it for its later passes.
/// Any set of more than `TASK_WORDS` words may hold one: the light passes cut a set of
/// more than `SPARSE_WORDS` marked words, and `drain_tasks` one of more than
/// `TASK_WORDS` marked words. A light pass whose list does not fit runs on the calling
/// thread; `drain_tasks` then fails. So a set of few nodes costs no pass over `n / 64`
/// words, one of few words no fork-join, and a pass makes no task without a marked word.
pub struct NodeSet<'g> {
    /// One bit per node, in one segment (`empty`); bits from the node count up are
    /// never set.
    words: NodeArray<AtomicU64>,
    /// The words that may hold a node. A word with a node is always marked.
    marks: Marks,
    /// The budget of the set, which also holds the tasks of its passes.
    memory: Memory,
    /// The tasks of its last pass of more than one task: the first word of each, then
    /// the number of words; and a value per task and one more. Made on the first such
    /// pass with room for a task per [`TASK_WORDS`] words and one more, under "node set
    /// tasks", and kept, so a later pass allocates nothing.
    starts: SegVec<u32>,
    sums: SegVec<u64>,
    brand: Brand<'g>,
}

/// Marked words above which the passes over a set run in parallel.
const SPARSE_WORDS: usize = 1 << 10;

/// Marked words of a node set per task of a parallel pass. A road graph's frontier holds
/// a few nodes a word, so a task of `EdgeMap::frontier_set` reads a few hundred lists at
/// most (`docs/FINDINGS.md`, "Constants of the code").
const TASK_WORDS: usize = 32;

/// Tasks per job of the passes that clear, keep, list or add up a set: `8 ×
/// TASK_WORDS` marked words, 2^14 nodes when the words are full. Those passes do little
/// per node: 2^14 nodes a task is faster than 2^18 (`docs/FINDINGS.md`, "Constants of the
/// code").
const PASS_TASKS: NonZeroUsize = NonZeroUsize::new(8).expect("non-zero");

/// The marks of a [`NodeSet`]'s words: a tree of 64-bit words, a level at a time. A bit
/// of level 0 is set when its word of the set gets its first node; a bit of level `i + 1`
/// when its word of level `i` gets its first bit. The top level is one word. So finding
/// the marked words reads the marked words of each level and no other, and a set emptied
/// and filled again in every round of a kernel costs no pass that grows with `n`: a
/// round of two nodes on a path of 2^29 nodes reads a few words, not `n / 2^18`. Marks
/// are cleared all at once.
struct Marks {
    /// The levels, from a bit per word of the set to the one word of the top, then empty
    /// arrays. A word of a level with a bit has its bit in the level above. In the
    /// struct, not on the heap, which the budget does not count.
    levels: [NodeArray<AtomicU64>; LEVELS],
    /// The number of levels that are not empty arrays.
    depth: usize,
}

/// Levels of [`Marks`] at most: 2^32 nodes are 2^26 words, whose marks take 5 levels.
const LEVELS: usize = 5;

/// The positions of the bits of `x`, in increasing order, from `base`.
fn bits(base: usize, mut x: u64) -> impl Iterator<Item = usize> + Clone {
    std::iter::from_fn(move || {
        (x != 0).then(|| {
            let bit = x.trailing_zeros() as usize;
            x &= x - 1;
            base + bit
        })
    })
}

impl Marks {
    /// No marks, for a set of `words` words.
    fn new(memory: &Memory, words: usize) -> Result<Self, Error> {
        let mut lens = [0; LEVELS];
        let (mut len, mut depth) = (words.div_ceil(64), 0);
        loop {
            lens[depth] = len;
            depth += 1;
            if len <= 1 {
                break;
            }
            len = len.div_ceil(64);
        }
        let zeros = |len| -> Result<NodeArray<AtomicU64>, Error> {
            let level = NodeArray::try_from_fn(memory, "node set", len, |_| AtomicU64::new(0))?;
            level.as_slice().ok_or(SEGMENTS)?;
            Ok(level)
        };
        Ok(Self {
            levels: [
                zeros(lens[0])?,
                zeros(lens[1])?,
                zeros(lens[2])?,
                zeros(lens[3])?,
                zeros(lens[4])?,
            ],
            depth,
        })
    }

    /// The levels that are not empty arrays.
    fn levels(&self) -> &[NodeArray<AtomicU64>] {
        &self.levels[..self.depth]
    }

    /// The bits of the words of the set, level 0, in one segment (`new`).
    fn low(&self) -> &[AtomicU64] {
        self.levels[0].as_slice().unwrap_or_default()
    }

    /// Marks word `w`, which got its first node.
    #[inline]
    fn mark(&self, mut w: usize) {
        for level in self.levels() {
            let words = level.as_slice().unwrap_or_default();
            if words[w >> 6].fetch_or(1 << (w & 63), Ordering::Relaxed) != 0 {
                return;
            }
            w >>= 6;
        }
    }

    /// Calls `f` with each word of level 0 that holds a mark, in increasing order, until
    /// `f` breaks: a walk down from the top word that visits only the words with a bit.
    /// `f` returns whether the word still holds a mark; a word of a level above whose
    /// bits all go is emptied as the walk leaves it, one plain store per word that
    /// changes. So only a caller that holds the set mutably may return false. Returns
    /// whether some mark is left, unless `f` broke.
    fn for_each_low(
        &self,
        mut f: impl FnMut(usize) -> ControlFlow<(), bool>,
    ) -> ControlFlow<(), bool> {
        fn down(
            levels: &[NodeArray<AtomicU64>],
            word: usize,
            f: &mut impl FnMut(usize) -> ControlFlow<(), bool>,
        ) -> ControlFlow<(), bool> {
            let (level, below) = levels.split_last().expect("a level");
            let cell = &level.as_slice().unwrap_or_default()[word];
            let x = cell.load(Ordering::Relaxed);
            let (mut left, mut flow) = (x, ControlFlow::Continue(()));
            for w in bits(word * 64, x) {
                let marked = if below.is_empty() {
                    #[cfg(test)]
                    tests::VISITED.set(tests::VISITED.get() + 1);
                    f(w)
                } else {
                    down(below, w, f)
                };
                match marked {
                    ControlFlow::Continue(true) => {}
                    ControlFlow::Continue(false) => left &= !(1 << (w & 63)),
                    ControlFlow::Break(()) => {
                        flow = ControlFlow::Break(());
                        break;
                    }
                }
            }
            if left != x {
                cell.store(left, Ordering::Relaxed);
            }
            flow?;
            ControlFlow::Continue(left != 0)
        }
        let levels = self.levels();
        if levels.len() > 1 {
            down(&levels[1..], 0, &mut f)
        } else if self.low().len() == 1 {
            // One level: its one word, which no level above marks.
            f(0)
        } else {
            ControlFlow::Continue(false)
        }
    }

    /// Calls `keep` with each marked word of the set, in increasing order, and removes
    /// the marks of the words for which it returns false: one plain store per word of
    /// the marks that changes. Its callers hold the set mutably, unless `keep` is always
    /// true.
    fn retain(&self, mut keep: impl FnMut(usize) -> bool) {
        let low = self.low();
        let _ = self.for_each_low(|l| {
            let x = low[l].load(Ordering::Relaxed);
            let mut left = x;
            for w in bits(l * 64, x) {
                if !keep(w) {
                    left &= !(1 << (w & 63));
                }
            }
            if left != x {
                low[l].store(left, Ordering::Relaxed);
            }
            ControlFlow::Continue(left != 0)
        });
    }

    /// The sum of `weight` over the marked words, if at most [`SPARSE_WORDS`] are
    /// marked. The walk stops once more are.
    fn sparse(&self, weight: impl Fn(usize) -> usize) -> Option<usize> {
        let (low, mut marked, mut sum) = (self.low(), 0, 0);
        self.for_each_low(|l| {
            let x = low[l].load(Ordering::Relaxed);
            marked += x.count_ones() as usize;
            if marked > SPARSE_WORDS {
                return ControlFlow::Break(());
            }
            sum += bits(l * 64, x).map(&weight).sum::<usize>();
            ControlFlow::Continue(true)
        })
        .is_continue()
        .then_some(sum)
    }

    /// Cuts the marked words, in increasing order, into tasks of `per_task` marked words,
    /// the last of the rest: calls `start` with the first marked word of each task. Reads
    /// the marks alone, not the words of the set.
    fn cut(&self, per_task: usize, mut start: impl FnMut(u32)) {
        let (low, mut left) = (self.low(), 0);
        let _ = self.for_each_low(|l| {
            let mut x = low[l].load(Ordering::Relaxed);
            while x != 0 {
                if left == 0 {
                    let first = l * 64 + x.trailing_zeros() as usize;
                    start(u32::try_from(first).expect("at most 2^26 words"));
                    left = per_task;
                }
                let count = x.count_ones() as usize;
                if count <= left {
                    left -= count;
                    break;
                }
                // The rest of the word starts the next task.
                for _ in 0..left {
                    x &= x - 1;
                }
                left = 0;
            }
            ControlFlow::Continue(true)
        });
    }

    /// Calls `f` with each marked word in `words`, in increasing order: a walk down from
    /// the top word that visits only the words with a bit whose part of the set meets
    /// `words`.
    fn for_each_in(&self, words: Range<usize>, mut f: impl FnMut(usize)) {
        fn down(
            levels: &[NodeArray<AtomicU64>],
            word: usize,
            words: &Range<usize>,
            f: &mut impl FnMut(usize),
        ) {
            let (level, below) = levels.split_last().expect("a level");
            // Bit `b` of `word` stands for the words of the set from
            // `(64 × word + b) << shift` up to the next bit's. The walk goes down only
            // into words whose part meets `words`, so `first - base < 64 <= last - base
            // + 64`.
            let shift = 6 * below.len();
            let (first, last, base) = (words.start >> shift, (words.end - 1) >> shift, word * 64);
            let (lo, hi) = (first.saturating_sub(base), (last - base).min(63));
            let x = level.as_slice().unwrap_or_default()[word].load(Ordering::Relaxed);
            for w in bits(base, x & (u64::MAX << lo) & (u64::MAX >> (63 - hi))) {
                if below.is_empty() {
                    f(w);
                } else {
                    down(below, w, words, f);
                }
            }
        }
        if !words.is_empty() {
            down(self.levels(), 0, &words, &mut f);
        }
    }

    /// Whether no word is marked: its top word is empty.
    fn is_empty(&self) -> bool {
        let top = self.levels().last().and_then(|level| level.get(0));
        top.is_none_or(|w| w.load(Ordering::Relaxed) == 0)
    }

    /// Removes every mark, visiting only the marked words of each level. Its callers
    /// hold the set mutably, so no insert runs.
    fn clear(&self) {
        let low = self.low();
        let _ = self.for_each_low(|l| {
            low[l].store(0, Ordering::Relaxed);
            ControlFlow::Continue(false)
        });
    }
}

impl fmt::Debug for NodeSet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeSet")
            .field("words", &self.words.len())
            .finish()
    }
}

impl<'g> NodeSet<'g> {
    /// The empty set over the `n` nodes of the plan of brand `'g`, reserved against
    /// `memory`. Callers pass the plan's own count.
    pub(crate) fn empty(memory: &Memory, n: u32) -> Result<Self, Error> {
        let len = ix(n.div_ceil(64).into());
        let words = NodeArray::try_from_fn(memory, "node set", len, |_| AtomicU64::new(0))?;
        words.as_slice().ok_or(SEGMENTS)?;
        Ok(Self {
            words,
            marks: Marks::new(memory, len)?,
            memory: memory.clone(),
            starts: SegVec::new(memory, "node set tasks"),
            sums: SegVec::new(memory, "node set tasks"),
            brand: PhantomData,
        })
    }

    #[inline]
    fn word(&self, v: Node<'g>) -> &AtomicU64 {
        // SAFETY: the words are one segment (`empty`), and they do not change after.
        let words = unsafe { self.words.as_slice().unwrap_unchecked() };
        // SAFETY: `v` is below the node count `n` (`Node`'s invariant), so `v / 64` is
        // below `ceil(n / 64)`, the number of words (`empty`).
        unsafe { words.get_unchecked(ix((v.get() >> 6).into())) }
    }

    /// Adds `v`; true if it was not in the set.
    #[inline]
    pub fn insert(&self, v: Node<'g>) -> bool {
        let bit = 1 << (v.get() & 63);
        let old = self.word(v).fetch_or(bit, Ordering::Relaxed);
        if old == 0 {
            self.marks.mark(ix((v.get() >> 6).into()));
        }
        old & bit == 0
    }

    /// Adds `v`, and does not say whether it was in the set: for a caller that knows,
    /// such as the one claim that takes a node. The word gets an `or` whose old value
    /// is not read, which needs no compare-and-swap loop.
    #[inline]
    pub(crate) fn add(&self, v: Node<'g>) {
        let word = self.word(v);
        // The `or` that comes first in the word's order read the word empty before it,
        // so the word is marked.
        let empty = word.load(Ordering::Relaxed) == 0;
        word.fetch_or(1 << (v.get() & 63), Ordering::Relaxed);
        if empty {
            self.marks.mark(ix((v.get() >> 6).into()));
        }
    }

    /// Removes `v`; true if it was in the set.
    #[inline]
    pub fn remove(&self, v: Node<'g>) -> bool {
        let bit = 1 << (v.get() & 63);
        self.word(v).fetch_and(!bit, Ordering::Relaxed) & bit != 0
    }

    /// Whether `v` is in the set.
    #[inline]
    #[must_use]
    pub fn contains(&self, v: Node<'g>) -> bool {
        self.word(v).load(Ordering::Relaxed) >> (v.get() & 63) & 1 != 0
    }

    /// Whether no word is marked, read from one word: the set has no node, unless
    /// [`remove`](Self::remove) took out its last ones (it leaves the marks).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// The number of nodes, if at most [`SPARSE_WORDS`] words are marked: a walk on the
    /// calling thread.
    pub(crate) fn small_len(&self) -> Option<u64> {
        let words = self.words.as_slice().unwrap_or_default();
        let count = |w: usize| words[w].load(Ordering::Relaxed).count_ones() as usize;
        self.marks.sparse(count).map(|c| c as u64)
    }

    /// Every node as one task, on the calling thread: its walk takes the marks and marks
    /// again the words that keep a node, so the marks stay exact.
    fn whole(&self) -> Taker<'_, 'g> {
        let words = self.words.as_slice().unwrap_or_default();
        Taker {
            words,
            marks: &self.marks,
            range: 0..words.len(),
            take_marks: true,
            brand: PhantomData,
        }
    }

    /// Every node as one task that leaves the set and its marks as they are.
    fn reading(&self) -> Taker<'_, 'g> {
        Taker {
            take_marks: false,
            ..self.whole()
        }
    }

    /// Whether at most [`SPARSE_WORDS`] words are marked, so a pass runs on the calling
    /// thread.
    fn sparse(&self) -> bool {
        self.marks.sparse(|_| 0).is_some()
    }

    /// Cuts the set into tasks of [`TASK_WORDS`] of its marked words, the last of the
    /// rest, on the calling thread from the marks alone, in one walk.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the list of the tasks does not fit.
    pub(crate) fn cut(&mut self) -> Result<Cut<'_, 'g>, Error> {
        Ok(self.cut_with_sums()?.0)
    }

    /// [`cut`](Self::cut), and a value per task and one more, zero.
    fn cut_with_sums(&mut self) -> Result<(Cut<'_, 'g>, &mut [u64]), Error> {
        let words = self.words.as_slice().unwrap_or_default();
        let room = words.len().div_ceil(TASK_WORDS) + 1;
        let (starts, sums) = (&mut self.starts, &mut self.sums);
        starts.clear();
        sums.clear();
        starts.try_reserve(room)?;
        sums.try_reserve(room)?;
        self.marks.cut(TASK_WORDS, |w| {
            starts.try_push(w).expect("room for every task");
        });
        let end = u32::try_from(words.len()).expect("at most 2^26 words");
        starts.try_push(end).expect("room for every task");
        sums.try_resize(starts.len(), 0)?;
        let cut = Cut {
            words,
            marks: &self.marks,
            memory: &self.memory,
            starts: starts.as_slice().ok_or(SEGMENTS)?,
            brand: PhantomData,
        };
        Ok((cut, sums.as_mut_slice().ok_or(SEGMENTS)?))
    }

    /// The tasks of a parallel pass and its values, if more than [`SPARSE_WORDS`] words
    /// are marked and the tasks fit in the budget; else the pass runs on the calling
    /// thread.
    fn tasks(&mut self) -> Option<(Cut<'_, 'g>, &mut [u64])> {
        if self.sparse() {
            return None;
        }
        self.cut_with_sums().ok()
    }

    /// Removes every node.
    pub fn clear(&mut self) {
        if let Some((cut, _)) = self.tasks() {
            par::for_each_range(cut.len(), PASS_TASKS, |r| {
                r.for_each(|k| cut.task(k).clear());
            });
            cut.unmark();
            return;
        }
        self.whole().clear();
    }

    /// The nodes of word `w`, whose bits are `x`.
    fn nodes_of(w: usize, mut x: u64) -> impl Iterator<Item = Node<'g>> {
        let base = u32::try_from(w * 64).expect("a node id");
        std::iter::from_fn(move || {
            (x != 0).then(|| {
                let bit = x.trailing_zeros();
                x &= x - 1;
                // SAFETY: a set bit is a node below the node count: only `insert` sets
                // one, with a node, and bits from the node count up are never set.
                unsafe { Node::new_unchecked(base | bit) }
            })
        })
    }

    /// The sum of `f` over the nodes, added with saturation; the set does not change.
    pub(crate) fn sum(&mut self, f: impl Fn(Node<'g>) -> u64 + Sync) -> u64 {
        let add = |task: Taker<'_, 'g>| {
            let mut sum = 0_u64;
            task.for_each(|v| {
                sum = sum.saturating_add(f(v));
                false
            });
            sum
        };
        if let Some((cut, sums)) = self.tasks() {
            par::for_each_chunk_mut(sums, PASS_TASKS, |first, out| {
                for (k, sum) in (first..cut.len()).zip(out) {
                    *sum = add(cut.task(k));
                }
            });
            return sums.iter().fold(0, |a, &b| a.saturating_add(b));
        }
        add(self.reading())
    }

    /// The most tasks of a set of `nodes` nodes: one per [`TASK_WORDS`] of its
    /// `ceil(nodes / 64)` words.
    fn most_tasks(nodes: u32) -> u64 {
        u64::from(nodes).div_ceil(64).div_ceil(TASK_WORDS as u64)
    }

    /// What a set of `nodes` nodes keeps under "node set tasks" once it has run a pass
    /// of more than one task: a start (4 bytes) and a sum (8) per task and one more.
    pub(crate) fn task_list_bytes(nodes: u32) -> u64 {
        12 * (Self::most_tasks(nodes) + 1)
    }

    /// The most that [`drain_tasks`](Self::drain_tasks) reserves besides the list of the
    /// tasks, with values of `value` bytes: one per task.
    pub(crate) fn task_bytes(nodes: u32, value: usize) -> u64 {
        Self::most_tasks(nodes) * value as u64
    }

    /// Takes the nodes in tasks of [`TASK_WORDS`] marked words, the last of the rest, and
    /// adds up their values in task order with `add`; `None` if the set is empty. `task`
    /// takes the nodes of one task, in increasing order ([`Taker::for_each`]), and
    /// returns its value and the number of nodes it kept. The set holds at most `most`
    /// nodes. A set of at most [`TASK_WORDS`] nodes or words is one task, which runs on
    /// the calling thread, without a walk that cuts the set. Else the set is cut (and
    /// keeps the list of the tasks, [`task_list_bytes`](Self::task_list_bytes)), and
    /// more than one task run in parallel; their values are then reserved under "node
    /// set tasks" ([`task_bytes`](Self::task_bytes) at most). The kept nodes stay in the
    /// set, and only their words stay marked.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the tasks do not fit; the set is then unchanged.
    pub(crate) fn drain_tasks<T: Send>(
        &mut self,
        most: u64,
        task: impl Fn(Taker<'_, 'g>) -> (T, u64) + Sync,
        add: impl Fn(T, T) -> T,
    ) -> Result<Option<(T, u64)>, Error> {
        if most <= TASK_WORDS as u64 || self.words.len() <= TASK_WORDS {
            return Ok((most > 0).then(|| task(self.whole())));
        }
        let cut = self.cut()?;
        let tasks = cut.len();
        if tasks <= 1 {
            return Ok((tasks == 1).then(|| task(cut.whole())));
        }
        let values = (tasks * size_of::<(T, u64)>()) as u64;
        let _held = cut
            .memory
            .reserve("node set tasks", MemoryKind::Anonymous, values)?;
        let values = par::map_ranges(tasks, NonZeroUsize::MIN, |r| task(cut.task(r.start)));
        let (value, kept) = values
            .into_iter()
            .reduce(|(a, x), (b, y)| (add(a, b), x + y))
            .expect("more than one task");
        if kept == 0 {
            cut.unmark();
        } else {
            cut.unmark_empty();
        }
        Ok(Some((value, kept)))
    }

    /// Keeps the nodes for which `keep` is true and removes the others; returns how many
    /// it kept. `keep` sees each node once, from many workers at once, and may add nodes
    /// to other sets.
    pub fn retain(&mut self, keep: impl Fn(Node<'g>) -> bool + Sync) -> u64 {
        let Some((cut, sums)) = self.tasks() else {
            return self.whole().for_each(|v| !keep(v));
        };
        par::for_each_chunk_mut(sums, PASS_TASKS, |first, out| {
            for (k, sum) in (first..cut.len()).zip(out) {
                *sum = cut.task(k).for_each(|v| !keep(v));
            }
        });
        let kept = sums.iter().sum();
        if kept == 0 {
            cut.unmark();
        }
        kept
    }

    /// Moves the nodes of the set into `out`, in increasing order, in place of what
    /// `out` held. The set is then empty. Only the words that hold a node are written.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if they do not fit in `out`'s budget; [`Error::Invalid`] if
    /// they are in more than one segment (on wasm32, more than 2^28 nodes). The set is
    /// then unchanged.
    pub fn drain_into(&mut self, out: &mut NodeList<'g>) -> Result<(), Error> {
        let ids = &mut out.ids;
        ids.clear();
        let put = |dst: &mut [u32], task: Taker<'_, 'g>| {
            let mut at = 0;
            task.for_each(|v| {
                dst[at] = v.get();
                at += 1;
                true
            });
        };
        if let Some((cut, sums)) = self.tasks() {
            let tasks = cut.len();
            // The nodes of each task, then where each task's nodes start in `out`.
            par::for_each_chunk_mut(&mut sums[1..], PASS_TASKS, |first, out| {
                for (k, sum) in (first..).zip(out) {
                    *sum = cut.task(k).count();
                }
            });
            for k in 0..tasks {
                sums[k + 1] += sums[k];
            }
            ids.try_resize(ix(sums[tasks]), 0)?;
            let all = ids.as_mut_slice().ok_or(SEGMENTS)?;
            par::for_each_range_mut(all, sums, PASS_TASKS, |k, dst: &mut [u32]| {
                put(dst, cut.task(k));
            });
            cut.unmark();
            return Ok(());
        }
        ids.try_resize(ix(self.reading().count()), 0)?;
        // The words and their marks are emptied in one walk.
        put(ids.as_mut_slice().ok_or(SEGMENTS)?, self.whole());
        Ok(())
    }
}

/// The tasks of a [`NodeSet`] that [`NodeSet::cut`] made: task `k` holds the marked words
/// `starts[k]..starts[k + 1]` of the set. The set is held mutably, so no insert runs.
pub(crate) struct Cut<'a, 'g> {
    words: &'a [AtomicU64],
    marks: &'a Marks,
    memory: &'a Memory,
    starts: &'a [u32],
    brand: Brand<'g>,
}

impl<'a, 'g> Cut<'a, 'g> {
    /// The number of tasks.
    pub(crate) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    /// The nodes of task `k`. The marks stay as they are.
    pub(crate) fn task(&self, k: usize) -> Taker<'a, 'g> {
        let at = |i: usize| ix(self.starts[i].into());
        Taker {
            words: self.words,
            marks: self.marks,
            range: at(k)..at(k + 1),
            take_marks: false,
            brand: PhantomData,
        }
    }

    /// Every node as one task ([`NodeSet::whole`]).
    fn whole(&self) -> Taker<'a, 'g> {
        Taker {
            words: self.words,
            marks: self.marks,
            range: 0..self.words.len(),
            take_marks: true,
            brand: PhantomData,
        }
    }

    /// Removes every mark, once the tasks have taken every node.
    pub(crate) fn unmark(self) {
        self.marks.clear();
    }

    /// Removes the marks of the words that the tasks emptied, once they have run: one
    /// walk on the calling thread, so that the passes after see only the words left.
    fn unmark_empty(self) {
        let words = self.words;
        self.marks.retain(|w| words[w].load(Ordering::Relaxed) != 0);
    }
}

/// The nodes of one task of a pass over a [`NodeSet`]: the marked words of a range of its
/// words. Each word is in one task, and no insert runs during a pass, so a task writes
/// its words with plain stores.
pub(crate) struct Taker<'a, 'g> {
    words: &'a [AtomicU64],
    marks: &'a Marks,
    range: Range<usize>,
    /// The task is the whole set: its walk takes the marks, and marks again each word
    /// that keeps a node.
    take_marks: bool,
    brand: Brand<'g>,
}

impl<'g> Taker<'_, 'g> {
    /// Calls `word(w)` with each marked word `w` of the task, in increasing order;
    /// `word` returns whether `w` still holds a node.
    fn walk(self, mut word: impl FnMut(usize) -> bool) {
        let marks = self.marks;
        if self.take_marks {
            marks.retain(word);
        } else {
            marks.for_each_in(self.range, |w| {
                word(w);
            });
        }
    }

    /// Calls `f` with each node of the task, in increasing order, and removes those for
    /// which it returns true; returns how many nodes the task kept. Writes only the words
    /// that change.
    pub(crate) fn for_each(self, mut f: impl FnMut(Node<'g>) -> bool) -> u64 {
        let (words, mut kept) = (self.words, 0);
        self.walk(|w| {
            let x = words[w].load(Ordering::Relaxed);
            let mut left = x;
            for v in NodeSet::nodes_of(w, x) {
                if f(v) {
                    left &= !(1 << (v.get() & 63));
                }
            }
            if left != x {
                words[w].store(left, Ordering::Relaxed);
            }
            kept += u64::from(left.count_ones());
            left != 0
        });
        kept
    }

    /// The number of nodes of the task.
    fn count(self) -> u64 {
        let (words, mut count) = (self.words, 0);
        self.walk(|w| {
            let c = words[w].load(Ordering::Relaxed).count_ones();
            count += u64::from(c);
            c > 0
        });
        count
    }

    /// Removes the nodes of the task.
    fn clear(self) {
        let words = self.words;
        self.walk(|w| {
            if words[w].load(Ordering::Relaxed) != 0 {
                words[w].store(0, Ordering::Relaxed);
            }
            false
        });
    }
}

/// Nodes of the plan of brand `'g` in a list, in increasing order when made by
/// [`NodeSet::drain_into`]: a frontier.
#[derive(Debug)]
pub struct NodeList<'g> {
    /// Every id is a node of the plan. Only `drain_into` and `push` write it.
    /// `drain_into` fills with 0 before it writes the ids; 0 is a node, because a set bit
    /// means `n > 0`, so the invariant holds also if a fill stops early.
    ids: SegVec<u32>,
    brand: Brand<'g>,
}

impl<'g> NodeList<'g> {
    /// An empty list, its memory counted against `memory`.
    #[must_use]
    pub fn new(memory: &Memory) -> Self {
        Self {
            ids: SegVec::new(memory, "node list"),
            brand: PhantomData,
        }
    }

    /// An empty list with room for `room` nodes of the plan of brand `'g`, reserved
    /// against `memory` under `purpose` at once: a list of at most `room` nodes never
    /// grows.
    pub(crate) fn with_room(
        memory: &Memory,
        purpose: &'static str,
        room: u32,
    ) -> Result<Self, Error> {
        let mut ids = SegVec::new(memory, purpose);
        ids.try_reserve(ix(room.into()))?;
        Ok(Self {
            ids,
            brand: PhantomData,
        })
    }

    /// Appends `v`.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if it does not fit in the budget.
    pub fn push(&mut self, v: Node<'g>) -> Result<(), Error> {
        Ok(self.ids.try_push(v.get())?)
    }

    /// Appends `nodes`.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if they do not fit in the budget.
    pub fn extend_from_slice(&mut self, nodes: &[Node<'g>]) -> Result<(), Error> {
        Ok(self.ids.try_extend_from_slice(ids(nodes))?)
    }

    /// Removes every node; the memory stays.
    pub fn clear(&mut self) {
        self.ids.clear();
    }

    /// Number of nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The nodes.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if they are in more than one segment (on wasm32, more than
    /// 2^28 nodes).
    pub fn as_slice(&self) -> Result<&[Node<'g>], Error> {
        let ids = self.ids.as_slice().ok_or(SEGMENTS)?;
        // SAFETY: every id was a `Node<'g>` when written (field invariant).
        Ok(unsafe { as_nodes(ids) })
    }
}

#[cfg(test)]
mod tests {
    //! Every `unsafe` block of the module, reached from safe code (and run under Miri).

    use std::cell::Cell;
    use std::sync::atomic::Ordering::Relaxed;

    use super::*;

    thread_local! {
        /// The words of level 0 that `Marks::for_each_low` has visited on this thread.
        pub(super) static VISITED: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn nodes_index_state_of_their_plan() {
        let memory = Memory::unlimited();
        // SAFETY: a test of 5 nodes.
        let nodes: Vec<Node<'_>> = unsafe { node_range(0..5) }.collect();
        let values = [10, 11, 12, 13, 14, 15];
        let per = PerNode::new(&values, 5).unwrap();
        assert!(PerNode::new(&values[..4], 5).is_none());
        assert_eq!(nodes.iter().map(|&v| per[v]).sum::<i32>(), 60);
        // SAFETY: every id below 5.
        let list = unsafe { as_nodes(&[4, 0, 2]) };
        assert_eq!(ids(list), &[4, 0, 2]);
        assert_eq!(per[list[0]], 14);

        let cells = NodeCells::identity(&memory, 5).unwrap();
        assert_eq!(cells.load(list[0], Relaxed), list[0]);
        cells.store(list[0], list[1], Relaxed);
        assert_eq!(cells.load(list[0], Relaxed), list[1]);
        assert_eq!(
            cells.compare_exchange(list[0], list[1], list[2], Relaxed),
            Ok(list[1])
        );
        assert_eq!(
            cells.compare_exchange(list[0], list[1], list[2], Relaxed),
            Err(list[2])
        );
        let ids = cells.into_ids();
        assert_eq!(ids[4].load(Relaxed), 2);

        let mut set = NodeSet::empty(&memory, 5).unwrap();
        assert!(set.insert(list[0]) && !set.insert(list[0]) && set.insert(list[2]));
        assert!(set.contains(list[2]) && !set.contains(nodes[1]));
        assert!(set.insert(nodes[1]) && set.remove(nodes[1]) && !set.remove(nodes[1]));
        assert!(!set.contains(nodes[1]));
        let mut out = NodeList::new(&memory);
        out.push(nodes[3]).unwrap();
        set.drain_into(&mut out).unwrap();
        assert_eq!(out.as_slice().unwrap(), &[nodes[2], nodes[4]]);
        set.drain_into(&mut out).unwrap();
        assert!(out.is_empty());
        assert!(set.insert(list[2]) && !set.insert(list[2]));
        set.clear();
        set.drain_into(&mut out).unwrap();
        assert!(out.is_empty());
        assert!(set.insert(list[0]) && set.insert(list[2]) && set.insert(nodes[1]));
        assert_eq!(set.retain(|v| v.get() != 2), 2);
        assert!(set.contains(list[0]) && set.contains(nodes[1]) && !set.contains(list[2]));
        assert_eq!(set.retain(|_| false), 0);
    }

    /// The marks alone, at every depth from 1 to 5: the length of each level, the bytes
    /// that `Counts::node_set` declares, the marked words listed in order, and no mark
    /// left on any level after `clear`.
    #[test]
    #[cfg_attr(miri, ignore = "levels of up to 2^20 words")]
    fn marks_are_set_and_cleared_at_every_depth() {
        let memory = Memory::unlimited();
        for (words, lens) in [
            (0, &[0][..]),
            (1, &[1]),
            (64, &[1]),
            (65, &[2, 1]),
            (4096, &[64, 1]),
            (4097, &[65, 2, 1]),
            (1 << 18, &[4096, 64, 1]),
            ((1 << 18) + 1, &[4097, 65, 2, 1]),
            (1 << 24, &[1 << 18, 4096, 64, 1]),
            ((1 << 24) + 1, &[(1 << 18) + 1, 4097, 65, 2, 1]),
            (1 << 26, &[1 << 20, 1 << 14, 256, 4, 1]),
        ] {
            let marks = Marks::new(&memory, words).unwrap();
            let got: Vec<usize> = marks.levels().iter().map(NodeArray::len).collect();
            assert_eq!(got, lens, "{words} words");
            let counts = crate::operation::Counts {
                nodes: u32::try_from(64 * words as u64).unwrap_or(u32::MAX),
                entries: 0,
                max_degree: 0,
                directed: false,
                in_lists: false,
                weighted: false,
                repeats: false,
                workers: 1,
            };
            let bytes = 8 * (words + lens.iter().sum::<usize>()) as u64;
            assert_eq!(counts.node_set(), bytes, "{words} words");
            let mut marked: Vec<usize> = if words == 0 {
                Vec::new()
            } else {
                vec![0, words / 3, words / 2 + 1, words - 1]
            };
            marked.retain(|&w| w < words);
            marked.sort_unstable();
            marked.dedup();
            for &w in marked.iter().rev() {
                marks.mark(w);
                marks.mark(w);
            }
            let mut listed = Vec::new();
            marks.retain(|w| {
                listed.push(w);
                true
            });
            assert_eq!(listed, marked, "{words} words");
            // Each task starts `per_task` marked words after the one before.
            for per_task in [1, 2, 3, 64] {
                let mut starts = Vec::new();
                marks.cut(per_task, |w| starts.push(w));
                let want: Vec<u32> = marked
                    .iter()
                    .step_by(per_task)
                    .map(|&w| u32::try_from(w).unwrap())
                    .collect();
                assert_eq!(starts, want, "{words} words, {per_task}");
            }
            // A range lists the marked words in it: one alone, those after it, those
            // before it, and the whole set.
            for &w in &marked {
                for r in [w..w + 1, w + 1..words, 0..w, 0..words] {
                    let mut listed = Vec::new();
                    marks.for_each_in(r.clone(), |w| listed.push(w));
                    let want: Vec<usize> =
                        marked.iter().copied().filter(|w| r.contains(w)).collect();
                    assert_eq!(listed, want, "{words} words, {r:?}");
                }
            }
            assert_eq!(marks.sparse(|_| 1), Some(marked.len()));
            marks.clear();
            let clean = |l: &NodeArray<AtomicU64>| l.iter().all(|w| w.load(Relaxed) == 0);
            assert!(marks.levels().iter().all(clean), "{words} words");
            assert_eq!(marks.sparse(|_| 1), Some(0));
        }
    }

    /// `sparse` counts up to `SPARSE_WORDS` marked words and stops at the word of level 0
    /// that holds one more, and a set of more is still listed and cleared whole.
    #[test]
    #[cfg_attr(miri, ignore = "a walk of thousands of words")]
    fn dense_marks_list_whole() {
        let memory = Memory::unlimited();
        // Marked words 0 to `k - 1`, 64 to a word of level 0, in a set of 1,024 such words.
        for k in [SPARSE_WORDS, SPARSE_WORDS + 1, 1 << 16] {
            let marks = Marks::new(&memory, 1 << 16).unwrap();
            (0..k).for_each(|w| marks.mark(w));
            VISITED.set(0);
            let sum = marks.sparse(|_| 1);
            assert_eq!(sum, (k <= SPARSE_WORDS).then_some(k), "{k} words");
            let visited = k.min(SPARSE_WORDS + 1).div_ceil(64);
            assert_eq!(VISITED.get(), visited, "the walk stops: {k} words");
        }
        let marks = Marks::new(&memory, 1 << 16).unwrap();
        for w in (0..1 << 16).step_by(7) {
            marks.mark(w);
        }
        assert_eq!(marks.sparse(|_| 1), None);
        let mut listed = 0;
        marks.retain(|w| {
            assert_eq!(w % 7, 0);
            listed += 1;
            true
        });
        assert_eq!(listed, (1_usize << 16).div_ceil(7));
        // Task `k` starts at marked word `100 k`, word `700 k`.
        let mut starts = Vec::new();
        marks.cut(100, |w| starts.push(w));
        assert_eq!(starts.len(), listed.div_ceil(100));
        assert!((0..starts.len()).all(|k| starts[k] as usize == 700 * k));
        marks.clear();
        assert_eq!(marks.sparse(|_| 1), Some(0));
    }

    /// What `drain_tasks` holds is at most `task_list_bytes` and `task_bytes`: on sets of
    /// every node (the most tasks), of every other word, and of nodes 451 apart (tasks
    /// that start inside words of level 0); a full set reaches it, and a full set of
    /// `TASK_WORDS` words, one task, holds nothing. Each task takes its nodes, and they
    /// add up to the set. Tasks that keep some nodes leave them, and only them, in the
    /// set, and only their words marked.
    #[test]
    #[cfg_attr(miri, ignore = "sets of thousands of words")]
    fn tasks_reserve_at_most_their_bound() {
        use std::sync::Arc;

        use everygraph_core::Budget;

        let one_task = u32::try_from(64 * TASK_WORDS).unwrap();
        for n in [one_task, 4096, 3 * 4096 + 100, 1 << 18] {
            for step in [1, 128, 64 * 7 + 3] {
                let budget = Arc::new(Budget::new(u64::MAX));
                let memory = Memory::from(Arc::clone(&budget));
                let mut set = NodeSet::empty(&memory, n).unwrap();
                // SAFETY: ids below `n`.
                let nodes: Vec<Node<'_>> = unsafe { node_range(0..n) }.step_by(step).collect();
                let most = nodes.iter().map(|&v| u64::from(set.insert(v))).sum();
                let count = |t: Taker<'_, '_>| {
                    let mut k = 0;
                    let kept = t.for_each(|_| {
                        k += 1;
                        true
                    });
                    (k, kept)
                };
                let got = set.drain_tasks(most, count, |a, b| a + b);
                assert_eq!(got.unwrap(), Some((most, 0)));
                assert!(set.is_empty() && nodes.iter().all(|&v| !set.contains(v)));
                let peak: u64 = budget
                    .report()
                    .purposes
                    .iter()
                    .filter(|u| u.purpose == "node set tasks")
                    .map(|u| u.peak)
                    .sum();
                let bound = NodeSet::task_list_bytes(n) + NodeSet::task_bytes(n, 16);
                let case = format!("{n} nodes, step {step}");
                assert!(peak <= bound, "{case}: {peak} > {bound}");
                if (n, step) == (1 << 18, 1) {
                    assert_eq!(peak, bound, "{case}");
                }
                if n == one_task {
                    assert_eq!(peak, 0, "{case}");
                }
                nodes.iter().for_each(|&v| _ = set.insert(v));
                let odd = |v: Node<'_>| v.get() % 1000 == 999;
                let keep = |t: Taker<'_, '_>| ((), t.for_each(|v| !odd(v)));
                let kept = set.drain_tasks(most, keep, |(), ()| ()).unwrap();
                let left: Vec<Node<'_>> = nodes.iter().copied().filter(|&v| odd(v)).collect();
                assert_eq!(kept, Some(((), left.len() as u64)), "{case}");
                // Only the words of the kept nodes stay marked.
                let mut marked = Vec::new();
                set.marks.retain(|w| {
                    marked.push(w);
                    true
                });
                let mut words: Vec<usize> = left.iter().map(|v| v.index() / 64).collect();
                words.dedup();
                assert_eq!(marked, words, "{case}");
                let mut list = NodeList::new(&memory);
                set.drain_into(&mut list).unwrap();
                assert_eq!(list.as_slice().unwrap(), left, "{case}");
                assert!(set.is_empty(), "{case}");
            }
        }
    }

    /// `add` from several threads into the same words, each node once, leaves every node
    /// in the set and its word marked: listing the set gives each node once, in order.
    #[test]
    fn concurrent_adds_keep_every_node() {
        let memory = Memory::unlimited();
        let (n, threads) = (if cfg!(miri) { 1 << 10 } else { 1 << 18 }, 4);
        // SAFETY: ids below `n`.
        let nodes: Vec<Node<'_>> = unsafe { node_range(0..n) }
            .filter(|v| v.get() / 64 % 5 != 1 && v.get() % 3 != 0)
            .collect();
        let four = NonZeroUsize::new(threads).unwrap();
        for _ in 0..if cfg!(miri) { 1 } else { 4 } {
            let mut set = NodeSet::empty(&memory, n).unwrap();
            // Task `t` adds every `threads`-th node from the `t`-th: the tasks share each
            // word.
            par::with_threads(four, || {
                par::for_each_range(threads, NonZeroUsize::MIN, |r| {
                    for t in r {
                        nodes
                            .iter()
                            .skip(t)
                            .step_by(threads)
                            .for_each(|&v| set.add(v));
                    }
                });
            })
            .unwrap();
            let mut out = NodeList::new(&memory);
            set.drain_into(&mut out).unwrap();
            assert_eq!(out.as_slice().unwrap(), nodes);
        }
    }

    /// Draining and clearing leave no mark on any level, so a set refilled in every
    /// round reads only that round's marks.
    #[test]
    fn a_drained_set_keeps_no_mark() {
        let memory = Memory::unlimited();
        let n = 1 << 19;
        let mut set = NodeSet::empty(&memory, n).unwrap();
        assert_eq!(set.marks.depth, 3);
        let mut out = NodeList::new(&memory);
        let clean = |set: &NodeSet<'_>| {
            let marked = |l: &NodeArray<AtomicU64>| l.iter().any(|w| w.load(Relaxed) != 0);
            !set.marks.levels().iter().any(marked)
        };
        // Under Miri a sparse step keeps the walk in its time box; both steps still mark
        // words in every level of a set of depth 3.
        let dense = if cfg!(miri) { 4099 } else { 61 };
        for (step, drain) in [
            (dense, true),
            (1 << 12, true),
            (dense, false),
            (1 << 12, false),
        ] {
            // SAFETY: ids below `n`.
            for v in unsafe { node_range(0..n) }.step_by(step) {
                set.insert(v);
            }
            assert!(!clean(&set));
            if drain {
                set.drain_into(&mut out).unwrap();
                assert_eq!(out.len(), n.div_ceil(u32::try_from(step).unwrap()) as usize);
            } else {
                set.clear();
            }
            assert!(clean(&set), "step {step}, drain {drain}");
        }
    }
}
