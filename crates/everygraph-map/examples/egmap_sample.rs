// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Rust side of `tools/check_egmap_readers.py`, which compares it with the
//! independent Python reader (`tools/egmap.py`) and the official PMTiles readers:
//!
//! - `fixtures DIR` writes the maps of `tests/support/fixtures.rs` into `DIR`: those that
//!   every reader opens as `NAME.egmap`, those that every reader refuses as
//!   `refused-NAME.egmap`, and `refused.json`: by `NAME`, the words that every reader's
//!   error holds;
//! - `dump PATH` prints what the map at `PATH` holds, as the Rust reader reads all of it,
//!   or `{"error": "…"}`.
//!
//! The dump is JSON on standard output: the section table's figures, the zooms, what the
//! metadata says as the reader understood it, the names it does not know, the arrays
//! (floats as their bits, integers past 64 bits as text) and every tile (its records as
//! lists of numbers in the order of the spec's columns, f32 as bits).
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
use everygraph_map::egmap::{EgmapError, Element, MapReader, RegionKind, Tile};
use serde_json::{Value, json};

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
                g.z_top.unwrap_or(u8::MAX)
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
                v.z_on.unwrap_or(u8::MAX)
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
    reader.for_each_tile(|t| {
        tiles.push(tile_json(&t));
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
        "zooms": [reader.zooms().0, reader.zooms().1],
        "tile_count": reader.tile_count(),
        "metadata": metadata.to_json(),
        "unknown": unknown,
        "main": metadata.main_measure().map(|m| &m.name),
        "partners": reader.partners().is_some(),
        "names": names,
        "sections": sections,
        "arrays": arrays,
        "tiles": tiles,
        "popping": report.census.popping,
        "rows": [report.whole_rows, report.part_rows],
    }))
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
            for (name, file) in support::fixtures::fixtures() {
                write(name, file);
            }
            let mut words = serde_json::Map::new();
            for (name, what, file) in support::fixtures::refused() {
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
