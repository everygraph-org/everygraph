// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of the measures (§ 5.3): integers and decimals add up exactly from the
//! children to their parent, and the rows of a region to what crosses its edge.

use everygraph_core::{ByteSource, NodeArray, index, usize_of};

use super::super::metadata::{Extent, Measure, MeasureKind};
use super::super::read::{ArrayReader, MapReader};
use super::super::wide::{PRIME, Wide, low};
use super::super::{EgmapError, Element, malformed};
use super::{Region, is_zero, mix};

/// Ranks fit 16 bits: a parent of more children has no matrix (§ 5.3).
pub(super) const MAX_RANKS: u32 = 65_535;

/// What the matrix says of one child of a parent.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Joined {
    /// The amounts between it and its siblings, one for each array of what crosses a
    /// region's edge.
    crossing: [Wide; 2],
    /// The largest amount between it and one of them, both directions added, and that
    /// sibling; 0 for none.
    most: Wide,
    partner: u32,
}

/// The names of the arrays of a map's measures, one for each direction.
struct Arrays {
    /// Of what crosses a region's edge.
    crossing: &'static [&'static str],
    /// Of the entries of the matrix and of those of the outer rows; none in a map without.
    matrix: &'static [&'static str],
    outer: &'static [&'static str],
}

/// Whether the rows of `r`, in the matrix of its parent and its outer row, name all that
/// crosses its edge (§ 5.3).
pub(super) fn whole_rows(r: &Region, regions: &NodeArray<Region>) -> bool {
    r.whole && regions[usize_of(r.parent)].children <= MAX_RANKS
}

/// A float as an integer that orders as it does.
fn order(v: f64) -> Wide {
    let size = Wide::unsigned(&v.abs().to_bits().to_le_bytes());
    if v < 0.0 {
        Wide::default().minus(size)
    } else {
        size
    }
}

/// The amount of entry `i` between two regions or two nodes, the directions in `arrays`
/// added; a float by its [`order`].
fn both<S: ByteSource>(arrays: &mut [ArrayReader<'_, S>], i: u64) -> Result<Wide, EgmapError> {
    let (mut exact, mut rounded) = (Wide::default(), None);
    for a in arrays {
        match a.float(i)? {
            Some(v) => rounded = Some(rounded.unwrap_or(0.0) + v),
            None => exact = exact.plus(a.wide(i)?),
        }
    }
    Ok(rounded.map_or(exact, order))
}

/// The least and the largest of some amounts.
type Ends = Option<(Wide, Wide)>;

fn take(ends: &mut Ends, amount: Wide) {
    let (least, most) = ends.get_or_insert((amount, amount));
    if least.above(amount) {
        *least = amount;
    }
    if amount.above(*most) {
        *most = amount;
    }
}

fn ends_of(extent: &Extent) -> (Wide, Wide) {
    match extent {
        Extent::Exact { least, most } => (Wide::signed(least), Wide::signed(most)),
        Extent::Rounded { least, most } => (order(*least), order(*most)),
    }
}

/// A sum modulo [`PRIME`].
fn added(a: u64, b: u64) -> u64 {
    low((u128::from(a) + u128::from(b)) % u128::from(PRIME))
}

/// `amount` times a number of region `g`, modulo [`PRIME`].
fn weighed(amount: Wide, g: u32) -> u64 {
    let weight = u128::from(mix(g.into(), 1));
    low(u128::from(amount.residue()) * weight % u128::from(PRIME))
}

impl<S: ByteSource> MapReader<S> {
    fn arrays_of_measures(&self) -> Arrays {
        let there =
            |rows, names: &'static [&'static str]| self.section(rows).map_or(&[][..], |_| names);
        if self.metadata().source.directed {
            Arrays {
                crossing: &["out", "in"],
                matrix: there("matrix.pairs", &["matrix.out", "matrix.in"]),
                outer: there("outer.regions", &["outer.out", "outer.in"]),
            }
        } else {
            Arrays {
                crossing: &["external"],
                matrix: there("matrix.pairs", &["matrix"]),
                outer: there("outer.regions", &["outer"]),
            }
        }
    }

    fn amounts(&self, m: &Measure, arrays: &[&str]) -> Result<Vec<ArrayReader<'_, S>>, EgmapError> {
        arrays
            .iter()
            .map(|a| self.array(&format!("measures.{}.{a}", m.name)))
            .collect()
    }

    /// Checks every measure that this version knows; the rows are checked before. `joined`
    /// has room for the children of one parent, `room` for two numbers a region.
    pub(super) fn check_measures(
        &self,
        regions: &NodeArray<Region>,
        joined: &mut NodeArray<Joined>,
        room: &mut NodeArray<[u64; 2]>,
    ) -> Result<(), EgmapError> {
        let measures = &self.metadata().measures;
        let arrays = self.arrays_of_measures();
        let of = |kind| measures.iter().find(|m| m.kind == kind);
        if let Some(pairs) = of(MeasureKind::Pairs) {
            self.check_counts(pairs, of(MeasureKind::Events), &arrays)?;
        }
        for (rank, m) in measures.iter().enumerate() {
            let Some(element) = m.kind.element() else {
                continue;
            };
            for mut a in self.amounts(m, arrays.crossing)? {
                if !is_zero(a.bytes(0)?) {
                    return Err(malformed(format!(
                        "measure {}: something leaves or enters the root",
                        m.name
                    )));
                }
            }
            if element != Element::F64 {
                self.check_sums(m, regions, &arrays)?;
                if self.info().summary == 0 && !arrays.matrix.is_empty() {
                    self.check_siblings(m, rank == 0, regions, joined, room, &arrays)?;
                }
            }
            self.check_extents(m, &arrays)?;
        }
        Ok(())
    }

    /// The root holds every pair, an entry of a row has one, and nothing has fewer events
    /// than pairs.
    fn check_counts(
        &self,
        pairs: &Measure,
        events: Option<&Measure>,
        arrays: &Arrays,
    ) -> Result<(), EgmapError> {
        if self.amounts(pairs, &["internal"])?[0].get(0)? != self.info().edges {
            return Err(malformed("the root does not hold every pair of the map"));
        }
        for (rows, between) in [
            ("matrix.pairs", arrays.matrix),
            ("outer.regions", arrays.outer),
        ] {
            let mut both = self.amounts(pairs, between)?;
            for e in 0..both.first().map_or(0, ArrayReader::count) {
                let mut none = true;
                for a in &mut both {
                    none &= a.get(e)? == 0;
                }
                if none {
                    return Err(malformed(format!("an entry of {rows} has no pair")));
                }
            }
        }
        if let Some(events) = events {
            let sides = [&["internal"], arrays.crossing, arrays.matrix, arrays.outer];
            for array in sides.concat() {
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

    /// The least and the largest amounts that the metadata gives are those of the arrays.
    fn check_extents(&self, m: &Measure, arrays: &Arrays) -> Result<(), EgmapError> {
        let regions = self.ends(m, &[arrays.matrix, arrays.outer])?;
        let links = if self.metadata().source.directed {
            &["links.out", "links.in"][..]
        } else {
            &["links"]
        };
        // Of a measure that is neither the main one nor `pairs` the file has no links.
        let nodes = if m.kind == MeasureKind::Pairs {
            Some(self.ends_of_pairs()?)
        } else if self
            .section(&format!("measures.{}.{}", m.name, links[0]))
            .is_some()
        {
            Some(self.ends(m, &[links])?)
        } else {
            None
        };
        let linked = self
            .section("adjacency.targets")
            .is_some_and(|a| a.count > 0);
        let given = m.between_nodes.as_deref().map(ends_of);
        if m.between_regions.as_deref().map(ends_of) != regions
            || given.is_some() != linked
            || nodes.is_some_and(|found| found != given)
        {
            return Err(malformed(format!(
                "measure {}: between_regions or between_nodes is not what the arrays give",
                m.name
            )));
        }
        Ok(())
    }

    /// The least and the largest amount of `m` over the entries of each of `groups`, which
    /// has an array for each direction.
    fn ends(&self, m: &Measure, groups: &[&[&str]]) -> Result<Ends, EgmapError> {
        let mut ends = None;
        for arrays in groups {
            let mut arrays = self.amounts(m, arrays)?;
            for i in 0..arrays.first().map_or(0, ArrayReader::count) {
                take(&mut ends, both(&mut arrays, i)?);
            }
        }
        Ok(ends)
    }

    /// How many pairs a link is, at the least and at the most.
    fn ends_of_pairs(&self) -> Result<Ends, EgmapError> {
        let mut ends = None;
        let one = Wide::unsigned(&[1]);
        if let Some(mut dir) = self.optional("adjacency.dir") {
            for i in 0..dir.count() {
                let both = dir.get(i)? == 3;
                take(&mut ends, if both { one.plus(one) } else { one });
            }
        } else if self
            .section("adjacency.targets")
            .is_some_and(|a| a.count > 0)
        {
            take(&mut ends, one);
        }
        Ok(ends)
    }

    /// Each parent of `m` against its children. The children of a parent have consecutive
    /// ids, after those of the parent before, so every array is read forwards.
    fn check_sums(
        &self,
        m: &Measure,
        regions: &NodeArray<Region>,
        arrays: &Arrays,
    ) -> Result<(), EgmapError> {
        let full = self.info().summary == 0;
        let counts = matches!(m.kind, MeasureKind::Pairs | MeasureKind::Events);
        let sides = [&["internal"], arrays.crossing].concat();
        let mut above = self.amounts(m, &sides)?;
        let mut below = self.amounts(m, &sides)?;
        let mut matrix = self.amounts(m, arrays.matrix)?;
        let mut offsets = self.optional("matrix.offsets");
        for (p, r) in (0_u64..).zip(regions.iter()) {
            let whole = r.is_split();
            if r.children == 0 || !(whole || counts) {
                continue;
            }
            let mut parent = [Wide::default(); 3];
            let mut sum = [Wide::default(); 3];
            for (total, a) in parent.iter_mut().zip(&mut above) {
                *total = a.wide(p)?;
            }
            for c in r.children() {
                for (total, a) in sum.iter_mut().zip(&mut below) {
                    *total = total.plus(a.wide(c.into())?);
                }
            }
            let mut joined = Wide::default();
            if let Some(o) = &mut offsets {
                for e in o.get(p)?..o.get(p + 1)? {
                    for a in &mut matrix {
                        joined = joined.plus(a.wide(e)?);
                    }
                }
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
                let inside = if arrays.crossing.len() == 1 {
                    t[0].plus(t[0])
                } else {
                    t[0]
                };
                inside.plus(t[side])
            };
            let mut volumes = 1..=arrays.crossing.len();
            let volumes = volumes.all(|s| holds(ends(&parent, s), ends(&sum, s)));
            let matrix = full && r.children <= MAX_RANKS;
            if !volumes || (matrix && !holds(parent[0], sum[0].plus(joined))) {
                return Err(malformed(format!(
                    "measure {}: the children of region {p} do not add up to it",
                    m.name
                )));
            }
        }
        Ok(())
    }

    /// The rows of `m`: those of a region against what crosses its edge, and against the
    /// outer rows of its children. For the `main` measure, `regions.partner` too.
    fn check_siblings(
        &self,
        m: &Measure,
        main: bool,
        regions: &NodeArray<Region>,
        joined: &mut NodeArray<Joined>,
        room: &mut NodeArray<[u64; 2]>,
        arrays: &Arrays,
    ) -> Result<(), EgmapError> {
        let counts = matches!(m.kind, MeasureKind::Pairs | MeasureKind::Events);
        let mut offsets = self.array("matrix.offsets")?;
        let mut pairs = self.array("matrix.pairs")?;
        let mut matrix = self.amounts(m, arrays.matrix)?;
        let mut starts = self.array("outer.offsets")?;
        let mut named = self.array("outer.regions")?;
        let mut outer = self.amounts(m, arrays.outer)?;
        let mut around = self.amounts(m, arrays.crossing)?;
        let mut partners = self.array("regions.partner")?;
        let last = arrays.crossing.len() - 1;
        // For each region and direction, its amounts to the regions that its rows name less
        // those of its children to them, each times a number of that region, modulo a prime:
        // 0 when they are the same region by region.
        room.fill([0; 2]);
        for (p, r) in (0_u64..).zip(regions.iter()) {
            let ranked = r.children <= MAX_RANKS;
            for child in 0..usize_of(r.children).min(joined.len()) {
                joined[child] = Joined::default();
            }
            for e in offsets.get(p)?..offsets.get(p + 1)? {
                let pair = pairs.id(e)?;
                let (i, j) = ((pair >> 16) - 1, (pair & 0xFFFF) - 1);
                let mut both = Wide::default();
                for (side, a) in matrix.iter_mut().enumerate() {
                    let amount = a.wide(e)?;
                    both = both.plus(amount);
                    // What leaves the one enters the other.
                    for (child, mate, side) in [(i, j, side), (j, i, last - side)] {
                        let sum = &mut joined[usize_of(child)].crossing[side];
                        *sum = sum.plus(amount);
                        let (child, mate) = (r.child + child, r.child + mate);
                        let own = &mut room[usize_of(child)][side];
                        *own = added(*own, weighed(amount, mate));
                    }
                }
                // The siblings of a child come in the order of their ids: the first of
                // equals stays.
                for (child, mate) in [(i, j), (j, i)] {
                    let child = &mut joined[usize_of(child)];
                    if child.partner == 0 || both.above(child.most) {
                        (child.most, child.partner) = (both, r.child + mate);
                    }
                }
            }
            for (rank, c) in r.children().enumerate() {
                let row = if ranked {
                    joined[rank]
                } else {
                    Joined::default()
                };
                let mut crossing = row.crossing;
                for e in starts.get(c.into())?..starts.get(u64::from(c) + 1)? {
                    let g = named.id(e)?;
                    for (side, a) in outer.iter_mut().enumerate() {
                        let amount = a.wide(e)?;
                        crossing[side] = crossing[side].plus(amount);
                        let amount = weighed(amount, g);
                        let own = &mut room[usize_of(c)][side];
                        *own = added(*own, amount);
                        let above = &mut room[index(p)][side];
                        *above = added(*above, PRIME - amount);
                    }
                }
                let whole = whole_rows(&regions[usize_of(c)], regions);
                for (a, &named) in around.iter_mut().zip(&crossing) {
                    let all = a.wide(c.into())?;
                    if (whole && all != named) || (counts && named.above(all)) {
                        return Err(malformed(format!(
                            "measure {}: the rows of region {c} are not what crosses its edge",
                            m.name
                        )));
                    }
                }
                if main && ranked && partners.id(c.into())? != row.partner {
                    return Err(malformed(format!(
                        "region {c} has another partner than the matrix gives"
                    )));
                }
            }
        }
        for (i, (r, rest)) in regions.iter().zip(room.iter()).enumerate() {
            let ranked = regions[usize_of(r.parent)].children <= MAX_RANKS;
            if r.children > 0 && r.is_split() && ranked && *rest != [0; 2] {
                return Err(malformed(format!(
                    "measure {}: the outer rows of the children of region {i} do not add up to \
                     its amounts",
                    m.name
                )));
            }
        }
        Ok(())
    }
}
