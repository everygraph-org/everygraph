// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The nodes of a call, by their dense ids: one list in its reservation, which every copy
//! of the call shares.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use everygraph_core::{Memory, MemoryError, SegVec};

const PURPOSE: &str = "a set of nodes";
/// The ids that a set has room for at first.
const FIRST: usize = 1024;

/// Nodes by their dense ids, held once in their reservation. A clone is the same list.
#[derive(Clone)]
pub struct NodeList(Arc<SegVec<u32>>);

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
        Ok(Self(Arc::new(list)))
    }

    /// Bytes that it holds of its budget.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.0.reserved_bytes()
    }
}

impl Deref for NodeList {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        self.0
            .as_slice()
            .expect("the nodes of a call in one segment")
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

/// A set of nodes that is being read. It holds each node once, whatever repeats in what is
/// read: its size is that of the set, and not of its source.
#[derive(Debug)]
pub struct NodeSetBuilder(SegVec<u32>);

impl NodeSetBuilder {
    /// The empty set, to be held in `memory`.
    #[must_use]
    pub fn new(memory: &Memory) -> Self {
        Self(SegVec::new(memory, PURPOSE))
    }

    /// Adds the node `id`.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] when the set does not fit with one more.
    pub fn insert(&mut self, id: u32) -> Result<(), MemoryError> {
        let room = self.0.capacity();
        if self.0.len() == room {
            self.distinct();
            // A quarter of the room at the least is for new nodes: the sorts are few.
            if self.0.len() >= room / 4 * 3 {
                self.0.try_reserve(self.0.len().max(FIRST))?;
            }
        }
        self.0.try_push(id)
    }

    /// The set, its nodes in graph order.
    #[must_use]
    pub fn finish(mut self) -> NodeList {
        self.distinct();
        self.0.shrink_to_fit();
        NodeList(Arc::new(self.0))
    }

    /// Leaves each node once, in graph order.
    fn distinct(&mut self) {
        let Some(ids) = self.0.as_mut_slice() else {
            unreachable!("the nodes of a call in one segment")
        };
        ids.sort_unstable();
        let mut distinct = 0;
        for i in 0..ids.len() {
            if distinct == 0 || ids[i] != ids[distinct - 1] {
                ids[distinct] = ids[i];
                distinct += 1;
            }
        }
        self.0.truncate(distinct);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use everygraph_core::Budget;

    use super::*;

    /// A set holds each node once, in graph order, and the bytes of those alone. What it
    /// takes while it is read is bound by the nodes in it, not by how often each is given,
    /// and a copy of it takes nothing.
    #[test]
    fn a_set_holds_each_node_once() {
        let given = |i: u32| i.wrapping_mul(2_654_435_761) % 5_000;
        let expected: BTreeSet<u32> = (0..100_000).map(given).collect();
        let budget = Arc::new(Budget::unlimited());
        let mut set = NodeSetBuilder::new(&Memory::from(Arc::clone(&budget)));
        for i in 0..100_000 {
            set.insert(given(i)).unwrap();
        }
        let set = set.finish();
        assert!(set.iter().eq(&expected));
        assert_eq!((set.bytes(), budget.used()), (20_000, 20_000));
        // A list of which three quarters are distinct, and one of twice its length.
        assert!(budget.peak() <= 4 * set.bytes(), "{}", budget.peak());
        let shared = set.clone();
        assert_eq!((budget.used(), shared.as_ptr()), (20_000, set.as_ptr()));
        drop((set, shared));
        assert_eq!(budget.used(), 0);
    }
}
