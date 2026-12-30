// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a stage holds, said once (ADR 0047). A stage goes through passes and is a table of terms.
//! A row of the table says what a term holds in some of the passes; the plan is the most that the
//! rows take in one pass. The run opens the stage and gets a [`Memory`] for each term, and nothing
//! else to reserve from. In a build that ships each is the memory of the whole budget; a ledger of
//! the tests gives each its own and compares it with the table.

use std::marker::PhantomData;
use std::ops::{Bound, RangeBounds};

use super::Memory;

// count: shared by every stage
/// How the bytes of a row stand to what is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// All of them are held, and no more.
    Exactly,
    /// No more is held.
    AtMost,
    /// They are enough, and more is held while there is room.
    Elastic,
    /// Heap that no reservation counts.
    Unreserved,
}

/// What a term holds: what the plan counts for it, and the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "said above")]
pub struct Bytes {
    pub how: How,
    pub least: u64,
    pub most: u64,
}

impl Bytes {
    const fn new(how: How, least: u64, most: u64) -> Self {
        Self { how, least, most }
    }

    /// The same, of which `most` bytes are of use.
    #[must_use]
    pub const fn up_to(self, most: u64) -> Self {
        Self { most, ..self }
    }
}

/// `bytes`, all of them held.
#[must_use]
pub const fn exactly(bytes: u64) -> Bytes {
    Bytes::new(How::Exactly, bytes, bytes)
}

/// No more than `bytes`.
#[must_use]
pub const fn at_most(bytes: u64) -> Bytes {
    Bytes::new(How::AtMost, bytes, bytes)
}

/// `least` bytes, and more while there is room.
#[must_use]
pub const fn elastic(least: u64) -> Bytes {
    Bytes::new(How::Elastic, least, u64::MAX)
}

/// `bytes` of heap that no reservation counts.
#[must_use]
pub const fn unreserved(bytes: u64) -> Bytes {
    Bytes::new(How::Unreserved, bytes, 0)
}

/// What the term `term` holds from the pass `first` to the pass `last`; with none, it stays when
/// the stage ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "said above")]
pub struct Row {
    pub term: usize,
    pub first: usize,
    pub last: Option<usize>,
    pub bytes: Bytes,
}

impl Row {
    /// That of `term` in `passes`.
    #[must_use]
    pub fn new<P: Copy + Into<usize>>(
        term: usize,
        passes: impl RangeBounds<P>,
        bytes: Bytes,
    ) -> Self {
        let of = |bound: Bound<&P>| match bound {
            Bound::Included(&pass) | Bound::Excluded(&pass) => Some(pass.into()),
            Bound::Unbounded => None,
        };
        let first = of(passes.start_bound()).unwrap_or(0);
        Self {
            term,
            first,
            last: of(passes.end_bound()),
            bytes,
        }
    }

    /// Whether the term holds it in `pass`.
    #[must_use]
    pub fn lives(&self, pass: usize) -> bool {
        self.first <= pass && self.last.is_none_or(|last| pass <= last)
    }
}

/// A stage in one plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    /// The passes, in their order.
    pub passes: &'static [&'static str],
    /// The terms, by the names that messages have for them.
    pub terms: &'static [&'static str],
    /// What they hold.
    pub rows: Vec<Row>,
}

impl Table {
    /// What the plan counts in `pass`.
    #[must_use]
    pub fn held(&self, pass: usize) -> u64 {
        let rows = self.rows.iter().filter(|row| row.lives(pass));
        rows.fold(0, |sum, row| sum.saturating_add(row.bytes.least))
    }

    /// The same, in a plan whose facts are bounds and not counts: nothing is held exactly.
    #[must_use]
    pub fn of_bounds(mut self) -> Self {
        for row in &mut self.rows {
            if row.bytes.how == How::Exactly {
                row.bytes.how = How::AtMost;
            }
        }
        self
    }

    /// The least memory that every pass fits in.
    #[must_use]
    pub fn least(&self) -> u64 {
        let held = (0..self.passes.len()).map(|pass| self.held(pass));
        held.max().unwrap_or(0)
    }
}

/// The terms of a stage: [`stage`](crate::stage) makes them.
pub trait Terms: Copy + Into<usize> {
    /// Its passes.
    type Pass: Copy + Into<usize>;
    /// The names of the terms.
    const NAMES: &'static [&'static str];
}

/// A stage that runs, with the terms `T`.
#[derive(Clone, Debug)]
pub struct Stage<T, M = Memory> {
    all: M,
    /// Of each term, in a ledger of the tests.
    apart: Vec<M>,
    of: PhantomData<T>,
}

impl<T: Terms, M: Handle> Stage<T, M> {
    /// Opens the stage in the memory `all`: from here on it is held through its terms alone.
    pub fn open(all: M) -> Self {
        let apart = all.accountant().open(T::NAMES);
        Self {
            all,
            apart: apart.into_iter().map(M::of).collect(),
            of: PhantomData,
        }
    }

    /// The memory of `term`.
    pub fn at(&self, term: T) -> &M {
        self.apart.get(term.into()).unwrap_or(&self.all)
    }

    /// The stage goes on to `pass`: what no row has there is given back.
    pub fn enter(&self, pass: T::Pass) {
        self.all.accountant().enter(pass.into());
    }

    /// What is left for all of them.
    pub fn available(&self) -> u64 {
        self.all.accountant().available()
    }
}

/// Makes the enum of the passes of a stage, that of its terms, and the function that gives its
/// [`Table`]: a line for each term, with its name and its rows.
#[macro_export]
macro_rules! stage {
    ($(#[$of:meta])* $vis:vis enum $pass:ident { $($p:ident = $p_name:expr),* $(,)? }
     $(#[$doc:meta])* enum $held:ident($($arg:tt: $ty:ty),*) {
         $($one:ident = $name:expr, $($passes:expr => $bytes:expr),+;)*
     }) => {
        $(#[$of])*
        #[derive(Clone, Copy, Debug)]
        $vis enum $pass { $($p),* }

        impl From<$pass> for usize {
            fn from(pass: $pass) -> Self { pass as Self }
        }

        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        $vis enum $held { $($one),* }

        impl From<$held> for usize {
            fn from(term: $held) -> Self { term as Self }
        }

        impl $crate::stage::Terms for $held {
            type Pass = $pass;
            const NAMES: &'static [&'static str] = &[$($name),*];
        }

        impl $held {
            $vis fn table($($arg: $ty),*) -> $crate::stage::Table {
                $crate::stage::Table {
                    passes: &[$($p_name),*],
                    terms: <Self as $crate::stage::Terms>::NAMES,
                    rows: vec![$($(
                        $crate::stage::Row::new(Self::$one.into(), $passes, $bytes)
                    ),+),*],
                }
            }
        }
    };
}
// end

/// PROTOTYPE: what a stage is opened in. `everygraph_ingest::ids` has the accountant by reference;
/// once it takes a [`Memory`], this is no more.
pub trait Handle: Clone {
    /// The accountant behind it.
    fn accountant(&self) -> &dyn super::MemoryAccountant;
    /// Of a term's `memory`.
    fn of(memory: Memory) -> Self;
}

impl Handle for Memory {
    fn accountant(&self) -> &dyn super::MemoryAccountant {
        Self::accountant(self)
    }

    fn of(memory: Memory) -> Self {
        memory
    }
}

impl Handle for &dyn super::MemoryAccountant {
    fn accountant(&self) -> &dyn super::MemoryAccountant {
        *self
    }

    /// Only a ledger of the tests comes here.
    fn of(memory: Memory) -> Self {
        Box::leak(Box::new(memory)).accountant()
    }
}

impl<T: Terms> Stage<T> {
    /// PROTOTYPE: a stage that has no table yet, held in `all`. It ends the one before it.
    pub fn undeclared(all: Memory) -> Self {
        let _ = all.accountant().open(&[]);
        Self {
            all,
            apart: Vec::new(),
            of: PhantomData,
        }
    }

    /// PROTOTYPE: the memory of `term` for as long as `all` lives, for code that has the accountant
    /// by reference.
    pub fn lend<'a>(&self, all: &'a Memory, term: T) -> &'a dyn super::MemoryAccountant {
        if self.apart.is_empty() {
            all.accountant()
        } else {
            Box::leak(Box::new(self.at(term).clone())).accountant()
        }
    }
}

/// PROTOTYPE: the fault that a test puts in the run, 0 for none.
pub static FAULT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// PROTOTYPE: whether the run has the fault `of`.
pub fn fault(of: u8) -> bool {
    static ALWAYS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let always = ALWAYS.get_or_init(|| {
        let named = std::env::var("LAB_ALWAYS").unwrap_or_default();
        named.split(',').filter_map(|n| n.parse().ok()).collect()
    });
    FAULT.load(std::sync::atomic::Ordering::Relaxed) == of || always.contains(&of)
}

/// PROTOTYPE: how many plans of a build were compared with those of `dev`, and in how many a stage
/// holds less than there, by the pages of its arrays.
pub static COMPARED: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];
