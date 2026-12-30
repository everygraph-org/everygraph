// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an operation reads.

use super::{Derived, Literal, Weight};

/// A representation of a graph that a call reads besides its out-lists. The engine
/// provides it from the file, from what the session keeps, or by building it.
///
/// It is a key: two [`Representation::Own`] are equal when their declarations have one
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Representation {
    /// A raw copy of the out-lists, decoded into the budget (ADR 0004).
    Raw,
    /// The in-lists of a directed graph.
    InLists,
    /// The undirected projection of a directed graph, in place of both lists: the
    /// kernel reads it as the lists of an undirected graph.
    Projection,
    /// Each node's degree in the undirected projection of a directed graph, counted from
    /// both lists without merging them. The engine adds it to the result as the column
    /// [`Representation::DEGREE`].
    Degrees,
    /// The number of edges of the pair of each entry, when it is not 1 for every entry:
    /// [`KernelInput::weights`]. In the projection a pair counts the edges of both
    /// directions.
    ///
    /// [`KernelInput::weights`]: super::KernelInput::weights
    Events,
    /// The sum over the pair of each entry of the column that the call names
    /// ([`Args::column`]), when it is not 1 for every entry: [`KernelInput::weights`]. In
    /// the projection a pair sums both directions.
    ///
    /// [`Args::column`]: super::Args::column
    /// [`KernelInput::weights`]: super::KernelInput::weights
    Property,
    /// The same sums, for a kernel that reads them from the file as its scan goes on and
    /// holds a few at a time: [`KernelInput::values`]. Given also when each is 1.
    ///
    /// [`KernelInput::values`]: super::KernelInput::values
    Values,
    /// The number of edges of the pair of each entry, when it is not 1 for every entry, for
    /// a kernel that reads them in the same way: [`KernelInput::edges`].
    ///
    /// [`KernelInput::edges`]: super::KernelInput::edges
    EdgeCounts,
    /// One that an entry declares ([`Needs::own`]), which only its kernels understand:
    /// [`KernelInput::own`].
    ///
    /// [`KernelInput::own`]: super::KernelInput::own
    Own(&'static Derived),
}

impl Representation {
    /// Every representation that the engine declares.
    pub const ALL: [Self; 8] = [
        Self::Raw,
        Self::InLists,
        Self::Projection,
        Self::Degrees,
        Self::Events,
        Self::Property,
        Self::Values,
        Self::EdgeCounts,
    ];

    /// The column of [`Representation::Degrees`] (`docs/spec/graph-semantics.md` § 6:
    /// `degree` of a directed graph).
    pub const DEGREE: &'static str = "degree";

    /// Its place in [`Representation::ALL`]; `None` for one that an entry declares.
    const fn place(self) -> Option<usize> {
        match self {
            Self::Raw => Some(0),
            Self::InLists => Some(1),
            Self::Projection => Some(2),
            Self::Degrees => Some(3),
            Self::Events => Some(4),
            Self::Property => Some(5),
            Self::Values => Some(6),
            Self::EdgeCounts => Some(7),
            Self::Own(_) => None,
        }
    }
}

/// How a call uses a representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usage {
    /// It never reads it.
    Never,
    /// It reads it when the file or the session has it, and gives the same result
    /// without.
    Helps,
    /// It reads it when the file has it, and gives more with it.
    Reads,
    /// It reads it; the engine provides it.
    Needs,
}

/// Why a call cannot run on a graph, and the way forward its entry declares: the same
/// call with `instead` set, which runs (`docs/ux-contract.md` T-5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unsupported {
    /// Why, as a clause.
    pub reason: &'static str,
    /// The parameters, or the flag, to set instead, by name.
    pub instead: &'static [(&'static str, Literal)],
    /// What the call with them gives.
    pub gives: &'static str,
}

/// What a call reads of a graph besides its out-lists: how its kernel uses each
/// [`Representation`], and those that its entry declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needs {
    /// By [`Representation::place`].
    uses: [Usage; Representation::ALL.len()],
    own: &'static [&'static Derived],
    loopless: bool,
    of_nodes: bool,
    pairs: bool,
}

impl Needs {
    /// The out-lists alone.
    pub const OUT: Self = Self {
        uses: [Usage::Never; Representation::ALL.len()],
        own: &[],
        loopless: false,
        of_nodes: false,
        pairs: false,
    };

    /// The same, using `rep` as `how` says.
    ///
    /// # Panics
    ///
    /// When `rep` is one that an entry declares, which [`own`](Self::own) names.
    #[must_use]
    pub const fn with(self, rep: Representation, how: Usage) -> Self {
        let mut uses = self.uses;
        match rep.place() {
            Some(i) => uses[i] = how,
            None => panic!("a representation that an entry declares is named by `own`"),
        }
        Self { uses, ..self }
    }

    /// The same, with `own`, the representations that its entry declares and its kernel
    /// needs ([`Usage::Needs`]).
    #[must_use]
    pub const fn own(self, own: &'static [&'static Derived]) -> Self {
        Self { own, ..self }
    }

    /// The same, for a kernel that is faster on a graph known to have no loop: the engine
    /// reads the file's record of them, and says it ([`KernelInput::loopless`]).
    ///
    /// [`KernelInput::loopless`]: super::KernelInput::loopless
    #[must_use]
    pub const fn loopless(self) -> Self {
        Self {
            loopless: true,
            ..self
        }
    }

    /// Whether its kernel asks if the graph has no loop.
    #[must_use]
    pub const fn asks_loopless(&self) -> bool {
        self.loopless
    }

    /// The same, of a query that reads the lists of the nodes given and no others.
    #[must_use]
    pub const fn of_nodes(self) -> Self {
        Self {
            of_nodes: true,
            ..self
        }
    }

    /// Whether it reads the lists of the nodes given and no others.
    #[must_use]
    pub const fn reads_given(&self) -> bool {
        self.of_nodes
    }

    /// The same, of a query whose rows say all that the graph has of a pair: its number of
    /// edges, the sum of the weight, the first and the last time ([`PairValues`]).
    ///
    /// [`PairValues`]: super::PairValues
    #[must_use]
    pub const fn pairs(self) -> Self {
        Self {
            pairs: true,
            ..self.with(Representation::EdgeCounts, Usage::Reads)
        }
    }

    /// Whether it reads the weight and the times of a pair.
    #[must_use]
    pub const fn reads_pairs(&self) -> bool {
        self.pairs
    }

    /// The representations that its entry declares and its kernel needs.
    #[must_use]
    pub const fn declared(&self) -> &'static [&'static Derived] {
        self.own
    }

    /// How its kernel uses `rep`.
    #[must_use]
    pub fn get(&self, rep: Representation) -> Usage {
        match (rep, rep.place()) {
            (Representation::Own(d), _) if self.own.contains(&d) => Usage::Needs,
            (_, Some(i)) => self.uses[i],
            _ => Usage::Never,
        }
    }

    /// Whether its kernel reads `rep` at all.
    #[must_use]
    pub fn uses(&self, rep: Representation) -> bool {
        self.get(rep) != Usage::Never
    }

    /// Whether it reads `rep` at all: its kernel, or the build of a representation that
    /// its entry declares.
    #[must_use]
    pub fn reads(&self, rep: Representation) -> bool {
        self.uses(rep) || self.own.iter().any(|d| d.needs.reads(rep))
    }

    /// Whether it reads the number of edges of a pair, held or as its scan goes on.
    #[must_use]
    pub fn counts_edges(&self) -> bool {
        self.reads(Representation::Events) || self.reads(Representation::EdgeCounts)
    }

    /// Whether a run on a directed graph reads its in-lists, or the projection made with
    /// them, when the graph has them.
    #[must_use]
    pub fn reads_in(&self) -> bool {
        self.reads(Representation::Projection)
            || matches!(
                self.get(Representation::InLists),
                Usage::Reads | Usage::Needs
            )
            || self.own.iter().any(|d| d.needs.reads_in())
    }

    /// Whether a run on a directed graph cannot do without its in-lists.
    #[must_use]
    pub fn requires_in(&self) -> bool {
        self.reads(Representation::Projection)
            || self.get(Representation::InLists) == Usage::Needs
            || self.own.iter().any(|d| d.needs.requires_in())
    }
}

impl Weight<'_> {
    /// `needs`, and what the engine reads to give the weights: a pair of the projection
    /// weighs what its entries in the out- and in the in-lists weigh together.
    #[must_use]
    pub fn needs(self, needs: Needs) -> Needs {
        let read = match self {
            Self::Pairs => return needs,
            Self::Edges => needs.with(Representation::Events, Usage::Needs),
            Self::Column(_) => needs.with(Representation::Property, Usage::Needs),
        };
        if needs.uses(Representation::Projection) {
            read.with(Representation::InLists, Usage::Needs)
        } else {
            read
        }
    }
}
