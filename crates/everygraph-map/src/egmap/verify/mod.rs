// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The whole-file check (§ 2.4): every tile and every chunk, the rules of the arrays
//! (§ 5.3 to § 5.6), and what ties tiles to the arrays and to each other (§ 3.6). It reads
//! each array forwards, so it inflates each chunk a bounded number of times whatever its
//! values say.

mod layers;
mod links;
mod measures;
mod nodes;
mod regions;
mod search;
mod tiles;

use measures::{Joined, MAX_RANKS};

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use everygraph_core::rng::mix64;
use everygraph_core::{ByteSource, Memory, MemoryKind, NodeArray, Reservation, index, widen};

use super::geometry::{Disc, NEVER};
use super::hues::NEUTRAL;
use super::read::{ArrayReader, MapReader};
use super::sections::Section;
use super::write::MapInfo;
use super::{EgmapError, malformed};

/// What [`MapReader::verify`] says of a map that passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified {
    /// In a full map, the regions below the root whose rows name all that crosses their edge
    /// (§ 5.3).
    pub whole_rows: u64,
    /// Its other regions below the root: a pair of theirs may end at a node that no child of
    /// a region around them holds, and no row says so.
    pub part_rows: u64,
}

/// What the check keeps of a region: its row of the region table, and what follows from it.
#[derive(Clone, Copy, Debug)]
struct Region {
    /// Of the nodes, at most 2^32 − 1 (§ 1); `held` are those of its children.
    nodes: u32,
    held: u32,
    /// The first map position of its nodes; 0 in a summary map.
    first: u32,
    parent: u32,
    /// Its children have the ids from `child` on.
    child: u32,
    children: u32,
    disc: Disc,
    /// The radius of the nearest drawn region that holds what is in this one, which may be
    /// this one, and the zoom at which that is open (§ 3.1).
    around: f32,
    open: u8,
    kind: u8,
    depth: u8,
    /// That of § 3.2.
    colour: u8,
    /// The first zoom at which it is drawn: [`NEVER`](super::geometry::NEVER) for none.
    zmin: u8,
    /// Whether a tile has it, and then what the first one says of it: from which zoom its nodes are
    /// drawn, and from which quarters its label is where. [`UNKNOWN`] is never.
    seen: bool,
    z_nodes: u8,
    label: [u8; 4],
    /// A hash of what its label says, as [`says`] gives it; 0 until something tells it.
    says: u64,
    /// The first zoom at which a node in it, at any depth, is drawn, of those that came.
    z_first: u8,
    /// Whether the children of every region around it hold all of that region's nodes.
    whole: bool,
}

const UNKNOWN: u8 = u8::MAX;

impl Default for Region {
    fn default() -> Self {
        Self {
            nodes: 0,
            held: 0,
            first: 0,
            parent: 0,
            child: 0,
            children: 0,
            disc: (0.0, 0.0, 0.0),
            around: f32::INFINITY,
            open: 0,
            kind: 0,
            depth: 0,
            colour: NEUTRAL,
            zmin: NEVER,
            seen: false,
            z_nodes: UNKNOWN,
            label: [UNKNOWN; 4],
            says: 0,
            z_first: UNKNOWN,
            whole: false,
        }
    }
}

impl Region {
    /// Whether its children hold all its nodes.
    fn is_split(&self) -> bool {
        self.held == self.nodes
    }

    fn children(&self) -> std::ops::Range<u32> {
        self.child..self.child + self.children
    }

    /// The map positions of its nodes, and of those that no child holds (§ 5.5).
    fn interval(&self) -> std::ops::Range<u64> {
        let first = u64::from(self.first);
        first..first + u64::from(self.nodes)
    }

    fn own(&self) -> std::ops::Range<u64> {
        let all = self.interval();
        all.start + u64::from(self.held)..all.end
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
const READERS: u64 = 11;

/// The least bytes of a tile in the file: a gzip member of one byte.
const LEAST_TILE: u64 = 20;

/// What the check keeps: 80 bytes per region, 12 bytes and a bit per node, 16 bytes per tile;
/// 128 bytes for each child that one parent may have in the matrix; and the chunks of the
/// arrays that it reads side by side.
struct Dense {
    /// The id and the offset of each tile.
    tiles: NodeArray<[u64; 2]>,
    regions: NodeArray<Region>,
    /// Room for two numbers a region.
    room: NodeArray<[u64; 2]>,
    /// The map position of each node.
    position: NodeArray<u32>,
    /// A hash of the record of each node, and then whether the search has it.
    prints: NodeArray<u64>,
    bits: Bits,
    joined: NodeArray<Joined>,
    _chunks: Reservation,
}

impl Dense {
    /// Reserves all of it, known from the tables of arrays alone: a budget below it is
    /// refused with the whole size.
    fn new(
        memory: &Memory,
        info: &MapInfo,
        tiles: u64,
        sections: &[Section],
    ) -> Result<Self, EgmapError> {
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
            NodeArray::<[u64; 2]>::bytes_for(info.regions),
            NodeArray::<u32>::bytes_for(info.nodes),
            NodeArray::<u64>::bytes_for(info.nodes),
            NodeArray::<[u64; 2]>::bytes_for(tiles),
            NodeArray::<u64>::bytes_for(words),
            NodeArray::<Joined>::bytes_for(children),
        ];
        let own: u64 = sizes.iter().flatten().map(|&b| round.block(b)).sum();
        let all = own + chunks;
        let reserve = |bytes| {
            memory
                .reserve(PURPOSE, MemoryKind::Anonymous, bytes)
                .map_err(|e| EgmapError::Memory(e.into()))
        };
        drop(reserve(all)?);
        let (regions, nodes) = (index(info.regions), index(info.nodes));
        Ok(Self {
            tiles: NodeArray::try_from_fn(memory, PURPOSE, index(tiles), |_| [0; 2])?,
            regions: NodeArray::try_from_fn(memory, PURPOSE, regions, |_| Region::default())?,
            room: NodeArray::try_from_fn(memory, PURPOSE, regions, |_| [0; 2])?,
            position: NodeArray::try_from_fn(memory, PURPOSE, nodes, |_| 0)?,
            prints: NodeArray::try_from_fn(memory, PURPOSE, nodes, |_| 0)?,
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
    /// Reads all of the file and checks every rule a reader can (§ 2.4).
    ///
    /// A map that passes is whole and agrees with itself where § 2.4 says so; it need not
    /// be true. Nothing here has seen the graph: what the metadata claims of it, the
    /// amounts of the measures and the values of the layers are the writer's. § 2.4 lists
    /// what the arrays of a file may still say against one another, among them the
    /// statistics of a layer's regions that have no children, and every `region.m2`.
    ///
    /// Through `memory`, before it reads the first tile, it reserves 80 bytes per region,
    /// 12 bytes and a bit per node, 16 bytes per tile, 128 bytes for each of at most 65,535
    /// regions in a map with a matrix, and eleven times the largest chunk of an array. Beside
    /// that it holds one tile or chunk as it decodes, a leaf directory of each level, and of
    /// the tiles around a tile the entities: at most 32 MiB (§ 9). It reads the tiles once.
    ///
    /// # Errors
    ///
    /// The first error of [`for_each_tile`](Self::for_each_tile) or
    /// [`chunk`](Self::chunk); [`EgmapError::Malformed`] for a broken rule;
    /// [`EgmapError::Memory`] if the budget refuses its memory, with the size it needs.
    pub fn verify(&self, memory: &Memory) -> Result<Verified, EgmapError> {
        let info = self.info();
        let full = info.summary == 0;
        let ordered = full && info.nodes > 0;
        if self.tile_count() > self.tile_data().len / LEAST_TILE {
            return Err(malformed("the directory does not account for every tile"));
        }
        let mut dense = Dense::new(memory, &info, self.tile_count(), self.sections())?;
        self.check_regions(&mut dense.regions)?;
        if ordered {
            self.check_order(&mut dense)?;
        }
        let (drawn, named) = self.check_tiles(&mut dense)?;
        for s in self.sections() {
            if s.count == 0 {
                self.check_empty(s)?;
            }
            for i in 0..s.chunks() {
                self.chunk(s, i)?;
            }
        }
        let regions = &dense.regions;
        if ordered {
            self.check_links()?;
            self.check_nodes(regions, &dense.bits, drawn, &mut dense.room)?;
            self.check_search(&mut dense, named)?;
        }
        let regions = &dense.regions;
        self.check_rows(regions)?;
        self.check_measures(regions, &mut dense.joined, &mut dense.room)?;
        self.check_layers(regions, &mut dense.bits)?;
        let below = regions.iter().skip(1).filter(|_| ordered);
        let whole_rows = widen(below.filter(|r| measures::whole_rows(r, regions)).count());
        Ok(Verified {
            whole_rows,
            part_rows: if ordered {
                info.regions - 1 - whole_rows
            } else {
                0
            },
        })
    }

    /// The array `name`, which the open found or which is optional.
    fn optional(&self, name: &str) -> Option<ArrayReader<'_, S>> {
        self.section(name).map(|s| ArrayReader::new(self, s))
    }

    fn array(&self, name: &str) -> Result<ArrayReader<'_, S>, EgmapError> {
        self.optional(name)
            .ok_or_else(|| malformed(format!("no array {name}")))
    }
}

/// `SplitMix64`'s finalizer of `x` under the key `k`.
fn mix(x: u64, k: u64) -> u64 {
    mix64(x ^ k.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// A hash of `words`, in their order.
fn digest(words: &[u64]) -> u64 {
    words.iter().fold(3, |h, &w| mix(w, h))
}

/// A hash of what the label of a region says: its short name, or how many small regions it is.
fn says(name: &str, merged: u32) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(name.as_bytes());
    digest(&[h.finish(), merged.into()])
}

/// Whether every byte is zero: the value 0 of any type.
fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

// The figures of the docs of `verify`: a region has room for two numbers beside its row. They
// are less where a `u64` has 4 bytes of alignment.
const _: () = assert!(size_of::<Region>() <= 64 && size_of::<Joined>() <= 128);
