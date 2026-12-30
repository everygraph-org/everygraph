// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.stats` section of an adjacency (`docs/spec/eg-adjacency.md` § 3.3): counts of
//! its lists that a planner, `explain` and the graph profile read without a pass over
//! the lists. The build computes them in the pass that writes the index.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{Memory, MemoryError, NodeArray, index, par, usize_of, widen};

use super::index::AdjacencyIndex;
use super::short::{SHORT, fewest};
use super::{FormatError, svb};

const MAGIC: [u8; 8] = *b"EGADJSTA";
const VERSION: u32 = 3;
/// Bytes before the histogram.
const HEADER: usize = 128;
/// Buckets of the degree histogram: degree 0, then `[2^(k−1), 2^k)` for `k` in 1..=32.
pub const DEGREE_BUCKETS: usize = 33;
/// The most node ranges of [`DegreeProfile::range_entries`].
pub const MAX_RANGES: u32 = 1024;
/// `log2` of the nodes of a group of [`DegreeProfile::hub_groups`]: a fixed resolution of id
/// locality, neither a line of the index nor a cache line; a reader that needs another width
/// counts it from the index.
pub const GROUP_SHIFT: u32 = 4;
/// Bytes of the record before the entries per range.
const FIXED: usize = HEADER + 2 * 8 * DEGREE_BUCKETS;
/// Nodes per task of [`DegreeProfile::of`], at least: whole groups.
const TASK_NODES: u64 = 1 << 16;
/// The most partial counts [`DegreeProfile::of`] holds at once.
const PARTS: usize = 64;
/// The most bytes of a `.stats` section.
pub const MAX_SECTION_BYTES: usize = FIXED + 8 * usize_of(MAX_RANGES);
/// The most heap that counting a [`DegreeProfile`] and writing its section hold: the
/// partial counts, the entries per range as they grow, and the section's bytes.
pub const STATS_HEAP_BYTES: usize =
    PARTS * FIXED + 3 * 8 * usize_of(MAX_RANGES) + MAX_SECTION_BYTES;

/// The degree counts of an adjacency: everything in its `.stats` section that the index
/// alone gives. A file without the section gets them from [`of`](Self::of), one pass
/// over the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DegreeProfile {
    nodes: u32,
    entries: u64,
    max_degree: u32,
    lists: [u64; DEGREE_BUCKETS],
    bucket_entries: [u64; DEGREE_BUCKETS],
    hubs: u64,
    hub_groups: u64,
    range_shift: u32,
    ranges: Vec<u64>,
}

/// The bucket of the histogram that holds degree `d`: 0 for 0, else `⌊log2 d⌋ + 1`.
fn bucket(d: u32) -> usize {
    (u32::BITS - d.leading_zeros()) as usize
}

/// `log2` of the nodes of a range: the smallest `s` with `⌈nodes / 2^s⌉ ≤ MAX_RANGES`.
fn range_shift(nodes: u32) -> u32 {
    let mut s = 0;
    while nodes.div_ceil(1 << s) > MAX_RANGES {
        s += 1;
    }
    s
}

/// Whether a list of degree `d` is a hub: above the mean degree, `d · nodes > entries`.
fn is_hub(d: u32, nodes: u32, entries: u64) -> bool {
    u128::from(d) * u128::from(nodes) > u128::from(entries)
}

impl DegreeProfile {
    /// The profile of the adjacency of `index`: one pass over its degrees, in parallel.
    #[must_use]
    pub fn of(index: &AdjacencyIndex) -> Self {
        Self::from_degrees(index.nodes(), index.entries(), |nodes| index.degrees(nodes))
    }

    /// The profile of `nodes` lists of `entries` entries in all, whose degrees in a
    /// range of nodes `degrees` gives.
    fn from_degrees<I, F>(nodes: u32, entries: u64, degrees: F) -> Self
    where
        I: Iterator<Item = u32>,
        F: Fn(Range<u32>) -> I + Sync,
    {
        let range_shift = range_shift(nodes);
        // A task holds whole ranges and whole groups.
        let task = TASK_NODES.max(1 << range_shift);
        let tasks = index(u64::from(nodes).div_ceil(task));
        let grain = NonZeroUsize::new(tasks.div_ceil(PARTS)).unwrap_or(NonZeroUsize::MIN);
        let parts = par::map_ranges(tasks, grain, |tasks| {
            let mut part = Self::empty(nodes, entries, range_shift);
            for t in tasks {
                let first = u64::try_from(t).expect("64 bits") * task;
                let end = (first + task).min(u64::from(nodes));
                let first = u32::try_from(first).expect("below nodes");
                let end = u32::try_from(end).expect("at most nodes");
                part.count(first, degrees(first..end));
            }
            part
        });
        let mut all = Self::empty(nodes, entries, range_shift);
        for part in parts {
            all.max_degree = all.max_degree.max(part.max_degree);
            for k in 0..DEGREE_BUCKETS {
                all.lists[k] += part.lists[k];
                all.bucket_entries[k] += part.bucket_entries[k];
            }
            all.hubs += part.hubs;
            all.hub_groups += part.hub_groups;
            all.ranges.extend(part.ranges);
        }
        // What the profile keeps is exactly `heap_bytes_for(nodes)`.
        all.ranges.shrink_to_fit();
        all
    }

    fn empty(nodes: u32, entries: u64, range_shift: u32) -> Self {
        Self {
            nodes,
            entries,
            max_degree: 0,
            lists: [0; DEGREE_BUCKETS],
            bucket_entries: [0; DEGREE_BUCKETS],
            hubs: 0,
            hub_groups: 0,
            range_shift,
            ranges: Vec::new(),
        }
    }

    /// Counts the lists of the nodes from `first`, whose degrees `degrees` gives:
    /// whole ranges and whole groups, after those counted before.
    fn count(&mut self, first: u32, degrees: impl Iterator<Item = u32>) {
        let mut group = None;
        // The degrees first: `first..` must not step past the last node, which may be
        // `u32::MAX − 1`.
        for (d, v) in degrees.zip(first..) {
            let k = bucket(d);
            self.lists[k] += 1;
            self.bucket_entries[k] += u64::from(d);
            self.max_degree = self.max_degree.max(d);
            if is_hub(d, self.nodes, self.entries) {
                self.hubs += 1;
                if group != Some(v >> GROUP_SHIFT) {
                    group = Some(v >> GROUP_SHIFT);
                    self.hub_groups += 1;
                }
            }
            if v & ((1 << self.range_shift) - 1) == 0 {
                self.ranges.push(0);
            }
            *self.ranges.last_mut().expect("a range starts at the task") += u64::from(d);
        }
    }

    /// Nodes (lists, empty ones included).
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    /// Entries of all lists. With [`nodes`](Self::nodes), the entries per node.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// The longest list.
    #[must_use]
    pub fn max_degree(&self) -> u32 {
        self.max_degree
    }

    /// Lists in each bucket of degrees: bucket 0 holds the empty lists, bucket `k ≥ 1`
    /// the lists of `2^(k−1)` to `2^k − 1` entries.
    #[must_use]
    pub fn bucket_lists(&self) -> &[u64; DEGREE_BUCKETS] {
        &self.lists
    }

    /// Entries of the lists of each bucket of [`bucket_lists`](Self::bucket_lists).
    #[must_use]
    pub fn bucket_entries(&self) -> &[u64; DEGREE_BUCKETS] {
        &self.bucket_entries
    }

    /// The lists of at least `2^power` entries, and their entries in all.
    ///
    /// # Panics
    ///
    /// If `power` is above 31.
    #[must_use]
    pub fn at_least(&self, power: u32) -> (u64, u64) {
        assert!(power < 32, "a degree is below 2^32");
        let from = power as usize + 1;
        (
            self.lists[from..].iter().sum(),
            self.bucket_entries[from..].iter().sum(),
        )
    }

    /// Hubs: lists longer than the mean, `degree · nodes > entries`.
    #[must_use]
    pub fn hubs(&self) -> u64 {
        self.hubs
    }

    /// Groups that hold a hub: runs of `2^GROUP_SHIFT` nodes from a multiple of it. With
    /// [`hubs`](Self::hubs), the packing factor of Balaji and Lucia (IISWC 2018) at that
    /// resolution: `hub_groups / ⌈hubs / 2^GROUP_SHIFT⌉`.
    #[must_use]
    pub fn hub_groups(&self) -> u64 {
        self.hub_groups
    }

    /// Nodes of a range of [`range_entries`](Self::range_entries): a power of two, the
    /// smallest that cuts the nodes into at most [`MAX_RANGES`] ranges.
    #[must_use]
    pub fn range_nodes(&self) -> u64 {
        1 << self.range_shift
    }

    /// Bytes this profile holds on the heap: its entries per range.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        self.ranges.capacity() * size_of::<u64>()
    }

    /// [`heap_bytes`](Self::heap_bytes) of the profile of `nodes` nodes, read or
    /// counted: at most `8 · MAX_RANGES`.
    #[must_use]
    pub fn heap_bytes_for(nodes: u32) -> usize {
        size_of::<u64>() * usize_of(nodes.div_ceil(1 << range_shift(nodes)))
    }

    /// The entries of the lists of each range of [`range_nodes`](Self::range_nodes)
    /// nodes, in node order; the last range may be shorter.
    #[must_use]
    pub fn range_entries(&self) -> &[u64] {
        &self.ranges
    }
}

/// What the `.stats` section holds that only the lists give (`docs/spec/eg-adjacency.md`
/// § 3.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListCounts {
    /// Entries of a node in its own list.
    pub loops: u64,
    /// The log-gap bits: over every entry, the bits of its gap, `⌊log2 g⌋ + 1` and 0
    /// for `g = 0`. The gap of the first neighbour `x_0` of `v` is `|x_0 − v|`, of
    /// each later one the distance from the neighbour before it.
    pub gap_bits: u64,
}

impl ListCounts {
    /// Adds the list of node `v`, strictly increasing.
    pub fn add_list(&mut self, v: u32, list: impl IntoIterator<Item = u32>) {
        let mut previous = None;
        for t in list {
            let gap = previous.map_or(t.abs_diff(v), |p| t.wrapping_sub(p));
            self.gap_bits += u64::from(u32::BITS - gap.leading_zeros());
            self.loops += u64::from(t == v);
            previous = Some(t);
        }
    }

    /// Adds the counts of other lists.
    pub fn add(&mut self, other: Self) {
        self.loops += other.loops;
        self.gap_bits += other.gap_bits;
    }
}

/// The size of the in-lists of an adjacency: the longest list and the data bytes of its
/// transpose, as the codec stores it. For the out-adjacency of a directed graph, its
/// in-adjacency; for an in-adjacency or a symmetric adjacency, the out-lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InLists {
    /// Bytes of the data part.
    pub data_bytes: u64,
    /// The longest list.
    pub max_degree: u32,
}

/// Counts the [`InLists`] of an adjacency from its entries, given in node order, in 9 bytes a
/// node, reserved when it is made.
pub struct InListsCounter {
    /// Of each node, its in-degree and the last node whose list held it...
    nodes: NodeArray<[u32; 2]>,
    /// ...and of its first 15 entries, the bytes that they take in a long list (6 bits) and,
    /// above them, the bytes that the first takes in a short one, less one.
    firsts: NodeArray<u8>,
    /// The bytes of the words of the long in-lists.
    words: u64,
}

impl std::fmt::Debug for InListsCounter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InListsCounter")
            .field("nodes", &self.nodes.len())
            .field("words", &self.words)
            .finish_non_exhaustive()
    }
}

impl InListsCounter {
    /// The bytes that the two arrays of a counter of `nodes` nodes take.
    #[must_use]
    pub const fn bytes_for(nodes: u32) -> u64 {
        widen(size_of::<[u32; 2]>() + size_of::<u8>()) * nodes as u64
    }

    /// A counter for an adjacency of `nodes` nodes, under `memory`.
    ///
    /// # Errors
    ///
    /// As [`NodeArray::try_from_fn`].
    pub fn new(memory: &Memory, nodes: u32) -> Result<Self, MemoryError> {
        let nodes = usize_of(nodes);
        Ok(Self {
            nodes: NodeArray::try_from_fn(memory, "in-list counts", nodes, |_| [0; 2])?,
            firsts: NodeArray::try_from_fn(memory, "in-list counts", nodes, |_| 0)?,
            words: 0,
        })
    }

    /// Adds the entry `target` of the list of `source`. The entries come in the order of
    /// the lists: by `source`, then by `target`, each pair once.
    ///
    /// # Panics
    ///
    /// If `target` is not below the counter's nodes.
    pub fn add(&mut self, source: u32, target: u32) {
        let t = usize_of(target);
        let ([degree, last], firsts) = (&mut self.nodes[t], &mut self.firsts[t]);
        // The in-list of `target` is increasing: in a long list its first word is coded from
        // `target`, each later one from the word before it.
        let word = match *degree {
            0 => svb::first_word(target, source),
            _ => source.wrapping_sub(*last).wrapping_sub(1),
        };
        let bytes = svb::word_len(word);
        if usize_of(*degree) < SHORT {
            *firsts += u8::try_from(bytes).expect("at most 4");
            if *degree == 0 {
                let width = fewest(target, source, source);
                *firsts |= u8::try_from((width - 1) << 6).expect("2 bits");
            }
        } else {
            self.words += widen(bytes);
            if usize_of(*degree) == SHORT {
                self.words += u64::from(*firsts & 63);
            }
        }
        *degree += 1;
        *last = source;
    }

    /// The size of the in-lists of the entries added.
    #[must_use]
    pub fn finish(self) -> InLists {
        let mut lists = InLists {
            data_bytes: self.words,
            max_degree: 0,
        };
        let nodes = par::watched(self.nodes.iter().zip(self.firsts.iter()));
        for (v, (&[degree, last], &firsts)) in (0..).zip(nodes) {
            lists.max_degree = lists.max_degree.max(degree);
            lists.data_bytes += if usize_of(degree) > SHORT {
                u64::from(degree.div_ceil(4))
            } else if degree > 0 {
                // The first and the last of an increasing list take the most bytes.
                let width = fewest(v, last, last).max(usize::from(firsts >> 6) + 1);
                u64::from(degree) * widen(width)
            } else {
                0
            };
        }
        lists
    }
}

/// The statistics of an adjacency, as its `.stats` section holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdjacencyStats {
    degrees: DegreeProfile,
    lists: ListCounts,
    in_lists: InLists,
}

impl AdjacencyStats {
    /// The statistics of an adjacency of this profile, whose lists count `lists` and whose
    /// in-lists have the size `in_lists`.
    #[must_use]
    pub fn new(degrees: DegreeProfile, lists: ListCounts, in_lists: InLists) -> Self {
        Self {
            degrees,
            lists,
            in_lists,
        }
    }

    /// The degree counts.
    #[must_use]
    pub fn degrees(&self) -> &DegreeProfile {
        &self.degrees
    }

    /// The counts of the lists.
    #[must_use]
    pub fn lists(&self) -> ListCounts {
        self.lists
    }

    /// The size of the in-lists.
    #[must_use]
    pub fn in_lists(&self) -> InLists {
        self.in_lists
    }

    /// The degree counts, the counts of the lists and the size of the in-lists, apart.
    #[must_use]
    pub fn into_parts(self) -> (DegreeProfile, ListCounts, InLists) {
        (self.degrees, self.lists, self.in_lists)
    }

    /// Bytes of the section of an adjacency of `nodes` nodes: at most [`MAX_SECTION_BYTES`].
    #[must_use]
    pub fn section_bytes(nodes: u32) -> usize {
        FIXED + DegreeProfile::heap_bytes_for(nodes)
    }

    /// Whether `bytes` have the header and the length of a record this reader knows, for
    /// an adjacency of `nodes` nodes: a record that [`parse`](Self::parse) ignores only
    /// for its binding.
    pub(crate) fn is_known(bytes: &[u8], nodes: u32) -> bool {
        bytes.len() >= 16
            && bytes[..8] == MAGIC
            && (u32_at(bytes, 8), u32_at(bytes, 12)) == (VERSION, 0)
            && bytes.len() == Self::section_bytes(nodes)
    }

    /// What binds a record to the sections it was counted from: BLAKE3 of the hashes,
    /// in the table of contents, of the adjacency's index and data, in this order.
    #[must_use]
    pub fn binding(index_hash: &[u8; 32], data_hash: &[u8; 32]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(index_hash);
        hasher.update(data_hash);
        *hasher.finalize().as_bytes()
    }

    /// The section's bytes, for the sections whose [`binding`](Self::binding) is
    /// `sections`.
    #[must_use]
    pub fn to_bytes(&self, sections: &[u8; 32]) -> Vec<u8> {
        let d = &self.degrees;
        let mut out = Vec::with_capacity(Self::section_bytes(d.nodes));
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(sections);
        for x in [
            u64::from(d.nodes),
            d.entries,
            u64::from(d.max_degree),
            self.lists.loops,
            self.lists.gap_bits,
            d.hubs,
            d.hub_groups,
            u64::from(self.in_lists.max_degree),
            self.in_lists.data_bytes,
        ] {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(&d.range_shift.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        for x in d.lists.iter().chain(&d.bucket_entries).chain(&d.ranges) {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out
    }

    /// Reads `bytes`, the `.stats` section of the adjacency of `index`, whose sections
    /// have the [`binding`](Self::binding) `sections`, and checks it
    /// (`docs/spec/eg-adjacency.md` § 5): the header, the length, the binding, the nodes
    /// and entries against the index, and every rule that ties the counts to one
    /// another. Whether the counts are those of the lists, only a pass over them tells
    /// (`verify`).
    ///
    /// `None` for a record this reader must not use and may ignore, as if the section
    /// were absent: of another version or flags, longer than its nodes give, or counted from
    /// other sections.
    ///
    /// # Errors
    ///
    /// [`FormatError::Truncated`] and [`FormatError::BadMagic`] for bytes that are not a
    /// record, [`FormatError::Length`] for a record cut short, and
    /// [`FormatError::Invalid`] for counts that break a rule.
    pub fn parse(
        bytes: &[u8],
        index: &AdjacencyIndex,
        sections: &[u8; 32],
    ) -> Result<Option<Self>, FormatError> {
        Self::of(bytes, (index.nodes(), index.entries()), sections)
    }

    /// [`parse`](Self::parse) before the index is read, for a plan of what the graph takes: no
    /// check of the nodes and entries against it.
    ///
    /// # Errors
    ///
    /// As [`parse`](Self::parse).
    pub fn stated(bytes: &[u8], sections: &[u8; 32]) -> Result<Option<Self>, FormatError> {
        if bytes.len() < HEADER {
            return Err(FormatError::Truncated);
        }
        let nodes = u32::try_from(u64_at(bytes, 48));
        let nodes = nodes.map_err(|_| FormatError::Invalid(".stats nodes are 2^32 or more"))?;
        Self::of(bytes, (nodes, u64_at(bytes, 56)), sections)
    }

    /// The record in `bytes`, of an adjacency of so many nodes and entries.
    fn of(
        bytes: &[u8],
        (nodes, entries): (u32, u64),
        sections: &[u8; 32],
    ) -> Result<Option<Self>, FormatError> {
        let head = bytes.get(..16).ok_or(FormatError::Truncated)?;
        if head[..8] != MAGIC {
            return Err(FormatError::BadMagic);
        }
        if (u32_at(head, 8), u32_at(head, 12)) != (VERSION, 0) {
            return Ok(None);
        }
        let expected = Self::section_bytes(nodes);
        if bytes.len() > expected {
            return Ok(None);
        }
        if bytes.len() < expected {
            return Err(FormatError::Length {
                expected: expected as u64,
                actual: bytes.len() as u64,
            });
        }
        if bytes[16..48] != sections[..] {
            return Ok(None);
        }
        let invalid = |what| Err(FormatError::Invalid(what));
        let long = |at| u64_at(bytes, at);
        if long(48) != u64::from(nodes) || long(56) != entries {
            return invalid(".stats nodes or entries differ from the index");
        }
        if u32_at(bytes, 120) != range_shift(nodes) || u32_at(bytes, 124) != 0 {
            return invalid(".stats range size is not the one of its node count");
        }
        let [Ok(max_degree), Ok(in_max_degree)] = [64, 104].map(|at| u32::try_from(long(at)))
        else {
            return invalid(".stats longest list is 2^32 entries or more");
        };
        let word = |k: usize| u64_at(bytes, HEADER + 8 * k);
        let lists = std::array::from_fn(word);
        let bucket_entries = std::array::from_fn(|k| word(DEGREE_BUCKETS + k));
        let stats = Self {
            degrees: DegreeProfile {
                nodes,
                entries,
                max_degree,
                lists,
                bucket_entries,
                hubs: long(88),
                hub_groups: long(96),
                range_shift: range_shift(nodes),
                ranges: bytes[FIXED..]
                    .chunks_exact(8)
                    .map(|w| u64_at(w, 0))
                    .collect(),
            },
            lists: ListCounts {
                loops: long(72),
                gap_bits: long(80),
            },
            in_lists: InLists {
                max_degree: in_max_degree,
                data_bytes: long(112),
            },
        };
        stats.check().map_or(Ok(Some(stats)), invalid)
    }

    /// The rule the counts break, if any.
    fn check(&self) -> Option<&'static str> {
        let d = &self.degrees;
        let sum = |xs: &[u64]| {
            xs.iter()
                .try_fold(0_u64, |a, &x| a.checked_add(x))
                .unwrap_or(u64::MAX)
        };
        if sum(&d.lists) != u64::from(d.nodes) {
            return Some(".stats lists of the histogram do not add up to the nodes");
        }
        if sum(&d.bucket_entries) != d.entries || sum(&d.ranges) != d.entries {
            return Some(".stats entries of the histogram or the ranges do not add up");
        }
        let fits = (0..DEGREE_BUCKETS).all(|k| {
            let (lists, entries) = (u128::from(d.lists[k]), u128::from(d.bucket_entries[k]));
            let (low, high) = match k {
                0 => (0, 0),
                _ => (1_u128 << (k - 1), (1_u128 << k) - 1),
            };
            (lists * low..=lists * high).contains(&entries)
        });
        if !fits {
            return Some(".stats entries of a bucket do not fit its degrees");
        }
        let top = d.lists.iter().rposition(|&l| l > 0).unwrap_or(0);
        if bucket(d.max_degree) != top {
            return Some(".stats longest list is not in the last bucket that has lists");
        }
        // The longest list and the others of its bucket, each of at least 2^(top − 1)
        // entries and at most the longest.
        if top > 0 {
            let (lists, max) = (u128::from(d.lists[top]), u128::from(d.max_degree));
            let least = max + (lists - 1) * (1 << (top - 1));
            if !(least..=lists * max).contains(&u128::from(d.bucket_entries[top])) {
                return Some(".stats entries of the last bucket do not fit the longest list");
            }
        }
        // Only the first entry of a list can have a gap of 0 (0 bits), and only a loop.
        let (loops, gap_bits) = (
            u128::from(self.lists.loops),
            u128::from(self.lists.gap_bits),
        );
        let entries = u128::from(d.entries);
        if loops > entries || gap_bits > 32 * entries || gap_bits + loops < entries {
            return Some(".stats loops or gap bits do not fit the entries");
        }
        let groups = u64::from(d.nodes).div_ceil(1 << GROUP_SHIFT);
        let hub_groups = d.hubs.div_ceil(1 << GROUP_SHIFT)..=d.hubs.min(groups);
        if d.hubs > u64::from(d.nodes) || !hub_groups.contains(&d.hub_groups) {
            return Some(".stats hubs or their groups are not possible");
        }
        // An in-list holds each node at most once; the longest is at least the mean.
        let (max, nodes) = (u128::from(self.in_lists.max_degree), u128::from(d.nodes));
        let longest = (max == 0) == (entries == 0) && max <= nodes.min(entries);
        if !longest || max * nodes < entries {
            return Some(".stats longest in-list does not fit the nodes and entries");
        }
        // An entry takes 1 to 4 bytes. A long list of `d` entries has ⌈d/4⌉ control bytes too,
        // for each entry at most the 5 of a list of 17.
        let control = match max > u128::from(widen(SHORT)) {
            true => max.div_ceil(4)..=5 * entries / 17,
            false => 0..=0,
        };
        let data = entries + control.start()..=4 * entries + control.end();
        if !data.contains(&u128::from(self.in_lists.data_bytes)) {
            return Some(".stats in-lists' data bytes do not fit the entries");
        }
        None
    }

    /// The names of the counts in which `self` and `other` differ.
    pub(crate) fn differences(&self, other: &Self) -> Vec<&'static str> {
        let (a, b) = (&self.degrees, &other.degrees);
        [
            ("nodes", a.nodes != b.nodes),
            ("entries", a.entries != b.entries),
            ("longest list", a.max_degree != b.max_degree),
            ("loops", self.lists.loops != other.lists.loops),
            ("gap bits", self.lists.gap_bits != other.lists.gap_bits),
            ("hubs", a.hubs != b.hubs),
            ("hub groups", a.hub_groups != b.hub_groups),
            ("degree histogram", a.lists != b.lists),
            (
                "entries of the histogram",
                a.bucket_entries != b.bucket_entries,
            ),
            ("entries per range", a.ranges != b.ranges),
            (
                "longest in-list",
                self.in_lists.max_degree != other.in_lists.max_degree,
            ),
            (
                "in-lists' data bytes",
                self.in_lists.data_bytes != other.in_lists.data_bytes,
            ),
        ]
        .into_iter()
        .filter_map(|(name, differ)| differ.then_some(name))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Past 2^26 nodes a range is longer than a task's 2^16 nodes: the tasks still count
    /// whole ranges, and each range holds the entries of its own nodes.
    #[test]
    #[cfg_attr(miri, ignore = "2^26 nodes")]
    fn ranges_longer_than_a_task_hold_the_entries_of_their_nodes() {
        let nodes = (1_u32 << 26) + 1;
        let degree = |v: u32| v % 7;
        let entries = (0..nodes).map(|v| u64::from(degree(v))).sum();
        let profile = DegreeProfile::from_degrees(nodes, entries, |r| r.map(degree));
        let per = u32::try_from(profile.range_nodes()).unwrap();
        assert!(u64::from(per) > TASK_NODES);
        let want: Vec<u64> = (0..nodes)
            .step_by(usize_of(per))
            .map(|start| {
                (start..start.saturating_add(per).min(nodes))
                    .map(|v| u64::from(degree(v)))
                    .sum()
            })
            .collect();
        assert_eq!(profile.range_entries(), want);
    }
}
