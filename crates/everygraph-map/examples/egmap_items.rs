// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the Rust reader reads of a map item by item, as a viewer does, for
//! `tools/check_fuzz_readers.py`: `egmap_items DIRECTORY EXPECTED`. `EXPECTED` has a line of
//! JSON for each map of the directory, with its name as `map` and as `tiles` the places
//! that it is asked for, each `[[z, x, y], …]`.
//!
//! For each it prints `{"map": NAME, "error": …}` when the open refuses the map, or else as
//! `tiles` the payload at each place and as `arrays` the bytes of each array, all in
//! hexadecimal digits. `null` is an item that it refuses, and an empty text a tile that it
//! says is not there. A map with a search has as `search` each name with its node.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::print_stdout,
    clippy::cast_possible_truncation
)]

use std::fmt::Write;

use everygraph_core::MemorySource;
use everygraph_map::egmap::{EgmapError, MapReader, Section};
use serde_json::{Value, json};

fn hex(bytes: Result<Vec<u8>, EgmapError>) -> Option<String> {
    let mut out = String::new();
    for byte in bytes.ok()? {
        write!(out, "{byte:02x}").ok()?;
    }
    Some(out)
}

fn items(bytes: Vec<u8>, places: &[Value]) -> Result<Value, EgmapError> {
    let map = MapReader::open(MemorySource::new(bytes))?;
    let tile = |place: &Value| {
        let [z, x, y] = [0, 1, 2].map(|i| place[0][i].as_u64().expect("a number"));
        let tile = map.tile(z as u8, x as u32, y as u32);
        hex(tile.and_then(|t| t.map_or(Ok(Vec::new()), |t| t.encode())))
    };
    let array = |s: &Section| {
        let chunks = (0..s.chunks()).map(|i| map.chunk(s, i));
        let bytes = chunks
            .collect::<Result<Vec<_>, _>>()
            .map(|all| all.concat());
        (s.name.clone(), json!(hex(bytes)))
    };
    let mut out = json!({
        "count": map.tile_count(),
        "tiles": places.iter().map(tile).collect::<Vec<_>>(),
        "arrays": map.sections().iter().map(array).collect::<serde_json::Map<_, _>>(),
    });
    if let Some(mut search) = map.search() {
        let names = search.names(0..map.info().nodes).ok();
        let names = names.map(|all| {
            all.into_iter()
                .map(|n| (n.text, n.node))
                .collect::<Vec<_>>()
        });
        out["search"] = json!(names);
    }
    Ok(out)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [directory, expected] = args.as_slice() else {
        panic!("usage: egmap_items DIRECTORY EXPECTED");
    };
    let expected = std::fs::read_to_string(expected).expect("the file can be read");
    for line in expected.lines() {
        let line: Value = serde_json::from_str(line).expect("a line of JSON");
        let name = line["map"].as_str().expect("a name");
        let bytes = std::fs::read(std::path::Path::new(directory).join(name));
        let places = line["tiles"].as_array().map_or(&[][..], Vec::as_slice);
        let mut out = items(bytes.expect("the map can be read"), places)
            .unwrap_or_else(|e| json!({"error": e.to_string()}));
        out["map"] = json!(name);
        println!("{out}");
    }
}
