// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The no-OOM promise in process: for every operation, under the counting allocator,
//!
//! - the heap held beyond the ledger does not grow with the graph (a slope test over
//!   sizes, on every family of generated graphs, and over the graphs a search finds);
//! - at every budget, swept across the smallest one that completes, a run completes
//!   within its budget or ends in a typed refusal that gives everything back;
//! - with the k-th reservation refused, for every k, the same.
//!
//! The sizes here keep the pull-request run to a minute or two; `--ignored` runs the
//! nightly sizes and a longer search.

#![forbid(unsafe_code)]
// Byte counts and budgets as fractions of them: positive, far below 2^53.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#![expect(
    clippy::print_stderr,
    reason = "the measured values are the tests' report"
)]

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_core::{MemoryAccountant as _, par};

use everygraph_memtest::counting::Counting;
use everygraph_memtest::graphs::{FAMILIES, Recipe, SPARSE_PATH};
use everygraph_memtest::ops::{Input, Known, Op, Regime, known, ops};
use everygraph_memtest::probe::{
    Boundary, Declared, Outcome, Run, alone, measure, refuse_each, top_slope, warm_up,
};
use everygraph_memtest::search::{climb, growth};

#[global_allocator]
static HEAP: Counting = Counting;

/// Nodes of the slope test: they straddle the edge-map's chunks (2^16 entries) and the
/// smallest reduction blocks (64 nodes up to 2^18 nodes).
const SIZES: [u32; 3] = [1 << 12, 1 << 14, 1 << 16];

/// Most untracked bytes per node. One `u32` per node is 4; the operations hold below 0.6
/// (O(max degree) and O(n / 256) buffers).
const SLOPE_LIMIT: f64 = 1.0;

/// Most untracked bytes of any run: an ingest's, outside its known phases, is the
/// largest (up to about 370 KB on `sparse text ids` at 2^12 nodes).
const UNTRACKED_LIMIT: u64 = 512 << 10;

/// Most heap a refusal below the declared minimum may allocate beside what tells the
/// operation what it needs ([`Op::opened`]): before any work, nothing grows with the input.
/// The most is that of a refused count of triangles, whose ways forward are many (about 36 KB).
const REFUSAL_LIMIT: u64 = 48 << 10;

/// Most heap a finished run may leave above its start, beside that of its pools
/// ([`Op::pools`]).
const LEFT_LIMIT: u64 = 64 << 10;

/// A directory of its own, removed on drop, on the build directory's disk: `/tmp` may be
/// held in memory (tmpfs), where scratch files are memory too.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("everygraph-memtest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The slope test of `ops` on `recipes` at `sizes`, each run at a tight budget; returns
/// the failures. A known finding's phases are left out, and on the first family must
/// still hold what the test fails on (heap that grows, or more than [`UNTRACKED_LIMIT`]),
/// so that the entry goes with the fix.
fn slopes(ops: &[Op], recipes: &[Recipe], sizes: &[u32], dir: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    for recipe in recipes {
        for (&op, g) in ops.iter().zip(growth(ops, recipe, sizes, dir)) {
            eprintln!(
                "{:>18} {:>20}: {:7.3} B/node, untracked {:?} B at budgets {:?}; at the largest size by phase {:?}",
                recipe.name,
                op.name(),
                top_slope(&g.points),
                bytes(&g.points),
                g.budgets,
                g.phases
            );
            if let Some(excess) = excess(&g.points) {
                failures.push(format!("{} on {}: {excess}", op.name(), recipe.name));
            }
            let exempts = |k: &&Known| !k.phases.is_empty() && recipe.name == FAMILIES[0].name;
            if let Some(k) = known(op).filter(exempts) {
                let exempt = format!(
                    "{:.3} B/node, {:?} B",
                    top_slope(&g.exempt),
                    bytes(&g.exempt)
                );
                eprintln!(
                    "{:>18} {:>20}: known, {exempt} in {:?}",
                    recipe.name,
                    op.name(),
                    k.phases
                );
                if excess(&g.exempt).is_none() {
                    failures.push(format!(
                        "{} no longer holds untracked heap in {:?} that grows or passes \
                         {UNTRACKED_LIMIT} B ({exempt}): remove them from its entry in \
                         `ops::KNOWN` ({})",
                        op.name(),
                        k.phases,
                        k.why
                    ));
                }
            }
        }
    }
    failures
}

/// What fails the slope test in `points` (nodes, untracked bytes): a slope above
/// [`SLOPE_LIMIT`] or bytes above [`UNTRACKED_LIMIT`].
fn excess(points: &[(f64, f64)]) -> Option<String> {
    let s = top_slope(points);
    let largest = points.iter().map(|p| p.1).fold(0.0, f64::max);
    (s > SLOPE_LIMIT || largest > UNTRACKED_LIMIT as f64)
        .then(|| format!("{s:.3} B/node, {largest} B at most"))
}

fn bytes(points: &[(f64, f64)]) -> Vec<u64> {
    points.iter().map(|p| p.1 as u64).collect()
}

/// Every operation on each family of graphs at [`SIZES`], a test for each family, so that
/// they run at once: `name => family`. The last test fails when a family has none.
macro_rules! slope_tests {
    ($($test:ident => $family:literal),+ $(,)?) => {
        mod untracked_heap_does_not_grow_with_the_graph {
            use super::*;

            $(#[test]
            fn $test() {
                alone(|| {
                    let dir = Dir::new(concat!("slope-", stringify!($test)));
                    let family = FAMILIES.into_iter().find(|f| f.name == $family);
                    let family = family.expect("a family of `FAMILIES`");
                    let failures = slopes(&ops(), &[family], &SIZES, &dir.0);
                    assert!(failures.is_empty(), "{failures:#?}");
                });
            })+

            #[test]
            fn on_every_family() {
                assert_eq!(FAMILIES.map(|f| f.name).as_slice(), [$($family),+]);
            }
        }
    };
}

slope_tests! {
    on_random_graphs => "random",
    on_hubs => "hubs",
    on_a_chain => "chain",
    on_a_path => "path",
    on_small_components => "small components",
    on_repeated_rows => "repeated rows",
    on_isolated_nodes => "isolated nodes",
    on_sparse_text_ids => "sparse text ids",
}

/// The dictionary looks at the first 4,096 identifiers to choose their kind. Below that
/// many, a copy of them would grow with the graph before any reservation: the slope test
/// fails on a graph with fewer identifiers at each of its sizes. The sizes stay below
/// 2^11 identifiers, where the pass that collects the distinct text identifiers holds a
/// step more at these budgets: one step between two sizes is no slope, and
/// [`untracked_heap_does_not_grow_with_the_graph`] checks the larger sizes for one.
#[test]
fn the_dictionary_holds_no_untracked_heap_while_it_chooses_the_kind() {
    alone(|| {
        let dir = Dir::new("kind");
        let failures = slopes(
            &[Op::Dictionary],
            &[
                SPARSE_PATH,
                Recipe {
                    name: "sparse text path",
                    text: true,
                    ..SPARSE_PATH
                },
            ],
            &[1 << 8, 1 << 9, 1 << 10],
            &dir.0,
        );
        assert!(failures.is_empty(), "{failures:#?}");
    });
}

/// One `u32` per node outside any budget, next to the state of WCC, must fail the slope
/// test. It adds 4 bytes per node, less what hides under a reservation whose buffer is not
/// there at that moment, which depends on the threads.
#[test]
fn the_slope_test_catches_the_lab_wcc_state() {
    alone(|| {
        let dir = Dir::new("canary");
        let wcc = Op::named("components on undirected/mapped").expect("components");
        let mut with = Vec::new();
        let mut without = Vec::new();
        for n in SIZES {
            let input = Input::prepare(&FAMILIES[0].at(n), &dir.0.join("input"));
            let canary = measure(None, None, &dir.0.join("scratch"), |memory, scratch| {
                let lab_state = std::hint::black_box(vec![0_u32; input.nodes as usize]);
                let done = wcc.run(&input, memory, scratch);
                drop(lab_state);
                done
            });
            let clean = measure(None, None, &dir.0.join("scratch"), |memory, scratch| {
                wcc.run(&input, memory, scratch)
            });
            with.push((f64::from(input.nodes), canary.untracked() as f64));
            without.push((f64::from(input.nodes), clean.untracked() as f64));
        }
        let (canary, clean) = (top_slope(&with), top_slope(&without));
        eprintln!("WCC with the untracked state: {canary:.3} B/node; without: {clean:.3} B/node");
        assert!(
            canary > SLOPE_LIMIT && canary <= 8.0,
            "the canary shows {canary:.3} B/node"
        );
        assert!(clean <= SLOPE_LIMIT, "WCC alone shows {clean:.3} B/node");
    });
}

/// What a run at a budget may end in: a completion within the budget, or a refusal that
/// gave back every reservation, every file and the heap.
fn check(op: Op, budget: Option<u64>, run: &Run) -> bool {
    let at = format!("{} at budget {budget:?}: {run:?}", op.name());
    let heap_left = u64::try_from(run.heap_left).unwrap_or(0);
    let limit = LEFT_LIMIT + op.pools();
    assert!(
        run.ledger_left == 0 && run.scratch_left == 0 && heap_left <= limit,
        "left something behind: {at}"
    );
    let exempt = known(op).map_or(&[][..], |k| k.phases);
    assert!(
        run.untracked_outside(exempt) <= UNTRACKED_LIMIT,
        "untracked heap: {at}"
    );
    match &run.outcome {
        Outcome::Done => {
            let limit = budget.map_or(u64::MAX, |b| b + op.given_back(b));
            assert!(run.ledger_peak <= limit, "ledger above the budget: {at}");
            true
        }
        Outcome::Refused { .. } => false,
        Outcome::Failed(_) | Outcome::Panicked(_) => panic!("not a typed refusal: {at}"),
    }
}

#[test]
fn every_budget_completes_or_refuses_cleanly() {
    alone(|| {
        let dir = Dir::new("boundary");
        for recipe in [FAMILIES[0], FAMILIES[1]] {
            let input = Input::prepare(&recipe.at(1 << 12), &dir.0.join("input"));
            for op in ops().into_iter().filter(|op| op.budgeted()) {
                budgets_across_the_boundary(op, &input, &dir.0.join("scratch"), recipe.name);
            }
        }
    });
}

fn budgets_across_the_boundary(op: Op, input: &Input, scratch: &Path, graph: &str) {
    let run = |budget: Option<u64>| {
        let r = measure(budget, None, scratch, |memory, scratch| {
            op.run(input, memory, scratch)
        });
        (check(op, budget, &r), r)
    };
    let (done, unlimited) = run(None);
    assert!(done);
    let boundary = Boundary::search(unlimited.ledger_peak, 256, |b| run(Some(b)).0);
    // Near the boundary, which of two concurrent reservations is refused depends on the
    // schedule, so a run can complete at a budget and refuse at a larger one; both are
    // clean, and `check` has seen to that.
    let sweep: Vec<(f64, bool)> = [0.5, 0.9, 0.99, 1.0, 1.01, 1.1, 2.0]
        .into_iter()
        .map(|f| {
            let budget = (boundary.smallest as f64 * f) as u64;
            (f, run(Some(budget)).0)
        })
        .collect();
    eprintln!(
        "{graph:>10} {:>20}: smallest budget {} B, ledger peak unlimited {} B; completes at {:?} of it",
        op.name(),
        boundary.smallest,
        boundary.unlimited_peak,
        sweep
            .iter()
            .filter(|s| s.1)
            .map(|s| s.0)
            .collect::<Vec<_>>()
    );
    assert!(
        sweep.last().is_some_and(|s| s.1),
        "{} refuses twice its smallest budget: {sweep:?}",
        op.name()
    );
    if let Some(declared) = op.declared_minimum(input) {
        let verdict = boundary.against(declared);
        eprintln!(
            "{graph:>10} {:>20}: declared {declared} B: {verdict:?}",
            op.name()
        );
        assert_ne!(
            verdict,
            Declared::TooLow,
            "{}: {declared} B declared, below the {} B it needs",
            op.name(),
            boundary.smallest
        );
        let below = measure(Some(declared / 2), None, scratch, |memory, scratch| {
            op.run(input, memory, scratch)
        });
        assert!(
            matches!(below.outcome, Outcome::Refused(_))
                && below.heap_peak <= REFUSAL_LIMIT + op.opened(input),
            "below the declared minimum: {below:?}"
        );
    }
}

#[test]
fn a_refused_reservation_ends_in_a_typed_error_for_every_k() {
    alone(|| {
        let dir = Dir::new("kth");
        let input = Input::prepare(&FAMILIES[0].at(1 << 10), &dir.0.join("input"));
        for op in ops().into_iter().filter(|op| op.budgeted()) {
            let runs = refuse_each(&dir.0.join("scratch"), |memory, scratch| {
                op.run(&input, memory, scratch)
            });
            let refused = runs.iter().filter(|r| !check(op, None, r)).count();
            eprintln!(
                "{:>20}: {} reservations, {refused} runs refused",
                op.name(),
                runs.len()
            );
            assert!(!runs.is_empty(), "{} reserves nothing", op.name());
        }
    });
}

/// The families themselves are measured by the slope test; the pull-request search only
/// measures what it makes of them.
#[test]
fn a_search_finds_no_graph_where_untracked_heap_grows() {
    alone(|| {
        let dir = Dir::new("search");
        search(&SIZES, false, 4, &dir.0);
    });
}

/// The search leaves out the operations with a known finding. A thread that made no
/// reservation has its bytes put in the phase of the last reservation on any thread, so
/// the bytes of ingest's first pass can land in a phase reserved just after it, on one
/// run and not the next; the slope test still covers them.
fn search(sizes: &[u32], measure_start: bool, steps: usize, dir: &Path) {
    let ops: Vec<Op> = ops()
        .into_iter()
        .filter(|&op| known(op).is_none())
        .collect();
    let worst = climb(&ops, &FAMILIES, measure_start, sizes, steps, 0x5eed, dir);
    let mut failures = Vec::new();
    for (op, w) in &worst {
        let top = w.phases.iter().max_by(|a, b| a.1.0.total_cmp(&b.1.0));
        eprintln!(
            "{op:>20}: worst {:.3} B/node on {:?}; worst phase {top:?}",
            w.slope, w.recipe
        );
        if w.slope > SLOPE_LIMIT {
            failures.push(format!("{op}: {:.3} B/node on {:?}", w.slope, w.recipe));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A graph where a hub's list and the fusion queues of SSSP's workers, held outside the
/// budget, would show only with more than [`THREADS`] workers: so it is measured at more.
#[test]
fn sssp_holds_no_untracked_heap_that_grows_at_more_threads() {
    let recipe = Recipe {
        name: "sssp hubs",
        n: 1024,
        degree16: 16,
        hubs: 4,
        hub_share: 512,
        chain_share: 0,
        component: 0,
        repeats: 1,
        isolated_share: 512,
        stride: 1,
        text: false,
        seed: 1,
    };
    let op = Op::Sssp(Regime::Streamed);
    alone(|| {
        let dir = Dir::new("sssp-threads");
        for threads in [8, 16] {
            let threads = NonZeroUsize::new(threads).expect("non-zero");
            let g = par::with_threads(threads, || {
                warm_up(threads.get());
                growth(&[op], &recipe, &SIZES, &dir.0)
            })
            .expect("a pool of threads");
            let s = top_slope(&g[0].points);
            eprintln!(
                "{threads} threads: {s:.3} B/node by phase {:?}",
                g[0].phases
            );
            assert!(s <= SLOPE_LIMIT, "{threads} threads: {s:.3} B/node");
        }
    });
}

/// The nightly sizes: up to 2^18 nodes, where reduction blocks stop growing in number.
#[test]
#[ignore = "minutes: cargo test --release -p everygraph-memtest --test no_oom -- --ignored"]
fn untracked_heap_does_not_grow_at_nightly_sizes() {
    alone(|| {
        let dir = Dir::new("slope-nightly");
        let failures = slopes(&ops(), &FAMILIES, &[1 << 14, 1 << 16, 1 << 18], &dir.0);
        assert!(failures.is_empty(), "{failures:#?}");
    });
}

#[test]
#[ignore = "an hour: cargo test --release -p everygraph-memtest --test no_oom -- --ignored"]
fn a_long_search_finds_no_graph_where_untracked_heap_grows() {
    alone(|| {
        let dir = Dir::new("search-nightly");
        search(&[1 << 12, 1 << 14, 1 << 16], true, 200, &dir.0);
    });
}

/// A measured run gives back what its count finds that it does not need, as every call does:
/// the root has it for other calls. What stays claimed holds all that the run reserved. What
/// a plan claims and may hold is beside the open graph, which a measured run has in the same
/// ledger.
#[test]
fn a_measured_run_of_communities_gives_back_what_it_does_not_need() {
    alone(|| {
        let dir = Dir::new("trim");
        let op = Op::named("communities on undirected/mapped").expect("communities");
        let input = Input::prepare(&FAMILIES[0].at(1 << 14), &dir.0.join("input"));
        let (root, ledger) = input.admit(op, Some(64 << 20));
        assert_eq!(root.used(), root.limit(), "the call claims all");
        op.run(&input, &ledger, &dir.0).expect("the run");
        let (claimed, peak) = (root.used(), ledger.budget().peak());
        eprintln!("{claimed} of {} claimed, {peak} reserved", root.limit());
        assert!(claimed < root.limit() / 2 && peak <= claimed);

        let (root, ledger) = input.admit(op, Some(64 << 20));
        ledger.holds_open(1000);
        ledger.trim_claim(5000.into());
        ledger.raise_to(root.limit());
        assert_eq!(
            (root.used(), ledger.budget().limit()),
            (6000, root.limit() + 1000)
        );
    });
}

/// Leiden's fast mode reserves its order of node blocks (16 bytes for each 64 nodes): its
/// untracked heap does not grow with the graph. The slope test's limit is four times what
/// the order alone holds, so this test is tighter. Its two sizes are far apart: the
/// queues of the thread pool hold some tens of KB, more or less as the tasks
/// meet, and over a million nodes that is under the limit.
#[test]
fn leiden_fast_mode_holds_no_untracked_heap_that_grows() {
    alone(|| {
        let dir = Dir::new("leiden-fast");
        let op = Op::named("communities deterministic=false on undirected/mapped")
            .expect("Leiden's fast mode");
        let points: Vec<_> = [1 << 16, 1 << 20]
            .into_iter()
            .map(|n| {
                let input = Input::prepare(&FAMILIES[0].at(n), &dir.0.join("input"));
                let run = measure(None, None, &dir.0.join("scratch"), |memory, scratch| {
                    op.run(&input, memory, scratch)
                });
                assert!(check(op, None, &run));
                (f64::from(n), run.untracked() as f64)
            })
            .collect();
        eprintln!("{points:?}");
        let s = top_slope(&points);
        assert!(s <= SLOPE_LIMIT / 16.0, "{s:.3} B/node: {points:?}");
    });
}
