// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One ledger per process (ADR 0031, "The guarantee of memory"): budgets made within a root
//! reserve from it, a claim is reserved at once and used first, and a root counts the blocks
//! its allocator keeps.

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use std::alloc::Global;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use everygraph_core::{
    Budget, Claim, FileBytes, Held, InsufficientBudget, Kept, Memory, MemoryKind, PROCESS_RESERVE,
    Pages, ledger_within, par, reserve, widen,
};
use everygraph_core::{MemoryAccountant, Reservation};

use crate::support;

const ANON: MemoryKind = MemoryKind::Anonymous;

/// Calls inside a root, on many threads at once, reserving and releasing at random: the
/// root never passes its limit, a call never passes its own, and the root holds exactly
/// what the calls hold plus what is left of their claims; once they are dropped, nothing.
#[test]
fn calls_inside_a_root_share_its_limit_and_balance() {
    let root = Arc::new(Budget::new(10_000));
    let calls: Vec<Arc<Budget>> = (0..4_u64)
        .map(|i| Arc::new(Budget::within(&root, 3_000, 500 * i).unwrap()))
        .collect();
    let memories: Vec<Memory> = calls.iter().map(|c| Memory::from(Arc::clone(c))).collect();
    let granted = AtomicU64::new(0);
    par::for_each_range(4_000, std::num::NonZeroUsize::new(1).unwrap(), |range| {
        for i in range {
            let memory = &memories[i % 4];
            let bytes = 1 + (i as u64 * 7919) % 900;
            if let Ok(held) = memory.reserve("state", ANON, bytes) {
                granted.fetch_add(1, Ordering::Relaxed);
                assert!(root.used() <= 10_000);
                assert!(calls[i % 4].used() <= 3_000);
                // Some are held across the next reservations of the thread.
                if i % 3 == 0 {
                    let more = memory.reserve("more", ANON, bytes / 2);
                    assert!(root.used() <= 10_000);
                    drop(more);
                }
                drop(held);
            }
        }
    });
    assert!(granted.load(Ordering::Relaxed) > 100);
    let claims: u64 = (0..4).map(|i| 500 * i).sum();
    assert_eq!(root.used(), claims, "the claims are held, unused");
    // A call that ends gives back its claim; its own reservations stay in the root.
    let kept = memories[3].reserve("result", ANON, 1_200).unwrap();
    assert_eq!(root.used(), claims + 1_200 - 1_200, "the claim pays first");
    calls[3].settle(0);
    assert_eq!(root.used(), claims - 1_500 + 1_200);
    drop(kept);
    assert_eq!(root.used(), claims - 1_500);
    drop(memories);
    drop(calls);
    assert_eq!(root.used(), 0);
    // A call dropped while it still holds reservations, within and beyond its claim (a
    // panic between a reservation and its release), gives the root all of it back.
    let call = Budget::within(&root, 3_000, 500).unwrap();
    call.try_reserve("lost", ANON, 800).unwrap();
    assert_eq!(root.used(), 800);
    drop(call);
    assert_eq!(root.used(), 0);
}

/// A call that does not fit beside what others hold is refused when it claims, before
/// any work, and nothing is reserved; a reservation beyond the claim that the root does
/// not have is refused with what the call could still take.
#[test]
fn a_claim_or_a_reservation_the_root_lacks_is_refused() {
    let root = Arc::new(Budget::new(1_000));
    let first = Budget::within(&root, 1_000, 700).unwrap();
    assert_eq!(
        Budget::within(&root, 1_000, 400).unwrap_err(),
        InsufficientBudget::new("graphs and calls", 400, 300)
    );
    assert_eq!(root.used(), 700);
    let second = Arc::new(Budget::within(&root, 1_000, 100).unwrap());
    let memory = Memory::from(Arc::clone(&second));
    assert_eq!(
        memory.reserve("ranks", ANON, 301).unwrap_err(),
        InsufficientBudget::new("ranks", 301, 300),
        "what is left of the claim counts as available"
    );
    let held = memory.reserve("ranks", ANON, 250).unwrap();
    assert_eq!(memory.available(), 50);
    assert_eq!(
        memory.reserve("frontier", ANON, 51).unwrap_err(),
        InsufficientBudget::new("frontier", 51, 50)
    );
    assert_eq!((second.used(), root.used()), (250, 950));
    drop(first);
    assert_eq!(memory.available(), 750);
    drop(held);
    assert_eq!(root.used(), 100);
}

/// A call of the model: its claim, what it reserved, and whether it has ended.
#[derive(Clone, Copy, Debug)]
struct Modelled {
    claim: Claim,
    used: u64,
    ended: bool,
}

static TRIMMED: Shelf = Shelf::new();

/// A claim that is lowered (`trim_claim`) keeps what it says, or what the call has
/// reserved when that is more, and the root gets the rest at once; a larger ledger takes
/// what the reserve loses, and no more. Against a model, over
/// reservations, releases, trims, the end of a call and new calls in a fixed pseudo-random
/// order:
/// the root has reserved for each call the larger of its claim and what it reserved, and
/// its reserve until it ends, and tells the pages that it holds what each call reserved
/// and its reserve; and while another call holds all that the root has left, a reservation
/// is granted exactly when the claim still pays it, never from the reserve.
#[test]
fn a_trimmed_claim_keeps_what_it_says_and_the_root_gets_the_rest() {
    const OWN: u64 = 30_000;
    let pages = Pages::new("trimmed", &Global).keeping(&TRIMMED);
    let root = Arc::new(Budget::new(120_000).with_pages(pages));
    let others = Memory::from(Arc::clone(&root));
    let mut model = [(0, 0), (7_000, 0), (20_000, 3_000)].map(|(ledger, reserve)| Modelled {
        claim: Claim { ledger, reserve },
        used: 0,
        ended: false,
    });
    let mut calls: Vec<Arc<Budget>> = model
        .iter()
        .map(|call| Arc::new(Budget::within(&root, OWN, call.claim).unwrap()))
        .collect();
    let mut memories: Vec<Memory> = calls.iter().map(|c| Memory::from(Arc::clone(c))).collect();
    let mut held: [Vec<(Reservation, u64)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut state = 1_u64;
    let mut next = |below: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    let (mut paid, mut trimmed, mut raised) = (0, 0, 0);
    let rounds = support::sized(20_000, 1_000);
    for round in 0..rounds {
        let i = usize::try_from(next(3)).unwrap();
        let Modelled { claim, used, ended } = model[i];
        match next(8) {
            0..=3 => {
                let bytes = 1 + next(6_000);
                // On odd rounds another call holds all that the root has left.
                let alone = round % 2 == 0;
                let other = (!alone).then(|| {
                    let left = root.limit() - root.used();
                    others.reserve("another call", ANON, left).unwrap()
                });
                let fits = used + bytes <= if alone { OWN } else { claim.ledger };
                let got = memories[i].reserve("state", ANON, bytes);
                assert_eq!(got.is_ok(), fits, "round {round}: {model:?}");
                if let Ok(guard) = got {
                    held[i].push((guard, bytes));
                    model[i].used += bytes;
                    paid += usize::from(!alone);
                }
                drop(other);
            }
            4 | 5 if !held[i].is_empty() => {
                let at = usize::try_from(next(held[i].len() as u64)).unwrap();
                let used = used - held[i].swap_remove(at).1;
                model[i].used = used;
                if ended {
                    model[i].claim.ledger = claim.ledger.min(used);
                }
            }
            6 => {
                let to = Claim {
                    ledger: next(25_000),
                    reserve: next(6_000),
                };
                calls[i].trim_claim(to);
                let lost = if ended {
                    0
                } else {
                    claim.reserve.saturating_sub(to.reserve)
                };
                let ledger = if to.ledger > claim.ledger {
                    to.ledger.min(claim.ledger + lost)
                } else {
                    claim.ledger.min(to.ledger.max(used))
                };
                trimmed += usize::from(ledger < claim.ledger);
                raised += usize::from(ledger > claim.ledger);
                model[i].claim.ledger = ledger;
                if !ended {
                    model[i].claim.reserve = claim.reserve.min(to.reserve);
                }
            }
            _ => match next(30) {
                0 => {
                    let left = next(6_000);
                    calls[i].settle(left);
                    if !ended {
                        model[i].claim.reserve = claim.reserve.min(left);
                    }
                    model[i].claim.ledger = claim.ledger.min(used);
                    model[i].ended = true;
                }
                // The call is over, and another starts with a claim of its own.
                1..=4 => {
                    held[i].clear();
                    let claim = Claim {
                        ledger: next(25_000),
                        reserve: next(6_000),
                    };
                    calls[i] = Arc::new(Budget::within(&root, OWN, claim).unwrap());
                    memories[i] = Memory::from(Arc::clone(&calls[i]));
                    model[i] = Modelled {
                        claim,
                        used: 0,
                        ended: false,
                    };
                }
                _ => {}
            },
        }
        let of = |call: &Modelled| {
            let reserve = if call.ended { 0 } else { call.claim.reserve };
            call.claim.ledger.max(call.used) + reserve
        };
        let reserved: u64 = model.iter().map(of).sum();
        assert_eq!(root.used(), reserved, "round {round}: {model:?}");
        let holds: u64 = model.iter().map(|c| c.used + c.claim.reserve).sum();
        let told = TRIMMED.held.load(Ordering::Relaxed);
        assert_eq!(told, holds, "round {round}: {model:?}");
    }
    assert!(
        paid > rounds / 40 && trimmed.min(raised) > rounds / 200,
        "{paid} {trimmed} {raised}"
    );
    drop(held);
    drop(memories);
    drop(calls);
    assert_eq!(root.used(), 0);
}

/// A claim lowered while the threads of its call reserve and release: they hold no more
/// than the claim keeps, so none is refused, though another call takes every byte the
/// root gets back.
#[test]
fn a_claim_trimmed_while_its_call_reserves_still_pays_what_it_keeps() {
    const KEEP: u64 = 8_000;
    let root = Arc::new(Budget::new(50_000));
    let others = Memory::from(Arc::clone(&root));
    let call = Arc::new(Budget::within(&root, 50_000, 40_000).unwrap());
    let memory = Memory::from(Arc::clone(&call));
    let taken = AtomicU64::new(0);
    // Another call takes all that the root has left, unless a third takes it first.
    let take = || {
        let left = root.limit() - root.used();
        if others
            .accountant()
            .try_reserve("another call", ANON, left)
            .is_ok()
        {
            taken.fetch_add(left, Ordering::Relaxed);
        }
    };
    par::for_each_range(8_000, std::num::NonZeroUsize::MIN, |range| {
        for i in range {
            let step = i as u64 / 2;
            if i % 2 == 0 {
                call.trim_claim(Claim::from(40_000 - 8 * step));
                take();
            } else {
                // At most 100 bytes a thread: 80 threads hold no more than `KEEP`.
                let a = memory.reserve("state", ANON, 1 + step % 50).unwrap();
                let b = memory.reserve("more", ANON, 1 + step % 49).unwrap();
                drop((a, b));
            }
        }
    });
    take();
    assert_eq!(
        root.used(),
        50_000,
        "the claim it keeps, and the other call"
    );
    assert_eq!(taken.load(Ordering::Relaxed), 50_000 - KEEP - 8);
    others
        .accountant()
        .release("another call", ANON, taken.into_inner());
    drop(memory);
    drop(call);
    assert_eq!(root.used(), 0);
}

/// File-backed memory passes to the root unlimited, as in any budget.
#[test]
fn file_backed_memory_is_recorded_in_the_root() {
    let root = Arc::new(Budget::new(10));
    let call = Arc::new(Budget::within(&root, 10, 0).unwrap());
    let memory = Memory::from(Arc::clone(&call));
    let map = memory
        .reserve("mapped", MemoryKind::FileBacked, 1 << 40)
        .unwrap();
    assert_eq!(root.report().file_backed, 1 << 40);
    drop(map);
    assert_eq!(root.report().file_backed, 0);
}

/// Kept bytes, and the root's limit and ledger as it tells them. Asked to give back only
/// when the root is over its limit, since giving back may wait for the drive; it gives
/// back a little late, on whatever thread reserves.
struct Shelf {
    kept: AtomicU64,
    limit: AtomicU64,
    held: AtomicU64,
}

impl Shelf {
    const fn new() -> Self {
        Self {
            kept: AtomicU64::new(0),
            limit: AtomicU64::new(u64::MAX),
            held: AtomicU64::new(0),
        }
    }

    /// The room the limit leaves beside the ledger, read as the pages of `everygraph_io`
    /// read it: the limit first.
    fn room(&self) -> u64 {
        match self.limit.load(Ordering::Relaxed) {
            u64::MAX => u64::MAX,
            limit => limit.saturating_sub(self.held.load(Ordering::Relaxed)),
        }
    }
}

impl Kept for Shelf {
    fn bytes(&self) -> u64 {
        self.kept.load(Ordering::Relaxed)
    }

    fn give_back(&self, bytes: u64) {
        assert!(bytes > 0, "asked to give back nothing");
        for _ in 0..64 {
            std::hint::spin_loop();
        }
        let _ = self
            .kept
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |kept| {
                Some(kept.saturating_sub(bytes))
            });
    }

    fn rooted(&self, limit: u64) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    fn raised(&self, limit: u64) {
        self.limit.fetch_max(limit, Ordering::Relaxed);
    }

    fn held(&self, bytes: u64) {
        self.held.fetch_add(bytes, Ordering::Relaxed);
    }

    fn freed(&self, bytes: u64) {
        self.held.fetch_sub(bytes, Ordering::Relaxed);
    }
}

static SHELF: Shelf = Shelf::new();

/// A root counts what its pages keep: a reservation that would take the ledger and what
/// is kept above the limit has some given back first, and the reservation is never
/// refused for it. The pages read their room as the limit less what the root holds; the
/// part of a claim not used yet is room, until the call uses it.
#[test]
fn a_root_has_kept_blocks_given_back_before_it_passes_its_limit() {
    let room = || SHELF.room();
    let pages = Pages::new("kept", &Global).keeping(&SHELF);
    let root = Arc::new(Budget::new(1_000).with_pages(pages));
    let memory = Memory::from(Arc::clone(&root));
    SHELF.kept.store(600, Ordering::Relaxed);
    let a = memory.reserve("a", ANON, 300).unwrap();
    assert_eq!(SHELF.bytes(), 600, "within the limit, the blocks stay");
    assert_eq!(room(), 700);
    let b = memory.reserve("b", ANON, 500).unwrap();
    assert_eq!(SHELF.bytes(), 200, "800 held leave room for 200 kept");
    assert_eq!(room(), 200);
    // A budget inside the root takes its buffers from the root's pages, and leaves the
    // kept blocks to the root.
    let call = Arc::new(Budget::within(&root, 1_000, 0).unwrap());
    assert_eq!(call.pages().name(), "kept");
    // Nor does a reservation of nothing, or its release.
    call.try_reserve("none", ANON, 0).unwrap();
    call.release("none", ANON, 0);
    let purposes = root.report().purposes;
    assert_eq!(
        purposes.len(),
        2,
        "a call without a claim books nothing: {purposes:?}"
    );
    let c = Memory::from(Arc::clone(&call))
        .reserve("c", ANON, 150)
        .unwrap();
    assert_eq!(SHELF.bytes(), 50);
    assert_eq!(room(), 50);
    drop(b);
    assert_eq!(room(), 550, "a release makes room");
    drop((a, c, call));
    assert_eq!(room(), 1_000);
    // A claim not used yet leaves its room to what is kept; what is reserved inside it
    // takes the room back.
    let call = Arc::new(Budget::within(&root, 1_000, 500).unwrap());
    SHELF.kept.store(600, Ordering::Relaxed);
    let inside = Memory::from(Arc::clone(&call));
    let d = inside.reserve("d", ANON, 100).unwrap();
    assert_eq!(SHELF.bytes(), 600, "100 held leave room for 600 kept");
    assert_eq!(room(), 900);
    let e = inside.reserve("e", ANON, 350).unwrap();
    assert_eq!(SHELF.bytes(), 550, "450 held leave room for 550 kept");
    let f = inside.reserve("f", ANON, 150).unwrap();
    assert_eq!(SHELF.bytes(), 400, "beyond the claim: 600 held");
    assert_eq!(room(), 400);
    drop(f);
    assert_eq!(room(), 550, "what goes back to the claim is room again");
    call.settle(0);
    assert_eq!(room(), 550);
    drop((d, e, call));
    assert_eq!(room(), 1_000);
    assert_eq!(root.used(), 0);
}

static OPEN: Shelf = Shelf::new();

/// A root without a limit tells its pages that their room is unbounded, whatever its
/// ledger and the calls inside it hold, and has nothing given back.
#[test]
fn a_root_without_a_limit_leaves_its_pages_unbounded_room() {
    let room = || OPEN.room();
    let pages = Pages::new("open", &Global).keeping(&OPEN);
    let root = Arc::new(Budget::unlimited().with_pages(pages));
    OPEN.kept.store(1 << 40, Ordering::Relaxed);
    let a = Memory::from(Arc::clone(&root))
        .reserve("a", ANON, 1 << 30)
        .unwrap();
    assert_eq!(room(), u64::MAX);
    let call = Arc::new(Budget::within(&root, u64::MAX, 1 << 20).unwrap());
    let inside = Memory::from(Arc::clone(&call));
    let b = inside.reserve("b", ANON, 1 << 10).unwrap();
    assert_eq!(room(), u64::MAX);
    let c = inside.reserve("c", ANON, 1 << 21).unwrap();
    assert_eq!(room(), u64::MAX, "beyond the claim");
    drop((b, c));
    assert_eq!(room(), u64::MAX);
    call.settle(0);
    drop((a, call));
    assert_eq!(room(), u64::MAX);
    assert_eq!(OPEN.bytes(), 1 << 40, "nothing was given back");
}

static CLAIMED: Shelf = Shelf::new();

/// A claim not used yet is room for what is kept from the moment it is made: making it
/// gives nothing back while what is kept fits beside what is held.
#[test]
fn a_new_claim_has_nothing_given_back() {
    let pages = Pages::new("claimed", &Global).keeping(&CLAIMED);
    let root = Arc::new(Budget::new(1_000).with_pages(pages));
    CLAIMED.kept.store(600, Ordering::Relaxed);
    let call = Budget::within(&root, 1_000, 500).unwrap();
    assert_eq!(CLAIMED.bytes(), 600, "nothing holds the claim yet");
    assert_eq!(CLAIMED.room(), 1_000);
    drop(call);
    assert_eq!(root.used(), 0);
}

static RESERVED: Shelf = Shelf::new();

/// The reserve of a claim is held from the claim on: what is kept leaves its room at
/// once, before any reservation, and no reservation of the call uses it. It is lowered
/// with the claim. When the call ends, the part that the process still holds stays held
/// until the call's budget is dropped, but another call can reserve its bytes: its own
/// reserve counts them.
#[test]
fn a_claims_reserve_is_never_room_for_what_is_kept() {
    let pages = Pages::new("reserved", &Global).keeping(&RESERVED);
    let root = Arc::new(Budget::new(1_000).with_pages(pages));
    RESERVED.kept.store(900, Ordering::Relaxed);
    let claim = Claim {
        ledger: 300,
        reserve: 200,
    };
    let call = Arc::new(Budget::within(&root, 1_000, claim).unwrap());
    assert_eq!((RESERVED.bytes(), RESERVED.room()), (800, 800));
    assert_eq!(root.used(), 500);
    let other = Budget::within(&root, 1_000, 500).unwrap();
    let inside = Memory::from(Arc::clone(&call));
    let a = inside.reserve("a", ANON, 300).unwrap();
    assert_eq!((RESERVED.bytes(), RESERVED.room()), (500, 500));
    assert_eq!(
        inside.reserve("b", ANON, 1).unwrap_err(),
        InsufficientBudget::new("b", 1, 0),
        "the reserve pays no reservation"
    );
    let lower = Claim {
        ledger: 0,
        reserve: 80,
    };
    call.trim_claim(lower);
    assert_eq!((root.used(), RESERVED.room()), (880, 620));
    call.settle(50);
    assert_eq!((root.used(), RESERVED.room()), (800, 650));
    call.settle(0);
    assert_eq!(RESERVED.room(), 650, "a call ends once");
    drop(a);
    assert_eq!((root.used(), RESERVED.room()), (500, 950));
    drop((other, inside, call));
    assert_eq!((root.used(), RESERVED.room()), (0, 1_000));
}

static TOLD: Shelf = Shelf::new();

/// A root tells its pages its limit when it is made, so a bounded root made after an
/// unbounded one holds what is kept to its own room before its first reservation.
#[test]
fn a_root_tells_its_limit_when_it_is_made() {
    let room = || TOLD.room();
    let pages = Pages::new("told", &Global).keeping(&TOLD);
    drop(Budget::unlimited().with_pages(pages));
    assert_eq!(room(), u64::MAX);
    let root = Budget::new(1_000).with_pages(pages);
    assert_eq!(room(), 1_000);
    drop(root);
    // A budget inside a root leaves the room to the root.
    let root = Arc::new(Budget::new(2_000).with_pages(pages));
    let call = Budget::within(&root, 10, 0).unwrap().with_pages(pages);
    assert_eq!(room(), 2_000);
    drop(call);
}

static MOVED: Shelf = Shelf::new();

/// A root given its pages after a reservation tells them what it holds already, and a
/// root or a call dropped with a reservation never released frees it: the room is the
/// limit less what the root holds at every step.
#[test]
fn a_root_tells_its_pages_what_it_holds_when_it_gets_them_and_when_it_is_dropped() {
    let room = || MOVED.room();
    let pages = Pages::new("moved", &Global).keeping(&MOVED);
    let root = Budget::new(1_000);
    root.try_reserve("early", ANON, 400).unwrap();
    let root = root.with_pages(pages);
    assert_eq!(room(), 600);
    root.release("early", ANON, 400);
    assert_eq!(room(), 1_000);
    root.try_reserve("never released", ANON, 400).unwrap();
    assert_eq!(room(), 600);
    drop(root);
    let root = Arc::new(Budget::new(1_000).with_pages(pages));
    assert_eq!(room(), 1_000);
    // So does a call dropped with a reservation never released, beyond its claim.
    let call = Budget::within(&root, 1_000, 100).unwrap();
    call.try_reserve("never released", ANON, 250).unwrap();
    assert_eq!(room(), 750);
    drop(call);
    assert_eq!(room(), 1_000);
    // A root that leaves its pages frees what it holds there.
    let root = Arc::into_inner(root).unwrap();
    root.try_reserve("leaving", ANON, 300).unwrap();
    let root = root.with_pages(Pages::HEAP);
    assert_eq!(MOVED.held.load(Ordering::Relaxed), 0);
    root.release("leaving", ANON, 300);
}

static CLAIMS: Shelf = Shelf::new();

/// Claims made and dropped on many threads beside threads that raise the limit and read
/// the room: a claim not used holds nothing, so every room read is the limit less what
/// the root holds, never more, and the last raise is read.
#[test]
fn a_room_read_beside_claims_is_never_more_than_the_limit_leaves() {
    let pages = Pages::new("claims", &Global).keeping(&CLAIMS);
    let root = Arc::new(Budget::new(1_000).with_pages(pages));
    let held = Memory::from(Arc::clone(&root))
        .reserve("held", ANON, 600)
        .unwrap();
    let highest = AtomicU64::new(0);
    let rounds = support::sized(20_000, 20);
    par::with_threads(NonZeroUsize::new(24).unwrap(), || {
        par::for_each_range(24, NonZeroUsize::MIN, |range| {
            for round in 0..rounds {
                if range.start % 2 == 0 {
                    drop(Budget::within(&root, 1_000, 30).unwrap());
                } else {
                    root.raise_to(1_000 + everygraph_core::widen(round));
                    highest.fetch_max(CLAIMS.room(), Ordering::Relaxed);
                }
            }
        });
    })
    .unwrap();
    assert_eq!(highest.load(Ordering::Relaxed), root.limit() - 600);
    drop(held);
}

/// A shelf whose first raise after `then` is set reserves 400 in that root before the
/// raise reaches the shelf, as another thread could between the two; and the most room
/// read beyond what the limit leaves beside the root's ledger.
struct Late {
    shelf: Shelf,
    then: Mutex<Option<Arc<Budget>>>,
    excess: AtomicU64,
}

impl Late {
    fn excess(&self, root: &Budget) {
        let room = root.limit() - root.used();
        self.excess
            .fetch_max(self.shelf.room().saturating_sub(room), Ordering::Relaxed);
    }
}

impl Kept for Late {
    fn bytes(&self) -> u64 {
        0
    }

    fn give_back(&self, _: u64) {}

    fn rooted(&self, limit: u64) {
        self.shelf.rooted(limit);
    }

    fn raised(&self, limit: u64) {
        let root = self.then.lock().unwrap().take();
        if let Some(root) = root {
            root.try_reserve("held", ANON, 400).unwrap();
            self.excess(&root);
        }
        self.shelf.raised(limit);
    }

    fn held(&self, bytes: u64) {
        self.shelf.held(bytes);
    }

    fn freed(&self, bytes: u64) {
        self.shelf.freed(bytes);
    }
}

static LATE: Late = Late {
    shelf: Shelf::new(),
    then: Mutex::new(None),
    excess: AtomicU64::new(0),
};

/// A reservation made while a raise of the limit is on its way to the pages: the room
/// the pages read is never more than the limit leaves beside the ledger, and afterwards
/// it is that of the latest ledger.
#[test]
fn a_reservation_during_a_raise_leaves_no_room_beyond_the_ledger() {
    let pages = Pages::new("late", &Global).keeping(&LATE);
    let root = Arc::new(Budget::new(500).with_pages(pages));
    *LATE.then.lock().unwrap() = Some(Arc::clone(&root));
    root.raise_to(1_000);
    LATE.excess(&root);
    assert_eq!(LATE.shelf.room(), 600);
    root.release("held", ANON, 400);
    LATE.excess(&root);
    assert_eq!(LATE.shelf.room(), 1_000);
    assert_eq!(LATE.excess.load(Ordering::Relaxed), 0);
}

static YIELDING: Shelf = Shelf::new();

/// Calls inside a root whose pages keep memory, on many threads at once, reserving,
/// releasing and being refused at random, while the root gives back and tells the room:
/// the root never passes its limit, and once the calls are dropped it holds nothing and
/// tells its whole limit as room.
#[test]
fn calls_balance_while_their_root_gives_back_kept_memory() {
    let pages = Pages::new("yielding", &Global).keeping(&YIELDING);
    let root = Arc::new(Budget::new(6_000).with_pages(pages));
    let calls: Vec<Arc<Budget>> = (0..3_u64)
        .map(|i| {
            let claim = Claim {
                ledger: 700 * i,
                reserve: 100 * i,
            };
            Arc::new(Budget::within(&root, 3_000, claim).unwrap())
        })
        .collect();
    let memories: Vec<Memory> = calls.iter().map(|c| Memory::from(Arc::clone(c))).collect();
    let refused = AtomicU64::new(0);
    par::for_each_range(1_500, std::num::NonZeroUsize::new(1).unwrap(), |range| {
        for i in range {
            if i % 50 == 0 {
                YIELDING.kept.fetch_add(400, Ordering::Relaxed);
            }
            let memory = &memories[i % 3];
            let bytes = 1 + (i as u64 * 7919) % 1_400;
            match memory.reserve("state", ANON, bytes) {
                Ok(held) => {
                    assert!(root.used() <= 6_000);
                    let more = memory.reserve("more", ANON, bytes);
                    assert!(root.used() <= 6_000);
                    drop((more, held));
                }
                Err(_) => {
                    refused.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    });
    let claims: u64 = (0..3).map(|i| 800 * i).sum();
    assert_eq!(root.used(), claims, "the claims are reserved, unused");
    let reserves: u64 = (0..3).map(|i| 100 * i).sum();
    assert_eq!(YIELDING.room(), 6_000 - reserves);
    drop(memories);
    drop(calls);
    assert_eq!(root.used(), 0);
    assert_eq!(YIELDING.room(), 6_000);
}

/// The root reports what the budgets inside it hold under one purpose, whatever they
/// reserved it for and in whatever order they give it back: nothing is left over.
#[test]
fn the_root_report_balances_whatever_the_order_of_release() {
    let root = Arc::new(Budget::new(1_000));
    let call = Arc::new(Budget::within(&root, 1_000, 100).unwrap());
    let memory = Memory::from(Arc::clone(&call));
    let a = memory.reserve("a", ANON, 100).unwrap();
    let b = memory.reserve("b", ANON, 50).unwrap();
    drop(a);
    drop(b);
    call.settle(0);
    let report = root.report();
    assert_eq!(report.used, 0);
    assert!(
        report.purposes.iter().all(|p| p.current == 0),
        "{:?}",
        report.purposes
    );
}

/// Purposes first reserved on every thread of a pool at once get one line each:
/// threads that race for the same free slot of the report, for the same purpose or for
/// another, each end in the line of their own purpose. Each of the four turns of the
/// purposes over the threads, many times.
#[test]
fn purposes_first_reserved_at_once_get_one_line_each() {
    const PURPOSES: [&str; 4] = ["a", "b", "c", "d"];
    for _ in 0..support::sized(32, 1) {
        for turn in 0..4 {
            let (threads, lines) = par::with_threads(NonZeroUsize::new(8).unwrap(), || {
                let threads = par::sum_over_threads(|| Some(1)).unwrap();
                let budget = Budget::unlimited();
                let arrived = AtomicU64::new(0);
                par::sum_over_threads(|| {
                    let thread = arrived.fetch_add(1, Ordering::AcqRel);
                    while arrived.load(Ordering::Acquire) < threads {
                        std::hint::spin_loop();
                    }
                    let purpose = PURPOSES[(usize::try_from(thread).unwrap() + turn) % 4];
                    budget.try_reserve(purpose, ANON, 1).unwrap();
                    Some(0)
                });
                let lines: Vec<_> = budget
                    .report()
                    .purposes
                    .iter()
                    .map(|p| (p.purpose, p.current))
                    .collect();
                (threads, lines)
            })
            .unwrap();
            let threads = usize::try_from(threads).unwrap();
            let expected: Vec<_> = (0..4)
                .map(|p| {
                    (
                        PURPOSES[p],
                        (0..threads).filter(|t| (t + turn) % 4 == p).count(),
                    )
                })
                .filter(|&(_, count)| count > 0)
                .map(|(purpose, count)| (purpose, widen(count)))
                .collect();
            assert_eq!(lines, expected, "turn {turn}");
        }
    }
}

/// The ledger a budget leaves beside the reserve is the largest that fits, over budgets
/// from below the reserve to the top of `u64`; the reserve grows with each of its terms,
/// and each term counts its own bytes of files.
#[test]
fn the_ledger_within_a_budget_is_the_largest_that_fits() {
    let none = FileBytes::NONE;
    assert_eq!(reserve(0, none, 0), PROCESS_RESERVE);
    assert_eq!(reserve(3, none, 0) - reserve(2, none, 0), 2 << 20);
    // A byte of the ledger holds its page tables: no less than the 512 tables of a GiB
    // and the table above them, a page each, and within 0.1 % of them. Of 512 GiB, one
    // more table at the top.
    let tables = |ledger: u64| reserve(0, none, ledger) - PROCESS_RESERVE;
    let (gib, top) = (513 * 4_096, (512 * 513 + 1) * 4_096);
    assert_eq!(tables(0), 0);
    assert!(
        (gib..gib + gib / 1_000).contains(&tables(1 << 30)),
        "{} bytes of page tables for a GiB, {gib} held",
        tables(1 << 30)
    );
    assert!((top..top + top / 1_000).contains(&tables(512 << 30)));
    // A byte read through the page cache holds its part of the index: no less than what
    // the kernel charges for a GiB read cold, 4,160 nodes of 592 bytes
    // (`docs/FINDINGS.md`, "Memory and native I/O"), and within 1 % of it.
    let index = |cached: u64| reserve(0, FileBytes { mapped: 0, cached }, 0) - PROCESS_RESERVE;
    let charged = 4_160 * 592;
    assert_eq!(index(0), 0);
    assert!(
        (charged..charged + charged / 100).contains(&index(1 << 30)),
        "{} bytes of index for a GiB, {charged} charged",
        index(1 << 30)
    );
    assert!(index(8 << 30).abs_diff(8 * index(1 << 30)) < 8);
    // A mapped byte holds the page tables of a byte of the ledger and no index; a file
    // read through its map holds both.
    let mapped = |mapped: u64| reserve(0, FileBytes { mapped, cached: 0 }, 0);
    assert_eq!(mapped(1 << 30), reserve(0, none, 1 << 30));
    assert_eq!(
        reserve(0, FileBytes::mapped(1 << 30), 0),
        mapped(1 << 30) + index(1 << 30)
    );
    // The largest inputs do not overflow; on 64-bit targets the thread term alone saturates.
    let largest = reserve(usize::MAX, FileBytes::mapped(u64::MAX), u64::MAX);
    assert!(largest >= u64::MAX / 512, "{largest}");
    if usize::BITS == 64 {
        assert_eq!(largest, u64::MAX);
    }
    let stream = FileBytes {
        mapped: 4_095,
        cached: 1 << 30,
    };
    for threads in [0, 1, 7] {
        for files in [
            none,
            FileBytes::mapped(1),
            stream,
            FileBytes::mapped(1 << 30),
        ] {
            let base = reserve(threads, files, 0);
            for budget in [
                0,
                base - 1,
                base,
                base + 1,
                base + 513,
                base + 100_003,
                1 << 40,
                u64::MAX - 1,
            ] {
                let ledger = ledger_within(budget, threads, files);
                let largest = |l: u64| {
                    l.checked_add(reserve(threads, files, l))
                        .is_some_and(|total| total <= budget)
                };
                assert!(
                    budget < base || largest(ledger),
                    "{budget} {threads} {files:?}"
                );
                assert!(
                    !largest(ledger + 1),
                    "{budget} {threads} {files:?}: {ledger} is not the largest"
                );
                if budget < base {
                    assert_eq!(ledger, 0);
                }
            }
        }
    }
}

/// A user's budget raises the limit of the process's root, never lowers it; the pages are
/// told each rise, and nothing when the limit stays.
#[test]
fn raising_a_limit_never_lowers_it() {
    static TOLD: Rises = Rises(Mutex::new(Vec::new()));
    let pages = Pages::new("rises", &Global).keeping(&TOLD);
    let root = Budget::new(1_000).with_pages(pages);
    for (to, limit) in [(500, 1_000), (1_000, 1_000), (4_000, 4_000), (4_000, 4_000)] {
        root.raise_to(to);
        assert_eq!(root.limit(), limit);
    }
    assert_eq!(*TOLD.0.lock().unwrap(), [4_000]);
}

/// Keeps nothing, and records the limits it is told.
struct Rises(Mutex<Vec<u64>>);

impl Kept for Rises {
    fn bytes(&self) -> u64 {
        0
    }

    fn give_back(&self, _: u64) {}

    fn raised(&self, limit: u64) {
        self.0.lock().unwrap().push(limit);
    }
}

/// A [`Held`] value is freed while its reservation still covers it: the ledger shows the
/// bytes as free only after they are.
#[test]
fn a_held_value_is_freed_before_its_reservation_is_given_back() {
    struct Value<'m>(&'m Memory, &'m AtomicU64);
    impl Drop for Value<'_> {
        fn drop(&mut self) {
            self.1.store(self.0.available(), Ordering::Relaxed);
        }
    }
    let memory = Memory::from(Arc::new(Budget::new(1_000)));
    let available_at_free = AtomicU64::new(0);
    let held = Held::new(
        Value(&memory, &available_at_free),
        memory.reserve("value", ANON, 600).unwrap(),
    );
    assert_eq!(memory.available(), 400);
    drop(held);
    assert_eq!(available_at_free.load(Ordering::Relaxed), 400);
    assert_eq!(memory.available(), 1_000);
}
