// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays (§ 5) and what ties the tiles to them (§ 3.6): a pyramid placed by the
//! rules of § 3 reads back tile by tile and chunk by chunk, the whole-file check accepts
//! it, and the tiles that the file does not have follow from those that it has.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{Budget, ByteSource, Memory, MemoryError, ReadError};
use everygraph_map::egmap::{EgmapError, Element, MapReader, RegionKind, Tile};

use crate::support::fixtures::{
    directed, folded, full, grid, grouped, mirror, placed, poke, small, touching, uneven,
};
use crate::support::map::{
    Data, Map, Shape, bare, city, crowd, map_of, once, pyramid, pyramid_of, set_names,
};
use crate::support::raw::Raw;
use crate::support::tree::{ROOT, Tree, drawn_from};
use crate::{Mem, bounded, open, read_array, refused, verify};

#[test]
fn a_written_map_reads_back_whole() {
    let map = pyramid(1);
    let nodes = map.info.nodes;
    let deepest = map.tiles.iter().map(|t| t.z).max().unwrap();
    let file = map.write(7);
    assert_eq!(map.write(7), file, "the same input gave other bytes");
    let reader = open(file).unwrap();
    assert_eq!(reader.info(), map.info);
    assert_eq!(reader.max_zoom(), deepest);
    assert_eq!(reader.tile_count(), map.tiles.len() as u64);
    let report = reader.verify(&bounded()).unwrap();
    assert_eq!(
        (report.whole_rows, report.part_rows),
        (map.info.regions - 1, 0)
    );
    for t in &map.tiles {
        assert_eq!(reader.tile(t.z, t.x, t.y).unwrap().as_ref(), Some(t));
    }
    let absent = (0..=deepest)
        .flat_map(|z| (0..1_u32 << z).map(move |x| (z, x, 0)))
        .find(|&(z, x, y)| !map.tiles.iter().any(|t| (t.z, t.x, t.y) == (z, x, y)))
        .unwrap();
    assert_eq!(reader.tile(absent.0, absent.1, absent.2).unwrap(), None);
    assert_eq!(reader.tile(deepest + 1, 0, 0).unwrap(), None);
    let s = reader.section("positions").unwrap();
    assert_eq!(
        (s.element, s.chunk, s.count),
        (Element::F32, 256, 2 * nodes)
    );
    // Every array of every element type.
    let mut elements = BTreeSet::new();
    for map in [full(), directed(), grouped()] {
        let reader = open(map.write(7)).unwrap();
        assert_eq!(reader.sections().len(), map.arrays.len());
        for (name, data) in &map.arrays {
            assert_eq!(read_array(&reader, name), data.bytes(), "{name}");
            elements.insert(data.element() as u8);
        }
    }
    assert_eq!(elements.len(), 10);
}

/// What § 3.5 says of a tile that the file does not have: it holds what the nearest one above
/// it gives there, by the discs and the ends of the labels, and nothing else. Without the
/// search for the covering region, or with that of the tile above, the third count fails.
#[test]
fn a_tile_that_the_file_does_not_have_is_drawn_from_the_one_above_it() {
    let (mut old, mut covered, mut deeper, mut alone) = (0, 0, 0, 0);
    let maps = [
        (pyramid(1), true),
        (grid(), true),
        (uneven(), true),
        (folded(), true),
        (touching(), true),
        (placed(), false),
    ];
    for (map, nested) in maps {
        let deepest = map.tiles.last().unwrap().z;
        let at = |t: &Tile| ((t.z, t.x, t.y), t.clone());
        let file: BTreeMap<(u8, u32, u32), Tile> = map.tiles.iter().map(at).collect();
        for z in 0..=deepest {
            for (x, y) in (0..1 << z).flat_map(|x| (0..1 << z).map(move |y| (x, y))) {
                let own = map.drawn.tile((z, x, y));
                if let Some(t) = file.get(&(z, x, y)) {
                    assert_eq!(t, &own);
                    continue;
                }
                let up = (1..=z).find_map(|d| file.get(&(z - d, x >> d, y >> d)));
                let up = up.unwrap();
                assert_eq!(drawn_from(up, (z, x, y), nested), own);
                old += u32::from(own.regions.len() + own.nodes.len() > 0);
                covered += u32::from(own.cover != 0);
                deeper += u32::from(own.cover != up.cover);
                alone += u32::from(own.cover != 0 && own.regions.len() == 1);
            }
        }
    }
    let all = [old, covered, deeper, alone, covered - alone];
    assert!(all.iter().all(|&n| n > 9), "{all:?}");
}

/// The rules of the matrix hold for a parent of 65,535 children, as many as a rank can
/// number. One of more has no pairs there, though the graph joins two of its children, and
/// the children below it may have.
#[test]
fn a_matrix_leaves_out_a_parent_of_too_many_children() {
    let mut more = crowd(65_536);
    let report = verify(more.write(1 << 14)).unwrap();
    // Only the two of the lower level have few enough siblings.
    assert_eq!((report.whole_rows, report.part_rows), (2, 65_536));
    let last = more.u32s("regions.partner").len() - 1;
    more.u32s("regions.partner")[last] = 0;
    refused(verify(more.write(1 << 14)), "another partner");
    let mut most = crowd(65_535);
    let report = verify(most.write(1 << 14)).unwrap();
    assert_eq!((report.whole_rows, report.part_rows), (65_537, 0));
    most.u32s("regions.partner")[2] = 4;
    refused(verify(most.write(1 << 14)), "another partner");
}

/// The partner is the sibling of the most pairs, both directions together: the first region
/// has four with the second, and three that only leave it, or only enter it, with the others.
#[test]
fn a_partner_counts_both_directions() {
    let disc = (0.5, 0.5, 1e-9);
    let mut regions = vec![(0, RegionKind::Root, ROOT)];
    regions.extend([(0, RegionKind::Community, disc); 4]);
    let nodes: Vec<_> = (0..12).map(|v| (v / 3 + 1, disc, "far")).collect();
    let leaving = [(0, 3), (1, 4), (0, 6), (1, 7), (2, 8)];
    let entering = [(3, 1), (4, 2), (9, 0), (10, 1), (11, 2)];
    let shape = Shape {
        directed: true,
        ..Shape::default()
    };
    let pairs = once(&[leaving, entering].concat());
    let mut map = map_of(&Tree::of(&regions, &nodes), &pairs, shape);
    assert_eq!(*map.u32s("regions.partner"), [0, 2, 1, 1, 1]);
    verify(map.write(64)).unwrap();
}

/// Amounts of 0 are amounts: a pair can sum to nothing, and still has its event.
#[test]
fn a_link_may_have_the_amount_0() {
    let map = Raw::of(&small(), 64);
    let one = poke(&map, "measures.m1.links", 0, &[0; 32]);
    let both = poke(&one, "measures.m1.links", mirror(&map, 0), &[0; 32]);
    verify(both.build()).unwrap();
}

/// The bits of the map positions end with their last word.
#[test]
fn a_map_of_64_nodes_passes() {
    let rows = [(0, RegionKind::Root, 64), (0, RegionKind::Community, 64)];
    verify(bare(&rows).write(64)).unwrap();
}

/// Adds the least amount to value `i` of the array.
fn add_one(data: &mut Data, i: usize) {
    match data {
        Data::U64(v) => v[i] += 1,
        Data::I128(v) => v[i] += 1,
        Data::I256(v) => v[i][0] += 1,
        d => panic!("no exact amounts: {d:?}"),
    }
}

/// One amount more, in one place of each array of an exact type, is refused: the first
/// place, the last and one between.
#[test]
fn a_wrong_amount_in_any_exact_array_is_refused() {
    for map in [pyramid(1), directed()] {
        let mut seen = 0;
        for (name, data) in &map.arrays {
            if !name.starts_with("measures.") || matches!(data, Data::F64(_)) {
                continue;
            }
            let count = data.bytes().len() / data.element().width();
            for i in [0, count / 2, count - 1] {
                let mut wrong = map.clone();
                add_one(wrong.arrays.get_mut(name).unwrap(), i);
                let r = verify(wrong.write(64));
                assert!(
                    matches!(r, Err(EgmapError::Malformed(_))),
                    "{name}[{i}]: {r:?}"
                );
            }
            seen += 1;
        }
        let directed = map.metadata.source.directed;
        // Four exact measures, the links of the main one.
        assert_eq!(seen, if directed { 4 * 7 + 2 } else { 4 * 4 + 1 });
        // A decimal sum below zero is there.
        let Some(Data::I256(m1)) = map.arrays.get("measures.m1.internal") else {
            panic!("the main measure is a wide decimal");
        };
        assert!(m1.iter().any(|x| x[31] & 0x80 != 0));
    }
}

/// Where the children do not hold all nodes, counts add up to at most their parent's.
#[test]
fn pairs_above_the_parent_are_refused_where_nodes_lie_outside_the_children() {
    let map = pyramid_of(Shape {
        seed: 4,
        groups: true,
        measures: &[2, 1, 3],
        names: Some(city),
        ..Shape::default()
    });
    verify(map.write(64)).unwrap();
    let mut wrong = map.clone();
    let (parents, nodes) = (
        wrong.u32s("regions.parent").clone(),
        wrong.u64s("regions.nodes").clone(),
    );
    let held = |p: usize| -> u64 {
        (1..parents.len())
            .filter(|&c| parents[c] as usize == p)
            .map(|c| nodes[c])
            .sum()
    };
    let p = (1..parents.len())
        .find(|&p| held(p) > 0 && held(p) < nodes[p])
        .unwrap();
    let c = parents.iter().rposition(|&q| q as usize == p).unwrap();
    let most = wrong.u64s("measures.m1.internal")[p] * 2 + 100;
    wrong.u64s("measures.m1.internal")[c] += most;
    refused(verify(wrong.write(64)), "do not add up");
    // Amounts below 0 are of no such order: those of the children may add up to more.
    let mut more = map;
    let Some(Data::I128(sums)) = more.arrays.get_mut("measures.m3.internal") else {
        panic!("the third measure is a decimal");
    };
    sums[c] = sums[p].abs() + 1;
    verify(more.write(64)).unwrap();
}

/// A size of exactly one pixel is a size (§ 2.2).
#[test]
fn a_rule_of_one_pixel_is_accepted() {
    let raw = Raw::of(&bare(&[(0, RegionKind::Root, 0)]), 64).json(|m| {
        for key in ["region_px", "node_px"] {
            m["zoom"][key] = 1.0.into();
        }
    });
    verify(raw.build()).unwrap();
}

/// A source that counts the bytes read from it, and refuses to give some.
struct Watched {
    inner: Mem,
    read: AtomicU64,
    closed: std::ops::Range<u64>,
}

impl Watched {
    fn new(file: Vec<u8>) -> Self {
        Self {
            inner: Mem::new(file),
            read: AtomicU64::new(0),
            closed: 0..0,
        }
    }

    fn read(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }
}

impl ByteSource for Watched {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let end = offset + buf.len() as u64;
        assert!(
            end <= self.closed.start || offset >= self.closed.end,
            "a read of bytes that must stay unread"
        );
        self.read.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.inner.read_at(offset, buf)
    }
}

/// A map without tiles of one parent with `children` children of one node each.
fn siblings(children: u32) -> Map {
    let mut rows = vec![(0, RegionKind::Root, u64::from(children))];
    rows.extend((0..children).map(|_| (0, RegionKind::Community, 1)));
    bare(&rows)
}

#[test]
fn the_check_reads_each_chunk_a_bounded_number_of_times() {
    // Partners alternating between the two ends of 300,000 siblings: a check that read
    // each partner's parent would inflate a 1 MiB chunk for almost every region.
    let last = 300_000;
    let mut map = siblings(last);
    for (i, p) in (0_u32..).zip(map.u32s("regions.partner")).skip(1) {
        *p = if i % 2 == 1 && i != last { last } else { 1 };
    }
    map.u32s("regions.partner")[1] = last;
    let file = map.write(1 << 16);
    let len = file.len() as u64;
    let source = Watched::new(file);
    let reader = MapReader::open(&source).unwrap();
    reader.verify(&bounded()).unwrap();
    assert!(
        source.read() <= 6 * len,
        "{} bytes read of a {len}-byte file",
        source.read()
    );
    // A partner outside the siblings.
    let mut outside = bare(&[
        (0, RegionKind::Root, 2),
        (0, RegionKind::Community, 2),
        (1, RegionKind::Subcommunity, 1),
        (1, RegionKind::Subcommunity, 1),
    ]);
    outside.u32s("regions.partner")[2] = 1;
    refused(verify(outside.write(2)), "not its sibling");
}

/// The dense arrays are known from the section table: a budget one byte below them is
/// refused with their size before anything more is read, and one of that size is enough.
#[test]
fn the_check_reserves_its_memory_before_it_reads() {
    let map = siblings(3_000);
    let source = Watched::new(map.write(1 << 10));
    let reader = MapReader::open(&source).unwrap();
    let opened = source.read();
    let budget = |bytes| Memory::from(Arc::new(Budget::new(bytes)));
    let refusal = |bytes| match reader.verify(&budget(bytes)) {
        Err(EgmapError::Memory(MemoryError::Budget(b))) => b.needed,
        r => panic!("{r:?}"),
    };
    let needed = refusal(0);
    // The figures of § 9, for 3,001 regions, 3,000 of them of one parent, 3,000 nodes, one
    // tile, and chunks of 1,024 values of 8 bytes, before the rounding of each block. A child
    // takes 4 bytes less where a `u64` is aligned to 4.
    let child = if align_of::<u64>() == 4 { 124 } else { 128 };
    let least = 80 * 3_001 + 12 * 3_000 + 3_000 / 8 + 16 + child * 3_000 + 11 * 8 * 1_024;
    assert!(
        (least..least + 8 * 4096).contains(&needed),
        "{needed} against {least}"
    );
    assert_eq!(refusal(needed - 1), needed);
    assert_eq!(source.read(), opened, "read before the memory was there");
    reader.verify(&budget(needed)).unwrap();
    // 3,000,000 regions declared in a few kilobytes.
    let file = siblings(3_000_000).write(1 << 17);
    let reader = open(file).unwrap();
    let small = budget(16 << 20);
    assert!(matches!(reader.verify(&small), Err(EgmapError::Memory(_))));
}

#[test]
fn a_long_name_is_refused_before_its_bytes_are_read() {
    let mut map = bare(&[(0, RegionKind::Root, 9), (0, RegionKind::Group, 9)]);
    set_names(&mut map, &[String::new(), "a".repeat(1024)]);
    let reader = open(map.write(4096)).unwrap();
    assert_eq!(reader.region_name(1).unwrap().unwrap().len(), 1024);
    set_names(&mut map, &[String::new(), "a".repeat(1025)]);
    let file = map.write(4096);
    let bytes = open(file.clone()).unwrap();
    let bytes = bytes.section("regions.name.bytes").unwrap();
    let mut source = Watched::new(file);
    source.closed = bytes.offset..bytes.offset + bytes.len;
    let reader = MapReader::open(&source).unwrap();
    refused(reader.region_name(1), "0 to 1024 bytes");
    refused(reader.verify(&bounded()), "0 to 1024 bytes");
}
