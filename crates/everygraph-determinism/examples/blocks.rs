// SPDX-License-Identifier: Apache-2.0 OR MIT
//! A trial: what the check of the blocks costs in whole operations.
//! blocks MODE THREADS ROUNDS FILE...   MODE: mapped | direct
#![allow(clippy::all, clippy::pedantic, unused, unsafe_code)]
use everygraph_core::{ByteSource, Memory, ReadMode, ReadModes, par};
use everygraph_format::trial_blocks::{Blocks, Hash};
use everygraph_ingest::graph::Graph;
use everygraph_io::{FileRange, FileSource, MmapSource};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Source};
use everygraph_kernels::operation::{KernelInput, Value};
use everygraph_oracle::rng::SplitMix64;
use std::num::NonZeroUsize;
use std::time::Instant;

fn counter(config: u64) -> i32 {
    #[repr(C)] #[derive(Default)]
    struct Attr { kind: u32, size: u32, config: u64, period: u64, sample: u64, read: u64, flags: u64, rest: [u64; 10] }
    let a = Attr { kind: 0, size: 128, config, flags: 1 << 1 | 1 << 5 | 1 << 6, ..Default::default() };
    unsafe { libc::syscall(libc::SYS_perf_event_open, &a, 0, -1, -1, 0) as i32 }
}
fn read(fd: i32) -> u64 { let mut x = 0u64; unsafe { libc::read(fd, (&raw mut x).cast(), 8) }; x }

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let direct = args[0] == "direct";
    let threads: usize = args[1].parse().unwrap();
    let rounds: usize = args[2].parse().unwrap();
    let (ins, cyc) = (counter(1), counter(0));
    let mut variants: Vec<(String, Option<(Hash, u32)>)> = vec![("none".into(), None)];
    for (h, shifts) in [(Hash::Blake3, &[14, 16, 18][..]), (Hash::Xxh3, &[12, 14, 16, 18])] { for &s in shifts { variants.push((format!("{h:?}-{}K", 1 << (s - 10)), Some((h, s)))); } }
    if let Ok(only) = std::env::var("ONLY") {
        let shifts: Vec<u32> = only.split(',').map(|s| s.parse().unwrap()).collect();
        variants.truncate(1);
        for s in shifts { variants.push((format!("Xxh3-{}K", 1 << (s - 10)), Some((Hash::Xxh3, s)))); }
    }
    println!("graph\tmode\tthreads\top\tpass\tvariant\tround\tMinstr\tMcycles\tms\tMBread\tMBhashed");
    par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
        for path in &args[3..] {
            let name = std::path::Path::new(path).file_stem().unwrap().to_str().unwrap().to_owned();
            let memory = Memory::unlimited();
            let file = std::fs::File::open(path).unwrap();
            let len = file.metadata().unwrap().len();
            let graph = Graph::open(MmapSource::from_file_range(&file, 0..len).unwrap(), &memory).unwrap();
            let data = graph.data().unwrap();
            let range = FileRange::new(&file, data.offset()..data.offset() + data.len()).unwrap();
            let (stream, got) = range.stream(ReadMode::Direct);
            assert!(!direct || got == ReadMode::Direct);
            let all = data.as_slice().unwrap();
            eprintln!("{name}: {} nodes, {} entries, data {} bytes", graph.nodes(), graph.index().entries(), all.len());
            let blocks: Vec<Option<Blocks>> = variants.iter().map(|(_, v)| v.map(|(h, s)| Blocks::new(h, s, all))).collect();
            let n = graph.nodes();
            let mut rng = SplitMix64::new(1141);
            // Nodes with a list: a search from a node without one reads nothing.
            let mut node = || loop { let v = rng.below(n.into()) as u32; if graph.index().degree(everygraph_core::NodeId::new(v)) > 0 { break v; } };
            let sources: Vec<u32> = (0..16).map(|_| node()).collect();
            let looks: Vec<u32> = (0..10_000).map(|_| node()).collect();
            let ops = ["pagerank-1", "components", "bfs-16", "look-ups"];
            for round in 0..rounds { for op in ops { for i in 0..variants.len() {
                let i = (i + round) % variants.len();
                let b = blocks[i].as_ref();
                let map;
                let window = Compressed::window_for(256 << 20, threads);
                let source = if direct { map = Compressed::streamed(graph.index(), stream, window).unwrap().with_blocks(b); &map }
                    else { map = Compressed::mapped(graph.index(), &data).unwrap().with_blocks(b); &map };
                if let Some(b) = b { b.forget(); }
                let settings = source.settings();
                for pass in ["first", "second"] {
                    let mut total = [0u64; 5];
                    let runs = if op == "bfs-16" { std::env::var("SEARCHES").map_or(16, |s| s.parse().unwrap()) } else { 1 };
                    for k in 0..runs {
                        // Each search is of a process of its own.
                        if pass == "first" { if let Some(b) = b { b.forget(); } }
                        let (r0, h0) = (source.bytes_read(), b.map_or(0, |b| b.hashed()));
                        let (i0, c0, t0) = (read(ins), read(cyc), Instant::now());
                        EdgeMap::with(source, &memory, settings, |plan| {
                            let lanes = KernelInput::out(&plan, false).with_settings(settings);
                            let run = |name: &str, given: Vec<(&str, Value)>| {
                                let entry = everygraph_engine::operations().into_iter().find(|e| e.name == name && e.flag.is_none()).unwrap();
                                drop(everygraph_engine::run::run(&entry.call(given).unwrap(), &lanes, &memory).unwrap());
                            };
                            match op {
                                "pagerank-1" => run("pagerank", vec![("max_iter", Value::Count(1)), ("tol", Value::Real(0.0))]),
                                "pagerank" => run("pagerank", vec![]),
                                "components" => run("components", vec![]),
                                "bfs-16" => run("bfs", vec![("source", Value::Node(sources[k]))]),
                                _ => {
                                    let mut r = source.reader(&memory, 8192, 1).unwrap();
                                    let mut sum = 0u64;
                                    for &v in &looks { sum += source.list(&mut r, v).unwrap().1.iter().map(|&x| u64::from(x)).sum::<u64>(); }
                                    std::hint::black_box(sum);
                                }
                            }
                        });
                        let d = [read(ins) - i0, read(cyc) - c0, t0.elapsed().as_nanos() as u64, source.bytes_read() - r0, b.map_or(0, |b| b.hashed()) - h0];
                        for (t, d) in total.iter_mut().zip(d) { *t += d; }
                        // Between the first passes only the bits of one search are kept for the second.
                    }
                    println!("{name}\t{}\t{threads}\t{op}\t{pass}\t{}\t{round}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}", args[0], variants[i].0,
                        total[0] as f64 / 1e6, total[1] as f64 / 1e6, total[2] as f64 / 1e6, total[3] as f64 / 1e6, total[4] as f64 / 1e6);
                }
            }}}
        }
    }).unwrap();
}
