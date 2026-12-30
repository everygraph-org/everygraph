// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A map file laid out byte by byte from §§ 2 and 5 of the text, apart from the crate's
//! writer: for what the writer refuses, or never writes, and a reader must open or
//! refuse.

use std::io::Write;
use std::ops::Range;

use everygraph_map::egmap::{MapInfo, tile_id};
use serde_json::Value;

use super::map::{Map, chunk_of};

/// One array of a section table: `code` need not be a known element.
#[derive(Clone, Debug)]
pub struct Array {
    pub name: String,
    pub code: u8,
    pub width: usize,
    pub chunk: u32,
    /// The bytes of the values, uncompressed.
    pub bytes: Vec<u8>,
    /// The second-level table that lists it, `None` for the section table.
    pub table: Option<String>,
}

/// The parts of a map file, uncompressed.
#[derive(Clone, Debug)]
pub struct Raw {
    pub info: MapInfo,
    /// Tile ids and payloads, in order.
    pub tiles: Vec<(u64, Vec<u8>)>,
    pub zooms: (u8, u8),
    pub arrays: Vec<Array>,
    pub metadata: String,
    /// Entries of a leaf of the last level, and leaves of a leaf of the first; 0 for no
    /// such level.
    pub leaves: (usize, usize),
}

/// The gzip of `bytes`.
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    gzip_at(6, bytes)
}

pub fn gzip_at(level: u32, bytes: &[u8]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(level));
    gz.write_all(bytes).unwrap();
    gz.finish().unwrap()
}

/// An entry of a directory: id, run, length, offset; `u64::MAX` is an offset that follows.
pub type Entry = (u64, u64, u64, u64);

/// A PMTiles directory, gzip.
pub fn directory(entries: &[Entry]) -> Vec<u8> {
    gzip(&plain_directory(entries))
}

/// A PMTiles directory, uncompressed.
pub fn plain_directory(entries: &[Entry]) -> Vec<u8> {
    fn varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    let mut raw = Vec::new();
    varint(&mut raw, entries.len() as u64);
    let mut last = 0;
    for &(id, ..) in entries {
        varint(&mut raw, id - last);
        last = id;
    }
    for &(_, run, ..) in entries {
        varint(&mut raw, run);
    }
    for &(.., len, _) in entries {
        varint(&mut raw, len);
    }
    for &(.., off) in entries {
        varint(&mut raw, if off == u64::MAX { 0 } else { off + 1 });
    }
    raw
}

/// The bytes of the section table, if the file has a whole one.
pub fn table_of(file: &[u8]) -> Option<Range<usize>> {
    let root = u64::from_le_bytes(file.get(16..24)?.try_into().unwrap());
    let start = usize::try_from(root).ok()?.checked_add(127)?;
    let head = file.get(start..start.checked_add(48)?)?;
    let entries = u32::from_le_bytes(head[12..16].try_into().unwrap()) as usize;
    let end = entries.checked_mul(64)?.checked_add(start + 48)?;
    (head.starts_with(b"EGMAPTBL") && end <= file.len().min(16_384)).then_some(start..end)
}

/// Writes the checksum of the head into `file` (§ 5.1), if it has a whole section table.
pub fn seal(file: &mut [u8]) {
    let Some(table) = table_of(file) else { return };
    let at = table.start + 44;
    file[at..at + 4].fill(0);
    let mut crc = u32::MAX;
    for &byte in &file[..table.end] {
        crc = (0..8).fold(crc ^ u32::from(byte), |c, _| {
            c >> 1 ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 }
        });
    }
    file[at..at + 4].copy_from_slice(&(!crc).to_le_bytes());
}

impl Raw {
    /// The parts of `map`, its arrays in chunks as [`Map::write_into`] has them.
    pub fn of(map: &Map, chunk: u32) -> Self {
        let zooms = map.tiles.iter().map(|t| t.z);
        let families = ["attributes", "layers", "measures", "time"];
        let arrays = map.arrays.iter().map(|(name, data)| Array {
            name: name.clone(),
            code: data.element() as u8,
            width: data.element().width(),
            chunk: chunk_of(data.element().width(), chunk),
            bytes: data.bytes(),
            table: families
                .iter()
                .find(|f| name.starts_with(&format!("{f}.")))
                .map(|f| (*f).into()),
        });
        Self {
            info: map.info,
            tiles: map
                .tiles
                .iter()
                .map(|t| (tile_id(t.z, t.x, t.y), t.encode().unwrap()))
                .collect(),
            zooms: (zooms.clone().min().unwrap_or(0), zooms.max().unwrap_or(0)),
            arrays: arrays.collect(),
            metadata: map.metadata.to_text(),
            leaves: (0, 0),
        }
    }

    /// Edits the metadata as JSON.
    pub fn json(mut self, edit: impl FnOnce(&mut Value)) -> Self {
        let mut v = serde_json::from_str(&self.metadata).unwrap();
        edit(&mut v);
        self.metadata = v.to_string();
        self
    }

    /// The bytes of the values of the array `name`.
    pub fn data(&self, name: &str) -> &[u8] {
        let a = self.arrays.iter().find(|a| a.name == name);
        &a.unwrap_or_else(|| panic!("no array {name}")).bytes
    }

    /// Edits the array `name`.
    pub fn array(mut self, name: &str, edit: impl FnOnce(&mut Array)) -> Self {
        let a = self.arrays.iter_mut().find(|a| a.name == name);
        edit(a.unwrap_or_else(|| panic!("no array {name}")));
        self
    }

    /// Adds an array of bytes, listed in the table of its family when `table` names one.
    pub fn with(mut self, name: &str, code: u8, table: Option<&str>) -> Self {
        self.arrays.push(Array {
            name: name.into(),
            code,
            width: 1,
            chunk: 1024,
            bytes: b"later".to_vec(),
            table: table.map(Into::into),
        });
        self
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = vec![0; 16_384];
        let mut entries = Vec::new();
        for (id, payload) in &self.tiles {
            let packed = gzip(payload);
            entries.push((*id, 1, packed.len() as u64, out.len() as u64 - 16_384));
            out.extend(packed);
        }
        let tiles = 16_384..out.len();
        let mut listed: Vec<(Option<String>, Vec<u8>)> = Vec::new();
        for a in &self.arrays {
            let entry = put_array(&mut out, a);
            listed.push((a.table.clone(), entry));
        }
        let entries_of = |table: Option<&String>, listed: &[(Option<String>, Vec<u8>)]| {
            let own = listed.iter().filter(|(t, _)| t.as_ref() == table);
            let mut own: Vec<Vec<u8>> = own.map(|(_, e)| e.clone()).collect();
            own.sort();
            own
        };
        let mut names: Vec<String> = listed.iter().filter_map(|(t, _)| t.clone()).collect();
        names.sort();
        names.dedup();
        for name in names {
            let bytes = entries_of(Some(&name), &listed).concat();
            let table = Array {
                name,
                code: 9,
                width: 64,
                chunk: 16_384,
                bytes,
                table: None,
            };
            let entry = put_array(&mut out, &table);
            listed.push((None, entry));
        }
        let start = out.len();
        let mut root = entries;
        if self.leaves.1 > 0 {
            root = two_levels(&mut out, &root, self.leaves);
        } else if self.leaves.0 > 0 {
            root = root
                .chunks(self.leaves.0)
                .map(|part| put_leaf(&mut out, start, part))
                .collect();
        }
        let leaves = start..out.len();
        let metadata = out.len();
        out.extend(gzip(self.metadata.as_bytes()));
        let metadata = metadata..out.len();
        let root = directory(&root);
        let section = entries_of(None, &listed);
        let mut table = b"EGMAPTBL".to_vec();
        // Version 0.5.
        table.extend([0, 0, 5, 0]);
        table.extend((section.len() as u32).to_le_bytes());
        for v in [self.info.nodes, self.info.regions, self.info.edges] {
            table.extend(v.to_le_bytes());
        }
        table.extend(self.info.summary.to_le_bytes());
        table.extend([0; 4]);
        table.extend(section.concat());
        let mut head = b"PMTiles\x03".to_vec();
        for span in [127..127 + root.len(), metadata, leaves, tiles] {
            head.extend((span.start as u64).to_le_bytes());
            head.extend((span.len() as u64).to_le_bytes());
        }
        for _ in 0..3 {
            head.extend((self.tiles.len() as u64).to_le_bytes());
        }
        head.extend([1, 2, 2, 0, self.zooms.0, self.zooms.1]);
        head.extend([0; 25]);
        assert_eq!(head.len(), 127);
        head.extend(root);
        head.extend(table);
        assert!(head.len() <= 16_384, "the tables pass the head");
        out[..head.len()].copy_from_slice(&head);
        seal(&mut out);
        out
    }
}

/// Appends an array with its chunk index; gives its entry.
fn put_array(out: &mut Vec<u8>, a: &Array) -> Vec<u8> {
    let start = out.len();
    let mut index = vec![0_u64];
    for chunk in a.bytes.chunks(a.chunk as usize * a.width) {
        out.extend(gzip(chunk));
        index.push((out.len() - start) as u64);
    }
    index.iter().for_each(|o| out.extend(o.to_le_bytes()));
    let mut entry = a.name.clone().into_bytes();
    entry.resize(32, 0);
    entry.extend([a.code, 0, 0, 0]);
    entry.extend(a.chunk.to_le_bytes());
    for v in [a.bytes.len() / a.width, start, out.len() - start] {
        entry.extend((v as u64).to_le_bytes());
    }
    entry
}

/// Appends a leaf; gives the entry that points to it.
fn put_leaf(out: &mut Vec<u8>, start: usize, entries: &[Entry]) -> Entry {
    let at = out.len();
    out.extend(directory(entries));
    (
        entries[0].0,
        0,
        (out.len() - at) as u64,
        (at - start) as u64,
    )
}

/// Appends two levels of leaves: each first-level leaf, then its second-level leaves
/// (§ 2.3). A first-level leaf is not compressed: its length depends only on the size of
/// its offsets, which hold it, and settles.
fn two_levels(out: &mut Vec<u8>, entries: &[Entry], (last, first): (usize, usize)) -> Vec<Entry> {
    let start = out.len();
    let mut root = Vec::new();
    for part in entries.chunks(last * first) {
        let at = out.len() - start;
        let mut leaf = Vec::new();
        let below = loop {
            let mut below = vec![0; start + at + leaf.len()];
            let points: Vec<Entry> = part
                .chunks(last)
                .map(|leaf| put_leaf(&mut below, start, leaf))
                .collect();
            let next = gzip_at(0, &plain_directory(&points));
            let settled = next.len() == leaf.len();
            leaf = next;
            if settled {
                break below.split_off(start + at + leaf.len());
            }
        };
        root.push((part[0].0, 0, leaf.len() as u64, at as u64));
        out.extend(leaf);
        out.extend(below);
    }
    root
}

/// The bytes of a region of the header: 0 the root, 1 the metadata, 2 the leaves, 3 the
/// tiles.
pub fn region(file: &[u8], i: usize) -> Range<usize> {
    let at = |k: usize| u64::from_le_bytes(file[k..k + 8].try_into().unwrap()) as usize;
    let (start, len) = (at(8 + 16 * i), at(16 + 16 * i));
    start..start + len
}
