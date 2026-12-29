// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The work of a call runs on the call's pools, never on rayon's global pool of a thread
//! per core, whose threads and heap no call's reserve counts: opening a graph file that
//! has no statistics (its degrees counted in a parallel pass), running an operation and
//! keeping its result in the file. One test in its own binary, on Linux: it counts the
//! process's threads, and rayon's global pool, once started, keeps a thread per core to
//! the end of the process, where a call's pool ends with the call.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use everygraph_core::Memory;
use everygraph_engine::planner::{self, Request};
use everygraph_engine::run::{self, Session};
use everygraph_host::{DataParts, GraphFile};
use everygraph_io::MmapSource;

const NODES: u32 = 200_000;

/// An undirected ring of [`NODES`] nodes in a file of its adjacency alone: no statistics
/// and no dictionary.
fn ring() -> PathBuf {
    let n = NODES;
    let offsets: Vec<u64> = (0..=u64::from(n)).map(|i| 2 * i).collect();
    let targets: Vec<u32> = (0..n)
        .flat_map(|i| {
            let (a, b) = ((i + n - 1) % n, (i + 1) % n);
            [a.min(b), a.max(b)]
        })
        .collect();
    let bytes = everygraph_fixtures::file::undirected(&offsets, &targets)
        .into_sink()
        .into_inner();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pools");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ring.eg");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The threads of this process.
fn threads() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("Threads:")).unwrap();
    line["Threads:".len()..].trim().parse().unwrap()
}

#[test]
fn a_call_from_open_to_keep_never_starts_the_global_pool() {
    let before = threads();
    // The file is written as a build writes it, on its own pool.
    let path = everygraph_core::par::in_call(ring).unwrap();
    let memory = Memory::unlimited();
    let (on, file) = everygraph_host::map::<MmapSource>(&path).unwrap();
    let file = GraphFile::open(file, Some((path.clone(), on)), &memory).unwrap();
    let op = everygraph_engine::call("pagerank", []).unwrap();
    let mut parts = DataParts::of(&file, None, &op).unwrap();
    parts.open(&memory).unwrap();
    let root = planner::process_ledger(1 << 40, everygraph_io::PAGES).unwrap();
    let mut session = Session::new();
    let machine = everygraph_host::machine(None);
    let plan = parts
        .plan(&op, &session, Request::default(), (&root, 0), &machine)
        .unwrap();
    let grant = plan.admit(&root, &mut session).unwrap();
    let output = run::execute(
        grant.plan(),
        &parts.lists(),
        &grant.memory(),
        &mut session,
        &|_| {},
        None,
    )
    .unwrap();
    everygraph_host::keep(&file, &op, &output, None, &grant.memory()).unwrap();
    let (_, kept) = everygraph_host::map::<MmapSource>(&path).unwrap();
    let results = everygraph_format::container::RESULTS;
    assert!(
        kept.entries().iter().any(|e| e.name.starts_with(results)),
        "a kept result"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    // The threads of the call's pools end soon after the call.
    let deadline = Instant::now() + Duration::from_secs(20);
    while threads() > before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(threads(), before, "rayon's global pool was started");
}
