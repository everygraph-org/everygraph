// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The reader of a map file (§ 2.4): on open the first 16 KiB, the metadata and the
//! second-level tables; then a directory or two and one tile, or one chunk, per request.

use std::collections::BTreeSet;
use std::ops::Range;

use everygraph_core::{ByteSource, le, widen};

use super::metadata::{MAX_TEXT, Metadata};
use super::pmtiles::{Entry, Header, Span, parse_directory, tile_id, tile_of_id};
use super::sections::{self, Element, Section};
use super::wide::Wide;
use super::write::MapInfo;
use super::{
    EgmapError, HEAD_BYTES, HEAD_LEN, MAX_DECODED_BYTES, RegionKind, Tile, arrays, gzip, invalid,
    malformed, pmtiles,
};

/// The most compressed bytes that can decode within [`MAX_DECODED_BYTES`]: deflate
/// stores incompressible data with 5 bytes per 65,535, and gzip adds 18.
const MAX_PACKED_BYTES: u64 = widen(MAX_DECODED_BYTES) + 4096;

/// A directory and what its entries may reach (§ 2.3).
#[derive(Debug)]
struct Directory {
    entries: Vec<Entry>,
    /// 0 for the root, 1 and 2 for the leaves.
    level: u8,
    /// Its ids are below this.
    ids_end: u64,
    /// The leaves below it end here, relative to the leaf directories.
    leaves_end: u64,
}

/// An open map file.
#[derive(Debug)]
pub struct MapReader<S> {
    source: S,
    header: Header,
    root: Directory,
    info: MapInfo,
    metadata: Metadata,
    sections: Vec<Section>,
    /// The measures and layers that have arrays and no description: `layer l9`.
    undescribed: BTreeSet<String>,
}

impl<S: ByteSource> MapReader<S> {
    /// Opens the map in `source` and checks its header, root directory, section table,
    /// metadata, second-level tables, and the type and length of each array (§ 2.4).
    ///
    /// # Errors
    ///
    /// [`EgmapError::Foreign`] for a file that is not a map, [`EgmapError::OtherVersion`]
    /// for a map of another version, earlier or later, [`EgmapError::Malformed`] for a
    /// broken rule, [`EgmapError::Read`] if the source fails.
    pub fn open(source: S) -> Result<Self, EgmapError> {
        let file_len = source.len();
        let mut head = Vec::new();
        let head_len = usize::try_from(file_len.min(HEAD_BYTES)).unwrap_or(HEAD_LEN);
        head.extend(std::iter::repeat_n(0, head_len));
        source.read_at(0, &mut head)?;
        // Before any other rule, which another version may not have (§ 8).
        sections::check_table_version(&head, pmtiles::table_at(&head))?;
        let header = Header::parse(&head, file_len)?;
        let root_span = span_range(header.root);
        let root_bytes = head
            .get(root_span.clone())
            .ok_or_else(|| malformed("the root directory lies outside the file"))?;
        let root = parse_root(root_bytes, &header)?;
        let table_at = root_span.end;
        let table_end = table_at + sections::table_len(&head[table_at..])?;
        let (info, listed) = sections::parse_table(&head[table_at..table_end], file_len)?;
        let mut skipped = listed.skipped;
        let (tables, mut arrays): (Vec<_>, Vec<_>) = listed
            .sections
            .into_iter()
            .partition(|s| s.element == Element::Table);
        // The text is freed here (§ 9).
        let metadata = Metadata::parse(&read_text(&source, header.metadata)?, &info)?;
        for t in &tables {
            if t.chunks() != 1 {
                return Err(malformed(format!(
                    "the second-level table {} is not one chunk",
                    t.name
                )));
            }
            let listed = sections::parse_entries(&chunk(&source, t, 0)?, file_len, Some(&t.name))?;
            // Collected at their size: a list that is extended has up to twice its bytes (§ 9).
            arrays = arrays.into_iter().chain(listed.sections).collect();
            skipped = skipped.into_iter().chain(listed.skipped).collect();
        }
        let first = Span {
            offset: 0,
            len: widen(table_end),
        };
        let framing = [first, header.metadata, header.leaves, header.tiles];
        let listed = tables.iter().chain(&arrays).map(Section::span);
        let mut spans: Vec<Span> = framing
            .into_iter()
            .chain(listed)
            .chain(skipped.iter().map(|&(_, span)| span))
            .collect();
        spans.retain(|s| s.len > 0);
        spans.sort_unstable_by_key(|s| s.offset);
        if spans.windows(2).any(|w| w[1].offset < w[0].end()) {
            return Err(malformed("two regions of the file overlap"));
        }
        drop(spans);
        arrays.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        arrays::check(&info, &metadata, &arrays, &skipped)?;
        let names = arrays.iter().map(|s| &s.name);
        let undescribed = undescribed(&metadata, names.chain(skipped.iter().map(|s| &s.0)));
        Ok(Self {
            source,
            header,
            root,
            info,
            metadata,
            sections: arrays,
            undescribed,
        })
    }

    /// What the section table says about the map.
    #[must_use]
    pub fn info(&self) -> MapInfo {
        self.info
    }

    /// What the map says of its data (§ 2.2).
    #[must_use]
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// What the file holds that this version does not know, for the user (§ 2.2): the names
    /// of [`Metadata::unknown`], and the measures and layers with arrays that the metadata
    /// does not describe.
    pub fn unknown(&self) -> impl Iterator<Item = String> {
        let undescribed = self.undescribed.iter();
        self.metadata
            .unknown()
            .chain(undescribed.map(|n| format!("{n}: arrays without a description")))
    }

    /// The deepest zoom of the map, which is that of its deepest tile (§ 3.1).
    #[must_use]
    pub fn max_zoom(&self) -> u8 {
        self.header.max_zoom
    }

    /// Where the tiles are in the file.
    pub(super) fn tile_data(&self) -> Span {
        self.header.tiles
    }

    /// The number of tiles.
    #[must_use]
    pub fn tile_count(&self) -> u64 {
        self.header.tile_count
    }

    /// The arrays, by name, those of the second-level tables too. One of an element type
    /// that this version does not know is not there.
    #[must_use]
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The array `name`, if the map has it.
    #[must_use]
    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections
            .binary_search_by(|s| s.name.as_str().cmp(name))
            .ok()
            .map(|i| &self.sections[i])
    }

    /// The array `regions.partner`, unless this version does not know the main measure,
    /// by which the partners were chosen (§ 5.3).
    #[must_use]
    pub fn partners(&self) -> Option<&Section> {
        let main = self.metadata.measures.first()?;
        main.kind
            .element()
            .and_then(|_| self.section("regions.partner"))
    }

    /// The name of region `region`, or `None` for a region without one (§ 5.3). A group
    /// whose value is the empty text has that as its name.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Malformed`] if there is no such region, or if its offsets give a name
    /// of more than 1,024 bytes, whose bytes are then not read; as [`chunk`](Self::chunk).
    pub fn region_name(&self, region: u32) -> Result<Option<String>, EgmapError> {
        let Some(mut names) = RegionNames::new(self) else {
            return Ok(None);
        };
        let name = names.get(region.into())?;
        if name.is_empty() {
            let kinds = self.section("regions.kind");
            let kind = kinds.map(|s| ArrayReader::new(self, s).get(region.into()));
            if kind.transpose()? != Some(RegionKind::Group.code().into()) {
                return Ok(None);
            }
        }
        Ok(Some(name))
    }

    fn read(&self, span: Span, what: &str) -> Result<Vec<u8>, EgmapError> {
        read(&self.source, span, what)
    }

    /// The leaf directory that entry `i` of `above` points to (§ 2.3).
    fn leaf(&self, above: &Directory, i: usize) -> Result<Directory, EgmapError> {
        let entry = &above.entries[i];
        let after = &above.entries[i + 1..];
        let ids_end = after.first().map_or(above.ids_end, |e| e.id);
        let leaves_end = after
            .iter()
            .find(|e| e.run == 0)
            .map_or(above.leaves_end, |e| e.offset);
        // `entry` lies inside the leaf directories, which lie inside the file.
        let span = Span {
            offset: self.header.leaves.offset + entry.offset,
            len: entry.len,
        };
        let packed = self.read(span, "a leaf directory")?;
        let entries = parse_directory(&gzip::decompress(
            &packed,
            MAX_DECODED_BYTES,
            "a leaf directory",
        )?)?;
        if entries.first().is_none_or(|e| e.id != entry.id) {
            return Err(malformed("a leaf directory does not start at its entry"));
        }
        let level = above.level + 1;
        let mut next = entry.offset + entry.len;
        for (i, e) in entries.iter().enumerate() {
            if !(entry.id..ids_end).contains(&e.id) {
                return Err(malformed("a leaf directory holds a foreign id"));
            }
            match e.run {
                0 if level == 1 => {
                    if e.offset != next || e.len > leaves_end.saturating_sub(next) {
                        return Err(malformed("leaf directories share or skip bytes"));
                    }
                    next += e.len;
                }
                1 => {
                    let end = e.offset.checked_add(e.len);
                    if end.is_none_or(|end| end > self.header.tiles.len) {
                        return Err(malformed("a tile lies outside the tile data"));
                    }
                    let last = i.checked_sub(1).map(|i| entries[i]);
                    if last.is_some_and(|l| l.run == 1 && e.offset != l.offset + l.len) {
                        return Err(malformed("tiles share or skip bytes"));
                    }
                }
                _ => {
                    return Err(malformed(
                        "a leaf directory holds a run, or a third level of leaves",
                    ));
                }
            }
        }
        if next != leaves_end {
            return Err(malformed("the leaves do not fill the leaf directories"));
        }
        Ok(Directory {
            entries,
            level,
            ids_end,
            leaves_end,
        })
    }

    /// The tile of `e`.
    pub(super) fn decode(&self, e: &Entry) -> Result<Tile, EgmapError> {
        let span = Span {
            offset: self
                .header
                .tiles
                .offset
                .checked_add(e.offset)
                .ok_or_else(|| malformed("a tile lies past 2^64"))?,
            len: e.len,
        };
        let packed = self.read(span, "a tile")?;
        let tile = Tile::decode(&gzip::decompress(&packed, MAX_DECODED_BYTES, "a tile")?)?;
        if tile_of_id(e.id) != Some((tile.z, tile.x, tile.y)) {
            return Err(malformed(format!(
                "tile {} is not stored under its own id",
                e.id
            )));
        }
        if tile.z > self.header.max_zoom {
            return Err(malformed("a tile past the header's zooms"));
        }
        if let Some(what) = self.info.refuses(&tile) {
            return Err(malformed(what));
        }
        Ok(tile)
    }

    /// The tile `(z, x, y)`, or `None` if the file does not have it: it shows nothing that the
    /// nearest tile above it does not (§ 3.5).
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open), for the directories and the tile it reads.
    pub fn tile(&self, z: u8, x: u32, y: u32) -> Result<Option<Tile>, EgmapError> {
        if z > self.header.max_zoom || x >= 1 << z || y >= 1 << z {
            return Ok(None);
        }
        let id = tile_id(z, x, y);
        let mut below;
        let mut directory = &self.root;
        loop {
            let last = directory.entries.partition_point(|e| e.id <= id);
            let Some(i) = last.checked_sub(1) else {
                return Ok(None);
            };
            let e = &directory.entries[i];
            if e.run == 1 {
                return (e.id == id).then(|| self.decode(e)).transpose();
            }
            below = self.leaf(directory, i)?;
            directory = &below;
        }
    }

    /// Calls `f` with every tile in tile-id order, checking that the tiles fill the
    /// tile data exactly, each byte once.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open), and the first error `f` returns.
    pub fn for_each_tile(
        &self,
        mut f: impl FnMut(Tile) -> Result<(), EgmapError>,
    ) -> Result<(), EgmapError> {
        self.for_each_entry(|e| f(self.decode(e)?))
    }

    /// Calls `f` with the entry of every tile in tile-id order, checking that they are those
    /// that the header says, and fill the tile data.
    pub(super) fn for_each_entry(
        &self,
        mut f: impl FnMut(&Entry) -> Result<(), EgmapError>,
    ) -> Result<(), EgmapError> {
        let (tiles, most) = (self.header.tiles.len, self.header.tile_count);
        let missing = || malformed("the directory does not account for every tile");
        let (mut next, mut count, mut last) = (0_u64, 0_u64, 0);
        self.entries(&self.root, &mut |e| {
            if e.offset != next {
                return Err(malformed("tiles share or skip bytes"));
            }
            // In the tile data, which `open` and `leaf` checked.
            next += e.len;
            count += 1;
            last = e.id;
            if count > most {
                return Err(missing());
            }
            f(e)
        })?;
        if next != tiles || count != most {
            return Err(missing());
        }
        if tile_of_id(last).map(|(z, ..)| z) != Some(self.max_zoom()) {
            return Err(malformed("the header's zooms are not those of the tiles"));
        }
        Ok(())
    }

    /// Calls `f` with every tile entry of `directory` and of the leaves below it.
    fn entries(
        &self,
        directory: &Directory,
        f: &mut impl FnMut(&Entry) -> Result<(), EgmapError>,
    ) -> Result<(), EgmapError> {
        for (i, e) in directory.entries.iter().enumerate() {
            if e.run == 0 {
                self.entries(&self.leaf(directory, i)?, f)?;
            } else {
                f(e)?;
            }
        }
        Ok(())
    }

    /// The little-endian bytes of chunk `i` of `section`: exactly its values.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if there is no chunk `i`; [`EgmapError::Malformed`] if
    /// the index or the chunk breaks § 5.2; [`EgmapError::Read`] if the source fails.
    pub fn chunk(&self, section: &Section, i: u64) -> Result<Vec<u8>, EgmapError> {
        chunk(&self.source, section, i)
    }

    /// The bytes of chunk `i` of `section`, which an index of the file puts at `place` in the
    /// section, inside its chunks.
    pub(super) fn chunk_at(
        &self,
        section: &Section,
        i: u64,
        place: Range<u64>,
    ) -> Result<Vec<u8>, EgmapError> {
        chunk_at(&self.source, section, i, place)
    }

    /// Where chunk `i` of `section` is in the section.
    pub(super) fn chunk_place(&self, section: &Section, i: u64) -> Result<Range<u64>, EgmapError> {
        place(&self.source, section, i)
    }

    /// Checks the index of an array without values, whose chunks no read checks: it is
    /// all of the array, and its one offset is 0 (§ 5.2).
    pub(super) fn check_empty(&self, section: &Section) -> Result<(), EgmapError> {
        let mut end = [0_u8; 8];
        self.source.read_at(section.offset, &mut end)?;
        if section.len != 8 || end != [0; 8] {
            return Err(malformed(format!(
                "section {}: bytes in an array of no value",
                section.name
            )));
        }
        Ok(())
    }
}

/// The measures and layers among the arrays `names` that `metadata` does not describe, as
/// `layer l9`.
fn undescribed<'a>(
    metadata: &Metadata,
    names: impl Iterator<Item = &'a String>,
) -> BTreeSet<String> {
    let measures: BTreeSet<&str> = metadata.measures.iter().map(|m| m.name.as_str()).collect();
    let mut found = BTreeSet::new();
    for name in names {
        let mut parts = name.split('.');
        let (what, name, there) = match (parts.next(), parts.next()) {
            (Some("layers"), Some(name)) => ("layer ", name, metadata.layers.contains_key(name)),
            (Some("measures"), Some(name)) => ("measure ", name, measures.contains(name)),
            _ => continue,
        };
        if !there {
            found.insert([what, name].concat());
        }
    }
    found
}

/// The bytes of `span`, refused unread when they could not decode within the cap.
fn read(source: &impl ByteSource, span: Span, what: &str) -> Result<Vec<u8>, EgmapError> {
    if span.len > MAX_PACKED_BYTES {
        return Err(malformed(format!("{what} is larger than its cap")));
    }
    let len = usize::try_from(span.len)
        .map_err(|_| malformed(format!("{what} is larger than its cap")))?;
    let mut buf = Vec::new();
    buf.extend(std::iter::repeat_n(0, len));
    source.read_at(span.offset, &mut buf)?;
    Ok(buf)
}

fn read_text(source: &impl ByteSource, span: Span) -> Result<String, EgmapError> {
    let packed = read(source, span, "the metadata")?;
    let text = gzip::decompress(&packed, MAX_DECODED_BYTES, "the metadata")?;
    String::from_utf8(text).map_err(|_| malformed("the metadata is not UTF-8"))
}

/// Where chunk `i` of `section` is, relative to the section, as the chunk index says.
fn place(source: &impl ByteSource, section: &Section, i: u64) -> Result<Range<u64>, EgmapError> {
    if i >= section.chunks() {
        return Err(invalid(format!(
            "section {} has no chunk {i}",
            section.name
        )));
    }
    let bad = |what: &str| malformed(format!("section {}: {what}", section.name));
    let index = section.index_start().unwrap_or(0);
    let mut pair = [0_u8; 16];
    source.read_at(section.offset + index + 8 * i, &mut pair)?;
    let span = section.chunk_span(le::u64_at(&pair, 0), le::u64_at(&pair, 8))?;
    if i == 0 && span.start != 0 || i + 1 == section.chunks() && span.end != index {
        return Err(bad("the chunks do not fill it"));
    }
    Ok(span)
}

/// See [`MapReader::chunk`].
fn chunk(source: &impl ByteSource, section: &Section, i: u64) -> Result<Vec<u8>, EgmapError> {
    chunk_at(source, section, i, place(source, section, i)?)
}

/// The bytes of chunk `i` of `section`, which is at `place` in the section.
fn chunk_at(
    source: &impl ByteSource,
    section: &Section,
    i: u64,
    place: Range<u64>,
) -> Result<Vec<u8>, EgmapError> {
    let bad = |what: &str| malformed(format!("section {}: {what}", section.name));
    let span = Span {
        offset: section.offset + place.start,
        len: place.end - place.start,
    };
    let want = section.chunk_bytes(i);
    let bytes = gzip::decompress(&read(source, span, "a chunk")?, want, "a chunk")?;
    if bytes.len() != want {
        return Err(bad("a chunk is short"));
    }
    match section.element.refuses(&bytes) {
        Some(what) => Err(bad(what)),
        None => Ok(bytes),
    }
}

/// The root directory in `packed`: its tiles lie inside the tile data, and its leaves in
/// order inside the leaf directories, from their start. That the leaves fill them is
/// checked with each leaf.
fn parse_root(packed: &[u8], header: &Header) -> Result<Directory, EgmapError> {
    let entries = parse_directory(&gzip::decompress(
        packed,
        MAX_DECODED_BYTES,
        "the root directory",
    )?)?;
    if entries.first().is_none_or(|e| e.id != 0) {
        return Err(malformed("a map without the tile of zoom 0"));
    }
    let mut leaves = None;
    for e in &entries {
        let end = e.offset.checked_add(e.len);
        let inside = |len| end.is_some_and(|end| end <= len);
        match e.run {
            0 => {
                let ordered = leaves.map_or(e.offset == 0, |last| last <= e.offset);
                if !ordered || !inside(header.leaves.len) {
                    return Err(malformed("leaf directories share or skip bytes"));
                }
                leaves = end;
            }
            1 if inside(header.tiles.len) => {}
            1 => {
                return Err(malformed(
                    "a root directory entry points outside the tile data",
                ));
            }
            _ => return Err(malformed("a directory entry repeats a tile")),
        }
    }
    if leaves.is_none() && header.leaves.len > 0 {
        return Err(malformed("the leaves do not fill the leaf directories"));
    }
    Ok(Directory {
        entries,
        level: 0,
        ids_end: u64::MAX,
        leaves_end: header.leaves.len,
    })
}

fn span_range(s: Span) -> Range<usize> {
    let start = usize::try_from(s.offset).unwrap_or(usize::MAX);
    let end = usize::try_from(s.end()).unwrap_or(usize::MAX);
    start.min(end)..end
}

/// The values of an array, read through a cache of one chunk.
#[derive(Debug)]
pub(super) struct ArrayReader<'r, S> {
    reader: &'r MapReader<S>,
    section: &'r Section,
    chunk: Option<(u64, Vec<u8>)>,
}

impl<'r, S: ByteSource> ArrayReader<'r, S> {
    pub(super) fn new(reader: &'r MapReader<S>, section: &'r Section) -> Self {
        Self {
            reader,
            section,
            chunk: None,
        }
    }

    /// The number of values.
    pub(super) fn count(&self) -> u64 {
        self.section.count
    }

    /// The little-endian bytes of value `i`.
    pub(super) fn bytes(&mut self, i: u64) -> Result<&[u8], EgmapError> {
        let s = self.section;
        if i >= s.count {
            return Err(malformed(format!("section {} has no value {i}", s.name)));
        }
        let c = i / u64::from(s.chunk);
        if self.chunk.as_ref().is_none_or(|(k, _)| *k != c) {
            self.chunk = None;
            self.chunk = Some((c, self.reader.chunk(s, c)?));
        }
        let w = s.element.width();
        let at = usize::try_from(i - c * u64::from(s.chunk)).unwrap_or(usize::MAX) * w;
        Ok(self.chunk.as_ref().map_or(&[][..], |(_, b)| &b[at..at + w]))
    }

    /// Value `i` of an unsigned type, widened.
    pub(super) fn get(&mut self, i: u64) -> Result<u64, EgmapError> {
        let mut word = [0_u8; 8];
        let bytes = self.bytes(i)?;
        word[..bytes.len()].copy_from_slice(bytes);
        Ok(u64::from_le_bytes(word))
    }

    /// Value `i` of an unsigned type of at most 32 bits.
    pub(super) fn id(&mut self, i: u64) -> Result<u32, EgmapError> {
        self.get(i).map(|v| u32::try_from(v).unwrap_or(u32::MAX))
    }

    /// Value `i` of a type of floats; `None` in an array of another type.
    pub(super) fn float(&mut self, i: u64) -> Result<Option<f64>, EgmapError> {
        let element = self.section.element;
        Ok(element.float(self.bytes(i)?))
    }

    /// Value `i` of an integer or decimal type, exactly.
    pub(super) fn wide(&mut self, i: u64) -> Result<Wide, EgmapError> {
        let element = self.section.element;
        Ok(element.integer(self.bytes(i)?))
    }
}

/// The names of the regions (§ 5.3).
pub(super) struct RegionNames<'r, S> {
    offsets: ArrayReader<'r, S>,
    bytes: ArrayReader<'r, S>,
}

impl<'r, S: ByteSource> RegionNames<'r, S> {
    /// `None` when the map names no region.
    pub(super) fn new(reader: &'r MapReader<S>) -> Option<Self> {
        let array = |name| reader.section(name).map(|s| ArrayReader::new(reader, s));
        Some(Self {
            offsets: array("regions.name.offsets")?,
            bytes: array("regions.name.bytes")?,
        })
    }

    /// Where the name of region `i` lies in the bytes: at most 1,024 of them.
    pub(super) fn span(&mut self, i: u64) -> Result<Range<u64>, EgmapError> {
        let (start, end) = (self.offsets.get(i)?, self.offsets.get(i + 1)?);
        let len = end.checked_sub(start);
        if len.is_none_or(|l| l > widen(MAX_TEXT)) || end > self.bytes.count() {
            return Err(malformed(format!(
                "the name of region {i} is not 0 to {MAX_TEXT} bytes of regions.name.bytes"
            )));
        }
        Ok(start..end)
    }

    pub(super) fn get(&mut self, i: u64) -> Result<String, EgmapError> {
        let mut name = Vec::new();
        for at in self.span(i)? {
            name.extend_from_slice(self.bytes.bytes(at)?);
        }
        String::from_utf8(name)
            .map_err(|_| malformed(format!("the name of region {i} is not UTF-8")))
    }

    /// Whether the names start at 0 and end with the bytes.
    pub(super) fn fill(&mut self) -> Result<bool, EgmapError> {
        let last = self.offsets.count() - 1;
        Ok(self.offsets.get(0)? == 0 && self.offsets.get(last)? == self.bytes.count())
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::{MemorySource, index};

    use super::*;

    #[test]
    fn what_is_past_the_cap_is_not_read() {
        let bytes: Vec<u8> = std::iter::repeat_n(0, index(MAX_PACKED_BYTES) + 1).collect();
        let source = MemorySource::new(bytes);
        let of = |len| read(&source, Span { offset: 0, len }, "it").map(|b| widen(b.len()));
        assert_eq!(of(MAX_PACKED_BYTES).unwrap(), MAX_PACKED_BYTES);
        let said = of(MAX_PACKED_BYTES + 1).unwrap_err().to_string();
        assert!(said.contains("larger than its cap"), "{said}");
    }
}
