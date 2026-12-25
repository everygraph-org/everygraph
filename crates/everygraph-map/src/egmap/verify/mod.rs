// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The whole-file check (§ 2.4): every tile and every chunk, the rules of the arrays
//! (§ 5.3 to § 5.6), what ties tiles to the arrays and to each other (§ 3.6), and the
//! census. It reads each array forwards, so it inflates each chunk a bounded number of
//! times whatever its values say.

mod layers;
mod measures;
mod regions;

use measures::{Joined, MAX_RANKS};

use everygraph_core::rng::mix64;
use everygraph_core::{
    ByteSource, Memory, MemoryKind, NodeArray, Reservation, index, usize_of, widen,
};

use super::census::{Census, CensusReport};
use super::metadata::{LayoutKind, Measure, MeasureKind};
use super::read::{ArrayReader, MapReader};
use super::sections::Section;
use super::tile::{Region as Drawn, covers, inside};
use super::write::MapInfo;
use super::{EgmapError, Tile, malformed};

/// What the check keeps of a region: its row of the region table, and its disc, colour
/// and `zmin` from the first tile that draws it.
#[derive(Clone, Copy, Debug, Default)]
struct Region {
    nodes: u64,
    /// The nodes of its children.
    held: u64,
    /// The first map position of its nodes; 0 in a summary map.
    first: u64,
    parent: u32,
    children: u32,
    /// Of radius 0 when no tile draws the region.
    disc: (f32, f32, f32),
    kind: u8,
    depth: u8,
    colour: u8,
    zmin: u8,
}

impl Region {
    fn drawn(&self) -> bool {
        self.disc.2 > 0.0
    }

    /// The map positions of its nodes that no child holds (§ 5.5).
    fn own(&self) -> std::ops::Range<u64> {
        self.first + self.held..self.first + self.nodes
    }
}

/// One bit per map position.
#[derive(Debug)]
struct Bits(NodeArray<u64>);

impl Bits {
    fn set(&mut self, i: u64) {
        self.0[index(i / 64)] |= 1 << (i % 64);
    }

    fn get(&self, i: u64) -> bool {
        self.0[index(i / 64)] >> (i % 64) & 1 == 1
    }

    /// How many bits of `range` are set.
    fn ones(&self, range: std::ops::Range<u64>) -> u64 {
        if range.is_empty() {
            return 0;
        }
        let (first, last) = (range.start / 64, (range.end - 1) / 64);
        let mut count = 0;
        for w in first..=last {
            let mut word = self.0[index(w)];
            if w == first {
                word &= u64::MAX << (range.start % 64);
            }
            if w == last {
                word &= u64::MAX >> (63 - (range.end - 1) % 64);
            }
            count += u64::from(word.count_ones());
        }
        count
    }
}

/// The most arrays that the check reads side by side, each through a cache of one chunk.
const READERS: u64 = 10;

/// What the check keeps: 80 bytes per region, and 36 bytes and a bit per node, the
/// census's 32 of each included; 128 bytes for each child that one parent may have in the
/// matrix; and the chunks of the arrays that it reads side by side.
struct Dense {
    census: Census,
    regions: NodeArray<Region>,
    /// The map position of each node.
    position: NodeArray<u32>,
    bits: Bits,
    joined: NodeArray<Joined>,
    _chunks: Reservation,
}

impl Dense {
    /// Reserves all of it, known from the tables of arrays alone: a budget below it is
    /// refused with the whole size.
    fn new(memory: &Memory, info: &MapInfo, sections: &[Section]) -> Result<Self, EgmapError> {
        const PURPOSE: &str = "the check of a map";
        let words = info.nodes.div_ceil(64);
        let matrix = sections.iter().any(|s| s.name == "matrix.pairs");
        let children = info.regions.min(if matrix { MAX_RANKS.into() } else { 0 });
        let chunk = sections.iter().map(|s| widen(s.chunk_bytes(0))).max();
        let chunks = READERS * chunk.unwrap_or(0);
        let round = memory.pages().rounding();
        // The counts are below 2^32 (§ 1).
        let sizes = [
            NodeArray::<Region>::bytes_for(info.regions),
            NodeArray::<u32>::bytes_for(info.nodes),
            NodeArray::<u64>::bytes_for(words),
            NodeArray::<Joined>::bytes_for(children),
        ];
        let own: u64 = sizes.iter().flatten().map(|&b| round.block(b)).sum();
        let all = own + Census::bytes(info, round) + chunks;
        let reserve = |bytes| {
            memory
                .reserve(PURPOSE, MemoryKind::Anonymous, bytes)
                .map_err(|e| EgmapError::Memory(e.into()))
        };
        drop(reserve(all)?);
        let (regions, nodes) = (index(info.regions), index(info.nodes));
        Ok(Self {
            census: Census::new(memory, info)?,
            regions: NodeArray::try_from_fn(memory, PURPOSE, regions, |_| Region::default())?,
            position: NodeArray::try_from_fn(memory, PURPOSE, nodes, |_| 0)?,
            bits: Bits(NodeArray::try_from_fn(
                memory,
                PURPOSE,
                index(words),
                |_| 0,
            )?),
            joined: NodeArray::try_from_fn(memory, PURPOSE, index(children), |_| {
                Joined::default()
            })?,
            _chunks: reserve(chunks)?,
        })
    }
}

impl<S: ByteSource> MapReader<S> {
    /// Reads all of the file and checks every rule a reader can (§ 2.4); gives the
    /// census of the whole pyramid (§ 6), whose faults are not errors of the format.
    ///
    /// A map that passes is whole and agrees with itself where § 2.4 says so; it need not
    /// be true. Nothing here has seen the graph: what the metadata claims of it, the
    /// amounts of the measures and the values of the layers are the writer's. § 2.4 lists
    /// what the arrays of a file may still say against one another, among them the
    /// statistics of a layer's regions that have no children, and every `region.m2`.
    ///
    /// Through `memory`, before it reads the first tile, it reserves 80 bytes per region,
    /// 36 bytes and a bit per node, 128 bytes for each of at most 65,535 regions in a map
    /// with a matrix, and ten times the largest chunk of an array. Beside that it holds
    /// one tile or chunk as it decodes, and a leaf directory of each level: at most
    /// 32 MiB (§ 9). It reads the tiles twice.
    ///
    /// # Errors
    ///
    /// The first error of [`for_each_tile`](Self::for_each_tile) or
    /// [`chunk`](Self::chunk); [`EgmapError::Malformed`] for a broken rule;
    /// [`EgmapError::Memory`] if the budget refuses its memory, with the size it needs.
    pub fn verify(&self, memory: &Memory) -> Result<CensusReport, EgmapError> {
        let info = self.info();
        let full = info.summary == 0;
        let mut dense = Dense::new(memory, &info, self.sections())?;
        self.check_regions(&mut dense.regions)?;
        if full && info.nodes > 0 {
            self.check_order(&mut dense)?;
        }
        let Dense {
            mut census,
            mut regions,
            position,
            mut bits,
            mut joined,
            _chunks,
        } = dense;
        let nested = self.metadata().source.layout == LayoutKind::NestedDiscs;
        self.for_each_tile(|t| {
            census.add(&t)?;
            t.regions.iter().try_for_each(|g| see(&mut regions, g))
        })?;
        check_family(&regions, nested)?;
        self.for_each_tile(|t| {
            if nested {
                check_cover(&t, &regions)?;
            } else if t.cover != 0 {
                return Err(malformed(
                    "a tile names a covering region, and the layout is not of nested discs",
                ));
            }
            for v in &t.nodes {
                let g = &regions[usize_of(v.region)];
                if !g.own().contains(&u64::from(position[usize_of(v.id)])) {
                    return Err(malformed(format!(
                        "node {} is not at a map position of its region",
                        v.id
                    )));
                }
                if g.drawn()
                    && (v.colour != g.colour
                        || v.zmin < g.zmin
                        || (nested && !inside((v.x, v.y, v.r), g.disc)))
                {
                    return Err(malformed(format!(
                        "node {} disagrees with its region (colour, zmin or disc)",
                        v.id
                    )));
                }
            }
            Ok(())
        })?;
        for s in self.sections() {
            if s.count == 0 {
                self.check_empty(s)?;
            }
            for i in 0..s.chunks() {
                self.chunk(s, i)?;
            }
        }
        self.check_arrays(&regions)?;
        self.check_measures(&regions, &mut joined)?;
        self.check_layers(&regions, &mut bits)?;
        let report = census.finish(self.zooms().1);
        if report.inconsistent > 0 {
            return Err(malformed(format!(
                "{} entities or labels have two different records in two tiles",
                report.inconsistent
            )));
        }
        Ok(report)
    }

    /// The array `name`, which the open found or which is optional.
    fn optional(&self, name: &str) -> Option<ArrayReader<'_, S>> {
        self.section(name).map(|s| ArrayReader::new(self, s))
    }

    fn array(&self, name: &str) -> Result<ArrayReader<'_, S>, EgmapError> {
        self.optional(name)
            .ok_or_else(|| malformed(format!("no array {name}")))
    }

    /// The rules of § 5.3 on the arrays of nodes, links and pairs of siblings.
    fn check_arrays(&self, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        let info = self.info();
        if let Some(mut a) = self.optional("positions") {
            for i in 0..a.count() {
                let v = f32::from_bits(a.id(i)?);
                if !(0.0..=1.0).contains(&v) {
                    return Err(malformed("a position outside the unit square"));
                }
            }
        }
        if let Some(mut a) = self.optional("nodes.graph") {
            let mut least = 0;
            for i in 0..a.count() {
                let v = a.get(i)?;
                if v < least || v >= self.metadata().source.nodes {
                    return Err(malformed(
                        "nodes.graph does not increase below the nodes of the graph",
                    ));
                }
                least = v + 1;
            }
        }
        self.check_lists("adjacency", info.nodes, "targets", |u, prev, v| {
            v < info.nodes && v != u && prev.is_none_or(|p| p < v)
        })?;
        self.check_links()?;
        self.check_lists("matrix", info.regions, "pairs", |p, prev, pair| {
            let (i, j) = (pair >> 16, pair & 0xFFFF);
            let children = u64::from(regions[index(p)].children);
            let ranked = j <= children && children <= MAX_RANKS.into();
            1 <= i && i < j && ranked && prev.is_none_or(|q| q < pair)
        })
    }

    /// Every link is in the lists of both its ends, and both say the same of it: its
    /// direction and its amounts (§ 5.3).
    fn check_links(&self) -> Result<(), EgmapError> {
        let (Some(offsets), Some(targets)) = (
            self.section("adjacency.offsets"),
            self.section("adjacency.targets"),
        ) else {
            return Ok(());
        };
        let turned = |d: u8| d >> 1 | (d & 1) << 1;
        let same = |b: u8| b;
        if !self.mirrored(offsets, targets, None, same)? {
            return Err(malformed("adjacency.targets is not symmetric"));
        }
        if let Some(mut dir) = self.optional("adjacency.dir") {
            for i in 0..dir.count() {
                if !(1..=3).contains(&dir.get(i)?) {
                    return Err(malformed("adjacency.dir: a link of no direction"));
                }
            }
        }
        if let Some(dir) = self.section("adjacency.dir")
            && !self.mirrored(offsets, targets, Some((dir, dir)), turned)?
        {
            return Err(malformed(
                "adjacency.dir: a link has another direction from its two ends",
            ));
        }
        for m in &self.metadata().measures {
            let of = |array| self.section(&format!("measures.{}.{array}", m.name));
            // Each optional array has a mirror: itself, or that of the other direction.
            let (one, other) = if self.metadata().source.directed {
                (of("links.out"), of("links.in"))
            } else {
                (of("links"), of("links"))
            };
            if let (Some(_), Some(pair)) = (m.kind.element(), one.zip(other))
                && !self.mirrored(offsets, targets, Some(pair), same)?
            {
                return Err(malformed(format!(
                    "measure {}: a link has other amounts from its two ends",
                    m.name
                )));
            }
            self.check_directions(m)?;
        }
        Ok(())
    }

    /// The amounts of the links of `m` are of the pairs that `adjacency.dir` says there
    /// are, or that an undirected graph has (§ 5.3).
    fn check_directions(&self, m: &Measure) -> Result<(), EgmapError> {
        if m.kind.element().is_none() {
            return Ok(());
        }
        let mut dir = self.optional("adjacency.dir");
        // `links.in` is `links.out` from the other end, as `adjacency.dir` is there.
        for array in ["links", "links.out"] {
            let Some(mut links) = self.optional(&format!("measures.{}.{array}", m.name)) else {
                continue;
            };
            if array == "links.out" && dir.is_none() {
                continue;
            }
            let counted = m.kind == MeasureKind::Events;
            for i in 0..links.count() {
                let there = match &mut dir {
                    Some(dir) => dir.get(i)? & 1 != 0,
                    None => true,
                };
                let none = is_zero(links.bytes(i)?);
                if if there { none && counted } else { !none } {
                    return Err(malformed(format!(
                        "measure {}: {array} has an amount of no pair, or a pair of no event",
                        m.name
                    )));
                }
            }
        }
        Ok(())
    }

    /// Whether every entry (u, v) of the adjacency has its (v, u), whose value in the
    /// second array of `values`, each byte of it `turned`, is that of (u, v) in the first.
    ///
    /// One pass: the sum of h1(u)·h2(v)·h3(value) over the entries equals that of
    /// h1(v)·h2(u)·h3(value from the other end). The mixes are fixed, so a file crafted
    /// against them can pass (§ 5.3).
    fn mirrored(
        &self,
        offsets: &Section,
        targets: &Section,
        values: Option<(&Section, &Section)>,
        turned: impl Fn(u8) -> u8,
    ) -> Result<bool, EgmapError> {
        let mut offsets = ArrayReader::new(self, offsets);
        let mut targets = ArrayReader::new(self, targets);
        let mut values =
            values.map(|(a, b)| (ArrayReader::new(self, a), ArrayReader::new(self, b)));
        let (mut a, mut b) = (0_u64, 0_u64);
        let mut i = 0;
        for u in 0..self.info().nodes {
            let end = offsets.get(u + 1)?;
            while i < end {
                let v = targets.get(i)?;
                let (mut here, mut there) = (1, 1);
                if let Some((one, other)) = &mut values {
                    here = mix_bytes(one.bytes(i)?, |b| b);
                    there = mix_bytes(other.bytes(i)?, &turned);
                }
                let way = |u, v, h: u64| mix(u, 1).wrapping_mul(mix(v, 2)).wrapping_mul(h | 1);
                a = a.wrapping_add(way(u, v, here));
                b = b.wrapping_add(way(v, u, there));
                i += 1;
            }
        }
        Ok(a == b)
    }

    /// Checks `<group>.offsets` (`rows + 1` values from 0, not decreasing, ending at the
    /// length of `<group>.<values>`) and each row's values against
    /// `ok(row, previous, value)`.
    fn check_lists(
        &self,
        group: &str,
        rows: u64,
        values: &str,
        mut ok: impl FnMut(u64, Option<u64>, u64) -> bool,
    ) -> Result<(), EgmapError> {
        let (Some(mut o), Some(mut v)) = (
            self.optional(&format!("{group}.offsets")),
            self.optional(&format!("{group}.{values}")),
        ) else {
            return Ok(());
        };
        let mut start = o.get(0)?;
        if start != 0 {
            return Err(malformed(format!("{group}.offsets does not start at 0")));
        }
        for row in 0..rows {
            let end = o.get(row + 1)?;
            if end < start || end > v.count() {
                return Err(malformed(format!("{group}.offsets decreases or overruns")));
            }
            let mut prev = None;
            for i in start..end {
                let x = v.get(i)?;
                if !ok(row, prev, x) {
                    return Err(malformed(format!(
                        "{group}: row {row} breaks a rule of § 5.3"
                    )));
                }
                prev = Some(x);
            }
            start = end;
        }
        if start != v.count() {
            return Err(malformed(format!(
                "{group}.offsets does not end at the last value"
            )));
        }
        Ok(())
    }
}

/// Compares a tile's record of a region with the region table, and keeps the first.
fn see(regions: &mut NodeArray<Region>, g: &Drawn) -> Result<(), EgmapError> {
    let r = &mut regions[usize_of(g.id)];
    if r.nodes != g.nodes || r.kind != g.kind.code() {
        return Err(malformed(format!(
            "region {} has another count or kind in a tile",
            g.id
        )));
    }
    if !r.drawn() {
        (r.disc, r.colour, r.zmin) = ((g.x, g.y, g.r), g.colour, g.zmin);
    }
    Ok(())
}

/// Each region against its parent, where tiles draw both (§ 3.6).
fn check_family(regions: &NodeArray<Region>, nested: bool) -> Result<(), EgmapError> {
    for (i, r) in regions.iter().enumerate().skip(1) {
        let p = &regions[usize_of(r.parent)];
        if r.parent != 0
            && r.drawn()
            && p.drawn()
            && (r.colour != p.colour || r.zmin < p.zmin || (nested && !inside(r.disc, p.disc)))
        {
            return Err(malformed(format!(
                "region {i} disagrees with its parent (colour, zmin or disc)"
            )));
        }
    }
    Ok(())
}

/// The tie of a tile's covering region to the tree (§ 3.6): every entity of the tile lies
/// under it, it covers the tile, and no region between them does.
fn check_cover(t: &Tile, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
    let c = t.cover;
    let covers_tile = |g: u32| {
        let r = &regions[usize_of(g)];
        r.drawn() && covers(r.disc.0, r.disc.1, r.disc.2, t.z, t.x, t.y)
    };
    let bad = || {
        malformed(format!(
            "tile {}/{}/{}: its covering region is not the deepest one over its entities",
            t.z, t.x, t.y
        ))
    };
    let k = &regions[usize_of(c)];
    if c != 0 && k.drawn() && (!covers_tile(c) || k.zmin > t.z) {
        return Err(bad());
    }
    // A node lies in its region, which can cover the tile; a region of the tile does not.
    let starts = t.regions.iter().map(|g| regions[usize_of(g.id)].parent);
    for start in starts.chain(t.nodes.iter().map(|v| v.region)) {
        let mut x = start;
        // The way up ends at the root: a parent's id is below its child's.
        while x != c {
            if x == 0 || covers_tile(x) {
                return Err(bad());
            }
            x = regions[usize_of(x)].parent;
        }
    }
    Ok(())
}

/// `SplitMix64`'s finalizer of `x` under the key `k`.
fn mix(x: u64, k: u64) -> u64 {
    mix64(x ^ k.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

fn mix_bytes(bytes: &[u8], turned: impl Fn(u8) -> u8) -> u64 {
    bytes.chunks(8).fold(3, |h, part| {
        let mut word = [0; 8];
        word.iter_mut().zip(part).for_each(|(w, &b)| *w = turned(b));
        mix(u64::from_le_bytes(word), h)
    })
}

/// Whether every byte is zero: the value 0 of any type.
fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

// The figures of the docs of `verify`; the second is less where a `u64` has 4 bytes of
// alignment.
const _: () = assert!(size_of::<Region>() == 48 && size_of::<Joined>() <= 128);
