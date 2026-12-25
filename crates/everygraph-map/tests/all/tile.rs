// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A tile's payload (§ 4): a random tile that passes § 4.3 decodes to itself, and its
//! bytes are the only bytes of that tile: any damaged payload is refused or decodes to a
//! tile that encodes back to those bytes.

use everygraph_core::{Memory, MemorySource};
use everygraph_map::egmap::{
    EgmapError, Label, MAX_DECODED_BYTES, MAX_ZOOM, MapInfo, MapWriter, RegionKind, Tile,
};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;

use crate::refused;
use crate::support::{random_tile, size};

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
            // Minor versions read alike (§ 8); the writer writes its own. Optional
            // blocks it skipped follow the known ones (§ 4.2).
            bytes[6..8].fill(0);
            prop_assert!(bytes.starts_with(&t.encode().unwrap()));
        }
    }
}

#[test]
fn a_tile_that_breaks_a_rule_is_refused_by_the_writer() {
    let base = random_tile(&mut SplitMix64::new(7), 6, 8, 10);
    assert!(base.encode().is_ok());
    type Edit = Box<dyn Fn(&mut Tile)>;
    let breaks: Vec<(&str, Edit)> = vec![
        ("zoom 17", Box::new(|t| t.z = 17)),
        ("x outside the zoom", Box::new(|t| t.x = 64)),
        ("ids out of order", Box::new(|t| t.regions.swap(0, 1))),
        ("node ids out of order", Box::new(|t| t.nodes.swap(0, 1))),
        ("labels out of order", Box::new(|t| t.labels.swap(0, 1))),
        (
            "region 0 under a cover",
            Box::new(|t| {
                t.regions[0].id = 0;
                t.cover = 1 << 20;
            }),
        ),
        (
            "region label before its region",
            Box::new(|t| {
                let i = t.labels[0].entity as usize;
                assert!(i < t.regions.len(), "the first label is of a node");
                t.regions[i].zmin = t.z;
                t.labels[0].z_on = t.z - 1;
            }),
        ),
        ("region 0", Box::new(|t| t.regions[0].id = 0)),
        (
            "kind root",
            Box::new(|t| t.regions[0].kind = RegionKind::Root),
        ),
        ("colour 5", Box::new(|t| t.regions[0].colour = 5)),
        ("node colour 5", Box::new(|t| t.nodes[0].colour = 5)),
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
        ("cover in the tile", Box::new(|t| t.cover = t.regions[0].id)),
        (
            "cover label without a cover",
            Box::new(|t| {
                t.labels.push(Label {
                    entity: (t.regions.len() + t.nodes.len()) as u32,
                    ..t.labels[0]
                });
            }),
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
            "label of nothing",
            Box::new(|t| {
                t.labels.push(Label {
                    entity: 10_000,
                    ..t.labels[0]
                });
            }),
        ),
        (
            "label off at this zoom",
            Box::new(|t| t.labels[0].z_off = t.z),
        ),
        ("label past zoom 16", Box::new(|t| t.labels[0].z_off = 18)),
        (
            "label before its entity",
            Box::new(|t| {
                let i = t
                    .labels
                    .iter()
                    .position(|a| a.entity as usize >= t.regions.len())
                    .unwrap();
                let v = t.labels[i].entity as usize - t.regions.len();
                t.nodes[v].zmin = t.z;
                t.labels[i].z_on = t.z - 1;
            }),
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
        .push("z".repeat(MAX_DECODED_BYTES - 48 - 16 - 8));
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
    let strings = 0x8000_0004;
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
    assert!(matches!(
        Tile::decode(&with(0x8000_0010)),
        Err(EgmapError::Unsupported(_))
    ));
    // Rows of no byte: the block header ends the payload.
    let mut none = with(0x10);
    none.truncate(bytes.len() + 16);
    none[bytes.len() + 8] = 0;
    assert_eq!(Tile::decode(&none).unwrap(), tile);
    // A block number 0, alone after the header.
    let mut zero = bytes[..48].to_vec();
    zero.extend_from_slice(&with(0)[bytes.len()..]);
    refused(Tile::decode(&zero), "block");
    let mut later = bytes.clone();
    later[4] = 2;
    assert!(matches!(
        Tile::decode(&later),
        Err(EgmapError::Unsupported(_))
    ));
    let mut minor = bytes.clone();
    minor[6] = 9;
    assert_eq!(Tile::decode(&minor).unwrap(), tile);
    let mut bare = bytes;
    bare[48 + 3] &= 0x7F;
    refused(Tile::decode(&bare), "block");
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
    assert!(w.add_tile(&Tile::new(17, 0, 0)).is_err());
}
