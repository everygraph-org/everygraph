// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Per-worker tables that sum weights by community, and the pool that lends them.
//!
//! A table is open addressing over `u32` keys, sized to twice the keys it may receive
//! and grown against the memory budget. The sums are integers, so the value of a key
//! does not depend on the order of the additions, and a decision that reads the table
//! does not depend on the order in which it lists its keys (callers break ties by key).

use std::fmt;
use std::ops::ControlFlow;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{InsufficientBudget, Memory, MemoryKind, Reservation, index, widen};
use everygraph_kernels::edge_map::Error;

const EMPTY: u32 = u32::MAX;
/// Bytes per slot: a key and its sum; and, for at most half the slots, a position in
/// `used` and an entry in `sorted` (16 bytes).
const SLOT_BYTES: u64 = 16 + 10;

/// The slots of a table with room for `keys` distinct keys: at most 2^32, since their
/// positions are `u32`.
fn slots(keys: u64) -> u64 {
    (keys.clamp(4, 1 << 31) * 2).next_power_of_two()
}

/// The most a table reserves once it has made room for `keys` keys at most.
pub(crate) fn bytes_for(keys: u64) -> u64 {
    slots(keys) * SLOT_BYTES
}

/// Sums of `u64` weights by `u32` key.
pub(crate) struct SumTable {
    /// A key and its sum, side by side: one cache miss per probe.
    slots: Vec<(u32, u64)>,
    /// The slots in use, in the order their keys arrived.
    used: Vec<u32>,
    bits: u32,
    reservation: Reservation,
    /// Scratch for the caller: the entries in key order.
    pub(crate) sorted: Vec<(u32, u64)>,
}

impl SumTable {
    fn new(memory: &Memory) -> Self {
        Self {
            slots: Vec::new(),
            used: Vec::new(),
            bits: 0,
            reservation: Reservation::empty(memory, "community tables", MemoryKind::Anonymous),
            sorted: Vec::new(),
        }
    }

    /// Empties the table and makes room for `keys` distinct keys. Only the first slots
    /// that many keys need are used, so a table that once grew for a long list keeps a
    /// small working set for short ones.
    pub(crate) fn begin(&mut self, keys: usize) -> Result<(), InsufficientBudget> {
        for &s in &self.used {
            self.slots[s as usize].0 = EMPTY;
        }
        self.used.clear();
        // Each caller bounds the keys by an array in memory of 4 bytes a key (a list,
        // or the map of the nodes to their communities): on a 32-bit target fewer than
        // 2^30, so that their slots count in a `usize`.
        let slots = index(slots(widen(keys)));
        if slots > self.slots.len() {
            let more = widen(slots - self.slots.len()) * SLOT_BYTES;
            self.reservation.try_grow(more)?;
            self.slots = (0..slots).map(|_| (EMPTY, 0)).collect();
        }
        self.bits = slots.trailing_zeros();
        Ok(())
    }

    /// Adds `w` to the sum of `key`. There is always an empty slot among the slots in
    /// use: at most half of them hold keys, or fewer than 2^32 of 2^32.
    #[inline(always)]
    pub(crate) fn add(&mut self, key: u32, w: u64) {
        let mask = usize::MAX >> (usize::BITS - self.bits);
        let mut s = (key.wrapping_mul(0x9E37_79B1) >> (32 - self.bits)) as usize;
        loop {
            let slot = &mut self.slots[s];
            if slot.0 == key {
                slot.1 += w;
                return;
            }
            if slot.0 == EMPTY {
                *slot = (key, w);
                self.used.push(u32::try_from(s).expect("a slot below 2^32"));
                return;
            }
            s = (s + 1) & mask;
        }
    }

    /// The number of distinct keys.
    pub(crate) fn len(&self) -> usize {
        self.used.len()
    }

    /// The keys and their sums, in arrival order: a function of the order of the
    /// additions only.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.used.iter().map(|&s| self.slots[s as usize])
    }

    /// Fills [`sorted`](Self::sorted) with the entries in key order.
    pub(crate) fn sort(&mut self) {
        let mut sorted = std::mem::take(&mut self.sorted);
        sorted.clear();
        sorted.extend(self.entries());
        sorted.sort_unstable_by_key(|e| e.0);
        self.sorted = sorted;
    }
}

/// Tables lent to workers and given back when the worker's call ends, so that a level
/// grows each table once and not once per sub-round.
pub(crate) struct Tables {
    free: Mutex<Vec<SumTable>>,
    memory: Memory,
}

impl fmt::Debug for Tables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tables").finish_non_exhaustive()
    }
}

impl Tables {
    /// The budget the tables, and the frontiers they serve, are reserved in.
    pub(crate) fn memory(&self) -> &Memory {
        &self.memory
    }

    pub(crate) fn new(memory: &Memory) -> Self {
        Self {
            free: Mutex::new(Vec::new()),
            memory: memory.clone(),
        }
    }

    /// A table for one worker, for the rest of one driver call.
    pub(crate) fn lend(&self) -> Lent<'_> {
        let table = self
            .free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .unwrap_or_else(|| SumTable::new(&self.memory));
        Lent {
            table: Some(table),
            home: self,
        }
    }
}

/// A lent table; it goes back to its pool when dropped.
pub(crate) struct Lent<'p> {
    table: Option<SumTable>,
    home: &'p Tables,
}

impl Lent<'_> {
    /// The table, emptied and with room for `keys` keys; a break with the error if the
    /// budget refused the room, for a body to return.
    pub(crate) fn begin(&mut self, keys: usize) -> ControlFlow<Error, &mut SumTable> {
        let table = self.table.as_mut().expect("lent until dropped");
        match table.begin(keys) {
            Ok(()) => ControlFlow::Continue(table),
            Err(e) => ControlFlow::Break(e.into()),
        }
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(table) = self.table.take() {
            self.home
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(table);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, Memory};

    use super::{SLOT_BYTES, SumTable, bytes_for};

    /// A table's size counts in `u64` on every target: at most 2^32 slots, at least 8.
    #[test]
    fn a_table_size_is_the_same_on_every_target() {
        let most = (1 << 32) * SLOT_BYTES;
        assert_eq!(bytes_for(1 << 31), most);
        assert_eq!(bytes_for(u64::from(u32::MAX)), most);
        assert_eq!(bytes_for(0), 8 * SLOT_BYTES);
        assert_eq!(bytes_for(1000), 2048 * SLOT_BYTES);
    }

    /// A table reserves what its slots take, and keeps them while its keys fit.
    #[test]
    fn a_table_grows_only_for_more_keys() {
        let budget = Arc::new(Budget::unlimited());
        let mut table = SumTable::new(&Memory::from(Arc::clone(&budget)));
        for keys in [10, 1000, 3000] {
            table.begin(keys).unwrap();
            assert_eq!(budget.used(), bytes_for(keys as u64));
            let slots = table.slots.as_ptr();
            table.begin(keys).unwrap();
            assert_eq!(table.slots.as_ptr(), slots, "{keys} keys, again");
        }
        table.begin(10).unwrap();
        assert_eq!(budget.used(), bytes_for(3000));
    }
}
