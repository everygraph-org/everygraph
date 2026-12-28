// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Strongly connected components of a directed graph, from its out- and in-lists:
//! BGSS, the prefix-doubling algorithm of Blelloch, Gu, Shun and Sun (SPAA 2016), in the
//! form of Wang, Dong, Gu and Sun (SIGMOD 2023).
//!
//! **Rounds.** Nodes are sources in a random order, in batches that double. A round
//! searches forward and backward from every source of its batch at once, each search
//! inside the part of its source. A node that source `s` reaches both ways is in the
//! component of `s`, which is then whole. Every other node goes to the part given by
//! its old part and the sets of sources that reach it and that it reaches. Two nodes of
//! one component have the same sets, so a part never cuts a component. Every source
//! finishes in its round.
//!
//! Before the rounds, a node with an empty in-list or out-list is a component of its own.
//! The first round has one source, the hub: of a few drawn nodes, that with the highest
//! product of its two degrees, which is in the largest component of most graphs that have a
//! large one (Slota, Rajamanickam and Madduri, IPDPS 2014). The order comes after it, if it
//! is needed.
//!
//! **One source.** The searches of a round of one source keep the nodes that they reach in a
//! node set each, and pull where their frontier is large. They run at once: a graph of long
//! paths has few nodes a step, and one search alone leaves workers with nothing to do.
//!
//! **Pairs.** A search keeps the pairs (node, source) it found in a concurrent set. A
//! step pushes from each node of the frontier only the sources that the node got in the
//! step before. The pairs take what the budget leaves, up to two slots a node and an
//! entry: a round whose pairs do not fit is cut in two halves, each a round of its own,
//! before it changes any state. A round of one source keeps no pairs. So a run needs no
//! room for pairs, and more room makes fewer, larger rounds.
//!
//! **The rest.** Once the largest component is found, few nodes are left on most graphs,
//! and each round still looks at all. When the nodes left and their entries are a quarter
//! of the graph or less, they are copied and one thread finds their components by
//! Tarjan's algorithm (1972), as Multistep does (Slota, Rajamanickam and Madduri, IPDPS
//! 2014). A copy that does not fit in the budget is not made, and the rounds go on.
//!
//! **Labels.** A part is a sum of hashes over the sets, so it does not depend on the
//! order of inserts; parts that collide cost work only, never a wrong answer. A node
//! joins its source in a union-find whose roots are the smallest node of their tree, so
//! `labels[v]` is the smallest node of the component of `v` (ADR 0014). The sets, the
//! labels and the work do not depend on the threads, the chunking or the source.

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use everygraph_core::rng::{Purpose, below, draw, mix64};
use everygraph_core::{Memory, MemoryError, MemoryKind, NodeArray, par, usize_of};

use crate::components::hub;
use crate::edge_map::{
    EdgeMap, Error, Frontier, Node, NodeCells, NodeList, NodeSet, Row, Source, Traversal, ix,
    one_segment, one_segment_mut,
};

mod entry;
pub(crate) use entry::ENTRY;

/// Items per task of the passes outside the drivers.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("non-zero");

/// The seed of the order of sources. Labels do not depend on it.
const SEED: u64 = 0;

/// The rest is finished by one thread when it is at most the graph over this (module
/// documentation). A half is as fast, but its copy may be twice as large
/// (`docs/FINDINGS.md`, "Constants of the code").
const REST: u64 = 4;

/// Fewest slots of a set of pairs.
const MIN_SLOTS: usize = 1 << 10;

/// Most slots of a set of pairs, on a graph of `nodes` nodes whose lists hold `entries`:
/// two a node and an entry, a power of two. A round whose pairs need more is cut, so that
/// the pairs a run holds have a bound that grows with the graph as its lists do.
fn most_slots(nodes: u64, entries: u64) -> u64 {
    nodes
        .saturating_add(entries)
        .saturating_mul(2)
        .checked_next_power_of_two()
        .unwrap_or(u64::MAX)
        .max(MIN_SLOTS as u64)
}

/// The mark of a pair found before the last step.
const OLD: u8 = 0;

/// The mark of the pairs found in `step`.
fn mark(step: u32) -> u8 {
    if step.is_multiple_of(2) { 1 } else { 2 }
}

fn pack(v: u32, s: u32) -> u64 {
    (u64::from(v) << 32 | u64::from(s)) + 1
}

#[expect(clippy::cast_possible_truncation, reason = "the two halves of a pair")]
fn unpack(key: u64) -> (u32, u32) {
    let k = key - 1;
    ((k >> 32) as u32, k as u32)
}

/// The `SplitMix64` finalizer (Steele, Lea and Flood, OOPSLA 2014) of `s` and a direction:
/// the term that source `s` adds to the part of a node it reaches, or that reaches it.
fn spread(s: u32, forward: bool) -> u64 {
    mix64((u64::from(s) << 1 | u64::from(forward)).wrapping_add(0x9E37_79B9_7F4A_7C15))
}

/// The error of a set of pairs larger than any budget.
const TOO_MANY: Error = Error::Memory(MemoryError::AllocationFailed {
    purpose: PAIRS,
    bytes: u64::MAX,
});

/// The purpose of the sets of pairs, and of what else a round of many sources holds.
pub const PAIRS: &str = "strong components: pairs";

/// A concurrent set of pairs (node, source), by linear probing on the node alone: the
/// pairs of a node are between its home slot and the next empty slot. It grows only
/// between calls of the drivers.
struct Pairs {
    /// 0 for an empty slot, else [`pack`] of the pair.
    slots: NodeArray<AtomicU64>,
    /// When each pair was found: [`OLD`], or the [`mark`] of its step.
    marks: NodeArray<AtomicU8>,
    len: u64,
    /// The pairs there can be at most: nodes times sources.
    most: u64,
    /// The most slots it may have ([`most_slots`]).
    cap: u64,
    shift: u32,
}

impl Pairs {
    /// An empty set of at least `slots` slots, a power of two, and at most `cap`.
    fn new(memory: &Memory, slots: usize, most: u64, cap: u64) -> Result<Self, Error> {
        let slots = slots
            .max(MIN_SLOTS)
            .checked_next_power_of_two()
            .filter(|&s| s as u64 <= cap)
            .ok_or(TOO_MANY)?;
        Ok(Self {
            slots: NodeArray::try_from_fn(memory, PAIRS, slots, |_| AtomicU64::new(0))?,
            marks: NodeArray::try_from_fn(memory, PAIRS, slots, |_| AtomicU8::new(OLD))?,
            len: 0,
            most,
            cap,
            shift: 64 - slots.trailing_zeros(),
        })
    }

    /// Pairs that fit below the load of one half.
    fn room(&self) -> u64 {
        (self.slots.len() as u64 / 2).saturating_sub(self.len)
    }

    /// The slot where the pairs of `v` start: Fibonacci hashing.
    fn home(&self, v: u32) -> usize {
        ix(u64::from(v).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift)
    }

    fn pair(&self, slot: usize) -> Option<(u32, u32)> {
        let key = self.slots[slot].load(Relaxed);
        (key != 0).then(|| unpack(key))
    }

    /// The slot after `slot`, on a search. How many slots a search passes depends on the
    /// pairs, not on the entries that ask for it, so it tells of them; fewer than 16 are
    /// one step of its caller's.
    fn after(&self, slot: usize) -> usize {
        #[cold]
        fn told() {
            par::worked(16);
        }
        if slot.is_multiple_of(16) {
            told();
        }
        (slot + 1) & (self.slots.len() - 1)
    }

    /// The pairs of `v`: their slots and sources.
    fn of(&self, v: u32) -> impl Iterator<Item = (usize, u32)> + '_ {
        let mut i = self.home(v);
        std::iter::from_fn(move || {
            loop {
                let (u, s) = self.pair(i)?;
                let at = i;
                i = self.after(i);
                if u == v {
                    return Some((at, s));
                }
            }
        })
    }

    /// The sources of the pairs of `v` with `mark`.
    fn sources(&self, v: u32, mark: u8) -> impl Iterator<Item = u32> + '_ {
        self.of(v)
            .filter(move |&(i, _)| self.marks[i].load(Relaxed) == mark)
            .map(|(_, s)| s)
    }

    fn contains(&self, v: u32, s: u32) -> bool {
        self.of(v).any(|(_, t)| t == s)
    }

    /// Adds `(v, s)` with `mark`; true if it was not in the set. The caller keeps the
    /// load at most one half, so an empty slot is always ahead.
    fn insert(&self, v: u32, s: u32, mark: u8) -> bool {
        let key = pack(v, s);
        let mut i = self.home(v);
        loop {
            let slot = &self.slots[i];
            match slot.load(Relaxed) {
                k if k == key => return false,
                0 => match slot.compare_exchange(0, key, Relaxed, Relaxed) {
                    Ok(_) => {
                        self.marks[i].store(mark, Relaxed);
                        return true;
                    }
                    Err(k) if k == key => return false,
                    Err(_) => continue,
                },
                _ => i = self.after(i),
            }
        }
    }

    /// Marks the pairs of `v` with `mark` [`OLD`].
    fn age(&self, v: u32, mark: u8) {
        for (i, _) in self.of(v) {
            let m = &self.marks[i];
            if m.load(Relaxed) == mark {
                m.store(OLD, Relaxed);
            }
        }
    }

    /// Grows until `more` pairs fit, or as many as there can still be.
    fn make_room(&mut self, more: u64, memory: &Memory) -> Result<(), Error> {
        let more = more.min(self.most.saturating_sub(self.len));
        let mut slots = self.slots.len();
        while (slots as u64 / 2).saturating_sub(self.len) < more {
            slots = slots.checked_mul(2).ok_or(TOO_MANY)?;
        }
        if slots == self.slots.len() {
            return Ok(());
        }
        let mut bigger = Self::new(memory, slots, self.most, self.cap)?;
        par::for_each_range(self.slots.len(), GRAIN, |r| {
            for i in r {
                if let Some((v, s)) = self.pair(i) {
                    bigger.insert(v, s, self.marks[i].load(Relaxed));
                }
            }
        });
        bigger.len = self.len;
        *self = bigger;
        Ok(())
    }
}

/// What the rounds change, per node.
struct State<'g> {
    /// The part of each node.
    part: NodeArray<AtomicU64>,
    /// The nodes whose component is found.
    done: NodeSet<'g>,
    /// A union-find of the components found.
    parent: NodeCells<'g>,
}

impl<'g> State<'g> {
    /// Source `s` reaches `v` (`forward`), or `v` reaches `s`.
    fn found(&self, v: Node<'g>, s: Node<'g>, forward: bool) {
        self.part[v.index()].fetch_add(spread(s.get(), forward), Relaxed);
    }

    /// `v` is in the component of source `s`.
    fn join(&self, v: Node<'g>, s: Node<'g>) {
        self.parent.unite(v, s);
        self.done.insert(v);
    }
}

/// Strongly connected components of the directed graph whose out-lists `out` reads and
/// whose in-lists `inn` reads: `labels[v]` is the smallest node of the component of
/// `v`. Returned as the atomics they were computed in.
///
/// Lists may hold the node itself (a kept loop), which changes nothing.
///
/// # Errors
///
/// From the plans' sources, or the state does not fit in the budget;
/// [`Error::Invalid`] if `inn` has another number of entries than `out`, so is not the
/// in-lists of the same graph.
pub fn scc<'g, S: Source>(
    out: &EdgeMap<'_, 'g, S>,
    inn: &EdgeMap<'_, 'g, S>,
    memory: &Memory,
) -> Result<NodeArray<AtomicU32>, Error> {
    if inn.source().entries() != out.source().entries() {
        return Err(Error::Invalid(
            "strong components: in-lists with another number of entries",
        ));
    }
    let n = out.nodes();
    let state = State {
        part: NodeArray::try_from_fn(memory, "strong components: parts", usize_of(n), |_| {
            AtomicU64::new(0)
        })?,
        done: out.node_set(memory)?,
        parent: out.node_cells(memory)?,
    };
    for plan in [out, inn] {
        plan.vertices((), |(): &mut (), (), _, v, degree| {
            if degree == 0 {
                state.done.insert(v);
            }
        })?;
    }
    let mut lists = Lists {
        out,
        inn,
        searches: [
            Search::new(out, inn, memory)?,
            Search::new(inn, out, memory)?,
        ],
    };
    let mut batch = out.node_set(memory)?;
    let mut sources = out.node_list(memory)?;
    if let Some(hub) = hub(out, |v| u64::from(out.degree(v)) * u64::from(inn.degree(v))) {
        // There is one part yet, and a node that is done is not reached both ways.
        lists.one(&state, hub, |_| true)?;
    }
    let mut batches = Batches { of: None, next: 0 };
    loop {
        let left = out.vertices((), |left: &mut u64, (), _, v, degree| {
            if !state.done.contains(v) {
                *left += 1 + u64::from(degree);
            }
        })?;
        if left == 0 {
            break;
        }
        if left <= (u64::from(n) + out.source().entries()) / REST {
            match rest(out, &state, &mut batch, &mut sources, memory) {
                // The next round makes the rest smaller, before the next try.
                Err(Error::Memory(_)) => {}
                found => {
                    found?;
                    break;
                }
            }
        }
        batches.fill(out, &state, &mut batch, memory)?;
        batch.drain_into(&mut sources)?;
        lists.round(&state, sources.as_slice()?, memory)?;
    }
    state.parent.flatten();
    Ok(state.parent.into_ids())
}

/// The components of the nodes not done, by Tarjan's algorithm on a copy of their lists
/// that keeps the entries inside one part. All that it holds is reserved before it reads a
/// list, and it changes the state after its last read, so an error leaves the state as it
/// was. `set` is empty before and after, and `nodes` is written over.
fn rest<'g, S: Source>(
    out: &EdgeMap<'_, 'g, S>,
    state: &State<'g>,
    set: &mut NodeSet<'g>,
    nodes: &mut NodeList<'g>,
    memory: &Memory,
) -> Result<(), Error> {
    const NONE: u32 = u32::MAX;
    out.vertices((), |(): &mut (), (), _, v, _| {
        if !state.done.contains(v) {
            set.insert(v);
        }
    })?;
    set.drain_into(nodes)?;
    let nodes = nodes.as_slice()?;
    let k = nodes.len();
    // The place of each node in the rest, by which the copy names it.
    let places = NodeArray::try_from_fn(memory, PAIRS, usize_of(out.nodes()), |_| {
        AtomicU32::new(NONE)
    })?;
    let place = out.per_node(one_segment(&places)?)?;
    // Node `i` has room for its whole list from `starts[i]`, and copies up to `ends[i]`.
    let mut starts = NodeArray::try_from_fn(memory, PAIRS, k, |_| 0_u64)?;
    let starts = one_segment_mut(&mut starts)?;
    let mut entries = 0;
    for (start, &v) in par::watched(starts.iter_mut().zip(nodes)) {
        *start = entries;
        entries += u64::from(out.degree(v));
    }
    let starts = &*starts;
    let mut ends = NodeArray::try_from_fn(memory, PAIRS, k, |_| AtomicU64::new(0))?;
    let copy = NodeArray::try_from_fn(memory, PAIRS, ix(entries), |_| AtomicU32::new(0))?;
    // The least index each node reaches, 0 before its visit and `NONE` once its component
    // is found; the nodes visited of components not found; and the nodes on the path from
    // the root, with their index. Their lists are read from the end.
    let mut low = NodeArray::try_from_fn(memory, PAIRS, k, |_| 0_u32)?;
    let mut open = NodeArray::try_from_fn(memory, PAIRS, k, |_| 0_u32)?;
    let mut path = NodeArray::try_from_fn(memory, PAIRS, k, |_| (0_u32, 0_u32))?;
    let low = one_segment_mut(&mut low)?;
    let open = one_segment_mut(&mut open)?;
    let path = one_segment_mut(&mut path)?;
    par::for_each_range(k, GRAIN, |r| {
        for (i, &v) in (0..).skip(r.start).zip(&nodes[r]) {
            place[v].store(i, Relaxed);
            set.insert(v);
        }
    });
    {
        let (ends, copy) = (one_segment(&ends)?, one_segment(&copy)?);
        let part = |v: Node<'g>| state.part[v.index()].load(Relaxed);
        let read = out.frontier_set(set, k as u64, |(): &mut (), row, _| {
            let i = usize_of(place[row.node].load(Relaxed));
            let mut at = starts[i];
            for &u in row.list {
                let to = place[u].load(Relaxed);
                if to != NONE && part(u) == part(row.node) {
                    copy[ix(at)].store(to, Relaxed);
                    at += 1;
                }
            }
            ends[i].store(at, Relaxed);
        });
        read.inspect_err(|_| set.clear())?;
    }
    let (copy, ends) = (one_segment(&copy)?, one_segment_mut(&mut ends)?);
    let (mut visited, mut opened, mut deep) = (0, 0, 0);
    for root in (0..).take(k) {
        let mut visit = (low[usize_of(root)] == 0).then_some(root);
        loop {
            if let Some(v) = visit.take() {
                visited += 1;
                low[usize_of(v)] = visited;
                (open[opened], path[deep]) = (v, (v, visited));
                (opened, deep) = (opened + 1, deep + 1);
                par::worked(1 + *ends[usize_of(v)].get_mut() - starts[usize_of(v)]);
            }
            let Some(&(v, index)) = path[..deep].last() else {
                break;
            };
            let v = usize_of(v);
            let end = ends[v].get_mut();
            if *end > starts[v] {
                *end -= 1;
                let u = copy[ix(*end)].load(Relaxed);
                if low[usize_of(u)] == 0 {
                    visit = Some(u);
                } else {
                    low[v] = low[v].min(low[usize_of(u)]);
                }
                continue;
            }
            deep -= 1;
            if let Some(&(before, _)) = path[..deep].last() {
                let before = usize_of(before);
                low[before] = low[before].min(low[v]);
            }
            if low[v] == index {
                while low[v] != NONE {
                    opened -= 1;
                    let u = usize_of(open[opened]);
                    low[u] = NONE;
                    state.join(nodes[u], nodes[v]);
                }
            }
        }
    }
    Ok(())
}

/// The nodes in batches that double: batch `b` holds those whose place in a random order,
/// out of the number of nodes, has `b` bits. Its first use makes it.
struct Batches {
    of: Option<NodeArray<u8>>,
    next: u8,
}

impl Batches {
    /// Fills `batch`, which is empty, with the nodes not done of the next batch that has
    /// some. The caller has seen that some node is not done.
    fn fill<'g, S: Source>(
        &mut self,
        plan: &EdgeMap<'_, 'g, S>,
        state: &State<'g>,
        batch: &mut NodeSet<'g>,
        memory: &Memory,
    ) -> Result<(), Error> {
        let of = match &self.of {
            Some(of) => of,
            None => {
                let n = u64::from(plan.nodes());
                self.of.insert(NodeArray::try_from_fn(
                    memory,
                    "strong components: batches",
                    ix(n),
                    |v| {
                        let v = u32::try_from(v).expect("a node");
                        let place = below(draw(SEED, Purpose::SCC_ORDER, [v, 0, 0, 0]), n);
                        #[expect(clippy::cast_possible_truncation, reason = "at most 64")]
                        let bits = (64 - place.leading_zeros()) as u8;
                        bits
                    },
                )?)
            }
        };
        let of = plan.per_node(one_segment(of)?)?;
        let mut taken = 0;
        while taken == 0 && self.next <= 64 {
            taken = plan.vertices((), |taken: &mut u64, (), _, v, _| {
                if of[v] == self.next && !state.done.contains(v) {
                    batch.insert(v);
                    *taken += 1;
                }
            })?;
            self.next += 1;
        }
        Ok(())
    }
}

/// A search from one source along the lists of one direction, and the nodes it reached.
struct Search<'p, 'g, S: Source> {
    walk: Traversal<'p, 'g, S>,
    seen: NodeSet<'g>,
}

impl<'p, 'g, S: Source> Search<'p, 'g, S> {
    /// A search along `lists`, whose reverse is `back`.
    fn new(
        lists: &'p EdgeMap<'p, 'g, S>,
        back: &'p EdgeMap<'p, 'g, S>,
        memory: &Memory,
    ) -> Result<Self, Error> {
        Ok(Self {
            walk: Traversal::new(lists, Some(back), memory)?,
            seen: lists.node_set(memory)?,
        })
    }

    /// Fills `seen` with the nodes that `s` reaches over `open` nodes.
    fn run(&mut self, s: Node<'g>, open: impl Fn(Node<'g>) -> bool + Sync) -> Result<(), Error> {
        let Self { walk, seen } = self;
        seen.insert(s);
        walk.start(&[s]);
        while !walk.is_empty() {
            walk.step(|v| !seen.contains(v) && open(v), |v, _| seen.insert(v))?;
        }
        Ok(())
    }
}

/// The out-lists and the in-lists of the graph, and a search along each.
struct Lists<'p, 'g, S: Source> {
    out: &'p EdgeMap<'p, 'g, S>,
    inn: &'p EdgeMap<'p, 'g, S>,
    searches: [Search<'p, 'g, S>; 2],
}

impl<'g, S: Source> Lists<'_, 'g, S> {
    /// A round from `sources`: the searches both ways, then the parts and the components
    /// they find. When the pairs of many sources do not fit, in the budget or in
    /// [`most_slots`], the round is cut in two
    /// halves, each a round of its own; the state is not changed before the searches end,
    /// so a cut round leaves it as it was. A source done by the first half searches only
    /// the nodes not done, inside its part, so it changes no part's split of a component.
    fn round(
        &mut self,
        state: &State<'g>,
        sources: &[Node<'g>],
        memory: &Memory,
    ) -> Result<(), Error> {
        if let &[s] = sources {
            if state.done.contains(s) {
                return Ok(());
            }
            let home = state.part[s.index()].load(Relaxed);
            return self.one(state, s, |u| {
                !state.done.contains(u) && state.part[u.index()].load(Relaxed) == home
            });
        }
        match self.many(state, sources, memory) {
            Err(Error::Memory(_)) => {
                let (first, second) = sources.split_at(sources.len() / 2);
                self.round(state, first, memory)?;
                self.round(state, second, memory)
            }
            done => done,
        }
    }

    /// A round of many sources, which keeps the pairs each search finds.
    fn many(
        &mut self,
        state: &State<'g>,
        sources: &[Node<'g>],
        memory: &Memory,
    ) -> Result<(), Error> {
        let frontier = self.searches[0].walk.frontier();
        let n = u64::from(self.out.nodes());
        let most = (
            n.saturating_mul(sources.len() as u64),
            most_slots(n, self.out.source().entries()),
        );
        let ahead = reach(self.out, state, sources, most, frontier, memory)?;
        let back = reach(self.inn, state, sources, most, frontier, memory)?;
        for (pairs, forward) in [(&ahead, true), (&back, false)] {
            par::for_each_range(pairs.slots.len(), GRAIN, |r| {
                for i in r {
                    let Some((v, s)) = pairs.pair(i) else {
                        continue;
                    };
                    let (Some(v), Some(s)) = (self.out.node(v), self.out.node(s)) else {
                        continue;
                    };
                    state.found(v, s, forward);
                    if forward && back.contains(v.get(), s.get()) {
                        state.join(v, s);
                    }
                }
            });
        }
        Ok(())
    }

    /// A round of the one source `s` over `open` nodes: the nodes it reaches each way are
    /// node sets, and the two searches run at once, for one alone has few nodes a step on a
    /// graph of long paths.
    fn one(
        &mut self,
        state: &State<'g>,
        s: Node<'g>,
        open: impl Fn(Node<'g>) -> bool + Sync,
    ) -> Result<(), Error> {
        let mut runs = self.searches.each_mut().map(|search| (search, Ok(())));
        par::for_each_chunk_mut(&mut runs, NonZeroUsize::MIN, |_, runs| {
            for (search, result) in runs {
                *result = search.run(s, &open);
            }
        });
        for (_, result) in runs {
            result?;
        }
        let [ahead, back] = self.searches.each_mut().map(|search| &mut search.seen);
        ahead.sum(|v| {
            state.found(v, s, true);
            if back.contains(v) {
                state.join(v, s);
            }
            0
        });
        back.sum(|v| {
            state.found(v, s, false);
            0
        });
        ahead.clear();
        back.clear();
        Ok(())
    }
}

/// The pairs (node, source) of the search from `sources` along the lists of `plan`,
/// each inside the part of its source: at most `most.0` of them, in at most `most.1`
/// slots.
fn reach<'g, S: Source>(
    plan: &EdgeMap<'_, 'g, S>,
    state: &State<'g>,
    sources: &[Node<'g>],
    most: (u64, u64),
    frontier: &mut Frontier<'g>,
    memory: &Memory,
) -> Result<Pairs, Error> {
    let mut pairs = Pairs::new(memory, sources.len().saturating_mul(4), most.0, most.1)?;
    par::for_each_range(sources.len(), GRAIN, |r| {
        for &s in &sources[r] {
            pairs.insert(s.get(), s.get(), mark(0));
        }
    });
    pairs.len = sources.len() as u64;
    frontier.start(sources);
    let mut step = 0;
    frontier.rounds(|now, next| {
        let (old, new) = (mark(step), mark(step + 1));
        let home = |v: Node<'g>| state.part[v.index()].load(Relaxed);
        let open = |v: Node<'g>, u: Node<'g>| !state.done.contains(u) && home(u) == home(v);
        // New sources times degree bound what the step adds, from the index alone. The
        // set grows by that bound while it is at most the nodes or the pairs already
        // held, so it stays a small multiple of the per-node state and the pairs found.
        // Past that, each task of the frontier gets the tighter bound of new sources
        // times the targets in the same part, which reads its lists, and a call takes as
        // many tasks as there is room for.
        let fresh = |v: Node<'g>| pairs.sources(v.get(), old).count() as u64;
        let total = now.sum(|v| fresh(v).saturating_mul(plan.degree(v).into()));
        let cheap = pairs.room().max(pairs.len).max(plan.nodes().into());
        let push = |set: &Pairs, added: &mut u64, row: Row<'_, 'g>| {
            let v = row.node;
            for &u in row.list {
                if !open(v, u) {
                    continue;
                }
                for s in set.sources(v.get(), old) {
                    if set.insert(u.get(), s, new) {
                        *added += 1;
                        next.insert(u);
                    }
                }
            }
            set.age(v.get(), old);
        };
        if total <= cheap {
            pairs.make_room(total, memory)?;
            let (set, most) = (&pairs, now.small_len().unwrap_or(plan.nodes().into()));
            pairs.len += plan.frontier_set(now, most, |added, row, _| push(set, added, row))?;
        } else {
            let cut = now.cut()?;
            let tasks = cut.len();
            // A bound per task, and the value of each task of a call.
            let _held = memory.reserve(
                PAIRS,
                MemoryKind::Anonymous,
                (2 * tasks as u64).saturating_mul(size_of::<Result<u64, Error>>() as u64),
            )?;
            let bounds = par::map_ranges(tasks, NonZeroUsize::MIN, |r| {
                plan.frontier_task(cut.task(r.start), false, |sum: &mut u64, row, _| {
                    let open = row.list.iter().filter(|&&u| open(row.node, u)).count() as u64;
                    *sum = sum.saturating_add(fresh(row.node).saturating_mul(open));
                })
            });
            let bounds = bounds.into_iter().collect::<Result<Vec<u64>, Error>>()?;
            let mut at = 0;
            while at < tasks {
                pairs.make_room(bounds[at], memory)?;
                let (mut end, mut need) = (at + 1, bounds[at]);
                while end < tasks && need.saturating_add(bounds[end]) <= pairs.room() {
                    need += bounds[end];
                    end += 1;
                }
                let set = &pairs;
                let added = par::map_ranges(end - at, NonZeroUsize::MIN, |r| {
                    let task = cut.task(at + r.start);
                    plan.frontier_task(task, true, |added, row, _| push(set, added, row))
                });
                pairs.len += added.into_iter().sum::<Result<u64, Error>>()?;
                at = end;
            }
            cut.unmark();
        }
        debug_assert!(
            pairs.len <= pairs.slots.len() as u64 / 2,
            "load above one half"
        );
        step += 1;
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;
    use everygraph_core::par::{Stopped, Watch};

    use super::*;
    use crate::edge_map::{Raw, Settings};

    /// A rest that does not fit is refused before a list is read, whichever of its arrays
    /// is the first without room, and leaves the set empty and the state as it was; one that
    /// fits reads each list once.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn a_rest_that_does_not_fit_reads_no_list() {
        // Cycles of 3 nodes, each with an arc to the next.
        let n = 300_u32;
        let mut targets = Vec::new();
        let mut offsets = vec![0_u64];
        for v in 0..n {
            targets.push(if v % 3 == 2 { v - 2 } else { v + 1 });
            targets.extend((v % 3 == 0 && v + 3 < n).then_some(v + 3));
            offsets.push(targets.len() as u64);
        }
        let csr = Raw::new(&offsets, &targets).unwrap();
        let large = Memory::unlimited();
        let run = |bytes: u64| {
            EdgeMap::with(&csr, &large, Settings::default(), |out| {
                let mut state = State {
                    part: NodeArray::try_from_fn(&large, "parts", 300, |_| AtomicU64::new(0))
                        .unwrap(),
                    done: out.node_set(&large).unwrap(),
                    parent: out.node_cells(&large).unwrap(),
                };
                let mut set = out.node_set(&large).unwrap();
                let memory = Memory::from(Arc::new(Budget::new(bytes)));
                let mut nodes = out.node_list(&large).unwrap();
                let found = rest(&out, &state, &mut set, &mut nodes, &memory);
                assert_eq!(set.sum(|_| 1), 0, "{bytes} B leave the set with nodes");
                let (read, done) = (out.work().entries, state.done.sum(|_| 1));
                match found {
                    Ok(()) => {
                        state.parent.flatten();
                        let labels = state.parent.into_ids();
                        assert!((0..n).all(|v| labels[ix(v.into())].load(Relaxed) == v / 3 * 3));
                        assert_eq!((read, done), (targets.len() as u64, u64::from(n)));
                        true
                    }
                    Err(e) => {
                        assert!(matches!(e, Error::Memory(_)), "{e}");
                        assert_eq!((read, done), (0, 0), "{bytes} B");
                        false
                    }
                }
            })
        };
        // 40 bytes a node and 4 an entry; the reservations may be longer.
        let all = 40 * u64::from(n) + 4 * targets.len() as u64;
        let fits: Vec<bool> = (0..2 * all).step_by(64).map(run).collect();
        assert!(fits.is_sorted() && !fits[0] && fits[fits.len() - 1]);
    }

    /// The tasks of a large set may not fit once the copy does: no list is read, and the set
    /// is empty for the rounds that go on.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "safe code; Miri checks the unsafe code, which the framework tests reach"
    )]
    fn a_rest_whose_tasks_do_not_fit_leaves_the_set_empty() {
        // More than 1,024 marked words, which a pass cuts into tasks.
        let n = 64 * 2048;
        let offsets: Vec<u64> = (0..=n).map(|_| 0).collect();
        let csr = Raw::new(&offsets, &[]).unwrap();
        let large = Memory::unlimited();
        EdgeMap::with(&csr, &large, Settings::default(), |out| {
            let measured = Arc::new(Budget::unlimited());
            drop(out.node_set(&Memory::from(Arc::clone(&measured))).unwrap());
            let own = Memory::from(Arc::new(Budget::new(measured.peak())));
            let mut set = out.node_set(&own).unwrap();
            let state = State {
                part: NodeArray::try_from_fn(&large, "parts", ix(n), |_| AtomicU64::new(0))
                    .unwrap(),
                done: out.node_set(&large).unwrap(),
                parent: out.node_cells(&large).unwrap(),
            };
            let mut nodes = out.node_list(&large).unwrap();
            let e = rest(&out, &state, &mut set, &mut nodes, &large).unwrap_err();
            assert!(matches!(e, Error::Memory(_)), "{e}");
            assert_eq!(set.sum(|_| 1), 0);
        });
    }

    /// What a node's pairs make a body do is not bounded by its entries: a search of them
    /// ends soon after a stop, whichever way it goes through them.
    #[test]
    fn a_search_of_the_pairs_sees_a_stop() {
        let pairs = Pairs::new(&Memory::unlimited(), 1 << 11, 1 << 20, 1 << 20).unwrap();
        for s in 0..1000 {
            pairs.insert(7, s, OLD);
        }
        let of_all: [fn(&Pairs); 3] = [
            |p| _ = p.insert(7, 999, OLD),
            |p| assert!(p.contains(7, 999)),
            |p| assert_eq!(p.sources(7, OLD).count(), 1000),
        ];
        for search in of_all {
            let (watch, done) = (Arc::new(Watch::default()), AtomicU64::new(0));
            let out = par::with_threads_until(NonZeroUsize::MIN, &watch, || {
                watch.stop();
                for _ in 0..1_000_000 {
                    search(&pairs);
                    done.fetch_add(1, Relaxed);
                }
            });
            assert_eq!(out, Ok(Err(Stopped)));
            // A search tells of at least 992 of its 1000 slots.
            assert!(done.into_inner() <= (1 << 16) / 992 + 1);
        }
    }

    #[test]
    fn pairs_grow_and_keep_their_marks() {
        let memory = Memory::unlimited();
        let mut pairs = Pairs::new(&memory, 1, 1 << 20, 1 << 20).unwrap();
        for v in 0..3000 {
            for s in [v, v + 1] {
                assert!(pairs.insert(v, s, mark(v % 2)));
                assert!(!pairs.insert(v, s, mark(0)));
            }
            pairs.len += 2;
            if pairs.room() < 2 {
                pairs.make_room(2, &memory).unwrap();
            }
        }
        assert!(pairs.slots.len() >= 2 * 6000);
        let mut out: Vec<u32> = pairs.sources(7, mark(1)).collect();
        out.sort_unstable();
        assert_eq!(out, [7, 8]);
        pairs.age(7, mark(1));
        assert_eq!(pairs.sources(7, mark(1)).count(), 0);
        assert_eq!(pairs.sources(8, mark(0)).count(), 2);
        assert!(pairs.contains(2999, 3000) && !pairs.contains(2999, 2998));
    }
}
