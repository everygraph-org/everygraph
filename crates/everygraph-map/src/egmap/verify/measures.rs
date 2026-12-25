// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of the measures (§ 5.3): integers and decimals add up exactly from the
//! children to their parent.

use everygraph_core::{ByteSource, NodeArray, index};

use super::super::metadata::{Measure, MeasureKind};
use super::super::read::{ArrayReader, MapReader};
use super::super::wide::Wide;
use super::super::{EgmapError, Element, malformed};
use super::{Region, is_zero};

/// Ranks fit 16 bits: a parent of more children has no matrix (§ 5.3).
const MAX_RANKS: u32 = 65_535;

impl<S: ByteSource> MapReader<S> {
    /// The arrays of what crosses a region's edge, and of what joins two siblings.
    fn directions(&self) -> (&'static [&'static str], &'static [&'static str]) {
        if self.metadata().source.directed {
            (&["out", "in"], &["matrix.out", "matrix.in"])
        } else {
            (&["external"], &["matrix"])
        }
    }

    fn amounts(&self, m: &Measure, arrays: &[&str]) -> Result<Vec<ArrayReader<'_, S>>, EgmapError> {
        arrays
            .iter()
            .map(|a| self.array(&format!("measures.{}.{a}", m.name)))
            .collect()
    }

    /// Checks every measure that this version knows; the pairs of the matrix are checked
    /// before.
    pub(super) fn check_measures(&self, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        let measures = &self.metadata().measures;
        let (crossing, between) = self.directions();
        let between = if self.section("matrix.pairs").is_some() {
            between
        } else {
            &[]
        };
        let of = |kind| measures.iter().find(|m| m.kind == kind);
        self.check_counts(
            of(MeasureKind::Pairs),
            of(MeasureKind::Events),
            crossing,
            between,
        )?;
        for m in measures {
            let Some(element) = m.kind.element() else {
                continue;
            };
            for mut a in self.amounts(m, crossing)? {
                if !is_zero(a.bytes(0)?) {
                    return Err(malformed(format!(
                        "measure {}: something leaves or enters the root",
                        m.name
                    )));
                }
            }
            if element != Element::F64 {
                self.check_sums(m, regions, crossing, between)?;
            }
        }
        Ok(())
    }

    /// The root holds every pair, an entry of the matrix has one, and nothing has fewer
    /// events than pairs.
    fn check_counts(
        &self,
        pairs: Option<&Measure>,
        events: Option<&Measure>,
        crossing: &[&str],
        between: &[&str],
    ) -> Result<(), EgmapError> {
        let Some(pairs) = pairs else {
            return Ok(());
        };
        if self.amounts(pairs, &["internal"])?[0].get(0)? != self.info().edges {
            return Err(malformed("the root does not hold every pair of the map"));
        }
        let mut both = self.amounts(pairs, between)?;
        for e in 0..both.first().map_or(0, ArrayReader::count) {
            let mut none = true;
            for a in &mut both {
                none &= a.get(e)? == 0;
            }
            if none {
                return Err(malformed("an entry of matrix.pairs has no pair"));
            }
        }
        if let Some(events) = events {
            for array in ["internal"].iter().chain(crossing).chain(between) {
                let mut few = self.array(&format!("measures.{}.{array}", pairs.name))?;
                let mut many = self.array(&format!("measures.{}.{array}", events.name))?;
                for i in 0..few.count() {
                    if many.get(i)? < few.get(i)? {
                        return Err(malformed(format!(
                            "{array}: fewer events than pairs at {i}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Each parent of `m` against its children. The children of a parent have consecutive
    /// ids, after those of the parent before, so every array is read forwards.
    fn check_sums(
        &self,
        m: &Measure,
        regions: &NodeArray<Region>,
        crossing: &[&str],
        between: &[&str],
    ) -> Result<(), EgmapError> {
        let full = self.info().summary == 0;
        let counts = matches!(m.kind, MeasureKind::Pairs | MeasureKind::Events);
        let sides = [&["internal"][..], crossing].concat();
        let mut above = self.amounts(m, &sides)?;
        let mut below = self.amounts(m, &sides)?;
        let mut matrix = self.amounts(m, between)?;
        let mut offsets = self.optional("matrix.offsets");
        let mut child = 1;
        for (p, r) in (0_u64..).zip(regions.iter()) {
            let mut parent = [Wide::default(); 3];
            let mut sum = [Wide::default(); 3];
            for (total, a) in parent.iter_mut().zip(&mut above) {
                *total = a.wide(p)?;
            }
            for c in child..child + u64::from(r.children) {
                for (total, a) in sum.iter_mut().zip(&mut below) {
                    *total = total.plus(a.wide(c)?);
                }
            }
            child += u64::from(r.children);
            let mut joined = Wide::default();
            if let Some(o) = &mut offsets {
                for e in o.get(p)?..o.get(p + 1)? {
                    for a in &mut matrix {
                        joined = joined.plus(a.wide(e)?);
                    }
                }
            }
            let whole = r.held == r.nodes;
            if r.children == 0 || !(whole || counts) {
                continue;
            }
            let holds = |left: Wide, right: Wide| {
                if whole {
                    left == right
                } else {
                    !right.above(left)
                }
            };
            // A pair inside a region has two ends there on an undirected graph, and one
            // of each kind on a directed one.
            let ends = |t: &[Wide; 3], side: usize| {
                let inside = if crossing.len() == 1 {
                    t[0].plus(t[0])
                } else {
                    t[0]
                };
                inside.plus(t[side])
            };
            let volumes = (1..=crossing.len()).all(|s| holds(ends(&parent, s), ends(&sum, s)));
            let matrix = full && !between.is_empty() && r.children <= MAX_RANKS;
            if !volumes || (matrix && !holds(parent[0], sum[0].plus(joined))) {
                return Err(malformed(format!(
                    "measure {}: the children of region {p} do not add up to it",
                    m.name
                )));
            }
        }
        debug_assert_eq!(index(child), regions.len());
        Ok(())
    }
}
