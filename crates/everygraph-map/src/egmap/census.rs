// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Zoom consistency (§ 6): the census that counts what breaks § 3 in a set of tiles.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use everygraph_core::{Memory, NodeArray, Rounding, index, usize_of};

use super::{EgmapError, MapInfo, Tile, invalid};

/// What a [`Census`] found (§ 6). Each count is of entities or labels, not of tiles.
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
    /// Entities or labels whose record differs between two tiles.
    pub inconsistent: u64,
    /// Distinct labels seen.
    pub labels: u64,
    /// Labels seen at a zoom, not at a deeper one, then seen again.
    pub label_popping: u64,
    /// Labels not seen at every zoom of their interval, up to the deepest zoom.
    pub label_cut: u64,
}

/// What the tiles so far said of an entity (0) and of its label (1).
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    /// Of the first record seen.
    fingerprint: [u64; 2],
    /// The zooms it was seen at, a bit each.
    zooms: [u32; 2],
    differs: [bool; 2],
    zmin: u8,
    z_on: u8,
    z_off: u8,
}

const ENTITY: usize = 0;
const LABEL: usize = 1;

impl Seen {
    /// Takes one more record of `what`; gives whether it is the first.
    fn see(&mut self, what: usize, z: u8, fingerprint: u64) -> bool {
        let first = self.zooms[what] == 0;
        if first {
            self.fingerprint[what] = fingerprint;
        }
        self.zooms[what] |= 1 << z;
        self.differs[what] |= self.fingerprint[what] != fingerprint;
        first
    }
}

/// Whether a zoom between two of `zooms`, which are not none, is missing.
fn gaps(zooms: u32) -> bool {
    let run = zooms >> zooms.trailing_zeros();
    run & (run + 1) != 0
}

/// Counts the zoom-consistency faults of a set of tiles: a whole pyramid, or the
/// tiles of a scripted dive. It keeps 32 bytes per region and per node of the map.
#[derive(Debug)]
pub struct Census {
    info: MapInfo,
    regions: NodeArray<Seen>,
    nodes: NodeArray<Seen>,
    tiles: u64,
}

// The figure of the docs of `Census` and of `MapReader::verify`.
const _: () = assert!(size_of::<Seen>() == 32);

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
        [info.regions, info.nodes]
            .into_iter()
            .flat_map(NodeArray::<Seen>::bytes_for)
            .map(|b| round.block(b))
            .sum()
    }

    /// An empty census of a map of `info`.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] for more regions or nodes than a map has;
    /// [`EgmapError::Memory`] if the budget refuses its memory.
    pub fn new(memory: &Memory, info: &MapInfo) -> Result<Self, EgmapError> {
        if let Some(what) = info.too_many() {
            return Err(invalid(what));
        }
        let seen = |n| NodeArray::try_from_fn(memory, "map census", index(n), |_| Seen::default());
        Ok(Self {
            info: *info,
            regions: seen(info.regions)?,
            nodes: seen(info.nodes)?,
            tiles: 0,
        })
    }

    /// Adds the entities and labels of `tile`, which must have passed the checks of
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
        let entity = |seen: &mut Seen, zmin: u8, fingerprint: u64| {
            if seen.see(ENTITY, z, fingerprint) {
                seen.zmin = zmin;
            }
        };
        for g in &tile.regions {
            let f = fingerprint(&[
                u64::from(g.x.to_bits()),
                u64::from(g.y.to_bits()),
                u64::from(g.r.to_bits()),
                g.nodes,
                u64::from(g.kind.code()),
                u64::from(g.colour),
                u64::from(g.zmin),
            ]);
            entity(&mut self.regions[usize_of(g.id)], g.zmin, f);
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
            ]);
            entity(&mut self.nodes[usize_of(v.id)], v.zmin, f);
        }
        for a in &tile.labels {
            let f = fingerprint(&[
                text(&tile.strings[usize_of(a.text)]),
                u64::from(a.z_on),
                u64::from(a.z_off),
                a.anchor as u64,
            ]);
            let i = usize_of(a.entity);
            let seen = if let Some(g) = tile.regions.get(i) {
                &mut self.regions[usize_of(g.id)]
            } else if let Some(v) = tile.nodes.get(i - tile.regions.len()) {
                &mut self.nodes[usize_of(v.id)]
            } else {
                &mut self.regions[usize_of(tile.cover)]
            };
            if seen.see(LABEL, z, f) {
                (seen.z_on, seen.z_off) = (a.z_on, a.z_off);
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
        for s in self.regions.iter().chain(self.nodes.iter()) {
            report.inconsistent += s.differs.iter().map(|&d| u64::from(d)).sum::<u64>();
            let [entity, label] = s.zooms;
            if entity != 0 {
                report.entities += 1;
                report.popping += u64::from(gaps(entity));
                report.vanished += u64::from(entity & (1 << zmax) == 0);
                report.late += u64::from(entity.trailing_zeros() > u32::from(s.zmin));
            }
            if label != 0 {
                report.labels += 1;
                report.label_popping += u64::from(gaps(label));
                let end = u32::from(s.z_off.min(zmax + 1));
                let want = (u32::MAX >> (32 - end)) & (u32::MAX << s.z_on);
                report.label_cut += u64::from(label != want);
            }
        }
        report
    }
}
