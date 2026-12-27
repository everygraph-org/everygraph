// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A run that is asked to stop, and what a run counts of its passes (`run::Follow`).

use everygraph_core::par::Watch;
use everygraph_engine::run::Follow;

use super::faults::fault_graphs;
use super::*;

/// The hook of a run that `watch` asks to stop at the run's `at`-th reservation.
struct Stopping {
    at: u64,
    asked: AtomicU64,
    watch: Arc<Watch>,
}

impl Hook for Stopping {
    fn after(&self, _: &Budget) {
        if self.asked.fetch_add(1, Ordering::Relaxed) + 1 == self.at {
            self.watch.stop();
        }
    }
}

/// A square grid of `side` nodes a side: like a road graph, of low degree, with a
/// diameter that grows with its nodes' root.
fn grid(side: u32) -> Stored {
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for v in 0..side * side {
        let (row, col) = (v / side, v % side);
        targets.extend((row > 0).then(|| v - side));
        targets.extend((col > 0).then(|| v - 1));
        targets.extend((col + 1 < side).then(|| v + 1));
        targets.extend((row + 1 < side).then(|| v + side));
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// The same with the streets one way, in turns, and no in-lists in its file.
fn one_way_grid(side: u32) -> Stored {
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for v in 0..side * side {
        let (row, col) = (v / side, v % side);
        let row_on = if col % 2 == 0 {
            (row + 1 < side).then(|| v + side)
        } else {
            (row > 0).then(|| v - side)
        };
        let col_on = if row % 2 == 0 {
            (col + 1 < side).then(|| v + 1)
        } else {
            (col > 0).then(|| v - 1)
        };
        let mut list: Vec<u32> = row_on.into_iter().chain(col_on).collect();
        list.sort_unstable();
        targets.extend(list);
        offsets.push(targets.len() as u64);
    }
    let mut s = Stored::new(offsets, targets, true);
    s.inn = None;
    s
}

/// The graphs of the fault tests, and two like road graphs on four threads.
fn graphs() -> Vec<(&'static str, Stored, Force)> {
    let four = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    let mut graphs = fault_graphs();
    graphs.push(("grid", grid(40), four));
    graphs.push(("one-way grid", one_way_grid(40), four));
    graphs
}

/// Each call of the registry that runs on `s` with `force`.
fn runs(s: &Stored, force: Force) -> Vec<Call> {
    let runs = |op: &Call| {
        let plan = planner::plan(op, &s.graph(), &machine(), &request(PLENTY, force)).unwrap();
        plan.refusal().is_none()
    };
    operations(s.nodes()).into_iter().filter(runs).collect()
}

/// A phase of a run: its declared passes, the entries of one, and those it read.
#[derive(Clone, Copy, Debug)]
struct Counted {
    passes: Option<u64>,
    /// The bytes of lists that its plan says it reads at most, if it knows.
    bytes: Option<u64>,
    pass: u64,
    read: u64,
}

/// Runs `op` on `s` with `force` in `session`, admitted into `root`, asked to stop at its
/// `at`-th reservation. Gives its bits, or `None` if it stopped, and what its phases read.
/// A run whose calculation ended before the stop was asked for completes, also when it is
/// asked for while the host has the result.
fn run_stopping(
    s: &Stored,
    op: &Call,
    force: Force,
    (root, session): (&Arc<Budget>, &mut Session),
    at: u64,
) -> (Option<Vec<u64>>, Vec<Counted>) {
    let ask = session
        .request(&s.lists(false), request(PLENTY, force))
        .within(root, s.graph().held + session.ledger_bytes());
    let plan = planner::plan(op, &s.graph(), &machine(), &ask).unwrap();
    let grant = plan.admit(root, session).unwrap();
    let before = (session.held_bytes(), session.ledger_bytes());
    let watch = Arc::new(Watch::default());
    let hook = Stopping {
        at,
        asked: AtomicU64::new(0),
        watch: Arc::clone(&watch),
    };
    let memory = Hooked::new(Arc::clone(grant.budget()), hook).memory();
    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
    let phases = Mutex::new(Vec::<Counted>::new());
    let begin = |p: &planner::Phase, pass| {
        let mut phases = phases.lock().unwrap();
        if let Some(last) = phases.last_mut() {
            last.read = watch.read() - last.read;
        }
        phases.push(Counted {
            passes: p.passes,
            bytes: p.bytes_read.map(|b| b.high),
            pass,
            read: watch.read(),
        });
    };
    let follow = Follow {
        begin: &begin,
        clock: None,
        watch: &watch,
    };
    let finish = |table: Table| {
        assert!(!watch.stopped(), "a stopped run gave a result");
        watch.stop();
        Ok(bits(&table))
    };
    let out = execute_then(grant.plan(), &lists, &memory, session, &follow, finish);
    drop((memory, grant));
    let mut phases = phases.into_inner().unwrap();
    if let Some(last) = phases.last_mut() {
        last.read = watch.read() - last.read;
    }
    let held = s.graph().held + PROCESS_RESERVE;
    assert_eq!(root.used(), held + session.ledger_bytes());
    let out = match out {
        Ok(bits) => Some(bits),
        Err(RunError::Stopped) => {
            assert!(watch.stopped());
            assert_eq!((session.held_bytes(), session.ledger_bytes()), before);
            None
        }
        Err(e) => panic!("{e:?}"),
    };
    (out, phases)
}

/// Asked to stop at one of many points of its calculation, a run of any call of the registry
/// stops, and leaves no trace: the ledger holds what it held when the run was admitted,
/// the session keeps what it kept, and the next run gives the bits that it gives in a
/// session where nothing was stopped.
#[test]
fn a_run_stopped_at_a_reservation_leaves_no_trace() {
    let mut stopped = BTreeMap::new();
    for (name, s, force) in graphs() {
        let root = process(PLENTY, s.graph().held);
        for op in runs(&s, force) {
            let what = format!("{name} {} {:?}", op.name(), op.parameters());
            let mut fresh = Session::new();
            let (reference, _) = run_stopping(&s, &op, force, (&root, &mut fresh), u64::MAX);
            drop(fresh);
            let mut session = Session::new();
            let mut at = 1;
            loop {
                let run = run_stopping(&s, &op, force, (&root, &mut session), at);
                if run.0.is_some() {
                    break;
                }
                *stopped.entry(op.name()).or_insert(0) += 1;
                at += 1 + at / 4;
            }
            let (again, _) = run_stopping(&s, &op, force, (&root, &mut session), u64::MAX);
            assert!(again == reference || !op.deterministic(), "{what}");
        }
    }
    for entry in everygraph_engine::operations() {
        assert!(stopped.contains_key(entry.name), "{stopped:?}");
    }
}

/// Every phase of every call counts what it reads, in passes over its lists: as many as
/// its declaration says, where that sets their number.
#[test]
fn every_phase_counts_the_passes_it_declares() {
    let mut fixed = 0;
    for (name, s, force) in graphs() {
        let root = process(PLENTY, s.graph().held);
        // With no tolerance, the iterations are as many as asked for.
        let set = call(
            "pagerank",
            vec![("tol", Arg::Real(0.0)), ("max_iter", Arg::Count(5))],
        );
        for op in runs(&s, force).into_iter().chain([set]) {
            let what = format!("{name} {} {:?}", op.name(), op.parameters());
            let mut session = Session::new();
            let (_, phases) = run_stopping(&s, &op, force, (&root, &mut session), u64::MAX);
            for phase in phases {
                let what = format!("{what} {phase:?}");
                assert!(phase.read > 0 || phase.bytes == Some(0), "{what}");
                if let Some(passes) = phase.passes {
                    assert_eq!(phase.read, passes * phase.pass, "{what}");
                    fixed += 1;
                }
            }
        }
    }
    assert!(fixed > 0);
}
