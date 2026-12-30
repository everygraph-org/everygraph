// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Files whose framing breaks a rule of §§ 2, 4 and 5.1: the header, the directories, the
//! section table, the chunk indexes and the tiles' own frames.

use everygraph_map::egmap::{Node, Region, RegionKind, Tile};

use super::fixtures::{OTHER, Refused, alone, full, small};
use super::map::{bare, chunk_of, summary};
use super::raw::{Entry, Raw, directory, gzip, gzip_at, plain_directory, region, seal};

/// `file` with another root directory (gzip) and other leaves (gzip, one after the other),
/// which lie after its end.
pub fn laid_out(file: &[u8], root: &[u8], leaves: &[u8]) -> Vec<u8> {
    let mut out = file.to_vec();
    let table_at = region(file, 0).end;
    let entries = u32::from_le_bytes(out[table_at + 12..table_at + 16].try_into().unwrap());
    let table = out[table_at..table_at + 48 + 64 * entries as usize].to_vec();
    assert!(127 + root.len() + table.len() <= 16_384);
    out[127..16_384].fill(0);
    out[127..127 + root.len()].copy_from_slice(root);
    out[127 + root.len()..127 + root.len() + table.len()].copy_from_slice(&table);
    put(&mut out, 16, root.len() as u64);
    put(&mut out, 40, file.len() as u64);
    put(&mut out, 48, leaves.len() as u64);
    out.extend(leaves);
    seal(&mut out);
    out
}

fn put(file: &mut [u8], at: usize, value: u64) {
    file[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// The entries of the tiles of `raw`, as one directory lists them.
pub fn entries(raw: &Raw) -> Vec<Entry> {
    let mut end = 0;
    let entry = |(id, payload): &(u64, Vec<u8>)| {
        let len = gzip(payload).len() as u64;
        end += len;
        (*id, 1, len, end - len)
    };
    raw.tiles.iter().map(entry).collect()
}

/// The directory that `entries` gives for its own length, which its offsets hold. Its bytes are
/// not compressed, so that the length does not follow from what they say.
pub fn holding_its_length(entries: impl Fn(u64) -> Vec<Entry>) -> Vec<u8> {
    let mut len = 0;
    loop {
        let leaf = gzip_at(0, &plain_directory(&entries(len)));
        if leaf.len() as u64 == len {
            return leaf;
        }
        len = leaf.len() as u64;
    }
}

/// As [`refused`](super::fixtures::refused).
pub fn refused() -> Refused {
    let small = Raw::of(&small(), 5);
    let file = small.build();
    let mut out = directories(&small, &file);
    out.extend(leaves(&small, &file));
    out.extend(head(&file));
    out.extend(cut());
    out.extend(empty_array(&small));
    out.extend(tiles(&small));
    out
}

/// The root directory.
fn directories(small: &Raw, file: &[u8]) -> Refused {
    let entries = entries(small);
    let mut out = Vec::new();
    let mut edited = |name: &str, what, edit: &dyn Fn(&mut Vec<Entry>)| {
        let mut e = entries.clone();
        edit(&mut e);
        out.push((name.into(), what, laid_out(file, &directory(&e), &[])));
    };
    edited("run-of-two", "repeats a tile", &|e| e[0].1 = 2);
    edited("tile-past-the-data", "outside the tile data", &|e| {
        e.last_mut().unwrap().2 += 1;
    });
    edited("equal-ids", "ids do not increase", &|e| e[1].0 = e[0].0);
    let first = "without the tile of zoom 0";
    edited("no-tile-of-zoom-0", first, &|e| {
        e.remove(0);
    });
    edited("no-tile", first, &|e| e.clear());
    edited("tile-of-0-bytes", "entry of 0 bytes", &|e| e[1].2 = 0);
    edited("no-first-offset", "has no offset", &|e| e[0].3 = u64::MAX);
    edited("whole-shared-bytes", "tiles share or skip bytes", &|e| {
        (e[1].2, e[1].3) = (e[0].2, e[0].3);
    });
    let mut plain = |name: &str, what, bytes: &[u8]| {
        out.push((name.into(), what, laid_out(file, &gzip(bytes), &[])));
    };
    let after = [plain_directory(&entries), vec![0]].concat();
    plain("bytes-after-the-directory", "bytes follow", &after);
    plain("more-entries-than-bytes", "cannot hold", &[2, 0, 1, 1, 1]);
    plain("number-cut", "inside a number", &[1, 0, 1, 0x80]);
    let mut large = vec![2];
    large.extend([0xFF; 9]);
    large.extend([1, 1, 1, 1, 1, 1, 1, 0]);
    plain("id-past-64-bits", "tile id does not fit in 64 bits", &large);
    out
}

/// The leaf directories.
fn leaves(small: &Raw, file: &[u8]) -> Refused {
    let entries = entries(small);
    let half = entries.len() / 2;
    let ids = (entries[0].0, entries[half].0);
    let mut out = Vec::new();
    let mut raw = |name: &str, what, root: &[Entry], leaves: &[u8]| {
        out.push((name.into(), what, laid_out(file, &directory(root), leaves)));
    };
    raw(
        "leaves-past-64-bits",
        "leaf directories",
        &[(0, 0, u64::MAX, 0), (1, 0, 2, u64::MAX)],
        &[0],
    );
    raw(
        "leaves-of-no-entry",
        "do not fill the leaf directories",
        &entries,
        &[0],
    );
    let one = directory(&entries);
    raw(
        "leaf-after-a-gap",
        "leaf directories share or skip bytes",
        &[(ids.0, 0, one.len() as u64, 1)],
        &[&[0], &one[..]].concat(),
    );
    let mut two = |name: &str, what, first: &[Entry], second: &[Entry]| {
        let (first, second) = (directory(first), directory(second));
        let root = [
            (ids.0, 0, first.len() as u64, 0),
            (ids.1, 0, second.len() as u64, u64::MAX),
        ];
        raw(name, what, &root, &[first, second].concat());
    };
    let (low, high) = entries.split_at(half);
    two(
        "whole-leaf-of-another-start",
        "does not start at its entry",
        low,
        &high[1..],
    );
    two(
        "whole-leaf-of-a-foreign-id",
        "a foreign id",
        &entries[..=half],
        high,
    );
    let mut past = high.to_vec();
    past.last_mut().unwrap().2 += 1;
    two(
        "whole-leaf-past-the-data",
        "outside the tile data",
        low,
        &past,
    );
    let mut gap = high.to_vec();
    gap[1].3 += 1;
    two(
        "whole-leaf-of-a-gap",
        "tiles share or skip bytes",
        low,
        &gap,
    );

    // Two levels: a leaf that points to `low` and `high`.
    let (low, high) = (directory(low), directory(high));
    let lens = (low.len() as u64, high.len() as u64);
    let above = |gap: u64| {
        holding_its_length(|len| vec![(ids.0, 0, lens.0, len + gap), (ids.1, 0, lens.1, u64::MAX)])
    };
    let mut below = |name: &str, what, first: &[u8], rest: &[&[u8]]| {
        let root = [(ids.0, 0, first.len() as u64, 0)];
        raw(name, what, &root, &[first, &rest.concat()].concat());
    };
    below(
        "whole-second-level-after-a-gap",
        "leaf directories share or skip bytes",
        &above(1),
        &[&[0], &low, &high],
    );
    below(
        "whole-second-level-not-filled",
        "do not fill the leaf directories",
        &above(0),
        &[&low, &high, &[0]],
    );
    let third = directory(&[(ids.0, 0, 1, 0)]);
    below(
        "whole-third-level",
        "a third level of leaves",
        &holding_its_length(|len| vec![(ids.0, 0, third.len() as u64, len)]),
        &[&third],
    );
    out
}

/// The header, the section table and the chunk indexes.
fn head(file: &[u8]) -> Refused {
    let table = region(file, 0).end;
    let metadata = region(file, 1);
    let mut out = Vec::new();
    let mut edited = |name: &str, what, edit: &dyn Fn(&mut Vec<u8>)| {
        let mut f = file.to_vec();
        edit(&mut f);
        seal(&mut f);
        out.push((name.into(), what, f));
    };
    edited("no-magic", "no PMTiles header", &|f| f[0] = b'p');
    edited("pmtiles-2", "version other than 3", &|f| f[7] = 2);
    edited("not-clustered", "order", &|f| f[96] = 0);
    edited("contents-shared", "contents differ", &|f| f[88] -= 1);
    edited("header-of-no-tile", "no tile", &|f| f[72..96].fill(0));
    edited("zoom-17", "0 to at most 16", &|f| f[101] = 17);
    edited("least-zoom-1", "0 to at most 16", &|f| f[100] = 1);
    edited("root-elsewhere", "root directory must", &|f| f[8] += 1);
    let what = "root directory must";
    edited("root-of-0-bytes", what, &|f| put(f, 16, 0));
    edited("root-past-the-head", what, &|f| put(f, 16, 16_384 - 126));
    edited("root-past-64-bits", what, &|f| put(f, 16, u64::MAX));
    edited("name-of-a-capital", "name is not valid", &|f| {
        f[table + 48] = b'A';
    });
    edited("name-with-bytes-after", "name is not valid", &|f| {
        f[table + 48 + 31] = b'a';
    });
    edited("metadata-of-0-bytes", "no metadata", &|f| put(f, 32, 0));
    edited("metadata-past-the-end", "outside the file", &|f| {
        put(f, 32, 1 << 60);
    });
    // Refused from its length, whatever its bytes are.
    edited("metadata-past-the-cap", "cap", &|f| {
        f.resize(metadata.start + (1 << 20) + 8192, 0);
        put(f, 32, (1 << 20) + 8192);
    });
    edited("no-section-table", "not a map", &|f| {
        f[table] = b'e';
    });
    // Before any other rule, which another version may not have: earlier, later, and with
    // a header that this one refuses.
    edited("section-table-1", OTHER, &|f| {
        f[table + 8..table + 12].copy_from_slice(&[1, 0, 0, 0]);
    });
    edited("section-table-after", OTHER, &|f| {
        f[table + 10] = 6;
        f[96] = 0;
    });
    edited("reserved-bytes-of-an-entry", "reserved", &|f| {
        f[table + 48 + 34] = 1;
    });
    edited("no-region", "counts no region", &|f| put(f, table + 24, 0));
    edited("names-backwards", "not in increasing order", &|f| {
        let (a, b) = f[table + 48..table + 176].split_at_mut(64);
        a.swap_with_slice(b);
    });
    // The chunk of the first array, at 36 of its entry.
    edited("chunk-below-1-kib", "1 KiB to 1 MiB", &|f| {
        let width = [1, 2, 4, 8, 4, 4, 8, 8, 64, 16, 32][usize::from(f[table + 80]) - 1];
        let chunk = chunk_of(width, 0) - 1;
        f[table + 84..table + 88].copy_from_slice(&chunk.to_le_bytes());
    });
    edited("whole-tile-counts", "account for every tile", &|f| {
        for at in [72, 80, 88] {
            f[at] += 1;
        }
    });
    edited("whole-most-zoom", "the header's zooms", &|f| {
        f[101] += 1;
    });
    // The index of `positions`: the starts of its chunks and the end of the last.
    let entry = (table + 48..)
        .step_by(64)
        .find(|&e| file[e..].starts_with(b"positions\0"))
        .unwrap();
    let at = |i: usize| u64::from_le_bytes(file[i..i + 8].try_into().unwrap()) as usize;
    let end = at(entry + 48) + at(entry + 56);
    let first = end - 8 * (at(entry + 40).div_ceil(chunk_of(4, 0) as usize) + 1);
    edited(
        "whole-chunk-of-no-bytes",
        "the chunk index does not increase",
        &|f| {
            put(f, first + 8, 0);
        },
    );
    edited("whole-chunks-after-a-gap", "do not fill it", &|f| {
        put(f, first, 1);
    });
    edited("whole-chunks-short-of-the-index", "do not fill it", &|f| {
        put(f, end - 8, (first - at(entry + 48) - 1) as u64);
    });
    edited(
        "whole-chunks-past-the-index",
        "the chunk index does not increase",
        &|f| {
            put(f, end - 8, (first - at(entry + 48) + 1) as u64);
        },
    );
    // One bit of the head is another, and every other rule holds: the deepest zoom, the bounds,
    // the count of the links and the checksum itself.
    for (name, at) in [
        ("zoom", 101),
        ("bounds", 102),
        ("links", table + 32),
        ("checksum", table + 44),
    ] {
        let mut f = file.to_vec();
        f[at] ^= 1;
        out.push((format!("changed-{name}"), "checksum", f));
    }
    out
}

/// Files that end within the head, their spans inside what is left.
fn cut() -> Refused {
    let file = Raw::of(&bare(&[(0, RegionKind::Root, 0)]), 64).build();
    let table = region(&file, 0).end;
    let cut = |len: usize| {
        let mut f = file[..len].to_vec();
        // The tile data keep their length, which holds the one tile.
        for at in (24..64).step_by(8) {
            put(&mut f, at, 0);
        }
        put(&mut f, 32, 1);
        seal(&mut f);
        f
    };
    [
        ("cut-in-the-header", "PMTiles header", cut(126)),
        ("cut-after-the-header", "directory lies outside", cut(127)),
        ("cut-in-the-table", "section table", cut(table + 7)),
        ("cut-after-its-head", "does not end within", cut(table + 48)),
    ]
    .map(|(name, what, file)| (name.into(), what, file))
    .into()
}

/// An array without values, whose index is not one offset of 0.
fn empty_array(small: &Raw) -> Refused {
    let raw = small.clone().with("glyphs", 1, None);
    let file = raw.array("glyphs", |a| a.bytes.clear()).build();
    let table = region(&file, 0).end;
    let entry = (table + 48..)
        .step_by(64)
        .find(|&e| file[e..].starts_with(b"glyphs\0"))
        .unwrap();
    let at_end = |index: &[u64]| {
        let mut f = file.clone();
        put(&mut f, entry + 48, file.len() as u64);
        put(&mut f, entry + 56, 8 * index.len() as u64);
        index.iter().for_each(|o| f.extend(o.to_le_bytes()));
        seal(&mut f);
        f
    };
    let what = "bytes in an array of no value";
    vec![
        ("whole-empty-array-of-bytes".into(), what, at_end(&[0, 0])),
        ("whole-empty-array-not-at-0".into(), what, at_end(&[1])),
    ]
}

/// The tiles' own frames, and what a tile holds against the rest of the file.
fn tiles(small: &Raw) -> Refused {
    let mut out = Vec::new();
    let mut edited = |name: &str, what, edit: &dyn Fn(&mut Vec<u8>)| {
        let mut raw = small.clone();
        edit(&mut raw.tiles[0].1);
        out.push((format!("whole-{name}"), what, raw.build()));
    };
    edited("tile-of-another-version", OTHER, &|t| t[6] = 2);
    edited(
        "tile-region-past-the-table",
        "the map does not have",
        &|t| {
            let mut tile = Tile::decode(t).unwrap();
            tile.regions.last_mut().unwrap().id = 1 << 20;
            *t = tile.encode().unwrap();
        },
    );
    // The first block is of regions: its rows are at 28, its length at 32 and its body at
    // 40; the strings are the last.
    edited("tile-block-rows", "the length its rows give", &|t| {
        let len = usize::from(t[32]) + 256 * usize::from(t[33]);
        t.splice(40 + len..40 + len, [0; 8]);
        t[32..34].copy_from_slice(&(len as u16 + 8).to_le_bytes());
    });
    edited("tile-strings-length", "the length its strings give", &|t| {
        let mut tile = Tile::decode(t).unwrap();
        // The last string ends at byte 1 of 8, and the block says that it has 16.
        let is_named = |g: &Region| !tile.strings[g.name as usize].is_empty();
        let names: Vec<u32> = tile.regions.iter().map(|g| is_named(g).into()).collect();
        for (g, name) in tile.regions.iter_mut().zip(names) {
            g.name = name;
        }
        tile.strings = vec![String::new(), "a".into()];
        tile.nodes.iter_mut().for_each(|v| v.name = 1);
        *t = tile.encode().unwrap();
        let len = t.len() - 16 - 8;
        t[len] += 8;
        t.extend([0; 8]);
    });
    edited("tile-reserved-bytes", "reserved", &|t| {
        t[9] = 1;
    });
    edited("tile-block-of-nothing", "block of 0 rows", &|t| {
        t[28] = 0;
    });
    edited("tile-past-the-cap", "more than 1048576 bytes", &|t| {
        t.resize((1 << 20) + 1, 0);
    });
    // A node ends at the edge of a tile, where the file had a bit more of it.
    let (x, r) = (11.0 / 16.0, 3.0_f32 / 16.0);
    let more = r.next_up().to_le_bytes();
    let place = |t: &[u8]| t.windows(4).position(|w| w == more);
    let mut touches = Raw::of(&alone(&[(x, 0.5, r.next_up()), (0.3, 0.3, 0.002)], &[]), 64);
    let mut found = touches
        .tiles
        .iter_mut()
        .filter_map(|t| Some((place(&t.1)?, &mut t.1)));
    let (at, tile) = found.nth(1).unwrap();
    tile[at..at + 4].copy_from_slice(&r.to_le_bytes());
    out.push((
        "whole-tile-node-that-touches".into(),
        "is not a disc placed in the tile",
        touches.build(),
    ));
    let mut swapped = small.clone();
    let (a, b) = swapped.tiles.split_at_mut(1);
    std::mem::swap(&mut a[0].1, &mut b[0].1);
    out.push((
        "whole-tiles-swapped".into(),
        "under its own id",
        swapped.build(),
    ));
    let mut nodes = Raw::of(&summary(full(), 5), 64);
    let mut tile = Tile::decode(&nodes.tiles[0].1).unwrap();
    let g = tile.regions[0];
    tile.nodes.push(Node {
        id: 0,
        region: g.id,
        x: g.x,
        y: g.y,
        r: g.r / 2.0,
        name: 0,
        degree: 0,
        colour: g.colour,
        zmin: tile.z,
        z_on: None,
        z_below: None,
    });
    nodes.tiles[0].1 = tile.encode().unwrap();
    out.push((
        "whole-summary-with-a-node".into(),
        "a summary map holds no nodes",
        nodes.build(),
    ));
    out
}
