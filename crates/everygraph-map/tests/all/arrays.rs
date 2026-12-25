// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays (§ 5) and what ties the tiles to them (§ 3.6): a pyramid placed by the
//! rules of § 3 reads back tile by tile and chunk by chunk, the whole-file check accepts
//! it, its census finds no fault, and each fault planted in it is found.

use std::iter::repeat_n;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{Budget, ByteSource, Memory, MemoryError, ReadError};
use everygraph_map::egmap::{
    Census, CensusReport, EgmapError, Element, MapInfo, MapReader, RegionKind, Tile,
};

use crate::support::fixtures::{
    covered_from, directed, full, grouped, mirror, poke, small, uncover,
};
use crate::support::map::{Data, Map, bare, pyramid, set_names};
use crate::support::raw::Raw;
use crate::{Mem, bounded, open, read_array, refused, verify};

#[test]
fn a_written_map_reads_back_whole_and_its_census_is_clean() {
    let map = pyramid(1, 6);
    let nodes = map.info.nodes;
    assert!(map.tiles.len() > 300 && nodes > 40, "too small to test");
    let file = map.write(7);
    assert_eq!(map.write(7), file, "the same input gave other bytes");
    let reader = open(file).unwrap();
    assert_eq!(reader.info(), map.info);
    assert_eq!(reader.zooms(), (0, 6));
    assert_eq!(reader.tile_count(), map.tiles.len() as u64);
    let report = reader.verify(&bounded()).unwrap();
    assert!(report.labels > 0);
    assert_eq!(
        report,
        CensusReport {
            tiles: map.tiles.len() as u64,
            entities: nodes + map.info.regions - 1,
            labels: report.labels,
            ..CensusReport::default()
        }
    );
    for t in &map.tiles {
        assert_eq!(reader.tile(t.z, t.x, t.y).unwrap().as_ref(), Some(t));
    }
    let absent = (0..=6)
        .flat_map(|z| (0..1_u32 << z).map(move |x| (z, x, 0)))
        .find(|&(z, x, y)| !map.tiles.iter().any(|t| (t.z, t.x, t.y) == (z, x, y)))
        .unwrap();
    assert_eq!(reader.tile(absent.0, absent.1, absent.2).unwrap(), None);
    assert_eq!(reader.tile(7, 0, 0).unwrap(), None);
    let covered = map.tiles.iter().filter(|t| t.cover != 0).count();
    let empty = |t: &&Tile| t.regions.is_empty() && t.nodes.is_empty();
    let empty = map.tiles.iter().filter(empty).count();
    let cover_label = |t: &&Tile| {
        let entities = t.regions.len() + t.nodes.len();
        t.labels.iter().any(|a| a.entity as usize == entities)
    };
    let labelled = map.tiles.iter().filter(cover_label).count();
    assert!(
        covered > 0 && empty > 0 && labelled > 0,
        "{covered} {empty} {labelled}"
    );
    let s = reader.section("positions").unwrap();
    assert_eq!(
        (s.element, s.chunk, s.count),
        (Element::F32, 256, 2 * nodes)
    );
    // Every array of every element type.
    let mut elements = std::collections::BTreeSet::new();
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

#[test]
fn the_census_finds_each_planted_fault() {
    let map = pyramid(2, 5);
    let census = |tiles: &[Tile]| {
        let mut c = Census::new(&Memory::unlimited(), &map.info).unwrap();
        tiles.iter().for_each(|t| c.add(t).unwrap());
        c.finish(5)
    };
    assert_eq!(census(&map.tiles).popping, 0);
    let large = MapInfo {
        nodes: 1 << 32,
        ..map.info
    };
    let refusal = Census::new(&Memory::unlimited(), &large);
    assert!(matches!(refusal, Err(EgmapError::Invalid(_))));
    // A node shown at its zmin, gone one zoom deeper, back after.
    let nodes = || map.tiles.iter().flat_map(|t| &t.nodes);
    let (v, zmin) = nodes()
        .find(|v| v.zmin <= 3)
        .map(|v| (v.id, v.zmin))
        .unwrap();
    let without = |z: u8| {
        let mut tiles = map.tiles.clone();
        for t in tiles.iter_mut().filter(|t| t.z == z) {
            if let Some(j) = t.nodes.iter().position(|n| n.id == v) {
                let e = (t.regions.len() + j) as u32;
                t.labels.retain(|a| a.entity != e);
                for a in t.labels.iter_mut().filter(|a| a.entity > e) {
                    a.entity -= 1;
                }
                t.nodes.remove(j);
            }
        }
        census(&tiles)
    };
    let r = without(zmin + 1);
    assert_eq!((r.popping, r.vanished, r.late), (1, 0, 0), "{r:?}");
    assert_eq!(without(zmin).late, 1);
    assert_eq!(without(5).vanished, 1);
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
    // A label of another text in one zoom.
    let labelled = |t: &Tile| {
        t.labels
            .iter()
            .position(|a| (a.entity as usize) < t.regions.len() && a.z_on < t.z)
    };
    let mut renamed = map.tiles.clone();
    let t = renamed.iter_mut().find(|t| labelled(t).is_some()).unwrap();
    let a = labelled(t).unwrap();
    t.labels[a].text = t.strings.len() as u32;
    t.strings.push("another".into());
    assert_eq!(census(&renamed).inconsistent, 1);
    let mut unlabelled = map.tiles.clone();
    let (z, id) = unlabelled
        .iter()
        .find_map(|t| {
            t.labels
                .iter()
                .find(|a| a.z_off > t.z + 2 && (a.entity as usize) < t.regions.len())
                .map(|a| (t.z + 1, t.regions[a.entity as usize].id))
        })
        .unwrap();
    for t in unlabelled.iter_mut().filter(|t| t.z == z) {
        if let Some(i) = t.regions.iter().position(|g| g.id == id) {
            t.labels.retain(|a| a.entity as usize != i);
        }
    }
    let r = census(&unlabelled);
    assert_eq!((r.label_popping, r.label_cut), (1, 1), "{r:?}");
    // A tile of another map.
    let mut other = Census::new(
        &Memory::unlimited(),
        &bare(&[(0, RegionKind::Root, 0)]).info,
    );
    assert!(other.as_mut().unwrap().add(&map.tiles[0]).is_err());
}

/// The matrix of siblings is optional: without it, what joins two children is not known.
#[test]
fn a_map_without_a_matrix_passes() {
    for mut map in [pyramid(1, 2), directed()] {
        map.arrays.retain(|name, _| !name.contains("matrix"));
        verify(map.write(64)).unwrap();
    }
}

/// Without `adjacency.dir`, a link of a directed map says only that one of its two pairs
/// is there: an event count of 0 is not refused.
#[test]
fn a_directed_map_without_the_direction_of_its_links_passes() {
    let mut map = directed();
    map.arrays.remove("adjacency.dir").unwrap();
    verify(map.write(64)).unwrap();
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
        // One pair between regions 2 and 3, and one between the two of the lower level.
        map.info.edges = 2;
        map.metadata.source.edges = 2;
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
    verify(more.write(1 << 14)).unwrap();
    let last = more.u32s("regions.partner").len() - 1;
    more.u32s("regions.partner")[last] = 0;
    refused(verify(more.write(1 << 14)), "another partner");
    let mut most = map(65_535);
    verify(most.write(1 << 14)).unwrap();
    most.u32s("regions.partner")[2] = 4;
    refused(verify(most.write(1 << 14)), "another partner");
}

/// The partner is the sibling of the most pairs, both directions together: here 3 leave
/// the first region for the second, and 2 come back from the third.
#[test]
fn a_partner_counts_both_directions() {
    let mut map = bare(&[
        (0, RegionKind::Root, 9),
        (0, RegionKind::Community, 3),
        (0, RegionKind::Community, 3),
        (0, RegionKind::Community, 3),
    ]);
    map.info.edges = 5;
    map.metadata.source.edges = 5;
    map.metadata.source.directed = true;
    map.arrays.remove("measures.m1.external");
    map.set("measures.m1.internal", vec![5_u64, 0, 0, 0]);
    map.set("measures.m1.out", vec![0_u64, 3, 0, 2]);
    map.set("measures.m1.in", vec![0_u64, 2, 3, 0]);
    map.set("matrix.offsets", vec![0_u64, 2, 2, 2, 2]);
    map.set("matrix.pairs", vec![1_u32 << 16 | 2, 1 << 16 | 3]);
    map.set("measures.m1.matrix.out", vec![3_u64, 0]);
    map.set("measures.m1.matrix.in", vec![0_u64, 2]);
    map.set("regions.partner", vec![0_u32, 2, 1, 1]);
    verify(map.write(64)).unwrap();
    map.u32s("regions.partner")[1] = 3;
    refused(verify(map.write(64)), "another partner");
}

/// Amounts of 0 are amounts: a pair can sum to nothing, and still has its event.
#[test]
fn a_link_may_have_the_amount_0() {
    let map = Raw::of(&small(), 64);
    let nothing = 0_i128.to_le_bytes();
    let one = poke(&map, "measures.m4.links", 0, &nothing);
    let both = poke(&one, "measures.m4.links", mirror(&map, 0), &nothing);
    verify(both.build()).unwrap();
}

/// The bits of the map positions end with their last word.
#[test]
fn a_map_of_64_nodes_passes() {
    let rows = [(0, RegionKind::Root, 64), (0, RegionKind::Community, 64)];
    verify(bare(&rows).write(64)).unwrap();
}

#[test]
fn a_region_covers_a_tile_from_its_first_zoom_on() {
    verify(covered_from(1).build()).unwrap();
}

#[test]
fn the_whole_file_check_refuses_what_one_tile_cannot_show() {
    // A header whose deepest zoom has no tile.
    let mut raw = Raw::of(&pyramid(3, 3), 64);
    raw.zooms.1 = 9;
    refused(verify(raw.build()), "header's zooms");
    // A region colour other than its parent's, in every tile.
    let mut map = pyramid(9, 3);
    let parents = map.u32s("regions.parent").clone();
    let child = parents.iter().rposition(|&p| p != 0).unwrap() as u32;
    for t in &mut map.tiles {
        for g in t.regions.iter_mut().filter(|g| g.id == child) {
            g.colour = (g.colour + 1) % 5;
        }
    }
    refused(verify(map.write(5)), "disagrees with its");
    // A table count other than the tiles'.
    let mut map = pyramid(9, 3);
    let last = map
        .u64s("regions.nodes")
        .iter()
        .rposition(|&n| n > 1)
        .unwrap();
    map.u64s("regions.nodes")[last] -= 1;
    assert!(verify(map.write(5)).is_err());
    // One direction of a pair missing.
    let mut map = pyramid(8, 3);
    let offsets = map.u64s("adjacency.offsets").clone();
    let u = offsets.windows(2).position(|w| w[1] > w[0]).unwrap();
    map.u32s("adjacency.targets").remove(offsets[u] as usize);
    map.u64s("adjacency.offsets")[u + 1..]
        .iter_mut()
        .for_each(|o| *o -= 1);
    map.arrays.retain(|name, _| !name.contains(".links"));
    refused(verify(map.write(5)), "symmetric");
    // A covering region taken away, and one that does not cover its tile.
    let map = pyramid(9, 3);
    let covered = |t: &Tile| t.cover != 0 && !t.regions.is_empty();
    let i = map.tiles.iter().position(covered).unwrap();
    let mut none = map.clone();
    uncover(&mut none.tiles[i]);
    refused(verify(none.write(5)), "its covering region");
    let mut wrong = map.clone();
    let t = &mut wrong.tiles[i];
    let other = (1..map.info.regions as u32)
        .find(|&g| g != t.cover && t.regions.iter().all(|r| r.id != g))
        .unwrap();
    uncover(t);
    t.cover = other;
    refused(verify(wrong.write(5)), "its covering region");
    // A matrix pair of a rank past the parent's children.
    let mut map = pyramid(8, 3);
    map.u32s("matrix.pairs")[0] = 1 << 16 | 0xFFFF;
    refused(verify(map.write(5)), "matrix: row");
    // A node drawn in a region that does not hold it.
    let mut map = pyramid(8, 3);
    let home = map
        .tiles
        .iter()
        .flat_map(|t| &t.nodes)
        .next()
        .unwrap()
        .region;
    let other = (1..map.info.regions as u32).rfind(|&g| g != home).unwrap();
    for t in &mut map.tiles {
        for v in t.nodes.iter_mut().filter(|v| v.region == home) {
            v.region = other;
        }
    }
    refused(verify(map.write(5)), "at a map position of its region");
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
    for map in [pyramid(1, 2), directed()] {
        let mut seen = 0;
        for (name, data) in &map.arrays {
            if !name.starts_with("measures.") || matches!(data, Data::F64(_)) {
                continue;
            }
            let count = data.bytes().len() / data.element().width();
            for i in [0, count / 2, count - 1] {
                let mut wrong = map.clone();
                wrong.tiles.clear();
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
        // Four exact measures; links of three.
        assert_eq!(seen, if directed { 4 * 5 + 3 * 2 } else { 4 * 3 + 3 });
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
    let most = wrong.u64s("measures.m3.internal")[p] * 2 + 100;
    wrong.u64s("measures.m3.internal")[c] += most;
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
    // The figures that the check states, for 3,001 regions and 3,000 nodes and chunks of
    // 1,024 values of 8 bytes, before the rounding of each block.
    let least = 80 * 3_001 + 36 * 3_000 + 3_000 / 8 + 10 * 8 * 1_024;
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
