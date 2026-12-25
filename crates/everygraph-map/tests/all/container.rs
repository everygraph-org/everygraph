// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The container (§ 2, § 5.1, § 5.2, § 5.4): directories, sizes and tables that a file
//! declares, and damaged files, are checked before anything is allocated for them.

use std::sync::LazyLock;

use everygraph_map::egmap::{EgmapError, MapReader, Tile, tile_id, tile_of_id};
use proptest::prelude::*;

use crate::support::fixtures::{directed, many, small};
use crate::support::map::{chain, empty_tiles, pyramid};
use crate::support::raw::{Entry, Raw, directory, gzip, region};
use crate::{Mem, bounded, open, read_array, refused, verify};

static SMALL: LazyLock<Vec<u8>> = LazyLock::new(|| small().write(5));

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(200))]

    #[test]
    fn a_damaged_file_is_refused_or_read_without_a_panic(
        hits in proptest::collection::vec((any::<u32>(), any::<u8>()), 1..6),
    ) {
        let mut bytes = SMALL.clone();
        for (at, x) in hits {
            let i = at as usize % bytes.len();
            bytes[i] ^= x | 1;
        }
        if let Ok(reader) = open(bytes) {
            let _ = reader.verify(&bounded());
            let _ = reader.tile(2, 1, 1);
            let _ = reader.region_name(1);
        }
    }
}

/// `file` with its root directory replaced by `root` (which must fit where it was).
fn with_root(file: &[u8], root: &[u8]) -> Vec<u8> {
    let mut out = file.to_vec();
    let table_at = region(file, 0).end;
    let entries = u32::from_le_bytes(out[table_at + 12..table_at + 16].try_into().unwrap());
    let table = out[table_at..table_at + 48 + 64 * entries as usize].to_vec();
    assert!(127 + root.len() + table.len() <= 16_384);
    out[127..16_384].fill(0);
    out[127..127 + root.len()].copy_from_slice(root);
    out[127 + root.len()..127 + root.len() + table.len()].copy_from_slice(&table);
    out[16..24].copy_from_slice(&(root.len() as u64).to_le_bytes());
    out
}

#[test]
fn directories_that_repeat_share_or_overflow_are_refused() {
    let raw = Raw::of(&pyramid(4, 2), 64);
    let file = raw.build();
    let mut entries = Vec::new();
    let mut off = 0;
    for (id, payload) in &raw.tiles {
        let len = gzip(payload).len() as u64;
        entries.push((*id, 1, len, off));
        off += len;
    }
    let with = |entries: &[_]| with_root(&file, &directory(entries));
    verify(with(&entries)).unwrap();
    // A run of 2: one tile's bytes stand for two tiles.
    let mut run = entries.clone();
    run[0].1 = 2;
    refused(open(with(&run)), "repeats a tile");
    // Two entries on the same bytes.
    let mut shared = entries.clone();
    shared[1].3 = shared[0].3;
    shared[1].2 = shared[0].2;
    refused(verify(with(&shared)), "share or skip bytes");
    // A tile stored under another tile's id.
    let mut swapped = entries.clone();
    let (a, b) = (swapped[0], swapped[1]);
    (swapped[0].2, swapped[0].3) = (b.2, b.3);
    (swapped[1].2, swapped[1].3) = (a.2, a.3);
    let (z, x, y) = tile_of_id(entries[0].0).unwrap();
    let reader = open(with(&swapped)).unwrap();
    refused(reader.tile(z, x, y), "not stored under its own id");
    // An entry past the tile data.
    let mut past = entries;
    past.last_mut().unwrap().2 += 1;
    refused(open(with(&past)), "outside the tile data");
    // Leaf lengths that overflow 64 bits, on a leaf region of 1 byte.
    let mut overflow = with(&[(0, 0, u64::MAX, 0), (1, 0, 2, u64::MAX)]);
    overflow[48..56].copy_from_slice(&1_u64.to_le_bytes());
    refused(open(overflow), "");
}

#[test]
fn many_tiles_go_through_leaf_directories() {
    let count = 70_000_u64;
    let file = empty_tiles(count).write(1024);
    assert!(!region(&file, 2).is_empty(), "70,000 tiles fit the root");
    let reader = open(file).unwrap();
    let first = tile_id(9, 0, 0);
    for id in [
        first,
        first + 1,
        first + 4095,
        first + 4096,
        first + count - 1,
    ] {
        let (z, x, y) = tile_of_id(id).unwrap();
        assert_eq!(reader.tile(z, x, y).unwrap(), Some(Tile::new(z, x, y)));
    }
    let (z, x, y) = tile_of_id(first + count).unwrap();
    assert_eq!(reader.tile(z, x, y).unwrap(), None);
    let report = reader.verify(&bounded()).unwrap();
    assert_eq!(report.tiles, count);
}

/// The directory that `entries` gives for its own length, which its offsets hold.
fn holding_its_length(entries: impl Fn(u64) -> Vec<Entry>) -> Vec<u8> {
    let mut len = 0;
    loop {
        let leaf = directory(&entries(len));
        if leaf.len() as u64 == len {
            return leaf;
        }
        len = leaf.len() as u64;
    }
}

#[test]
fn two_levels_of_leaves_read_and_a_third_is_refused() {
    let map = pyramid(1, 5);
    let mut raw = Raw::of(&map, 64);
    raw.leaves = (16, 5);
    let file = raw.build();
    let reader = open(file.clone()).unwrap();
    for t in &map.tiles {
        assert_eq!(reader.tile(t.z, t.x, t.y).unwrap().as_ref(), Some(t));
    }
    assert_eq!(reader.tile(6, 0, 0).unwrap(), None);
    let report = reader.verify(&bounded()).unwrap();
    assert_eq!(report.tiles, map.tiles.len() as u64);
    // The same tiles under other leaf directories, laid out here.
    let mut entries = Vec::new();
    let mut off = 0;
    for (id, payload) in &raw.tiles {
        let len = gzip(payload).len() as u64;
        entries.push((*id, 1, len, off));
        off += len;
    }
    let (start, end) = (region(&file, 2).start, region(&file, 1));
    let rebuilt = |first: &[u8], rest: &[&[u8]]| {
        let root = directory(&[(entries[0].0, 0, first.len() as u64, 0)]);
        let mut out = with_root(&file[..start], &root);
        out.extend(first);
        out.extend(rest.concat());
        let metadata = out.len();
        out.extend(&file[end.clone()]);
        for (at, v) in [
            (24, metadata),
            (32, end.len()),
            (40, start),
            (48, metadata - start),
        ] {
            out[at..at + 8].copy_from_slice(&(v as u64).to_le_bytes());
        }
        out
    };
    let (one, two) = entries.split_at(40);
    let ids = (one[0].0, two[0].0);
    let (one, two) = (directory(one), directory(two));
    let lens = (one.len() as u64, two.len() as u64);
    let above = |gap: u64| {
        holding_its_length(|len| vec![(ids.0, 0, lens.0, len + gap), (ids.1, 0, lens.1, u64::MAX)])
    };
    verify(rebuilt(&above(0), &[&one, &two])).unwrap();
    refused(
        verify(rebuilt(&above(1), &[&[0], &one, &two])),
        "leaf directories share or skip bytes",
    );
    refused(
        verify(rebuilt(&above(0), &[&one, &two, &[0]])),
        "do not fill the leaf directories",
    );
    let third = directory(&[(ids.0, 0, 1, 0)]);
    let points = holding_its_length(|len| vec![(ids.0, 0, third.len() as u64, len)]);
    refused(
        verify(rebuilt(&points, &[&third])),
        "a third level of leaves",
    );
}

#[test]
fn sizes_the_file_cannot_hold_are_refused_before_they_are_allocated() {
    let file = SMALL.clone();
    let table = region(&file, 0).end;
    let open_with = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut f = file.clone();
        edit(&mut f);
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
    refused(
        open_with(&|f| f[table + 12..table + 16].copy_from_slice(&u32::MAX.to_le_bytes())),
        "first 16 KiB",
    );
    let positions = entry(b"positions");
    refused(open_with(&put(positions + 56, u64::MAX / 2)), "§ 5.1");
    refused(open_with(&put(32, 1 << 60)), "");
    // The one chunk of a second-level table: a length past the file, more entries than
    // its bytes, and more than a table holds.
    let layers = entry(b"layers");
    refused(open_with(&put(layers + 56, u64::MAX / 2)), "§ 5.1");
    refused(open_with(&put(layers + 40, 16_384)), "a chunk is short");
    refused(open_with(&put(layers + 40, 16_385)), "not one chunk");
    refused(open_with(&put(layers + 40, u64::MAX)), "§ 5.1");
    refused(open_with(&put(layers + 40, 0)), "not one chunk");
    refused(
        open_with(&|f| f[layers + 36..layers + 40].copy_from_slice(&16_385_u32.to_le_bytes())),
        "§ 5.1",
    );
    refused(open_with(&|f| f[80] ^= 1), "");
    assert!(matches!(
        open_with(&|f| f[99] = 1),
        Err(EgmapError::Foreign(_))
    ));
    refused(open(file[..file.len() - 1].to_vec()), "");
    assert!(open(file[..200].to_vec()).is_err());
    // More nodes than 32 bits number.
    assert!(matches!(
        open_with(&put(table + 16, 1 << 32)),
        Err(EgmapError::Unsupported(_))
    ));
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
    refused(open(out), "overlap");
}

/// 366 arrays: a head of 16 KiB lists 253 at most.
#[test]
fn a_map_of_more_arrays_than_the_head_lists_reads_back() {
    let reader = open(many().write(4)).unwrap();
    assert!(reader.sections().len() > 16_384 / 64);
    let last = reader.section("layers.l59.node").unwrap();
    assert_eq!(reader.chunk(last, 2).unwrap(), [67]);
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
    refused(open(overlap), "overlap");
}

#[test]
fn a_tree_deeper_than_255_is_refused() {
    verify(chain(255).write(100)).unwrap();
    refused(verify(chain(256).write(100)), "255 deep");
}
