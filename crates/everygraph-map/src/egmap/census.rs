// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Zoom consistency (§ 6): the census that counts what breaks § 3 in a set of tiles.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use everygraph_core::{Memory, NodeArray, Rounding, index, usize_of};

use super::geometry::size;
use super::{EgmapError, MapInfo, Tile, ZoomRule, invalid};

/// What a [`Census`] found (§ 6). Each count is of entities or of lines of labels, not of
/// tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CensusReport {
    /// Tiles given.
    pub tiles: u64,
    /// Distinct regions and nodes seen.
    pub entities: u64,
    /// Entities seen at a zoom, not at a deeper one, then seen again.
    pub popping: u64,
    /// Entities not seen at the deepest zoom.
    pub vanished: u64,
    /// Entities first seen after their `zmin`.
    pub late: u64,
    /// Entities, or lines of a region's label, whose record differs between two tiles.
    pub inconsistent: u64,
    /// Distinct lines of regions' labels seen.
    pub labels: u64,
    /// Lines seen at a zoom, not at a deeper one, then seen again.
    pub label_popping: u64,
    /// Lines not seen at every zoom from their first until the region's radius is that at
    /// which its label goes off.
    pub label_cut: u64,
}

/// What the tiles so far said of an entity, or of a line of a region's label.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    /// Of the first record seen.
    fingerprint: u64,
    /// The zooms it was seen at, a bit each.
    zooms: u32,
    /// The zooms at which it should be: from the one up to, not including, the other.
    from: u8,
    to: u8,
    differs: bool,
}

impl Seen {
    /// Takes one more record, at zoom `z`.
    fn see(&mut self, z: u8, fingerprint: u64, zooms: std::ops::Range<u8>) {
        if self.zooms == 0 {
            (self.fingerprint, self.from, self.to) = (fingerprint, zooms.start, zooms.end);
        }
        self.zooms |= 1 << z;
        self.differs |= self.fingerprint != fingerprint;
    }
}

/// A region, then the lines of its label from the top down.
type OfRegion = [Seen; 4];

/// Whether a zoom between two of `zooms`, which are not none, is missing.
fn gaps(zooms: u32) -> bool {
    let run = zooms >> zooms.trailing_zeros();
    run & (run + 1) != 0
}

/// Counts the zoom-consistency faults of a set of tiles: a whole pyramid, or the
/// tiles of a scripted dive. It keeps 64 bytes per region and 16 per node of the map.
#[derive(Debug)]
pub struct Census {
    info: MapInfo,
    /// The radius in pixels at which a region's label goes off.
    off: f64,
    regions: NodeArray<OfRegion>,
    nodes: NodeArray<Seen>,
    tiles: u64,
}

// The figures of the docs of `Census` and of `MapReader::verify`.
const _: () = assert!(size_of::<OfRegion>() == 64 && size_of::<Seen>() == 16);

fn fingerprint(words: &[u64]) -> u64 {
    let mut h = DefaultHasher::new();
    for &w in words {
        h.write_u64(w);
    }
    h.finish()
}

fn text(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(s.as_bytes());
    h.finish()
}

impl Census {
    /// The bytes that a census of a map of `info` reserves.
    pub(super) fn bytes(info: &MapInfo, round: Rounding) -> u64 {
        let sizes = [
            NodeArray::<OfRegion>::bytes_for(info.regions),
            NodeArray::<Seen>::bytes_for(info.nodes),
        ];
        sizes.iter().flatten().map(|&b| round.block(b)).sum()
    }

    /// An empty census of a map of `info`, whose tiles were built with `zoom`.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] for more regions or nodes than a map has;
    /// [`EgmapError::Memory`] if the budget refuses its memory.
    pub fn new(memory: &Memory, info: &MapInfo, zoom: &ZoomRule) -> Result<Self, EgmapError> {
        const PURPOSE: &str = "map census";
        if let Some(what) = info.too_many() {
            return Err(invalid(what));
        }
        let (regions, nodes) = (index(info.regions), index(info.nodes));
        Ok(Self {
            info: *info,
            off: zoom.label_off_px,
            regions: NodeArray::try_from_fn(memory, PURPOSE, regions, |_| OfRegion::default())?,
            nodes: NodeArray::try_from_fn(memory, PURPOSE, nodes, |_| Seen::default())?,
            tiles: 0,
        })
    }

    /// Adds the entities and lines of `tile`, which must have passed the checks of
    /// [`Tile::decode`].
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] for a tile that is not of the map.
    pub fn add(&mut self, tile: &Tile) -> Result<(), EgmapError> {
        if let Some(what) = self.info.refuses(tile) {
            return Err(invalid(what));
        }
        self.tiles += 1;
        let z = tile.z;
        for g in &tile.regions {
            let f = fingerprint(&[
                u64::from(g.x.to_bits()),
                u64::from(g.y.to_bits()),
                u64::from(g.r.to_bits()),
                g.nodes,
                u64::from(g.kind.code()),
                u64::from(g.colour),
                u64::from(g.depth),
                u64::from(g.zmin),
                u64::from(g.z_top.unwrap_or(u8::MAX)),
            ]);
            self.regions[usize_of(g.id)][0].see(z, f, g.zmin..u8::MAX);
        }
        for v in &tile.nodes {
            let f = fingerprint(&[
                u64::from(v.region),
                u64::from(v.x.to_bits()),
                u64::from(v.y.to_bits()),
                u64::from(v.r.to_bits()),
                text(&tile.strings[usize_of(v.name)]),
                v.degree,
                u64::from(v.colour),
                u64::from(v.zmin),
                u64::from(v.z_on.unwrap_or(u8::MAX)),
            ]);
            self.nodes[usize_of(v.id)].see(z, f, v.zmin..u8::MAX);
        }
        for lines in tile.lines.chunk_by(|a, b| a.region == b.region) {
            let g = &tile.regions[usize_of(lines[0].region)];
            let seen = &mut self.regions[usize_of(g.id)][1..];
            for (line, seen) in lines.iter().zip(seen) {
                let words = [text(&tile.strings[usize_of(line.text)]), line.z_on.into()];
                seen.see(z, fingerprint(&words), line.z_on..size(g.r, self.off));
            }
        }
        Ok(())
    }

    /// Counts the faults of everything added, for a pyramid of zooms 0 to `zmax`.
    #[must_use]
    pub fn finish(self, zmax: u8) -> CensusReport {
        let mut report = CensusReport {
            tiles: self.tiles,
            ..CensusReport::default()
        };
        let mut entity = |s: &Seen| {
            if s.zooms != 0 {
                report.entities += 1;
                report.popping += u64::from(gaps(s.zooms));
                report.vanished += u64::from(s.zooms & (1 << zmax) == 0);
                report.late += u64::from(s.zooms.trailing_zeros() > u32::from(s.from));
                report.inconsistent += u64::from(s.differs);
            }
        };
        self.nodes.iter().for_each(&mut entity);
        self.regions.iter().for_each(|g| entity(&g[0]));
        for s in self.regions.iter().flat_map(|g| &g[1..]) {
            if s.zooms != 0 {
                report.labels += 1;
                report.label_popping += u64::from(gaps(s.zooms));
                let want = (s.from..s.to.min(zmax + 1)).fold(0, |bits, z| bits | 1 << z);
                report.label_cut += u64::from(s.zooms != want);
                report.inconsistent += u64::from(s.differs);
            }
        }
        report
    }
}
