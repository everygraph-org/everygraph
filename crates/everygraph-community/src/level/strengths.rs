// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The strengths of a level.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64};

use everygraph_core::{Memory, NodeArray};
use everygraph_kernels::edge_map::{EdgeMap, Error, Reduce, Source, all};

use super::Weights;
use crate::array::{Whole, array, settled};
use crate::leiden::{Objective, Options};
use crate::weights::quantize;

/// Strengths `s(v)` of a level, their sum `2W`, and the nodes without a positive weight to
/// a node other than themselves: they stay alone at every level, so the stopping test
/// leaves them out.
/// Also the masses when they are not the strengths, and the skews of directed modularity
/// (see "Objectives").
pub(crate) struct Strengths {
    pub(crate) of: NodeArray<u64>,
    pub(crate) total: u64,
    pub(crate) alone: u32,
    /// The node counts, for the Constant Potts Model.
    pub(crate) mass: Option<NodeArray<u64>>,
    pub(crate) skew: Option<NodeArray<i64>>,
    /// The entries of positive weight of each node; `None` where every entry has a
    /// positive weight, so they are its degree.
    pub(crate) entries: Option<NodeArray<u32>>,
}

impl Strengths {
    pub(crate) fn mass(&self) -> &[u64] {
        self.mass.as_ref().unwrap_or(&self.of).whole()
    }

    /// The mass of all the nodes together.
    pub(crate) fn total_mass(&self) -> u64 {
        let nodes = |m: &NodeArray<u64>| m.iter().sum();
        self.mass.as_ref().map_or(self.total, nodes)
    }

    /// `next`, the strengths of the quotient of the partition `map` (values below
    /// `count`), with the summed masses and skews of its communities.
    pub(crate) fn above<S: Source>(
        &self,
        plan: &EdgeMap<'_, '_, S>,
        memory: &Memory,
        map: &[u32],
        count: u32,
        mut next: Strengths,
    ) -> Result<Strengths, Error> {
        let count = count as usize;
        if let Some(m) = &self.mass {
            let sums = array(memory, "community masses", count, |_| AtomicU64::new(0))?;
            let cells = sums.whole();
            plan.vertices((), |(): &mut (), (), _, v, _| {
                cells[map[v.index()] as usize].fetch_add(m[v.index()], Relaxed);
            })?;
            let load = |x: &AtomicU64| x.load(Relaxed);
            next.mass = Some(settled(memory, "community masses", &sums, load)?);
        }
        if let Some(d) = &self.skew {
            let sums = array(memory, "community skews", count, |_| AtomicI64::new(0))?;
            let cells = sums.whole();
            plan.vertices((), |(): &mut (), (), _, v, _| {
                cells[map[v.index()] as usize].fetch_add(d[v.index()], Relaxed);
            })?;
            let load = |x: &AtomicI64| x.load(Relaxed);
            next.skew = Some(settled(memory, "community skews", &sums, load)?);
        }
        Ok(next)
    }
}

/// The strengths of a level; for the Constant Potts Model also the node counts, and
/// with `use_direction` the skews of the directed weights `w`.
pub(crate) fn strengths<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    w: Weights<'_>,
    options: &Options,
) -> Result<Strengths, Error> {
    let n = plan.nodes() as usize;
    let mut of = array(memory, "strengths", n, |_| 0_u64)?;
    let weighted = !matches!(w, Weights::Unit);
    let mut entries = array(
        memory,
        "positive entries",
        if weighted { n } else { 0 },
        |_| 0,
    )?;
    let positives = AtomicU32::from_mut_slice(entries.whole_mut());
    let (total, alone): (u64, u32) = plan.scan(
        of.whole_mut(),
        all,
        |acc: &mut (u64, u32), out, i, row, _| {
            let (mut s, mut others, mut positive) = (0, false, 0);
            w.each(&row, |v, x| {
                s += x;
                others |= v != row.node && x > 0;
                positive += u32::from(x > 0);
            });
            out[i] = s;
            if weighted {
                positives[row.node.index()].store(positive, Relaxed);
            }
            *acc = acc.add((s, u32::from(!others)));
        },
    )?;
    if total >= 1 << 62 {
        return Err(Error::Invalid("total weight of 2^62 or more"));
    }
    let mass = match options.objective {
        Objective::Modularity => None,
        Objective::Cpm => Some(array(memory, "node counts", n, |_| 1_u64)?),
    };
    let skew = match w {
        Weights::Directed { out, inn, unit } if options.use_direction => {
            let mut skew = array(memory, "skews", n, |_| 0_i64)?;
            plan.scan(skew.whole_mut(), all, |(): &mut (), d, i, row, _| {
                let sum = |c: &[f64]| -> i64 {
                    let s: u64 = c[row.entries()].iter().map(|&x| quantize(x, unit)).sum();
                    i64::try_from(s).expect("below 2^62")
                };
                d[i] = sum(out) - sum(inn);
            })?;
            Some(skew)
        }
        _ => None,
    };
    Ok(Strengths {
        of,
        total,
        alone,
        mass,
        skew,
        entries: weighted.then_some(entries),
    })
}
