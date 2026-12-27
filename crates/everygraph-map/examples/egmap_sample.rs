// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Rust side of `tools/check_egmap_readers.py`, which compares it with the
//! independent Python reader (`tools/egmap.py`) and the official PMTiles readers:
//!
//! - `fixtures DIR` writes the maps of `tests/support/fixtures.rs` into `DIR`: those that
//!   every reader opens as `NAME.egmap`, those that every reader refuses as
//!   `refused-NAME.egmap`, and `refused.json`: by `NAME`, the words that every reader's
//!   error holds. And `places.json`: for some of the first, what each label takes at each quarter
//!   of a zoom (§ 3.4), as the builder counts it: `[quarter, "region" or "node", id, [left, top,
//!   right, bottom]]`, in pixels from the centre of the disc. A viewer draws its labels there;
//! - `dump PATH` prints what the map at `PATH` holds, as the Rust reader reads all of it,
//!   or `{"error": "…"}`.
//!
//! The dump is JSON on standard output: the section table's figures, the zooms, what the
//! metadata says as the reader understood it, the names it does not know, the arrays
//! (floats as their bits, integers past 64 bits as text), every tile (its records as lists
//! of numbers in the order of the spec's columns, f32 as bits), and as `absent`, of the tiles
//! that the file does not have, those in a tile that it has, one zoom deeper, as they are
//! drawn (§ 3.5): the covering region, the ids of the regions and of the nodes, and the
//! lines, each with the id of its region.
//!
//! ```sh
//! cargo run -p everygraph-map --example egmap_sample -- fixtures maps
//! cargo run -p everygraph-map --example egmap_sample -- dump maps/full.egmap
//! ```

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use everygraph_core::{Memory, MemorySource, le};
use everygraph_map::egmap::{EgmapError, Element, LayoutKind, MapReader, RegionKind, Tile};
use serde_json::{Value, json};
use support::fixtures;
use support::labels::{Rect, boxed, name, pixels, short};
use support::tree::drawn_from;

fn tile_json(t: &Tile) -> Value {
    let regions: Vec<Value> = t
        .regions
        .iter()
        .map(|g| {
            json!([
                g.id,
                g.x.to_bits(),
                g.y.to_bits(),
                g.r.to_bits(),
                g.nodes,
                g.kind.code(),
                g.colour,
                g.depth,
                g.zmin,
                g.z_nodes.unwrap_or(u8::MAX),
                g.z_top.unwrap_or(u8::MAX),
                g.z_off.unwrap_or(u8::MAX)
            ])
        })
        .collect();
    let nodes: Vec<Value> = t
        .nodes
        .iter()
        .map(|v| {
            json!([
                v.id,
                v.region,
                v.x.to_bits(),
                v.y.to_bits(),
                v.r.to_bits(),
                v.name,
                v.degree,
                v.colour,
                v.zmin,
                v.z_on.unwrap_or(u8::MAX),
                v.z_below.unwrap_or(u8::MAX)
            ])
        })
        .collect();
    let lines: Vec<Value> = t
        .lines
        .iter()
        .map(|a| json!([a.region, a.text, a.z_on]))
        .collect();
    json!({
        "z": t.z, "x": t.x, "y": t.y, "cover": t.cover,
        "regions": regions, "nodes": nodes, "lines": lines, "strings": t.strings,
    })
}

fn absent_json(t: &Tile) -> Value {
    let id = |row: u32| t.regions[row as usize].id;
    let lines = t.lines.iter();
    let lines = lines.map(|l| json!([id(l.region), t.strings[l.text as usize], l.z_on]));
    json!({
        "z": t.z, "x": t.x, "y": t.y, "cover": t.cover,
        "regions": t.regions.iter().map(|g| g.id).collect::<Vec<_>>(),
        "nodes": t.nodes.iter().map(|v| v.id).collect::<Vec<_>>(),
        "lines": lines.collect::<Vec<_>>(),
    })
}

/// A value of an array: floats as their bits, integers past 64 bits as decimal text, or
/// for 32 bytes as hexadecimal digits from the most significant.
fn value(element: Element, c: &[u8]) -> Value {
    match element {
        Element::U8 => json!(c[0]),
        Element::U16 => json!(le::u16_at(c, 0)),
        Element::U32 | Element::F32 => json!(le::u32_at(c, 0)),
        Element::U64 | Element::F64 => json!(le::u64_at(c, 0)),
        Element::I32 => json!(le::u32_at(c, 0).cast_signed()),
        Element::I64 => json!(le::u64_at(c, 0).cast_signed()),
        Element::I128 => json!(i128::from_le_bytes(le::array(c, 0)).to_string()),
        Element::I256 | Element::Table => {
            json!(
                c.iter()
                    .rev()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )
        }
    }
}

fn dump(bytes: Vec<u8>) -> Result<Value, EgmapError> {
    let reader = MapReader::open(MemorySource::new(bytes))?;
    let report = reader.verify(&Memory::unlimited())?;
    let mut tiles = Vec::new();
    let mut absent = Vec::new();
    let nested = reader.metadata().source.layout == LayoutKind::NestedDiscs;
    reader.for_each_tile(|t| {
        tiles.push(tile_json(&t));
        let (z, x, y) = (t.z + 1, 2 * t.x, 2 * t.y);
        if t.z < reader.max_zoom() {
            for at in [(z, x, y), (z, x, y + 1), (z, x + 1, y), (z, x + 1, y + 1)] {
                if reader.tile(at.0, at.1, at.2)?.is_none() {
                    absent.push(absent_json(&drawn_from(&t, at, nested)));
                }
            }
        }
        Ok(())
    })?;
    let mut arrays = serde_json::Map::new();
    let mut sections = Vec::new();
    for s in reader.sections() {
        let mut values = Vec::new();
        for i in 0..s.chunks() {
            let bytes = reader.chunk(s, i)?;
            values.extend(
                bytes
                    .chunks_exact(s.element.width())
                    .map(|c| value(s.element, c)),
            );
        }
        sections.push(
            json!({"name": s.name, "element": s.element as u8, "chunk": s.chunk, "count": s.count}),
        );
        arrays.insert(s.name.clone(), Value::Array(values));
    }
    let info = reader.info();
    let metadata = reader.metadata();
    let kinds = arrays["regions.kind"].as_array().into_iter().flatten();
    let later: BTreeSet<u8> = kinds
        .filter_map(Value::as_u64)
        .map(|k| RegionKind::from(k as u8))
        .filter(|k| matches!(k, RegionKind::Later(_)))
        .map(RegionKind::code)
        .collect();
    let mut unknown: Vec<String> = reader.unknown().collect();
    unknown.extend(later.iter().map(|k| format!("region kind {k}")));
    let names = (0..info.regions)
        .map(|i| reader.region_name(i as u32))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "info": {"nodes": info.nodes, "regions": info.regions, "edges": info.edges, "summary": info.summary},
        "zooms": [0, reader.max_zoom()],
        "tile_count": reader.tile_count(),
        "metadata": metadata.to_json(),
        "unknown": unknown,
        "main": metadata.main_measure().map(|m| &m.name),
        "partners": reader.partners().is_some(),
        "names": names,
        "sections": sections,
        "arrays": arrays,
        "tiles": tiles,
        "absent": absent,
        "rows": [report.whole_rows, report.part_rows],
    }))
}

/// The rows of `places.json` for a map.
fn places(tiles: &[Tile]) -> Value {
    let mut rows = BTreeSet::new();
    let deepest = tiles.iter().map(|t| t.z).max().unwrap_or(0);
    for (q, t) in (0..=4 * (deepest + 4)).flat_map(|q| tiles.iter().map(move |t| (q, t))) {
        let px = |d: f64| pixels(d, q);
        let mut put = |what: &str, id: u32, x: f32, y: f32, at: Rect| {
            let (x, y) = (px(x.into()), px(y.into()));
            let at = [at[0] - x, at[1] - x, at[2] - y, at[3] - y].map(|v| (v * 1e3).round() as i64);
            rows.insert((q, what.to_owned(), id, at));
        };
        for (i, g) in t.regions.iter().enumerate() {
            let on = t
                .lines
                .iter()
                .filter(|l| l.region as usize == i && l.z_on <= q);
            let on: Vec<&str> = on.map(|l| &t.strings[l.text as usize][..]).collect();
            // A tile has the lines up to half a zoom past its own.
            let near = (q + 2) / 4 == t.z || t.z == deepest;
            if near && !on.is_empty() && g.z_off.is_none_or(|off| q < off) {
                let top = g.z_top.is_some_and(|top| top <= q);
                let at = boxed((g.x, g.y, g.r), &px, &on, g.nodes, top);
                put("region", g.id, g.x, g.y, at.expect("a label in its disc"));
            }
        }
        for v in t.nodes.iter().filter(|v| v.z_on.is_some_and(|on| on <= q)) {
            let text = short(&t.strings[v.name as usize]);
            let on_box = v.z_below.is_none_or(|below| q < below);
            let at = name((v.x, v.y, v.r), &px, &text, on_box);
            put("node", v.id, v.x, v.y, at);
        }
    }
    let rows = rows
        .into_iter()
        .map(|(q, what, id, [left, right, top, bottom])| {
            let at = [left, top, right, bottom].map(|v| v as f64 / 1e3);
            json!([q, what, id, at])
        });
    rows.collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, dir] if cmd == "fixtures" => {
            let dir = std::path::Path::new(dir);
            let write = |name: &str, file: Vec<u8>| {
                std::fs::write(dir.join(format!("{name}.egmap")), file)
                    .expect("the directory can be written");
            };
            for (name, file) in fixtures::fixtures() {
                write(name, file);
            }
            let labels = json!({
                "beside": places(&fixtures::beside().tiles),
                "full": places(&fixtures::full().tiles),
                "meeting": places(&fixtures::meeting().tiles),
                "middle": places(&fixtures::middle().tiles),
            });
            std::fs::write(dir.join("places.json"), labels.to_string())
                .expect("the directory can be written");
            let mut words = serde_json::Map::new();
            for (name, what, file) in fixtures::refused() {
                write(&format!("refused-{name}"), file);
                words.insert(name, what.into());
            }
            std::fs::write(dir.join("refused.json"), Value::Object(words).to_string())
                .expect("the directory can be written");
        }
        [cmd, path] if cmd == "dump" => {
            let bytes = std::fs::read(path).expect("the file can be read");
            let out = dump(bytes).unwrap_or_else(|e| json!({"error": e.to_string()}));
            println!("{out}");
        }
        _ => {
            eprintln!("usage: egmap_sample fixtures DIR | dump PATH");
            std::process::exit(2);
        }
    }
}
