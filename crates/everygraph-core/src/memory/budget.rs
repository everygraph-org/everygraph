// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Budget`], the accountant of the engine.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::{InsufficientBudget, MemoryAccountant, MemoryKind, PROCESS_ITSELF, Pages};

/// Distinct (purpose, kind) pairs tracked one by one; any further pair is added to the
/// shared "other purposes" entry of its kind. A kernel names a handful.
const PURPOSE_SLOTS: usize = 64;

/// The name the report gives to the pairs beyond [`PURPOSE_SLOTS`].
const OTHER_PURPOSES: &str = "(other purposes)";

/// A fixed memory budget: limits anonymous memory, records file-backed memory, and
/// keeps current and peak bytes overall and per purpose.
///
/// A budget made with [`new`](Self::new) is a root: the ledger of a process. Everything
/// in it is lock-free, a reservation is a few atomic operations, and nothing can block,
/// so it can be used from a browser's main thread. When its [`Pages`] keep memory
/// ([`Kept`](super::Kept)), the root counts it as held: a reservation that would take
/// what the root holds and what is kept above the limit has the pages give some back
/// first, which may wait (for written files to reach the drive).
///
/// A budget made with [`within`](Self::within) is a call's, inside a root: each of its
/// reservations is also a reservation of the root, so every call and every graph of a
/// process shares the root's limit (ADR 0031, "The guarantee of memory"). It can start with a
/// claim on the root, which its reservations use first: a call that claims its plan when it
/// starts cannot be refused later because another call took the memory meanwhile. A call
/// that comes to know it needs less lowers its claim
/// ([`trim_claim`](MemoryAccountant::trim_claim)), and other calls get the rest. The part
/// of a [`Claim`] that is the call's reserve is held from the start: no reservation uses
/// it, and nothing that the pages keep takes its room.
///
/// # Panics
///
/// [`release`](MemoryAccountant::release) panics when it is asked to give back more
/// anonymous memory than is reserved: that is a bug in the caller, and the count would
/// be wrong from then on. The guards of this crate cannot cause it.
#[derive(Debug)]
pub struct Budget {
    limit: AtomicU64,
    used: AtomicU64,
    peak: AtomicU64,
    file_backed: AtomicU64,
    file_backed_peak: AtomicU64,
    purposes: Box<[Slot]>,
    /// The pairs beyond the table: anonymous first, file-backed second. Labelled when
    /// the budget is made, so that no reservation ever initializes a shared label.
    other: [Slot; 2],
    pages: Pages,
    root: Option<Link>,
    /// In a root: what it and the budgets inside it have reserved, and the reserve of each
    /// call. The rest of a claim not used yet is reserved, but nothing holds it, so it is
    /// not held: it is room for what the pages keep.
    held: AtomicU64,
}

/// What a budget [`within`](Budget::within) a root claims of it. A number is a claim for
/// reservations alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claim {
    /// Bytes that the budget's own reservations use first.
    pub ledger: u64,
    /// The call's part of the [`reserve`](super::reserve()), beside the process's: memory
    /// that the process holds for the call and no reservation counts. The root holds it
    /// from the claim until the call ends.
    pub reserve: u64,
}

impl From<u64> for Claim {
    fn from(ledger: u64) -> Self {
        Self { ledger, reserve: 0 }
    }
}

/// What a budget made [`within`](Budget::within) a root holds of it.
#[derive(Debug)]
struct Link {
    root: Arc<Budget>,
    share: Mutex<Share>,
}

/// Bytes the root has for a budget inside it: `claimed` of its claim, of which `left` is
/// not used yet, `extra` reserved one by one beyond the claim, and `reserve`. The budget's
/// own reservations are `claimed - left + extra` at every moment the lock is free, and the
/// root holds them and `reserve`. Once `settled`, `left` is 0 and stays 0, and `reserve`
/// is held but no longer reserved.
#[derive(Debug)]
struct Share {
    claimed: u64,
    left: u64,
    extra: u64,
    reserve: u64,
    settled: bool,
}

/// The purpose under which a root holds what the budgets inside it hold or claim: their
/// own purposes are in their own reports.
const INSIDE: &str = "graphs and calls";

/// Whether a reservation for `purpose` counts in the process's ledger of
/// [`untracked`](super::untracked): not a root's part for the budgets inside it, which
/// count their own, nor the process's part of the reserve, which is room for heap that
/// no ledger counts.
fn tracked(purpose: &str) -> bool {
    purpose != INSIDE && purpose != PROCESS_ITSELF
}

/// Counters of one (purpose, kind) pair. A slot is claimed by writing its key with a
/// compare-and-swap; only the winner sets the label, so `OnceLock::set` never waits.
#[derive(Debug)]
struct Slot {
    key: AtomicU64,
    label: OnceLock<(&'static str, MemoryKind)>,
    current: AtomicU64,
    peak: AtomicU64,
}

impl Slot {
    fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            label: OnceLock::new(),
            current: AtomicU64::new(0),
            peak: AtomicU64::new(0),
        }
    }

    fn labelled(purpose: &'static str, kind: MemoryKind) -> Self {
        Self {
            label: OnceLock::from((purpose, kind)),
            ..Self::new()
        }
    }

    fn add(&self, bytes: u64) {
        let now = saturating_add(&self.current, bytes);
        self.peak.fetch_max(now, Ordering::Relaxed);
    }

    fn sub(&self, bytes: u64) {
        let _ = update(&self.current, |current| Some(current.saturating_sub(bytes)));
    }
}

/// Replaces the value of `counter` by `f(value)` atomically, unless `f` returns `None`.
/// Returns the previous value, or `Err` with the current one. (`AtomicU64::fetch_update`
/// does this, but is deprecated on current Rust under a name the minimum supported
/// version does not have.)
fn update(counter: &AtomicU64, f: impl Fn(u64) -> Option<u64>) -> Result<u64, u64> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        let new = f(current).ok_or(current)?;
        match counter.compare_exchange_weak(current, new, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(previous) => return Ok(previous),
            Err(actual) => current = actual,
        }
    }
}

/// Adds `bytes` to `counter` without wrapping; returns the new value.
fn saturating_add(counter: &AtomicU64, bytes: u64) -> u64 {
    let previous = update(counter, |current| Some(current.saturating_add(bytes)))
        .unwrap_or_else(|current| current);
    previous.saturating_add(bytes)
}

/// FNV-1a of the purpose, with the kind folded in; never 0, which marks a free slot.
/// Two pairs with the same key would share counters; with 64-bit keys and a few dozen
/// purposes that does not happen in practice, and it would only merge two lines of a
/// report, never change what is limited.
fn key(purpose: &str, kind: MemoryKind) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in purpose.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if kind == MemoryKind::FileBacked {
        hash = !hash;
    }
    hash.max(1)
}

/// What a [`Budget`] has seen.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemoryReport {
    /// The budget for anonymous memory, in bytes (`u64::MAX` when unlimited).
    pub limit: u64,
    /// Anonymous bytes reserved now.
    pub used: u64,
    /// Most anonymous bytes reserved at any one time.
    pub peak: u64,
    /// File-backed bytes recorded now.
    pub file_backed: u64,
    /// Most file-backed bytes recorded at any one time.
    pub file_backed_peak: u64,
    /// Per purpose, sorted by purpose and kind.
    pub purposes: Vec<PurposeUsage>,
}

/// Bytes held for one purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurposeUsage {
    /// The purpose, as given to the reservations.
    pub purpose: &'static str,
    /// What the memory is backed by.
    pub kind: MemoryKind,
    /// Bytes held now.
    pub current: u64,
    /// Most bytes held at any one time for this purpose alone. The peaks of different
    /// purposes need not have happened at the same moment, so they do not add up to
    /// [`MemoryReport::peak`].
    pub peak: u64,
}

impl Budget {
    /// A budget of `limit` bytes of anonymous memory.
    #[must_use]
    pub fn new(limit: u64) -> Self {
        Self {
            limit: AtomicU64::new(limit),
            used: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            file_backed: AtomicU64::new(0),
            file_backed_peak: AtomicU64::new(0),
            purposes: (0..PURPOSE_SLOTS).map(|_| Slot::new()).collect(),
            other: [
                Slot::labelled(OTHER_PURPOSES, MemoryKind::Anonymous),
                Slot::labelled(OTHER_PURPOSES, MemoryKind::FileBacked),
            ],
            pages: Pages::HEAP,
            root: None,
            held: AtomicU64::new(0),
        }
    }

    /// A budget of `limit` bytes inside `root`, with `claim` of the root reserved for it at
    /// once. Its buffers come from the root's pages. The claim's reserve is held from now
    /// on: the pages give back what they keep in its room.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] if the root does not have the claim left. Nothing is
    /// reserved then.
    pub fn within(
        root: &Arc<Self>,
        limit: u64,
        claim: impl Into<Claim>,
    ) -> Result<Self, InsufficientBudget> {
        let Claim { ledger, reserve } = claim.into();
        let all = ledger.saturating_add(reserve);
        if all > 0 {
            root.book(INSIDE, MemoryKind::Anonymous, all)?;
        }
        if reserve > 0 {
            root.hold(reserve);
            root.give_back_kept();
        }
        let mut budget = Self::new(limit);
        budget.pages = root.pages;
        budget.root = Some(Link {
            root: Arc::clone(root),
            share: Mutex::new(Share {
                claimed: ledger,
                left: ledger,
                extra: 0,
                reserve,
                settled: false,
            }),
        });
        Ok(budget)
    }

    /// Gives the root what is left of the claim: the call it was for has ended, and what
    /// it still holds (a result, a representation kept for the next call) stays reserved
    /// in the root. Of the claim's reserve, the process still holds `reserve` bytes: no
    /// call has them reserved any more, and what the pages keep leaves room for them until
    /// this budget is dropped. Does nothing for a root, or a second time.
    pub fn settle(&self, reserve: u64) {
        if let Some(link) = &self.root {
            let ended = {
                let mut share = link.lock();
                if share.settled {
                    return;
                }
                share.settled = true;
                let left = std::mem::take(&mut share.left);
                share.claimed -= left;
                link.root
                    .unbook(INSIDE, MemoryKind::Anonymous, left + share.reserve);
                share.lower_reserve(reserve)
            };
            link.root.free(ended);
        }
    }

    /// The root this budget is inside, or itself.
    #[must_use]
    pub fn root(self: &Arc<Self>) -> Arc<Self> {
        self.root
            .as_ref()
            .map_or_else(|| Arc::clone(self), |link| Arc::clone(&link.root))
    }

    /// The same budget, with its buffers allocated from `pages` instead of the heap. A
    /// root tells the new pages its limit ([`Kept::rooted`](super::Kept::rooted)) and
    /// what it holds already, and the pages it had that it no longer holds it.
    #[must_use]
    pub fn with_pages(mut self, pages: Pages) -> Self {
        if self.root.is_none() {
            let held = *self.held.get_mut();
            if let Some(kept) = self.pages.kept {
                kept.freed(held);
            }
            if let Some(kept) = pages.kept {
                kept.rooted(self.limit());
                kept.held(held);
            }
        }
        self.pages = pages;
        self
    }

    /// A budget that refuses nothing (`u64::MAX` bytes) and still counts.
    #[must_use]
    pub fn unlimited() -> Self {
        Self::new(u64::MAX)
    }

    /// The limit on anonymous memory, in bytes.
    #[must_use]
    pub fn limit(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Raises the limit to `bytes` if it is lower: a budget the user gave a graph or a
    /// call is honoured inside the process's root (P-17).
    pub fn raise_to(&self, bytes: u64) {
        let previous = self.limit.fetch_max(bytes, Ordering::Relaxed);
        if bytes > previous
            && self.root.is_none()
            && let Some(kept) = self.pages.kept
        {
            kept.raised(bytes);
        }
    }

    /// Anonymous bytes reserved now.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// Most anonymous bytes reserved at any one time.
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.peak.load(Ordering::Relaxed)
    }

    /// Everything the budget has seen, for reports and for comparing the plan's
    /// estimate with what was reserved (ux-contract P-9).
    #[must_use]
    pub fn report(&self) -> MemoryReport {
        let mut purposes: Vec<PurposeUsage> = self
            .purposes
            .iter()
            .chain(
                self.other
                    .iter()
                    .filter(|slot| slot.peak.load(Ordering::Relaxed) > 0),
            )
            .filter_map(|slot| {
                let &(purpose, kind) = slot.label.get()?;
                Some(PurposeUsage {
                    purpose,
                    kind,
                    current: slot.current.load(Ordering::Relaxed),
                    peak: slot.peak.load(Ordering::Relaxed),
                })
            })
            .collect();
        purposes.sort_by(|a, b| {
            (a.purpose, a.kind == MemoryKind::FileBacked)
                .cmp(&(b.purpose, b.kind == MemoryKind::FileBacked))
        });
        MemoryReport {
            limit: self.limit(),
            used: self.used(),
            peak: self.peak(),
            file_backed: self.file_backed.load(Ordering::Relaxed),
            file_backed_peak: self.file_backed_peak.load(Ordering::Relaxed),
            purposes,
        }
    }

    /// The counters of (`purpose`, `kind`), claiming a slot the first time.
    fn slot(&self, purpose: &'static str, kind: MemoryKind) -> &Slot {
        let key = key(purpose, kind);
        for slot in &*self.purposes {
            let found = match slot.key.load(Ordering::Acquire) {
                0 => match slot
                    .key
                    .compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        // Only the winner of the swap gets here: `set` cannot wait.
                        let _ = slot.label.set((purpose, kind));
                        true
                    }
                    Err(other) => other == key,
                },
                other => other == key,
            };
            if found {
                return slot;
            }
        }
        &self.other[usize::from(kind == MemoryKind::FileBacked)]
    }
}

impl Share {
    /// Lowers the reserve to `bytes`, or leaves it when it is less; returns what it lost.
    fn lower_reserve(&mut self, bytes: u64) -> u64 {
        let over = self.reserve.saturating_sub(bytes);
        self.reserve -= over;
        over
    }
}

impl Link {
    fn lock(&self) -> std::sync::MutexGuard<'_, Share> {
        self.share.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `bytes` from the claim, and what it lacks from the root.
    fn take(&self, purpose: &'static str, bytes: u64) -> Result<(), InsufficientBudget> {
        {
            let mut share = self.lock();
            let from_claim = bytes.min(share.left);
            let beyond = bytes - from_claim;
            if beyond > 0 {
                self.root
                    .book(INSIDE, MemoryKind::Anonymous, beyond)
                    .map_err(|refused| {
                        InsufficientBudget::new(purpose, bytes, refused.available + share.left)
                    })?;
            }
            share.left -= from_claim;
            share.extra += beyond;
        }
        self.root.hold(bytes);
        // What is reserved will be allocated: what the pages keep must leave room for it,
        // as for a reservation of the root itself. Outside the lock, because giving back
        // may wait for the drive, and the call's other reservations and releases must
        // not wait behind it. The ledger already holds the bytes, so what the pages keep
        // is measured against at least what is reserved.
        self.root.give_back_kept();
        Ok(())
    }

    /// Gives back `bytes`: to the root what was reserved beyond the claim, then to the
    /// claim.
    fn give(&self, bytes: u64) {
        {
            let mut share = self.lock();
            let mut to_root = bytes.min(share.extra);
            share.extra -= to_root;
            let to_claim = bytes - to_root;
            if share.settled {
                share.claimed -= to_claim;
                to_root += to_claim;
            } else {
                share.left += to_claim;
            }
            if to_root > 0 {
                self.root.unbook(INSIDE, MemoryKind::Anonymous, to_root);
            }
        }
        self.root.free(bytes);
    }

    /// What a budget inside the root can still take from it.
    fn available(&self) -> u64 {
        let left = self.lock().left;
        self.root.available().saturating_add(left)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // Every guard holds the budget, so none is left when it is dropped: what the root
        // has for it is the claim, unused. A reservation never released goes too.
        let share = self.lock();
        let reserved = if share.settled { 0 } else { share.reserve };
        self.root.unbook(
            INSIDE,
            MemoryKind::Anonymous,
            share.claimed + share.extra + reserved,
        );
        self.root
            .free(share.claimed - share.left + share.extra + share.reserve);
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        // A root dropped with reservations never released no longer holds them.
        if self.root.is_none() {
            let held = *self.held.get_mut();
            self.free(held);
        }
    }
}

impl MemoryAccountant for Budget {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        self.book(purpose, kind, bytes)?;
        if kind == MemoryKind::Anonymous && self.root.is_none() {
            self.hold(bytes);
            self.give_back_kept();
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        self.unbook(purpose, kind, bytes);
        match (&self.root, kind) {
            (Some(link), MemoryKind::FileBacked) => link.root.unbook(INSIDE, kind, bytes),
            (Some(link), MemoryKind::Anonymous) => link.give(bytes),
            (None, MemoryKind::FileBacked) => {}
            (None, MemoryKind::Anonymous) => self.free(bytes),
        }
    }

    fn available(&self) -> u64 {
        self.available_beside(self.used())
    }

    fn pages(&self) -> Pages {
        self.pages
    }

    fn raise_to(&self, bytes: u64) {
        Self::raise_to(self, bytes);
    }

    fn trim_claim(&self, claim: Claim) {
        if let Some(link) = &self.root {
            let ended = {
                let mut share = link.lock();
                if share.settled {
                    return;
                }
                // What the budget has reserved of its claim stays claimed.
                let over = share.claimed.saturating_sub(claim.ledger).min(share.left);
                share.left -= over;
                share.claimed -= over;
                let ended = share.lower_reserve(claim.reserve);
                // Under the lock, so that no other call takes it from the root in between.
                // The claim pays first what the budget reserved beyond it.
                let raised = ended.min(claim.ledger.saturating_sub(share.claimed));
                let paid = raised.min(share.extra);
                share.claimed += raised;
                share.extra -= paid;
                let kept = raised - paid;
                share.left += kept;
                link.root
                    .unbook(INSIDE, MemoryKind::Anonymous, over + ended - kept);
                ended
            };
            link.root.free(ended);
        }
    }
}

impl Budget {
    /// Enters `bytes` of `purpose` in the ledger, and in the root's for a budget inside
    /// one, without giving back what the root's pages keep: the caller does that, after
    /// it releases its locks.
    fn book(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        if kind == MemoryKind::FileBacked {
            let now = saturating_add(&self.file_backed, bytes);
            self.file_backed_peak.fetch_max(now, Ordering::Relaxed);
            if let Some(link) = &self.root {
                link.root.book(INSIDE, kind, bytes)?;
            }
        } else {
            let limit = self.limit();
            let previous = update(&self.used, |used| {
                used.checked_add(bytes).filter(|&total| total <= limit)
            })
            .map_err(|used| InsufficientBudget::new(purpose, bytes, self.available_beside(used)))?;
            if let Some(link) = &self.root
                && let Err(refused) = link.take(purpose, bytes)
            {
                let _ = update(&self.used, |used| used.checked_sub(bytes));
                return Err(refused);
            }
            if tracked(purpose) {
                super::untracked::held(bytes);
            }
            self.peak.fetch_max(previous + bytes, Ordering::Relaxed);
        }
        self.slot(purpose, kind).add(bytes);
        Ok(())
    }

    /// Takes `bytes` of `purpose` out of this budget's own ledger: the counterpart of
    /// [`book`](Self::book), which a release completes with the root and the room.
    fn unbook(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        if kind == MemoryKind::FileBacked {
            let _ = update(&self.file_backed, |current| {
                Some(current.saturating_sub(bytes))
            });
        } else {
            let released = update(&self.used, |used| used.checked_sub(bytes));
            assert!(
                released.is_ok(),
                "{bytes} bytes of {purpose} released, more than the budget has reserved"
            );
            if tracked(purpose) {
                super::untracked::given_back(bytes);
            }
        }
        self.slot(purpose, kind).sub(bytes);
    }

    /// In a root: holds `bytes` more, and tells the pages.
    fn hold(&self, bytes: u64) {
        self.held.fetch_add(bytes, Ordering::Relaxed);
        if let Some(kept) = self.pages.kept {
            kept.held(bytes);
        }
    }

    /// In a root: holds `bytes` fewer, and tells the pages. Nothing is given back: a
    /// release only makes room, and must not wait, since the memory it released may not
    /// be freed yet.
    fn free(&self, bytes: u64) {
        self.held.fetch_sub(bytes, Ordering::Relaxed);
        if let Some(kept) = self.pages.kept {
            kept.freed(bytes);
        }
    }

    /// Has the pages give back what they keep ([`Kept`](super::Kept)) beyond what the
    /// limit leaves beside what is held: in a root, the ledger, the reserve of its calls
    /// and what is kept together stay within the limit.
    fn give_back_kept(&self) {
        let over = self
            .held
            .load(Ordering::Relaxed)
            .saturating_add(self.pages.kept())
            .saturating_sub(self.limit());
        if over > 0 {
            self.pages.give_back(over);
        }
    }

    /// What can still be reserved when `used` bytes are: the limit's room, and in a
    /// budget inside a root, at most what the root has left.
    fn available_beside(&self, used: u64) -> u64 {
        let own = self.limit().saturating_sub(used);
        self.root
            .as_ref()
            .map_or(own, |link| own.min(link.available()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purposes_beyond_the_table_are_counted_together() {
        #[rustfmt::skip]
        let names: [&str; PURPOSE_SLOTS + 2] = [
            "p00", "p01", "p02", "p03", "p04", "p05", "p06", "p07", "p08", "p09",
            "p10", "p11", "p12", "p13", "p14", "p15", "p16", "p17", "p18", "p19",
            "p20", "p21", "p22", "p23", "p24", "p25", "p26", "p27", "p28", "p29",
            "p30", "p31", "p32", "p33", "p34", "p35", "p36", "p37", "p38", "p39",
            "p40", "p41", "p42", "p43", "p44", "p45", "p46", "p47", "p48", "p49",
            "p50", "p51", "p52", "p53", "p54", "p55", "p56", "p57", "p58", "p59",
            "p60", "p61", "p62", "p63", "p64", "p65",
        ];
        let budget = Budget::unlimited();
        for &name in &names {
            budget.try_reserve(name, MemoryKind::Anonymous, 1).unwrap();
        }
        let report = budget.report();
        assert_eq!(report.purposes.len(), PURPOSE_SLOTS + 1);
        let other = report
            .purposes
            .iter()
            .find(|p| p.purpose == OTHER_PURPOSES)
            .unwrap();
        assert_eq!((other.current, other.peak), (2, 2));
        assert_eq!(other.kind, MemoryKind::Anonymous);

        // A file-backed pair beyond the table has its own line, not the anonymous one.
        budget
            .try_reserve("mapped", MemoryKind::FileBacked, 1 << 40)
            .unwrap();
        let report = budget.report();
        let others: Vec<_> = report
            .purposes
            .iter()
            .filter(|p| p.purpose == OTHER_PURPOSES)
            .map(|p| (p.kind, p.current))
            .collect();
        assert_eq!(
            others,
            [
                (MemoryKind::Anonymous, 2),
                (MemoryKind::FileBacked, 1 << 40)
            ]
        );
        budget.release("mapped", MemoryKind::FileBacked, 1 << 40);
        assert_eq!(report.used, crate::widen(names.len()));
        for &name in &names {
            budget.release(name, MemoryKind::Anonymous, 1);
        }
        assert_eq!(budget.report().used, 0);
    }
}
