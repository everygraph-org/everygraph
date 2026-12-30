// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.egmap` map file (`docs/spec/egmap.md`): a PMTiles v3 archive of data tiles,
//! with a table of chunked arrays after the root directory.
//!
//! - [`Tile`] is the content of one tile, with [`Tile::encode`] and [`Tile::decode`]
//!   for its payload (§ 4).
//! - [`Metadata`] is what the map says of its data (§ 2.2): the graph, the view, the
//!   measures, the layers and where each comes from.
//! - [`MapWriter`] writes a file: the tiles in tile-id order as one run, the arrays before and
//!   after it (§ 5).
//! - [`MapReader`] opens a file through a [`ByteSource`](everygraph_core::ByteSource),
//!   finds tiles and reads chunks; [`MapReader::verify`] reads all of it.
//! - The links between nodes and the amounts between regions are arrays (§ 5.3); a tile
//!   holds none.
//!
//! The zoom rule and the label choice of § 3 are the builder's; this module checks
//! what a file shows of them.
//!
//! Every size a file declares is checked against the bytes that hold it before
//! anything is allocated for it, and nothing decodes past the caps of § 1.

mod arrays;
mod bound;
pub(crate) mod geometry;
mod gzip;
pub(crate) mod hues;
pub(crate) mod members;
mod metadata;
pub(crate) mod names;
mod pmtiles;
mod read;
pub(crate) mod search;
mod sections;
pub(crate) mod sums;
pub(crate) mod tally;
mod tile;
mod verify;
mod wide;
pub(crate) mod write;

use std::error::Error;
use std::fmt;

use everygraph_core::{MemoryError, ReadError, WriteError};

pub use metadata::{
    Amount, Extent, KnownLayer, Later, Layer, LayerType, LayoutKind, Level, Measure, MeasureKind,
    Metadata, NodeType, Origin, Source, Step, TimeUnit, Weight, Window, ZoomRule,
};
pub(crate) use metadata::{MAX_BINS, MAX_TEXT, check_types};
pub(crate) use pmtiles::OnCurve;
pub use pmtiles::{tile_id, tile_of_id};
pub use read::MapReader;
pub use search::{NodeName, Search};
pub(crate) use sections::TABLE_ENTRIES;
pub use sections::{Element, Section, Values};
pub use tile::{Node, Region, RegionKind, Tile};
pub use verify::Verified;
pub(crate) use wide::{Ends, Wide};
pub use write::{MapInfo, MapWriter};

/// The version of the format, which the tile payload, the section table and the metadata
/// carry (§ 8). Until the freeze the major version is 0 and the minor version is the number of
/// the format: it goes up by one with each change after which a writer would not write the
/// same map, and a reader reads its own number alone.
pub const VERSION: [u16; 2] = [0, 5];

/// Refuses every version but [`VERSION`], earlier or later.
fn check_version(found: [u16; 2]) -> Result<(), EgmapError> {
    if found == VERSION {
        return Ok(());
    }
    let [major, minor] = found;
    Err(EgmapError::OtherVersion(format!("{major}.{minor}")))
}

/// Width of a tile in pixels: the unit of every pixel threshold (§ 3.1).
pub const TILE_PX: u32 = 256;
/// The deepest zoom a file may have: one pixel at zoom 16 is 2^-24 of the map's width,
/// the spacing of `f32` values between 0.5 and 1 (§ 1).
pub const MAX_ZOOM: u8 = 16;
/// How many zooms the closest view of a map is past its deepest zoom (§ 3.1): the discs move
/// apart there, and more names have room.
pub(crate) const CLOSER: u8 = 4;
/// The most bytes a tile payload, a directory, the metadata or a chunk decodes to.
pub const MAX_DECODED_BYTES: usize = 1 << 20;
/// The least bytes that a chunk of an array decodes to, but the last (§ 5.1).
pub const MIN_CHUNK_BYTES: usize = 1 << 10;
/// Bytes at the start of the file that hold the header, the root directory and the
/// section table: what one request of a PMTiles client fetches.
pub(crate) const HEAD_BYTES: u64 = 16_384;
const HEAD_LEN: usize = 16_384;

/// Why a map file could not be read or written.
#[derive(Debug)]
#[non_exhaustive]
pub enum EgmapError {
    /// The source failed.
    Read(ReadError),
    /// The sink failed.
    Write(WriteError),
    /// The memory budget refused a buffer.
    Memory(MemoryError),
    /// Not a PMTiles v3 archive, or one that is not a map.
    Foreign(&'static str),
    /// A map of another version of the format, earlier or later: the version it has.
    OtherVersion(String),
    /// The bytes break a rule of the specification.
    Malformed(String),
    /// What the writer was given breaks a rule of the specification.
    Invalid(String),
}

impl EgmapError {
    /// The error of a check that both the reader and the writer make, for the writer.
    fn of_input(self) -> Self {
        match self {
            Self::Malformed(what) => Self::Invalid(what),
            e => e,
        }
    }
}

impl fmt::Display for EgmapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => write!(f, "reading the map: {e}"),
            Self::Write(e) => write!(f, "writing the map: {e}"),
            Self::Memory(e) => e.fmt(f),
            Self::Foreign(what) => write!(f, "not a map file: {what}"),
            Self::OtherVersion(found) => write!(
                f,
                "another version of Everygraph wrote this map: it has format {found}, and this \
                 one reads {}.{}; build the map again, or open it with the viewer that came with it",
                VERSION[0], VERSION[1]
            ),
            Self::Malformed(what) => write!(f, "damaged map file: {what}"),
            Self::Invalid(what) => write!(f, "cannot write this map: {what}"),
        }
    }
}

impl Error for EgmapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Read(e) => Some(e),
            Self::Write(e) => Some(e),
            Self::Memory(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ReadError> for EgmapError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<WriteError> for EgmapError {
    fn from(e: WriteError) -> Self {
        Self::Write(e)
    }
}

impl From<MemoryError> for EgmapError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

fn malformed(what: impl Into<String>) -> EgmapError {
    EgmapError::Malformed(what.into())
}

fn invalid(what: impl Into<String>) -> EgmapError {
    EgmapError::Invalid(what.into())
}
