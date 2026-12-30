// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the writer refuses, and a write that fails at any operation.

use std::error::Error;
use std::io::Read;
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_io::faults::{FaultPlan, Faulty};
use everygraph_map::egmap::{
    EgmapError, Element, MapInfo, MapReader, MapWriter, RegionKind, Tile, Values,
};

use crate::mapped::tiles;
use crate::support::fixtures::{directed, full, grouped, small};
use crate::support::map::{Map, add_layers, choose, pyramid, summary};
use crate::support::raw::region;
use crate::{Mem, open, read_array, verify};

fn invalid<T: std::fmt::Debug>(r: Result<T, EgmapError>, what: &str) {
    match r {
        Err(EgmapError::Invalid(m)) if m.contains(what) => {}
        r => panic!("wanted a refusal for {what:?}: {r:?}"),
    }
}

fn writer(info: MapInfo) -> MapWriter<Mem> {
    MapWriter::create(Mem::new(Vec::new()), &Memory::unlimited(), info).unwrap()
}

/// Adds tiles that are there already.
fn add(w: &mut MapWriter<Mem>, tiles: &[Tile]) -> Result<(), EgmapError> {
    w.add_tiles(tiles.len(), |i| Ok(tiles[i].clone()))
}

#[test]
fn the_writer_refuses_what_breaks_its_order() {
    type Call<'a> = &'a dyn Fn(&mut MapWriter<Mem>) -> Result<(), EgmapError>;
    let map = pyramid(5);
    // After an array and one tile, and after the array `positions`: the call is refused, and
    // so is every one after it.
    let refuses = |array: Option<bool>, what: &str, call: Call<'_>| {
        let mut w = writer(map.info);
        w.begin_array("first", Element::U8, 1024).unwrap();
        w.end_array().unwrap();
        add(&mut w, &map.tiles[..1]).unwrap();
        if let Some(ended) = array {
            w.begin_array("positions", Element::F32, 1024).unwrap();
            w.write_values(Values::F32(&[0.0])).unwrap();
            if ended {
                w.end_array().unwrap();
            }
        }
        invalid(call(&mut w), what);
        for again in [
            add(&mut w, &map.tiles[2..3]),
            add(&mut w, &[]),
            w.begin_array("free", Element::U8, 1024),
            w.write_values(Values::F32(&[0.0])),
            w.end_array(),
            w.finish(&map.metadata).map(drop),
        ] {
            invalid(again, "an earlier call failed");
        }
    };
    let none = None;
    let (open, ended) = (Some(false), Some(true));
    let tiles = &map.tiles;
    let tile = |i: usize| move |w: &mut MapWriter<Mem>| add(w, &tiles[i..=i]);
    let begin = |name: &'static str, element, chunk| {
        move |w: &mut MapWriter<Mem>| w.begin_array(name, element, chunk)
    };
    refuses(none, "increasing tile id", &tile(0));
    refuses(none, "increasing tile id", &|w| {
        add(w, &[tiles[3].clone(), tiles[2].clone()])
    });
    invalid(add(&mut writer(map.info), &tiles[1..2]), "the first tile");
    refuses(ended, "between two tiles", &tile(2));
    refuses(open, "still open", &tile(2));
    refuses(none, "no array is open", &|w| {
        w.write_values(Values::F32(&[0.0]))
    });
    refuses(ended, "no array is open", &|w| w.end_array());
    refuses(open, "another type", &|w| w.write_values(Values::U32(&[1])));
    for bad in [f32::NAN, f32::INFINITY, -0.0] {
        refuses(open, "a NaN", &|w| w.write_values(Values::F32(&[bad])));
        refuses(none, "a NaN", &|w| {
            w.begin_array("wide", Element::F64, 1024)?;
            w.write_values(Values::F64(&[bad.into()]))
        });
    }
    refuses(open, "still open", &begin("other", Element::U8, 1024));
    // The names of the second-level tables are the writer's.
    for name in ["positions", "Bad name", "", "measures"] {
        refuses(ended, "free section name", &begin(name, Element::U8, 1024));
    }
    refuses(
        none,
        "free section name",
        &begin("table", Element::Table, 16),
    );
    for (element, chunk) in [
        (Element::U8, 0),
        (Element::U8, 1023),
        (Element::I256, 31),
        (Element::U64, 1 << 18),
        (Element::I256, (1 << 15) + 1),
    ] {
        refuses(none, "1 KiB to 1 MiB", &begin("chunk", element, chunk));
    }
    let mut w = writer(map.info);
    w.begin_array("wide", Element::I128, 64).unwrap();
    let most = 10_i128.pow(38);
    w.write_values(Values::I128(&[most - 1, 1 - most])).unwrap();
    invalid(w.write_values(Values::I128(&[-most])), "more digits");
    let mut w = writer(map.info);
    w.begin_array("wide", Element::I256, 32).unwrap();
    // The number of these digits, in 32 bytes.
    let number = |digits: String| {
        digits.bytes().fold([0; 32], |mut number, digit| {
            let mut carry = u16::from(digit - b'0');
            for byte in &mut number {
                let next = 10 * u16::from(*byte) + carry;
                [*byte, _] = next.to_le_bytes();
                carry = next >> 8;
            }
            number
        })
    };
    w.write_values(Values::I256(&[number("9".repeat(76))]))
        .unwrap();
    let above = number(format!("1{}", "0".repeat(76)));
    invalid(w.write_values(Values::I256(&[above])), "more digits");
    let w = MapWriter::create(Mem::new(vec![0]), &Memory::unlimited(), map.info);
    invalid(w, "an empty sink");
    for info in [
        MapInfo {
            nodes: 1 << 32,
            ..map.info
        },
        MapInfo {
            regions: 1 << 32,
            ..map.info
        },
    ] {
        let w = MapWriter::create(Mem::new(Vec::new()), &Memory::unlimited(), info);
        invalid(w, "has fewer than 2^32");
    }
    let _ = writer(MapInfo {
        nodes: u32::MAX.into(),
        regions: u32::MAX.into(),
        ..map.info
    });
}

/// An error says what it comes from, and a broken rule comes from nothing else.
#[test]
fn an_error_gives_its_cause() {
    let failing = Faulty::new(Mem::new(small().write(64)), FaultPlan::at(0));
    let read = MapReader::open(failing).unwrap_err();
    let none = Memory::from(Arc::new(Budget::new(0)));
    let memory = open(small().write(64)).unwrap().verify(&none).unwrap_err();
    let failing = Faulty::new(Mem::new(Vec::new()), FaultPlan::at(0));
    let write = small().write_into(failing, 64).unwrap_err();
    for e in [read, memory, write] {
        assert!(e.source().is_some(), "{e:?}");
    }
    let broken = open(vec![0; 200]).unwrap_err();
    assert!(broken.source().is_none(), "{broken:?}");
}

#[test]
fn the_writer_does_not_finish_inside_an_array() {
    let map = small();
    let mut w = writer(map.info);
    w.begin_array("positions", Element::F32, 256).unwrap();
    invalid(w.finish(&map.metadata), "still open");
    let w = writer(map.info);
    invalid(w.finish(&map.metadata), "without the tile of zoom 0");
}

/// What a map file holds, but for the bytes of gzip and what follows from their sizes.
pub fn digest(file: Vec<u8>) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    let mut take = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
        }
    };
    // The header after its offsets and counts, and the head of the section table before its
    // checksum.
    take(&file[96..127]);
    take(&file[region(&file, 0).end..][..44]);
    let mut json = Vec::new();
    let metadata = &file[region(&file, 1)];
    flate2::read::GzDecoder::new(metadata)
        .read_to_end(&mut json)
        .unwrap();
    take(&json);
    let reader = open(file).unwrap();
    for s in reader.sections() {
        take(format!("{} {} {} {}", s.name, s.element as u8, s.chunk, s.count).as_bytes());
        take(&read_array(&reader, &s.name));
    }
    let tiles = tiles(&reader);
    tiles.iter().for_each(|t| take(&t.encode().unwrap()));
    hash
}

/// When a digest changes and the maps of the tests did not, the format did: raise its number
/// (§ 8), then write the new digests beside it.
#[test]
fn a_map_of_the_same_format_holds_the_same() {
    let maps = [full(), directed(), summary(grouped(), 5)];
    let text: serde_json::Value = serde_json::from_str(&maps[0].metadata.to_text()).unwrap();
    let format = text["version"].clone();
    let expected = [
        0xABEC_6735_219F_8BD3,
        0x1D22_DFD8_19D6_9D1B,
        0x3FB8_550F_6E5F_4CFB,
    ];
    assert_eq!(
        (format, maps.map(|m| digest(m.write(64)))),
        ("0.5".into(), expected)
    );
}

/// The largest metadata and the largest second-level table.
#[test]
fn a_map_at_the_limits_of_its_tables_reads_back() {
    let mut map = small();
    let room = (1 << 20) - map.metadata.to_text().len();
    map.metadata.description += &"a".repeat(room);
    assert_eq!(map.metadata.to_text().len(), 1 << 20);
    let others = map.arrays.len();
    for i in 0..16_384 {
        map.set(&format!("attributes.a{i}"), Vec::<u8>::new());
    }
    let reader = open(map.write(16)).unwrap();
    assert_eq!(reader.metadata(), &map.metadata);
    assert_eq!(reader.sections().len(), others + 16_384);
}

#[test]
fn the_writer_refuses_a_map_that_a_reader_would() {
    type Edit = fn(&mut Map);
    let cases: [(&str, Edit); 10] = [
        ("is missing", |m| {
            m.arrays.remove("regions.parent");
        }),
        ("wrong type or length", |m| {
            m.arrays.get_mut("positions").unwrap().keep(3);
        }),
        ("wrong type or length", |m| {
            m.set("measures.m1.links", vec![0_u8]);
        }),
        ("is not of this map", |m| m.set("nodes.graph", vec![0_u32])),
        ("twice", |m| {
            m.metadata.measures[2] = m.metadata.measures[0].clone();
        }),
        ("scale", |m| {
            m.metadata.measures[0].kind = everygraph_map::egmap::MeasureKind::Sum {
                column: "value".into(),
                digest: Some([0; 32]),
                amount: everygraph_map::egmap::Amount::Decimal256(77),
            };
        }),
        ("fewer nodes or edges", |m| m.metadata.source.nodes = 0),
        ("a summary map holds", |m| m.info.summary = 4),
        ("larger than 1 MiB", |m| {
            m.metadata.description = "a".repeat(1 << 20);
        }),
        ("table holds 16384", |m| {
            for i in 0..=16_384 {
                m.set(&format!("attributes.a{i}"), Vec::<u8>::new());
            }
        }),
    ];
    for (what, edit) in cases {
        let mut map = small();
        // A summary holds no node in a tile either.
        map.tiles = vec![Tile::new(0, 0, 0)];
        edit(&mut map);
        invalid(map.write_into(Mem::new(Vec::new()), 16), what);
    }
    // Tiles of entities that the section table does not count.
    let map = pyramid(5);
    let t = map.tiles.iter().find(|t| !t.nodes.is_empty()).unwrap();
    for info in [
        MapInfo {
            regions: 1,
            ..map.info
        },
        MapInfo {
            nodes: 0,
            ..map.info
        },
    ] {
        invalid(
            add(&mut writer(info), std::slice::from_ref(t)),
            "does not have",
        );
    }
    let summary = MapInfo {
        summary: 5,
        ..map.info
    };
    invalid(
        add(&mut writer(summary), std::slice::from_ref(t)),
        "holds no nodes",
    );
    let mut other = t.clone();
    other.regions[0].kind = RegionKind::Other;
    invalid(add(&mut writer(map.info), &[other]), "kind other");
}

/// The bytes that a failed write leaves behind are no map: the header is written last.
#[test]
fn a_write_that_fails_at_any_byte_leaves_no_map() {
    let mut whole = pyramid(6);
    choose(&mut whole);
    add_layers(&mut whole);
    for map in [whole, directed()] {
        let clean = Faulty::new(Mem::new(Vec::new()), FaultPlan::NONE);
        let done = map.write_into(clean, 64).unwrap();
        let ops = done.ops();
        let durable = done.durable().to_vec();
        let whole = done.into_inner().into_inner();
        assert!(durable == whole, "a write after the last sync");
        verify(whole.clone()).unwrap();
        // The head, cut at any byte: the rest of it reads as the zeros of the hole.
        for cut in 0..16_384 {
            let mut torn = whole.clone();
            torn[cut..16_384].fill(0);
            assert!(torn == whole || open(torn).is_err(), "a map cut at {cut}");
        }
        // Two writes an array, and the tables, the directory, the metadata, the head.
        assert!(ops > 2 * map.arrays.len() as u64, "{ops} operations");
        for k in 0..ops {
            let mut left = Faulty::new(Mem::new(Vec::new()), FaultPlan::at(k));
            let result = map.write_into(&mut left, 64);
            assert!(
                matches!(result, Err(EgmapError::Write(_))),
                "operation {k} failed and the write gave {result:?}"
            );
            if k + 1 < ops {
                let left = left.into_inner().into_inner();
                assert!(verify(left).is_err(), "a map after a failure at {k}");
                continue;
            }
            // A crash before the last sync may keep the head and lose any other write
            // that no sync made durable: there is none.
            let mut kept = left.durable().to_vec();
            assert!(open(kept.clone()).is_err());
            kept.resize(whole.len(), 0);
            kept[..16_384].copy_from_slice(&whole[..16_384]);
            assert!(kept == whole, "a write that the head came before");
        }
    }
}
