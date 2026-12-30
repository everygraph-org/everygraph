// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The end of an iteration: communities that are connected, and worth their cut.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{Memory, NodeArray};
use everygraph_kernels::edge_map::{Error, NodeCells, Source, all};

use super::LevelGraph;
use crate::array::{Whole, array};
use crate::quality::{Worth, square};

/// The connected parts of the communities `label`, through the entries of positive weight: each
/// node's label becomes the smallest node of its part, whatever order the joins land in. But a
/// connected part of the graph whose communities are worth no more than itself as one, where a
/// square costs `unit` ([`Worth`]), is cut for nothing: it becomes one community.
pub(crate) fn split<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    label: &NodeCells<'g>,
    unit: f64,
) -> Result<NodeCells<'g>, Error> {
    let mut found = unite(g, memory, label)?;
    let (mut mass, mut skew) = masses(g, memory, &found.parts)?;
    let mut squares = array(memory, "squares of parts", mass.len(), |_| 0_u128)?;
    let (cut, squares) = (found.cut.whole_mut(), squares.whole_mut());
    let (mass, skew) = (mass.whole_mut(), skew.whole_mut());
    // One worker: on most graphs the last level has few nodes. The smallest node of a part of the
    // graph comes first, so its own community is squared before the others join it.
    let nodes = || (0..g.plan.nodes()).map(|v| g.node(v));
    for v in nodes() {
        let (v, all) = (v.index(), found.whole.load(v, Relaxed).index());
        squares[all] += square(mass[v], skew.get(v).copied().unwrap_or(0));
        if v != all {
            *cut[all].get_mut() += *cut[v].get_mut();
            mass[all] += mass[v];
            if g.skew.is_some() {
                skew[all] += skew[v];
            }
        }
    }
    for v in nodes() {
        let first = found.whole.load(v, Relaxed);
        let all = first.index();
        let as_one = Worth {
            inside: *cut[all].get_mut(),
            squares: square(mass[all], skew.get(all).copied().unwrap_or(0)),
        };
        let as_cut = Worth {
            inside: 0,
            squares: squares[all],
        };
        if !as_one.below(as_cut, unit) {
            found.parts.store(v, first, Relaxed);
        }
    }
    Ok(found.parts)
}

/// The connected parts of a level, each named by its smallest node.
struct Parts<'g> {
    /// Of the communities.
    parts: NodeCells<'g>,
    /// Of the graph.
    whole: NodeCells<'g>,
    /// The weight of the entries of each node that leave its community.
    cut: NodeArray<AtomicU64>,
}

/// The parts of the communities `label` and of the graph, in one read of the lists.
fn unite<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    label: &NodeCells<'g>,
) -> Result<Parts<'g>, Error> {
    let parts = g.plan.node_cells(memory)?;
    let whole = g.plan.node_cells(memory)?;
    let cut = array(memory, "cuts", g.plan.nodes() as usize, |_| {
        AtomicU64::new(0)
    })?;
    let cuts = cut.whole();
    g.plan.scan((), all, |(): &mut (), (), _, row, _| {
        let (u, c) = (row.node, label.load(row.node, Relaxed));
        let mut out = 0;
        g.w.each(&row, |v, x| {
            let inside = label.load(v, Relaxed) == c;
            if !inside {
                out += x;
            }
            if x > 0 && v < u {
                whole.unite(u, v);
                if inside {
                    parts.unite(u, v);
                }
            }
        });
        cuts[u.index()].store(out, Relaxed);
    })?;
    parts.flatten();
    whole.flatten();
    Ok(Parts { parts, whole, cut })
}

/// The mass of each part, and its skew where the level has directions, at its smallest node.
fn masses<'g, S: Source>(
    g: LevelGraph<'_, '_, 'g, S>,
    memory: &Memory,
    parts: &NodeCells<'g>,
) -> Result<(NodeArray<u64>, NodeArray<i64>), Error> {
    let n = g.plan.nodes() as usize;
    let mut masses = array(memory, "masses of parts", n, |_| 0_u64)?;
    let mut skews = array(memory, "skews of parts", g.skew.map_or(0, |_| n), |_| 0_i64)?;
    let (mass, skew) = (masses.whole_mut(), skews.whole_mut());
    for v in 0..g.plan.nodes() {
        let v = g.node(v);
        let part = parts.load(v, Relaxed).index();
        mass[part] += g.mass[v.index()];
        if let Some(d) = g.skew {
            skew[part] += d[v.index()];
        }
    }
    Ok((masses, skews))
}
