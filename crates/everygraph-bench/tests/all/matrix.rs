// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validation matrix: the slow drive's rate limiter, the cell on graphs of several
//! families at every budget, regime, thread count and read mode, the report's guarantee
//! checks against rows that break each one, and `bench/matrix.toml` against the
//! registry.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use everygraph_bench::datasets::Registry;
use everygraph_bench::matrix::cell::{self, Cell, Forced, Op, Read};
use everygraph_bench::matrix::report::{
    Matrix, guarantees, other_plans, regrets, steps, text, unchecked, verdict,
};
use everygraph_bench::matrix::throttle::{Throttle, Wait};
use everygraph_core::{ByteSource, Clock, MemorySource, ReadError};
use everygraph_ingest::build::{Duplicates, GraphOptions, SelfLoops};
use serde_json::{Value, json};

use crate::support;

fn scratch(tag: &str) -> PathBuf {
    let p =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("matrix-{tag}-{}", std::process::id()));
    let _ignored = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("scratch");
    p
}

/// Bytes read in reads of one size from several threads, each on its own range.
fn read_all<S: ByteSource + Sync>(source: &S, chunk: usize, threads: usize) -> Vec<u8> {
    let len = usize::try_from(source.len()).expect("small");
    let mut out = vec![0_u8; len];
    let parts: Vec<&mut [u8]> = out.chunks_mut(len.div_ceil(threads)).collect();
    std::thread::scope(|s| {
        for (i, part) in parts.into_iter().enumerate() {
            let start = (i * len.div_ceil(threads)) as u64;
            s.spawn(move || {
                for (j, c) in part.chunks_mut(chunk).enumerate() {
                    source.read_at(start + (j * chunk) as u64, c).expect("read");
                }
            });
        }
    });
    out
}

/// A clock that moves only when a read waits: to the time it is due.
#[derive(Debug, Default)]
struct Virtual {
    ns: AtomicU64,
}

impl Clock for Virtual {
    fn now_ns(&self) -> u64 {
        self.ns.load(Ordering::SeqCst)
    }

    fn thread_cpu_ns(&self) -> Option<u64> {
        None
    }
}

impl Wait for Virtual {
    fn wait_until(&self, due: u64) {
        self.ns.fetch_max(due, Ordering::SeqCst);
    }
}

/// Bytes in memory that note when, on `clock`, each read of them begins, and its length.
struct Noted<'a> {
    bytes: &'a [u8],
    clock: &'a Virtual,
    reads: Mutex<Vec<(u64, u64)>>,
}

impl ByteSource for Noted<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let at = self.clock.now_ns();
        self.reads.lock().unwrap().push((at, buf.len() as u64));
        MemorySource::new(self.bytes).read_at(offset, buf)
    }
}

/// What the limiter grants, on a clock that moves only when a read waits: every byte
/// once, never more than the rate allows since the first read, and all of them in
/// exactly the time the rate gives. On the machine's clock the reads take at least that
/// time.
#[test]
fn the_rate_limiter_reads_every_byte_once_at_the_rate_it_is_given() {
    let bytes: Vec<u8> = (0..4_u32 << 20).map(|i| (i % 251) as u8).collect();
    let total = bytes.len() as u64;
    let chunk = 64 << 10;
    let rate = 16_u64 << 20;
    let seconds = total as f64 / rate as f64;

    let clock = Virtual::default();
    let noted = Noted {
        bytes: &bytes,
        clock: &clock,
        reads: Mutex::new(Vec::new()),
    };
    let slow = Throttle::with_clock(&noted, Some(rate), &clock);
    assert_eq!(read_all(&slow, chunk, 4), bytes);
    let t = slow.traffic();
    assert_eq!((t.bytes, t.reads), (total, total / chunk as u64));
    assert_eq!(t.seconds, seconds);
    assert_eq!(t.rate(), Some(rate as f64));
    let mut reads = noted.reads.into_inner().unwrap();
    reads.sort_unstable();
    let mut read = 0;
    for (at, n) in reads {
        read += n;
        assert!(
            read as f64 <= rate as f64 * at as f64 / 1e9,
            "{read} bytes at {at} ns"
        );
    }
    assert_eq!(read, total);

    let started = Instant::now();
    let slow = Throttle::new(MemorySource::new(&bytes[..]), Some(rate));
    assert_eq!(read_all(&slow, chunk, 4), bytes);
    assert!(started.elapsed().as_secs_f64() >= seconds);
    assert!(slow.traffic().seconds >= seconds);

    let fast = Throttle::new(MemorySource::new(&bytes[..]), None);
    assert_eq!(read_all(&fast, chunk, 4), bytes);
    assert_eq!(fast.traffic().bytes, total);
    assert!(fast.as_slice().is_none(), "a slice would bypass the drive");
}

/// A graph file of `edges` without self-loops and repeated pairs.
fn graph_file(dir: &Path, name: &str, edges: &[(u32, u32)], directed: bool) -> PathBuf {
    support::graph_file(
        dir,
        name,
        edges,
        GraphOptions {
            directed,
            self_loops: SelfLoops::Drop,
            duplicates: Duplicates::Collapse,
        },
    )
}

/// Graphs of several families, a few thousand edges each.
fn families(dir: &Path) -> Vec<PathBuf> {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |n: u32| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        u32::try_from(x % u64::from(n)).expect("below n")
    };
    let random: Vec<(u32, u32)> = (0..6000).map(|_| (next(2000), next(2000))).collect();
    let skewed: Vec<(u32, u32)> = (0..6000)
        .map(|_| {
            let hub = next(2000) + 1;
            (next(hub), next(2000))
        })
        .collect();
    let path: Vec<(u32, u32)> = (0..3000).map(|i| (i, i + 1)).collect();
    let star: Vec<(u32, u32)> = (1..3000).map(|i| (0, i)).collect();
    let pieces: Vec<(u32, u32)> = (0..3000)
        .filter(|i| i % 5 != 4)
        .map(|i| (i, i + 1))
        .collect();
    vec![
        graph_file(dir, "random", &random, false),
        graph_file(dir, "skewed-directed", &skewed, true),
        graph_file(dir, "path", &path, false),
        graph_file(dir, "star", &star, false),
        graph_file(dir, "pieces", &pieces, false),
    ]
}

fn run(
    graph: &Path,
    op: Op,
    memory: u64,
    threads: Option<usize>,
    regime: Option<Forced>,
    read: Option<Read>,
) -> Value {
    cell::run(&Cell {
        graph: graph.to_path_buf(),
        op,
        iterations: cell::ITERATIONS,
        memory: Some(memory),
        threads: threads.and_then(NonZeroUsize::new),
        regime,
        read,
        read_rate: None,
        cold: false,
        plan_limit: None,
        held_peaks: true,
        repetitions: 2,
    })
    .expect("cell")
}

/// Communities are decided at a checkpoint: the budget that a refusal says is enough is
/// the most that they can need, so a sweep starts there and asks for no refusal below it,
/// and the cell there runs to the same result as at each threshold.
#[test]
fn a_sweep_asks_for_no_refusal_of_an_operation_with_a_checkpoint() {
    let dir = scratch("checkpoint");
    for graph in families(&dir) {
        let op = Op::Communities;
        let sweep = cell::sweep(&graph, op, cell::ITERATIONS, None, None).expect("sweep");
        assert_eq!(sweep["violations"], json!([]), "{sweep}");
        assert_eq!(sweep["view_violations"], json!([]), "{sweep}");
        let thresholds = sweep["thresholds"].as_array().expect("thresholds");
        assert!(thresholds.iter().all(|t| t["below"] == false), "{sweep}");
        let smallest = sweep["smallest_bytes"].as_u64().expect("a smallest budget");
        let budgets = thresholds
            .iter()
            .map(|t| t["bytes"].as_u64().expect("bytes"));
        let hashes: BTreeSet<_> = budgets
            .chain([smallest - 1])
            .map(|budget| {
                let r = run(&graph, op, budget, None, None, None);
                assert_eq!(r["status"], "ok", "at {budget}: {r}");
                r["hash"].as_str().expect("hash").to_owned()
            })
            .collect();
        assert_eq!(hashes.len(), 1, "{}", graph.display());
    }
}

#[test]
fn a_cell_gives_one_result_at_every_budget_regime_thread_count_and_read_mode() {
    let dir = scratch("cells");
    for graph in families(&dir) {
        let mut seen = BTreeMap::new();
        for op in [Op::Pagerank, Op::Wcc, Op::Kcore] {
            let sweep = cell::sweep(&graph, op, cell::ITERATIONS, None, None).expect("sweep");
            assert_eq!(sweep["violations"], json!([]), "{sweep}");
            assert_eq!(sweep["view_violations"], json!([]), "{sweep}");
            // The sweep's thresholds are the cell's: one byte below a smallest budget the
            // cell is refused and names it, and at each threshold it runs.
            for t in sweep["thresholds"].as_array().expect("thresholds") {
                let bytes = t["bytes"].as_u64().expect("bytes");
                let role = t["role"].as_str().expect("role");
                let regime = [
                    ("forced:in_memory", Forced::InMemory),
                    ("forced:mapped", Forced::Mapped),
                    ("forced:streamed", Forced::Streamed),
                ]
                .into_iter()
                .find_map(|(name, f)| (name == role).then_some(f));
                if t["below"] == true {
                    let r = run(&graph, op, bytes - 1, None, regime, None);
                    assert_eq!(r["status"], "refused", "{t}: {r}");
                    assert_eq!(r["refusal"]["smallest_budget_bytes"], bytes, "{t}: {r}");
                }
                if t["at"] == true {
                    let r = run(&graph, op, bytes, None, regime, None);
                    assert_eq!(r["status"], "ok", "{t}: {r}");
                    assert_eq!(
                        (&r["regime"], &r["threads"]),
                        (&t["regime"], &t["threads"]),
                        "{t}: {r}"
                    );
                }
            }
            let smallest = sweep["smallest_bytes"].as_u64().expect("a smallest budget");
            let need = sweep["in_memory_bytes"]
                .as_u64()
                .expect("an in-memory need");
            let below = run(&graph, op, smallest - 1, None, None, None);
            assert_eq!(below["status"], "refused", "{below}");
            assert_eq!(below["refusal"]["smallest_budget_bytes"], smallest);
            let mut hashes = BTreeSet::new();
            let mut regimes = BTreeSet::new();
            for budget in [smallest, (smallest + need) / 2, need, 2 * need] {
                for regime in [
                    None,
                    Some(Forced::InMemory),
                    Some(Forced::Mapped),
                    Some(Forced::Streamed),
                ] {
                    for threads in [None, Some(1), Some(3)] {
                        for read in [
                            None,
                            Some(Read::Buffered),
                            Some(Read::Direct),
                            Some(Read::Map),
                        ] {
                            let r = run(&graph, op, budget, threads, regime, read);
                            if r["status"] != "ok" {
                                assert!(
                                    regime.is_some(),
                                    "the chosen plan at {budget} did not run: {r}"
                                );
                                assert!(
                                    ["refused", "unsupported"]
                                        .contains(&r["status"].as_str().unwrap_or("")),
                                    "{r}"
                                );
                                continue;
                            }
                            let ran = r["regime"].as_str().expect("regime").to_owned();
                            if let Some(f) = regime {
                                assert_eq!(
                                    json!(ran),
                                    json!(
                                        format!("{f:?}")
                                            .replace("InMemory", "in_memory")
                                            .to_lowercase()
                                    )
                                );
                            }
                            if ran == "streamed" && read != Some(Read::Map) {
                                assert!(r["read"]["bytes"].as_u64() > Some(0), "{r}");
                            }
                            assert!(
                                r["ledger_peak_bytes"].as_u64() <= r["budget_bytes"].as_u64(),
                                "{r}"
                            );
                            let (held, kept) =
                                (r["held_peak_bytes"].as_u64(), r["kept_peak_bytes"].as_u64());
                            assert!(kept.is_some() && held >= kept, "{r}");
                            regimes.insert(ran);
                            hashes.insert(r["hash"].as_str().expect("hash").to_owned());
                        }
                    }
                }
            }
            assert_eq!(hashes.len(), 1, "{} {op:?}: {hashes:?}", graph.display());
            // A stream reads the out-lists only: on a directed graph, an operation that
            // reads the in-lists too runs held or mapped.
            let undirected = below["directed"] == false;
            assert!(
                regimes.len() == 3 || (!undirected && regimes.len() == 2),
                "{} {op:?} ran {regimes:?}",
                graph.display()
            );
            seen.insert(format!("{op:?}"), hashes.into_iter().next());
        }
        let distinct: BTreeSet<_> = seen.values().collect();
        assert_eq!(
            distinct.len(),
            seen.len(),
            "two operations hash alike: {seen:?}"
        );
    }
}

/// The sweep's thresholds on a graph that gives work to several threads (300,000
/// entries, about five tasks of `chunk_entries`), capped at 4: the smallest budget on
/// one thread, and the change to the most threads, each where the plan it names starts.
/// The cell planned at each budget is the source of truth.
#[test]
fn the_sweep_names_the_plan_that_runs_at_each_threshold() {
    let dir = scratch("threads");
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let edges: Vec<(u32, u32)> = (0..150_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let a = u32::try_from(x % 60_000).expect("below n");
            (a, u32::try_from((x >> 32) % 60_000).expect("below n"))
        })
        .collect();
    let graph = graph_file(&dir, "wide", &edges, false);
    let four = NonZeroUsize::new(4);
    // Two iterations, as a thresholds subset runs them: the sweep plans the cells' work.
    let sweep = cell::sweep(&graph, Op::Pagerank, 2, four, None).expect("sweep");
    assert_eq!(sweep["violations"], json!([]), "{sweep}");
    assert_eq!(sweep["iterations"], 2, "{sweep}");
    let run = |memory| {
        cell::run(&Cell {
            graph: graph.clone(),
            op: Op::Pagerank,
            iterations: 2,
            memory: Some(memory),
            threads: four,
            regime: None,
            read: None,
            read_rate: None,
            cold: false,
            plan_limit: None,
            held_peaks: false,
            repetitions: 1,
        })
        .expect("cell")
    };
    let chosen: Vec<&Value> = sweep["thresholds"]
        .as_array()
        .expect("thresholds")
        .iter()
        .filter(|t| t["role"] == "chosen")
        .collect();
    let threads: Vec<u64> = chosen
        .iter()
        .filter_map(|t| t["threads"].as_u64())
        .collect();
    assert_eq!(
        (threads.first(), threads.iter().max()),
        (Some(&1), Some(&4)),
        "{sweep}"
    );
    for t in chosen {
        let bytes = t["bytes"].as_u64().expect("bytes");
        let at = run(bytes);
        assert_eq!(at["iterations"], 2, "{at}");
        assert_eq!(
            (&at["regime"], &at["threads"]),
            (&t["regime"], &t["threads"]),
            "{t}: {at}"
        );
        if t["name"] != "smallest" {
            let below = run(bytes - 1);
            assert_ne!(
                (&below["regime"], &below["threads"]),
                (&t["regime"], &t["threads"]),
                "{t}"
            );
        }
    }
}

/// A cell with a plan limit plans as a process whose memory limit that is, whatever
/// limit it runs under: so a tight-limit run keeps the plan of its first run. The
/// planner is the source of truth: a budget above the limit is more than the machine
/// has (P-16), refused before any plan, and at the limit the cell runs and records the
/// memory it planned with.
#[test]
fn a_cell_with_a_plan_limit_plans_as_a_process_under_that_limit() {
    let dir = scratch("plan-limit");
    let graph = families(&dir).swap_remove(0);
    let at = |memory, plan_limit| {
        cell::run(&Cell {
            graph: graph.clone(),
            op: Op::Wcc,
            iterations: cell::ITERATIONS,
            memory: Some(memory),
            threads: NonZeroUsize::new(2),
            regime: None,
            read: None,
            read_rate: None,
            cold: false,
            plan_limit,
            held_peaks: false,
            repetitions: 1,
        })
        .expect("cell")
    };
    let limit = 256 << 20;
    let above = at(limit + 1, Some(limit));
    assert_eq!(above["status"], "usage", "{above}");
    let within = at(limit, Some(limit));
    assert_eq!(within["status"], "ok", "{within}");
    assert_eq!(within["machine"]["total_bytes"], limit, "{within}");
    // A cell that was not asked for them samples no peaks.
    assert!(within["kept_peak_bytes"].is_null(), "{within}");
    assert_eq!(at(limit + 1, None)["status"], "ok");
}

/// Rows in which every guarantee holds: a refusal and its smallest budget, the chosen
/// plan and a forced one at two budgets, and a sweep.
fn good_rows() -> Vec<Value> {
    let machine = json!({"id": "m1"});
    let row = |role: &str, budget: u64, status: &str, hash: &str, s: f64, regime: &str| {
        json!({
            "kind": "cell", "role": role, "round": 1, "machine": machine,
            "matrix": {"shape": "host", "graph": "g", "op": "pagerank", "threads": "default",
                       "read": "buffered", "budget": budget.to_string(), "budget_bound": true},
            "cell": {"status": status, "hash": hash, "seconds_all": [s, s], "budget_bytes": budget,
                     "regime": regime, "refusal": {"smallest_budget_bytes": 100},
                     "asked": {"memory_bytes": budget, "regime": if role == "chosen" { Value::Null } else { json!(regime) }}},
            "process": {"peak_kind": "peak resident", "peak_bytes": budget, "exit_code": 0},
        })
    };
    let mut rows = vec![
        row("chosen", 99, "refused", "", 0.0, "mapped"),
        row("chosen", 100, "ok", "h", 2.0, "mapped"),
        row("forced:in_memory", 100, "refused", "", 0.0, "in_memory"),
        row("chosen", 200, "ok", "h", 1.5, "streamed"),
        row("forced:mapped", 200, "ok", "h", 1.0, "mapped"),
        json!({"kind": "sweep", "machine": machine, "matrix": {"graph": "g", "op": "pagerank"},
               "sweep": {"violations": [], "view_violations": [], "findings": []}}),
    ];
    // The refusal one byte below the smallest budget, and the run at it, as a thresholds
    // subset marks them.
    for (i, expect) in [(0, "refused"), (1, "runs")] {
        let m = &mut rows[i]["matrix"];
        m["threshold"] = json!("smallest");
        m["threshold_bytes"] = json!(100);
        m["expect"] = json!(expect);
    }
    rows[1]["matrix"]["threshold_regime"] = json!("mapped");
    rows[1]["matrix"]["threshold_threads"] = Value::Null;
    rows
}

#[test]
fn the_report_names_each_broken_guarantee_and_only_it() {
    assert_eq!(guarantees(&good_rows(), &[]), vec![]);
    let broken = |change: &dyn Fn(&mut Vec<Value>)| {
        let mut rows = good_rows();
        change(&mut rows);
        guarantees(&rows, &[])
            .into_iter()
            .map(|b| b.guarantee)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        broken(&|r| r[3]["process"]["oom_kills"] = json!(1)),
        ["no OOM"]
    );
    assert_eq!(
        broken(&|r| r[4]["cell"]["hash"] = json!("other")),
        ["the same bits"]
    );
    // PageRank's result depends on its iterations: a cell of two iterations has its own
    // hash, and two of them compare with each other.
    let fewer = |r: &mut Vec<Value>| {
        r[4]["cell"]["hash"] = json!("other");
        r[4]["cell"]["iterations"] = json!(2);
    };
    assert_eq!(broken(&fewer), Vec::<&str>::new());
    assert_eq!(
        broken(&|r| {
            fewer(r);
            r[3]["cell"]["iterations"] = json!(2);
        }),
        ["the same bits"]
    );
    assert_eq!(
        broken(&|r| {
            r.remove(1);
        }),
        ["a refusal's smallest budget runs"]
    );
    // A cold cell's runs each start with at most 1% of its file cached, as the system
    // counts it after eviction.
    let cold = |cache: Value| {
        move |r: &mut Vec<Value>| {
            r[3]["matrix"]["cold"] = json!(true);
            r[3]["cell"]["cache"] = cache.clone();
        }
    };
    let evicted =
        |left: Value| json!({"evicted": true, "file_bytes": 1000, "resident_bytes": [0, left]});
    assert_eq!(broken(&cold(evicted(json!(10)))), Vec::<&str>::new());
    assert_eq!(
        broken(&cold(evicted(json!(11)))),
        ["a cold cell starts cold"]
    );
    assert_eq!(
        broken(&cold(evicted(Value::Null))),
        ["a cold cell starts cold"]
    );
    assert_eq!(
        broken(&cold(json!({"evicted": false, "error": "no fadvise"}))),
        ["a cold cell starts cold"]
    );
    // A cell stopped at its timeout is an outcome of its own: it checked no OOM up to
    // then, and nothing else; the refusal that named its budget was not refused there.
    let late = |r: &mut Vec<Value>| {
        r[1]["cell"] = Value::Null;
        r[1]["process"] =
            json!({"timed_out": true, "signal": 9, "exit_code": null, "wall_seconds": 7.0});
    };
    assert_eq!(broken(&late), Vec::<&str>::new());
    let mut rows = good_rows();
    late(&mut rows);
    let (checked, _) = verdict(&rows, &[]);
    assert!(!checked.contains_key("runs at a threshold"), "{checked:?}");
    assert!(text(&rows, &[], &Matrix::default()).contains("1 cells timed out"));
    assert_eq!(
        broken(&|r| {
            late(r);
            r[1]["process"]["oom_kills"] = json!(1);
        }),
        // Killed for memory before the timeout: the kill counts.
        [
            "a refusal's smallest budget runs",
            "no OOM",
            "runs at a threshold"
        ]
    );
    // A smallest budget above the machine's memory names a larger machine (P-15).
    assert_eq!(
        broken(&|r| {
            r.remove(1);
            r[0]["cell"]["machine"] = json!({"total_bytes": 99});
        }),
        Vec::<&str>::new()
    );
    assert_eq!(
        broken(&|r| r[1]["process"]["oom"] = json!(true)),
        ["a refusal's smallest budget runs", "no OOM"]
    );
    assert_eq!(
        broken(&|r| r[3]["process"]["peak_bytes"] = json!(201)),
        ["the process within its budget"]
    );
    // On macOS the budget bounds the footprint, not the resident pages of the mapped file;
    // the footprint can exceed the resident peak when pages are compressed.
    let footprint = |resident: u64, footprint: u64| {
        move |r: &mut Vec<Value>| {
            r[3]["process"]["peak_bytes"] = json!(resident);
            r[3]["process"]["footprint_peak_bytes"] = json!(footprint);
        }
    };
    assert_eq!(broken(&footprint(300, 200)), Vec::<&str>::new());
    assert_eq!(
        broken(&footprint(150, 201)),
        ["the process within its budget"]
    );
    // Where the parent measured no peak, the peak the process wrote in its record.
    assert_eq!(
        broken(&|r| {
            r[3]["process"]["peak_bytes"] = Value::Null;
            r[3]["cell"]["process"] = json!({"peak_kind": "peak commit", "peak_bytes": 201});
        }),
        ["the process within its budget"]
    );
    assert_eq!(
        broken(&|r| r[3]["matrix"]["budget_bound"] = json!(false)),
        Vec::<&str>::new()
    );
    assert_eq!(
        broken(&|r| r[4]["process"]["exit_code"] = json!(1)),
        ["runs or refuses"]
    );
    // A process ended by a signal has no exit code; its parent records the signal.
    assert_eq!(
        broken(&|r| {
            r[4]["process"]["exit_code"] = Value::Null;
            r[4]["process"]["signal"] = json!(11);
        }),
        ["runs or refuses"]
    );
    assert_eq!(
        broken(&|r| r[5]["sweep"]["violations"] = json!([{"what": "x", "from": 1, "to": 2}])),
        ["estimates monotone in the budget"]
    );
    assert_eq!(
        broken(&|r| r[5]["sweep"]["view_violations"] =
            json!([{"view": "edge view", "what": "x", "from": 1, "to": 1}])),
        ["a view's estimate never above its parent's"]
    );
    // A refusal that names a budget one byte too small, as a seeded bug in the planner's
    // arithmetic would: the threshold that ran is not the one it names.
    assert_eq!(
        broken(&|r| r[0]["cell"]["refusal"]["smallest_budget_bytes"] = json!(99)),
        [
            "a refusal's smallest budget runs",
            "refused one byte below a threshold, naming it"
        ]
    );
    assert_eq!(
        broken(&|r| {
            r[0]["cell"]["status"] = json!("ok");
            r[0]["cell"]["hash"] = json!("h");
        }),
        ["refused one byte below a threshold, naming it"]
    );
    assert_eq!(
        broken(&|r| {
            r[1]["cell"]["status"] = json!("refused");
            r[1]["cell"]["refusal"]["smallest_budget_bytes"] = json!(101);
        }),
        // The refusal one byte below names 100, which no longer runs; this one names 101.
        [
            "a refusal's smallest budget runs",
            "a refusal's smallest budget runs",
            "runs at a threshold"
        ]
    );
    // A cell at a threshold that ran another plan is counted, not broken.
    assert!(other_plans(&good_rows()).is_empty());
    let mut rows = good_rows();
    rows[1]["cell"]["regime"] = json!("streamed");
    assert_eq!(guarantees(&rows, &[]), vec![]);
    assert_eq!(other_plans(&rows).len(), 1);
    assert!(
        text(&rows, &[], &Matrix::default())
            .contains("1 of 1 cells at a threshold ran another plan")
    );
    let (checked, _) = verdict(&good_rows(), &[]);
    assert_eq!(checked["refused one byte below a threshold, naming it"], 1);
    assert_eq!(checked["runs at a threshold"], 1);
    assert_eq!(checked["no OOM"], 5);
    assert_eq!(checked["a view's estimate never above its parent's"], 1);
}

/// The cell of `good_rows` at 200 as the first run of a cold cell of the planner's choice
/// under a hard limit of its budget, 200 MiB: an anonymous peak of 100 MiB, a ledger's
/// peak of 110 MiB and a reserve of 40 MiB, so a tight limit of 150 MiB.
fn cold_row() -> Value {
    let mut r = good_rows()[3].clone();
    r["matrix"]["cold"] = json!(true);
    r["cell"]["budget_bytes"] = json!(200 << 20);
    r["cell"]["threads"] = json!(2);
    r["cell"]["read_mode"] = json!("direct");
    r["cell"]["estimated_peak_bytes"] = json!(190 << 20);
    r["cell"]["ledger_peak_bytes"] = json!(110 << 20);
    r["cell"]["reserve"] =
        json!({"bytes": 40 << 20, "page_tables_bytes": 1 << 20, "index_bytes": 2 << 20});
    r["process"]["limit_bytes"] = json!(200 << 20);
    r["process"]["anon_peak_bytes"] = json!(100 << 20);
    r
}

/// The second run of [`cold_row`]: the same budget and plan under its tight limit, with
/// the kernel's figures of its control group.
fn tight_row() -> Value {
    let mut r = cold_row();
    r["role"] = json!("tight");
    r["process"]["limit_bytes"] = json!(150 << 20);
    r["process"]["kernel_peak_bytes"] = json!(3 << 20);
    r["process"]["pagetables_peak_bytes"] = json!(1 << 20);
    r["process"]["slab_reclaimable_peak_bytes"] = json!(2 << 20);
    r
}

/// A cold cell of the planner's choice completes under a hard limit of no more than its
/// peak plus its reserve (ADR 0035, decision 6), and the report takes that limit and the
/// plan from the row of the first run, not from the tool that ran the cells. A second
/// run that is killed, stopped at its timeout or not complete breaks that guarantee and
/// no other: it is what a reserve that lacks a bound gives when the first run had slack.
/// So does one under a looser limit or with another plan, as a bug in `tools/matrix.py`
/// would run it. A first run above its tight limit with no second run, or one that did
/// not complete, is listed as not checked. The kernel's figures are run facts: one above
/// its term of the reserve breaks nothing.
#[test]
fn a_cold_cell_of_the_planners_choice_runs_under_its_peak_plus_its_reserve() {
    const TIGHT: &str = "runs under its peak plus its reserve";
    let rows = |first: &dyn Fn(&mut Value), second: Option<&dyn Fn(&mut Value)>| {
        let mut rows = good_rows();
        rows[3] = cold_row();
        first(&mut rows[3]);
        if let Some(second) = second {
            let mut tight = tight_row();
            second(&mut tight);
            rows.push(tight);
        }
        rows
    };
    let names = |rows: &[Value]| {
        guarantees(rows, &[])
            .into_iter()
            .map(|b| b.guarantee)
            .collect::<Vec<_>>()
    };
    let broken = |second: &dyn Fn(&mut Value)| names(&rows(&|_| {}, Some(second)));
    let pair = rows(&|_| {}, Some(&|_| {}));
    assert_eq!(names(&pair), Vec::<&str>::new());
    let (checked, _) = verdict(&pair, &[]);
    assert_eq!(checked[TIGHT], 1);
    assert_eq!(checked["no OOM"], 5);
    assert_eq!(checked["runs or refuses"], 5);
    assert_eq!(unchecked(&pair), Vec::<String>::new());

    assert_eq!(broken(&|r| r["process"]["oom_kills"] = json!(1)), [TIGHT]);
    assert_eq!(broken(&|r| r["cell"]["status"] = json!("refused")), [TIGHT]);
    // A process that ended without a record, as one that failed to allocate does.
    assert_eq!(
        broken(&|r| {
            r["cell"] = Value::Null;
            r["process"]["exit_code"] = json!(1);
        }),
        [TIGHT]
    );
    // Stopped at its timeout: it did not complete under the tight limit.
    assert_eq!(
        broken(&|r| {
            r["cell"] = Value::Null;
            r["process"]["timed_out"] = json!(true);
        }),
        [TIGHT]
    );
    assert_eq!(
        broken(&|r| r["cell"]["hash"] = json!("other")),
        ["the same bits"]
    );
    assert_eq!(
        broken(&|r| {
            r["process"]["pagetables_peak_bytes"] = json!(30 << 20);
            r["process"]["slab_reclaimable_peak_bytes"] = json!(30 << 20);
            r["process"]["kernel_peak_bytes"] = json!(70 << 20);
        }),
        Vec::<&str>::new()
    );
    // The limit is the first run's peak plus its reserve, a page at the most above: not
    // twice the reserve, and not the first run's limit.
    assert_eq!(
        broken(&|r| r["process"]["limit_bytes"] = json!(180 << 20)),
        [TIGHT]
    );
    assert_eq!(
        broken(&|r| r["process"]["limit_bytes"] = json!(200 << 20)),
        [TIGHT]
    );
    assert_eq!(
        broken(&|r| r["process"]["limit_bytes"] = json!((150 << 20) + 1)),
        [TIGHT]
    );
    // The peak is the ledger's where the sampled anonymous peak is below it: with a
    // ledger's peak of 90 MiB the tight limit is 140 MiB, and 150 MiB is above it.
    let lower = |r: &mut Value| r["cell"]["ledger_peak_bytes"] = json!(90 << 20);
    assert_eq!(names(&rows(&lower, Some(&|_| {}))), [TIGHT]);
    // A limit is set in whole pages.
    let paged = |r: &mut Value| {
        r["cell"]["system"] = json!({"page_bytes": 4096});
        r["cell"]["ledger_peak_bytes"] = json!((110 << 20) - 1);
    };
    assert_eq!(names(&rows(&paged, Some(&paged))), Vec::<&str>::new());
    // The plan of the second run is the first run's.
    for (key, other) in [
        ("regime", json!("mapped")),
        ("threads", json!(1)),
        ("read_mode", json!("buffered")),
        ("estimated_peak_bytes", json!(189 << 20)),
    ] {
        assert_eq!(
            broken(&|r| r["cell"][key] = other.clone()),
            [TIGHT],
            "{key}"
        );
    }
    // A second run with no first run gives no limit to check it against.
    assert_eq!(names(&[tight_row()]), [TIGHT]);

    // A first run under more than its tight limit checks nothing by itself: with no
    // second run the cell is listed, and so is one whose first run did not complete.
    let alone = rows(&|_| {}, None);
    assert_eq!(names(&alone), Vec::<&str>::new());
    assert!(!verdict(&alone, &[]).0.contains_key(TIGHT));
    assert_eq!(unchecked(&alone).len(), 1, "{:?}", unchecked(&alone));
    let report = text(&alone, &[], &Matrix::default());
    assert!(
        report.contains("1 cold cells of the planner's choice were not checked")
            && report.contains("- not checked under its tight limit: m1 host g pagerank")
            && report.contains("above its peak plus its reserve, 150 MiB, and has no second run"),
        "{report}"
    );
    let late = rows(
        &|r| {
            r["cell"] = Value::Null;
            r["process"]["timed_out"] = json!(true);
        },
        None,
    );
    assert_eq!(unchecked(&late).len(), 1);
    // A first run under no more than its tight limit is its own tight run.
    let within = rows(&|r| r["process"]["limit_bytes"] = json!(150 << 20), None);
    assert_eq!(verdict(&within, &[]).0[TIGHT], 1);
    assert_eq!(unchecked(&within), Vec::<String>::new());
    // A warm cell, a later round and a build are not checked under a tight limit.
    for (at, value) in [("cold", json!(false)), ("op", json!("build"))] {
        let other = rows(&|r| r["matrix"][at] = value.clone(), None);
        assert_eq!(unchecked(&other), Vec::<String>::new(), "{at}");
    }
    assert_eq!(
        unchecked(&rows(&|r| r["round"] = json!(2), None)),
        Vec::<String>::new()
    );

    let killed = rows(
        &|_| {},
        Some(&|r| {
            r["process"]["oom_kills"] = json!(1);
            r["cell"]["kept_peak_bytes"] = json!(4 << 20);
            r["cell"]["held_peak_bytes"] = json!(94 << 20);
        }),
    );
    let report = text(&killed, &[], &Matrix::default());
    assert!(
        report.contains("tight: killed for memory under a limit of 150 MiB"),
        "{report}"
    );
    assert!(
        report.contains("| tight | - | oom | streamed | 2 | 200 MiB | 150 MiB |"),
        "{report}"
    );
    assert!(
        report.contains("| 4 MiB | 6 MiB | 3 MiB (1 MiB, 2 MiB) | 40 MiB (1 MiB, 2 MiB) |"),
        "{report}"
    );
}

/// A build's refusal exits with the command line's status for it and names the least it
/// needs, not a smallest budget (P-16): neither is a broken guarantee.
#[test]
fn a_builds_refusal_names_no_smallest_budget() {
    let mut r = good_rows()[0].clone();
    r["matrix"]["op"] = json!("build");
    r["matrix"]["expect"] = Value::Null;
    r["cell"]["refusal"] =
        json!({"error": "InsufficientBudget", "needs_bytes": 64, "smallest_budget_bytes": null});
    r["process"]["exit_code"] = json!(4);
    assert_eq!(guarantees(&[r.clone()], &[]), vec![]);
    r["cell"]["status"] = json!("error");
    assert_eq!(guarantees(&[r], &[])[0].guarantee, "runs or refuses");
}

/// The report names the row of P-21's table that each machine's cells belong to, by the
/// `[[system]]` entries of `bench/matrix.toml`: this host's system alone under its
/// budget is the first row; another file system the row of the other Linux systems; a
/// process that is not alone in its group the last row.
#[test]
fn the_report_names_the_row_of_p21_that_each_system_belongs_to() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/matrix.toml");
    let matrix =
        Matrix::parse(&std::fs::read_to_string(path).expect("matrix.toml")).expect("parsed");
    let row = |change: &dyn Fn(&mut Value)| {
        let mut r = good_rows()[3].clone();
        r["machine"]["os"] = json!("linux");
        r["machine"]["arch"] = json!("x86_64");
        r["cell"]["system"] = json!({"kernel": "6.12.116+deb13-amd64", "page_bytes": 4096,
            "data_fs": "ext4", "scratch_fs": null, "cgroup": 2, "limit_bytes": 200, "alone": true});
        change(&mut r);
        let report = text(&[r], &[], &matrix);
        let line = report
            .lines()
            .skip_while(|l| !l.starts_with("## Systems"))
            .find(|l| l.starts_with("| m1 |"))
            .expect("a system row")
            .to_owned();
        line.split(" | ").nth(2).expect("the row").to_owned()
    };
    assert!(
        row(&|_| {}).starts_with("Linux on x86-64, kernel 6.12"),
        "{}",
        row(&|_| {})
    );
    assert!(
        row(&|r| r["cell"]["system"]["data_fs"] = json!("btrfs")).starts_with("Any other Linux")
    );
    assert!(
        row(&|r| r["cell"]["system"]["limit_bytes"] = json!(8192)).starts_with("A control group")
    );
    assert!(row(&|r| r["cell"]["system"]["alone"] = json!(false)).starts_with("A control group"));
}

#[test]
fn a_known_entry_covers_its_cells_only() {
    let known = Matrix::parse(
        r##"
        [[known]]
        guarantee = "the process within its budget"
        os = "darwin"
        graphs = ["g"]
        ops = ["pagerank"]
        budgets_up_to = "200"
        issue = "#1"
        cause = "a test"
        "##,
    )
    .expect("an entry")
    .known;
    let over = |change: &dyn Fn(&mut Value)| {
        let mut rows = good_rows();
        rows[3]["process"]["peak_bytes"] = json!(201);
        rows[3]["machine"]["os"] = json!("darwin");
        change(&mut rows[3]);
        let broken = guarantees(&rows, &known);
        assert_eq!(broken.len(), 1, "{broken:?}");
        broken[0].known.clone()
    };
    assert_eq!(over(&|_| {}), Some("#1".into()));
    assert_eq!(over(&|r| r["machine"]["os"] = json!("linux")), None);
    assert_eq!(over(&|r| r["matrix"]["op"] = json!("wcc")), None);
    assert_eq!(over(&|r| r["matrix"]["graph"] = json!("h")), None);
    assert_eq!(
        over(&|r| {
            r["cell"]["budget_bytes"] = json!(201);
            r["process"]["peak_bytes"] = json!(202);
        }),
        None
    );
    // Another guarantee on the same cell is not covered.
    let mut rows = good_rows();
    rows[3]["machine"]["os"] = json!("darwin");
    rows[3]["process"]["oom_kills"] = json!(1);
    assert_eq!(guarantees(&rows, &known)[0].known, None);
    assert!(Matrix::parse("[[known]]\nguarantee = \"x\"").is_err());
    assert!(Matrix::parse("[[system]]\nrow = \"x\"\nkernal = \"6.12.\"").is_err());
}

#[test]
fn regret_is_the_chosen_plan_over_the_best_and_a_step_the_largest_jump() {
    let rows = good_rows();
    let regret = regrets(&rows);
    assert_eq!(regret.len(), 1, "only the cell at 200 timed a forced plan");
    assert_eq!(regret[0].best, "forced:mapped");
    assert_eq!(regret[0].chosen, "streamed");
    assert_eq!(regret[0].rounds, 1);
    assert!((regret[0].ratio - 1.5).abs() < 1e-12);
    let step = steps(&rows);
    assert_eq!(step.len(), 1);
    assert_eq!((step[0].below.0, step[0].above.0), (100, 200));
    assert!((step[0].ratio - 0.75).abs() < 1e-12);
    // A cold run reads its file from the drive: no step between a cold and a warm run.
    let mut cold = rows.clone();
    cold[1]["matrix"]["cold"] = json!(true);
    assert!(steps(&cold).is_empty());
    // A thresholds subset runs each cell once: its rows time nothing.
    let mut once = rows.clone();
    for r in &mut once {
        r["matrix"]["kind"] = json!("thresholds");
    }
    assert!(regrets(&once).is_empty() && steps(&once).is_empty());
    // Cells that ran beside others shared the machine with them: their rows time nothing.
    let mut beside = rows;
    for r in &mut beside {
        r["matrix"]["jobs"] = json!(8);
    }
    assert!(regrets(&beside).is_empty() && steps(&beside).is_empty());
    assert!(text(&beside, &[], &Matrix::default()).contains("5 cell rows ran beside other cells"));
}

/// Cells that run at once end in any order: the report is the same for every order of
/// its rows. Here the rows of `good_rows` with a broken hash, sweeps of two graphs with a
/// finding each, a cell not run and the kernel's peaks of one cell.
#[test]
fn the_report_does_not_depend_on_the_order_of_the_rows() {
    let mut rows = good_rows();
    rows[4]["cell"]["hash"] = json!("other");
    rows[3]["process"]["kernel_peak_bytes"] = json!(3 << 20);
    rows[3]["process"]["pagetables_peak_bytes"] = json!(1 << 20);
    rows[3]["process"]["slab_reclaimable_peak_bytes"] = json!(2 << 20);
    for graph in ["g", "h"] {
        let mut sweep = rows[5].clone();
        sweep["matrix"]["graph"] = json!(graph);
        sweep["sweep"]["findings"] =
            json!([{"what": "the thread count falls", "from": 1, "to": 2}]);
        rows.push(sweep);
    }
    for budget in ["300", "400"] {
        rows.push(json!({"kind": "skipped", "role": "chosen", "machine": {"id": "m1"},
                         "matrix": {"graph": "g", "op": "pagerank", "budget": budget}, "why": "above"}));
    }
    let report = text(&rows, &[], &Matrix::default());
    assert!(report.contains("| 3 MiB (1 MiB, 2 MiB) |"), "{report}");
    let mut order = rows.clone();
    order.reverse();
    assert_eq!(text(&order, &[], &Matrix::default()), report);
    order.rotate_left(3);
    assert_eq!(text(&order, &[], &Matrix::default()), report);
    assert_eq!(guarantees(&order, &[]), guarantees(&rows, &[]));
}

/// Regret pairs the plans by round, as the regression gate does (`harness::compare`):
/// the host slows every plan of a round alike, so the ratio of two medians taken over
/// different rounds is not the regret. Here the chosen plan is 1.1 times the mapped plan
/// in two rounds of three and the streamed plan is slower than both in every round; the
/// unpaired ratio of medians says the chosen plan is twice as fast as the mapped one.
#[test]
fn regret_pairs_each_round_of_the_chosen_plan_with_the_same_round_of_the_others() {
    let mut rows = Vec::new();
    let times = [
        ("chosen", vec![1.1, 2.2, 8.8, 5.0]),
        ("forced:mapped", vec![1.0, 4.0, 8.0]),
        ("forced:streamed", vec![3.0, 9.0, 20.0]),
    ];
    for (role, seconds) in &times {
        for (round, s) in (1_u64..).zip(seconds) {
            let mut r = good_rows()[4].clone();
            r["role"] = json!(role);
            r["round"] = json!(round);
            r["cell"]["seconds_all"] = json!([s]);
            rows.push(r);
        }
    }
    let unpaired = 2.2 / 4.0;
    let regret = regrets(&rows);
    assert_eq!(regret.len(), 1);
    let r = &regret[0];
    assert_eq!(r.best, "forced:mapped");
    // Round 4 timed the chosen plan only: it pairs with nothing.
    assert_eq!(r.rounds, 3);
    assert!((r.ratio - 1.1).abs() < 1e-12, "{r:?}, unpaired {unpaired}");
    // Three rounds: the rank interval is [min, max], a 75% interval.
    assert!((r.interval.low - 0.55).abs() < 1e-12 && (r.interval.high - 1.1).abs() < 1e-12);
    assert!((r.interval.confidence - 0.75).abs() < 1e-12);
    let report = text(&rows, &[], &Matrix::default());
    assert!(report.contains("| forced:mapped | 3 | 1.100 | [0.550, 1.100] at 75.0% |"));
}

/// A graph whose data part is larger than the sections that opening a file hashes
/// (`everygraph_format::verify::FAST_SECTION_BYTES`, 1 MiB), so that opening it leaves
/// the data part out of the page cache.
fn spread_graph(dir: &Path) -> PathBuf {
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    let edges: Vec<(u32, u32)> = (0..600_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let at = |shift: u32| u32::try_from((x >> shift) % 50_000).expect("small");
            (at(0), at(32))
        })
        .collect();
    graph_file(dir, "spread", &edges, false)
}

/// A cold cell starts every run, of every regime, with the graph file out of the page
/// cache, as the system's own count (`cachestat` or `mincore`) confirms after each
/// eviction; a mapped run, which touches the whole data part, leaves nothing cached for
/// the next one. On the slow drive a streamed plan's positional reads go through the rate
/// limiter. The result is the same bits as a warm run on the host.
#[test]
fn a_cold_cell_starts_every_run_with_the_file_out_of_the_page_cache() {
    let dir = scratch("slow");
    let graph = spread_graph(&dir);
    let file = std::fs::metadata(&graph).expect("the graph file").len();
    let sweep = cell::sweep(&graph, Op::Wcc, cell::ITERATIONS, None, None).expect("sweep");
    let need = sweep["in_memory_bytes"]
        .as_u64()
        .expect("an in-memory need");
    for (regime, read) in [
        (Forced::Mapped, None),
        (Forced::InMemory, None),
        (Forced::Streamed, Some(Read::Buffered)),
    ] {
        let at = |read_rate, cold| {
            cell::run(&Cell {
                graph: graph.clone(),
                op: Op::Wcc,
                iterations: cell::ITERATIONS,
                memory: Some(2 * need),
                threads: NonZeroUsize::new(2),
                regime: Some(regime),
                read,
                read_rate,
                cold,
                plan_limit: None,
                held_peaks: false,
                repetitions: 3,
            })
            .expect("cell")
        };
        let (host, slow) = (at(None, false), at(Some(1 << 30), true));
        assert_eq!(slow["status"], "ok", "{slow}");
        assert_eq!(slow["hash"], host["hash"]);
        assert!(host["cache"].is_null(), "{host}");
        let cache = &slow["cache"];
        if cfg!(target_os = "linux") {
            assert_eq!(cache["evicted"], true, "{slow}");
            assert_eq!(cache["file_bytes"], file, "{slow}");
            let left = cache["resident_bytes"].as_array().expect("one per run");
            assert_eq!(left.len(), 3);
            for bytes in left {
                assert!(bytes.as_u64().expect("counted") * 100 <= file, "{slow}");
            }
        } else {
            assert_eq!(cache["evicted"], false, "{slow}");
        }
        let limited = slow["read"]["bytes"].as_u64().expect("bytes");
        if regime == Forced::Streamed {
            assert!(
                limited >= 3 * cache["part_bytes"].as_u64().unwrap_or(1),
                "{slow}"
            );
        } else {
            assert_eq!(limited, 0, "{slow}");
        }
    }
}

/// The report says, for each cold cell, how much of its file was cached after eviction
/// over every round, and for each slow-drive cell what went through the limiter.
#[test]
fn the_report_says_how_each_cold_cell_started_and_what_the_slow_drive_read() {
    let row = |role: &str, round: u64, regime: &str, mode: &str, bytes: u64, cache: Value| {
        let mut r = good_rows()[4].clone();
        r["role"] = json!(role);
        r["round"] = json!(round);
        r["matrix"]["shape"] = json!("slow-drive");
        r["matrix"]["cold"] = json!(true);
        r["cell"]["regime"] = json!(regime);
        r["cell"]["read_mode"] = json!(mode);
        r["cell"]["asked"]["read_rate"] = json!(150_000_000);
        r["cell"]["read"] = json!({"bytes": bytes, "rate": 1.5e8});
        r["cell"]["cache"] = cache;
        r
    };
    let cold =
        |left: u64| json!({"evicted": true, "file_bytes": 1000, "resident_bytes": [0, left]});
    let mut killed = row("forced:streamed", 1, "streamed", "buffered", 0, Value::Null);
    killed["matrix"]["budget"] = json!("100");
    killed["cell"] = Value::Null;
    killed["process"]["oom_kills"] = json!(1);
    let rows = vec![
        row("forced:streamed", 1, "streamed", "buffered", 3000, cold(0)),
        row("forced:mapped", 1, "mapped", "mapped", 0, cold(10)),
        row("forced:mapped", 2, "mapped", "mapped", 0, cold(4)),
        row("forced:in_memory", 1, "in_memory", "mapped", 0, cold(10)),
        row("forced:in_memory", 2, "in_memory", "mapped", 0, cold(20)),
        row(
            "chosen",
            1,
            "mapped",
            "mapped",
            0,
            json!({"evicted": false, "error": "no fadvise"}),
        ),
        killed,
    ];
    let report = text(&rows, &[], &Matrix::default());
    let has = |role: &str, end: &str| {
        report
            .lines()
            .any(|l| l.contains(&format!("| {role} |")) && l.ends_with(end))
    };
    for (role, cold, slow) in [
        (
            "forced:streamed",
            "| ok | at most 0 B (0.0%) |",
            "/s | 3 KiB at 143 MiB/s |",
        ),
        ("forced:mapped", "| ok | at most 10 B (1.0%) |", "/s | - |"),
        (
            "forced:in_memory",
            "| ok | at most 20 B (2.0%) |",
            "/s | - |",
        ),
        (
            "chosen",
            "| ok | **not evicted** (no fadvise) |",
            "/s | - |",
        ),
    ] {
        assert!(has(role, cold) && has(role, slow), "{role}:\n{report}");
    }
    // A cell killed for memory prints no record: its row says only that it was cold.
    assert!(has("forced:streamed", "| oom | - |"), "{report}");
}

#[test]
fn the_subsets_name_registered_graphs_and_calibration_is_disjoint_from_validation() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/matrix.toml");
    let text = std::fs::read_to_string(path).expect("matrix.toml");
    let matrix: toml::Value = toml::from_str(&text).expect("TOML");
    let registry = Registry::embedded().expect("registry");
    let shapes: BTreeSet<&str> = matrix["shape"]
        .as_array()
        .expect("shapes")
        .iter()
        .map(|s| s["name"].as_str().expect("name"))
        .collect();
    let mut graphs = BTreeMap::new();
    for s in matrix["subset"].as_array().expect("subsets") {
        let name = s["name"].as_str().expect("name");
        let names: BTreeSet<&str> = s["graphs"]
            .as_array()
            .expect("graphs")
            .iter()
            .map(|g| g.as_str().expect("graph"))
            .collect();
        if s.get("unavailable").is_none() {
            for g in &names {
                assert!(
                    registry.get(g).is_some(),
                    "{name}: {g} is not in the registry"
                );
            }
        }
        for sh in s["shapes"].as_array().expect("shapes") {
            assert!(
                shapes.contains(sh.as_str().expect("shape")),
                "{name}: no shape {sh}"
            );
        }
        assert!(
            ["grid", "thresholds"]
                .contains(&s.get("kind").map_or("grid", |k| k.as_str().expect("kind")))
        );
        for (shape, only) in s
            .get("shape_graphs")
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
        {
            assert!(shapes.contains(shape.as_str()), "{name}: no shape {shape}");
            for g in only.as_array().expect("graphs") {
                assert!(
                    names.contains(g.as_str().expect("graph")),
                    "{name}: {shape} names {g}, not in the subset"
                );
            }
        }
        for op in s["ops"].as_array().expect("ops") {
            assert!(
                [
                    "pagerank",
                    "wcc",
                    "kcore",
                    "degrees",
                    "communities",
                    "build"
                ]
                .contains(&op.as_str().expect("op"))
            );
        }
        graphs.insert(name, names);
    }
    assert!(graphs["calibration"].is_disjoint(&graphs["validation"]));
    let listed = Matrix::parse(&text).expect("the known entries and the systems");
    for k in &listed.known {
        assert!(
            k.graphs
                .iter()
                .all(|g| graphs.values().any(|names| names.contains(g.as_str()))),
            "{k:?}: a graph outside the subsets"
        );
        assert!(k.issue.starts_with('#'), "{k:?}: name the issue");
    }
    // The last row of P-21 holds every system: each cell belongs to a row.
    assert!(listed.systems.last().is_some_and(|s| s
        == &everygraph_bench::matrix::report::System {
            row: s.row.clone(),
            ..Default::default()
        }));
    for (g, recipe) in matrix["graphs"].as_table().expect("graphs") {
        assert!(
            registry.get(g).is_some(),
            "[graphs.{g}] is not in the registry"
        );
        for key in recipe.as_table().expect("a recipe").keys() {
            assert!(
                ["ingest", "convert", "unbuilt", "counts"].contains(&key.as_str()),
                "[graphs.{g}] {key}"
            );
        }
        if let Some(counts) = recipe.get("counts") {
            let counts = counts.as_table().expect("counts");
            let of = |key: &str| counts[key].as_integer().expect("a count");
            assert_eq!(counts.len(), 3, "[graphs.{g}] nodes, edges and pairs");
            assert!(of("nodes") > 0, "[graphs.{g}]");
            assert!((1..=of("edges")).contains(&of("pairs")), "[graphs.{g}]");
        }
    }
    let families = |set: &BTreeSet<&str>| -> BTreeSet<String> {
        set.iter()
            .filter_map(|g| registry.get(g))
            .map(|d| d.family.as_str().to_owned())
            .collect()
    };
    assert!(
        families(&graphs["runner"]).len() >= 8,
        "{:?}",
        families(&graphs["runner"])
    );
}
