// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays (§ 5) and what ties the tiles to them (§ 3.6): a pyramid placed by the
//! rules of § 3 reads back tile by tile and chunk by chunk, the whole-file check accepts
//! it, its census finds no fault, and each fault planted in it is found.

use std::collections::BTreeSet;
use std::iter::repeat_n;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{Budget, ByteSource, Memory, MemoryError, ReadError};
use everygraph_map::egmap::{
    Census, CensusReport, EgmapError, Element, Extent, MapInfo, MapReader, RegionKind, Tile,
};

use crate::support::RULE;
use crate::support::fixtures::{directed, full, grouped, mirror, poke, small};
use crate::support::map::{Data, Map, Shape, bare, map_of, once, pyramid, set_names};
use crate::support::raw::Raw;
use crate::support::tree::{ROOT, Tree};
use crate::{Mem, bounded, open, read_array, refused, verify};

#[test]
fn a_written_map_reads_back_whole_and_its_census_is_clean() {
    let map = pyramid(1);
    let nodes = map.info.nodes;
    let deepest = map.tiles.iter().map(|t| t.z).max().unwrap();
    let file = map.write(7);
    assert_eq!(map.write(7), file, "the same input gave other bytes");
    let reader = open(file).unwrap();
    assert_eq!(reader.info(), map.info);
    assert_eq!(reader.zooms(), (0, deepest));
    assert_eq!(reader.tile_count(), map.tiles.len() as u64);
    let count = |what: &dyn Fn(&Tile) -> Vec<(u32, u32)>| {
        let all: BTreeSet<(u32, u32)> = map.tiles.iter().flat_map(what).collect();
        all.len() as u64
    };
    let regions = count(&|t| t.regions.iter().map(|g| (g.id, 0)).collect());
    let drawn = count(&|t| t.nodes.iter().map(|v| (v.id, 0)).collect());
    let lines = count(&|t| {
        let first = |row| t.lines.iter().position(|l| l.region == row).unwrap();
        let rank = |i: usize| i - first(t.lines[i].region);
        let line = |i: usize| (t.regions[t.lines[i].region as usize].id, rank(i) as u32);
        (0..t.lines.len()).map(line).collect()
    });
    assert!(regions > 10 && drawn > 20 && lines > 0);
    let report = reader.verify(&bounded()).unwrap();
    assert_eq!(
        report.census,
        CensusReport {
            tiles: map.tiles.len() as u64,
            entities: regions + drawn,
            labels: lines,
            ..CensusReport::default()
        }
    );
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
    let covered = map.tiles.iter().filter(|t| t.cover != 0);
    let alone = |t: &&Tile| t.regions.len() == 1 && t.nodes.is_empty();
    assert!(covered.clone().any(|t| alone(&t)) && covered.clone().any(|t| !alone(&t)));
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

/// The first region with a line in a tile of a zoom above `deepest`, with that zoom.
fn labelled(map: &Map, deepest: u8) -> (u32, u8) {
    let mut on = map.tiles.iter().filter(|t| t.z + 2 <= deepest);
    on.find_map(|t| {
        let line = t.lines.first()?;
        Some((t.regions[line.region as usize].id, t.z))
    })
    .unwrap()
}

#[test]
fn the_census_finds_each_planted_fault() {
    let map = pyramid(2);
    let deepest = map.tiles.iter().map(|t| t.z).max().unwrap();
    let census = |tiles: &[Tile]| {
        let mut c = Census::new(&Memory::unlimited(), &map.info, &RULE).unwrap();
        tiles.iter().for_each(|t| c.add(t).unwrap());
        c.finish(deepest)
    };
    assert_eq!(census(&map.tiles).popping, 0);
    let large = MapInfo {
        nodes: 1 << 32,
        ..map.info
    };
    let refusal = Census::new(&Memory::unlimited(), &large, &RULE);
    assert!(matches!(refusal, Err(EgmapError::Invalid(_))));
    // A node shown at its zmin, gone one zoom deeper, back after.
    let nodes = || map.tiles.iter().flat_map(|t| &t.nodes);
    let v = nodes().find(|v| v.zmin + 2 <= deepest).unwrap();
    let without = |z: u8| {
        let mut tiles = map.tiles.clone();
        for t in tiles.iter_mut().filter(|t| t.z == z) {
            t.nodes.retain(|n| n.id != v.id);
        }
        census(&tiles)
    };
    let r = without(v.zmin + 1);
    assert_eq!((r.popping, r.vanished, r.late), (1, 0, 0), "{r:?}");
    assert_eq!(without(v.zmin).late, 1);
    assert_eq!(without(deepest).vanished, 1);
    // Another record in every tile but the first: one entity, whatever its tiles.
    let mut moved = map.tiles.clone();
    let id = moved.iter().find(|t| t.z == 0).unwrap().regions[0].id;
    let mut changed = 0;
    for t in moved.iter_mut().skip(1) {
        for g in t.regions.iter_mut().filter(|g| g.id == id) {
            g.nodes += 1;
            changed += 1;
        }
    }
    assert!(changed > 1);
    assert_eq!(census(&moved).inconsistent, 1);
    // A line of another text at one zoom, and none there.
    let (id, z) = labelled(&map, deepest);
    let edited = |edit: &dyn Fn(&mut Tile, u32)| {
        let mut tiles = map.tiles.clone();
        for t in tiles.iter_mut().filter(|t| t.z == z + 1) {
            if let Some(row) = t.regions.iter().position(|g| g.id == id) {
                edit(t, row as u32);
            }
        }
        census(&tiles)
    };
    let renamed = edited(&|t, row| {
        t.strings.push("another".into());
        let last = t.strings.len() as u32 - 1;
        let first = t.lines.iter_mut().find(|l| l.region == row);
        first.unwrap().text = last;
    });
    assert_eq!(renamed.inconsistent, 1);
    let gone = edited(&|t, row| t.lines.retain(|l| l.region != row));
    assert!(
        gone.label_cut > 0 && gone.label_popping == gone.label_cut,
        "{gone:?}"
    );
    // A tile of another map.
    let other = bare(&[(0, RegionKind::Root, 0)]).info;
    let mut other = Census::new(&Memory::unlimited(), &other, &RULE).unwrap();
    assert!(other.add(&map.tiles[0]).is_err());
}

/// The rules of the matrix hold for a parent of 65,535 children, as many as a rank can
/// number. One of more has no pairs there, though the graph joins two of its children, and
/// the children below it may have.
#[test]
fn a_matrix_leaves_out_a_parent_of_too_many_children() {
    let map = |children: usize| {
        let nodes = children as u64 + 1;
        let mut rows = vec![(0, RegionKind::Root, nodes), (0, RegionKind::Community, 2)];
        rows.extend(repeat_n((0, RegionKind::Community, 1), children - 1));
        rows.extend([(1, RegionKind::Subcommunity, 1); 2]);
        let mut map = bare(&rows);
        let last = rows.len();
        // One pair between the nodes of regions 2 and 3, and one between those of the two of
        // the lower level, the first in map order.
        map.info.edges = 2;
        map.metadata.source.edges = 2;
        let mut one = [0; 32];
        one[0] = 1;
        let extent = Some(Box::new(Extent::Exact {
            least: one,
            most: one,
        }));
        map.metadata.measures[0].between_regions = extent.clone();
        map.metadata.measures[0].between_nodes = extent;
        let ends = map.u64s("adjacency.offsets").iter_mut().zip(0..);
        ends.for_each(|(end, p)| *end = p.min(4));
        map.set("adjacency.targets", vec![1_u32, 0, 3, 2]);
        // A node alone in its region is its main member when it has a link.
        for (region, place) in [(2, 2), (3, 3), (last - 2, 0), (last - 1, 1)] {
            map.u32s("regions.main")[3 * region] = place;
        }
        let mut internal = vec![0_u64; last];
        internal[..2].copy_from_slice(&[2, 1]);
        let mut external = vec![0_u64; last];
        external[2..4].fill(1);
        external[last - 2..].fill(1);
        map.set("measures.m1.internal", internal);
        map.set("measures.m1.external", external);
        let ranked = children <= 65_535;
        let mut partner = vec![0_u32; last];
        partner[last - 2..].copy_from_slice(&[last as u32 - 1, last as u32 - 2]);
        let mut offsets = vec![1_u64 + u64::from(ranked); last + 1];
        offsets[..2].copy_from_slice(&[0, u64::from(ranked)]);
        let mut pairs = vec![1_u32 << 16 | 2];
        if ranked {
            partner[2..4].copy_from_slice(&[3, 2]);
            pairs.insert(0, 2_u32 << 16 | 3);
        }
        map.set("regions.partner", partner);
        map.set("measures.m1.matrix", vec![1_u64; pairs.len()]);
        map.set("matrix.offsets", offsets);
        map.set("matrix.pairs", pairs);
        map
    };
    let mut more = map(65_536);
    let report = verify(more.write(1 << 14)).unwrap();
    // Only the two of the lower level have few enough siblings.
    assert_eq!((report.whole_rows, report.part_rows), (2, 65_536));
    let last = more.u32s("regions.partner").len() - 1;
    more.u32s("regions.partner")[last] = 0;
    refused(verify(more.write(1 << 14)), "another partner");
    let mut most = map(65_535);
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
    let map = grouped();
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
    // The figures of § 9, for 3,001 regions, 3,000 of them of one parent, and 3,000 nodes, and
    // chunks of 1,024 values of 8 bytes, before the rounding of each block.
    let least = 128 * 3_001 + 20 * 3_000 + 3_000 / 8 + 128 * 3_000 + 11 * 8 * 1_024;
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
