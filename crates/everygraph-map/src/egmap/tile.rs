// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tile payload (§ 4): what one tile holds at its zoom, as columns in blocks.

use everygraph_core::{le, pad8, usize_of, widen};

use super::geometry::{Disc, LAST_QUARTER, covers, is_disc, placed, quarter};
use super::{
    EgmapError, MAX_DECODED_BYTES, MAX_ZOOM, VERSION, ZoomRule, check_version, invalid, malformed,
};

const MAGIC: &[u8; 4] = b"EGMT";
const HEADER: usize = 24;
const BLOCK_HEADER: usize = 16;
/// A reader that does not know a block with this bit refuses the tile.
const REQUIRED: u32 = 0x8000_0000;
const STRINGS: u32 = REQUIRED + BLOCKS;
/// The blocks of this version have the numbers 1 to this one.
const BLOCKS: u32 = 4;
/// The colour of what is left over, after the hues (§ 3.2).
pub(crate) const GREY: u8 = 5;
/// The most bytes of the name of a node in a tile (§ 3.3).
const NAME_BYTES: usize = 128;
/// The most characters of a line of a label, and the most lines of a region (§ 3.4).
const LINE_CHARS: usize = 24;
const LINES: usize = 3;
/// The zoom, or the quarter, of what never comes, in a column of them.
const NEVER: u8 = u8::MAX;

/// What a region is (§ 3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegionKind {
    /// A community of the partition the map draws.
    Community,
    /// A part of a community or of a group that the map split again.
    Subcommunity,
    /// The smaller children of one parent drawn as one region.
    Aggregate,
    /// In a summary map, the regions and pairs below its `k` (§ 7).
    Other,
    /// A region of the super level above the partition.
    Super,
    /// Region 0, all the nodes; never in a tile.
    Root,
    /// A group of a grouping that is not communities.
    Group,
    /// The nodes to which that grouping gives no group.
    Ungrouped,
    /// The code, from 8, of a kind of a later version: drawn as a group is.
    Later(u8),
}

impl RegionKind {
    /// The kinds that this version knows, each at its code.
    const KNOWN: [Self; 8] = [
        Self::Community,
        Self::Subcommunity,
        Self::Aggregate,
        Self::Other,
        Self::Super,
        Self::Root,
        Self::Group,
        Self::Ungrouped,
    ];

    /// Its code in the files.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Community => 0,
            Self::Subcommunity => 1,
            Self::Aggregate => 2,
            Self::Other => 3,
            Self::Super => 4,
            Self::Root => 5,
            Self::Group => 6,
            Self::Ungrouped => 7,
            Self::Later(code) => code,
        }
    }
}

impl From<u8> for RegionKind {
    fn from(code: u8) -> Self {
        *Self::KNOWN
            .get(usize::from(code))
            .unwrap_or(&Self::Later(code))
    }
}

/// A region as a tile draws it (§ 3.2, § 4.2); its other facts are in the region
/// table (§ 5.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    /// Its id in the map tree.
    pub id: u32,
    /// Centre and radius, in units of the map's width.
    pub x: f32,
    /// See `x`.
    pub y: f32,
    /// See `x`.
    pub r: f32,
    /// Its nodes, exactly.
    pub nodes: u64,
    /// What it is; never [`RegionKind::Root`].
    pub kind: RegionKind,
    /// The hue of its top region, 0 to 4; or 5, grey, for what is left over.
    pub colour: u8,
    /// How deep it is below the root: 1 for a child of the root.
    pub depth: u8,
    /// The first zoom at which it is drawn (§ 3.1).
    pub zmin: u8,
    /// The zoom from which the first of the nodes that it holds, at any depth, is drawn;
    /// `None` when none is.
    pub z_nodes: Option<u8>,
    /// The quarter from which its label stands at the top of its disc, no longer at the
    /// centre (§ 3.4); `None` when it never does.
    pub z_top: Option<u8>,
    /// The quarter from which its label is off (§ 3.4); `None` when it never is.
    pub z_off: Option<u8>,
}

impl Region {
    pub(super) fn disc(&self) -> Disc {
        (self.x, self.y, self.r)
    }
}

/// A node of the graph (§ 3.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    /// Its node id in the map: the graph's, or in a map of a view its place among the
    /// nodes of the view (`nodes.graph`, § 5.3).
    pub id: u32,
    /// The deepest region that holds it.
    pub region: u32,
    /// Centre and radius, in units of the map's width.
    pub x: f32,
    /// See `x`.
    pub y: f32,
    /// See `x`.
    pub r: f32,
    /// Its original identifier, as text of at most 128 bytes: an index into
    /// [`Tile::strings`].
    pub name: u32,
    /// Its degree in the undirected projection, a loop counted twice.
    pub degree: u64,
    /// That of its region.
    pub colour: u8,
    /// The first zoom at which it is drawn (§ 3.1).
    pub zmin: u8,
    /// The quarter from which its name is on the map (§ 3.4); `None` when it never is.
    pub z_on: Option<u8>,
    /// The quarter from which its name stands below its disc, that of [`z_on`](Self::z_on) or
    /// a later one (§ 3.4): before it the name is on the middle of the disc, on a filled box.
    /// `None` when it never does.
    pub z_below: Option<u8>,
}

impl Node {
    pub(super) fn disc(&self) -> Disc {
        (self.x, self.y, self.r)
    }
}

/// A line of a region's label (§ 3.4), chosen at build time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// Its region: an index into [`Tile::regions`].
    pub region: u32,
    /// Its text, of at most 24 characters: an index into [`Tile::strings`].
    pub text: u32,
    /// The quarter from which it is on the map.
    pub z_on: u8,
}

impl Region {
    /// The quarter from which its label is off, whatever its main node does, in a map of `nodes`
    /// nodes (§ 3.4): where it is large, or where its outline ends.
    pub(crate) fn end(&self, zoom: &ZoomRule, nodes: u64) -> u8 {
        let large = quarter(self.r, zoom.label_off_px);
        let ends = self.kind == RegionKind::Subcommunity || [1, nodes].contains(&self.nodes);
        let shows = self.z_nodes.filter(|_| ends);
        shows.map_or(large, |zoom| large.min(4 * zoom))
    }
}

impl Line {
    /// The first zoom whose tiles hold it (§ 3.5).
    pub(crate) const fn begins(z_on: u8) -> u8 {
        (z_on + 2) / 4
    }
}

/// One tile (§ 4).
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// Zoom.
    pub z: u8,
    /// Column, from the left.
    pub x: u32,
    /// Row, from the top.
    pub y: u32,
    /// The deepest region whose disc covers the tile, which is in the tile too; 0 when none
    /// does (§ 3.5).
    pub cover: u32,
    /// Regions by increasing id.
    pub regions: Vec<Region>,
    /// Nodes by increasing id.
    pub nodes: Vec<Node>,
    /// The lines of the regions' labels that are on, by region and from the top down.
    pub lines: Vec<Line>,
    /// The texts that nodes and lines refer to, in increasing byte order.
    pub strings: Vec<String>,
}

/// A row of a block: its tag, the width of each column, and each column's value as the
/// bits of a `u64` (a float as its bit pattern, an enum as its code).
trait Record: Copy {
    const TAG: u32;
    const WIDTHS: &'static [usize];
    fn empty() -> Self;
    fn get(&self, column: usize) -> u64;
    /// Sets a column from a value of its width.
    fn set(&mut self, column: usize, value: u64);
}

/// `value`, which a column of its width read, as the field's type.
fn narrow<T: TryFrom<u64>>(value: u64) -> T {
    T::try_from(value).unwrap_or_else(|_| unreachable!("a column holds values of its width"))
}

fn bits(v: f32) -> u64 {
    u64::from(v.to_bits())
}

/// A zoom or a quarter that may never come, as its column has it.
fn from(z: Option<u8>) -> u64 {
    z.unwrap_or(NEVER).into()
}

fn some(value: u64) -> Option<u8> {
    Some(narrow(value)).filter(|&z| z != NEVER)
}

impl Record for Region {
    const TAG: u32 = REQUIRED + 1;
    const WIDTHS: &'static [usize] = &[4, 4, 4, 4, 8, 1, 1, 1, 1, 1, 1, 1];
    fn empty() -> Self {
        Self {
            id: 0,
            x: 0.0,
            y: 0.0,
            r: 0.0,
            nodes: 0,
            kind: RegionKind::Community,
            colour: 0,
            depth: 0,
            zmin: 0,
            z_nodes: None,
            z_top: None,
            z_off: None,
        }
    }
    fn get(&self, column: usize) -> u64 {
        match column {
            0 => self.id.into(),
            1 => bits(self.x),
            2 => bits(self.y),
            3 => bits(self.r),
            4 => self.nodes,
            5 => self.kind.code().into(),
            6 => self.colour.into(),
            7 => self.depth.into(),
            8 => self.zmin.into(),
            9 => from(self.z_nodes),
            10 => from(self.z_top),
            _ => from(self.z_off),
        }
    }
    fn set(&mut self, column: usize, v: u64) {
        match column {
            0 => self.id = narrow(v),
            1 => self.x = f32::from_bits(narrow(v)),
            2 => self.y = f32::from_bits(narrow(v)),
            3 => self.r = f32::from_bits(narrow(v)),
            4 => self.nodes = v,
            5 => self.kind = RegionKind::from(narrow::<u8>(v)),
            6 => self.colour = narrow(v),
            7 => self.depth = narrow(v),
            8 => self.zmin = narrow(v),
            9 => self.z_nodes = some(v),
            10 => self.z_top = some(v),
            _ => self.z_off = some(v),
        }
    }
}

impl Record for Node {
    const TAG: u32 = REQUIRED + 2;
    const WIDTHS: &'static [usize] = &[4, 4, 4, 4, 4, 4, 8, 1, 1, 1, 1];
    fn empty() -> Self {
        Self {
            id: 0,
            region: 0,
            x: 0.0,
            y: 0.0,
            r: 0.0,
            name: 0,
            degree: 0,
            colour: 0,
            zmin: 0,
            z_on: None,
            z_below: None,
        }
    }
    fn get(&self, column: usize) -> u64 {
        match column {
            0 => self.id.into(),
            1 => self.region.into(),
            2 => bits(self.x),
            3 => bits(self.y),
            4 => bits(self.r),
            5 => self.name.into(),
            6 => self.degree,
            7 => self.colour.into(),
            8 => self.zmin.into(),
            9 => from(self.z_on),
            _ => from(self.z_below),
        }
    }
    fn set(&mut self, column: usize, v: u64) {
        match column {
            0 => self.id = narrow(v),
            1 => self.region = narrow(v),
            2 => self.x = f32::from_bits(narrow(v)),
            3 => self.y = f32::from_bits(narrow(v)),
            4 => self.r = f32::from_bits(narrow(v)),
            5 => self.name = narrow(v),
            6 => self.degree = v,
            7 => self.colour = narrow(v),
            8 => self.zmin = narrow(v),
            9 => self.z_on = some(v),
            _ => self.z_below = some(v),
        }
    }
}

impl Record for Line {
    const TAG: u32 = REQUIRED + 3;
    const WIDTHS: &'static [usize] = &[4, 4, 1];
    fn empty() -> Self {
        Self {
            region: 0,
            text: 0,
            z_on: 0,
        }
    }
    fn get(&self, column: usize) -> u64 {
        match column {
            0 => self.region.into(),
            1 => self.text.into(),
            _ => self.z_on.into(),
        }
    }
    fn set(&mut self, column: usize, v: u64) {
        match column {
            0 => self.region = narrow(v),
            1 => self.text = narrow(v),
            _ => self.z_on = narrow(v),
        }
    }
}

/// Zeros to the next multiple of 8, where every column and block starts.
fn pad(out: &mut Vec<u8>) {
    let len = out.len();
    out.extend(std::iter::repeat_n(0, pad8(len) - len));
}

/// The padded length of a column of `len` bytes; `None` past the cap of a payload, so that
/// no sum of a few columns wraps, on 32 bits either.
fn padded(len: Option<usize>) -> Option<usize> {
    len.filter(|&n| n <= MAX_DECODED_BYTES).map(pad8)
}

fn body_len<R: Record>(rows: usize) -> Option<usize> {
    let columns = R::WIDTHS.iter().map(|&w| padded(rows.checked_mul(w)));
    columns.sum()
}

fn strings_len(strings: &[String]) -> Option<usize> {
    let bytes = strings
        .iter()
        .try_fold(0_usize, |sum, s| sum.checked_add(s.len()))?;
    Some(padded(strings.len().checked_mul(4))? + padded(Some(bytes))?)
}

fn block_header(out: &mut Vec<u8>, tag: u32, rows: usize, len: usize) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&u32::try_from(rows).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(&widen(len).to_le_bytes());
}

fn encode_block<R: Record>(out: &mut Vec<u8>, rows: &[R]) {
    if rows.is_empty() {
        return;
    }
    block_header(
        out,
        R::TAG,
        rows.len(),
        body_len::<R>(rows.len()).unwrap_or(0),
    );
    for (c, &w) in R::WIDTHS.iter().enumerate() {
        for row in rows {
            out.extend_from_slice(&row.get(c).to_le_bytes()[..w]);
        }
        pad(out);
    }
}

/// The next `rows` values of `width` bytes of `body`, from `*at`, whose zero padding it
/// checks.
fn take<'a>(
    body: &'a [u8],
    at: &mut usize,
    rows: usize,
    width: usize,
) -> Result<&'a [u8], EgmapError> {
    let len = rows.checked_mul(width);
    let column = padded(len).and_then(|whole| body[*at..].get(..whole));
    let Some((len, column)) = len.zip(column) else {
        return Err(malformed("a tile column overruns its block"));
    };
    let (values, padding) = column.split_at(len);
    if padding.iter().any(|&b| b != 0) {
        return Err(malformed("tile column padding is not zero"));
    }
    *at += column.len();
    Ok(values)
}

fn decode_block<R: Record>(body: &[u8], rows: usize) -> Result<Vec<R>, EgmapError> {
    if body_len::<R>(rows) != Some(body.len()) {
        return Err(malformed("a tile block is not the length its rows give"));
    }
    let mut out: Vec<R> = (0..rows).map(|_| R::empty()).collect();
    let mut at = 0;
    for (c, &w) in R::WIDTHS.iter().enumerate() {
        let column = take(body, &mut at, rows, w)?;
        for (row, value) in out.iter_mut().zip(column.chunks_exact(w)) {
            let mut word = [0_u8; 8];
            word[..w].copy_from_slice(value);
            row.set(c, u64::from_le_bytes(word));
        }
    }
    Ok(out)
}

fn decode_strings(body: &[u8], rows: usize) -> Result<Vec<String>, EgmapError> {
    let mut at = 0;
    let ends: Vec<usize> = take(body, &mut at, rows, 4)?
        .chunks_exact(4)
        .map(|c| usize_of(le::u32_at(c, 0)))
        .collect();
    let bytes = take(body, &mut at, *ends.last().unwrap_or(&0), 1)?;
    if at != body.len() {
        return Err(malformed(
            "the strings block is not the length its strings give",
        ));
    }
    let mut start = 0;
    ends.iter()
        .map(|&end| {
            let text = bytes
                .get(start..end)
                .ok_or_else(|| malformed("string ends do not increase"))?;
            start = end;
            std::str::from_utf8(text)
                .map(str::to_owned)
                .map_err(|_| malformed("a string is not UTF-8"))
        })
        .collect()
}

impl Tile {
    /// An empty tile at `(z, x, y)`.
    #[must_use]
    pub fn new(z: u8, x: u32, y: u32) -> Self {
        Self {
            z,
            x,
            y,
            cover: 0,
            regions: Vec::new(),
            nodes: Vec::new(),
            lines: Vec::new(),
            strings: Vec::new(),
        }
    }

    /// The payload bytes of the tile, before compression.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if the tile breaks a rule of § 4.3, or its payload would
    /// be larger than [`MAX_DECODED_BYTES`].
    pub fn encode(&self) -> Result<Vec<u8>, EgmapError> {
        self.check().map_err(EgmapError::of_input)?;
        let too_large = || invalid(format!("tile {} decodes to more than 1 MiB", self.name()));
        let blocks = [
            (self.regions.len(), body_len::<Region>(self.regions.len())),
            (self.nodes.len(), body_len::<Node>(self.nodes.len())),
            (self.lines.len(), body_len::<Line>(self.lines.len())),
            (self.strings.len(), strings_len(&self.strings)),
        ];
        let mut total = HEADER;
        for (rows, len) in blocks {
            if rows > 0 {
                total = len
                    .and_then(|l| total.checked_add(BLOCK_HEADER + l))
                    .ok_or_else(too_large)?;
            }
        }
        if total > MAX_DECODED_BYTES {
            return Err(too_large());
        }
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        for v in VERSION {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&[self.z, 0, 0, 0]);
        out.extend_from_slice(&self.x.to_le_bytes());
        out.extend_from_slice(&self.y.to_le_bytes());
        out.extend_from_slice(&self.cover.to_le_bytes());
        encode_block(&mut out, &self.regions);
        encode_block(&mut out, &self.nodes);
        encode_block(&mut out, &self.lines);
        if !self.strings.is_empty() {
            block_header(
                &mut out,
                STRINGS,
                self.strings.len(),
                blocks[3].1.unwrap_or(0),
            );
            let mut end = 0_u32;
            for s in &self.strings {
                end += u32::try_from(s.len()).unwrap_or(u32::MAX);
                out.extend_from_slice(&end.to_le_bytes());
            }
            pad(&mut out);
            for s in &self.strings {
                out.extend_from_slice(s.as_bytes());
            }
            pad(&mut out);
        }
        debug_assert_eq!(out.len(), total);
        Ok(out)
    }

    /// Parses and checks a tile payload (§ 4.2, § 4.3).
    ///
    /// # Errors
    ///
    /// [`EgmapError::OtherVersion`] for another version of the format;
    /// [`EgmapError::Malformed`] for a broken rule.
    pub fn decode(bytes: &[u8]) -> Result<Self, EgmapError> {
        if bytes.len() > MAX_DECODED_BYTES {
            return Err(malformed("a tile payload larger than 1 MiB"));
        }
        if bytes.len() < 8 || &bytes[..4] != MAGIC {
            return Err(malformed("not a tile payload"));
        }
        check_version([le::u16_at(bytes, 4), le::u16_at(bytes, 6)])?;
        if bytes.len() < HEADER {
            return Err(malformed("a tile ends inside its header"));
        }
        if bytes[9..12] != [0; 3] {
            return Err(malformed("reserved tile header bytes are not zero"));
        }
        let mut tile = Self::new(bytes[8], le::u32_at(bytes, 12), le::u32_at(bytes, 16));
        tile.cover = le::u32_at(bytes, 20);
        let mut at = HEADER;
        let mut last = 0_u32;
        while at < bytes.len() {
            if bytes.len() - at < BLOCK_HEADER {
                return Err(malformed("a tile ends inside a block header"));
            }
            let tag = le::u32_at(bytes, at);
            let rows = usize_of(le::u32_at(bytes, at + 4));
            let len = le::u64_at(bytes, at + 8);
            at += BLOCK_HEADER;
            let number = tag & !REQUIRED;
            if number <= last {
                return Err(malformed(
                    "tile block numbers do not start at 1 and increase",
                ));
            }
            last = number;
            let body = usize::try_from(len)
                .ok()
                .filter(|&l| l <= bytes.len() - at && l % 8 == 0)
                .map(|l| &bytes[at..at + l])
                .ok_or_else(|| malformed("a tile block overruns the payload"))?;
            at += body.len();
            if rows == 0 {
                return Err(malformed("a tile block of 0 rows"));
            }
            match tag {
                Region::TAG => tile.regions = decode_block(body, rows)?,
                Node::TAG => tile.nodes = decode_block(body, rows)?,
                Line::TAG => tile.lines = decode_block(body, rows)?,
                STRINGS => tile.strings = decode_strings(body, rows)?,
                _ if number <= BLOCKS => {
                    return Err(malformed(format!("block {number} lacks its required bit")));
                }
                _ if tag != number => {
                    return Err(malformed(format!("an unknown required block {number}")));
                }
                _ => {}
            }
        }
        tile.check()?;
        Ok(tile)
    }

    fn name(&self) -> String {
        format!("{}/{}/{}", self.z, self.x, self.y)
    }

    /// The rules of § 4.3 that do not depend on the bytes.
    fn check(&self) -> Result<(), EgmapError> {
        let fail = |what: String| Err(malformed(format!("tile {}: {what}", self.name())));
        if self.z > MAX_ZOOM || self.x >= 1 << self.z || self.y >= 1 << self.z {
            return fail(format!("not a tile of zooms 0 to {MAX_ZOOM}"));
        }
        let geometry = |disc| is_disc(disc) && placed(disc, self.z, self.x, self.y);
        // A label comes after the disc that it hangs on (§ 3.4).
        let comes = |quarter: Option<u8>, zmin: u8| {
            quarter.is_none_or(|q| (4 * zmin..=LAST_QUARTER).contains(&q))
        };
        let mut covered = self.cover == 0;
        for (i, g) in self.regions.iter().enumerate() {
            if (i == 0 && g.id == 0) || (i > 0 && self.regions[i - 1].id >= g.id) {
                return fail("region ids do not increase from 1".into());
            }
            // A known code under `Later` would decode as another value.
            let kind = g.kind != RegionKind::Root && RegionKind::from(g.kind.code()) == g.kind;
            if !kind
                || g.colour > GREY
                || g.depth == 0
                || g.zmin > self.z
                || g.nodes == 0
                || g.z_nodes.is_some_and(|z| z > MAX_ZOOM)
                || !comes(g.z_top, g.zmin)
                || g.z_off
                    .is_some_and(|off| off > LAST_QUARTER || g.z_top.is_some_and(|q| q >= off))
            {
                return fail(format!("region {} breaks a rule of § 4.3", g.id));
            }
            if g.id == self.cover {
                if !is_disc(g.disc()) || !covers(g.disc(), self.z, self.x, self.y) {
                    return fail("its covering region does not cover it".into());
                }
                covered = true;
            } else if !geometry(g.disc()) {
                return fail(format!("region {} is not a disc placed in the tile", g.id));
            }
        }
        if !covered {
            return fail("its covering region is not in it".into());
        }
        if self.strings.windows(2).any(|w| w[0] >= w[1]) {
            return fail("strings are not in increasing order".into());
        }
        let string = |i: u32| self.strings.get(usize_of(i));
        for (i, v) in self.nodes.iter().enumerate() {
            if i > 0 && self.nodes[i - 1].id >= v.id {
                return fail("node ids do not increase".into());
            }
            if v.region == 0
                || v.colour > GREY
                || v.zmin > self.z
                || string(v.name).is_none_or(|name| name.len() > NAME_BYTES)
                || !comes(v.z_on, v.zmin)
                || v.z_below
                    .is_some_and(|q| q > LAST_QUARTER || v.z_on.is_none_or(|on| on > q))
            {
                return fail(format!("node {} breaks a rule of § 4.3", v.id));
            }
            if !geometry(v.disc()) {
                return fail(format!("node {} is not a disc placed in the tile", v.id));
            }
        }
        for (i, a) in self.lines.iter().enumerate() {
            let above = i.checked_sub(1).map(|i| self.lines[i]);
            let region = self.regions.get(usize_of(a.region));
            let (Some(g), Some(text)) = (region, string(a.text)) else {
                return fail(format!("line {i} refers to nothing"));
            };
            if above.is_some_and(|b| b.region > a.region)
                || (i >= LINES && self.lines[i - LINES].region == a.region)
            {
                return fail("lines are not by region, three of each at most".into());
            }
            let from = above.filter(|b| b.region == a.region);
            let from = from.map_or(4 * g.zmin, |b| b.z_on);
            let off = |off| a.z_on >= off || off + 2 <= 4 * self.z;
            if !(from..=4 * self.z + 1).contains(&a.z_on)
                || g.z_off.is_some_and(off)
                || text.chars().count() > LINE_CHARS
            {
                return fail(format!("line {i} is not on at this zoom, or is too long"));
            }
        }
        Ok(())
    }
}
