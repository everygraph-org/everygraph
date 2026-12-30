// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A run that is asked to stop, and what a run counts of its passes (`run::Follow`).

use std::collections::BTreeSet;

use everygraph_core::par::Watch;
use everygraph_engine::run::Follow;

use super::faults::fault_graphs;
use super::own::ONE;
use super::*;

/// Where a run is asked to stop.
#[derive(Clone, Copy, Debug)]
enum Stop {
    Never,
    /// At its n-th reservation.
    Reservation(u64),
    /// At its first reservation for this purpose.
    Purpose(&'static str),
    /// Once it has read that many entries.
    Entries(u64),
}

/// The hook of a run that `watch` asks to stop at a reservation, as `stop` says.
struct Stopping {
    stop: Stop,
    asked: AtomicU64,
    watch: Arc<Watch>,
}

impl Hook for Stopping {
    fn before(&self, _: &Budget, purpose: &'static str, _: u64) -> Result<(), InsufficientBudget> {
        let asked = self.asked.fetch_add(1, Ordering::Relaxed) + 1;
        let here = match self.stop {
            Stop::Reservation(at) => asked == at,
            Stop::Purpose(at) => purpose == at,
            Stop::Never | Stop::Entries(_) => false,
        };
        if here {
            self.watch.stop();
        }
        Ok(())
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

/// The same with the streets one way, in turns.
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
    Stored::new(offsets, targets, true)
}

/// The graph of a file without in-lists.
fn without_in_lists(mut s: Stored) -> Stored {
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
    graphs.push(("one-way grid", without_in_lists(one_way_grid(40)), four));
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

/// Runs `op` on `s` with `force` in `session`, admitted into `root`, asked to stop at
/// `stop`. Gives its bits, or `None` if it stopped, and what its phases read. A run whose
/// calculation ended before the stop was asked for completes, also when it is asked for
/// while the host has the result. However it ends, the system has back its advice on the
/// lists.
fn run_stopping(
    s: &Stored,
    op: &Call,
    force: Force,
    (root, session): (&Arc<Budget>, &mut Session),
    stop: Stop,
) -> (Option<Vec<u64>>, Vec<Counted>) {
    let ask = session
        .request(&s.lists(false), request(PLENTY, force))
        .within(root, s.graph().held + session.ledger_bytes());
    let plan = planner::plan(op, &s.graph(), &machine(), &ask).unwrap();
    let grant = plan.admit(root, session).unwrap();
    let before = (session.held_bytes(), session.ledger_bytes());
    let watch = Arc::new(match stop {
        Stop::Entries(entries) => Watch::until(entries),
        _ => Watch::default(),
    });
    let hook = Stopping {
        stop,
        asked: AtomicU64::new(0),
        watch: Arc::clone(&watch),
    };
    let memory = Hooked::new(Arc::clone(grant.budget()), hook).memory();
    let mapped = grant.plan().regime() == Regime::Mapped;
    let out_data = Advised::new(s.out.data(mapped));
    let inn = s.inn.as_ref();
    let inn_data = inn.map(|side| (&side.index, Advised::new(side.data(mapped))));
    let lists = FileAdjacency {
        data: (&out_data).into(),
        inn: inn_data.as_ref().map(|(index, data)| (*index, data.into())),
        ..s.lists(mapped)
    };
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
        stop: None,
        begin: &begin,
        counted: &|_, _| {},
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
    for data in [Some(&out_data), inn_data.as_ref().map(|(_, data)| data)] {
        let advice = data.map(|d| d.1.lock().unwrap());
        let last = advice.and_then(|a| a.last().copied());
        assert!(matches!(last, None | Some(AccessHint::Normal)), "{last:?}");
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
            let (reference, _) = run_stopping(&s, &op, force, (&root, &mut fresh), Stop::Never);
            drop(fresh);
            let mut session = Session::new();
            let mut at = 1;
            loop {
                let run =
                    run_stopping(&s, &op, force, (&root, &mut session), Stop::Reservation(at));
                if run.0.is_some() {
                    break;
                }
                *stopped.entry(op.name()).or_insert(0) += 1;
                at += 1 + at / 4;
            }
            let (again, _) = run_stopping(&s, &op, force, (&root, &mut session), Stop::Never);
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
            let (_, phases) = run_stopping(&s, &op, force, (&root, &mut session), Stop::Never);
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

/// Asked to stop once it has read an entry of a phase, a run of any call of the registry
/// leaves most of that phase undone: the count that its line shows is between the start
/// and the end of the phase, and its bodies look at the stop there.
#[test]
fn every_phase_counts_and_stops_before_its_end() {
    let mut cut = BTreeSet::new();
    for (name, s) in [
        ("grid", grid(300)),
        ("one-way grid", one_way_grid(300)),
        (
            "one-way grid, no in-lists",
            without_in_lists(one_way_grid(300)),
        ),
    ] {
        let root = process(PLENTY, s.graph().held);
        for op in runs(&s, ONE()) {
            let run = |stop| run_stopping(&s, &op, ONE(), (&root, &mut Session::new()), stop);
            let (_, whole) = run(Stop::Never);
            let mut before = 0;
            for (k, phase) in whole.iter().enumerate() {
                if phase.read > 0 {
                    let (out, stopped) = run(Stop::Entries(before + 1));
                    let what = format!("{name} {} {:?} {phase:?}", op.name(), op.parameters());
                    assert!(out.is_none() && stopped.len() == k + 1, "{what}");
                    let read = stopped[k].read;
                    assert!(0 < read && read < phase.read / 2, "{what}: {read}");
                    cut.insert(op.name());
                }
                before += phase.read;
            }
        }
    }
    for entry in everygraph_engine::operations() {
        assert!(cut.contains(entry.name), "{} in {cut:?}", entry.name);
    }
}

/// A row of a dense graph is much work for few entries, and a task of its rows many
/// entries. A count of triangles, asked to stop in the first row of a clique of 900 nodes,
/// ends in that row, which compares fewer than 10^6 entries; it counts the entries of its
/// rows as it goes, not of its tasks, and so does the merge of the lists of a directed one.
#[test]
fn a_dense_graph_counts_and_stops_within_its_tasks() {
    let n = 900;
    let clique = |directed| {
        let offsets = (0..=u64::from(n)).map(|v| v * u64::from(n - 1)).collect();
        let row = |v| (0..n).filter(move |&w| w != v);
        Stored::new(offsets, (0..n).flat_map(row).collect(), directed)
    };
    let run = |s: &Stored, name, stop| {
        let root = process(PLENTY, s.graph().held);
        let op = call(name, Vec::new());
        let (out, phases) = run_stopping(s, &op, ONE(), (&root, &mut Session::new()), stop);
        assert!(out.is_none(), "{phases:?}");
        phases.iter().map(|p| p.read).collect::<Vec<_>>()
    };
    let s = clique(false);
    // The first row reserves the counts of the longest list.
    let read = run(&s, "triangles", Stop::Purpose("triangle scratch"));
    assert!(read.len() == 2 && read[1] == 0, "{read:?}");
    let read = run(&s, "triangles", Stop::Entries(read[0] + 1));
    assert!(
        read.len() == 2 && 0 < read[1] && read[1] < 4 * u64::from(n),
        "{read:?}"
    );
    let read = run(&clique(true), "kcore", Stop::Entries(1));
    assert!(
        read.len() == 1 && 0 < read[0] && read[0] < 1 << 17,
        "{read:?}"
    );
}
