// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The check of a stored community hierarchy and map tree on untrusted bytes: what
//! `everygraph verify --deep` runs after the format's own checks. Nothing may panic.
//!
//! The first byte picks the mode:
//! - 0: a whole file, opened and checked;
//! - 1: a decision seed: the first half of the input is a small graph, with or without
//!   directions, repeated pairs and a weight column, whose Leiden hierarchies and map trees are
//!   stored in its graph file; the second half damages that file. The undamaged file must check
//!   intact.

use std::collections::BTreeMap;

use everygraph_community::hierarchy::{self, PairWeight};
use everygraph_community::map::{self, MapOptions};
use everygraph_community::{EdgeWeights, Options, leiden_weighted};
use everygraph_core::{Memory, MemorySource};
use everygraph_format::adjacency::{ListWriter, encode_events};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_format::verify::{Depth, Report, verify};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_kernels::edge_map::{Raw, Settings};

type File = Writer<MemorySource<Vec<u8>>>;

pub const TARGET: Target = Target {
    name: "hierarchy",
    run,
    // Work: problems reported. Heap: the file, or a graph of at most 32 nodes (mode 1)
    // with its hierarchies and map trees.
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

/// The arcs of a graph, an undirected pair in both directions: the edges of each and the sum of
/// their weights.
type Arcs = BTreeMap<(u32, u32), (u64, f64)>;

/// Writes the adjacency `scope` of `arcs`, with their numbers of edges when some repeat, and
/// with their weights as the column `w` when `column`.
fn add_lists(w: &mut File, scope: &str, n: u32, arcs: &Arcs, column: bool) {
    let (mut writer, mut data) = (
        ListWriter::new(&Memory::unlimited(), 0).unwrap(),
        Vec::new(),
    );
    for u in 0..n {
        let list: Vec<u32> = arcs.range((u, 0)..=(u, n)).map(|(arc, _)| arc.1).collect();
        writer.push(list, &mut data).unwrap();
    }
    let (entries, edges) = (arcs.len() as u64, arcs.values().map(|x| x.0).sum());
    let index = writer.finish(edges > entries, &mut data).unwrap();
    let mut parts = vec![
        ("index", Kind::ADJACENCY_INDEX, index.as_bytes().to_vec()),
        ("data", Kind::ADJACENCY_DATA, data),
    ];
    if edges > entries {
        let events = encode_events(entries, edges, arcs.values().map(|x| x.0)).unwrap();
        parts.push(("events", Kind::ADJACENCY_EVENTS, events));
    }
    for (name, kind, bytes) in parts {
        w.add_section(&format!("{scope}.{name}"), kind, &bytes, None)
            .unwrap();
    }
    if column {
        let weights: Vec<f64> = arcs.values().map(|x| x.1).collect();
        let spec = ColumnSpec::new("w", ColumnType::Float64, entries);
        write_column(w, &format!("{scope}.pair"), &spec, &weights[..], None).unwrap();
    }
}

/// A graph of up to 32 nodes from `bytes`, two bytes per pair, and the file holding it with the
/// hierarchy and the map tree of its communities, with and without its directions. What the
/// number of nodes leaves of the first byte chooses directions, repeated pairs and a weight
/// column.
fn build(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&first, pairs) = bytes.split_first()?;
    let (n, how) = (2 + u32::from(first % 31), first / 31);
    let [directed, repeated, column] = [1, 2, 4].map(|bit| how & bit != 0);
    let mut arcs = Arcs::new();
    for p in pairs.as_chunks::<2>().0 {
        let (u, v) = (u32::from(p[0]) % n, u32::from(p[1]) % n);
        let weight = f64::from(p[0] ^ p[1]) / 10.0;
        let both = [(u, v), (v, u)];
        for &arc in &both[..1 + usize::from(!directed && u != v)] {
            let (edges, sum) = arcs.entry(arc).or_default();
            if repeated || *edges == 0 {
                *edges += 1;
                *sum += weight;
            }
        }
    }
    let mut w = Writer::create(MemorySource::new(Vec::new())).ok()?;
    add_lists(&mut w, "adjacency.out", n, &arcs, column);
    if directed {
        let reversed = arcs.iter().map(|(&(u, v), &x)| ((v, u), x)).collect();
        add_lists(&mut w, "adjacency.in", n, &reversed, column);
    }
    let record = Provenance {
        parameters: [
            ("directed", if directed { "true" } else { "false" }),
            ("self_loops", "keep"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into(),
        ..Provenance::default()
    };
    let memory = Memory::unlimited();
    identity::seal(&mut w, "provenance/ingest", record, directed, &memory).ok()?;

    // The projection: what the arc of each entry and the one back weigh.
    let mut entries: BTreeMap<_, [f64; 2]> = BTreeMap::new();
    for (&(u, v), &(edges, sum)) in &arcs {
        let weight = if column { sum } else { edges as f64 };
        entries.entry((u, v)).or_default()[0] = weight;
        if directed {
            entries.entry((v, u)).or_default()[1] = weight;
        }
    }
    let targets: Vec<u32> = entries.keys().map(|pair| pair.1).collect();
    let offsets: Vec<u64> = (0..=n)
        .map(|u| entries.range(..(u, 0)).count() as u64)
        .collect();
    let csr = Raw::new(&offsets, &targets).ok()?;
    let (out, inn): (Vec<f64>, Vec<f64>) = entries.values().map(|&[out, inn]| (out, inn)).unzip();
    let together: Vec<f64> = (entries.iter())
        .map(|(&(u, v), [out, inn])| if u == v { *out } else { out + inn })
        .collect();
    let weight = match (column, directed || repeated) {
        (true, _) => Some(PairWeight::Column("w")),
        (false, true) => Some(PairWeight::Edges),
        (false, false) => None,
    };
    let mut about = Provenance::default();
    if let Some(weight) = weight {
        w.commit().expect("commit");
        let file = Container::open(w.sink()).expect("a graph file");
        let input = weight.input(&file).expect("the column is there");
        about.inputs.extend(input);
    }
    let directions = &[false, true][..1 + usize::from(directed)];
    for &use_direction in directions {
        let weights = match (weight, use_direction) {
            (None, _) => EdgeWeights::Unit,
            (_, false) => EdgeWeights::Pairs(&together),
            (_, true) => EdgeWeights::Directed {
                out: &out,
                inn: &inn,
            },
        };
        store(&mut w, (&csr, weights), weight, use_direction, &about);
    }
    w.commit().expect("commit");
    Some(w.into_sink().into_inner())
}

/// Stores the communities of `graph` and their map tree in `w`.
fn store(
    w: &mut File,
    graph: (&Raw<'_>, EdgeWeights<'_>),
    weight: Option<PairWeight<'_>>,
    use_direction: bool,
    about: &Provenance,
) {
    let (memory, settings) = (Memory::unlimited(), Settings::default());
    let leiden = Options {
        use_direction,
        ..Options::default()
    };
    let of = w.graph_identity().unwrap();
    let c = leiden_weighted(graph.0, graph.1, &memory, settings, &leiden).expect("a graph");
    let key = match weight {
        Some(weight) => hierarchy::weighted_key(of, &leiden, weight),
        None => hierarchy::key(of, &leiden),
    };
    let key = key.expect("a key");
    hierarchy::store_weighted(w, &key, about, graph, &memory, settings, &c)
        .expect("the hierarchy is stored");
    let o = MapOptions {
        leiden,
        fan_out: 4..=4,
        leaf: 4,
        ..MapOptions::default()
    };
    let partition = c.membership.as_slice().expect("one segment");
    let tree = map::build_weighted(graph, &memory, settings, partition, &o).expect("a map");
    let key = match weight {
        Some(weight) => map::weighted_key(of, &o, weight),
        None => map::key(of, &o),
    };
    let key = key.expect("a key");
    map::store_weighted(w, &key, about, graph, &memory, settings, &tree)
        .expect("the map is stored");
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
