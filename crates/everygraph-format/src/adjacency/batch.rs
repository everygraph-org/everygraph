// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The buffer that holds the lists decoded.

use std::alloc::Allocator;

use everygraph_core::{NodeId, Pages, Rounding, index as to_usize, usize_of, widen};

#[cfg(doc)]
use super::Adjacency;
use super::short::SHORT;

/// Entries of room after the last list: a decoder writes its last group whole, and does not add
/// up the short lists that it reads where there is room for the longest.
pub const SLACK: usize = SHORT + 4;

/// Where the buffers of a [`Batch`] come from.
type Blocks = &'static (dyn Allocator + Sync);

/// What a batch says of a list that it picked.
#[derive(Clone, Copy, Debug)]
pub(super) struct Head {
    pub(super) node: u32,
    pub(super) degree: u32,
    pub(super) entry: u64,
}

impl Head {
    /// Of no list, for a place that is filled later.
    pub(super) const NONE: Self = Self {
        node: 0,
        degree: 0,
        entry: 0,
    };

    /// The list, or its first entries, `targets`.
    #[inline(always)]
    pub(super) fn list(self, targets: &[u32]) -> List<'_> {
        List {
            node: NodeId::new(self.node),
            entry: self.entry,
            degree: usize_of(self.degree),
            targets,
        }
    }
}

/// One list that was decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List<'a> {
    /// Its node.
    pub node: NodeId,
    /// Its entry offset: the entries of the lists before it in the graph.
    pub entry: u64,
    /// The degree of the node: the length of the list, or more if the batch holds only its first
    /// entries.
    pub degree: usize,
    /// The list: whole, or its first entries, as many as were asked for or more.
    pub targets: &'a [u32],
}

/// Decoded lists: the caller's reusable buffer. [`Adjacency::decode_nodes`] fills it with the
/// whole lists of consecutive nodes, [`Adjacency::decode_picked`] with the lists of some nodes,
/// or their first entries.
///
/// A batch grows as it decodes. A caller that counts its memory sizes it first:
/// [`Adjacency::room_for`] says how many entries a call may need, [`reserve`](Self::reserve)
/// makes room for them, and the call then does not allocate.
#[derive(Clone, Debug)]
pub struct Batch {
    /// The node and the entry offset of the first list; of the lists after it when `heads` is
    /// empty: they are those of the nodes after it.
    pub(super) first: u32,
    pub(super) entry: u64,
    /// Longer than the lists, which are at its start one after the other.
    pub(super) targets: Vec<u32, Blocks>,
    /// Where each list ends in `targets`.
    pub(super) ends: Vec<u64, Blocks>,
    /// One for each list, of lists that were picked.
    pub(super) heads: Vec<Head, Blocks>,
}

impl Default for Batch {
    fn default() -> Self {
        Self::new_in(Pages::HEAP)
    }
}

impl Batch {
    /// An empty batch whose buffers come from `pages`: a caller that counts its memory
    /// in a budget gives the budget's pages, so that a large buffer goes back to the
    /// system when the batch is dropped.
    #[must_use]
    pub fn new_in(pages: Pages) -> Self {
        Self {
            first: 0,
            entry: 0,
            targets: Vec::new_in(pages.allocator()),
            ends: Vec::new_in(pages.allocator()),
            heads: Vec::new_in(pages.allocator()),
        }
    }

    /// The room that lists of `entries` entries in all need: with what the decoders may write
    /// after them.
    #[must_use]
    pub const fn entries_for(entries: usize) -> usize {
        entries.saturating_add(SLACK)
    }

    /// Heap bytes a batch holds after [`reserve`](Self::reserve) of `entries` and
    /// `lists` from empty. They are counted for a plan too, so they can pass what the target
    /// addresses.
    #[must_use]
    pub const fn bytes_for(entries: u64, lists: usize) -> u64 {
        let of_lists = widen(lists) * widen(size_of::<u64>() + size_of::<Head>());
        entries
            .saturating_mul(widen(size_of::<u32>()))
            .saturating_add(of_lists)
    }

    /// [`bytes_for`](Self::bytes_for), where each of its buffers holds whole pages as
    /// `rounding` says.
    #[must_use]
    pub fn held_for(entries: u64, lists: usize, rounding: Rounding) -> u64 {
        let block = |len: u64, size: usize| rounding.block(len * widen(size));
        block(entries, size_of::<u32>())
            + block(widen(lists), size_of::<u64>())
            + block(widen(lists), size_of::<Head>())
    }

    /// Entries and lists the batch has room for without allocating.
    #[must_use]
    pub fn capacity(&self) -> (usize, usize) {
        let lists = self.ends.capacity().min(self.heads.capacity());
        (self.targets.capacity(), lists)
    }

    /// Heap bytes the batch holds.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        self.targets.capacity() * size_of::<u32>()
            + self.ends.capacity() * size_of::<u64>()
            + self.heads.capacity() * size_of::<Head>()
    }

    /// Makes room, without spare capacity, for a decode of `entries` entries (the value
    /// of [`Adjacency::room_for`]) into at most `lists` lists, so that the decode
    /// does not allocate.
    pub fn reserve(&mut self, entries: usize, lists: usize) {
        self.targets
            .reserve_exact(entries.saturating_sub(self.targets.len()));
        self.ends
            .reserve_exact(lists.saturating_sub(self.ends.len()));
        self.heads
            .reserve_exact(lists.saturating_sub(self.heads.len()));
    }

    /// Empties the batch and frees memory beyond `entries` entries and `lists` lists.
    pub fn shrink_to(&mut self, entries: usize, lists: usize) {
        self.clear();
        self.targets.truncate(entries);
        self.targets.shrink_to(entries);
        self.ends.shrink_to(lists);
        self.heads.shrink_to(lists);
    }

    /// Empties the batch: no lists. The memory is kept.
    pub fn clear(&mut self) {
        self.ends.clear();
        self.heads.clear();
    }

    /// Makes `targets` at least `entries` and the slack long. It never shrinks, so that a buffer
    /// used again is not written twice.
    #[inline]
    pub(super) fn grow(&mut self, entries: usize) {
        let len = entries + SLACK;
        if self.targets.len() < len {
            self.targets.resize(len, 0);
        }
    }

    /// Number of lists.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether there are no lists.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// List `i` of the batch.
    ///
    /// # Panics
    ///
    /// If `i` is not below [`len`](Self::len).
    #[must_use]
    pub fn list(&self, i: usize) -> List<'_> {
        let start = i.checked_sub(1).map_or(0, |before| self.ends[before]);
        self.list_at(i, start, self.ends[i])
    }

    /// List `i`, whose entries are `start..end` of the targets.
    #[inline(always)]
    fn list_at(&self, i: usize, start: u64, end: u64) -> List<'_> {
        let targets = &self.targets[to_usize(start)..to_usize(end)];
        if let Some(head) = self.heads.get(i) {
            return head.list(targets);
        }
        let node = self.first + u32::try_from(i).expect("a list for each node");
        List {
            node: NodeId::new(node),
            entry: self.entry + start,
            degree: targets.len(),
            targets,
        }
    }

    /// Entries of all its lists.
    #[inline(always)]
    pub(super) fn entries(&self) -> usize {
        self.ends.last().map_or(0, |&end| to_usize(end))
    }

    /// All entries, list after list.
    #[must_use]
    pub fn targets(&self) -> &[u32] {
        &self.targets[..self.entries()]
    }

    /// The lists, one after the other.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = List<'_>> {
        let mut start = 0;
        self.ends.iter().enumerate().map(move |(i, &end)| {
            let list = self.list_at(i, start, end);
            start = end;
            list
        })
    }
}
