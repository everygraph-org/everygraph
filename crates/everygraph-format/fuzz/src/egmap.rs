// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.egmap` reader on untrusted bytes (`docs/spec/egmap.md` § 9): decoding
//! a tile payload, opening a map, finding tiles, reading chunks, looking nodes up and
//! verifying all of it must never panic, read out of bounds or allocate past the caps. A payload that decodes
//! encodes back to the same bytes, apart from the optional blocks it skipped (§ 4.3). A
//! look-up finds names of the text that it is for, or is an error; and all of them, in a
//! map that breaks no rule.
//!
//! The first byte picks the mode, its remainder by 6, and the map that the mode edits,
//! its quotient ([`maps`]). A hit is 4 bytes: a position in 3 bytes, and a byte to xor.
//! - 0: the rest is a tile payload;
//! - 1: the rest is a whole file;
//! - 2: the rest are hits on the file, which reach framing that is valid up to a late
//!   byte;
//! - 3: the rest is a zoom pair, a tile count, then the uncompressed root directory,
//!   leaf directory and tile payload, each after a `u16` length, and at last a leaf
//!   directory of the second level;
//! - 4: the rest is the text of the metadata;
//! - 5: the rest is an array number, then hits on its uncompressed values. The entries
//!   of a second-level table are the values of an array too.
//!
//! The harness compresses what modes 3 to 5 take and lays it out in the map, and writes the
//! checksum of the head in modes 2 to 5, so that the rules behind both checks are reached.

use std::io::{Read, Write};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_map::egmap::{MapReader, Search, Tile};

#[path = "../../../everygraph-map/tests/support/mod.rs"]
mod support;

use support::{
    fixtures, map,
    raw::{Raw, seal},
};

pub const TARGET: Target = Target {
    name: "egmap",
    run,
    // Work: tiles and chunks read, a fixed number per file and one per section, of which
    // four tables of one chunk list at most 16,384 each.
    work: Linear {
        per_byte: 1,
        fixed: 1024 + 4 * 16_384,
    },
    // Heap, beside the ledger of `verify`: the 32 MiB that § 9 allows an open, whatever the
    // input's length, and the file, which is in memory here. A file made by hand can fill
    // what an open keeps and then the 32 MiB of `verify`; of the parts of a file, this
    // target takes none compressed but in mode 1.
    heap: Linear {
        per_byte: 1,
        fixed: 32 << 20,
    },
    file: Some(whole_file),
};

/// The names that a look-up reads at most.
const FIRST: u64 = 16;

/// The budget of `verify`: a file that declares more nodes or regions is refused.
const BUDGET: u64 = 16 << 20;

fn tile(bytes: &[u8], seen: &mut Outcome) {
    let decoded = Tile::decode(bytes);
    seen.see(&decoded);
    if let Ok(t) = decoded {
        let again = t.encode().expect("a decoded tile encodes");
        // Optional blocks a reader skips come after the known ones (their numbers are
        // higher), so the writer's bytes are the input up to them.
        assert!(bytes.starts_with(&again), "a tile has two encodings");
    }
}

fn file(bytes: Vec<u8>, seen: &mut Outcome) {
    let reader = match MapReader::open(MemorySource::new(bytes)) {
        Ok(reader) => reader,
        Err(e) => return seen.see(&e),
    };
    seen.see(reader.metadata());
    reader.unknown().for_each(|name| seen.see(&name));
    seen.see(&reader.region_name(1));
    for (z, x, y) in [(0, 0, 0), (1, 1, 0), (1, 0, 0), (2, 1, 1)] {
        seen.work(1);
        seen.see(&reader.tile(z, x, y));
    }
    for s in reader.sections() {
        seen.work(1);
        seen.see(&reader.chunk(s, 0));
    }
    let budget = Arc::new(Budget::new(BUDGET));
    let verified = reader.verify(&Memory::from(Arc::clone(&budget)));
    seen.see(&verified);
    seen.counted(budget.peak());
    if let Some(search) = reader.search() {
        look_up(search, verified.is_ok(), seen);
    }
}

/// Looks up some of the first names of the table, and a name after its type. `right` says that
/// the map breaks no rule.
fn look_up(mut search: Search<'_, MemorySource>, right: bool, seen: &mut Outcome) {
    let listed = search.names(0..FIRST);
    seen.see(&listed);
    let listed = listed.unwrap_or_default();
    let first = listed.iter().zip(0..).step_by(5);
    let mut texts: Vec<_> = first.map(|(name, at)| (&name.text[..], Some(at))).collect();
    texts.push(("film:1", None));
    for (text, at) in texts {
        seen.work(1);
        let beginning = search.beginning(text);
        let exact = search.exact(text);
        seen.see(&beginning);
        seen.see(&exact);
        let has = |places: &Range<u64>| at.is_none_or(|at| places.contains(&at));
        if right {
            assert!(beginning.as_ref().is_ok_and(has), "a name is not found");
            assert!(exact.as_ref().is_ok_and(|e| has(&e[0])), "nor whole");
        }
        let found = |search: &mut Search<'_, _>, places: Range<u64>| {
            let end = places.end.min(places.start.saturating_add(FIRST));
            search.names(places.start..end).unwrap_or_default()
        };
        if let Ok(places) = beginning {
            for name in found(&mut search, places) {
                assert!(name.text.starts_with(text), "a name of another text");
            }
        }
        if let Ok([all, _]) = exact {
            for name in found(&mut search, all) {
                assert_eq!(name.text, text, "a name of another text");
            }
        }
    }
}

/// The maps that the modes edit, each array one chunk: of a graph, of a view of a
/// directed graph, by a grouping, of nodes at coordinates, a summary, one with names
/// that the reader does not know, one with a search in one page, of nodes with types, and
/// one with a search of three levels, the pages its chunks.
fn maps() -> &'static [Vec<u8>; 8] {
    static MAPS: OnceLock<[Vec<u8>; 8]> = OnceLock::new();
    MAPS.get_or_init(|| {
        let whole = |m: &map::Map| Raw::of(m, 16_384).build();
        let mut later = fixtures::later();
        later.arrays.iter_mut().for_each(|a| a.chunk = 16_384);
        [
            whole(&fixtures::small()),
            whole(&fixtures::directed()),
            whole(&fixtures::grouped()),
            whole(&fixtures::placed()),
            whole(&map::summary(fixtures::full(), 5)),
            later.build(),
            fixtures::typed(16_384)
                .searched(&fixtures::numbers(), 8, |_, _, _| ())
                .build(),
            fixtures::searched(16_384, |_, _, _| ()).build(),
        ]
    })
}

/// Builds the maps, which takes seconds in a fuzz build.
pub fn init() {
    maps();
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).expect("into a Vec");
    e.finish().expect("into a Vec")
}

fn at(b: &[u8], at: usize) -> usize {
    let word = b[at..at + 8].try_into().expect("8 bytes");
    usize::try_from(u64::from_le_bytes(word)).expect("a size of the harness's own map")
}

fn put(b: &mut [u8], at: usize, value: usize) {
    let value = u64::try_from(value).expect("a length fits in 64 bits");
    b[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// Appends `bytes` to the file, and gives where they start.
fn append(map: &mut Vec<u8>, bytes: &[u8]) -> usize {
    let start = map.len();
    map.extend_from_slice(bytes);
    start
}

fn hit(bytes: &mut [u8], hits: &[u8]) {
    for h in hits.as_chunks::<4>().0 {
        let at = usize::try_from(u32::from_le_bytes([h[0], h[1], h[2], 0])).expect("24 bits");
        if let Some(n) = at.checked_rem(bytes.len()) {
            bytes[n] ^= h[3] | 1;
        }
    }
}

const ENTRY: usize = 64;

/// The entries of the section table.
fn entries(map: &[u8]) -> std::ops::Range<usize> {
    let table = 127 + at(map, 16);
    let count = u32::from_le_bytes(map[table + 12..table + 16].try_into().expect("4 bytes"));
    let start = table + 48;
    start..start + ENTRY * usize::try_from(count).expect("few")
}

/// How many chunks the array of `entry` has.
fn chunks(entry: &[u8]) -> usize {
    let chunk = u32::from_le_bytes(entry[36..40].try_into().expect("4 bytes"));
    at(entry, 40).div_ceil(usize::try_from(chunk).expect("a size of the harness's own map"))
}

/// The values of the array of `entry`, one chunk after the other.
fn values(map: &[u8], entry: &[u8]) -> Vec<u8> {
    let mut values = Vec::new();
    let packed = &map[at(entry, 48)..][..at(entry, 56) - 8 * (chunks(entry) + 1)];
    let mut gz = flate2::read::MultiGzDecoder::new(packed);
    if !packed.is_empty() {
        gz.read_to_end(&mut values).expect("a map of the harness");
    }
    values
}

/// Writes `values` at the end of the file, as those of the array of `entry`. Only an array of
/// bytes, a level of a search, has more than one chunk.
fn place(map: &mut Vec<u8>, entry: &mut [u8], values: &[u8]) {
    let start = map.len();
    let mut index = Vec::from([0; 8]);
    let size = if chunks(entry) > 1 {
        support::search::PAGE
    } else {
        values.len().max(1)
    };
    for chunk in values.chunks(size) {
        append(map, &gzip(chunk));
        index.extend_from_slice(
            &u64::try_from(map.len() - start)
                .expect("small")
                .to_le_bytes(),
        );
    }
    append(map, &index);
    put(entry, 48, start);
    put(entry, 56, map.len() - start);
}

/// The map with hits on the values of one array (mode 5): the arrays of the section
/// table, then those of the second-level tables.
fn with_values(mut map: Vec<u8>, rest: &[u8]) -> Option<Vec<u8>> {
    let (which, hits) = rest.split_first()?;
    let listed = entries(&map);
    let mut places: Vec<(usize, Option<usize>)> =
        listed.clone().step_by(ENTRY).map(|e| (e, None)).collect();
    for e in listed.step_by(ENTRY).filter(|e| map[e + 32] == 9) {
        let table = values(&map, &map[e..e + ENTRY]);
        places.extend((0..table.len()).step_by(ENTRY).map(|i| (e, Some(i))));
    }
    let (e, inner) = places[usize::from(*which) % places.len()];
    let mut entry = map[e..e + ENTRY].to_vec();
    let mut held = values(&map, &entry);
    if let Some(i) = inner {
        let mut within = held[i..i + ENTRY].to_vec();
        let mut array = values(&map, &within);
        hit(&mut array, hits);
        place(&mut map, &mut within, &array);
        held[i..i + ENTRY].copy_from_slice(&within);
    } else {
        hit(&mut held, hits);
    }
    place(&mut map, &mut entry, &held);
    map[e..e + ENTRY].copy_from_slice(&entry);
    Some(map)
}

/// The map with directories and a tile made from `rest` (mode 3).
fn laid_out(mut map: Vec<u8>, rest: &[u8]) -> Option<Vec<u8>> {
    let [lo, hi, count, rest @ ..] = rest else {
        return None;
    };
    let mut parts = rest;
    let mut take = || {
        let (len, tail) = parts.split_first_chunk::<2>()?;
        let n = usize::from(u16::from_le_bytes(*len)).min(tail.len());
        let (part, tail) = tail.split_at(n);
        parts = tail;
        Some(if part.is_empty() {
            Vec::new()
        } else {
            gzip(part)
        })
    };
    let (root, leaf, payload) = (take()?, take()?, take()?);
    let listed = entries(&map);
    let table = map[listed.start - 48..listed.end].to_vec();
    if 127 + root.len() + table.len() > 16_384 {
        return None;
    }
    map[127..16_384].fill(0);
    map[127..127 + root.len()].copy_from_slice(&root);
    map[127 + root.len()..127 + root.len() + table.len()].copy_from_slice(&table);
    let tiles_at = append(&mut map, &payload);
    let leaves_at = append(&mut map, &leaf);
    if !parts.is_empty() {
        append(&mut map, &gzip(parts));
    }
    let leaves = map.len() - leaves_at;
    for (offset, value) in [
        (16, root.len()),
        (40, leaves_at),
        (48, leaves),
        (56, tiles_at),
        (64, payload.len()),
        (72, usize::from(*count)),
        (80, usize::from(*count)),
        (88, usize::from(*count)),
    ] {
        put(&mut map, offset, value);
    }
    map[100] = *lo % 17;
    map[101] = *hi % 17;
    Some(map)
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    if mode % 6 == 0 {
        tile(rest, seen);
    } else if let Some(map) = whole_file(bytes) {
        file(map, seen);
    }
}

/// The whole file of modes 1 to 5.
fn whole_file(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&mode, rest) = bytes.split_first()?;
    if mode % 6 < 2 {
        return (mode % 6 == 1).then(|| rest.to_vec());
    }
    let maps = maps();
    let mut map = maps[usize::from(mode / 6) % maps.len()].clone();
    match mode % 6 {
        2 => hit(&mut map, rest),
        3 => map = laid_out(map, rest)?,
        4 => {
            let text = gzip(rest);
            let start = append(&mut map, &text);
            put(&mut map, 24, start);
            put(&mut map, 32, text.len());
        }
        _ => map = with_values(map, rest)?,
    }
    seal(&mut map);
    Some(map)
}
