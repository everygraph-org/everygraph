// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The queries on nodes on compressed lists and on plain arrays (`bench/specs/queries.toml`,
//! ADR 0004): neighbours, common neighbours of a hub and of small nodes, and three hops with a
//! limit, on an export of the harness (`offsets.u64`, `targets.u32`). The columns of the pairs
//! are left out: they are read in the same way beside either form.
//!
//! ```text
//! query_bench --graph DIR --query neighbors|common|khop
//!     [--threads T] [--rounds R] [--nodes N] [--limit L]
//! ```
//!
//! The forms are `compressed` and `raw`, both in the heap. `common` has each a second time as
//! `compressed-merge` and `raw-merge`: both lists are read whole and merged, with no search. Every
//! round asks the same `N` questions of each form in turn, in an order that turns by one place a
//! round, so that the load of the machine falls on all alike. A merge, which reads the whole hub,
//! is asked the first hundredth of them, and so are all in a round before the first, which is not
//! timed. All forms must give the same answers.
//!
//! The nodes are drawn from those with a neighbour, by a fixed generator. For `common` they have
//! at most 64 neighbours, and each is asked with the node of the longest list, the hub.
//!
//! One JSON line: the counts of the graph, the hub's neighbours and the bytes of its list, and
//! of each form the nanoseconds a question took in each round, on all threads together.

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stdout,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation
)]

use std::collections::HashMap;
use std::io::Read;
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::Instant;

use everygraph_core::{Memory, MemorySource};
use everygraph_format::adjacency::{Adjacency, encode};
use everygraph_kernels::edge_map::{Compressed, Raw, Source};
use everygraph_kernels::operation::{Asked, PairValues};
use everygraph_query::{Direction, QueryGraph, Reader};

/// A little-endian array file of `W`-byte words.
fn read_words<const W: usize, T>(path: &Path, from: fn([u8; W]) -> T) -> Vec<T> {
    let mut words = Vec::new();
    let mut file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut bytes = vec![0; W << 20];
    loop {
        let mut had = 0;
        while had < bytes.len() {
            match file
                .read(&mut bytes[had..])
                .expect("a file that can be read")
            {
                0 => break,
                more => had += more,
            }
        }
        let read = bytes[..had].chunks_exact(W);
        words.extend(read.map(|c| from(c.try_into().expect("W bytes"))));
        if had < bytes.len() {
            return words;
        }
    }
}

/// What is asked: of one node, or of one with the hub.
#[derive(Clone, Copy)]
enum Ask {
    Neighbors,
    Khop,
    Common(u32),
    Merge(u32),
}

/// The answer to `ask` of `v`, as a number that depends on each of its rows. A merge reads
/// `lists` itself, with a reader for either list.
fn answer<S: Source>(
    r: &mut Reader<'_, '_, S>,
    (lists, [one, other]): (&S, &mut [S::Reader; 2]),
    ask: Ask,
    v: u32,
    limit: u64,
) -> u64 {
    let mix = |sum: u64, u: u32| sum.wrapping_mul(0x0000_0100_0000_01B3) ^ u64::from(u);
    let never = || false;
    match ask {
        Ask::Neighbors => {
            let rows = r.neighbors(Asked::One(v), Direction::Out, limit, &never);
            let rows = rows.expect("rows");
            rows.target.iter().copied().fold(0, mix)
        }
        Ask::Khop => {
            let hops = r.khop(v, 3, Direction::Out, limit, &never).expect("rows");
            hops.node.iter().copied().fold(0, mix)
        }
        Ask::Common(hub) => {
            let rows = r.common_neighbors(hub, v, limit).expect("rows");
            rows.neighbor.iter().copied().fold(0, mix)
        }
        Ask::Merge(hub) => {
            let (_, long) = lists.list(one, hub).expect("a list");
            let (_, short) = lists.list(other, v).expect("a list");
            let mut long = long.iter().copied().peekable();
            let mut sum = 0;
            for &u in short {
                while long.next_if(|&w| w < u).is_some() {}
                if long.peek() == Some(&u) && u != v && u != hub {
                    sum = mix(sum, u);
                }
            }
            sum
        }
    }
}

/// The nanoseconds a question took and the sum of the answers: `nodes` asked of `g` on
/// `threads` threads, a reader each.
fn time<S: Source>(
    (g, lists): (&QueryGraph<'_, S>, &S),
    ask: Ask,
    nodes: &[u32],
    threads: usize,
    limit: u64,
) -> (f64, u64) {
    let start = Instant::now();
    let sum = std::thread::scope(|scope| {
        let parts: Vec<_> = nodes
            .chunks(nodes.len().div_ceil(threads))
            .map(|part| {
                scope.spawn(move || {
                    let mut r = g.reader(&Memory::unlimited()).expect("a reader");
                    let list = || lists.reader(&Memory::unlimited(), 0, 1).expect("a reader");
                    let mut two = [list(), list()];
                    let answers = part
                        .iter()
                        .map(|&v| answer(&mut r, (lists, &mut two), ask, v, limit));
                    answers.fold(0, u64::wrapping_add)
                })
            })
            .collect();
        let sums = parts.into_iter().map(|p| p.join().expect("a thread"));
        sums.fold(0, u64::wrapping_add)
    });
    let seconds = start.elapsed().as_secs_f64();
    (seconds * 1e9 / nodes.len() as f64, sum)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut given = HashMap::new();
    while let (Some(k), Some(v)) = (args.next(), args.next()) {
        given.insert(k.trim_start_matches("--").to_owned(), v);
    }
    let count = |k: &str, default: usize| {
        let parse = |v: &String| v.parse().unwrap_or_else(|_| panic!("--{k} {v}"));
        given.get(k).map_or(default, parse)
    };
    let query = given["query"].as_str();
    let threads = NonZeroUsize::new(count("threads", 1)).expect("threads");
    let rounds = count("rounds", 5);
    let asked = count("nodes", if query == "khop" { 2_000 } else { 200_000 });
    let limit = count("limit", 100_000) as u64;

    let dir = Path::new(&given["graph"]);
    let offsets: Vec<u64> = read_words(&dir.join("offsets.u64"), u64::from_le_bytes);
    let targets: Vec<u32> = read_words(&dir.join("targets.u32"), u32::from_le_bytes);
    let encoded = encode(&offsets, &targets).expect("a CSR directory");
    let data = MemorySource::new(encoded.data);
    let lists = Adjacency::of(&encoded.index, (&data).into()).expect("lists");
    let compressed = Compressed::new(lists);
    let raw = Raw::new(&offsets, &targets).expect("a CSR directory");
    // The lists stand for those of an undirected graph: the exports have one side.
    let whole = "one adjacency";
    let of = PairValues::default();
    let on_compressed = QueryGraph::new((&compressed, of), None, false).expect(whole);
    let on_raw = QueryGraph::new((&raw, of), None, false).expect(whole);

    let n = raw.nodes();
    let hub = (0..n).max_by_key(|&v| raw.degree(v)).expect("a node");
    let fits = |v: u32| match query {
        "common" => v != hub && (1..=64).contains(&raw.degree(v)),
        _ => raw.degree(v) > 0,
    };
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let draws = std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(n)) as u32
    });
    let nodes: Vec<u32> = draws.filter(|&v| fits(v)).take(asked).collect();

    let forms: Vec<(&str, Ask, bool)> = match query {
        "neighbors" => vec![
            ("compressed", Ask::Neighbors, false),
            ("raw", Ask::Neighbors, true),
        ],
        "khop" => vec![("compressed", Ask::Khop, false), ("raw", Ask::Khop, true)],
        "common" => vec![
            ("compressed", Ask::Common(hub), false),
            ("raw", Ask::Common(hub), true),
            ("compressed-merge", Ask::Merge(hub), false),
            ("raw-merge", Ask::Merge(hub), true),
        ],
        other => panic!("unknown query {other}"),
    };
    let mut times = vec![Vec::new(); forms.len()];
    let few = asked.div_ceil(100);
    let mut same = HashMap::new();
    for round in 0..=rounds {
        for i in 0..forms.len() {
            let i = (i + round) % forms.len();
            let (name, ask, plain) = forms[i];
            let merges = matches!(ask, Ask::Merge(_));
            let nodes = &nodes[..if round == 0 || merges { few } else { asked }];
            let (ns, sum) = if plain {
                time((&on_raw, &raw), ask, nodes, threads.get(), limit)
            } else {
                time(
                    (&on_compressed, &compressed),
                    ask,
                    nodes,
                    threads.get(),
                    limit,
                )
            };
            let first = *same.entry(nodes.len()).or_insert(sum);
            assert_eq!(first, sum, "{name} gives other answers");
            if round > 0 {
                times[i].push(ns);
            }
        }
    }
    let ranges = encoded.index.data_ranges(hub..hub + 1);
    let hub_bytes: u64 = ranges.iter().map(|r| r.end - r.start).sum();
    let forms: Vec<String> = (forms.iter().zip(&times))
        .map(|((name, ..), ns)| format!("\"{name}\": {ns:.1?}"))
        .collect();
    println!(
        "{{\"query\": \"{query}\", \"threads\": {threads}, \"nodes\": {n}, \"entries\": {}, \
         \"hub_neighbors\": {}, \"hub_bytes\": {hub_bytes}, \"asked\": {asked}, \
         \"ns\": {{{}}}}}",
        raw.entries(),
        raw.degree(hub),
        forms.join(", ")
    );
}
