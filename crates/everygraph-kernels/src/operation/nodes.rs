// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The nodes of a call, by their dense ids: one list in its reservation, which every copy
//! of the call shares.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use everygraph_core::{Memory, MemoryError, SegVec};

const PURPOSE: &str = "a set of nodes";

/// Nodes by their dense ids, held once in their reservation. A clone is the same list.
#[derive(Clone)]
pub struct NodeList(Ids);

#[derive(Clone)]
enum Ids {
    Held(Arc<SegVec<u32>>),
    /// For a plan alone: the bytes that they would take.
    Counted(u64),
}

impl NodeList {
    /// The list `ids`, in its order and with what repeats in it, held in `memory`.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] when it does not fit.
    pub fn new(
        ids: impl IntoIterator<Item = u32, IntoIter: ExactSizeIterator>,
        memory: &Memory,
    ) -> Result<Self, MemoryError> {
        let ids = ids.into_iter();
        let mut list = SegVec::new(memory, PURPOSE);
        list.try_reserve(ids.len())?;
        for id in ids {
            list.try_push(id)?;
        }
        Ok(list.into())
    }

    /// A list of `nodes` nodes for a plan alone, which reads none of them: it says the bytes that
    /// they take, and holds none. It reads as an empty one.
    #[must_use]
    pub const fn counted(nodes: u64) -> Self {
        Self(Ids::Counted(nodes * size_of::<u32>() as u64))
    }

    /// Bytes that it takes of its budget.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        match &self.0 {
            Ids::Held(list) => list.reserved_bytes(),
            Ids::Counted(bytes) => *bytes,
        }
    }
}

/// The list as it is, with what it reserved.
impl From<SegVec<u32>> for NodeList {
    fn from(list: SegVec<u32>) -> Self {
        Self(Ids::Held(Arc::new(list)))
    }
}

impl Deref for NodeList {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        match &self.0 {
            Ids::Held(list) => list.as_slice().expect("the nodes of a call in one segment"),
            Ids::Counted(_) => &[],
        }
    }
}

impl PartialEq for NodeList {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl fmt::Debug for NodeList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&**self).finish()
    }
}

/// A set of nodes that is being read: a bit for each node of the graph, so that what repeats in
/// what is read takes nothing.
#[derive(Debug)]
pub struct NodeSetBuilder {
    words: SegVec<u64>,
    memory: Memory,
}

impl NodeSetBuilder {
    /// The empty set of a graph of `nodes` nodes, to be held in `memory`.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] when its bits do not fit.
    pub fn new(nodes: u32, memory: &Memory) -> Result<Self, MemoryError> {
        let mut words = SegVec::new(memory, PURPOSE);
        words.try_resize(nodes.div_ceil(64) as usize, 0)?;
        Ok(Self {
            words,
            memory: memory.clone(),
        })
    }

    /// The most bytes that a set of at most `given` nodes of a graph of `nodes` takes while it is
    /// read, its bits and the list beside them at its end, and then those of the list alone.
    #[must_use]
    pub fn bytes(nodes: u32, given: u32) -> (u64, u64) {
        let list = u64::from(given.min(nodes)) * 4;
        (u64::from(nodes.div_ceil(64)) * 8 + list, list)
    }

    /// Adds the node `id`.
    ///
    /// # Panics
    ///
    /// The graph has no node `id`.
    pub fn insert(&mut self, id: u32) {
        *self
            .words
            .get_mut(id as usize / 64)
            .expect("a node of the graph") |= 1 << (id % 64);
    }

    /// The set, its nodes in graph order.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] when their list does not fit.
    pub fn finish(self) -> Result<NodeList, MemoryError> {
        let mut list = SegVec::new(&self.memory, PURPOSE);
        list.try_reserve(
            self.words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum(),
        )?;
        for (word, first) in self.words.iter().zip((0..).step_by(64)) {
            let mut left = *word;
            while left != 0 {
                list.try_push(first + left.trailing_zeros())?;
                left &= left - 1;
            }
        }
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use everygraph_core::Budget;

    use super::*;

    /// A set holds each node once, in graph order, and the bytes of those alone. What it
    /// takes while it is read is known before, whatever repeats, and a copy of it takes
    /// nothing.
    #[test]
    fn a_set_holds_each_node_once() {
        for (nodes, given) in [(1, 1), (64, 64), (5_000, 700), (100_001, 100_001)] {
            // Of the graph's nodes, the last ones.
            let of = |i: u32| nodes - 1 - i % given;
            let expected: BTreeSet<u32> = (0..given).map(of).collect();
            let budget = Arc::new(Budget::unlimited());
            let memory = Memory::from(Arc::clone(&budget));
            let mut set = NodeSetBuilder::new(nodes, &memory).unwrap();
            for i in 0..3 * given {
                set.insert(of(i));
            }
            let set = set.finish().unwrap();
            assert!(set.iter().eq(&expected));
            let bytes = 4 * u64::from(given);
            assert_eq!((set.bytes(), budget.used()), (bytes, bytes));
            let known = NodeSetBuilder::bytes(nodes, given);
            assert_eq!((budget.peak(), bytes), known, "{given} of {nodes}");
            let shared = set.clone();
            assert_eq!((budget.used(), shared.as_ptr()), (bytes, set.as_ptr()));
            drop((set, shared));
            assert_eq!(budget.used(), 0);
        }
    }
}
