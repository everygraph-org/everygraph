// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The memory of a run whose plan says it in two parts: what is reserved before the run,
//! for what it certainly holds, and what more it may take of its budget.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use everygraph_core::{
    InsufficientBudget, Memory, MemoryAccountant, MemoryKind, Pages, Reservation,
};

/// Reservations as one memory, and a bounded part of the budget behind them. A buffer
/// takes what is left of the reservations first, whatever they were made for.
pub(crate) struct Room {
    behind: Memory,
    /// Reserved for as long as the room lives, and their bytes.
    held: Vec<Reservation>,
    bytes: u64,
    use_: Mutex<Use>,
}

/// What the buffers of a [`Room`] take.
struct Use {
    used: u64,
    /// What they take beyond the reservations held, and the most that this can be.
    more: Reservation,
    most: u64,
}

impl fmt::Debug for Room {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Room")
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

impl Room {
    /// The room of the reservations `held` of `memory`, and of at most `most` bytes more,
    /// reserved for `purpose` as they are needed.
    pub(crate) fn new(
        memory: &Memory,
        held: Vec<Reservation>,
        purpose: &'static str,
        most: u64,
    ) -> Self {
        Self {
            behind: memory.clone(),
            bytes: held.iter().map(Reservation::bytes).sum(),
            held,
            use_: Mutex::new(Use {
                used: 0,
                more: Reservation::empty(memory, purpose, MemoryKind::Anonymous),
                most,
            }),
        }
    }

    /// From here on, at most `most` bytes beyond the reservations held.
    pub(crate) fn limit(&self, most: u64) {
        self.lock().most = most;
    }

    fn lock(&self) -> MutexGuard<'_, Use> {
        self.use_.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl MemoryAccountant for Room {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        if kind != MemoryKind::Anonymous {
            return self.behind.accountant().try_reserve(purpose, kind, bytes);
        }
        let mut now = self.lock();
        let left = (self.bytes + now.most).saturating_sub(now.used);
        if bytes > left {
            return Err(InsufficientBudget::new(purpose, bytes, left));
        }
        let beyond = (now.used + bytes).saturating_sub(self.bytes);
        let held = now.more.bytes();
        now.more.try_grow(beyond.saturating_sub(held))?;
        now.used += bytes;
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        if kind != MemoryKind::Anonymous {
            return self.behind.accountant().release(purpose, kind, bytes);
        }
        let mut now = self.lock();
        now.used -= bytes;
        let beyond = now.used.saturating_sub(self.bytes);
        let held = now.more.bytes();
        now.more.shrink(held.saturating_sub(beyond));
    }

    fn available(&self) -> u64 {
        let now = self.lock();
        let more = now.most.saturating_sub(now.more.bytes());
        self.bytes.saturating_sub(now.used) + more.min(self.behind.available())
    }

    fn pages(&self) -> Pages {
        self.behind.pages()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;

    use super::*;

    const HEAP: MemoryKind = MemoryKind::Anonymous;

    /// The buffers of a room take the reservations it holds first, then its budget up to
    /// its most, which can fall; given back in any order. Kills a room that does not
    /// count, that takes twice, that keeps what was refused, or that gives back what it
    /// holds.
    #[test]
    fn a_room_takes_what_it_holds_before_its_budget() {
        let budget = Arc::new(Budget::new(1000));
        let memory = Memory::from(Arc::clone(&budget));
        let held = [300, 200].map(|b| memory.reserve("held", HEAP, b).unwrap());
        let part = Arc::new(Room::new(&memory, held.into_iter().collect(), "more", 400));
        let room = Memory::from(Arc::clone(&part));
        assert_eq!((room.available(), budget.used()), (900, 500));

        let a = room.reserve("a", HEAP, 450).unwrap();
        assert_eq!((room.available(), budget.used()), (450, 500));
        let b = room.reserve("b", HEAP, 250).unwrap();
        assert_eq!((room.available(), budget.used()), (200, 700));
        assert!(room.reserve("c", HEAP, 201).is_err());
        assert_eq!((room.available(), budget.used()), (200, 700));
        // Another holder of the budget leaves less of it than the most.
        let other = memory.reserve("other", HEAP, 200).unwrap();
        assert_eq!(room.available(), 100);
        assert!(room.reserve("c", HEAP, 101).is_err());
        drop(other);
        part.limit(250);
        assert_eq!(room.available(), 50);
        assert!(room.reserve("c", HEAP, 51).is_err());

        drop(a);
        assert_eq!((room.available(), budget.used()), (500, 500));
        drop((b, room, part));
        assert_eq!(budget.used(), 0);
        let of = |purpose| {
            let report = budget.report();
            let found = report.purposes.iter().find(|p| p.purpose == purpose);
            found.map(|p| p.peak)
        };
        assert_eq!((of("more"), of("a")), (Some(200), None));
    }
}
