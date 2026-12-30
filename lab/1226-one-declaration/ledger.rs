// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: the ledger of the tests. A stage that is opened in it gets a memory for each
//! of its terms, each a part of the one it is opened in, down from the budget of the run. It knows
//! the plan in force from the side of the plan and not from the run, keeps what each term held at
//! the most in each pass, and says where that is not what the table of the plan says. It can also
//! leave each pass exactly the room that its rows add up to.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use everygraph_core::stage::{How, Row, Table};
use everygraph_core::{
    Budget, Claim, InsufficientBudget, Memory, MemoryAccountant, MemoryKind, Pages,
};

// count: the ledger of the tests
/// A memory of a term, or the first one, which is the budget.
pub(crate) struct Ledger {
    tree: Arc<Tree>,
    at: usize,
}

struct Tree {
    budget: Arc<Budget>,
    /// Whether a pass has the room of its rows and no more.
    exact: bool,
    state: Mutex<Vec<Node>>,
}

#[derive(Default)]
struct Node {
    /// The memory whose stage this is a term of.
    parent: Option<usize>,
    held: u64,
    /// The most since the pass began.
    peak: u64,
    /// The plan in force, and whether it was when the pass began.
    table: Option<Arc<Table>>,
    whole: bool,
    /// What says the room of the passes to come, and of the one that is open: the plan that is made
    /// of what they find.
    rooms: Rooms,
    room: Option<Arc<Table>>,
    /// The stage that is open here: its pass, its terms, what was held when it was opened and what
    /// is reserved here since, beside the terms.
    pass: Option<usize>,
    terms: Vec<usize>,
    before: u64,
    beside: i128,
    beside_peak: i128,
    seen: Vec<Seen>,
    /// What is held, by purpose, and what was at the peak: for messages.
    of: BTreeMap<&'static str, u64>,
    at_peak: BTreeMap<&'static str, u64>,
}

/// Of each pass of a run, the plan that is made of what it found.
pub(crate) type Rooms = VecDeque<(usize, Arc<Table>)>;

/// [`Rooms`] of a run that `seen` tells: that of a pass is the first that is made after it began.
pub(crate) fn rooms(seen: &[Seen]) -> Rooms {
    let of = |at: usize| {
        let made = seen[at..].iter().find(|seen| !seen.whole);
        let of = made.unwrap_or(&seen[at]);
        (seen[at].pass, Arc::clone(&of.table))
    };
    (0..seen.len()).map(of).collect()
}

/// A pass that has ended.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub(crate) table: Arc<Table>,
    /// Whether that was the plan in force from its begin.
    pub(crate) whole: bool,
    pub(crate) pass: usize,
    /// What each term held at the most, and at its end.
    pub(crate) peaks: Vec<u64>,
    pub(crate) left: Vec<u64>,
    /// What was held beside the terms.
    pub(crate) beside: i128,
    /// Whether no pass of the stage followed.
    pub(crate) last: bool,
    /// What each term held at its peak, by purpose.
    pub(crate) of: Vec<BTreeMap<&'static str, u64>>,
}

/// How what is held is not what the table says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fault {
    /// More than the most of its rows, or in a pass in which it has none.
    Over,
    /// Less than the bytes that are held exactly.
    Under,
    /// Still held when the stage has ended.
    Kept,
    /// Held beside every term.
    Beside,
}

impl Seen {
    /// The faults against `table`: the term, how, what it held and what it says.
    pub(crate) fn faults(&self, table: &Table) -> Vec<(&'static str, Fault, u64, u64)> {
        let mut faults = Vec::new();
        for (term, &name) in table.terms.iter().enumerate() {
            let sum = |which: &dyn Fn(&Row) -> bool, bytes: fn(&Row) -> u64| {
                let rows = table.rows.iter();
                let rows = rows.filter(|row| row.term == term && which(row));
                rows.map(bytes).fold(0, u64::saturating_add)
            };
            let lives = |row: &Row| row.lives(self.pass);
            let most = sum(&lives, |row| row.bytes.most);
            let (peak, left) = (self.peaks[term], self.left[term]);
            if peak > most {
                faults.push((name, Fault::Over, peak, most));
            }
            let not_exact = |row: &Row| lives(row) && row.bytes.how != How::Exactly;
            let least = sum(&lives, |row| row.bytes.least);
            if self.whole && sum(&not_exact, |_| 1) == 0 && peak < least {
                faults.push((name, Fault::Under, peak, least));
            }
            let stays = sum(&|row| row.last.is_none(), |row| row.bytes.most);
            if self.last && left > stays {
                faults.push((name, Fault::Kept, left, stays));
            }
        }
        if self.beside > 0 {
            let beside = u64::try_from(self.beside).unwrap_or(u64::MAX);
            faults.push(("(no term)", Fault::Beside, beside, 0));
        }
        faults
    }

    /// The term that held something in the pass, each with it.
    pub(crate) fn met(&self) -> impl Iterator<Item = (usize, usize)> {
        let held = self.peaks.iter().enumerate().filter(|&(_, &peak)| peak > 0);
        held.map(|(term, _)| (term, self.pass))
    }
}

impl Ledger {
    /// The first memory of a run in `budget`; with `rooms`, each pass has the room of its rows and no
    /// more, in the plan that they say or else in the one in force.
    pub(crate) fn new(budget: Arc<Budget>, rooms: Option<Rooms>) -> Self {
        let tree = Tree {
            budget,
            exact: rooms.is_some(),
            state: Mutex::new(vec![Node {
                rooms: rooms.unwrap_or_default(),
                ..Node::default()
            }]),
        };
        let tree = Arc::new(tree);
        Self { tree, at: 0 }
    }

    fn state(&self) -> MutexGuard<'_, Vec<Node>> {
        let state = self.tree.state.lock();
        state.unwrap_or_else(PoisonError::into_inner)
    }

    /// From here on `table` is the plan in force of the stage that is open here, or will be.
    pub(crate) fn declare(&self, table: Table) {
        let node = &mut self.state()[self.at];
        node.table = Some(Arc::new(table));
        node.whole = false;
    }

    /// Whether a pass has the room of its rows and no more.
    pub(crate) fn exact(&self) -> bool {
        self.tree.exact
    }

    /// The rows of the pass that is open, as its room was made of them.
    pub(crate) fn room_of(&self) -> Vec<(&'static str, u64)> {
        let state = self.state();
        let node = &state[self.at];
        let table = node.room.as_ref().or(node.table.as_ref());
        let of = table.zip(node.pass).map(|(table, pass)| {
            let rows = table.rows.iter().filter(|row| row.lives(pass));
            rows.map(|row| (table.terms[row.term], row.bytes.least))
                .collect()
        });
        of.unwrap_or_default()
    }

    /// The passes that ended, of the stages that were opened here.
    pub(crate) fn seen(&self) -> Vec<Seen> {
        let mut state = self.state();
        end(&mut state, self.at, true);
        std::mem::take(&mut state[self.at].seen)
    }

    /// The memories whose parts a reservation here is: this one, and those it is a term of.
    fn chain(state: &[Node], at: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(at), |&at| state[at].parent)
    }

    /// What the passes that are open leave this memory: those of the stages that it is a term of,
    /// and, with `own`, that of its own.
    fn room(&self, state: &[Node], own: bool) -> u64 {
        let around = Self::chain(state, self.at).skip(usize::from(!own));
        let room = around.filter_map(|at| {
            let node = &state[at];
            let (table, pass) = (node.room.as_ref().or(node.table.as_ref())?, node.pass?);
            let rows = table.rows.iter().filter(|row| row.lives(pass));
            let rows = rows.filter(|row| row.bytes.how != How::Unreserved);
            let rows = rows.map(|row| row.bytes.least);
            Some((node.before + rows.sum::<u64>()).saturating_sub(node.held))
        });
        room.min().filter(|_| self.tree.exact).unwrap_or(u64::MAX)
    }
}

/// The pass of the stage that is open in the memory `at` has ended, and with `last` the stage.
fn end(state: &mut [Node], at: usize, last: bool) {
    let terms = state[at].terms.clone();
    let of = |bytes: fn(&Node) -> u64| terms.iter().map(|&term| bytes(&state[term])).collect();
    let (peaks, left) = (of(|node| node.peak), of(|node| node.held));
    let of_peaks = terms.iter().map(|&t| state[t].at_peak.clone()).collect();
    let node = &mut state[at];
    if let (Some(table), Some(pass)) = (&node.table, node.pass) {
        node.seen.push(Seen {
            table: Arc::clone(table),
            whole: node.whole,
            pass,
            peaks,
            left,
            beside: node.beside_peak,
            last,
            of: of_peaks,
        });
    }
    node.pass = node.pass.filter(|_| !last);
    node.beside_peak = node.beside;
    for term in terms {
        state[term].peak = state[term].held;
        state[term].at_peak = state[term].of.clone();
    }
}

impl MemoryAccountant for Ledger {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let mut state = self.state();
        if kind != MemoryKind::Anonymous {
            return self.tree.budget.try_reserve(purpose, kind, bytes);
        }
        let room = self.room(&state, true);
        if bytes > room {
            return Err(InsufficientBudget::new(purpose, bytes, room));
        }
        self.tree.budget.try_reserve(purpose, kind, bytes)?;
        let node = &mut state[self.at];
        node.beside += i128::from(bytes);
        node.beside_peak = node.beside_peak.max(node.beside);
        for at in Self::chain(&state, self.at).collect::<Vec<_>>() {
            let node = &mut state[at];
            node.held += bytes;
            *node.of.entry(purpose).or_default() += bytes;
            if node.held > node.peak {
                node.peak = node.held;
                node.at_peak = node.of.clone();
            }
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        let mut state = self.state();
        self.tree.budget.release(purpose, kind, bytes);
        if kind == MemoryKind::Anonymous {
            state[self.at].beside -= i128::from(bytes);
            for at in Self::chain(&state, self.at).collect::<Vec<_>>() {
                state[at].held -= bytes;
                *state[at].of.entry(purpose).or_default() -= bytes;
            }
        }
    }

    /// Of a term, what its pass leaves it. Of the stage, what the run has: it decides of later passes
    /// by it.
    fn available(&self) -> u64 {
        let room = self.room(&self.state(), false);
        room.min(self.tree.budget.available())
    }

    fn pages(&self) -> Pages {
        self.tree.budget.pages()
    }

    fn trim_claim(&self, claim: Claim) {
        self.tree.budget.trim_claim(claim);
    }

    fn raise_to(&self, bytes: u64) {
        MemoryAccountant::raise_to(&*self.tree.budget, bytes);
    }

    fn open(&self, terms: &'static [&'static str]) -> Vec<Memory> {
        let mut state = self.state();
        end(&mut state, self.at, true);
        let first = state.len();
        for _ in terms {
            state.push(Node {
                parent: Some(self.at),
                ..Node::default()
            });
        }
        let node = &mut state[self.at];
        node.terms = (first..first + terms.len()).collect();
        node.before = node.held;
        node.table.take_if(|_| terms.is_empty());
        node.room = None;
        (node.beside, node.beside_peak) = (0, 0);
        let of = |at| {
            let tree = Arc::clone(&self.tree);
            Memory::from(Arc::new(Self { tree, at }))
        };
        node.terms.iter().map(|&at| of(at)).collect()
    }

    fn enter(&self, pass: usize) {
        let mut state = self.state();
        if state[self.at].pass.is_some() {
            end(&mut state, self.at, false);
        }
        let node = &mut state[self.at];
        node.pass = Some(pass);
        node.whole = true;
        let of = node.rooms.iter().position(|&(of, _)| of == pass);
        let of = of.map(|at| node.rooms.drain(..=at).next_back());
        node.room = of.flatten().map(|(_, table)| table).or(node.room.take());
    }
}
// end

/// The passes of each row of `table` in which nothing in `met` was held.
pub(crate) fn never(table: &Table, met: &BTreeSet<(usize, usize)>) -> Vec<String> {
    let rows = table.rows.iter();
    let rows = rows.filter(|row| row.bytes.how != How::Unreserved);
    rows.flat_map(|row| {
        let passes = (0..table.passes.len()).filter(move |&pass| row.lives(pass));
        let never = passes.filter(move |&pass| !met.contains(&(row.term, pass)));
        never.map(move |pass| format!("{} in {}", table.terms[row.term], table.passes[pass]))
    })
    .collect()
}
