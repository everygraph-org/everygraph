// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The end of an iteration: communities that are connected, and worth their cut.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::Memory;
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
    let n = g.plan.nodes() as usize;
    let parts = g.plan.node_cells(memory)?;
    let whole = g.plan.node_cells(memory)?;
    // Each at its node, then summed at the smallest node of its part of the graph.
    let mut cut = array(memory, "cuts", n, |_| AtomicU64::new(0))?;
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
    // One worker: on most graphs the last level has few nodes.
    let nodes = || (0..g.plan.nodes()).map(|v| g.node(v));
    let skews = g.skew.map_or(0, |_| n);
    let mut mass = array(memory, "masses of parts", n, |_| 0_u64)?;
    let mut skew = array(memory, "skews of parts", skews, |_| 0_i64)?;
    let mut squares = array(memory, "squares of parts", n, |_| 0_u128)?;
    let (cut, mass) = (cut.whole_mut(), mass.whole_mut());
    let (skew, squares) = (skew.whole_mut(), squares.whole_mut());
    for v in nodes() {
        let part = parts.load(v, Relaxed).index();
        mass[part] += g.mass[v.index()];
        if let Some(d) = g.skew {
            skew[part] += d[v.index()];
        }
    }
    // The smallest node comes first, so its own part is squared before the others join it.
    for v in nodes() {
        let (v, all) = (v.index(), whole.load(v, Relaxed).index());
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
        let first = whole.load(v, Relaxed);
        let all = first.index();
        let as_one = Worth {
            inside: *cut[all].get_mut(),
            squares: square(mass[all], skew.get(all).copied().unwrap_or(0)),
        };
        let cut = Worth {
            inside: 0,
            squares: squares[all],
        };
        if !as_one.below(cut, unit) {
            parts.store(v, first, Relaxed);
        }
    }
    Ok(parts)
}
