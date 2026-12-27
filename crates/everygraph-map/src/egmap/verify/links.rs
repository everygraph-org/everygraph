// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of the links between nodes and of the rows between regions (§ 5.3), but for
//! their amounts between regions.

use everygraph_core::{ByteSource, NodeArray, index, usize_of};

use super::super::metadata::MeasureKind;
use super::super::read::MapReader;
use super::super::{EgmapError, malformed};
use super::measures::MAX_RANKS;
use super::{Region, digest, is_zero, mix};

impl<S: ByteSource> MapReader<S> {
    /// The arrays of the links: each list, and that both ends of a link say the same of it,
    /// its direction and its amounts.
    pub(super) fn check_links(&self) -> Result<(), EgmapError> {
        let info = self.info();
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
        let mut loops = 0;
        if let Some(mut a) = self.optional("adjacency.loops") {
            let mut least = 0;
            loops = a.count();
            for i in 0..loops {
                let v = a.get(i)?;
                if v < least || v >= info.nodes {
                    return Err(malformed(
                        "adjacency.loops does not increase below the nodes",
                    ));
                }
                least = v + 1;
            }
        }
        let same = |b: u8| b;
        if !self.mirrored(None, same)? {
            return Err(malformed("adjacency.targets is not symmetric"));
        }
        // The pairs of the links, each from its two ends.
        let mut pairs = 0_u64;
        if let Some(mut dir) = self.optional("adjacency.dir") {
            for i in 0..dir.count() {
                let d = dir.get(i)?;
                if !(1..=3).contains(&d) {
                    return Err(malformed("adjacency.dir: a link of no direction"));
                }
                pairs += u64::from(d.count_ones());
            }
            let turned = |d: u8| d >> 1 | (d & 1) << 1;
            if !self.mirrored(Some(["adjacency.dir"; 2]), turned)? {
                return Err(malformed(
                    "adjacency.dir: a link has another direction from its two ends",
                ));
            }
        } else {
            pairs = self.array("adjacency.targets")?.count();
        }
        if u128::from(pairs) + 2 * u128::from(loops) != 2 * u128::from(info.edges) {
            return Err(malformed(
                "the links and the loops are not the pairs of the map",
            ));
        }
        self.check_amounts()
    }

    /// The amounts of the links, of the main measure: the same from both ends, and of the
    /// pairs that `adjacency.dir` says there are, or that an undirected graph has.
    fn check_amounts(&self) -> Result<(), EgmapError> {
        let main = self.metadata().measures.first();
        let Some(m) = main.filter(|m| m.kind.element().is_some()) else {
            return Ok(());
        };
        // `links.in` is `links.out` from the other end, as `adjacency.dir` is there.
        let ends = if self.metadata().source.directed {
            ["links.out", "links.in"]
        } else {
            ["links"; 2]
        };
        let ends = ends.map(|a| format!("measures.{}.{a}", m.name));
        let Some(mut links) = self.optional(&ends[0]) else {
            return Ok(());
        };
        if !self.mirrored(Some([&ends[0], &ends[1]]), |b| b)? {
            return Err(malformed(format!(
                "measure {}: a link has other amounts from its two ends",
                m.name
            )));
        }
        let mut dir = self.optional("adjacency.dir");
        let counted = m.kind == MeasureKind::Events;
        for i in 0..links.count() {
            let there = match &mut dir {
                Some(dir) => dir.get(i)? & 1 != 0,
                None => true,
            };
            let none = is_zero(links.bytes(i)?);
            if if there { none && counted } else { !none } {
                return Err(malformed(format!(
                    "{} has an amount of no pair, or a pair of no event",
                    ends[0]
                )));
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
        values: Option<[&str; 2]>,
        turned: impl Fn(u8) -> u8,
    ) -> Result<bool, EgmapError> {
        let mut offsets = self.array("adjacency.offsets")?;
        let mut targets = self.array("adjacency.targets")?;
        let mut values = match values {
            Some([one, other]) => Some((self.array(one)?, self.array(other)?)),
            None => None,
        };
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

    /// The rows that name the regions that pairs join to a region: its siblings in the
    /// matrix, and those of the regions around it in its outer row.
    pub(super) fn check_rows(&self, regions: &NodeArray<Region>) -> Result<(), EgmapError> {
        let count = self.info().regions;
        self.check_lists("matrix", count, "pairs", |p, prev, pair| {
            let (i, j) = (pair >> 16, pair & 0xFFFF);
            let children = regions[index(p)].children;
            let ranked = j <= children.into() && children <= MAX_RANKS;
            1 <= i && i < j && ranked && prev.is_none_or(|q| q < pair)
        })?;
        // The regions around the region of the row, itself the first: at most 256.
        let mut way: Vec<u32> = Vec::new();
        self.check_lists("outer", count, "regions", |row, prev, g| {
            if way.first().is_none_or(|&r| u64::from(r) != row) {
                way.clear();
                let mut r = u32::try_from(row).unwrap_or(0);
                while r != 0 {
                    way.push(r);
                    r = regions[usize_of(r)].parent;
                }
            }
            let Some(other) = regions.get(index(g)) else {
                return false;
            };
            // The region around the row's at the depth of `g`, above the row's own depth.
            let up = way.len().checked_sub(usize::from(other.depth));
            let sibling = up.filter(|&up| up > 0).and_then(|up| way.get(up));
            sibling
                .is_some_and(|&s| u64::from(s) != g && regions[usize_of(s)].parent == other.parent)
                && prev.is_none_or(|q| q < g)
        })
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

fn mix_bytes(bytes: &[u8], turned: impl Fn(u8) -> u8) -> u64 {
    let mut words = [0_u64; 4];
    for (word, part) in words.iter_mut().zip(bytes.chunks(8)) {
        let mut raw = [0; 8];
        raw.iter_mut().zip(part).for_each(|(w, &b)| *w = turned(b));
        *word = u64::from_le_bytes(raw);
    }
    digest(&words[..bytes.len().div_ceil(8)])
}
