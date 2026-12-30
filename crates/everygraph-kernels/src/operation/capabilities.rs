// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What an operation is and can do.

/// What an operation computes, by which help and the reference documentation group it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    /// How central each node is.
    Centrality,
    /// Groups of nodes denser inside than between.
    Community,
    /// Distances and paths.
    Paths,
    /// The structure of the graph: degrees, components, cores.
    Structure,
    /// What the lists of the nodes given say.
    Nodes,
}

/// How far an operation has passed the quality gates of `CONTRIBUTING.md`, "A kernel or
/// a format is done only with".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stability {
    /// Not all of them yet.
    Experimental,
    /// All of them. Its memory has a bound: every holder of its state has a `most`.
    Stable,
}

/// How an operation reads its lists (ADR 0011, ux-contract § 3.2), the fastest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Regime {
    /// The state and the compressed edges fit the budget.
    InMemory,
    /// The state fits; the edges are read from the map as needed.
    Mapped,
    /// The state fits; the edges are read in passes, in windows in the budget.
    Streamed,
}

/// Every regime.
pub const REGIMES: &[Regime] = &[Regime::InMemory, Regime::Mapped, Regime::Streamed];

/// The regimes of a query, which never reads whole passes.
pub(super) const IN_PLACE: &[Regime] = &[Regime::InMemory, Regime::Mapped];

/// The flag parameter by which a call gives up the same bits for speed: a call that sets
/// it to false is not deterministic ([`Call::deterministic`]).
///
/// [`Call::deterministic`]: super::Call::deterministic
pub const DETERMINISTIC: &str = "deterministic";

/// What an operation can do, whatever its parameters.
#[derive(Clone, Copy, Debug)]
pub struct Capabilities {
    /// The same bits at any thread count, chunking and source (ADR 0014), for every
    /// call that does not set its flag [`DETERMINISTIC`] to false.
    pub deterministic: bool,
    /// The regimes it runs in.
    pub regimes: &'static [Regime],
    /// Its tier.
    pub stability: Stability,
}

impl Capabilities {
    /// Deterministic, in every regime, and stable.
    pub const STABLE: Self = Self {
        deterministic: true,
        regimes: REGIMES,
        stability: Stability::Stable,
    };

    /// Deterministic, in every regime, and experimental: where an operation lands.
    pub(crate) const EXPERIMENTAL: Self = Self {
        stability: Stability::Experimental,
        ..Self::STABLE
    };
}
