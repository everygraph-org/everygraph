// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The workers' tables that sum weights by community, and the pool that lends them.
//!
//! A table is open addressing over `u32` keys, of a size that is fixed before the run
//! ([`SLOTS`] at most), whatever a row brings. A row that finds more distinct keys than
//! the table holds is set aside, and once the other rows are done it is built by every
//! thread together ([`shared`](crate::shared)). So the tables of a run take the same
//! memory on any graph, and a row is set aside by the keys it finds, not by those it asks.
//!
//! The sums are integers, so the value of a key does not depend on the order of the
//! additions, and a decision that reads the table does not depend on the order in which it
//! lists its keys (callers break ties by key).

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use everygraph_core::{Memory, MemoryKind, NodeArray, Reservation, index, widen};
use everygraph_kernels::edge_map::{Error, Node, Row};

use crate::aggregate;
use crate::array::{Whole, array};
use crate::level::{SERIAL, Weights};

const EMPTY: u32 = u32::MAX;
/// The most slots of a table; half of them hold keys (`docs/FINDINGS.md`, "Constants of
/// the code").
const SLOTS: u64 = 1 << 16;
/// The entries above which a row is set aside untried: one worker would hold it while the
/// others wait.
pub(crate) const WHOLE: u64 = 1 << 18;
/// Bytes per slot: a key and its sum; and, for each of the half that holds keys, its
/// position and the place where its key was first added.
const SLOT_BYTES: u64 = widen(size_of::<(u32, u64)>() + size_of::<u32>());
/// The tables whose room a run reserves when it starts, whatever its threads: so a budget
/// that fits one thread fits as many as this. Each thread beyond them adds a table.
const TABLES: u64 = 16;

/// The slots of a table for rows of at most `keys` distinct keys: at least 8.
fn slots(keys: u64) -> u64 {
    (keys.clamp(4, SLOTS / 2) * 2).next_power_of_two()
}

/// The most rows of a graph of `nodes` nodes and `entries` entries that are set aside at
/// once: each has more entries than its table holds keys, or, where a table holds every
/// node, more than [`WHOLE`].
pub(crate) fn wide(nodes: u64, entries: u64) -> u64 {
    let room = slots(nodes) / 2;
    entries / (if room < nodes { room } else { WHOLE } + 1)
}

/// The tables whose room a run on `threads` threads counts, on a graph of `nodes` nodes and
/// `entries` entries: one where every step of every level is one task.
pub(crate) fn count(nodes: u64, entries: u64, threads: u64) -> u64 {
    let one = nodes < widen(SERIAL) && aggregate::tasks(aggregate::work(nodes, entries)).0 < 2;
    if one { 1 } else { threads.max(TABLES) }
}

/// What the tables of a run take ([`count`]), with its list of the rows set aside.
pub(crate) fn bytes_for(nodes: u64, entries: u64, threads: u64) -> u64 {
    count(nodes, entries, threads) * slots(nodes) * SLOT_BYTES
        + widen(size_of::<u32>()) * wide(nodes, entries)
}

/// Sums of `u64` weights by `u32` key.
pub(crate) struct SumTable {
    /// A key and its sum, side by side: one cache miss per probe.
    slots: Vec<(u32, u64)>,
    /// The slots in use, in the order their keys arrived.
    used: Vec<u32>,
    /// The place each of them was first added at ([`add_at`](Self::add_at)).
    places: Vec<u32>,
    /// The keys it holds at most, among the slots of `bits` bits.
    room: usize,
    bits: u32,
    /// Whether it lost a key that it had no room for.
    lost: bool,
}

impl SumTable {
    /// A table of `slots` slots, a power of two of 8 or more, in memory that the caller
    /// has reserved.
    fn new(slots: usize) -> Self {
        // Vectors that never grow: they hold as many as this from the start.
        let half = || {
            let mut half: Vec<u32> = (0..slots / 2).map(|_| 0).collect();
            half.clear();
            half
        };
        Self {
            slots: (0..slots).map(|_| (EMPTY, 0)).collect(),
            used: half(),
            places: half(),
            room: 0,
            bits: 0,
            lost: false,
        }
    }

    /// Empties the table, for a row of at most `keys` keys. Only the first slots that so
    /// many keys need are used, so short rows keep a small working set.
    pub(crate) fn begin(&mut self, keys: usize) {
        self.clear();
        let slots = index(slots(widen(keys))).min(self.slots.len());
        self.room = slots / 2;
        self.bits = slots.trailing_zeros();
    }

    /// Empties the table, for more keys of the same row.
    pub(crate) fn clear(&mut self) {
        for &s in &self.used {
            self.slots[s as usize].0 = EMPTY;
        }
        self.used.clear();
        self.places.clear();
        self.lost = false;
    }

    /// Adds `w` to the sum of `key`; a new key that it has no room for is lost
    /// ([`fits`](Self::fits)). At most half the slots in use hold keys, so there is always
    /// an empty one.
    #[inline(always)]
    pub(crate) fn add(&mut self, key: u32, w: u64) {
        let mask = u32::MAX >> (32 - self.bits);
        let mut s = key.wrapping_mul(0x9E37_79B1) >> (32 - self.bits);
        loop {
            let slot = &mut self.slots[s as usize];
            if slot.0 == key {
                slot.1 += w;
                return;
            }
            if slot.0 == EMPTY {
                if self.used.len() == self.room {
                    self.lost = true;
                    return;
                }
                *slot = (key, w);
                self.used.push(s);
                return;
            }
            s = (s + 1) & mask;
        }
    }

    /// [`add`](Self::add) at `place`, which the table keeps for the first of each key.
    /// The table [has room](Self::is_full) for one more.
    #[inline(always)]
    pub(crate) fn add_at(&mut self, key: u32, w: u64, place: u32) {
        self.add(key, w);
        if self.places.len() < self.used.len() {
            self.places.push(place);
        }
    }

    /// Whether a new key would be lost.
    pub(crate) fn is_full(&self) -> bool {
        self.used.len() == self.room
    }

    /// Whether it holds every key added.
    pub(crate) fn fits(&self) -> bool {
        !self.lost
    }

    /// The sums of `row` by the key that `key` gives each entry, or leaves out; false when
    /// the row is for every thread to build: it has more keys than the table holds, or more
    /// than [`WHOLE`] entries.
    #[inline]
    pub(crate) fn fill<'g>(
        &mut self,
        w: Weights<'_>,
        row: &Row<'_, 'g>,
        key: impl Fn(Node<'g>) -> Option<u32>,
    ) -> bool {
        if widen(row.list.len()) > WHOLE {
            return false;
        }
        self.begin(row.list.len());
        w.each(row, |v, x| {
            if let Some(key) = key(v) {
                self.add(key, x);
            }
        });
        self.fits()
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

    /// The places of the keys of [`entries`](Self::entries), in the same order.
    pub(crate) fn places(&self) -> impl Iterator<Item = u32> + '_ {
        self.places.iter().copied()
    }
}

/// Tables lent to workers and given back when the worker's call ends, so that a run makes
/// each table once; and the rows that found one too small.
pub(crate) struct Tables {
    made: Mutex<Made>,
    /// The rows set aside: nodes of a level, or communities of its quotient graph.
    aside: Mutex<Rows>,
    /// The slots of each table.
    slots: u64,
}

/// The rows set aside: the first `len`.
struct Rows {
    ids: NodeArray<u32>,
    len: usize,
}

/// The tables that no worker has now, and how many were made in `room`.
struct Made {
    free: Vec<SumTable>,
    count: u64,
    room: Reservation,
}

impl fmt::Debug for Tables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tables").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tables {
    /// The tables of a run on a graph of `nodes` nodes and `entries` entries, and on the
    /// quotient graphs of it: their room, and that of the rows set aside, reserved whole.
    pub(crate) fn new(memory: &Memory, nodes: u32, entries: u64) -> Result<Self, Error> {
        const PURPOSE: &str = "community tables";
        let nodes = u64::from(nodes);
        let ids = array(memory, PURPOSE, index(wide(nodes, entries)), |_| 0)?;
        let tables = bytes_for(nodes, entries, 1) - ids.reserved_bytes();
        let room = memory.reserve(PURPOSE, MemoryKind::Anonymous, tables)?;
        Ok(Self {
            made: Mutex::new(Made {
                free: Vec::new(),
                count: 0,
                room,
            }),
            aside: Mutex::new(Rows { ids, len: 0 }),
            slots: slots(nodes),
        })
    }

    /// A table for one worker, for the rest of one driver call.
    pub(crate) fn lend(&self) -> Lent<'_> {
        Lent {
            table: None,
            home: self,
        }
    }

    /// A free table, or a new one: in the room of [`Tables::new`], or beside it.
    fn take(&self) -> Result<SumTable, Error> {
        let mut made = lock(&self.made);
        if let Some(table) = made.free.pop() {
            return Ok(table);
        }
        let bytes = (made.count + 1) * self.slots * SLOT_BYTES;
        let more = bytes.saturating_sub(made.room.bytes());
        made.room.try_grow(more)?;
        made.count += 1;
        drop(made);
        Ok(SumTable::new(index(self.slots)))
    }

    /// Sets the row of `id` aside.
    pub(crate) fn set_aside(&self, id: u32) {
        let mut rows = lock(&self.aside);
        let at = rows.len;
        rows.ids.whole_mut()[at] = id;
        rows.len += 1;
    }

    /// The rows set aside since the last call, increasing.
    pub(crate) fn aside(&self) -> Aside<'_> {
        let mut rows = lock(&self.aside);
        let len = rows.len;
        rows.ids.whole_mut()[..len].sort_unstable();
        Aside(rows)
    }
}

/// The rows set aside, which the pool forgets when this is dropped.
pub(crate) struct Aside<'p>(MutexGuard<'p, Rows>);

impl std::ops::Deref for Aside<'_> {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        &self.0.ids.whole()[..self.0.len]
    }
}

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        self.0.len = 0;
    }
}

/// A lent table; it goes back to its pool when dropped.
pub(crate) struct Lent<'p> {
    table: Option<SumTable>,
    home: &'p Tables,
}

impl Lent<'_> {
    /// The table, or the error of the budget that refused it.
    pub(crate) fn table(&mut self) -> Result<&mut SumTable, Error> {
        Ok(match &mut self.table {
            Some(table) => table,
            none => none.insert(self.home.take()?),
        })
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(table) = self.table.take() {
            lock(&self.home.made).free.push(table);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;
    use everygraph_kernels::edge_map::{EdgeMap, Raw, Settings};
    use everygraph_oracle::rng::SplitMix64;

    use super::*;

    /// The first `room` distinct keys of `added`, in the order they came, each with the
    /// sum of its weights and the place of its first; and whether there were more.
    fn by_hand(added: &[(u32, u64)], room: usize) -> (Vec<(u32, u64, u32)>, bool) {
        let mut held: Vec<(u32, u64, u32)> = Vec::new();
        let mut lost = false;
        for (at, &(key, w)) in (0..).zip(added) {
            if let Some(one) = held.iter_mut().find(|one| one.0 == key) {
                one.1 += w;
            } else if held.len() < room {
                held.push((key, w, at));
            } else {
                lost = true;
            }
        }
        (held, lost)
    }

    /// One table used for row after row, some with more keys than it has room for: it
    /// keeps the first keys, their whole sums and their places, says that it lost one, and
    /// takes nothing of a row to the next.
    #[test]
    fn a_table_keeps_the_first_keys_it_has_room_for() {
        let mut rng = SplitMix64::new(316);
        let mut table = SumTable::new(64);
        let (mut lost, mut full) = (0, 0);
        for _ in 0..2000 {
            let (asked, spread) = (rng.below(80), 1 + rng.below(60));
            let added: Vec<(u32, u64)> = (0..rng.below(200))
                .map(|_| {
                    (
                        u32::try_from(rng.below(spread)).unwrap() << 20,
                        rng.below(9),
                    )
                })
                .collect();
            table.begin(index(asked));
            for (&(key, w), at) in added.iter().zip(0..) {
                table.add_at(key, w, at);
            }
            let room = index(asked.clamp(4, 32)).next_power_of_two();
            let (held, over) = by_hand(&added, room);
            let found: Vec<_> = table
                .entries()
                .zip(table.places())
                .map(|((key, sum), at)| (key, sum, at))
                .collect();
            assert_eq!(found, held, "{asked} keys asked");
            assert_eq!((table.len(), table.fits()), (held.len(), !over));
            assert_eq!(table.is_full(), held.len() == room);
            lost += u32::from(over);
            full += u32::from(!over && held.len() == room);
        }
        assert!(lost > 0 && full > 0, "{lost} lost, {full} full");
    }

    /// One worker sums a row of [`WHOLE`] entries, however few its keys, and none longer.
    #[test]
    fn a_table_leaves_a_longer_row_to_every_thread() {
        let memory = Memory::unlimited();
        let csr = Raw::new(&[0, 1, 2], &[1, 0]).unwrap();
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let node = plan.node(0).unwrap();
            let list: Vec<Node<'_>> = (0..=WHOLE).map(|_| node).collect();
            let mut table = SumTable::new(64);
            let mut fits = |list| {
                let first_entry = 0;
                let row = Row {
                    node,
                    list,
                    first_entry,
                };
                table.fill(Weights::Unit, &row, |_| Some(0))
            };
            assert!(fits(&list[1..]) && !fits(&list[..]));
            Ok::<_, Error>(())
        })
        .unwrap();
    }

    /// The heap that a table holds.
    fn heap(table: &SumTable) -> u64 {
        let ids = table.used.capacity() + table.places.capacity();
        widen(table.slots.capacity() * size_of::<(u32, u64)>() + ids * size_of::<u32>())
    }

    /// The tables of any number of threads hold what [`bytes_for`] says and what they
    /// reserved, also after rows of more keys than they have room for; and a table more than
    /// the budget holds is refused before it is made, and made once the budget has its room.
    /// Kills a refusal that counts the table.
    #[test]
    fn the_tables_of_a_run_take_what_the_plan_counts() {
        for (nodes, entries) in [(9, 40), (5000, 90_000), (1 << 20, 1 << 23)] {
            for threads in [1, 16, 19] {
                let most = bytes_for(nodes, entries, threads);
                let one = slots(nodes) * SLOT_BYTES;
                let memory = Memory::from(Arc::new(Budget::new(most + one)));
                let other = memory.reserve("other", MemoryKind::Anonymous, one).unwrap();
                let tables = Tables::new(&memory, u32::try_from(nodes).unwrap(), entries).unwrap();
                let reserved = || most - memory.available();
                assert_eq!(reserved(), bytes_for(nodes, entries, 1));
                let count = count(nodes, entries, threads);
                let mut lent: Vec<_> = (0..count).map(|_| tables.lend()).collect();
                let mut held = widen(size_of::<u32>()) * wide(nodes, entries);
                for lent in &mut lent {
                    let table = lent.table().unwrap();
                    table.begin(usize::MAX);
                    (0..40_000).for_each(|key| table.add_at(key, 1, key));
                    held += heap(table);
                }
                assert_eq!(reserved(), most, "{nodes} nodes, {threads} threads");
                assert_eq!(held, most, "{nodes} nodes, {threads} threads");
                let mut more = tables.lend();
                assert!(more.table().is_err());
                // A table given back is lent again.
                drop(lent.pop());
                assert!(more.table().is_ok());
                assert!(tables.lend().table().is_err());
                drop(other);
                assert!(tables.lend().table().is_ok());
            }
        }
    }
}
