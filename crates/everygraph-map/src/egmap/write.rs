// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The writer of a map file (§ 2.3): tiles in tile-id order, then arrays, then the
//! directories, the metadata and the first 16 KiB.

use everygraph_core::{ByteSink, Memory, SegVec, usize_of, widen};

use super::pmtiles::{Entry, HEADER_BYTES, Header, Span, encode_directory, tile_id};
use super::sections::{self, Element, Section, TABLE_ENTRIES, Values};
use super::{
    EgmapError, HEAD_BYTES, HEAD_LEN, MAX_DECODED_BYTES, Metadata, RegionKind, Tile, arrays, gzip,
    invalid,
};

/// What the section table says about the whole map (§ 5.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapInfo {
    /// Nodes of the graph, or of the view the map shows.
    pub nodes: u64,
    /// Regions of the map's region tree, the root included.
    pub regions: u64,
    /// Pairs of the graph, a loop once.
    pub edges: u64,
    /// The `k` of a summary map (§ 7); 0 for a full map.
    pub summary: u32,
}

impl MapInfo {
    /// Why no 1.x file can hold so many nodes or regions, if none can (§ 1).
    pub(super) fn too_many(&self) -> Option<String> {
        let most = u64::from(u32::MAX);
        let (count, what) = if self.nodes > most {
            (self.nodes, "nodes")
        } else if self.regions > most {
            (self.regions, "regions")
        } else {
            return None;
        };
        Some(format!(
            "{count} {what}: .egmap 1 numbers them in 32 bits, and 2^32 or more need .egmap 2.0"
        ))
    }

    /// Why `tile` cannot be a tile of this map (§ 2.4), if it cannot.
    pub(super) fn refuses(&self, tile: &Tile) -> Option<&'static str> {
        let summary = self.summary > 0;
        if summary && !tile.nodes.is_empty() {
            return Some("a summary map holds no nodes");
        }
        if !summary && tile.regions.iter().any(|g| g.kind == RegionKind::Other) {
            return Some("only a summary map has regions of kind other");
        }
        let regions = tile.regions.iter().map(|g| g.id).chain([tile.cover]);
        let nodes = tile.nodes.iter().map(|v| v.id);
        let homes = tile.nodes.iter().map(|v| v.region);
        if regions.chain(homes).any(|id| u64::from(id) >= self.regions)
            || nodes.max().is_some_and(|id| u64::from(id) >= self.nodes)
        {
            return Some("a tile holds an entity the map does not have");
        }
        None
    }
}

/// An array being written.
#[derive(Debug)]
struct Open {
    section: Section,
    buffer: Vec<u8>,
    /// Relative offsets of the chunks written so far, and of the end of the last.
    index: SegVec<u64>,
}

/// Writes a map file into a sink (§ 2.3). Tiles come first, in increasing tile id;
/// then arrays, one at a time; then [`finish`](Self::finish). After a call that fails,
/// every later one is refused: what is in the sink then is no map.
#[derive(Debug)]
pub struct MapWriter<K: ByteSink> {
    sink: K,
    memory: Memory,
    info: MapInfo,
    at: u64,
    entries: SegVec<Entry>,
    zooms: Option<(u8, u8)>,
    tile_bytes: u64,
    sections: Vec<Section>,
    open: Option<Open>,
    failed: bool,
}

/// The largest leaf directory, in entries: at most 15 bytes each, so a leaf always
/// decodes within [`MAX_DECODED_BYTES`].
const MAX_LEAF_ENTRIES: usize = 65_536;

impl<K: ByteSink> MapWriter<K> {
    /// A writer into `sink`, which must be empty, for the map `info` describes. Its
    /// directory and chunk indexes are reserved through `memory`.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if `sink` is not empty, or if the map has 2^32 nodes or
    /// regions or more.
    pub fn create(sink: K, memory: &Memory, info: MapInfo) -> Result<Self, EgmapError> {
        if !sink.is_empty() {
            return Err(invalid("a map is written into an empty sink"));
        }
        if let Some(what) = info.too_many() {
            return Err(invalid(what));
        }
        Ok(Self {
            sink,
            memory: memory.clone(),
            info,
            at: HEAD_BYTES,
            entries: SegVec::new(memory, "map directory"),
            zooms: None,
            tile_bytes: 0,
            sections: Vec::new(),
            open: None,
            failed: false,
        })
    }

    fn attempt<T>(
        &mut self,
        call: impl FnOnce(&mut Self) -> Result<T, EgmapError>,
    ) -> Result<T, EgmapError> {
        if self.failed {
            return Err(invalid("an earlier call failed"));
        }
        let result = call(self);
        self.failed = result.is_err();
        result
    }

    /// Encodes, compresses and appends `tile`.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if the tile breaks a rule of § 4.3, does not follow the
    /// last tile in tile-id order, holds nodes in a summary map, or comes after an
    /// array; [`EgmapError::Write`] or [`EgmapError::Memory`] from the sink and the
    /// budget.
    pub fn add_tile(&mut self, tile: &Tile) -> Result<(), EgmapError> {
        self.attempt(|w| w.tile(tile))
    }

    fn tile(&mut self, tile: &Tile) -> Result<(), EgmapError> {
        if !self.sections.is_empty() || self.open.is_some() {
            return Err(invalid("tiles come before the arrays"));
        }
        if let Some(what) = self.info.refuses(tile) {
            return Err(invalid(what));
        }
        let packed = gzip::compress(&tile.encode()?);
        let id = tile_id(tile.z, tile.x, tile.y);
        let last = self
            .entries
            .len()
            .checked_sub(1)
            .and_then(|i| self.entries.get(i));
        if last.is_some_and(|e| e.id >= id) {
            return Err(invalid("tiles must come in increasing tile id"));
        }
        self.entries.try_push(Entry {
            id,
            offset: self.tile_bytes,
            len: widen(packed.len()),
            run: 1,
        })?;
        self.sink.write_at(self.at, &packed)?;
        self.at += widen(packed.len());
        self.tile_bytes += widen(packed.len());
        let (lo, hi) = self.zooms.unwrap_or((tile.z, tile.z));
        self.zooms = Some((lo.min(tile.z), hi.max(tile.z)));
        Ok(())
    }

    /// Starts the array `name` of `element` values, `chunk` values per chunk. The arrays
    /// of a family (`measures.*`, `layers.*`, `attributes.*`, `time.*`) are listed in its
    /// second-level table, which [`finish`](Self::finish) writes (§ 5.4).
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if the name is not valid or taken, if an array is
    /// still open, or if a chunk would decode to less than 1 KiB or more than 1 MiB.
    pub fn begin_array(
        &mut self,
        name: &str,
        element: Element,
        chunk: u32,
    ) -> Result<(), EgmapError> {
        self.attempt(|w| {
            if w.open.is_some() {
                return Err(invalid("an array is still open"));
            }
            if !sections::valid_name(name)
                || element == Element::Table
                || sections::FAMILIES.contains(&name)
                || w.sections.iter().any(|s| s.name == name)
            {
                return Err(invalid(format!("{name:?} is not a free section name")));
            }
            w.begin(name, element, chunk)
        })
    }

    fn begin(&mut self, name: &str, element: Element, chunk: u32) -> Result<(), EgmapError> {
        if !sections::CHUNK_BYTES.contains(&usize_of(chunk).saturating_mul(element.width())) {
            return Err(invalid("a chunk decodes to 1 KiB to 1 MiB"));
        }
        let mut index = SegVec::new(&self.memory, "map chunk index");
        index.try_push(0)?;
        self.open = Some(Open {
            section: Section {
                name: name.to_owned(),
                element,
                chunk,
                count: 0,
                offset: self.at,
                len: 0,
            },
            buffer: Vec::new(),
            index,
        });
        Ok(())
    }

    /// Appends `values` to the open array.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if no array is open, the values are of another type, or
    /// one breaks § 1 (a float that is not finite or is −0.0, too long a decimal);
    /// [`EgmapError::Write`] or [`EgmapError::Memory`] from the sink and the budget.
    pub fn write_values(&mut self, values: Values<'_>) -> Result<(), EgmapError> {
        self.attempt(|w| w.values(values))
    }

    fn values(&mut self, values: Values<'_>) -> Result<(), EgmapError> {
        let open = self
            .open
            .as_mut()
            .ok_or_else(|| invalid("no array is open"))?;
        if values.element() != open.section.element {
            return Err(invalid(format!(
                "array {} holds another type",
                open.section.name
            )));
        }
        let width = open.section.element.width();
        let per_chunk = usize_of(open.section.chunk);
        let mut done = 0;
        while done < values.len() {
            let room = per_chunk - open.buffer.len() / width;
            let take = room.min(values.len() - done);
            values.append(done..done + take, &mut open.buffer)?;
            done += take;
            if open.buffer.len() == per_chunk * width {
                Self::flush(&mut self.sink, &mut self.at, open)?;
            }
        }
        open.section.count += widen(values.len());
        Ok(())
    }

    fn flush(sink: &mut K, at: &mut u64, open: &mut Open) -> Result<(), EgmapError> {
        let packed = gzip::compress(&open.buffer);
        sink.write_at(*at, &packed)?;
        *at += widen(packed.len());
        open.index.try_push(*at - open.section.offset)?;
        open.buffer.clear();
        Ok(())
    }

    /// Ends the open array: its last chunk, then its chunk index.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if no array is open; [`EgmapError::Write`] from the sink.
    pub fn end_array(&mut self) -> Result<(), EgmapError> {
        let section = self.attempt(Self::end)?;
        self.sections.push(section);
        Ok(())
    }

    fn end(&mut self) -> Result<Section, EgmapError> {
        let mut open = self
            .open
            .take()
            .ok_or_else(|| invalid("no array is open"))?;
        if !open.buffer.is_empty() {
            Self::flush(&mut self.sink, &mut self.at, &mut open)?;
        }
        for part in open.index.segments() {
            self.sink.write_at(self.at, &sections::index_bytes(part))?;
            self.at += widen(part.len()) * 8;
        }
        open.section.len = self.at - open.section.offset;
        Ok(open.section)
    }

    /// Writes the second-level table of each family that has arrays, and gives the
    /// entries of the section table: those tables and the other arrays, by name.
    fn tables(&mut self) -> Result<Vec<Section>, EgmapError> {
        let all = std::mem::take(&mut self.sections);
        let (mut listed, mut head) = (Vec::new(), Vec::new());
        for s in all {
            match sections::family(&s.name) {
                Some(family) => listed.push((family, s)),
                None => head.push(s),
            }
        }
        for family in sections::FAMILIES {
            let own: Vec<&Section> = listed
                .iter()
                .filter(|(f, _)| *f == family)
                .map(|(_, s)| s)
                .collect();
            if own.is_empty() {
                continue;
            }
            if own.len() > usize_of(TABLE_ENTRIES) {
                return Err(invalid(format!(
                    "{} arrays of {family}: a second-level table holds {TABLE_ENTRIES}",
                    own.len()
                )));
            }
            self.begin(family, Element::Table, TABLE_ENTRIES)?;
            if let Some(open) = &mut self.open {
                open.section.count = widen(own.len());
                open.buffer = sections::encode_entries(own);
            }
            head.push(self.end()?);
        }
        head.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(head)
    }

    /// Writes the second-level tables, the directories, the metadata, the section table
    /// and the header, makes the file durable, and gives the sink back.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if an array is open, the metadata breaks § 2.2 for this
    /// map or decodes to more than 1 MiB, the arrays are not those of § 5.3 to § 5.6 for
    /// it, or the directory cannot fit the first 16 KiB; [`EgmapError::Write`] from the
    /// sink.
    pub fn finish(mut self, metadata: &Metadata) -> Result<K, EgmapError> {
        self.attempt(|w| w.close(metadata))?;
        Ok(self.sink)
    }

    fn close(&mut self, metadata: &Metadata) -> Result<(), EgmapError> {
        if self.open.is_some() {
            return Err(invalid("an array is still open"));
        }
        self.sections.sort_by(|a, b| a.name.cmp(&b.name));
        let text = metadata.to_json().to_string();
        if text.len() > MAX_DECODED_BYTES {
            return Err(invalid("the metadata is larger than 1 MiB"));
        }
        // What the reader refuses, the writer does not write.
        Metadata::parse(&text, &self.info)
            .and_then(|m| arrays::check(&self.info, &m, &self.sections, &[]))
            .map_err(EgmapError::of_input)?;
        let head = self.tables()?;
        let table = sections::encode_table(&self.info, &head);
        let room = HEAD_LEN
            .checked_sub(HEADER_BYTES + table.len())
            .ok_or_else(|| invalid("the section table does not fit the first 16 KiB"))?;
        let leaves_start = self.at;
        let root = self.directories(room)?;
        let leaves = Span {
            offset: leaves_start,
            len: self.at - leaves_start,
        };
        let meta = gzip::compress(text.as_bytes());
        let metadata_span = Span {
            offset: self.at,
            len: widen(meta.len()),
        };
        self.sink.write_at(self.at, &meta)?;
        self.at += widen(meta.len());
        self.sink.set_len(self.at)?;
        let (min_zoom, max_zoom) = self.zooms.unwrap_or((0, 0));
        let header = Header {
            root: Span {
                offset: widen(HEADER_BYTES),
                len: widen(root.len()),
            },
            metadata: metadata_span,
            leaves,
            tiles: Span {
                offset: HEAD_BYTES,
                len: self.tile_bytes,
            },
            tile_count: widen(self.entries.len()),
            min_zoom,
            max_zoom,
        };
        let mut head = Vec::new();
        head.extend_from_slice(&header.encode());
        head.extend_from_slice(&root);
        head.extend_from_slice(&table);
        // The head makes the file a map: all that it points to is durable before it.
        self.sink.sync()?;
        self.sink.write_at(0, &head)?;
        self.sink.sync()?;
        Ok(())
    }

    /// Writes the leaf directories at the current offset, if any are needed, and gives
    /// the compressed root directory, which must fit in `room` bytes.
    fn directories(&mut self, room: usize) -> Result<Vec<u8>, EgmapError> {
        let count = self.entries.len();
        let chunk = |range: std::ops::Range<usize>| -> Vec<Entry> {
            range.filter_map(|i| self.entries.get(i).copied()).collect()
        };
        if count <= MAX_LEAF_ENTRIES {
            let root = gzip::compress(&encode_directory(&chunk(0..count)));
            if root.len() <= room {
                return Ok(root);
            }
        }
        let start = self.at;
        let mut per_leaf = 4096;
        while per_leaf <= MAX_LEAF_ENTRIES {
            let mut at = start;
            let mut roots = Vec::new();
            for first in (0..count).step_by(per_leaf) {
                let entries = chunk(first..count.min(first + per_leaf));
                let leaf = gzip::compress(&encode_directory(&entries));
                roots.push(Entry {
                    id: entries[0].id,
                    offset: at - start,
                    len: widen(leaf.len()),
                    run: 0,
                });
                self.sink.write_at(at, &leaf)?;
                at += widen(leaf.len());
            }
            let root = gzip::compress(&encode_directory(&roots));
            if root.len() <= room {
                self.at = at;
                return Ok(root);
            }
            per_leaf *= 2;
        }
        Err(invalid(format!(
            "{count} tiles do not fit a root directory and one level of leaves"
        )))
    }
}
