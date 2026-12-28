// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `proptest` strategies over [`GraphSpec`]s, for property-based tests in any crate, and
//! the configuration of every property test ([`config`]).
//!
//! A strategy produces a spec (family parameters, decorations, seed), not raw edges, so a
//! failing case shrinks towards a smaller family and fewer decorations, and the reported
//! value is a spec that [`crate::generators::generate`] reproduces exactly.
//!
//! ```
//! use everygraph_oracle::strategies::arb_graph;
//! use proptest::test_runner::{Config, TestRunner};
//!
//! let mut runner = TestRunner::new(Config::with_cases(16));
//! runner
//!     .run(&arb_graph(40), |g| {
//!         assert!(g.validate().is_ok());
//!         Ok(())
//!     })
//!     .expect("every generated graph is valid");
//! ```

use std::any::Any;
use std::fmt::Debug;

use proptest::prelude::*;
use proptest::test_runner::{FailurePersistence, FileFailurePersistence, PersistedSeed};

use crate::generators::{Decorations, Family, GraphSpec, Weights, generate};
use crate::graph::{Duplicates, Graph, SelfLoops, Semantics};

/// A family with at most about `max_n` nodes.
pub fn arb_family(max_n: u32) -> impl Strategy<Value = Family> {
    let max_n = max_n.max(2);
    let leaf = prop_oneof![
        Just(Family::Empty),
        (0..=max_n.min(4)).prop_map(|n| Family::Isolates { n }),
        Just(Family::SingleEdge),
        (1..=max_n).prop_map(|n| Family::Path { n }),
        (3..=max_n.max(3)).prop_map(|n| Family::Cycle { n }),
        (1..=max_n).prop_map(|n| Family::Star { n }),
        (1..=max_n.min(16)).prop_map(|n| Family::Clique { n }),
        (1..=8u32, 1..=8u32).prop_map(|(rows, cols)| Family::Grid { rows, cols }),
        (1..=max_n).prop_map(|n| Family::Tree { n }),
        (2..=max_n, 0..=3 * max_n).prop_map(|(n, m)| Family::Gnm { n, m }),
        (2..=max_n.min(30), 0..=1000u32).prop_map(|(n, permille)| Family::Gnp { n, permille }),
        (2..=max_n, 1..=4 * max_n, 15..=30u32).prop_map(|(n, m, exponent_tenths)| {
            Family::PowerLaw {
                n,
                m,
                exponent_tenths,
            }
        }),
        (2..=4u32, 2..=8u32, 200..=900u32, 0..=100u32).prop_map(
            |(blocks, size, p_in_permille, p_out_permille)| {
                Family::Planted {
                    blocks,
                    size,
                    p_in_permille,
                    p_out_permille,
                }
            }
        ),
        (prop_oneof![Just(4u32), Just(8), Just(16)], -1..=1i32)
            .prop_map(|(chunk, delta)| Family::HubNearChunk { chunk, delta }),
        (1..=8u32, 1..=4u32).prop_map(|(degree, copies)| Family::BlockAligned { degree, copies }),
    ];
    leaf.prop_recursive(1, 4, 4, |inner| {
        prop::collection::vec(inner, 1..4).prop_map(|parts| Family::Union { parts })
    })
}

/// Decorations, all of them small.
pub fn arb_decorations(directed: bool) -> impl Strategy<Value = Decorations> {
    (
        0..=if directed { 800u32 } else { 0 },
        0..=4u32,
        0..=4u32,
        0..=8u32,
        prop_oneof![
            Just(Weights::None),
            Just(Weights::Dyadic),
            Just(Weights::Real),
            Just(Weights::DyadicWithZeros { permille: 300 })
        ],
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(
                reciprocal_permille,
                isolates,
                self_loops,
                parallel,
                weights,
                timestamps,
                shuffle_ids,
                shuffle_rows,
            )| {
                Decorations {
                    reciprocal_permille,
                    isolates,
                    self_loops,
                    parallel,
                    weights,
                    timestamps,
                    shuffle_ids,
                    shuffle_rows,
                }
            },
        )
}

/// A spec, directed or not, with self-loops dropped or (15%) kept, and each `duplicates`
/// mode.
pub fn arb_spec(max_n: u32) -> impl Strategy<Value = GraphSpec> {
    let modes = prop::sample::select(vec![
        Duplicates::Events,
        Duplicates::Collapse,
        Duplicates::Sum,
    ]);
    (
        any::<bool>(),
        any::<u64>(),
        prop::bool::weighted(0.15),
        modes,
    )
        .prop_flat_map(move |(directed, seed, keep, duplicates)| {
            (arb_family(max_n), arb_decorations(directed)).prop_map(move |(family, decorations)| {
                GraphSpec {
                    name: format!("prop-s{seed}"),
                    family,
                    directed,
                    decorations,
                    semantics: Semantics {
                        self_loops: if keep {
                            SelfLoops::Keep
                        } else {
                            SelfLoops::Drop
                        },
                        duplicates,
                    },
                    seed,
                }
            })
        })
}

/// A generated graph.
pub fn arb_graph(max_n: u32) -> impl Strategy<Value = Graph> {
    arb_spec(max_n).prop_map(|s| generate(&s))
}

/// An undirected generated graph.
pub fn arb_undirected_graph(max_n: u32) -> impl Strategy<Value = Graph> {
    arb_spec(max_n).prop_map(|mut s| {
        s.directed = false;
        s.decorations.reciprocal_permille = 0;
        generate(&s)
    })
}

/// The configuration of a property test of `cases` cases. A failing case is saved beside
/// the test's source file, in `<file>.proptest-regressions`, and replayed first from
/// there; its seed is printed, also under Miri, which reads and writes no file, and
/// where the file cannot be written.
#[must_use]
pub fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: Some(Box::new(Saved { replay: true })),
        ..ProptestConfig::default()
    }
}

/// [`config`] that saves a failing case and replays none: for the runs of one property that
/// go beside the one that replays.
#[must_use]
pub fn config_without_replay(cases: u32) -> ProptestConfig {
    ProptestConfig {
        failure_persistence: Some(Box::new(Saved { replay: false })),
        ..config(cases)
    }
}

/// [`config`] with `native` cases, or `miri` cases under Miri, which interprets every
/// instruction. For the test crates that may not write `cfg(miri)` themselves
/// (`everygraph-core`: `tools/check_core_portability.py`).
#[must_use]
pub fn config_with_miri(native: u32, miri: u32) -> ProptestConfig {
    config(if cfg!(miri) { miri } else { native })
}

/// Where the failing cases are kept: beside the source file, which works for an
/// integration test in `tests/` as well as for a unit test in `src/`.
const FILE: FileFailurePersistence = FileFailurePersistence::WithSource("proptest-regressions");

/// The failure persistence of [`config`], and without `replay` of [`config_without_replay`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Saved {
    replay: bool,
}

impl FailurePersistence for Saved {
    fn load_persisted_failures2(&self, source_file: Option<&'static str>) -> Vec<PersistedSeed> {
        if cfg!(miri) || !self.replay {
            return Vec::new();
        }
        FILE.load_persisted_failures2(source_file)
    }

    #[expect(
        clippy::print_stderr,
        reason = "the seed is for the person reading the log"
    )]
    fn save_persisted_failure2(
        &mut self,
        source_file: Option<&'static str>,
        seed: PersistedSeed,
        shrunken_value: &dyn Debug,
    ) {
        eprintln!("proptest: the seed of this failure, for a regressions file: {seed}");
        if !cfg!(miri) {
            let mut file = FILE;
            file.save_persisted_failure2(source_file, seed, shrunken_value);
        }
    }

    fn box_clone(&self) -> Box<dyn FailurePersistence> {
        Box::new(*self)
    }

    fn eq(&self, other: &dyn FailurePersistence) -> bool {
        other.as_any().downcast_ref() == Some(self)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
