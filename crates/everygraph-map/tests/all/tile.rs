// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A tile's payload (§ 4): a random tile that passes § 4.3 decodes to itself, and its
//! bytes are the only bytes of that tile: any damaged payload is refused or decodes to a
//! tile that encodes back to those bytes.

use std::f64::consts::PI;

use everygraph_core::{Memory, MemorySource};
use everygraph_map::egmap::{
    EgmapError, MAX_DECODED_BYTES, MAX_ZOOM, MapInfo, MapWriter, Node, Region, RegionKind, Tile,
};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;

use crate::refused;
use crate::support::{RULE, meets, random_tile, size, sort_strings};

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(200))]

    #[test]
    fn a_tile_round_trips_and_its_bytes_are_canonical(
        seed in any::<u64>(), z in 0_u8..=MAX_ZOOM, regions in 0_usize..40, nodes in 0_usize..60,
    ) {
        let tile = random_tile(&mut SplitMix64::new(seed), z, regions, nodes);
        let bytes = tile.encode().unwrap();
        prop_assert_eq!(bytes.len() % 8, 0);
        let back = Tile::decode(&bytes).unwrap();
        prop_assert_eq!(&back, &tile);
        prop_assert_eq!(back.encode().unwrap(), bytes);
    }

    #[test]
    fn a_damaged_tile_is_refused_or_reads_as_exactly_its_bytes(
        seed in any::<u64>(), hits in proptest::collection::vec((any::<u16>(), any::<u8>()), 1..4),
        cut in any::<u16>(),
    ) {
        let tile = random_tile(&mut SplitMix64::new(seed), 5, 6, 8);
        let mut bytes = tile.encode().unwrap();
        for (at, x) in hits {
            let i = usize::from(at) % bytes.len();
            bytes[i] ^= x | 1;
        }
        if cut % 4 == 0 {
            bytes.truncate(usize::from(cut) % bytes.len());
        }
        if let Ok(t) = Tile::decode(&bytes) {
            // Optional blocks it skipped follow the known ones (§ 4.2).
            prop_assert!(bytes.starts_with(&t.encode().unwrap()));
        }
    }
}

#[test]
fn a_tile_that_breaks_a_rule_is_refused_by_the_writer() {
    // One with a name.
    let mut tiles = (0..).map(|seed| random_tile(&mut SplitMix64::new(seed), 6, 8, 10));
    let base = tiles.find(|t| t.strings.len() > 1).unwrap();
    assert!(base.encode().is_ok());
    // The covering region is 0 where none covers: so of this rule the words count too.
    let mut root = base.clone();
    root.regions[0].id = 0;
    let said = root.encode().unwrap_err().to_string();
    assert!(said.contains("do not increase from 1"), "{said}");
    // A name that is not empty.
    fn named(t: &mut Tile) {
        let name = t.strings.iter().position(|s| !s.is_empty());
        t.regions[0].name = name.unwrap() as u32;
    }
    type Edit = Box<dyn Fn(&mut Tile)>;
    // The quarters of the label of the first region, in the order of the columns.
    fn label(t: &mut Tile, [on, full, top, edge, off]: [Option<u8>; 5]) {
        let g = &mut t.regions[0];
        // One that has a long form.
        (g.kind, g.merged, g.name) = (RegionKind::Aggregate, 3, 0);
        (g.z_on, g.z_full, g.z_top, g.z_edge, g.z_off) = (on, full, top, edge, off);
    }
    let breaks: Vec<(&str, Edit)> = vec![
        ("zoom 17", Box::new(|t| t.z = 17)),
        ("x outside the zoom", Box::new(|t| t.x = 64)),
        ("ids out of order", Box::new(|t| t.regions.swap(0, 1))),
        ("node ids out of order", Box::new(|t| t.nodes.swap(0, 1))),
        ("a region of no depth", Box::new(|t| t.regions[0].depth = 0)),
        (
            "a label before its region",
            Box::new(|t| {
                t.regions[0].zmin = 3;
                label(t, [Some(11), None, None, None, Some(40)]);
            }),
        ),
        (
            "a label in its long form before it is on",
            Box::new(|t| label(t, [Some(24), Some(23), None, None, Some(40)])),
        ),
        (
            "a label at the top before it is on",
            Box::new(|t| label(t, [Some(24), None, Some(23), None, Some(40)])),
        ),
        (
            "a label on the outline before it is on",
            Box::new(|t| label(t, [Some(24), None, None, Some(23), Some(40)])),
        ),
        (
            "a label at the top after the outline",
            Box::new(|t| label(t, [Some(24), None, Some(30), Some(30), Some(40)])),
        ),
        (
            "a label with a long form on the outline",
            Box::new(|t| label(t, [Some(24), Some(30), None, Some(30), Some(40)])),
        ),
        (
            "a label that comes where it is off",
            Box::new(|t| label(t, [Some(40), None, None, None, Some(40)])),
        ),
        (
            "a label on the outline where it is off",
            Box::new(|t| label(t, [Some(24), None, None, Some(40), Some(40)])),
        ),
        (
            "a label that is never on and has a long form",
            Box::new(|t| label(t, [None, Some(30), None, None, Some(40)])),
        ),
        (
            "a label at the top after the last quarter",
            Box::new(|t| label(t, [Some(24), None, Some(81), None, None])),
        ),
        (
            "a name on a label that is never on",
            Box::new(|t| {
                label(t, [None; 5]);
                (t.regions[0].kind, t.regions[0].merged) = (RegionKind::Community, 0);
                named(t);
            }),
        ),
        (
            "a name beside small regions",
            Box::new(|t| {
                label(t, [Some(24), None, None, None, None]);
                named(t);
            }),
        ),
        (
            "a long form of a number of nodes",
            Box::new(|t| {
                label(t, [Some(24), Some(24), None, None, None]);
                (t.regions[0].kind, t.regions[0].merged) = (RegionKind::Community, 0);
            }),
        ),
        (
            "an aggregate of no region",
            Box::new(|t| (t.regions[0].kind, t.regions[0].merged) = (RegionKind::Aggregate, 0)),
        ),
        (
            "small regions in a community",
            Box::new(|t| (t.regions[0].kind, t.regions[0].merged) = (RegionKind::Community, 1)),
        ),
        (
            "a name on before its node",
            Box::new(|t| {
                t.nodes[0].zmin = 3;
                t.nodes[0].z_on = Some(11);
            }),
        ),
        (
            "a name on after the last quarter",
            Box::new(|t| t.nodes[0].z_on = Some(81)),
        ),
        (
            "nodes from zoom 17",
            Box::new(|t| t.regions[0].z_nodes = Some(17)),
        ),
        (
            "a label off after the last quarter",
            Box::new(|t| t.regions[0].z_off = Some(81)),
        ),
        (
            "a name below its node after the last quarter",
            Box::new(|t| (t.nodes[0].z_on, t.nodes[0].z_below) = (Some(70), Some(81))),
        ),
        (
            "a name below its node before it is on",
            Box::new(|t| (t.nodes[0].z_on, t.nodes[0].z_below) = (Some(70), Some(69))),
        ),
        (
            "a name below its node that is never on",
            Box::new(|t| (t.nodes[0].z_on, t.nodes[0].z_below) = (None, Some(70))),
        ),
        (
            "kind root",
            Box::new(|t| t.regions[0].kind = RegionKind::Root),
        ),
        ("colour 10", Box::new(|t| t.regions[0].colour = 10)),
        ("node colour 10", Box::new(|t| t.nodes[0].colour = 10)),
        ("zmin above the zoom", Box::new(|t| t.nodes[0].zmin = 7)),
        ("no nodes", Box::new(|t| t.regions[0].nodes = 0)),
        ("node in region 0", Box::new(|t| t.nodes[0].region = 0)),
        (
            "a known kind as a later one",
            Box::new(|t| t.regions[0].kind = RegionKind::Later(6)),
        ),
        ("NaN", Box::new(|t| t.nodes[0].x = f32::NAN)),
        ("negative zero", Box::new(|t| t.nodes[0].y = -0.0)),
        ("radius 0", Box::new(|t| t.nodes[0].r = 0.0)),
        (
            "disc away from the tile",
            Box::new(|t| {
                t.nodes[0].x = if t.x == 0 { 0.9 } else { 0.0 };
                t.nodes[0].r = 1e-6;
            }),
        ),
        ("disc covering the tile", Box::new(|t| t.regions[0].r = 1.0)),
        (
            "a cover that is not in the tile",
            Box::new(|t| t.cover = 1 << 20),
        ),
        (
            "a cover that does not cover the tile",
            Box::new(|t| t.cover = t.regions[0].id),
        ),
        (
            "name out of range",
            Box::new(|t| t.nodes[0].name = t.strings.len() as u32),
        ),
        (
            "strings out of order",
            Box::new(|t| {
                t.strings.push(String::new());
            }),
        ),
        (
            "a region with a name out of range",
            Box::new(|t| t.regions[0].name = t.strings.len() as u32),
        ),
    ];
    for (what, edit) in breaks {
        let mut t = base.clone();
        edit(&mut t);
        assert!(
            matches!(t.encode(), Err(EgmapError::Invalid(_))),
            "the writer took a tile with {what}"
        );
    }
}

#[test]
fn a_refusal_names_the_tile() {
    for (x, y) in [(2, 0), (0, 2)] {
        match Tile::new(1, x, y).encode() {
            Err(EgmapError::Invalid(m)) => assert!(m.contains(&format!("tile 1/{x}/{y}")), "{m}"),
            r => panic!("{r:?}"),
        }
    }
}

#[test]
fn a_payload_past_the_cap_is_neither_written_nor_read() {
    // The header, a block header, the end of the one string, and its bytes.
    let mut tile = Tile::new(0, 0, 0);
    tile.strings
        .push("z".repeat(MAX_DECODED_BYTES - 24 - 16 - 8));
    let bytes = tile.encode().unwrap();
    assert_eq!(bytes.len(), MAX_DECODED_BYTES);
    assert_eq!(Tile::decode(&bytes).unwrap(), tile);
    tile.strings[0].push('z');
    match tile.encode() {
        Err(EgmapError::Invalid(m)) => assert!(m.contains("more than 1 MiB"), "{m}"),
        r => panic!("{r:?}"),
    }
    let mut bytes = Tile::new(0, 0, 0).encode().unwrap();
    bytes.resize(MAX_DECODED_BYTES + 1, 0);
    refused(Tile::decode(&bytes), "larger than 1 MiB");
}

/// Lengths that wrap where a `usize` has 32 bits, as in a browser (§ 1).
#[test]
fn a_block_of_more_rows_than_a_payload_holds_is_refused() {
    let with = |tag: u32, rows: u32, body: &[u8]| {
        let mut b = Tile::new(0, 0, 0).encode().unwrap();
        b.extend(tag.to_le_bytes());
        b.extend(rows.to_le_bytes());
        b.extend((body.len() as u64).to_le_bytes());
        b.extend(body);
        Tile::decode(&b)
    };
    let strings = 0x8000_0003;
    let end = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0];
    refused(with(strings, 1, &end), "overruns its block");
    refused(with(strings, 1 << 30, &[]), "overruns its block");
    refused(with(strings, u32::MAX, &[]), "overruns its block");
    for tag in 0x8000_0001..strings {
        for rows in [1 << 29, 1 << 30, 1 << 31, u32::MAX] {
            refused(with(tag, rows, &[]), "the length its rows give");
        }
    }
}

#[test]
fn block_numbers_start_at_1_and_unknown_ones_are_skipped_only_when_optional() {
    let tile = random_tile(&mut SplitMix64::new(11), 4, 3, 3);
    let bytes = tile.encode().unwrap();
    let with = |tag: u32| {
        let mut b = bytes.clone();
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&1_u32.to_le_bytes());
        b.extend_from_slice(&8_u64.to_le_bytes());
        b.extend_from_slice(&[9; 8]);
        b
    };
    assert_eq!(Tile::decode(&with(0x0000_0010)).unwrap(), tile);
    refused(Tile::decode(&with(0x8000_0010)), "unknown required block");
    // Rows of no byte: the block header ends the payload.
    let mut none = with(0x10);
    none.truncate(bytes.len() + 16);
    none[bytes.len() + 8] = 0;
    assert_eq!(Tile::decode(&none).unwrap(), tile);
    // A block number 0, alone after the header.
    let mut zero = bytes[..24].to_vec();
    zero.extend_from_slice(&with(0)[bytes.len()..]);
    refused(Tile::decode(&zero), "do not start at 1");
    // Every other version, an earlier one too, whatever follows it.
    for (at, version) in [(4, 1), (6, 2), (6, 4)] {
        let mut other = bytes[..8].to_vec();
        other[at] = version;
        assert!(matches!(
            Tile::decode(&other),
            Err(EgmapError::OtherVersion(_))
        ));
    }
    let mut bare = bytes;
    bare[24 + 3] &= 0x7F;
    refused(Tile::decode(&bare), "lacks its required bit");
}

#[test]
fn zoom_16_separates_pixels_and_zoom_17_is_refused() {
    // Between 0.5 and 1 the f32 spacing is 2^-24 of the map: one pixel at zoom 16.
    let below_one = f32::from_bits(1.0_f32.to_bits() - 1);
    let gap = (1.0 - f64::from(below_one)) * 256.0 * f64::from(1_u32 << MAX_ZOOM);
    assert_eq!(gap, 1.0);
    assert_eq!(MAX_ZOOM, 16);
    assert_eq!(size(3.0 / 256.0, 3.0), 0);
    assert_eq!(
        size(f32::from_bits((3.0_f32 / 256.0).to_bits() - 1), 3.0),
        1
    );
    assert_eq!(size(1e-12, 3.0), 17);
    assert!(matches!(
        Tile::new(17, 0, 0).encode(),
        Err(EgmapError::Invalid(_))
    ));
    let mut w = MapWriter::create(
        MemorySource::new(Vec::new()),
        &Memory::unlimited(),
        MapInfo::default(),
    )
    .unwrap();
    assert!(
        w.add_tiles(1, |_| Ok::<_, EgmapError>(Tile::new(17, 0, 0)))
            .is_err()
    );
}

/// A node has a name of at most 120 bytes, and a region one of at most 24 characters (§ 4.3).
#[test]
fn a_name_is_as_long_as_a_tile_allows() {
    let base = random_tile(&mut SplitMix64::new(7), 6, 8, 10);
    let with = |node: String, region: String| {
        let mut t = base.clone();
        let last = t.strings.len() as u32;
        t.strings.extend([node, region]);
        let g = &mut t.regions[0];
        (g.kind, g.merged, g.zmin, g.name) = (RegionKind::Community, 0, 0, last + 1);
        (g.z_on, g.z_full, g.z_top, g.z_edge, g.z_off) = (Some(0), None, None, None, None);
        t.nodes[0].name = last;
        sort_strings(&mut t);
        t.encode()
    };
    let (most, long) = ("é".repeat(60), "é".repeat(24));
    with(most.clone(), long.clone()).unwrap();
    let past = [
        with(most.clone() + "a", long.clone()),
        with(most, long + "a"),
    ];
    for r in past {
        assert!(matches!(r, Err(EgmapError::Invalid(_))), "{r:?}");
    }
}

/// Nodes of 2 pixels as close as discs lie, the names of all as long as they may be: a real
/// tile that is within 2 % of the most that § 3.5 counts.
#[test]
fn a_tile_full_of_the_smallest_nodes_is_written_and_read() {
    let mut tile = Tile::new(3, 3, 4);
    let pixel = 1.0 / f64::from(256 << 3);
    // Rows of discs, each shifted by a radius against the one before.
    for i in 0..5_776 {
        let (column, row) = (i % 76, i / 76);
        let x = -1.9 + 4.0 * f64::from(column) + 2.0 * f64::from(row % 2);
        let y = -1.9 + 2.0 * 3.0_f64.sqrt() * f64::from(row);
        let at = |tile: u32, v: f64| ((f64::from(tile) * 256.0 + v) * pixel) as f32;
        let (x, y, r) = (at(3, x), at(4, y), (2.0 * pixel) as f32);
        if meets((x, y, r), 3, 3, 4) {
            tile.strings.push(format!("{i:0>120}"));
            tile.nodes.push(Node {
                id: i,
                region: 1,
                x,
                y,
                r,
                name: tile.nodes.len() as u32,
                degree: u64::MAX,
                colour: 4,
                zmin: 3,
                z_on: None,
                z_below: None,
            });
        }
    }
    assert!(tile.nodes.len() > 4_908, "{}", tile.nodes.len());
    let bytes = tile.encode().unwrap();
    assert!(bytes.len() > 780_372, "{}", bytes.len());
    assert_eq!(Tile::decode(&bytes).unwrap(), tile);
}

/// The table of § 3.5: the most that a tile holds, from the thresholds of § 3.1 and the
/// widths of the columns, is under the cap.
#[test]
fn no_tile_that_keeps_the_rules_passes_the_cap() {
    // How many discs of a radius of `r` pixels or more meet a tile, none over another.
    let most = |r: f64| {
        let area = 65_536.0 + 1024.0 * r + PI * r * r;
        let around = 1024.0 + 2.0 * PI * r;
        (2.0 / 3.0_f64.sqrt() * area / (4.0 * r * r) + around / (4.0 * r) + 1.0).floor() as usize
    };
    // The bytes of 8 more rows, whose columns end at a multiple of 8.
    let bytes = |rows: usize, edit: &dyn Fn(&mut Tile, usize)| {
        let mut t = Tile::new(0, 0, 0);
        t.strings = std::iter::once(String::new())
            .chain((0..15).map(|i| format!("{i:08x}")))
            .collect();
        (0..rows).for_each(|i| edit(&mut t, i));
        t.encode().unwrap().len()
    };
    let width = |edit: &dyn Fn(&mut Tile, usize)| (bytes(16, edit) - bytes(8, edit)) / 8;
    let region = |t: &mut Tile, i: usize| {
        t.regions.push(Region {
            id: i as u32 + 1,
            x: 0.5,
            y: 0.5,
            r: 0.25,
            name: 0,
            merged: 0,
            nodes: 1,
            kind: RegionKind::Community,
            colour: 0,
            depth: 1,
            zmin: 0,
            z_nodes: None,
            z_on: None,
            z_full: None,
            z_top: None,
            z_edge: None,
            z_off: None,
        });
    };
    let node = width(&|t, i| {
        t.nodes.push(Node {
            id: i as u32,
            region: 1,
            x: 0.5,
            y: 0.5,
            r: 0.25,
            name: i as u32,
            degree: 1,
            colour: 0,
            zmin: 0,
            z_on: None,
            z_below: None,
        });
    });
    let region = width(&region);
    assert_eq!((node, region), (36, 42));
    // The end of a string, the name of a node, and that of a region.
    let (end, name, short) = (4, 120, 24 * 4);
    let nodes = most(RULE.node_px) * (node + end + name);
    // The regions that hold another entity of the tile, by their radius: none of those from
    // `r` to 10/9 of it holds another of them. And the covering region.
    let radii = |from: f64, to: f64| {
        let next = |r: &f64| Some(r * 10.0 / 9.0);
        std::iter::successors(Some(from), next).take_while(move |&r| r < to)
    };
    let deepest = f64::from(256 << MAX_ZOOM);
    let open: usize = radii(RULE.open_px, deepest).map(most).sum();
    let regions = (open + 1) * (region + end + short);
    // The header, those of the blocks, and at most 7 bytes after each of 30 columns.
    let rest = 24 + 3 * 16 + 30 * 7;
    assert_eq!((nodes, regions, rest), (801_280, 220_384, 282));
    let all = nodes + regions + rest;
    assert_eq!(all, 1_021_946);
    assert!(all < MAX_DECODED_BYTES);
}
