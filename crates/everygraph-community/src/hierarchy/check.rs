// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`check`]: the conservation checks of `everygraph verify --deep` on every stored
//! hierarchy and map tree (`docs/spec/eg-communities.md` § 3, § 6).

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64};

use everygraph_core::rng::{Purpose, draw};
use everygraph_core::{ByteSource, Memory, NodeArray, ReadError, par};
use everygraph_format::container::{Container, ContainerError, Provenance};
use everygraph_format::verify::Report;
use everygraph_kernels::edge_map::{EdgeMap, Error, Settings, Source, all};

use super::graph::Graph;
use super::{Hierarchy, HierarchyError, OPERATION};
use crate::array::{GRAIN, Whole, array, settled};
use crate::level::Weights;
use crate::map::{self, measure, summary};
use crate::quality::{CommunityTable, tally};

/// Checks every hierarchy stored for the graph of `file` (held in memory: a memory
/// map), and adds what is wrong to `report`:
///
/// - at every level, node counts that add up to the graph's nodes and to those of the
///   level above, and communities numbered by decreasing node count, then smallest node;
/// - the table of every level equal to that of its quotient graph under singletons, and
///   to that of the partition its parents make of the level below; the finest level's
///   to that of the membership of the graph, with the weights that the record names and at
///   their scale. So the volumes add up to `2W` and the internal and cut weights to `W` at
///   every level;
/// - the entries of every quotient graph equal those that its level's partition makes
///   of the level below (or of the graph), through a random weight per community: for
///   each community `a`, `Σ_b A[a][b]·h(b)` modulo a prime near 2^64 over the stored
///   entries against the same sum over the level below, mapped. A changed entry passes
///   with probability about `2^-64`. The weights are drawn from a fixed seed, so the
///   check is the same on every run.
///
/// A map tree (`map` results) is checked against the rules of
/// `docs/spec/eg-communities.md` § 6: its tree and kinds, its counts against its
/// children and its sibling graph, its leaves and sibling graph against the graph. A
/// measure and a summary of its regions (§§ 7, 8 there) are computed again.
///
/// What the budget does not hold, stale results, those whose records cannot be read, and
/// everything in a file that is not in memory, are listed as unchecked.
///
/// # Errors
///
/// [`ReadError::Backend`] when the file cannot be read.
pub fn check<S: ByteSource + Sync>(
    file: &Container<S>,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let listed = match file.results() {
        Ok(listed) => listed,
        Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
        Err(e) => {
            report
                .unchecked
                .push(format!("{OPERATION}: the stored results ({e})"));
            return Ok(());
        }
    };
    let checked = [
        OPERATION,
        map::OPERATION,
        measure::OPERATION,
        summary::OPERATION,
    ];
    let checked = listed
        .iter()
        .filter(|r| r.of_this_graph && checked.contains(&r.provenance.operation.as_str()));
    for result in checked {
        let record = &result.provenance;
        // Never served, and what it was computed from is gone.
        if !result.changed.is_empty() {
            report.unchecked.push(format!(
                "{}: stale, {} changed",
                result.name,
                result.changed.join(", ")
            ));
            continue;
        }
        if file.source().slice(0..0).is_none() {
            let what = format!("{}: the file is not in memory", result.name);
            report.unchecked.push(what);
            continue;
        }
        let root = || file.listed_result(result).map_err(HierarchyError::File);
        let mut against = |checked: Result<bool, HierarchyError>, what: &str| {
            if !checked? {
                report.unchecked.push(format!("{}: {what}", result.name));
            }
            Ok(())
        };
        let outcome = match record.operation.as_str() {
            OPERATION => against(
                root()
                    .and_then(|root| Hierarchy::of(file, root))
                    .and_then(|h| levels(file, &h, record, memory)),
                NO_GRAPH,
            ),
            map::OPERATION => against(
                root().and_then(|root| map::check(file, root, record, memory)),
                NO_GRAPH,
            ),
            measure::OPERATION => against(
                root().and_then(|root| measure::check(file, &root, record, memory)),
                "against its map tree (not in the file)",
            ),
            _ => against(
                root().and_then(|root| summary::check(file, &root, record, memory)),
                "against its map tree (not in the file)",
            ),
        };
        match outcome {
            Ok(()) => {}
            Err(HierarchyError::File(ContainerError::Read(e @ ReadError::Backend(_))))
            | Err(HierarchyError::Graph(Error::Read(e @ ReadError::Backend(_)))) => return Err(e),
            Err(HierarchyError::Graph(Error::Memory(_))) => report
                .unchecked
                .push(format!("{}: not enough memory", result.name)),
            Err(e) => report.problem(Some(&result.name), e.to_string()),
        }
    }
    Ok(())
}

/// What is unchecked of a result of a graph whose lists are not all there: one without
/// lists, or a directed one without its in-lists.
const NO_GRAPH: &str = "against the graph (its lists are not in the file)";

fn fail(level: u32, what: &str) -> HierarchyError {
    HierarchyError::Invalid(format!("level {level}: {what}"))
}

/// The largest prime below 2^64. The random-weight sums are taken modulo it: an entry
/// that differs by any amount below it changes a sum with probability `1 − 1/PRIME`,
/// where modulo 2^64 a difference by a multiple of 2^k would pass with `2^(k−64)`.
pub(crate) const PRIME: u64 = u64::MAX - 58;

/// The table of a partition of a level, and its random-weight sums.
struct Sums {
    internal: NodeArray<u64>,
    volume: NodeArray<u64>,
    /// `Σ A[u][v]·h(map[v])` over the entries of each community's nodes, modulo
    /// [`PRIME`].
    weighted: NodeArray<AtomicU64>,
}

impl Sums {
    fn same(&self, other: &Self) -> bool {
        self.internal.whole() == other.internal.whole()
            && self.volume.whole() == other.volume.whole()
            && self
                .weighted
                .whole()
                .iter()
                .map(|x| x.load(Relaxed))
                .eq(other.weighted.whole().iter().map(|x| x.load(Relaxed)))
    }
}

/// The random weight of each community of `level`.
fn weights(memory: &Memory, level: u32, count: u32) -> Result<NodeArray<u64>, HierarchyError> {
    Ok(array(memory, "check weights", count as usize, |c| {
        let c = u32::try_from(c).unwrap_or(u32::MAX);
        draw(0, Purpose::HIERARCHY_CHECK, [c, level, 0, 0]) % PRIME
    })?)
}

/// `a + b` modulo [`PRIME`], for `a` and `b` below it.
pub(crate) fn add(a: u64, b: u64) -> u64 {
    let (sum, over) = a.overflowing_add(b);
    if over || sum >= PRIME {
        sum.wrapping_sub(PRIME)
    } else {
        sum
    }
}

/// `x·h` modulo [`PRIME`].
pub(crate) fn times(x: u64, h: u64) -> u64 {
    let product = u128::from(x) * u128::from(h) % u128::from(PRIME);
    u64::try_from(product).unwrap_or(0)
}

/// Adds `x` to `cell`, both below [`PRIME`], modulo it.
pub(crate) fn add_to(cell: &AtomicU64, x: u64) {
    let _ = cell.try_update(Relaxed, Relaxed, |old| Some(add(old, x)));
}

/// The sums of the partition `map` (values below `count`) of `source`.
fn sums<S: Source>(
    source: &S,
    memory: &Memory,
    w: Weights<'_>,
    map: &[u32],
    h: &[u64],
) -> Result<Sums, HierarchyError> {
    let count =
        u32::try_from(h.len()).map_err(|_| HierarchyError::Argument("too many communities"))?;
    Ok(EdgeMap::with(
        source,
        memory,
        Settings::default(),
        |plan| {
            let table = tally(&plan, memory, w, None, None, map, count)?;
            let weighted = array(memory, "check sums", h.len(), |_| AtomicU64::new(0))?;
            let cells = weighted.whole();
            plan.scan((), all, |(): &mut (), (), _, row, _| {
                let mut sum = 0_u64;
                w.each(&row, |v, x| {
                    sum = add(sum, times(x, h[map[v.index()] as usize]));
                });
                add_to(&cells[map[row.node.index()] as usize], sum);
            })?;
            let CommunityTable {
                internal, volume, ..
            } = table;
            Ok::<_, Error>(Sums {
                internal,
                volume,
                weighted,
            })
        },
    )?)
}

/// The sums of `map` over the stored quotient graph of `level`.
fn quotient_sums<S: ByteSource + Sync>(
    h: &Hierarchy<'_, S>,
    level: u32,
    memory: &Memory,
    map: &[u32],
    weights: &[u64],
) -> Result<Sums, HierarchyError> {
    // The file is in memory: its lists are read without a window.
    h.read_quotient(level, memory, 0, |source, w| {
        if w.too_heavy() {
            return Err(fail(level, "a quotient graph of total weight 2^62 or more"));
        }
        sums(source, memory, Weights::Stored(w), map, weights)
    })
}

/// Checks the hierarchy `h`. Returns whether the graph of the file was there to check its
/// finest level against.
fn levels<S: ByteSource + Sync>(
    file: &Container<S>,
    h: &Hierarchy<'_, S>,
    record: &Provenance,
    memory: &Memory,
) -> Result<bool, HierarchyError> {
    let mut with_graph = false;
    let top = h.levels();
    let membership = h.membership(top, memory)?;
    // The smallest node and the node count of every community, from the finest level up.
    let count = h.count(top)? as usize;
    let mut first = array(memory, "first nodes", count, |_| u32::MAX)?;
    let counted = array(memory, "community nodes", count, |_| AtomicU64::new(0))?;
    let (firsts, sizes) = (
        AtomicU32::from_mut_slice(first.whole_mut()),
        counted.whole(),
    );
    let membership = membership.whole();
    par::for_each_range(membership.len(), GRAIN, |r| {
        for v in r {
            let c = membership[v] as usize;
            firsts[c].fetch_min(u32::try_from(v).unwrap_or(u32::MAX), Relaxed);
            sizes[c].fetch_add(1, Relaxed);
        }
    });
    let mut size = settled(memory, "community nodes", &counted, |x| x.load(Relaxed))?;
    drop(counted);
    // The skew of every community, from the level below.
    let mut skew: Option<NodeArray<i64>> = None;
    for level in (1..=top).rev() {
        let table = h.table(level, memory)?;
        let n = table.nodes.len();
        if (0..n).any(|c| u64::from(table.nodes[c]) != size[c]) {
            return Err(fail(
                level,
                "node counts do not add up from the level below",
            ));
        }
        let ordered = (1..n).all(|c| {
            let (a, b) = (table.nodes[c - 1], table.nodes[c]);
            a > b || (a == b && first[c - 1] < first[c])
        });
        if !ordered || table.nodes.whole().contains(&0) {
            return Err(fail(
                level,
                "communities not numbered by decreasing node count, then smallest node",
            ));
        }
        let h_level = weights(memory, level, h.count(level)?)?;
        let single = array(memory, "communities", n, |c| {
            u32::try_from(c).unwrap_or(u32::MAX)
        })?;
        let own = quotient_sums(h, level, memory, single.whole(), h_level.whole())?;
        if own.internal.whole() != table.internal.whole()
            || own.volume.whole() != table.volume.whole()
        {
            return Err(fail(level, "its quotient graph does not hold its table"));
        }
        let made = if level == top {
            let made = graph(file, record, membership, memory, h_level.whole())?;
            with_graph = made.is_some();
            made.map(|made| {
                if made.weight_scale != table.weight_scale {
                    return Err(fail(level, "a scale that is not that of its weights"));
                }
                skew = table.skew.is_some().then_some(made.skew);
                Ok(made.sums)
            })
            .transpose()?
        } else {
            let parents = h.parents(level + 1, memory)?.expect("below level 1");
            Some(quotient_sums(
                h,
                level + 1,
                memory,
                parents.whole(),
                h_level.whole(),
            )?)
        };
        if made.is_some_and(|made| !made.same(&own)) {
            return Err(fail(
                level,
                "its quotient graph is not what its partition makes of the level below",
            ));
        }
        if let (Some(made), Some(stored)) = (&skew, &table.skew)
            && made.whole() != stored.whole()
        {
            return Err(fail(level, "skews that do not add up from the level below"));
        }
        if level > 1 {
            let parents = h.parents(level, memory)?.expect("below level 1");
            let above = h.count(level - 1)? as usize;
            let mut up_first = array(memory, "first nodes", above, |_| u32::MAX)?;
            let mut up_size = array(memory, "community nodes", above, |_| 0_u64)?;
            let skews = table.skew.as_ref().map_or(0, |_| above);
            let mut up_skew = array(memory, "community skews", skews, |_| 0_i64)?;
            for c in 0..n {
                let p = parents[c] as usize;
                up_first[p] = up_first[p].min(first[c]);
                up_size[p] = up_size[p].saturating_add(u64::from(table.nodes[c]));
                if let Some(skew) = &table.skew {
                    up_skew[p] = up_skew[p].saturating_add(skew[c]);
                }
            }
            (first, size) = (up_first, up_size);
            skew = table.skew.is_some().then_some(up_skew);
        }
    }
    Ok(with_graph)
}

/// What the graph of a file gives to check the finest level of a hierarchy against.
struct FromGraph {
    sums: Sums,
    skew: NodeArray<i64>,
    weight_scale: Option<i32>,
}

/// The sums of the membership of the finest level over the graph of the file; `None` when
/// the file does not have its lists.
fn graph<S: ByteSource>(
    file: &Container<S>,
    record: &Provenance,
    membership: &[u32],
    memory: &Memory,
    h: &[u64],
) -> Result<Option<FromGraph>, HierarchyError> {
    let Some(graph) = Graph::of(file, record, memory)? else {
        return Ok(None);
    };
    if graph.nodes() as usize != membership.len() {
        return Err(HierarchyError::Invalid(
            "a membership of another length than the graph".into(),
        ));
    }
    let zeros = |what| array(memory, what, h.len(), |_| AtomicU64::new(0));
    let internal = zeros("community internal weight")?;
    let (volume, weighted) = (zeros("community volumes")?, zeros("check sums")?);
    let skews = array(memory, "community skews", h.len(), |_| AtomicI64::new(0))?;
    #[derive(Default)]
    struct Row {
        inside: u64,
        all: u64,
        weighted: u64,
        skew: i64,
    }
    let of = |v: u32| membership[v as usize];
    graph.each(
        memory,
        |row: &mut Row, (u, v), a, skew| {
            row.all += a;
            row.inside += if of(u) == of(v) { a } else { 0 };
            row.weighted = add(row.weighted, times(a, h[of(v) as usize]));
            row.skew += skew;
        },
        |u, row| {
            let c = of(u) as usize;
            internal[c].fetch_add(row.inside, Relaxed);
            volume[c].fetch_add(row.all, Relaxed);
            add_to(&weighted[c], row.weighted);
            skews[c].fetch_add(row.skew, Relaxed);
        },
    )?;
    let load = |x: &AtomicU64| x.load(Relaxed);
    let sums = Sums {
        // Every pair inside was counted from both ends.
        internal: settled(memory, "community internal weight", &internal, |x| {
            load(x) / 2
        })?,
        volume: settled(memory, "community volumes", &volume, load)?,
        weighted,
    };
    Ok(Some(FromGraph {
        sums,
        skew: settled(memory, "community skews", &skews, |x| x.load(Relaxed))?,
        weight_scale: graph.weight_scale,
    }))
}
