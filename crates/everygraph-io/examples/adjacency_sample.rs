// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Rust side of `tools/check_adjacency_python.py`, which compares the writer of an adjacency
//! and of its statistics with a writer in plain Python, and reads what it wrote with
//! `tools/eg_container.py`.
//!
//! `adjacency_sample GRAPHS OUT` reads graphs from the file `GRAPHS`: for each, the number of its
//! nodes, then the length and the entries of each list, all as little-endian 32-bit integers. It
//! writes to `OUT`, for each graph, three byte strings, each after its length in 8 bytes: the
//! index, the data and the `.stats` section.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "a sample program sizes its buffers directly"
)]

use std::error::Error;
use std::fs;

use everygraph_core::Memory;
use everygraph_format::adjacency::lines::{
    AdjacencyStats, DegreeProfile, InListsCounter, ListCounts, encode,
};

/// What the records say that they were counted from: the sections of no file.
const BOUND: [u8; 32] = [7; 32];

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [graphs, out] = &args[..] else {
        return Err("adjacency_sample GRAPHS OUT".into());
    };
    let words = fs::read(graphs)?;
    let mut words = words
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&w| u32::from_le_bytes(w));
    let mut written = Vec::new();
    while let Some(nodes) = words.next() {
        let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
        for _ in 0..nodes {
            let degree = words.next().ok_or("a list without its length")?;
            targets.extend(words.by_ref().take(usize::try_from(degree)?));
            offsets.push(targets.len() as u64);
        }
        for bytes in sections(&offsets, &targets)? {
            written.extend((bytes.len() as u64).to_le_bytes());
            written.extend(bytes);
        }
    }
    fs::write(out, written)?;
    Ok(())
}

/// The index, the data and the statistics of a graph; a target above its nodes has no in-list.
fn sections(offsets: &[u64], targets: &[u32]) -> Result<[Vec<u8>; 3], Box<dyn Error>> {
    let encoded = encode(offsets, targets)?;
    let nodes = encoded.index.nodes();
    let mut lists = ListCounts::default();
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), nodes)?;
    for (v, ends) in (0..nodes).zip(offsets.windows(2)) {
        let list = &targets[usize::try_from(ends[0])?..usize::try_from(ends[1])?];
        lists.add_list(v, list.iter().copied());
        for &t in list.iter().filter(|&&t| t < nodes) {
            in_lists.add(v, t);
        }
    }
    let stats = AdjacencyStats::new(DegreeProfile::of(&encoded.index), lists, in_lists.finish());
    let index = encoded.index.as_bytes().to_vec();
    Ok([index, encoded.data, stats.to_bytes(&BOUND)])
}
