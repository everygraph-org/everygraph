// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The container (§ 2, § 5.1, § 5.2, § 5.4): directories, sizes and tables that a file
//! declares, and damaged files, are checked before anything is allocated for them.

use std::io::Read;
use std::sync::{Arc, LazyLock};

use everygraph_core::{Budget, Memory};
use everygraph_map::egmap::{EgmapError, MAX_DECODED_BYTES, MapReader, RegionKind, tile_of_id};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;

use crate::support::fixtures::{directed, many, small};
use crate::support::framing::{self, entries, laid_out};
use crate::support::map::{Map, bare, chain, corners, pyramid};
use crate::support::raw::{Entry, Raw, directory, gzip, region, seal, table_of};
use crate::{Mem, bounded, open, read_array, refused, verify};

static SMALL: LazyLock<Vec<u8>> = LazyLock::new(|| small().write(5));

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(200))]

    #[test]
    fn a_damaged_file_is_refused_or_read_without_a_panic(
        hits in proptest::collection::vec((any::<u32>(), any::<u8>()), 1..6),
        sealed in any::<bool>(),
    ) {
        let mut bytes = SMALL.clone();
        for (at, x) in hits {
            let i = at as usize % bytes.len();
            bytes[i] ^= x | 1;
        }
        // The rules behind the checksum of the head.
        if sealed {
            seal(&mut bytes);
        }
        if let Ok(reader) = open(bytes) {
            let _ = reader.verify(&bounded());
            let _ = reader.tile(2, 1, 1);
            let _ = reader.region_name(1);
        }
    }
}

#[test]
fn each_bit_of_the_head_is_as_it_was_written() {
    let head = 8 * table_of(&SMALL).unwrap().end;
    let mut bytes = SMALL.clone();
    for bit in 0..head {
        bytes[bit / 8] ^= 1 << (bit % 8);
        assert!(open(bytes.clone()).is_err(), "bit {bit}");
        bytes[bit / 8] ^= 1 << (bit % 8);
    }
    open(bytes).unwrap();
}

/// Each tile, chunk and directory is a gzip member, which ends with a checksum of what it
/// holds. A reader that did not read to the end of a member would give other tiles.
#[test]
fn a_tile_of_a_file_with_a_changed_bit_is_the_one_written_or_an_error() {
    let map = small();
    let mut rng = SplitMix64::new(9);
    let mut refused = 0;
    for _ in 0..1000 {
        let mut bytes = SMALL.clone();
        let bit = rng.below(8 * bytes.len() as u64);
        bytes[bit as usize / 8] ^= 1 << (bit % 8);
        let Ok(reader) = open(bytes) else {
            refused += 1;
            continue;
        };
        for t in &map.tiles {
            match reader.tile(t.z, t.x, t.y) {
                Ok(read) => assert_eq!(read.as_ref(), Some(t), "bit {bit}"),
                Err(_) => refused += 1,
            }
        }
    }
    assert!(refused > 0);
}

#[test]
fn many_tiles_go_through_leaf_directories() {
    let map = corners(100, 10);
    let file = map.write(1024);
    assert!(!region(&file, 2).is_empty(), "40,001 tiles fit the root");
    let reader = open(file).unwrap();
    assert_eq!(reader.tile_count(), 4 * 100 * 100 + 1);
    for i in [0, 1, 4095, 4096, 40_000] {
        let t = &map.tiles[i];
        assert_eq!(reader.tile(t.z, t.x, t.y).unwrap().as_ref(), Some(t));
    }
    for (z, x, y) in [(1, 0, 0), (10, 0, 0), (10, 1023, 1023)] {
        assert_eq!(reader.tile(z, x, y).unwrap(), None);
    }
    reader.verify(&bounded()).unwrap();
    // Few tiles are in the root, which a client has with its first request.
    assert!(region(&SMALL, 2).is_empty());
}

/// A section table that leaves 81 bytes for the root: the leaves are larger, so that
/// fewer of them are listed.
#[test]
fn a_root_with_little_room_points_to_larger_leaves() {
    let root_of = |map: &Map| {
        let file = map.write(1024);
        let root = region(&file, 0);
        let mut entries = Vec::new();
        flate2::read::GzDecoder::new(&file[root.clone()])
            .read_to_end(&mut entries)
            .unwrap();
        let reader = open(file).unwrap();
        reader.verify(&bounded()).unwrap();
        let last = map.tiles.last().unwrap();
        assert!(reader.tile(last.z, last.x, last.y).unwrap().is_some());
        (root.len(), entries[0])
    };
    let mut map = corners(160, 10);
    let wide = root_of(&map);
    // Those of the measures are one entry.
    let own = map.arrays.keys().filter(|n| !n.starts_with("measures."));
    for i in own.count() + 1..252 {
        map.set(&format!("x{i}"), Vec::<u8>::new());
    }
    let narrow = root_of(&map);
    assert!(narrow.0 <= 81 && wide.0 > 81, "{narrow:?} {wide:?}");
    // The root's first number is that of its entries: leaves of 4096 tiles, then of 8192.
    assert_eq!((wide.1, narrow.1), (26, 13));
}

#[test]
fn a_map_of_the_deepest_zoom_reads_and_has_the_bounds_of_the_world() {
    let map = corners(1, 16);
    let tile = map.tiles.last().unwrap().clone();
    assert_eq!(tile.z, 16);
    let file = map.write(1);
    // The corners in units of 1e-7 degree, west and south first, for PMTiles clients.
    let corner = |i: usize| i32::from_le_bytes(file[102 + 4 * i..][..4].try_into().unwrap());
    assert_eq!(
        [0, 1, 2, 3].map(corner),
        [-1_800_000_000, -850_511_287, 1_800_000_000, 850_511_287]
    );
    let reader = open(file).unwrap();
    reader.verify(&bounded()).unwrap();
    assert_eq!(reader.tile(16, tile.x, tile.y).unwrap(), Some(tile));
    for (z, x, y) in [
        (16, 65_535, 65_535),
        (17, 0, 0),
        (40, 0, 0),
        (1, 2, 0),
        (1, 0, 2),
    ] {
        assert_eq!(reader.tile(z, x, y).unwrap(), None);
    }
}

/// Bytes that do not compress take more than the cap of what they decode to.
#[test]
fn a_whole_chunk_of_random_bytes_reads_back() {
    let mut rng = SplitMix64::new(3);
    let bytes: Vec<u8> = (0..MAX_DECODED_BYTES)
        .map(|_| rng.next_u64() as u8)
        .collect();
    let mut map = bare(&[(0, RegionKind::Root, 0)]);
    map.set("glyphs", bytes.clone());
    let raw = Raw::of(&map, 64).array("glyphs", |a| a.chunk = 1 << 20);
    let reader = open(raw.build()).unwrap();
    assert!(reader.section("glyphs").unwrap().len > 1 << 20);
    assert_eq!(read_array(&reader, "glyphs"), bytes);
}

#[test]
fn two_levels_of_leaves_read() {
    let map = pyramid(1);
    let mut raw = Raw::of(&map, 64);
    raw.leaves = (16, 5);
    let file = raw.build();
    let reader = open(file.clone()).unwrap();
    for t in &map.tiles {
        assert_eq!(reader.tile(t.z, t.x, t.y).unwrap().as_ref(), Some(t));
    }
    assert_eq!(reader.tile(16, 0, 0).unwrap(), None);
    reader.verify(&bounded()).unwrap();
}

/// A viewer reads single tiles, without the whole-file check.
#[test]
fn a_leaf_or_a_tile_that_breaks_a_rule_gives_no_tile() {
    let raw = Raw::of(&small(), 5);
    let mut entries = entries(&raw);
    let (z, x, y) = tile_of_id(entries[0].0).unwrap();
    let with = |entries: &[Entry]| {
        let leaf = directory(entries);
        let root = directory(&[(entries[0].0, 0, leaf.len() as u64, 0)]);
        open(laid_out(&raw.build(), &root, &leaf)).unwrap()
    };
    assert!(with(&entries).tile(z, x, y).unwrap().is_some());
    entries[2].3 += 1;
    refused(with(&entries).tile(z, x, y), "tiles share or skip bytes");
    let file = framing::refused()
        .into_iter()
        .find(|f| f.0 == "whole-summary-with-a-node");
    let reader = open(file.unwrap().2).unwrap();
    refused(reader.tile(0, 0, 0), "holds no nodes");
}

#[test]
fn sizes_the_file_cannot_hold_are_refused_before_they_are_allocated() {
    let file = SMALL.clone();
    let table = region(&file, 0).end;
    let open_with = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut f = file.clone();
        edit(&mut f);
        seal(&mut f);
        open(f)
    };
    let entry = |name: &[u8]| {
        (table + 48..)
            .step_by(64)
            .find(|&e| file[e..].starts_with(name) && file[e + name.len()] == 0)
            .unwrap()
    };
    let put =
        |at: usize, v: u64| move |f: &mut Vec<u8>| f[at..at + 8].copy_from_slice(&v.to_le_bytes());
    // The last two wrap 32 bits, in the length of the table and in its end.
    for entries in [253_u32, 1 << 26, (1 << 26) - 1, u32::MAX] {
        refused(
            open_with(&|f| f[table + 12..table + 16].copy_from_slice(&entries.to_le_bytes())),
            "first 16 KiB",
        );
    }
    let positions = entry(b"positions");
    refused(
        open_with(&put(positions + 56, u64::MAX / 2)),
        "outside the file",
    );
    refused(open_with(&put(32, 1 << 60)), "");
    // The one chunk of a second-level table: a length past the file, more entries than
    // its bytes, and more than a table holds.
    let layers = entry(b"layers");
    refused(
        open_with(&put(layers + 56, u64::MAX / 2)),
        "outside the file",
    );
    refused(open_with(&put(layers + 40, 16_384)), "a chunk is short");
    refused(open_with(&put(layers + 40, 16_385)), "not one chunk");
    refused(
        open_with(&put(layers + 40, u64::MAX)),
        "shorter than its chunk index",
    );
    refused(open_with(&put(layers + 40, 0)), "not one chunk");
    refused(
        open_with(&|f| f[layers + 36..layers + 40].copy_from_slice(&16_385_u32.to_le_bytes())),
        "1 KiB to 1 MiB",
    );
    refused(open_with(&|f| f[80] ^= 1), "");
    assert!(matches!(
        open_with(&|f| f[99] = 1),
        Err(EgmapError::Foreign(_))
    ));
    refused(open(file[..file.len() - 1].to_vec()), "");
    assert!(open(file[..200].to_vec()).is_err());
    // More nodes than 32 bits number.
    refused(open_with(&put(table + 16, 1 << 32)), "32 bits");
    // One tile more than the bytes of the file have room for: refused before it holds anything.
    let data = u64::from_le_bytes(file[64..72].try_into().unwrap());
    let more = open_with(&|f| {
        for at in [72, 80, 88] {
            f[at..at + 8].copy_from_slice(&(data / 20 + 1).to_le_bytes());
        }
    });
    let ledger = Arc::new(Budget::unlimited());
    let found = more.unwrap().verify(&Memory::from(ledger.clone()));
    refused(found, "account for every tile");
    assert_eq!(ledger.peak(), 0);
}

#[test]
fn an_array_of_a_second_level_table_lies_apart_from_every_other() {
    let raw = Raw::of(&small(), 5);
    let file = raw.build();
    // A new second-level table after the end of the file: nothing else moves.
    let reader = open(file.clone()).unwrap();
    let positions = reader.section("positions").unwrap().clone();
    let node = reader.section("layers.l2.node").unwrap().clone();
    let mut entries = Vec::new();
    for s in reader
        .sections()
        .iter()
        .filter(|s| s.name.starts_with("layers."))
    {
        let mut e = s.name.clone().into_bytes();
        e.resize(32, 0);
        e.extend([s.element as u8, 0, 0, 0]);
        e.extend(s.chunk.to_le_bytes());
        // `layers.l2.node` on the bytes of `positions`, of the same length.
        let offset = if s.name == node.name {
            positions.offset
        } else {
            s.offset
        };
        for v in [s.count, offset, s.len] {
            e.extend(v.to_le_bytes());
        }
        entries.extend(e);
    }
    let table = region(&file, 0).end;
    let at = (table + 48..)
        .step_by(64)
        .find(|&e| file[e..].starts_with(b"layers\0"))
        .unwrap();
    let chunk = gzip(&entries);
    let mut out = file;
    let start = out.len() as u64;
    out.extend(&chunk);
    out.extend(0_u64.to_le_bytes());
    out.extend((chunk.len() as u64).to_le_bytes());
    out[at + 48..at + 56].copy_from_slice(&start.to_le_bytes());
    let len = out.len() as u64 - start;
    out[at + 56..at + 64].copy_from_slice(&len.to_le_bytes());
    seal(&mut out);
    refused(open(out), "overlap");
}

/// A head of 16 KiB lists 253 arrays at most.
#[test]
fn a_map_of_more_arrays_than_the_head_lists_reads_back() {
    let reader = open(many().write(4)).unwrap();
    assert!(reader.sections().len() > 16_384 / 64);
    let last = reader.section("layers.l59.node").unwrap();
    assert_eq!(reader.chunk(last, 0).unwrap().last(), Some(&67));
    assert!(matches!(reader.chunk(last, 1), Err(EgmapError::Invalid(_))));
    reader.verify(&bounded()).unwrap();
}

#[test]
fn an_array_of_an_unknown_element_type_is_skipped_unless_its_name_is_known() {
    let map = directed();
    let raw = Raw::of(&map, 7);
    let known = open(raw.build()).unwrap();
    let later = raw
        .with("later", 200, None)
        .with("measures.zz", 201, Some("measures"));
    let file = later.build();
    let reader = open(file.clone()).unwrap();
    let names = |r: &MapReader<Mem>| {
        r.sections()
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&reader), names(&known));
    for name in names(&known) {
        assert_eq!(read_array(&reader, &name), read_array(&known, &name));
    }
    reader.verify(&bounded()).unwrap();
    // Skipped, it still lies apart from the other regions.
    let table = region(&file, 0).end;
    let at = (table + 48..)
        .step_by(64)
        .find(|&e| file[e..].starts_with(b"later\0"))
        .unwrap();
    let mut overlap = file;
    overlap[at + 48..at + 56].copy_from_slice(&0_u64.to_le_bytes());
    seal(&mut overlap);
    refused(open(overlap), "overlap");
}

/// Regions that are each the only child of the one above and almost all of it: one in seven
/// is drawn, so no tile holds them all.
#[test]
fn a_chain_of_255_regions_is_read_and_a_longer_one_refused() {
    let map = chain(255);
    verify(map.write(100)).unwrap();
    let held = map.tiles.iter().map(|t| t.regions.len());
    assert_eq!(held.max(), Some(32));
    refused(verify(chain(256).write(100)), "255 deep");
}
