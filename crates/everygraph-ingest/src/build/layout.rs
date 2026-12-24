// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How the items are cut: buckets of consecutive source nodes, with exact boundaries
//! from the item counts of the first pass, grouped into rounds that are finished one at
//! a time; the first rounds are filled in memory, the others spilled.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use everygraph_core::{
    InsufficientBudget, Memory, MemoryError, MemoryKind, Reservation, Rounding, index, usize_of,
    widen,
};
use everygraph_format::adjacency::{
    BLOCK_ENTRIES, BLOCK_NODES, events_section_bytes, index_bytes_bound, record_bound,
};
use everygraph_format::identity;

use super::columns::Item;
use super::fill::{SPILL_BUFFER, SPILL_BUFFERS, record};
use super::finish::ROUND_ENTRY;
use super::needs::DIRECTORY;
use super::transpose::block_bytes;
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
    /// from spill files, the index, the `.events` section, the graph identity, a column
    /// digest, and the transposition that follows the out-adjacency.
    pub(super) after: u64,
    /// Each thread's batch of spilled items, held while the items are read when a round
    /// spills.
    pub(super) batches: u64,
    /// The buffers held while the lists are finished (`lists::list_buffers`).
    pub(super) lists: u64,
    /// The columns the transposition reads, when the in-adjacency follows, and what the
    /// in pass's bucket of its longest list takes at the least, or 0 when its lists are
    /// not counted (`lists::in_bucket`).
    pub(super) transposition: Option<(u64, u64)>,
    /// Whether the graph identity is computed from these lists: the out-adjacency's, not
    /// the in-adjacency's; then, the most the digest of one of its columns holds after
    /// it (`columns::digests_bytes`).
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

impl Sizing {
    /// Cuts `items`, `counts` of each node, within the memory of `work` on `threads`
    /// threads, and checks every later step that could be refused for memory, so that a
    /// refusal comes before any work: it keeps the first step too large for its memory
    /// ([`checked`](Self::checked)). It reads the counts twice and holds nothing that
    /// grows with them.
    ///
    /// # Errors
    ///
    /// [`BuildError::Memory`] when a node has more items than a segment of the bucket
    /// columns holds (its list could not be lent as one slice);
    /// [`BuildError::TooLarge`] for an index or `.events` section larger than one buffer
    /// of this target.
    pub(super) fn of<I: Iterator<Item = u32>>(
        counts: impl Fn() -> I,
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
        let (transposition, rounding) = (work.transposition, work.rounding);

        // The `threads` longest lists, at most, for the graph identity's pass.
        let mut longest = BinaryHeap::with_capacity(threads + 1);
        let listed = counts().inspect(|&d| {
            let d = u64::from(d);
            if longest.len() < threads || longest.peek().is_some_and(|&Reverse(l)| l < d) {
                longest.push(Reverse(d));
                if longest.len() > threads {
                    longest.pop();
                }
            }
        });
        let (mut total, mut largest, mut one_node) = (0, 0, None);
        // The rounds when nothing is resident.
        let mut all_spilled = Rounds::within(after);
        limits.each_bucket(listed, |bucket| {
            total += bucket.items;
            if bucket.items > 1 << tuning.segment_bits {
                one_node = one_node.or(Some(bucket.items));
            }
            let bytes = bucket.spilled_bytes(costs);
            largest = largest.max(bytes);
            all_spilled.add(bytes);
        });
        debug_assert!(total <= most, "{total} items of at most {most}");
        if let Some(items) = one_node {
            return Err(BuildError::Memory(MemoryError::AllocationFailed {
                purpose: "the items of one node",
                bytes: costs.item * items,
            }));
        }
        // After the lists: the index, then the `.events` section built in memory and
        // copied once. Entries and events are at most the items; records at most
        // `⌈d/4⌉ + 4d` bytes per list.
        let index = index_bytes_bound(
            u64::from(nodes),
            total,
            record_bound(total) + u64::from(nodes),
        )
        .unwrap_or(u64::MAX);
        let events_section = if events {
            events_section_bytes(total, total).map_or(u64::MAX, |b| b.saturating_mul(2))
        } else {
            0
        };
        // The graph identity, computed from the lists written (`identity::compute`).
        let longest: Vec<u64> = longest.into_iter().map(|Reverse(l)| l).collect();
        let identity = if work.identity.is_some() {
            identity::pass_bytes(
                u64::from(nodes),
                total,
                record_bound(total) + u64::from(nodes),
                events.then_some(total),
                &longest,
                rounding,
            )
        } else {
            0
        };
        // The identity pass reads each part of the index and the whole `.events` section
        // into one buffer when the sink is not mapped: only wasm32 limits one.
        if index > identity::MAX_READ || events_section / 2 > identity::MAX_READ {
            return Err(BuildError::TooLarge(
                "an index or .events section larger than one buffer of this target",
            ));
        }
        // Until its own cut, its checkpoint, the transposition parses the index and the
        // `.events` section whole (three times each, `read_section`) and counts its items
        // (4 bytes a node) with one block of out-lists in flight at least. That is one
        // block of the index: at most `BLOCK_ENTRIES` entries, or one list, in at most
        // `BLOCK_NODES` lists, whose records take at most a byte per list beyond their
        // bound.
        let in_bucket = transposition.map_or(0, |(_, bucket)| bucket);
        let transposition = transposition.map_or(0, |(columns, _)| {
            let list = longest.iter().max().map_or(0, |&l| l.min(u64::from(nodes)));
            let entries = total.min(BLOCK_ENTRIES.max(list));
            let lists = u64::from(nodes).min(widen(BLOCK_NODES));
            let read = record_bound(entries) + lists;
            let block = block_bytes(entries, lists, read, columns, rounding);
            block + 3 * index + events_section / 2 * 3 + 4 * u64::from(nodes)
        });
        let steps = [
            ("the largest bucket of lists", largest),
            ("the adjacency index", index),
            ("the .events section", events_section),
            ("the graph identity", identity),
            ("a column digest", work.identity.unwrap_or(0)),
            ("the in-lists counted", transposition),
            // The in pass has less room after its reads than the out pass: it holds what
            // the out pass held, and the out-adjacency's index.
            ("the largest bucket of lists", in_bucket),
        ];
        let mut refused = steps
            .iter()
            .find(|&&(_, needed)| needed > after)
            .map(|&(purpose, needed)| InsufficientBudget::new(purpose, needed, after));
        // The longest prefix of buckets that fits in memory with its scatter table and
        // one round of finishing, beside a write buffer for each round that spills when
        // nothing is resident: the rounds of a part of the buckets are no more.
        let round_bytes = (reading / 4).max(largest);
        let write_buffers = widen(all_spilled.count) * SPILL_BUFFER;
        let resident_limit = reading.saturating_sub(round_bytes + write_buffers);
        let (mut resident, mut resident_items, mut items_bytes) = (0, 0, 0);
        let mut finished = Rounds::within(round_bytes);
        let mut spilled = Rounds::within(after);
        limits.each_bucket(counts(), |bucket| {
            if spilled.count == 0 {
                let (next, items) = (resident + 1, bucket.before + bucket.items);
                let bytes = costs.item * items
                    + scatter_table(blocks, next).1
                    + scatter_rest(items, next, tuning.segment_bits);
                if bytes <= resident_limit && items <= tuning.resident_items {
                    (resident, resident_items, items_bytes) = (next, items, bytes);
                    finished.add(bucket.finish_bytes(costs));
                    return;
                }
            }
            spilled.add(bucket.spilled_bytes(costs));
        });

        // A spilled round is loaded whole, and its buckets are finished together.
        let step = steps.iter().map(|&(_, needed)| needed).max().unwrap_or(0);
        let step = step.max(spilled.largest);
        let spill = match spilled.count {
            0 => 0,
            rounds => widen(rounds) * SPILL_BUFFER + work.batches,
        };
        if spill + items_bytes > free {
            refused = refused.or(Some(InsufficientBudget::new(
                SPILL_BUFFERS,
                spill,
                free.saturating_sub(items_bytes),
            )));
        }
        Ok(Self {
            items,
            limits,
            round_limits: (round_bytes, after),
            resident,
            resident_rounds: finished.count,
            group: scatter_table(blocks, resident).0,
            largest_step: step,
            holders: Holders {
                directory,
                spill,
                items: items_bytes,
                lists: work.lists,
                finishing: (room_for(step + work.lists) - work.lists)
                    .max(costs.item * resident_items + finished.largest),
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
    use super::*;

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
        let cut = |after| {
            let work = CutMemory {
                reading: 1 << 30,
                after,
                batches: 0,
                lists: 0,
                transposition: None,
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
            Sizing::of(|| [1_u32; 4].into_iter(), items, work, &tuning, 1).unwrap()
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
