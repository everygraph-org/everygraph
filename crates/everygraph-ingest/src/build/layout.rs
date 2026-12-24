// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How the items are cut: buckets of consecutive source nodes, with exact boundaries
//! from the item counts of the first pass, grouped into rounds that are finished one at
//! a time; the first rounds are filled in memory, the others spilled.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU32, Ordering};

use everygraph_core::{
    InsufficientBudget, Memory, MemoryError, MemoryKind, NodeArray, Reservation, Rounding, index,
    usize_of, widen,
};
use everygraph_format::adjacency::{events_section_bytes, index_bytes_bound, record_bound};
use everygraph_format::identity;

use super::columns::Item;
use super::fill::{SPILL_BUFFER, SPILL_BUFFERS, record};
use super::finish::ROUND_ENTRY;
use super::needs::DIRECTORY;
use super::{BuildError, Regime, SLACK_SHIFT, Tuning};

/// Bytes per item, which depend on what an item carries.
#[derive(Clone, Copy, Debug)]
pub(super) struct Costs {
    /// While its bucket waits: the item and its source local to the bucket (`u16`), in
    /// memory or in a spill record.
    pub(super) item: u64,
    /// While its bucket is finished: the item sorted, the record bytes (at most 4), the
    /// multiplicity when events are kept (`u32`), and a `u64` per stored column.
    pub(super) finish: u64,
}

impl Costs {
    /// The costs of items `T` with `columns` stored columns.
    pub(super) fn of<T: Item>(events: bool, columns: usize) -> Self {
        let size = widen(size_of::<T>());
        Self {
            item: (2 + size).max(widen(record::<T>())),
            finish: size + 4 + if events { 4 } else { 0 } + 8 * widen(columns),
        }
    }
}
/// Bytes of a cell of the scatter table: a count and a part of two columns.
const CELL_BYTES: u64 = 8 + 32;
/// The scatter table is kept below this by grouping text blocks.
const TABLE_LIMIT: u64 = 1 << 28;
/// Buckets hold at least this many items unless their nodes run out, so that the
/// bucket directory stays small next to the items.
const MIN_BUCKET_ITEMS: u64 = 1 << 12;

/// Bytes a bucket needs while it is finished: [`Costs::finish`] per item, the control
/// bytes of the records (`⌈d/4⌉` per list), per node two counts, a degree and a record
/// length, and its entry in the lists of its round.
pub(super) fn finish_bytes(items: u64, nodes: u64, costs: Costs) -> u64 {
    items * costs.finish + items.div_ceil(4) + nodes * (4 + 4 + 4 + 8 + 1) + 64 + ROUND_ENTRY
}

/// The memory of the cut: what is free when it is made, and what it keeps.
#[derive(Clone, Copy, Debug)]
pub(super) struct CutMemory {
    /// Free while the items are read and sent to their buckets, once the item counts are
    /// given back.
    pub(super) reading: u64,
    /// Free after the reads, when the blocks they hold are given back: the rounds loaded
    /// from spill files, the index, the `.events` section, the graph identity and a column
    /// digest.
    pub(super) after: u64,
    /// Each thread's batch of spilled items, held while the items are read when a round
    /// spills.
    pub(super) batches: u64,
    /// The buffers held while the lists are finished (`lists::list_buffers`).
    pub(super) lists: u64,
    /// Whether the graph identity is computed from these lists: the out-adjacency's, not
    /// the in-adjacency's; then, the most the digest of one of its columns holds after
    /// it (`columns::Layouts::digest`).
    pub(super) identity: Option<u64>,
    /// How the budget's pages round a buffer.
    pub(super) rounding: Rounding,
}

/// What the cut holds beside what the build held before it, stage by stage (the
/// holders of `needs::Cut`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Holders {
    /// Until the lists are finished: where each bucket starts.
    pub(super) directory: u64,
    /// While the items are read: the spill files' write buffers and each thread's batch,
    /// when a round spills.
    pub(super) spill: u64,
    /// While the items are read: the resident items and their scatter table.
    pub(super) items: u64,
    /// After the reads: the buffers of the lists.
    pub(super) lists: u64,
    /// After the reads: the most of the resident items with a round being finished, and
    /// of the steps checked against [`CutMemory::after`] (a spilled round loaded and finished
    /// among them) with what the cut keeps free of them, beyond the list buffers.
    pub(super) finishing: u64,
}

/// The lengths of the lists a cut is made of.
#[derive(Clone, Copy)]
pub(super) enum Lengths<'a> {
    /// The items of each node.
    Counted(&'a NodeArray<AtomicU32>),
    /// Before they are counted: `items` items, and a list of `longest` of them. The cut of
    /// these holds no more than one of any such lists that fits its memory.
    Known { items: u64, longest: u64 },
}

impl Lengths<'_> {
    /// The items of every node together.
    pub(super) fn items(self) -> u64 {
        match self {
            Self::Counted(counts) => values(counts).map(u64::from).sum(),
            Self::Known { items, .. } => items,
        }
    }

    /// The `n` longest lists of `nodes`, longest first: of lists not counted, the longest
    /// one, and no item in the others.
    pub(super) fn longest(self, nodes: u32, n: usize) -> Vec<u64> {
        match self {
            Self::Counted(counts) => longest(values(counts).map(u64::from), n),
            Self::Known { items, longest } => {
                let mean = items.div_ceil(u64::from(nodes).max(1));
                let mut lists = vec![0; n.min(usize_of(nodes))];
                if let Some(first) = lists.first_mut() {
                    *first = longest.max(mean);
                }
                lists
            }
        }
    }
}

/// The counts in node order.
pub(super) fn values(counts: &NodeArray<AtomicU32>) -> impl Iterator<Item = u32> + '_ {
    counts.iter().map(|c| c.load(Ordering::Relaxed))
}

/// The `n` largest of `lengths`, largest first.
pub(super) fn longest(lengths: impl Iterator<Item = u64>, n: usize) -> Vec<u64> {
    let mut heap = BinaryHeap::with_capacity(n + 1);
    for length in lengths {
        if heap.len() < n || heap.peek().is_some_and(|&Reverse(least)| least < length) {
            heap.push(Reverse(length));
            if heap.len() > n {
                heap.pop();
            }
        }
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|Reverse(l)| l)
        .collect()
}

/// The items to cut.
#[derive(Clone, Copy, Debug)]
pub(super) struct Uncut {
    pub(super) nodes: u32,
    /// The most items there are, known before they are counted.
    pub(super) most: u64,
    /// The blocks they are read in.
    pub(super) blocks: usize,
    pub(super) events: bool,
    pub(super) costs: Costs,
}

/// The most a bucket holds, unless one node has more items.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    items: u64,
    nodes: u64,
}

impl Limits {
    /// The limits of a cut with `reading` bytes free while the items are read, of which
    /// a quarter finishes a round: about eight buckets.
    pub(super) fn new(reading: u64, costs: Costs, tuning: &Tuning) -> Self {
        let per_item = finish_bytes(1 << 20, 0, costs) >> 20;
        Self {
            // A bucket is lent as one slice of the bucket columns, so it is cut at a
            // segment's rows unless one node has more.
            items: (kept(reading) / 32 / per_item)
                .max(MIN_BUCKET_ITEMS)
                .min(1 << tuning.segment_bits),
            nodes: u64::from(tuning.bucket_nodes),
        }
    }

    /// The most buckets that at most `items` items of `nodes` nodes are cut in: a bucket
    /// closed by its items holds more than the limit together with the next one.
    fn buckets(self, nodes: u32, items: u64) -> u64 {
        let nodes = u64::from(nodes);
        let most = nodes / self.nodes + items.saturating_mul(2) / self.items + 1;
        most.min(nodes)
    }

    /// Bytes of the bucket directory ([`Layout`]) of at most `items` items of `nodes`
    /// nodes.
    pub(super) fn directory_bytes(self, nodes: u32, items: u64) -> u64 {
        const ENTRY: u64 = widen(size_of::<u32>() + size_of::<u64>() + size_of::<usize>());
        (self.buckets(nodes, items) + 1) * ENTRY + windows(nodes) * widen(size_of::<u32>())
    }

    /// Calls `f` with each bucket of the nodes that have these item counts, in order.
    fn each_bucket(self, counts: impl Iterator<Item = u32>, mut f: impl FnMut(Bucket)) {
        let mut bucket = Bucket::default();
        for d in counts {
            let d = u64::from(d);
            let nodes = bucket.nodes;
            if nodes == self.nodes || (nodes > 0 && bucket.items + d > self.items) {
                let (first, before) = (bucket.first + nodes, bucket.before + bucket.items);
                f(bucket);
                bucket = Bucket {
                    first,
                    before,
                    ..Bucket::default()
                };
            }
            bucket.nodes += 1;
            bucket.items += d;
        }
        if bucket.nodes > 0 {
            f(bucket);
        }
    }
}

/// Consecutive source nodes whose items are held, spilled and finished together.
#[derive(Clone, Copy, Debug, Default)]
struct Bucket {
    first: u64,
    nodes: u64,
    /// The items of the buckets before it.
    before: u64,
    items: u64,
}

impl Bucket {
    /// `items` items of `nodes` nodes, as if they were one bucket.
    fn whole(items: u64, nodes: u64) -> Self {
        Self {
            nodes,
            items,
            ..Self::default()
        }
    }

    /// Bytes to finish it.
    fn finish_bytes(self, costs: Costs) -> u64 {
        finish_bytes(self.items, self.nodes, costs)
    }

    /// Bytes to load it from a spill file and finish it, with nothing resident.
    fn spilled_bytes(self, costs: Costs) -> u64 {
        costs.item * self.items + self.finish_bytes(costs)
    }
}

/// Rounds of consecutive buckets: each holds as many as its limit does, and one at least.
#[derive(Clone, Copy, Debug)]
struct Rounds {
    limit: u64,
    count: usize,
    /// Bytes of the last round.
    last: u64,
    /// Bytes of the largest one.
    largest: u64,
}

impl Rounds {
    fn within(limit: u64) -> Self {
        Self {
            limit,
            count: 0,
            last: 0,
            largest: 0,
        }
    }

    /// Adds a bucket of `bytes`, and says whether it starts a round.
    fn add(&mut self, bytes: u64) -> bool {
        let starts = self.count == 0 || self.last + bytes > self.limit;
        if starts {
            self.count += 1;
            self.last = 0;
        }
        self.last += bytes;
        self.largest = self.largest.max(self.last);
        starts
    }
}

/// How the items are cut, but for where each bucket starts: what a plan of the build
/// needs of its cut.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sizing {
    items: Uncut,
    limits: Limits,
    /// The most a round of resident buckets is finished in, and one of spilled buckets
    /// loaded and finished in.
    round_limits: (u64, u64),
    /// Buckets below this are filled in memory; the others go to spill files.
    resident: usize,
    /// The rounds they are finished in.
    pub(super) resident_rounds: usize,
    /// Text blocks per block of the scatter.
    pub(super) group: usize,
    /// The most of the steps after the reads, a spilled round loaded and finished among
    /// them: what is free for them once the reads are given back, beside the list
    /// buffers.
    pub(super) largest_step: u64,
    /// What the cut holds, and what it found too large for its memory.
    holders: Holders,
    refused: Option<InsufficientBudget>,
}

/// What a cut needs of the lists as a whole.
struct Lists {
    items: u64,
    /// The longest lists, longest first, at most one for each thread.
    longest: Vec<u64>,
    /// The longest one.
    one_node: u64,
    /// Bytes to load the largest bucket from a spill file and finish it.
    largest: u64,
    /// The rounds when nothing is resident.
    rounds: u64,
}

impl Lists {
    fn of(lengths: Lengths<'_>, items: Uncut, limits: Limits, after: u64, threads: usize) -> Self {
        let costs = items.costs;
        let longest = lengths.longest(items.nodes, threads);
        let one_node = longest.first().copied().unwrap_or(0);
        let (total, largest, rounds) = match lengths {
            Lengths::Counted(counts) => {
                let (mut total, mut largest) = (0, 0);
                let mut rounds = Rounds::within(after);
                limits.each_bucket(values(counts), |bucket| {
                    total += bucket.items;
                    let bytes = bucket.spilled_bytes(costs);
                    largest = largest.max(bytes);
                    rounds.add(bytes);
                });
                (total, largest, widen(rounds.count))
            }
            Lengths::Known { items: total, .. } => {
                let bytes = Bucket::whole(total, items.nodes.into()).spilled_bytes(costs);
                let largest = Bucket::whole(one_node, 1).spilled_bytes(costs);
                (total, largest, bytes.div_ceil(after.max(1)))
            }
        };
        Self {
            items: total,
            longest,
            one_node,
            largest,
            rounds,
        }
    }
}

/// Which buckets are resident, and the rounds the lists are finished in.
struct Placed {
    /// Buckets below this are filled in memory.
    resident: usize,
    /// What the resident items take, their scatter table with them; 0 for items that were
    /// not counted, which take what the memory leaves.
    items_bytes: u64,
    /// The most of the resident items with a round of them being finished; 0 likewise.
    finishing: u64,
    finished: Rounds,
    spilled: Rounds,
}

impl Placed {
    /// The longest prefix of buckets that fits in `resident_limit` bytes with its scatter
    /// table; its rounds take `round_bytes`, and the others `after`.
    fn of(
        lengths: Lengths<'_>,
        items: Uncut,
        limits: Limits,
        tuning: &Tuning,
        (resident_limit, round_bytes, after): (u64, u64, u64),
    ) -> Self {
        let Uncut { blocks, costs, .. } = items;
        let bytes_of = |items: u64, buckets: usize| {
            costs.item * items
                + scatter_table(blocks, buckets).1
                + scatter_rest(items, buckets, tuning.segment_bits)
        };
        let fits = |items, bytes| bytes <= resident_limit && items <= tuning.resident_items;
        let (mut resident, mut resident_items, mut items_bytes) = (0, 0, 0);
        let mut finished = Rounds::within(round_bytes);
        let mut spilled = Rounds::within(after);
        match lengths {
            Lengths::Counted(counts) => limits.each_bucket(values(counts), |bucket| {
                if spilled.count == 0 {
                    let (next, items) = (resident + 1, bucket.before + bucket.items);
                    let bytes = bytes_of(items, next);
                    if fits(items, bytes) {
                        (resident, resident_items, items_bytes) = (next, items, bytes);
                        finished.add(bucket.finish_bytes(costs));
                        return;
                    }
                }
                spilled.add(bucket.spilled_bytes(costs));
            }),
            Lengths::Known { items, .. } => {
                if !fits(items, bytes_of(items, 1)) {
                    let most = (resident_limit / costs.item).min(tuning.resident_items);
                    let rest = Bucket::whole(items.saturating_sub(most), 0);
                    let rounds = rest.spilled_bytes(costs).div_ceil(after.max(1));
                    spilled.count = usize::try_from(rounds).unwrap_or(usize::MAX);
                }
            }
        }
        Self {
            resident,
            items_bytes,
            finishing: costs.item * resident_items + finished.largest,
            finished,
            spilled,
        }
    }
}

impl Sizing {
    /// Cuts `items`, lists of `lengths`, within the memory of `work` on `threads`
    /// threads, and checks every later step that could be refused for memory, so that a
    /// refusal comes before any work: it keeps the first step too large for its memory
    /// ([`checked`](Self::checked)). It reads counted lengths a few times and holds nothing
    /// that grows with them. The cut of lengths that are not counted is for a plan: it says
    /// what a cut holds, and has no buckets.
    ///
    /// # Errors
    ///
    /// [`BuildError::Memory`] when a node has more items than a segment of the bucket
    /// columns holds (its list could not be lent as one slice);
    /// [`BuildError::TooLarge`] for an index or `.events` section larger than one buffer
    /// of this target.
    pub(super) fn of(
        lengths: Lengths<'_>,
        items: Uncut,
        work: CutMemory,
        tuning: &Tuning,
        threads: usize,
    ) -> Result<Self, BuildError> {
        let Uncut {
            nodes,
            most,
            blocks,
            events,
            costs,
        } = items;
        let limits = Limits::new(work.reading, costs, tuning);
        let directory = limits.directory_bytes(nodes, most);
        let after = kept(work.after.saturating_sub(directory)).saturating_sub(work.lists);
        let free = work.reading.saturating_sub(directory);
        let reading = kept(free).saturating_sub(work.batches + work.lists);

        let lists = Lists::of(lengths, items, limits, after, threads);
        let total = lists.items;
        debug_assert!(total <= most, "{total} items of at most {most}");
        // A plan of lengths that are not counted refuses nothing on them.
        let counted = matches!(lengths, Lengths::Counted(_));
        if counted && lists.one_node > 1 << tuning.segment_bits {
            return Err(BuildError::Memory(MemoryError::AllocationFailed {
                purpose: "the items of one node",
                bytes: costs.item * lists.one_node,
            }));
        }
        // After the lists: the index, then the `.events` section built in memory and
        // copied once. Entries and events are at most the items; records at most
        // `⌈d/4⌉ + 4d` bytes per list.
        let records = record_bound(total) + u64::from(nodes);
        let index = index_bytes_bound(u64::from(nodes), total, records).unwrap_or(u64::MAX);
        let events_section = if events {
            events_section_bytes(total, total).map_or(u64::MAX, |b| b.saturating_mul(2))
        } else {
            0
        };
        // The graph identity, computed from the lists written (`identity::compute`).
        let identity = if work.identity.is_some() {
            identity::pass_bytes(
                u64::from(nodes),
                total,
                records,
                events.then_some(total),
                &lists.longest,
                work.rounding,
            )
        } else {
            0
        };
        // The identity pass reads each part of the index and the whole `.events` section
        // into one buffer when the sink is not mapped: only wasm32 limits one.
        if counted && index.max(events_section / 2) > identity::MAX_READ {
            return Err(BuildError::TooLarge(
                "an index or .events section larger than one buffer of this target",
            ));
        }
        let steps = [
            ("the largest bucket of lists", lists.largest),
            ("the adjacency index", index),
            ("the .events section", events_section),
            ("the graph identity", identity),
            ("a column digest", work.identity.unwrap_or(0)),
        ];
        let mut refused = steps
            .iter()
            .find(|&&(_, needed)| needed > after)
            .map(|&(purpose, needed)| InsufficientBudget::new(purpose, needed, after));
        // Beside the resident items: one round of finishing, and a write buffer for each
        // round that spills when nothing is resident, since the rounds of a part of the
        // buckets are no more.
        let round_bytes = (reading / 4).max(lists.largest);
        let write_buffers = lists.rounds.saturating_mul(SPILL_BUFFER);
        let resident_limit = reading.saturating_sub(round_bytes.saturating_add(write_buffers));
        let room = (resident_limit, round_bytes, after);
        let placed = Placed::of(lengths, items, limits, tuning, room);

        // A spilled round is loaded whole, and its buckets are finished together.
        let step = steps.iter().map(|&(_, needed)| needed).max().unwrap_or(0);
        let step = step.max(placed.spilled.largest);
        let spill = match placed.spilled.count {
            0 => 0,
            rounds => widen(rounds).saturating_mul(SPILL_BUFFER) + work.batches,
        };
        if spill.saturating_add(placed.items_bytes) > free {
            refused = refused.or(Some(InsufficientBudget::new(
                SPILL_BUFFERS,
                spill,
                free.saturating_sub(placed.items_bytes),
            )));
        }
        Ok(Self {
            items,
            limits,
            round_limits: (round_bytes, after),
            resident: placed.resident,
            resident_rounds: placed.finished.count,
            group: scatter_table(blocks, placed.resident).0,
            largest_step: step,
            holders: Holders {
                directory,
                spill,
                items: placed.items_bytes,
                lists: work.lists,
                finishing: (room_for(step + work.lists) - work.lists).max(placed.finishing),
            },
            refused,
        })
    }

    /// Whether it found no step too large for its memory.
    pub(super) fn fits(&self) -> bool {
        self.refused.is_none()
    }

    /// This cut, unless it found a step too large for its memory.
    ///
    /// # Errors
    ///
    /// [`BuildError::Budget`] for the first such step.
    pub(super) fn checked(self) -> Result<Self, BuildError> {
        match self.refused {
            Some(refused) => Err(BuildError::Budget(refused)),
            None => Ok(self),
        }
    }

    /// What each item costs.
    pub(super) fn costs(&self) -> Costs {
        self.items.costs
    }

    /// What the cut holds beside what the build held before it.
    pub(super) fn holders(&self) -> Holders {
        self.holders
    }
}

/// The cut of the items: its [`Sizing`], and the directory of its buckets.
#[derive(Debug)]
pub(super) struct Layout {
    pub(super) sizing: Sizing,
    /// First node of each bucket, then the node count.
    pub(super) starts: Vec<u32>,
    /// Items before each bucket, then the total.
    pub(super) offsets: Vec<u64>,
    /// First bucket of each round, then the bucket count.
    pub(super) rounds: Vec<usize>,
    /// The first bucket of each window of `2^WINDOW_BITS` nodes.
    windows: Vec<u32>,
    _directory: Reservation,
}

const WINDOW_BITS: u32 = 16;

/// Windows of `2^WINDOW_BITS` nodes, the end of `nodes` nodes in the last.
fn windows(nodes: u32) -> u64 {
    u64::from(nodes >> WINDOW_BITS) + 1
}

impl Layout {
    /// The buckets of `sizing`, made of the same `counts`, their directory held in
    /// `memory`.
    ///
    /// # Errors
    ///
    /// [`BuildError::Budget`] when `memory` does not hold the directory.
    pub(super) fn new(
        counts: impl Iterator<Item = u32>,
        sizing: Sizing,
        memory: &Memory,
    ) -> Result<Self, BuildError> {
        let Uncut {
            nodes, most, costs, ..
        } = sizing.items;
        let directory =
            memory.reserve(DIRECTORY, MemoryKind::Anonymous, sizing.holders.directory)?;
        let entries = index(sizing.limits.buckets(nodes, most)) + 1;
        let mut starts = Vec::with_capacity(entries);
        let mut offsets = Vec::with_capacity(entries);
        let mut rounds = Vec::with_capacity(entries);
        let (resident, spilled) = sizing.round_limits;
        let mut finished = Rounds::within(resident);
        let mut spilled = Rounds::within(spilled);
        let mut total = 0;
        sizing.limits.each_bucket(counts, |bucket| {
            let b = starts.len();
            let starts_round = if b < sizing.resident {
                finished.add(bucket.finish_bytes(costs))
            } else {
                spilled.add(bucket.spilled_bytes(costs))
            };
            if starts_round {
                rounds.push(b);
            }
            starts.push(u32::try_from(bucket.first).expect("a node"));
            offsets.push(bucket.before);
            total = bucket.before + bucket.items;
        });
        rounds.push(starts.len());
        starts.push(nodes);
        offsets.push(total);
        debug_assert!(starts.len() <= entries, "the directory holds every bucket");
        let mut first_buckets = Vec::with_capacity(index(windows(nodes)));
        first_buckets.extend((0..=(nodes >> WINDOW_BITS)).map(|w| {
            let node = w << WINDOW_BITS;
            let b = starts.partition_point(|&s| s <= node).saturating_sub(1);
            u32::try_from(b).expect("fewer buckets than nodes")
        }));
        Ok(Self {
            sizing,
            starts,
            offsets,
            rounds,
            windows: first_buckets,
            _directory: directory,
        })
    }

    /// Number of buckets.
    pub(super) fn buckets(&self) -> usize {
        self.starts.len() - 1
    }

    /// The bucket of node `v`.
    pub(super) fn bucket_of(&self, v: u32) -> usize {
        let w = usize_of(v >> WINDOW_BITS);
        let low = usize_of(self.windows[w]);
        let high = self
            .windows
            .get(w + 1)
            .map_or(self.buckets(), |&b| usize_of(b) + 1)
            .min(self.buckets());
        low + self.starts[low..high].partition_point(|&s| s <= v) - 1
    }

    /// Buckets `..resident()` are filled in memory.
    pub(super) fn resident(&self) -> usize {
        self.sizing.resident
    }

    /// Items of the resident buckets.
    pub(super) fn resident_items(&self) -> u64 {
        self.offsets[self.resident()]
    }

    /// Number of rounds.
    pub(super) fn round_count(&self) -> usize {
        self.rounds.len().saturating_sub(1)
    }

    /// In memory, or with spills.
    pub(super) fn regime(&self) -> Regime {
        if self.resident() == self.buckets() {
            Regime::InMemory
        } else {
            Regime::OnDisk
        }
    }
}

/// What a plan uses of `room` bytes free: all but the part kept free of every plan.
fn kept(room: u64) -> u64 {
    room - (room >> SLACK_SHIFT)
}

/// The least memory free of which what is kept free of every plan leaves `bytes`.
fn room_for(bytes: u64) -> u64 {
    // Enough: a sixteenth of it is no more than the fifteenth of `bytes` added.
    let mut room = bytes.saturating_add(bytes / ((1 << SLACK_SHIFT) - 1));
    while room > 0 && (room - 1) - ((room - 1) >> SLACK_SHIFT) >= bytes {
        room -= 1;
    }
    room
}

/// Text blocks per scatter block, and the bytes of the scatter table, for `buckets`
/// buckets: blocks are grouped so that the table stays below [`TABLE_LIMIT`].
fn scatter_table(blocks: usize, buckets: usize) -> (usize, u64) {
    let (blocks, buckets) = (widen(blocks), widen(buckets));
    let cells = blocks.saturating_mul(buckets).saturating_mul(CELL_BYTES);
    let group = cells.div_ceil(TABLE_LIMIT).max(1);
    let grouped = blocks.div_ceil(group);
    let bytes = grouped * buckets * CELL_BYTES + grouped * 64;
    (usize::try_from(group).unwrap_or(usize::MAX), bytes)
}

/// What `par::scatter` holds beside its table for `items` items in `buckets` buckets:
/// a further part where a cell crosses the end of a segment of the bucket columns, in
/// lists that grow by one beside their old buffer, and the bucket offsets it returns.
fn scatter_rest(items: u64, buckets: usize, segment_bits: u32) -> u64 {
    const PART: usize = size_of::<(usize, (&mut [u32], &mut [u16]))>();
    let ends = items >> segment_bits;
    (2 * ends + 1) * widen(PART) + (widen(buckets) + 1) * widen(size_of::<usize>())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The counts of nodes with `items` items each.
    fn counted(items: &[u32]) -> NodeArray<AtomicU32> {
        let memory = Memory::unlimited();
        let count = |v: usize| AtomicU32::new(items[v]);
        NodeArray::try_from_fn(&memory, "item counts", items.len(), count).unwrap()
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(256))]

        /// A cut planned from the number of the items and a length that some list has holds
        /// no more, holder by holder, than the cut of the lists once they are counted, where
        /// that one fits its memory: from no memory to more than the items take,
        /// lists spilled or resident, on one thread and on many.
        #[test]
        fn a_cut_of_uncounted_lists_holds_no_more_than_the_cut_of_the_lists(
            lists in proptest::collection::vec(prop_oneof![8 => 0_u32..8, 1 => 0_u32..200_000], 1..600),
            some in any::<proptest::sample::Index>(),
            free in 0_u64..64 << 20,
            blocks in 1_usize..64,
            threads in 1_usize..17,
            events in any::<bool>(),
        ) {
            let counts = counted(&lists);
            let items = lists.iter().map(|&d| u64::from(d)).sum();
            let longest = u64::from(lists[some.index(lists.len())]);
            let work = CutMemory {
                reading: free,
                after: free + (1 << 20),
                batches: widen(threads) << 12,
                lists: 1 << 16,
                identity: Some(0),
                rounding: Rounding::NONE,
            };
            let uncut = Uncut {
                nodes: u32::try_from(lists.len()).unwrap(),
                most: items,
                blocks,
                events,
                costs: Costs::of::<u32>(events, 0),
            };
            let cut = |lengths| {
                Sizing::of(lengths, uncut, work, &super::super::TUNING, threads).unwrap()
            };
            let (counted, known) = (
                cut(Lengths::Counted(&counts)),
                cut(Lengths::Known { items, longest }),
            );
            prop_assume!(counted.fits());
            prop_assert!(known.fits());
            let (a, b) = (counted.holders(), known.holders());
            prop_assert_eq!(a.directory, b.directory);
            prop_assert!(b.spill <= a.spill && b.items <= a.items, "{:?} of {:?}", b, a);
            prop_assert!(b.lists <= a.lists && b.finishing <= a.finishing, "{:?} of {:?}", b, a);
        }
    }

    /// The cut counts what core's `scatter` reserves beside its table: one bucket of
    /// 1,024 items over segments of 16 rows crosses 63 segment ends, a further part each
    /// in one list that grows by one. The ledger's peak, with the bucket offsets that
    /// `fill` reserves, stays within the cut's count, and passes it without the further
    /// parts or with them counted once.
    #[test]
    fn the_cut_counts_the_further_parts_of_the_scatter() {
        use everygraph_core::{Budget, Memory, SegColumns, SegVec, par};
        use std::num::NonZeroUsize;
        use std::sync::Arc;

        let (items, bits) = (1024_usize, 4);
        let budget = Arc::new(Budget::new(1 << 30));
        let memory = Memory::from(budget.clone());
        let mut targets = SegVec::with_segment_bits(&memory, "targets", bits);
        targets.try_resize(items, 0_u32).unwrap();
        let mut locals = SegVec::with_segment_bits(&memory, "sources", bits);
        locals.try_resize(items, 0_u16).unwrap();
        let columns = budget.used();
        let mut out = (&mut targets, &mut locals);
        let emit = |_, sink: &mut par::Sink<'_, (&mut [u32], &mut [u16])>| {
            (0..1024).for_each(|i| sink.push(0, (i, 0)));
            Ok::<_, MemoryError>(())
        };
        let parts = out.parts(0..items);
        par::scatter(&memory, "scatter", 1, NonZeroUsize::MIN, emit, parts).unwrap();
        let peak = budget.peak() - columns + 2 * widen(size_of::<usize>());
        let counted = scatter_table(1, 1).1 + scatter_rest(widen(items), 1, bits);
        let part = widen(size_of::<(usize, (&mut [u32], &mut [u16]))>());
        let ends = widen(items) >> bits;
        assert!(peak <= counted, "{peak} above {counted}");
        assert!(peak > counted - (ends + 1) * part, "{peak}, {counted}");
    }

    /// The cut checks the digest of a column, made after the lists, with its other steps:
    /// a room after the reads that holds every step but the digest is refused before any
    /// work, naming it, and one byte more is not.
    #[test]
    fn a_cut_without_room_for_a_column_digest_is_refused_before_any_work() {
        let digest = super::super::columns::digest_bytes(80 + 512);
        let tuning = super::super::TUNING;
        let counts = counted(&[1; 4]);
        let cut = |after| {
            let work = CutMemory {
                reading: 1 << 30,
                after,
                batches: 0,
                lists: 0,
                identity: Some(digest),
                rounding: Rounding::NONE,
            };
            let costs = Costs::of::<u32>(false, 1);
            let items = Uncut {
                nodes: 4,
                most: 4,
                blocks: 1,
                events: false,
                costs,
            };
            Sizing::of(Lengths::Counted(&counts), items, work, &tuning, 1).unwrap()
        };
        let directory = cut(1 << 30).holders().directory;
        let room = room_for(digest) + directory;
        let refused = cut(room - 1).checked().unwrap_err();
        assert!(
            matches!(&refused, BuildError::Budget(b) if b.purpose == "a column digest"),
            "{refused:?}"
        );
        assert!(cut(room).fits());
    }

    /// The room for some bytes is the least of which what every plan keeps free, a
    /// sixteenth, leaves them: for every small count, and around the powers of two up
    /// to 2^39.
    #[test]
    fn the_room_for_some_bytes_is_the_least_that_leaves_them() {
        let left = |room: u64| room - (room >> SLACK_SHIFT);
        let around = |bit: u32| [(1 << bit) - 1, 1 << bit, (1 << bit) + 1, 15 << (bit - 4)];
        for bytes in (0..2_000).chain((10..40).flat_map(around)) {
            let room = room_for(bytes);
            assert!(left(room) >= bytes, "{bytes}: {room}");
            assert!(room == 0 || left(room - 1) < bytes, "{bytes}: {room}");
        }
    }
}
