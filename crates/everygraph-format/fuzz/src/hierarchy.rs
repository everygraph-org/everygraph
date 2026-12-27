// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The check of a stored community hierarchy and map tree on untrusted bytes: what
//! `everygraph verify --deep` runs after the format's own checks. Nothing may panic.
//!
//! The first byte picks the mode:
//! - 0: a whole file, opened and checked;
//! - 1: a decision seed: the first half of the input is a small graph, whose Leiden
//!   hierarchy and map tree are stored in its graph file; the second half damages that
//!   file. The undamaged file must check intact.

use everygraph_community::hierarchy::{self, store};
use everygraph_community::map::{self, MapOptions};
use everygraph_community::{Options, leiden};
use everygraph_core::{Memory, MemorySource};
use everygraph_format::adjacency::lines::encode;
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_format::verify::{Depth, Report, verify};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_kernels::edge_map::{Raw, Settings};

pub const TARGET: Target = Target {
    name: "hierarchy",
    run,
    // Work: problems reported. Heap: the file, or a graph of at most 32 nodes (mode 1)
    // with its hierarchy and map tree.
    work: Linear {
        per_byte: 8,
        fixed: 1024,
    },
    heap: Linear {
        per_byte: 256,
        fixed: 4 << 20,
    },
    file: None,
};

fn checked(bytes: &[u8], seen: &mut Outcome) -> Option<Report> {
    let report = check(bytes);
    seen.see(&report);
    if let Some(r) = &report {
        seen.work(r.problems.len());
    }
    report
}

fn check(bytes: &[u8]) -> Option<Report> {
    let source = MemorySource::new(bytes);
    let memory = Memory::unlimited();
    let mut report = verify(&source, Depth::Deep, &memory).expect("memory does not fail");
    let file = Container::open(&source).ok()?;
    hierarchy::check(&file, &memory, &mut report).expect("memory does not fail");
    Some(report)
}

/// A graph of up to 32 nodes from `bytes`, two bytes per pair, and the file holding it
/// with the hierarchy of its communities.
fn build(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&n, pairs) = bytes.split_first()?;
    let n = 2 + u32::from(n % 31);
    let mut lists = vec![Vec::new(); n as usize];
    for p in pairs.as_chunks::<2>().0 {
        let (u, v) = (u32::from(p[0]) % n, u32::from(p[1]) % n);
        lists[u as usize].push(v);
        if u != v {
            lists[v as usize].push(u);
        }
    }
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for mut l in lists {
        l.sort_unstable();
        l.dedup();
        targets.extend(l);
        offsets.push(targets.len() as u64);
    }
    let encoded = encode(&offsets, &targets).ok()?;
    let mut w = Writer::create(MemorySource::new(Vec::new())).ok()?;
    let record = Provenance {
        parameters: [("directed", "false"), ("self_loops", "keep")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into_iter()
            .collect(),
        ..Provenance::default()
    };
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        encoded.index.as_bytes(),
        None,
    )
    .ok()?;
    w.add_section(
        "adjacency.out.data",
        Kind::ADJACENCY_DATA,
        &encoded.data,
        None,
    )
    .ok()?;
    identity::seal(
        &mut w,
        "provenance/ingest",
        record,
        false,
        &Memory::unlimited(),
    )
    .ok()?;
    let csr = Raw::new(&offsets, &targets).ok()?;
    let memory = Memory::unlimited();
    let options = Options::default();
    let c = leiden(&csr, &memory, Settings::default(), &options).expect("a graph");
    let key = hierarchy::key(w.graph_identity().unwrap(), &options).expect("a key");
    store(
        &mut w,
        &key,
        &Provenance::default(),
        &csr,
        &memory,
        Settings::default(),
        &c,
    )
    .expect("the hierarchy is stored");
    let o = MapOptions {
        fan_out: 4..=4,
        leaf: 4,
        ..MapOptions::default()
    };
    let tree = map::build(
        &csr,
        &memory,
        Settings::default(),
        c.membership.as_slice().expect("one segment"),
        &o,
    )
    .expect("a map");
    let key = map::key(w.graph_identity().unwrap(), &o).expect("a key");
    map::store(
        &mut w,
        &key,
        &Provenance::default(),
        &csr,
        &memory,
        Settings::default(),
        &tree,
    )
    .expect("the map is stored");
    w.commit().expect("commit");
    Some(w.into_sink().into_inner())
}

fn built_then_damaged(bytes: &[u8], seen: &mut Outcome) {
    let (graph, damage) = bytes.split_at(bytes.len() / 2);
    let Some(mut file) = build(graph) else {
        return;
    };
    let clean = checked(&file, seen).expect("the file opens");
    assert!(clean.is_intact(), "{:?}", clean.problems);
    for hit in damage.as_chunks::<3>().0 {
        let at = usize::from(u16::from_le_bytes([hit[0], hit[1]])) * 7 % file.len();
        file[at] ^= hit[2];
    }
    checked(&file, seen);
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    if mode % 2 == 0 {
        checked(rest, seen);
    } else {
        built_then_damaged(rest, seen);
    }
}
