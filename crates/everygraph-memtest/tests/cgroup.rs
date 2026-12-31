// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The no-OOM promise as the kernel sees it (issue #866): each operation runs in a child
//! process inside `systemd-run --user --scope -p MemoryMax=budget -p MemorySwapMax=0`,
//! with its buffers from the page backend and its ledger the budget less the reserve, as
//! the command line runs it (`docs/ux-contract.md` P-21). The scope also holds the
//! input's own arrays, which the test keeps beside the operation as a host program would.
//! Each run must complete or refuse, never be killed, and at every moment its anonymous
//! memory beyond its ledger and the freed blocks that the page backend keeps, which its
//! root counts as held, must stay within the reserve's fixed part. Every record is
//! printed with its verdict (`verdict=pass` or `verdict=fail`), a killed child's
//! included, and appended to the file `EVERYGRAPH_MEMTEST_RECORDS` names when it is set.
//!
//! Where `systemd-run --user` does not work (no systemd user session) the tests fail,
//! unless `EVERYGRAPH_MEMTEST_NO_CGROUP=1` skips them. The pull-request set is one graph
//! at three budgets; `--ignored` runs the nightly matrix.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]
// Byte counts and budgets as fractions of them: positive, far below 2^53.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#![expect(clippy::print_stderr, reason = "the records are the tests' report")]

use std::alloc::System;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use everygraph_core::{
    Budget, Claim, FileBytes, Memory, NodeArray, PROCESS_RESERVE, ledger_within, reserve,
};
use everygraph_engine::planner;
use everygraph_memtest::cgroup::{self, Record};
use everygraph_memtest::graphs::{FAMILIES, Recipe};
use everygraph_memtest::ops::{INGESTS, Input, Op, known, ops};

/// The allocator of the command line and of the Python module, which counts what the
/// process holds beyond its ledger.
#[global_allocator]
static HEAP: everygraph_io::Heap = everygraph_io::Heap;

/// Whether `r`, a run of `op` on `input` within `budget`, breaks the promise.
///
/// Two of its checks compare with the reserve's part outside the terms that grow with the
/// graph (`docs/ux-contract.md` P-21), as the memory model bounds the process's own memory
/// beyond the ledger (ADR 0035, decision 5): the anonymous memory that nothing counts
/// ([`Record::gap`]: thread stacks, what the system allocator keeps, any holder outside
/// the allocator), and the bytes the allocator counted beyond the ledger, less the input
/// that the test keeps beside the operation. A known finding adds its own bounds
/// ([`Known`](everygraph_memtest::ops::Known)). The first check has a limit: bytes
/// reserved or kept, and not resident, hide as many of a holder outside the allocator.
///
/// The written pages not yet on the drive are counted, under a limit. With no limit the
/// room is unbounded, and a file that ends leaves the count without a writeback: nothing
/// is written back and nothing waits (ADR 0031, "Written pages").
fn breaks(op: Op, input: &Input, budget: Option<u64>, r: &Record) -> bool {
    let fixed = reserve(op.threads().get(), FileBytes::NONE, 0);
    let (gap, untracked) = known(op).map_or((0, 0), |k| (k.bound, k.untracked));
    !matches!(r.outcome.as_str(), "done" | "refused")
        || r.oom_kill > 0
        || u64::try_from(r.gap).unwrap_or(0) > fixed + gap
        || r.untracked.saturating_sub(input.heap_bytes()) > fixed + untracked
        || budget.is_some() && r.uncounted_peak > uncounted_allowed(op.threads().get())
}

/// Most bytes written and not yet on the drive, as the kernel counts them, beyond the
/// process's own count ([`Record::uncounted_peak`]), for an operation on `threads`
/// threads. The root budget holds the count within the room beside its ledger
/// (`everygraph-io`, `tests/written.rs`). The figure may pass the count by:
///
/// - a write per thread between the write and its count (`everygraph_io::WRITE_PIECE`);
/// - what `memory.stat` lags: the kernel adds a processor's page updates to the group
///   once they reach `MEMCG_CHARGE_BATCH` (64), and a read flushes them only once more
///   than 64 per online processor are added (`memcg_rstat_updated`,
///   `memcg_vmstats_needs_flush` in `mm/memcontrol.c`, Linux 6.8 to 7.0), so up to
///   2 × 64 pages per online processor. A read of `cpu.stat` flushes them;
/// - whole pages for counted bytes (a part page at each end of what a file holds since
///   its writeback), and the job's lock files that no sink writes: about 5 pages, 16
///   here.
fn uncounted_allowed(threads: usize) -> u64 {
    // The page of x86_64, where the suite runs.
    const PAGE: u64 = 4 << 10;
    (threads * everygraph_io::WRITE_PIECE) as u64 + online_cpus() * 2 * 64 * PAGE + 16 * PAGE
}

/// The online processors (`num_online_cpus()`), from `/sys/devices/system/cpu/online`
/// ("0-3,6"); not `available_parallelism`, which follows the affinity of the process.
fn online_cpus() -> u64 {
    let online = std::fs::read_to_string("/sys/devices/system/cpu/online")
        .expect("/sys/devices/system/cpu/online");
    online
        .trim()
        .split(',')
        .map(|range| {
            let mut ends = range
                .split('-')
                .map(|n| n.parse::<u64>().expect("a processor"));
            let first = ends.next().expect("a processor");
            ends.next().unwrap_or(first) - first + 1
        })
        .sum()
}

/// The scope of an unlimited run.
const UNLIMITED_SCOPE: u64 = 4 << 30;

/// The test the parent starts again in the child.
const CHILD: &str = "child";

/// Runs what the parent asked for, in a child; does nothing in the parent.
#[test]
fn child() {
    cgroup::child();
}

fn record(op: Op, recipe: &Recipe, budget: Option<u64>, r: &Record, pass: bool) {
    let line = format!(
        "{} {} n={} budget={} verdict={} outcome={} ledger_peak={} anon_peak={} gap={} \
         kept_peak={} memory_peak={} pagetables={} slab_reclaimable={} kernel_peak={} shmem={} \
         oom_kill={} untracked={} unsynced_peak={} uncounted_peak={}",
        op.name(),
        recipe.name.replace(' ', "-"),
        recipe.n,
        budget.map_or_else(|| "unlimited".into(), |b| b.to_string()),
        if pass { "pass" } else { "fail" },
        r.outcome,
        r.ledger_peak,
        r.anon_peak - r.anon_before,
        r.gap,
        r.kept_peak,
        r.memory_peak,
        r.pagetables_peak.saturating_sub(r.pagetables_before),
        r.slab_reclaimable_peak
            .saturating_sub(r.slab_reclaimable_before),
        r.kernel_peak,
        r.shmem,
        r.oom_kill,
        r.untracked,
        r.unsynced_peak,
        r.uncounted_peak
    );
    eprintln!("{line}");
    if let Some(path) = std::env::var_os("EVERYGRAPH_MEMTEST_RECORDS") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("the records file");
        writeln!(file, "{line}").expect("a record written");
    }
}

/// Runs `op` on `input` with no limit, at each budget in `budgets` (the reserve and
/// fractions of the ledger's peak without a limit) and at the absolute `extra` budgets;
/// returns the failures, and the budget and the outcome of each run in that order.
fn matrix(
    op: Op,
    recipe: &Recipe,
    input: &Input,
    fractions: &[f64],
    extra: &[u64],
) -> (Vec<String>, Vec<(Option<u64>, String)>) {
    let mut failures = Vec::new();
    let mut outcomes = Vec::new();
    let mut one = |budget: Option<u64>| {
        let scope = budget.map_or(UNLIMITED_SCOPE, |b| b + input.heap_bytes());
        let (r, output) = cgroup::run(CHILD, op, &input.dir, budget, scope, 0);
        let printed = output.is_none();
        let failure = if let Some(output) = output {
            Some(output)
        } else if !r.measured() {
            Some(format!("{} at {budget:?}: not measured: {r:?}", op.name()))
        } else if breaks(op, input, budget, &r) {
            Some(format!("{} at {budget:?}: {r:?}", op.name()))
        } else {
            None
        };
        record(op, recipe, budget, &r, failure.is_none());
        failures.extend(failure);
        outcomes.push((budget, r.outcome.clone()));
        // A child that printed no record has no peaks to place the next budgets by.
        printed.then_some(r)
    };
    let Some(unlimited) = one(None).filter(|_| op.budgeted()) else {
        return (failures, outcomes);
    };
    let peak = unlimited.ledger_peak.max(1);
    for &f in fractions {
        one(Some(input.budget_for((peak as f64 * f) as u64, op)));
    }
    for &b in extra {
        one(Some(b));
    }
    (failures, outcomes)
}

/// A child that the kernel kills before it prints its record still has one: the parent
/// writes it from the exit status and `memory.events`.
#[test]
fn a_killed_child_has_a_record() {
    if !cgroup::required() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("everygraph-memtest-killed-{}", std::process::id()));
    let input = Input::prepare(&FAMILIES[0].at(1 << 10), &dir);
    // Less than the test binary needs to start.
    let (r, output) = cgroup::run(CHILD, ops()[0], &input.dir, None, 1 << 20, 0);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(r.outcome, "killed", "{output:?}");
    assert!(r.oom_kill > 0, "{r:?}");
    assert!(output.is_some_and(|o| o.contains("SIGKILL")));
}

/// Memory that nothing counts fails a run whatever the page backend keeps beside it:
/// 64 bytes a node from the system allocator, taken once the kept blocks reach as many.
/// The same run without the holder passes.
#[test]
fn a_holder_that_nothing_counts_breaks_the_promise_beside_larger_kept_blocks() {
    if !cgroup::required() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("everygraph-memtest-holder-{}", std::process::id()));
    let input = Input::prepare(&FAMILIES[1].at(1 << 19), &dir);
    let op = Op::named("components strong on directed/mapped").expect("strong components");
    let holder = 64 * input.nodes as usize;
    let [clean, held] = [0, holder]
        .map(|holder| cgroup::run(CHILD, op, &input.dir, None, UNLIMITED_SCOPE, holder).0);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(clean.kept_peak > holder as u64, "{clean:?}");
    assert!(!breaks(op, &input, None, &clean), "{clean:?}");
    assert!(breaks(op, &input, None, &held), "{held:?}");
}

/// Set in the child of [`the_page_tables_of_kept_blocks_stay_within_the_budget`].
const KEPT: &str = "EVERYGRAPH_MEMTEST_KEPT";

/// The page tables of the freed blocks that the page backend keeps stay within the
/// budget. A process holds the fixed part of its reserve but 1 MiB, in memory that nothing
/// counts. A call fills its ledger with arrays and ends: its blocks are kept. A second call
/// fills arrays each a little larger than any of them, so it reuses none, and the kept
/// blocks have all that the budget leaves: 1 GiB with the second call's arrays, whose
/// reserve has page tables for those arrays alone. The kernel judges: the hard limit is
/// the budget. When the page tables of the kept blocks are not counted, 1.7 MiB of them
/// pass it, and it kills the process.
#[test]
fn the_page_tables_of_kept_blocks_stay_within_the_budget() {
    // What one page of page tables maps: blocks of whole regions leave no table part empty.
    // With pages of 16 or 64 KiB the tables are far smaller, and this passes without them.
    const REGION: u64 = 2 << 20;
    const FIRST: u64 = 8 * REGION;
    const SECOND: u64 = 9 * REGION;
    const ARRAYS: usize = 8;
    let second = ARRAYS as u64 * SECOND;
    let budget = 512 * REGION + reserve(1, FileBytes::NONE, second);
    if std::env::var_os(KEPT).is_none() {
        if cgroup::required() {
            let test = "the_page_tables_of_kept_blocks_stay_within_the_budget";
            let out = cgroup::scoped(test, budget, &[(KEPT, "1")]);
            assert!(out.status.success(), "within {budget} bytes: {out:?}");
        }
        return;
    }
    on_one_cpu();
    let root = planner::process_ledger(budget, everygraph_io::PAGES).expect("the reserve");
    let fixed = reserve(1, FileBytes::NONE, 0);
    let mut outside: Vec<u8, _> = Vec::new_in(System);
    outside.resize((fixed - (1 << 20) - own_bytes()) as usize, 1);
    // A call as the planner admits it and ends it.
    let call = |ledger: u64, arrays: &[u64]| {
        let reserve = reserve(1, FileBytes::NONE, ledger) - PROCESS_RESERVE;
        let run = Budget::within(&root, ledger, Claim { ledger, reserve }).expect("the claim");
        let run = Arc::new(run);
        let memory = Memory::from(Arc::clone(&run));
        let array = |&bytes: &u64| {
            NodeArray::try_from_fn(&memory, "an array", bytes as usize / 8, |i| i as u64)
        };
        let filled: Result<Vec<_>, _> = arrays.iter().map(array).collect();
        run.settle(0);
        drop(filled.expect("the ledger holds the arrays"));
    };
    let ledger = ledger_within(budget, 1, FileBytes::NONE);
    let mut all = vec![FIRST; (ledger / FIRST) as usize];
    all.push(ledger % FIRST / REGION * REGION);
    call(ledger, &all);
    assert!(everygraph_io::kept_blocks() > ledger - REGION);
    call(second, &[SECOND; ARRAYS]);
    drop(std::hint::black_box(outside));
}

/// The variable that makes a test of [`read_once_with_what_is_missing`] the run in the scope,
/// on the graphs of the directory that it names.
const AGAIN: &str = "EVERYGRAPH_MEMTEST_AGAIN";

/// The promise of a plan whose edges do not fit beside its run (`docs/ux-contract.md` P-23),
/// for a run that reads the lists of its file in no order: k-core.
///
/// It fails when the plan counts what is free from the budget, leaves the run's own memory out
/// of it, names less than is missing, or names what a second reading of the same memory finds.
#[test]
fn with_the_memory_that_the_plan_names_the_edges_are_read_once() {
    read_once_with_what_is_missing(
        "with_the_memory_that_the_plan_names_the_edges_are_read_once",
        Op::named("kcore on undirected/mapped").expect("k-core on the map"),
        256,
    );
}

/// The same for a run that reads one direction of a directed graph, half of its edges:
/// `PageRank` follows the in-lists alone.
///
/// It fails when the plan counts the lists that no pass reads.
#[test]
fn the_edges_that_the_plan_names_are_those_of_the_lists_that_the_run_reads() {
    let op = Op::named("pagerank on undirected/mapped").expect("PageRank on the map");
    read_once_with_what_is_missing(
        "the_edges_that_the_plan_names_are_those_of_the_lists_that_the_run_reads",
        op.on_directed(),
        512,
    );
}

/// What `test` shows of `op`, as the disk sees it: `op` on the memory map of a graph of 65 536
/// nodes with `drawn` drawn edges for each, under a hard limit that leaves room for a part of
/// the lists it reads. Its plan says that it reads the file again, and it reads several times the edges.
/// Under the same limit and what the plan said is missing, the plan says nothing and the run
/// reads the edges that the plan named once, and nothing else but the small rest of the file.
/// The bytes are those that the process read from the disk, and no page of the file is in
/// memory before a run.
fn read_once_with_what_is_missing(test: &str, op: Op, drawn: u32) {
    if let Some(dir) = std::env::var_os(AGAIN) {
        on_one_cpu();
        let input = Input::reopen(Path::new(&dir));
        let before = everygraph_io::disk_read().expect("/proc/self/io");
        let ledger = op.declared_minimum(&input).expect("a declared call");
        let again = op
            .run_here(&input, ledger)
            .map_or([0; 2], |a| [a.edges, a.missing]);
        let read = everygraph_io::disk_read().expect("/proc/self/io") - before;
        #[expect(clippy::print_stdout, reason = "the parent reads the figures here")]
        {
            println!("figures {} {} {read}", again[0], again[1]);
        }
        return;
    }
    if !cgroup::required() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("everygraph-memtest-{test}-{}", std::process::id()));
    let recipe = Recipe {
        degree16: 16 * drawn,
        ..FAMILIES[0].at(1 << 16)
    };
    let input = Input::prepare(&recipe, &dir);
    let ledger = op.declared_minimum(&input).expect("a declared call");
    // The scope holds the input's own arrays beside the run.
    let room = input.budget_for(ledger, op) + input.heap_bytes();
    let graph = dir.join(input.file_name(op));
    drop(input);
    let bytes = std::fs::metadata(&graph).expect("the graph").len();
    let run = |limit: u64| {
        // Only pages that are on the disk can be dropped (`posix_fadvise(2)`), and coreutils
        // drops those of a whole file so.
        let file = std::fs::File::open(&graph).expect("the graph");
        file.sync_all().expect("the graph on the disk");
        let dropped = std::process::Command::new("dd")
            .args(["iflag=nocache", "count=0", "status=none"])
            .arg(format!("if={}", graph.display()))
            .status();
        assert!(dropped.expect("dd").success());
        let out = cgroup::scoped(test, limit, &[(AGAIN, dir.to_str().expect("a path"))]);
        let said = String::from_utf8_lossy(&out.stdout);
        let figures = said.split_once("figures ").map(|(_, f)| f.lines().next());
        let figures = figures
            .flatten()
            .unwrap_or_else(|| panic!("{limit}: {out:?}"));
        let mut figures = figures
            .split(' ')
            .map(|f| f.parse::<u64>().expect("a figure"));
        std::array::from_fn(|_| figures.next().expect("three figures"))
    };
    let [edges, missing, again] = run(room + bytes / 8);
    // What the plan named, and no more: a limit is a number of whole pages.
    let [_, none, once] = run((room + bytes / 8 + missing).next_multiple_of(4096));
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("edges {edges} of {bytes}, missing {missing}: read {again}, then {once}");
    // An eighth of the file is free, and the plan names at most 16 MiB more than is missing.
    let most = edges + (16 << 20);
    assert!(0 < missing && missing < most, "{missing} of {edges}");
    assert_eq!(none, 0, "with {missing} more, {none} are missing");
    assert!(again > 2 * edges, "{again} of {edges} read");
    let rest = edges / 4;
    assert!(once.abs_diff(edges) < rest, "{once} read, {edges} named");
}

/// Keeps the calling thread on one processor. The kernel charges a control group in
/// batches of up to 64 pages for each processor that the group ran on
/// (`MEMCG_CHARGE_BATCH`), and may kill before it takes back what is left of them: 5 MB
/// on 32 processors (exploratory).
fn on_one_cpu() {
    let status = std::fs::read_to_string("/proc/thread-self/status").expect("the thread");
    let field = |name| status.lines().find_map(|l| l.strip_prefix(name));
    let allowed = field("Cpus_allowed_list:").expect("the processors").trim();
    let first = allowed.split([',', '-']).next().expect("a processor");
    let thread = field("Pid:").expect("the thread's number").trim();
    let pinned = std::process::Command::new("taskset")
        .args(["-cp", first, thread])
        .output();
    assert!(pinned.expect("taskset").status.success());
}

/// What the process's control group holds of memory that the kernel cannot drop: its
/// anonymous memory and the kernel's. A read of `cpu.stat` flushes the counters first.
fn own_bytes() -> u64 {
    let group = everygraph_io::own_group().expect("a cgroup v2 membership");
    let _ = std::fs::read(group.join("cpu.stat")).expect("cpu.stat");
    let reading = everygraph_io::Reading::of(&group).expect("a reading");
    reading.anon + reading.kernel
}

#[test]
fn the_process_stays_within_its_budget() {
    if !cgroup::required() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("everygraph-memtest-cgroup-{}", std::process::id()));
    let recipe = FAMILIES[0].at(1 << 14);
    let input = Input::prepare(&recipe, &dir);
    let failures: Vec<String> = ops()
        .into_iter()
        .flat_map(|op| matrix(op, &recipe, &input, &[0.5, 1.0, 2.0], &[]).0)
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A dictionary of integer identifiers whose budget holds one worker and little more is
/// refused, not killed: 2^21 nodes, named 16.8 million times, in ledgers that hold one
/// worker and not the bitmap of the identifiers beside it. The identifiers are read
/// again there and counted. With one identifier the bitmap cannot hold, 5,000,000,000,
/// in the first row or in the last, the same ledgers collect the hashed form: its
/// worker spills its table once for each 1,024 identifiers read. The scratch files of
/// the runs are as many as the workers, not as the identifiers read: the system holds
/// memory for each open file that no ledger counts, and that many files as runs pass
/// the reserve.
#[test]
fn a_dictionary_at_one_worker_of_a_large_input_stays_within_its_budget() {
    if !cgroup::required() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("everygraph-memtest-bitmap-{}", std::process::id()));
    let recipe = FAMILIES[0].at(1 << 21);
    let input = Input::prepare(&recipe, &dir);
    let (mut failures, outcomes) = matrix(Op::Dictionary, &recipe, &input, &[0.62, 0.7, 0.85], &[]);
    let ledgers: Vec<u64> = outcomes
        .iter()
        .filter_map(|(budget, _)| Some(input.ledger_within((*budget)?, Op::Dictionary)))
        .collect();
    let mut outcomes = vec![outcomes];
    let far = b"5000000000\t0\n";
    let rows = recipe.text();
    for (name, text) in [
        ("random, far first", [&far[..], &rows].concat()),
        ("random, far last", [&rows, &far[..]].concat()),
    ] {
        let input = Input::of_text(&text, &dir);
        let recipe = Recipe { name, ..recipe };
        let budgets: Vec<u64> = ledgers
            .iter()
            .map(|&ledger| input.budget_for(ledger, Op::Dictionary))
            .collect();
        let (failed, outcome) = matrix(Op::Dictionary, &recipe, &input, &[], &budgets);
        failures.extend(failed);
        outcomes.push(outcome);
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{failures:#?}");
    for outcomes in outcomes {
        let outcomes: Vec<&str> = outcomes.iter().map(|(_, outcome)| &**outcome).collect();
        assert_eq!(outcomes, ["done", "refused", "refused", "refused"]);
    }
}

/// What a process that ingests on one thread has beside its ledger, of the reserve for it: 1.5 MB of
/// heap, its stacks and its pages. The rest of the reserve would hide a holder that nothing counts.
const OWN: u64 = 4 << 20;

/// The file or folder that a child ingests, and its budget.
const INPUT: &str = "EVERYGRAPH_MEMTEST_INPUT";
const INPUT_BUDGET: &str = "EVERYGRAPH_MEMTEST_INPUT_BUDGET";

/// Writes the Parquet file `path`, whose columns `schema` are integers: a row group for each of
/// `rows`.
fn parquet_file(path: &Path, schema: &str, rows: impl IntoIterator<Item = Vec<u32>>) {
    use parquet::data_type::Int32Type;
    use parquet::file::writer::SerializedFileWriter;

    let schema = Arc::new(parquet::schema::parser::parse_message_type(schema).expect("a schema"));
    let path = std::fs::File::create(path).expect("a file");
    let mut writer =
        SerializedFileWriter::new(path, schema, Arc::default()).expect("a Parquet file");
    for row in rows {
        let mut group = writer.next_row_group().expect("a row group");
        for value in row {
            let mut column = group.next_column().expect("a column").expect("one is left");
            let value = [value.cast_signed()];
            (column.typed::<Int32Type>().write_batch(&value, None, None)).expect("a value");
            column.close().expect("a column");
        }
        group.close().expect("a row group");
    }
    writer.close().expect("a Parquet file");
}

/// Ingests the file or folder `input` within `budget` bytes on one thread, for the allocator's
/// count is loose by 128 KiB for each, and the graph in a pool of its own, as the command line
/// does; `Err` is the least budget that its refusal names. Beside its ledger it allocates [`OWN`]
/// at the most.
fn ingest(input: &Path, budget: u64) -> Result<(), u64> {
    use everygraph_core::{par, untracked};
    use everygraph_engine::planner::{Origin, Refusal, Request};
    use everygraph_format::container::Provenance;
    use everygraph_host::build::{self, Asked, PrepareError};
    use everygraph_ingest::build::{BuildError, Silent};
    use everygraph_ingest::native::{Job, Output};

    let named = |refusal: &Refusal| {
        let ways = refusal.ways_forward.iter();
        ways.filter_map(|way| way.needs_bytes).min().expect("a way")
    };
    let dir = match input.is_dir() {
        true => input,
        false => input.parent().expect("a folder"),
    };
    let one = std::num::NonZeroUsize::MIN;
    // Its limit in the child is below the budget.
    let machine = planner::Machine {
        memory: None,
        ..everygraph_host::machine(None)
    };
    let limited = |bytes| Arc::new(Budget::new(bytes).with_pages(everygraph_io::PAGES));
    let untracked = untracked::Measure::start();
    let opening = limited(build::opening(budget));
    let memory = Memory::from(Arc::clone(&opening));
    let asked = Asked {
        path: input.to_path_buf(),
        ..Asked::default()
    };
    let from = (budget, Origin::Argument);
    let opened = par::with_threads(one, || {
        let input = build::prepare(&asked, &memory)?;
        let (sample, _) = input.sample(&memory, &Silent).expect("a sample");
        Ok((input, sample))
    });
    let (mut input, sample) = opened.expect("a pool").map_err(|e| match e {
        PrepareError::Read(BuildError::Budget(e)) => {
            named(&build::not_opened(&e, &opening, from, None, machine.memory))
        }
        e => panic!("{e:?}"),
    })?;
    let request = Request {
        memory: Some(from),
        threads: Some((one, Origin::Argument)),
        ..Request::default()
    };
    let plan = build::plan(sample, input.options(one), &machine, &request).expect("a plan");
    if let Some(refusal) = plan.refusal() {
        return Err(named(refusal));
    }
    let root = limited(ledger_within(budget, 0, FileBytes::NONE));
    let admitted = input.admit(&plan, &root).expect("its plan fits");
    let out = dir.join("graph.eg");
    let job = Job::open(dir, &input.spec("memory".into()), &Silent).expect("a job");
    let memory = Memory::from(Arc::clone(&admitted.budget));
    let checkpoint = planner::Checkpoint::new(&admitted.plan, &admitted.budget, &Silent);
    let built = par::with_threads(one, || {
        let (plan, record) = (&admitted.plan, Provenance::default());
        let out = Output::File(&out);
        input.write(plan, &memory, &job, out, record, &checkpoint, &|| true)
    });
    if let Some(refusal) = checkpoint.refusal() {
        let _ = job.fail(false);
        return Err(named(refusal));
    }
    built.expect("a pool").expect("a graph");
    let beyond = untracked.peak().expect("an allocator that counts");
    assert!(beyond <= OWN, "{beyond} B beyond the ledger");
    Ok(())
}

/// An ingest completes within the budget that it names, less what the reserve has beyond [`OWN`]:
/// of a table of 180,000 row groups in six files, of which it holds what is in its ledger, and the
/// allocator keeps nothing of what it held for one; and of one whose columns have names of 10 MB in
/// all; and of a text whose header has 400,000 names of one letter. The source of truth is the
/// control group, which kills a process that takes more. A list
/// with an element for each row group that no budget has breaks it, also between the opening and
/// the build; so do lists of their own for each row group in the walk of the footers, which the
/// allocator keeps once they are freed; so does a copy of the names, and a short name that is
/// counted for its letters, and not for the block that the allocator gives it.
#[test]
fn a_table_is_ingested_within_the_budget_that_it_names() {
    if !cgroup::required() {
        return;
    }
    let dir = |name: &str| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("everygraph-memtest-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    };
    let [groups, names, header] = ["row-groups", "names", "header"].map(dir);
    for file in 0..6 {
        let edges = file * 30_000..(file + 1) * 30_000;
        parquet_file(
            &groups.join(format!("{file}.parquet")),
            "message m { required int32 source; required int32 target; }",
            edges.map(|edge: u32| vec![edge, edge.wrapping_mul(7919) % 180_000]),
        );
    }
    let name = "c".repeat(5_000);
    let columns = (0..2_000).map(|i| format!("required int32 {name}{i}; "));
    parquet_file(
        &names.join("0.parquet"),
        &format!("message m {{ {} }}", columns.collect::<String>()),
        [(0..2_000).collect()],
    );
    let letters = |of: &str| format!(",{of}").repeat(400_000);
    let table = header.join("table.csv");
    let row = format!("1,2{}\n", letters("3")).repeat(2);
    std::fs::write(&table, format!("from,to{}\n{row}", letters("a"))).expect("a text");
    for (input, dir) in [(&groups, &groups), (&names, &names), (&table, &header)] {
        let mut budget = 1;
        while let Err(named) = ingest(input, budget) {
            assert!(named > budget, "{budget} B names {named} B");
            budget = named;
        }
        let [path, bytes] = [input.display().to_string(), budget.to_string()];
        let env = [(INPUT, &path[..]), (INPUT_BUDGET, &bytes)];
        let limit = budget - PROCESS_RESERVE + OWN;
        let child = cgroup::scoped("a_child_ingests", limit, &env);
        let _ = std::fs::remove_dir_all(dir);
        eprintln!("a budget of {budget} B in {limit} B: {}", child.status);
        let output = String::from_utf8_lossy(&child.stderr);
        assert!(child.status.success(), "{budget} B in {limit} B: {output}");
    }
}

/// Does nothing in the parent.
#[test]
fn a_child_ingests() {
    if let (Ok(input), Ok(budget)) = (std::env::var(INPUT), std::env::var(INPUT_BUDGET)) {
        on_one_cpu();
        let budget = budget.parse().expect("bytes");
        assert_eq!(ingest(Path::new(&input), budget), Ok(()));
    }
}

/// The nightly matrix: larger graphs of four families, budgets across each operation's
/// peak and the fixed budgets of issue #866 from 0.5 to 8 GiB, and the ingest of text
/// identifiers at 1 to 16 threads, directed too ([`INGESTS`]).
#[test]
#[ignore = "an hour, gigabytes: cargo test --release -p everygraph-memtest --test cgroup -- --ignored"]
fn the_process_stays_within_its_budget_nightly() {
    if !cgroup::required() {
        return;
    }
    const GIB: u64 = 1 << 30;
    let fixed = [GIB / 2, GIB, 2 * GIB, 4 * GIB, 8 * GIB];
    let mut failures = Vec::new();
    for recipe in [
        FAMILIES[0].at(1 << 22),
        FAMILIES[1].at(1 << 21),
        FAMILIES[3].at(1 << 20),
        FAMILIES[7].at(1 << 20),
    ] {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("everygraph-memtest-cgroup-{}", std::process::id()));
        let input = Input::prepare(&recipe, &dir);
        // Text identifiers make the largest blocks in flight, one per thread, and the
        // most small blocks to free.
        let more = recipe.text.then_some(INGESTS);
        for op in ops().into_iter().chain(more.into_iter().flatten()) {
            let (failed, _) = matrix(
                op,
                &recipe,
                &input,
                &[0.25, 0.5, 0.9, 1.0, 1.1, 2.0],
                &fixed,
            );
            failures.extend(failed);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
