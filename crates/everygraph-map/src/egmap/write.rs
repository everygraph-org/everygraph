// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The writer of a map file (§ 2.3): the tiles in tile-id order as one run, the arrays
//! before and after it, then the directories, the metadata and the first 16 KiB. It
//! compresses tiles and chunks in parallel and writes them in order, so the bytes are those
//! of one thread.

use std::num::NonZeroUsize;

use everygraph_core::{
    ByteSink, ByteSource, Memory, SegVec, WriteError, index, leb128, par, usize_of, widen,
};

use super::pmtiles::{
    Entry, HEADER_BYTES, Header, Span, encode_directory, tile_id, tile_of_id, tiles_above,
};
use super::sections::{self, Element, Section, TABLE_ENTRIES, Values};
use super::{
    EgmapError, HEAD_BYTES, HEAD_LEN, MAX_DECODED_BYTES, MAX_ZOOM, Metadata, RegionKind, Tile,
    arrays, gzip, invalid,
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
    /// Why no map can hold so many nodes or regions, if none can (§ 1).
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
            "{count} {what}: a map numbers them in 32 bits, and has fewer than 2^32"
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

/// The bytes of whole chunks that wait to be compressed together.
const WAITING: usize = 2 << 20;

/// The most bytes that a writer reserves for an open array of `count` values of `width` bytes
/// in chunks of `chunk` values: the chunks that wait, as many bytes compressed, and the index
/// of the chunks while it doubles.
pub(crate) fn array_bytes(count: u64, width: usize, chunk: u32) -> u64 {
    let bytes = waiting(width, chunk);
    let waiting = widen(bytes / (usize_of(chunk) * width));
    let index = 24 * (count.div_ceil(chunk.into()) + 64);
    widen(bytes) + gzip::bound(widen(bytes), waiting) + index
}

/// The bytes of the whole chunks that wait: one chunk at least.
fn waiting(width: usize, chunk: u32) -> usize {
    let bytes = usize_of(chunk) * width;
    (WAITING / bytes).max(1) * bytes
}

/// An array being written: its chunks go, compressed, to a place that the caller has.
#[derive(Debug)]
struct Packing {
    /// Its offset and its length are known at the end.
    section: Section,
    /// The bytes of the values that wait.
    buffer: SegVec<u8>,
    /// Relative offsets of the chunks written so far, and of the end of the last.
    index: SegVec<u64>,
    memory: Memory,
}

impl Packing {
    fn new(memory: &Memory, name: &str, element: Element, chunk: u32) -> Result<Self, EgmapError> {
        let width = element.width();
        if !sections::CHUNK_BYTES.contains(&usize_of(chunk).saturating_mul(width)) {
            return Err(invalid("a chunk decodes to 1 KiB to 1 MiB"));
        }
        let mut buffer = SegVec::new(memory, "map chunks");
        buffer.try_reserve(waiting(width, chunk))?;
        let mut index = SegVec::new(memory, "map chunk index");
        index.try_push(0)?;
        Ok(Self {
            section: Section {
                name: name.to_owned(),
                element,
                chunk,
                count: 0,
                offset: 0,
                len: 0,
            },
            buffer,
            index,
            memory: memory.clone(),
        })
    }

    /// Adds `values`, and hands the bytes of the chunks that are whole to `put`, in order.
    fn push(
        &mut self,
        values: Values<'_>,
        mut put: impl FnMut(&[u8]) -> Result<(), WriteError>,
    ) -> Result<(), EgmapError> {
        if values.element() != self.section.element {
            return Err(invalid(format!(
                "array {} holds another type",
                self.section.name
            )));
        }
        let width = self.section.element.width();
        let most = waiting(width, self.section.chunk);
        let mut done = 0;
        while done < values.len() {
            let waiting = self.buffer.len();
            let take = ((most - waiting) / width).min(values.len() - done);
            self.buffer.try_resize(waiting + take * width, 0)?;
            let room = self.buffer.as_mut_slice().unwrap_or_default();
            values.put(done..done + take, &mut room[waiting..])?;
            done += take;
            if self.buffer.len() == most {
                self.flush(&mut put)?;
            }
        }
        self.section.count += widen(values.len());
        Ok(())
    }

    /// Compresses what waits and hands it to `put`.
    fn flush(
        &mut self,
        put: &mut impl FnMut(&[u8]) -> Result<(), WriteError>,
    ) -> Result<(), EgmapError> {
        let bytes = usize_of(self.section.chunk) * self.section.element.width();
        let grain = NonZeroUsize::new(bytes).unwrap_or(NonZeroUsize::MIN);
        let packed = par::map_ranges(self.buffer.len(), grain, |r| {
            gzip::compress(&self.memory, &gzip::all(&self.buffer)[r])
        });
        let mut end = self.len();
        for chunk in packed {
            let chunk = chunk?;
            put(gzip::all(&chunk))?;
            end += widen(chunk.len());
            self.index.try_push(end)?;
        }
        self.buffer.clear();
        Ok(())
    }

    /// The bytes of the chunks so far.
    fn len(&self) -> u64 {
        let last = self.index.len().checked_sub(1);
        last.and_then(|i| self.index.get(i)).copied().unwrap_or(0)
    }
}

/// An array whose chunks wait in a scratch space until the map takes them
/// ([`MapWriter::add_spooled`]): how arrays that are made together are written one after
/// another.
#[derive(Debug)]
pub(crate) struct Spooled {
    packing: Packing,
    /// Where its chunks start in the scratch space.
    base: u64,
}

impl Spooled {
    pub(crate) fn new(
        memory: &Memory,
        (name, element, chunk): (&str, Element, u32),
        base: u64,
    ) -> Result<Self, EgmapError> {
        let packing = Packing::new(memory, name, element, chunk)?;
        Ok(Self { packing, base })
    }

    /// The most bytes of scratch that `count` values of `width` bytes take in chunks of
    /// `chunk` values.
    pub(crate) fn scratch(count: u64, width: usize, chunk: u32) -> u64 {
        gzip::bound(count * widen(width), count.div_ceil(chunk.into()))
    }

    /// Appends `values`; `scratch` is the same for every call.
    pub(crate) fn write<K: ByteSink>(
        &mut self,
        values: Values<'_>,
        scratch: &mut K,
    ) -> Result<(), EgmapError> {
        let mut at = self.base + self.packing.len();
        self.packing.push(values, put(scratch, &mut at))
    }

    /// Writes its last chunk.
    fn end<K: ByteSink>(&mut self, scratch: &mut K) -> Result<(), EgmapError> {
        let mut at = self.base + self.packing.len();
        self.packing.flush(&mut put(scratch, &mut at))
    }
}

/// Appends to `sink` at `at`.
fn put<'a, K: ByteSink>(
    sink: &'a mut K,
    at: &'a mut u64,
) -> impl FnMut(&[u8]) -> Result<(), WriteError> + 'a {
    |bytes| {
        sink.write_at(*at, bytes)?;
        *at += widen(bytes.len());
        Ok(())
    }
}

/// The most bytes of the [`Directory`] of `tiles` tiles, with those of its last segment, or of its
/// first one while that doubles. A length takes at most 3 bytes. A step from one id to the next
/// takes a byte more for each 7 bits, and all of them together are no more than the ids of a map:
/// so many of `2^14` or more it has no room for.
pub(crate) fn directory_bytes(tiles: u64) -> u64 {
    let ids = tiles_above(MAX_ZOOM + 1);
    let steps = (0..5).map(|sevens| tiles.min(ids >> (7 * sevens)));
    3 * tiles + steps.sum::<u64>() + (3 << DIRECTORY_BITS >> 1)
}

/// The tiles so far, in the order of their ids and of their bytes, which follow one another:
/// for each its id less that of the one before, and its length, in 7 bits a byte.
#[derive(Debug)]
struct Directory {
    bytes: SegVec<u8>,
    count: u64,
    /// The id of the last tile.
    last: u64,
}

/// The next of the integers of 7 bits a byte that are in `bytes`; `None` at their end.
pub(crate) fn next_int(bytes: &mut impl Iterator<Item = u8>) -> Option<u64> {
    let (mut value, mut shift) = (0, 0);
    loop {
        let byte = bytes.next()?;
        value |= u64::from(byte & 0x7F) << shift;
        shift += 7;
        if byte < 0x80 {
            return Some(value);
        }
    }
}

/// The bits of the bytes of a segment of it: 1 MiB.
const DIRECTORY_BITS: u32 = 20;

impl Directory {
    /// Grows by a segment at a time, once it has one.
    fn new(memory: &Memory) -> Self {
        Self {
            bytes: SegVec::with_segment_bits(memory, "map directory", DIRECTORY_BITS),
            count: 0,
            last: 0,
        }
    }

    fn push(&mut self, id: u64, len: u64) -> Result<(), EgmapError> {
        if self.count == 0 && id != 0 {
            return Err(invalid("the first tile of a map is that of zoom 0"));
        }
        if self.count > 0 && id <= self.last {
            return Err(invalid("tiles must come in increasing tile id"));
        }
        for value in [id - self.last, len] {
            let mut room = [0; leb128::MAX_BYTES];
            self.bytes
                .try_extend_from_slice(leb128::encode(value, &mut room))?;
        }
        (self.count, self.last) = (self.count + 1, id);
        Ok(())
    }

    fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        let mut bytes = self.bytes.iter().copied();
        let mut next = move || next_int(&mut bytes);
        let (mut id, mut offset) = (0, 0);
        std::iter::from_fn(move || {
            id += next()?;
            let len = next()?;
            let entry = Entry {
                id,
                offset,
                len,
                run: 1,
            };
            offset += len;
            Some(entry)
        })
    }
}

/// Writes a map file into a sink (§ 2.3): the tiles in increasing tile id, as one run, and
/// the arrays, one at a time, before and after it; then [`finish`](Self::finish). After a
/// call that fails, every later one is refused: what is in the sink then is no map.
#[derive(Debug)]
pub struct MapWriter<K: ByteSink> {
    sink: K,
    memory: Memory,
    info: MapInfo,
    at: u64,
    directory: Directory,
    /// The run of the tiles so far.
    tiles: Span,
    sections: Vec<Section>,
    open: Option<Packing>,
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
            directory: Directory::new(memory),
            tiles: Span {
                offset: HEAD_BYTES,
                len: 0,
            },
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

    /// Appends the tiles that `make` gives for `0..count`, in this order. They are made, encoded and
    /// compressed in parallel and wait for one another: the caller bounds what `count` of them take.
    ///
    /// # Errors
    ///
    /// The first error of `make`; [`EgmapError::Invalid`] if a tile breaks a rule of § 4.3,
    /// does not follow the last one in tile-id order, or holds nodes in a summary map, or if
    /// an array came after the tiles before it; [`EgmapError::Write`] or
    /// [`EgmapError::Memory`] from the sink and the budget.
    pub fn add_tiles<E: From<EgmapError> + Send>(
        &mut self,
        count: usize,
        make: impl Fn(usize) -> Result<Tile, E> + Send + Sync,
    ) -> Result<(), E> {
        if self.failed {
            return Err(invalid("an earlier call failed").into());
        }
        let (info, memory) = (self.info, self.memory.clone());
        let packed = par::map_ranges(count, NonZeroUsize::MIN, |r| -> Result<_, E> {
            let tile = make(r.start)?;
            match info.refuses(&tile) {
                Some(what) => Err(invalid(what).into()),
                None => {
                    let packed = gzip::compress(&memory, &tile.encode()?);
                    let mut packed = packed.map_err(EgmapError::from)?;
                    packed.shrink_to_fit();
                    Ok(((tile.z, tile.x, tile.y), packed))
                }
            }
        });
        let result = packed.into_iter().try_for_each(|tile| {
            let (place, packed) = tile?;
            Ok(self.tile(place, gzip::all(&packed))?)
        });
        self.failed = result.is_err();
        result
    }

    fn tile(&mut self, (z, x, y): (u8, u32, u32), packed: &[u8]) -> Result<(), EgmapError> {
        if self.open.is_some() {
            return Err(invalid("an array is still open"));
        }
        if self.directory.count == 0 {
            self.tiles.offset = self.at;
        } else if self.at != self.tiles.offset + self.tiles.len {
            return Err(invalid("an array came between two tiles"));
        }
        self.directory.push(tile_id(z, x, y), widen(packed.len()))?;
        put(&mut self.sink, &mut self.at)(packed)?;
        self.tiles.len += widen(packed.len());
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
            w.free(name, element)?;
            w.begin(name, element, chunk)
        })
    }

    /// Checks that an array `name` of `element` values can be added now.
    fn free(&self, name: &str, element: Element) -> Result<(), EgmapError> {
        if self.open.is_some() {
            return Err(invalid("an array is still open"));
        }
        if !sections::valid_name(name)
            || element == Element::Table
            || sections::FAMILIES.contains(&name)
            || self.sections.iter().any(|s| s.name == name)
        {
            return Err(invalid(format!("{name:?} is not a free section name")));
        }
        Ok(())
    }

    fn begin(&mut self, name: &str, element: Element, chunk: u32) -> Result<(), EgmapError> {
        let mut open = Packing::new(&self.memory, name, element, chunk)?;
        open.section.offset = self.at;
        self.open = Some(open);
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
        self.attempt(|w| {
            let open = w.open.as_mut().ok_or_else(|| invalid("no array is open"))?;
            open.push(values, put(&mut w.sink, &mut w.at))
        })
    }

    /// Ends the open array: its last chunk, then its chunk index.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if no array is open; [`EgmapError::Write`] from the sink.
    pub fn end_array(&mut self) -> Result<(), EgmapError> {
        self.end_pages().map(drop)
    }

    /// The same, and gives where each of its chunks starts from the first, and where the last ends.
    pub(crate) fn end_pages(&mut self) -> Result<SegVec<u64>, EgmapError> {
        let (section, index) = self.attempt(Self::end)?;
        self.sections.push(section);
        Ok(index)
    }

    fn end(&mut self) -> Result<(Section, SegVec<u64>), EgmapError> {
        let mut open = self
            .open
            .take()
            .ok_or_else(|| invalid("no array is open"))?;
        open.flush(&mut put(&mut self.sink, &mut self.at))?;
        self.index(open)
    }

    /// Writes the chunk index of an array whose chunks end here.
    fn index(&mut self, packing: Packing) -> Result<(Section, SegVec<u64>), EgmapError> {
        for part in packing.index.segments() {
            put(&mut self.sink, &mut self.at)(&sections::index_bytes(part))?;
        }
        let mut section = packing.section;
        section.len = self.at - section.offset;
        Ok((section, packing.index))
    }

    /// Adds `spooled`, whose chunks are in `scratch`: the bytes of an array written here.
    ///
    /// # Errors
    ///
    /// As [`begin_array`](Self::begin_array) and [`end_array`](Self::end_array);
    /// [`EgmapError::Read`] from the scratch space.
    pub(crate) fn add_spooled<S: ByteSink>(
        &mut self,
        mut spooled: Spooled,
        scratch: &mut S,
    ) -> Result<(), EgmapError> {
        let (section, _) = self.attempt(|w| {
            w.free(
                &spooled.packing.section.name,
                spooled.packing.section.element,
            )?;
            spooled.end(scratch)?;
            let Spooled { mut packing, base } = spooled;
            packing.section.offset = w.at;
            let end = base + packing.len();
            // The room of the chunks that waited.
            let mut buffer = std::mem::replace(
                &mut packing.buffer,
                SegVec::new(&packing.memory, "map chunks"),
            );
            let mut from = base;
            while from < end {
                let len = (end - from).min(widen(buffer.capacity()));
                buffer.try_resize(index(len), 0)?;
                let room = buffer.as_mut_slice().unwrap_or_default();
                scratch.read_at(from, room)?;
                put(&mut w.sink, &mut w.at)(room)?;
                from += len;
            }
            w.index(packing)
        })?;
        self.sections.push(section);
        Ok(())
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
                open.buffer
                    .try_extend_from_slice(&sections::encode_entries(own))?;
            }
            head.push(self.end()?.0);
        }
        head.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(head)
    }

    /// Writes the second-level tables, the directories, the metadata, the section table
    /// and the header, makes the file durable, and gives the sink back.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Invalid`] if an array is open, there is no tile, the metadata breaks § 2.2
    /// for this map or decodes to more than 1 MiB, the arrays are not those of § 5.3 to § 5.6 for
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
        let Some((max_zoom, ..)) =
            tile_of_id(self.directory.last).filter(|_| self.directory.count > 0)
        else {
            return Err(invalid("a map without the tile of zoom 0"));
        };
        self.sections.sort_by(|a, b| a.name.cmp(&b.name));
        let text = metadata.to_text();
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
        let meta = gzip::compress(&self.memory, text.as_bytes())?;
        let meta = gzip::all(&meta);
        let metadata_span = Span {
            offset: self.at,
            len: widen(meta.len()),
        };
        self.sink.write_at(self.at, meta)?;
        self.at += widen(meta.len());
        self.sink.set_len(self.at)?;
        let header = Header {
            root: Span {
                offset: widen(HEADER_BYTES),
                len: widen(root.len()),
            },
            metadata: metadata_span,
            leaves,
            tiles: self.tiles,
            tile_count: self.directory.count,
            max_zoom,
        };
        let mut head = Vec::new();
        head.extend_from_slice(&header.encode());
        head.extend_from_slice(gzip::all(&root));
        let table_at = head.len();
        head.extend_from_slice(&table);
        sections::seal(&mut head, table_at);
        // The head makes the file a map: all that it points to is durable before it.
        self.sink.sync()?;
        self.sink.write_at(0, &head)?;
        self.sink.sync()?;
        Ok(())
    }

    /// Writes the leaf directories at the current offset, if any are needed, and gives
    /// the compressed root directory, which must fit in `room` bytes.
    fn directories(&mut self, room: usize) -> Result<SegVec<u8>, EgmapError> {
        let count = self.directory.count;
        if count <= widen(MAX_LEAF_ENTRIES) {
            let all: Vec<Entry> = self.directory.entries().collect();
            let root = gzip::compress(&self.memory, &encode_directory(&all))?;
            if root.len() <= room {
                return Ok(root);
            }
        }
        let start = self.at;
        let mut per_leaf = 4096;
        while per_leaf <= MAX_LEAF_ENTRIES {
            let mut at = start;
            let mut roots = Vec::new();
            let mut all = self.directory.entries().peekable();
            while all.peek().is_some() {
                let entries: Vec<Entry> = all.by_ref().take(per_leaf).collect();
                let leaf = gzip::compress(&self.memory, &encode_directory(&entries))?;
                roots.push(Entry {
                    id: entries[0].id,
                    offset: at - start,
                    len: widen(leaf.len()),
                    run: 0,
                });
                self.sink.write_at(at, gzip::all(&leaf))?;
                at += widen(leaf.len());
            }
            let root = gzip::compress(&self.memory, &encode_directory(&roots))?;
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};
    use everygraph_oracle::rng::SplitMix64;

    use super::*;

    /// An array that waits in a scratch space is there again chunk by chunk, and holds what
    /// [`array_bytes`] says: no byte more, and less by the index of the chunks at most. The bytes
    /// do not shrink, so that each chunk takes its whole bound.
    #[test]
    fn a_spooled_array_is_whole_and_holds_what_the_plan_says() {
        const MIB: usize = 1 << 20;
        // One flush, some, a chunk that is no power of two, one that is as large as may be, and a
        // part of one.
        for (chunk, count) in [
            (1024, 2 * MIB),
            (1024, 6 * MIB + 7),
            (1000 * 8, 5 * MIB),
            (1 << 20, 3 * MIB + 5),
            (1024, 1),
        ] {
            let mut rng = SplitMix64::new(count as u64);
            let values: Vec<u64> = (0..count.div_ceil(8)).map(|_| rng.next_u64()).collect();
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            let what = format!("{} bytes in chunks of {chunk}", bytes.len());
            let budget = Arc::new(Budget::unlimited());
            let memory = Memory::from(budget.clone());
            let per = u32::try_from(chunk / 8).unwrap();
            // It does not start with the scratch space.
            let mut scratch = MemorySource::new(vec![0]);
            let mut spooled = Spooled::new(&memory, ("a", Element::U64, per), 1).unwrap();
            spooled.write(Values::U64(&values), &mut scratch).unwrap();
            let sink = MemorySource::new(Vec::new());
            let unlimited = Memory::unlimited();
            let mut writer = MapWriter::create(sink, &unlimited, MapInfo::default()).unwrap();
            writer.add_spooled(spooled, &mut scratch).unwrap();

            let chunks = bytes.len().div_ceil(chunk);
            let most = array_bytes(widen(values.len()), 8, per);
            let index_most = widen(24 * (chunks + 64));
            let peak = budget.peak();
            assert!(peak <= most, "{what}: {peak} of {most}");
            if bytes.len() >= WAITING {
                assert!(most - peak <= index_most, "{what}: {peak} of {most}");
            }
            let scratch = scratch.into_inner().len() as u64 - 1;
            assert!(scratch <= Spooled::scratch(widen(values.len()), 8, per));

            let section = &writer.sections[0];
            assert_eq!(section.count, widen(values.len()), "{what}");
            let written = writer.sink.into_inner();
            let data = &written[index(section.offset)..][..index(section.len)];
            let (data, ends) = data.split_at(data.len() - 8 * (chunks + 1));
            let ends: Vec<usize> = (ends.as_chunks().0.iter())
                .map(|&end| index(u64::from_le_bytes(end)))
                .collect();
            assert_eq!((ends[0], ends[chunks]), (0, data.len()), "{what}");
            for (own, ends) in bytes.chunks(chunk).zip(ends.windows(2)) {
                let read = gzip::decompress(&data[ends[0]..ends[1]], chunk, "a chunk").unwrap();
                assert!(read == own, "{what}");
            }
        }
    }
}
