// SPDX-License-Identifier: Apache-2.0 OR MIT

//! S6 (`docs/spec/graph-semantics.md` § 5.5) through the crate's own aggregation: on
//! every graph of the oracle's CI corpus, kept loops in the lists, the partition of each
//! level of a Leiden run has the same table and modularity, bit for bit, as its quotient
//! graph under singletons, without weights and with real ones. And the version of a kept result
//! changes with what stands behind a word of its key.

use everygraph_core::Memory;
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings, Source};
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::projection::Projection;

use crate::aggregate::{Quotient, dense, quotient};
use crate::array::{Whole, array};
use crate::leiden::Quality;
use crate::quality::{CommunityTable, tally};
use crate::{EdgeWeights, Options, hierarchy, leiden, leiden_weighted, map, weighted_table};

/// The quotient graph of a partition of a graph with `weights` (`membership` as
/// [`table`](crate::table) takes it). Node `c` of the quotient is the `c`-th community
/// in the order of its smallest node.
pub(crate) fn quotient_of<S: Source>(
    source: &S,
    weights: EdgeWeights<'_>,
    memory: &Memory,
    settings: Settings,
    membership: &[u32],
) -> Result<Quotient, Error> {
    crate::quality::communities(source.nodes(), membership)?;
    let w = crate::weights::scaled(source, weights)?.w;
    EdgeMap::with(source, memory, settings, |plan| {
        let d = dense(&plan, memory, |v| membership[v.index()])?;
        Ok(quotient(&plan, memory, w, d.parts())?.0)
    })
}

impl Quotient {
    /// Its number of nodes.
    fn nodes(&self) -> u32 {
        u32::try_from(self.offsets.len() - 1).expect("below 2^32 nodes")
    }

    /// The community table of the quotient's nodes, each alone: equal to the table of
    /// the partition it was made from, row for row.
    fn table(&self, memory: &Memory, settings: Settings) -> Result<CommunityTable, Error> {
        let csr = self.csr()?;
        let n = self.nodes();
        let single = array(memory, "membership", n as usize, |v| {
            u32::try_from(v).expect("a node id")
        })?;
        EdgeMap::with(&csr, memory, settings, |plan| {
            tally(&plan, memory, self.weights(), None, None, single.whole(), n)
        })
    }
}

/// The undirected lists of `p`, a kept loop once in its node's list.
pub(crate) fn lists(p: &Projection) -> (Vec<u64>, Vec<u32>) {
    let sym = &p.undirected;
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for u in 0..sym.n() {
        let start = targets.len();
        targets.extend_from_slice(sym.list(u));
        if p.kept_loops(u) > 0 {
            targets.push(u32::try_from(u).unwrap());
            targets[start..].sort_unstable();
        }
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// A weight for each entry, log-uniform over 2^-20 to 2^20, a function of its pair: the
/// weights a float sum over members and over a quotient would round apart.
pub(crate) fn wide(offsets: &[u64], targets: &[u32]) -> Vec<f64> {
    let ix = |x: u64| usize::try_from(x).unwrap();
    (0..csr_nodes(offsets))
        .flat_map(|u| {
            let list = &targets[ix(offsets[u as usize])..ix(offsets[u as usize + 1])];
            list.iter().map(move |&v| {
                let pair = u64::from(u.min(v)) << 32 | u64::from(u.max(v));
                let mut h = pair.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                h ^= h >> 31;
                f64::from_bits((1023 - 20 + h % 41) << 52 | (h >> 12))
            })
        })
        .collect()
}

#[test]
fn every_level_has_the_modularity_of_its_quotient() {
    let memory = Memory::unlimited();
    let s = Settings::default();
    let step = if cfg!(debug_assertions) { 5 } else { 1 };
    for e in entries(Tier::Ci).into_iter().step_by(step) {
        let (offsets, targets) = lists(&Projection::new(&e.graph));
        let csr = Raw::new(&offsets, &targets).unwrap();
        let real = wide(&offsets, &targets);
        for w in [EdgeWeights::Unit, EdgeWeights::Pairs(&real)] {
            let c = leiden_weighted(&csr, w, &memory, s, &Options::default()).unwrap();
            let name = format!("{}, {:?}", e.graph.name, c.weight_scale);
            let mut prefix: Vec<u32> = (0..csr_nodes(&offsets)).collect();
            for level in 0..c.levels.len() {
                let level = c.levels.map(level, &memory).unwrap();
                for x in &mut prefix {
                    *x = level[*x as usize];
                }
                let t = weighted_table(&csr, w, &memory, s, &prefix).unwrap();
                let tq = quotient_of(&csr, w, &memory, s, &prefix)
                    .unwrap()
                    .table(&memory, s)
                    .unwrap();
                assert_eq!(
                    t.modularity(1.0).to_bits(),
                    tq.modularity(1.0).to_bits(),
                    "{name}"
                );
                assert_eq!(t.internal.whole(), tq.internal.whole(), "{name}");
                assert_eq!(t.volume.whole(), tq.volume.whole(), "{name}");
            }
        }
    }
}

fn csr_nodes(offsets: &[u64]) -> u32 {
    u32::try_from(offsets.len() - 1).unwrap()
}

/// The hierarchy of `c` on `csr` in a new container, whose quotient graphs are encoded `window`
/// entries at a time.
fn stored(csr: &Raw<'_>, c: &crate::Communities, window: fn(u64, u64) -> u64) -> Vec<u8> {
    use everygraph_core::MemorySource;
    use everygraph_format::container::{Provenance, Writer};

    use crate::hierarchy::{key, write};

    let memory = Memory::unlimited();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let k = key(w.graph_identity().unwrap(), &Options::default()).unwrap();
    let run = write::StoreInput {
        w: crate::level::Weights::Unit,
        source: csr,
        memory: &memory,
        outer: &memory,
        settings: Settings::default(),
        window,
    };
    write::store_with(&mut w, &k, &Provenance::default(), &run, &c.levels).unwrap();
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// The quotient graphs are encoded a window of rows at a time; windows of one row and
/// of three entries give the bytes of one window per level on every corpus graph (whose
/// default-window hierarchy `tests/all/hierarchy.rs` checks against the oracle).
#[test]
fn the_encoding_window_does_not_change_the_bytes() {
    let memory = Memory::unlimited();
    for e in entries(Tier::Ci) {
        let (offsets, targets) = lists(&Projection::new(&e.graph));
        let csr = Raw::new(&offsets, &targets).unwrap();
        let c = leiden(&csr, &memory, Settings::default(), &Options::default()).unwrap();
        let whole = stored(&csr, &c, |_, entries| entries);
        let of: [fn(u64, u64) -> u64; 2] = [|_, _| 1, |_, _| 3];
        for (window, entries) in of.into_iter().zip([1, 3]) {
            assert!(
                stored(&csr, &c, window) == whole,
                "{}: window {entries}",
                e.graph.name
            );
        }
    }
}

/// The iterations behind `low`, `normal` and `high`, with the versions of the hierarchy and of the
/// map that had them, the present ones last.
const BEHIND: [([u32; 3], u32, u32); 2] = [([1, 3, 10], 3, 5), ([1, 3, 10], 4, 6)];

/// The key of a kept result has the word of its quality and not the number behind it: with another
/// number and the same version, an older result would be served for the new one.
#[test]
fn another_number_behind_a_quality_is_another_version() {
    let numbers = Quality::ALL.map(Quality::iterations);
    let now = (numbers, hierarchy::VERSION, map::VERSION);
    assert_eq!(
        BEHIND.last(),
        Some(&now),
        "a new number behind a quality needs a new `hierarchy::VERSION` and `map::VERSION`; then \
         add a row to `BEHIND`, and change none"
    );
    for pair in BEHIND.windows(2) {
        let ((old, hierarchy, map), (new, next_hierarchy, next_map)) = (pair[0], pair[1]);
        assert!(
            old == new || (hierarchy < next_hierarchy && map < next_map),
            "{new:?} iterations in place of {old:?} with no new version of both"
        );
    }
}
