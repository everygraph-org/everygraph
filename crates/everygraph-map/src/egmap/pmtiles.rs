// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The PMTiles v3 container (§ 2): the 127-byte header, directories and tile ids, with
//! the narrower rules of a map file.

use everygraph_core::le;
use everygraph_core::leb128::{self, Leb128Error, write as put_varint};

use super::{EgmapError, HEAD_BYTES, MAX_ZOOM, malformed};

pub(super) const HEADER_BYTES: usize = 127;
const MAGIC: &[u8; 7] = b"PMTiles";
const GZIP: u8 = 2;
const CLUSTERED: u8 = 1;
const TILE_TYPE_OTHER: u8 = 0;

/// The tile id of tile `(z, x, y)`: the tiles of every shallower zoom, then the
/// position of `(x, y)` on the Hilbert curve of zoom `z`.
///
/// # Panics
///
/// If `z` is above [`MAX_ZOOM`](super::MAX_ZOOM) or `x` or `y` is not below `2^z`.
#[must_use]
pub fn tile_id(z: u8, x: u32, y: u32) -> u64 {
    assert!(z <= MAX_ZOOM, "zoom {z} is above {MAX_ZOOM}");
    let n = 1_u64 << z;
    assert!(
        u64::from(x.max(y)) < n,
        "tile ({x}, {y}) is outside zoom {z}"
    );
    tiles_above(z) + OnCurve::of(z, x, y).place
}

/// A tile on the Hilbert curve of its zoom; the default is the one of zoom 0.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OnCurve {
    pub(crate) place: u64,
    /// How the curve goes through its quarters: with both sides from their other end, and with the
    /// two in each other's place.
    flipped: bool,
    swapped: bool,
}

impl OnCurve {
    pub(crate) fn of(z: u8, x: u32, y: u32) -> Self {
        let bits = (0..z).rev();
        bits.fold(Self::default(), |tile, bit| {
            tile.quarter(x >> bit & 1, y >> bit & 1)
        })
    }

    /// Its quarter `(x, y)`, each 0 or 1, a tile of the next zoom.
    pub(crate) fn quarter(self, x: u32, y: u32) -> Self {
        let (x, y) = (x ^ u32::from(self.flipped), y ^ u32::from(self.flipped));
        let (x, y) = if self.swapped { (y, x) } else { (x, y) };
        Self {
            place: self.place << 2 | u64::from((3 * x) ^ y),
            flipped: self.flipped ^ (x == 1 && y == 0),
            swapped: self.swapped ^ (y == 0),
        }
    }
}

/// The tile `(z, x, y)` of `id`, or `None` past zoom [`MAX_ZOOM`](super::MAX_ZOOM).
#[must_use]
pub fn tile_of_id(id: u64) -> Option<(u8, u32, u32)> {
    let z = (0..=MAX_ZOOM).find(|&z| id < tiles_above(z + 1))?;
    let n = 1_u64 << z;
    let mut t = id - tiles_above(z);
    let (mut x, mut y) = (0_u64, 0_u64);
    let mut s = 1;
    while s < n {
        let rx = 1 & (t / 2);
        let ry = 1 & (t ^ rx);
        if ry == 0 {
            if rx == 1 {
                x = s - 1 - x;
                y = s - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        x += s * rx;
        y += s * ry;
        t /= 4;
        s *= 2;
    }
    Some((z, u32::try_from(x).ok()?, u32::try_from(y).ok()?))
}

/// The number of tiles of zooms `0 .. z`: `(4^z − 1) / 3`, and `4^z` is one more than a
/// multiple of 3.
pub(super) const fn tiles_above(z: u8) -> u64 {
    (1_u64 << (2 * z)) / 3
}

/// A run of bytes in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub offset: u64,
    pub len: u64,
}

impl Span {
    pub(crate) fn end(self) -> u64 {
        self.offset + self.len
    }
}

/// The fields of the header a map file uses; the others have fixed values (§ 2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub root: Span,
    pub metadata: Span,
    pub leaves: Span,
    pub tiles: Span,
    pub tile_count: u64,
    pub max_zoom: u8,
}

/// The header that starts `head`, that of a PMTiles v3 archive.
pub(super) fn header(head: &[u8]) -> Result<&[u8; HEADER_BYTES], EgmapError> {
    let header = head.first_chunk().filter(|h| h.starts_with(MAGIC));
    let header = header.ok_or(EgmapError::Foreign("no PMTiles header"))?;
    if header[7] != 3 {
        return Err(EgmapError::Foreign("a PMTiles version other than 3"));
    }
    Ok(header)
}

/// Where the section table starts, by the length of the root directory that `header` gives
/// (§ 5.1).
pub(super) fn table_at(header: &[u8; HEADER_BYTES]) -> usize {
    let root = usize::try_from(le::u64_at(header, 16));
    HEADER_BYTES.saturating_add(root.unwrap_or(usize::MAX))
}

impl Header {
    pub(crate) fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut h = [0_u8; HEADER_BYTES];
        h[..7].copy_from_slice(MAGIC);
        h[7] = 3;
        let fields = [
            self.root.offset,
            self.root.len,
            self.metadata.offset,
            self.metadata.len,
            self.leaves.offset,
            self.leaves.len,
            self.tiles.offset,
            self.tiles.len,
            self.tile_count,
            self.tile_count,
            self.tile_count,
        ];
        for (i, v) in fields.into_iter().enumerate() {
            h[8 + 8 * i..16 + 8 * i].copy_from_slice(&v.to_le_bytes());
        }
        h[96..102].copy_from_slice(&[CLUSTERED, GZIP, GZIP, TILE_TYPE_OTHER, 0, self.max_zoom]);
        // The bounds of the whole Web Mercator square, in units of 1e-7 degree; the map
        // is not geographic, but clients that draw a preview read them.
        for (i, v) in [-1_800_000_000_i32, -850_511_287, 1_800_000_000, 850_511_287]
            .into_iter()
            .enumerate()
        {
            h[102 + 4 * i..106 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        h
    }

    /// Parses and checks what [`header`] gave of a file of `file_len` bytes.
    pub(crate) fn parse(h: &[u8; HEADER_BYTES], file_len: u64) -> Result<Self, EgmapError> {
        if h[96..100] != [CLUSTERED, GZIP, GZIP, TILE_TYPE_OTHER] {
            return Err(EgmapError::Foreign(
                "a PMTiles archive that is not a map (tile type, compression or order)",
            ));
        }
        let span = |i: usize| Span {
            offset: le::u64_at(h, 8 + 16 * i),
            len: le::u64_at(h, 16 + 16 * i),
        };
        let header = Self {
            root: span(0),
            metadata: span(1),
            leaves: span(2),
            tiles: span(3),
            tile_count: le::u64_at(h, 72),
            max_zoom: h[101],
        };
        if le::u64_at(h, 80) != header.tile_count || le::u64_at(h, 88) != header.tile_count {
            return Err(malformed(
                "the counts of addressed tiles, entries and contents differ: a map stores each tile once",
            ));
        }
        if header.tile_count == 0 {
            return Err(malformed("the header counts no tile"));
        }
        if h[100] != 0 || header.max_zoom > MAX_ZOOM {
            return Err(malformed(format!(
                "zooms {} to {}: a map has 0 to at most {MAX_ZOOM}",
                h[100], header.max_zoom
            )));
        }
        let root = header.root;
        if root.offset != u64::try_from(HEADER_BYTES).unwrap_or(u64::MAX)
            || root.len == 0
            || root
                .offset
                .checked_add(root.len)
                .is_none_or(|end| end > HEAD_BYTES)
        {
            return Err(malformed(
                "the root directory must follow the header and end within the first 16384 bytes",
            ));
        }
        for (name, s) in [
            ("metadata", header.metadata),
            ("leaf directories", header.leaves),
            ("tile data", header.tiles),
        ] {
            if s.offset.checked_add(s.len).is_none_or(|end| end > file_len) {
                return Err(malformed(format!("the {name} lie outside the file")));
            }
        }
        if header.metadata.len == 0 {
            return Err(malformed("no metadata"));
        }
        Ok(header)
    }
}

/// One directory entry. `run` is 1 for a tile and 0 for a leaf directory; a map never
/// stores runs of equal tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub id: u64,
    pub offset: u64,
    pub len: u64,
    pub run: u64,
}

/// The least bytes of an entry in a directory: one in each of its four columns.
pub(super) const ENTRY_BYTES: usize = 4;

/// The uncompressed bytes of a directory (PMTiles v3 § 4).
pub(super) fn encode_directory(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, everygraph_core::widen(entries.len()));
    let mut last = 0;
    for e in entries {
        put_varint(&mut out, e.id - last);
        last = e.id;
    }
    for e in entries {
        put_varint(&mut out, e.run);
    }
    for e in entries {
        put_varint(&mut out, e.len);
    }
    for (i, e) in entries.iter().enumerate() {
        let follows = i > 0 && e.offset == entries[i - 1].offset + entries[i - 1].len;
        put_varint(&mut out, if follows { 0 } else { e.offset + 1 });
    }
    out
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn varint(&mut self) -> Result<u64, EgmapError> {
        leb128::read(self.bytes, &mut self.at).map_err(|e| match e {
            Leb128Error::End => malformed("a directory ends inside a number"),
            Leb128Error::TooLarge => malformed("a directory number does not fit in 64 bits"),
        })
    }
}

/// Parses an uncompressed directory. Ids must increase, each entry must have bytes,
/// and every byte must be read.
pub(super) fn parse_directory(bytes: &[u8]) -> Result<Vec<Entry>, EgmapError> {
    let mut c = Cursor { bytes, at: 0 };
    let count = c.varint()?;
    if count > everygraph_core::widen(bytes.len() / ENTRY_BYTES) {
        return Err(malformed(format!(
            "a directory of {} bytes cannot hold {count} entries",
            bytes.len()
        )));
    }
    let count = usize::try_from(count).map_err(|_| malformed("too many entries"))?;
    let mut entries: Vec<Entry> = (0..count)
        .map(|_| Entry {
            id: 0,
            offset: 0,
            len: 0,
            run: 0,
        })
        .collect();
    let mut id = 0_u64;
    for (i, e) in entries.iter_mut().enumerate() {
        let delta = c.varint()?;
        if i > 0 && delta == 0 {
            return Err(malformed("directory ids do not increase"));
        }
        id = id
            .checked_add(delta)
            .ok_or_else(|| malformed("a tile id does not fit in 64 bits"))?;
        e.id = id;
    }
    for e in &mut entries {
        e.run = c.varint()?;
    }
    for e in &mut entries {
        e.len = c.varint()?;
        if e.len == 0 {
            return Err(malformed("a directory entry of 0 bytes"));
        }
    }
    for i in 0..count {
        let v = c.varint()?;
        entries[i].offset = match (v, i) {
            (0, 0) => return Err(malformed("the first directory entry has no offset")),
            (0, _) => entries[i - 1]
                .offset
                .checked_add(entries[i - 1].len)
                .ok_or_else(|| malformed("an offset does not fit in 64 bits"))?,
            (v, _) => v - 1,
        };
    }
    if c.at != bytes.len() {
        return Err(malformed("bytes follow the directory"));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use everygraph_core::widen;

    use super::*;

    /// The root directory may end with the head, and no byte later (§ 2.1).
    #[test]
    fn the_root_directory_ends_in_the_head() {
        let of = |len| {
            let far = Span {
                offset: HEAD_BYTES,
                len: 1,
            };
            let root = Span {
                offset: widen(HEADER_BYTES),
                len,
            };
            let header = Header {
                root,
                metadata: far,
                leaves: far,
                tiles: far,
                tile_count: 1,
                max_zoom: 0,
            };
            Header::parse(&header.encode(), HEAD_BYTES + 1)
        };
        let most = HEAD_BYTES - widen(HEADER_BYTES);
        assert_eq!(of(most).unwrap().root.len, most);
        assert!(of(most + 1).is_err() && of(0).is_err());
    }

    #[test]
    fn tile_ids_match_the_pmtiles_examples_and_invert() {
        // From the tests of the PMTiles reference implementations.
        assert_eq!(tile_id(0, 0, 0), 0);
        assert_eq!(tile_id(1, 0, 0), 1);
        assert_eq!(tile_id(1, 0, 1), 2);
        assert_eq!(tile_id(1, 1, 1), 3);
        assert_eq!(tile_id(1, 1, 0), 4);
        assert_eq!(tile_id(2, 0, 0), 5);
        for z in 0..=6 {
            let mut ids: Vec<u64> = (0..1_u32 << z)
                .flat_map(|x| (0..1_u32 << z).map(move |y| (x, y)))
                .map(|(x, y)| {
                    let id = tile_id(z, x, y);
                    assert_eq!(tile_of_id(id), Some((z, x, y)));
                    id
                })
                .collect();
            ids.sort_unstable();
            assert_eq!(
                ids,
                (tiles_above(z)..tiles_above(z + 1)).collect::<Vec<_>>()
            );
        }
        let last = tiles_above(MAX_ZOOM + 1) - 1;
        assert!(tile_of_id(last).is_some());
        assert_eq!(tile_of_id(last + 1), None);
    }

    #[test]
    fn an_offset_that_follows_is_one_zero_byte() {
        let entry = |id, offset, len| Entry {
            id,
            offset,
            len,
            run: 1,
        };
        let entries = [entry(3, 0, 7), entry(4, 7, 5), entry(9, 20, 2)];
        let bytes = encode_directory(&entries);
        assert_eq!(bytes, [3, 3, 1, 5, 1, 1, 1, 7, 5, 2, 1, 0, 21]);
        assert_eq!(parse_directory(&bytes).unwrap(), entries);
    }

    #[test]
    fn varints_refuse_more_than_64_bits() {
        let mut ten = [0xFF_u8; 10];
        ten[9] = 0x01;
        assert_eq!(Cursor { bytes: &ten, at: 0 }.varint().unwrap(), u64::MAX);
        ten[9] = 0x02;
        assert!(Cursor { bytes: &ten, at: 0 }.varint().is_err());
        assert!(
            Cursor {
                bytes: &[0x80; 11],
                at: 0
            }
            .varint()
            .is_err()
        );
    }
}
