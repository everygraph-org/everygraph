use everygraph_core::MemoryError;
use everygraph_engine::run::Follow;
use everygraph_format::verify::{Depth, verify};
use everygraph_kernels::edge_map::Error;

use super::*;

/// The graphs of the fault tests, each with the choices forced on its runs: undirected,
/// directed with its in-lists and without them (a run builds them, and the projection),
/// on one thread and on four, a multigraph whose events are counted, a raw copy built
/// first, and a stream.
pub(super) fn fault_graphs() -> Vec<(&'static str, Stored, Force)> {
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let four = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    let stream = Force {
        regime: Some(Regime::Streamed),
        ..one
    };
    let raw = Force {
        tier: Some(Tier::Raw),
        ..one
    };
    vec![
        ("small", small(), one),
        ("directed", directed(40, 160, 3), one),
        ("one way", band(60), one),
        ("one way on four threads", band(60), four),
        (
            "counted",
            Stored::with_counts(&multigraph(30, 90, 5, false), false),
            one,
        ),
        ("raw", path(300), raw),
        ("stream", star(50), stream),
    ]
}

/// The file of `s` is what it was: `bytes`, which `verify --deep` accepts. The test's
/// file of a multigraph holds no events, so it is compared only.
fn unchanged(s: &Stored, bytes: &[u8], what: &str) {
    assert_eq!(s.file.source().as_slice().unwrap(), bytes, "{what}");
    if s.out.index.has_events() {
        return;
    }
    let source = MemorySource::new(bytes.to_vec());
    let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
    assert!(report.is_intact(), "{what}");
}

/// Whether `e` is the error of a reservation that the ledger refused, of a run whose plan counted
/// by the statistics of its lists.
fn refused_reservation(e: &RunError) -> bool {
    matches!(e, RunError::BeyondPlan { longer: false, .. })
}

/// What a host does with the result within the run (`run::execute_then`): it reserves
/// the bitmap of a column it hands out, a bit per row, in the run's memory.
fn host(table: &Table, memory: &Memory) -> Result<(), RunError> {
    let bitmap = (table.rows() as u64).div_ceil(8);
    memory
        .reserve("null bitmap", MemoryKind::Anonymous, bitmap)
        .map(drop)
        .map_err(|e| RunError::Kernel(Error::Memory(MemoryError::Budget(e))))
}

/// Runs `op` on `s` with `force` in `session`, admitted into `root`, with the `k`-th
/// reservation of its run refused: those of the engine, then the host's. Returns the
/// bits of a run that completed, which made fewer than `k` reservations or works in the
/// room it gets: it has an elastic holder, or a checkpoint, after which it makes again
/// what it had no room to keep of its count. A run that failed gave the memory
/// error, and left the ledger and the session as they were when it was admitted.
fn run_failing(
    s: &Stored,
    op: &Call,
    force: Force,
    (root, session): (&Arc<Budget>, &mut Session),
    k: u64,
    what: &str,
) -> Option<Vec<u64>> {
    let held = s.graph().held;
    let baseline = held + PROCESS_RESERVE;
    let heap = s.lists(false);
    let kept = run::kept(&s.file, op, s.directed, s.nodes()).unwrap();
    let graph = GraphFacts {
        kept: kept.is_some(),
        ..s.graph()
    };
    let ask = session
        .request(&heap, request(PLENTY, force))
        .within(root, held + session.ledger_bytes());
    let plan = planner::plan(op, &graph, &machine(), &ask).unwrap();
    let grant = plan.admit(root, session).unwrap();
    let before = (session.held_bytes(), session.ledger_bytes());
    let failing = Failing::new(Arc::clone(grant.budget()), k);
    let memory = failing.memory();
    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
    let finish = |table: Table| host(&table, &memory).map(|()| bits(&table));
    let follow = Follow {
        stop: None,
        begin: &|_, _| {},
        counted: &|_, _| {},
        clock: None,
        watch: &Arc::default(),
    };
    let out = execute_then(grant.plan(), &lists, &memory, session, &follow, finish);
    drop((memory, grant));
    match out {
        Ok(bits) => {
            let elastic = plan
                .stages()
                .iter()
                .flat_map(|s| &s.holders)
                .any(|h| h.elastic);
            let counts = op.entry().checkpoint.is_some();
            assert!(
                !failing.hook.failed() || elastic || counts,
                "{what}: reservation {k} was refused"
            );
            assert_eq!(root.used(), baseline + session.ledger_bytes(), "{what}");
            Some(bits)
        }
        Err(e) => {
            assert!(failing.hook.failed(), "{what} at {k}: {e}");
            assert!(refused_reservation(&e), "{what} at {k}: {e:?}");
            let after = (session.held_bytes(), session.ledger_bytes());
            assert_eq!(after, before, "{what} at {k}");
            assert_eq!(root.used(), baseline + before.1, "{what} at {k}");
            None
        }
    }
}

/// The out-of-memory test of `SQLite` on every call of the registry
/// (`docs/ux-contract.md` P-22): with the k-th reservation of its run refused, for every
/// k up to the last, the run fails with the memory error of that reservation, the
/// process's ledger holds what it held when the run was admitted, the session keeps what
/// it kept and nothing the run built, and the graph file is byte for byte what it was. A
/// run with no reservation refused then gives the bits of the reference. The same in a
/// session that keeps a raw copy from an earlier call, and for a result served from the
/// file. The last reservation of each run is the host's, for the result it hands out:
/// refused, it leaves no trace either.
#[test]
fn a_run_whose_kth_reservation_is_refused_leaves_no_trace() {
    let (mut failed, mut most) = (0_u64, 0);
    for (name, s, force) in fault_graphs() {
        let file = s.file.source().as_slice().unwrap().to_vec();
        let root = process(PLENTY, s.graph().held);
        for op in operations(s.nodes()) {
            let what = format!("{name} {} {:?}", op.name(), op.parameters());
            let Ok(reference) = s.in_memory(&op) else {
                continue;
            };
            let ask = request(PLENTY, force);
            if planner::plan(&op, &s.graph(), &machine(), &ask)
                .unwrap()
                .refusal()
                .is_some()
            {
                continue;
            }
            let reference = bits(&reference);
            // A session of its own, and one that keeps a raw copy built by a search.
            for keeps in [false, true] {
                let mut session = Session::new();
                if keeps {
                    let search = search(0, None, "out");
                    let built = run_failing(
                        &s,
                        &search,
                        raw_tier(),
                        (&root, &mut session),
                        u64::MAX,
                        &what,
                    );
                    assert!(built.is_some() && raw_bytes(&session).is_some(), "{what}");
                }
                let mut k = 1;
                let got = loop {
                    let at = (&root, &mut session);
                    if let Some(bits) = run_failing(&s, &op, force, at, k, &what) {
                        break bits;
                    }
                    k += 1;
                };
                failed += k - 1;
                most = most.max(k - 1);
                assert!(got == reference || !op.deterministic(), "{what}");
                drop(session);
                assert_eq!(root.used(), s.graph().held + PROCESS_RESERVE, "{what}");
            }
        }
        unchanged(&s, &file, name);
    }
    // Every run reserves, and some many times.
    assert!(failed > 1000 && most > 8, "{failed} {most}");
}

/// A reservation refused past a plan tells what the plan in force counts: the one of the
/// call until the run has counted, then the one of what it counted, also for what the host
/// reserves for the result.
#[test]
fn a_reservation_past_the_plan_tells_what_the_plan_in_force_counts() {
    let s = path(300);
    let keeps = Arg::Choice("even");
    let op = counting::COUNTING.call([("keep", keeps)]).unwrap();
    let ask = request(PLENTY, Force::default());
    let plan = planner::plan(&op, &s.graph(), &machine(), &ask).unwrap();
    // How many reservations were refused before the run counted, and after.
    let mut refused = [0, 0];
    for k in 1.. {
        let in_force = Mutex::new(plan.peak_bytes());
        let failing = Failing::new(Arc::new(Budget::new(PLENTY)), k);
        let memory = failing.memory();
        let follow = Follow {
            stop: None,
            begin: &|_, _| {},
            counted: &|_, next| *in_force.lock().unwrap() = next.peak_bytes(),
            clock: None,
            watch: &Arc::default(),
        };
        let finish = |table: Table| host(&table, &memory);
        let (lists, mut session) = (s.lists(false), Session::new());
        let got = execute_then(&plan, &lists, &memory, &mut session, &follow, finish);
        let in_force = *in_force.lock().unwrap();
        match got {
            Ok(()) => break,
            Err(RunError::BeyondPlan { counted, .. }) => {
                assert_eq!(counted, Some(in_force), "{k}");
                refused[usize::from(in_force < plan.peak_bytes())] += 1;
            }
            Err(e) => panic!("{k}: {e:?}"),
        }
    }
    // After it, those of the kernel and the one of the host.
    assert!(refused[0] > 0 && refused[1] > 1, "{refused:?}");
}

/// A run past its plan says that the statistics of the file are wrong only where a list is longer
/// than they say, in either direction.
#[test]
fn a_run_past_its_plan_blames_the_statistics_only_where_a_list_is_longer() {
    let s = directed(40, 160, 3);
    let true_facts = s.graph();
    let inn = true_facts.inn.unwrap();
    let shorter = InLists {
        max_degree: inn.max_degree - 1,
        ..inn
    };
    for (max_degree, inn, longer) in [
        (true_facts.max_degree, inn, false),
        (true_facts.max_degree + 1, inn, false),
        (true_facts.max_degree - 1, inn, true),
        (true_facts.max_degree, shorter, true),
    ] {
        let facts = GraphFacts {
            max_degree,
            inn: Some(inn),
            ..s.graph()
        };
        let ask = request(PLENTY, Force::default());
        let plan = planner::plan(&pagerank("full"), &facts, &machine(), &ask).unwrap();
        let (lists, mut session) = (s.lists(false), Session::new());
        let nothing = Memory::from(Arc::new(Budget::new(1)));
        let ran = execute(&plan, &lists, &nothing, &mut session, &|_| {}, None);
        let Err(RunError::BeyondPlan { longer: said, .. }) = ran else {
            panic!("a run in no memory: {ran:?}");
        };
        assert_eq!(said, longer, "{max_degree} and {}", inn.max_degree);
    }
}

/// A run that panics leaves no trace either: in a phase, on a thread of its pool, and
/// in the host's part, once it has built what its session would keep. The session drops
/// what the run built while the panic unwinds, and the ledger is back at its start, with
/// what the run left held of the graph file.
#[test]
fn a_run_that_panics_leaves_no_trace() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let s = band(60);
    let root = process(PLENTY, s.graph().held);
    let baseline = root.used();
    let mut built = 0;
    for op in [pagerank("full"), kcore(), call("triangles", Vec::new())] {
        let name = op.name();
        let run = |session: &mut Session, panic_in: Option<&str>| {
            let ask = session
                .request(&s.lists(false), request(PLENTY, Force::default()))
                .within(&root, s.graph().held);
            let plan = planner::plan(&op, &s.graph(), &machine(), &ask).unwrap();
            let grant = plan.admit(&root, session).unwrap();
            let lists = s.lists(grant.plan().regime() == Regime::Mapped);
            let begin = |p: &planner::Phase, _| assert!(panic_in != Some(p.name), "the phase");
            let finish = |_| {
                assert!(panic_in != Some("host"), "the host");
                Ok(())
            };
            catch_unwind(AssertUnwindSafe(|| {
                let memory = grant.memory();
                let follow = Follow {
                    stop: None,
                    begin: &begin,
                    counted: &|_, _| {},
                    clock: None,
                    watch: &Arc::default(),
                };
                execute_then(grant.plan(), &lists, &memory, session, &follow, finish)
            }))
        };
        // A run that completes builds what its session keeps.
        let mut session = Session::new();
        assert!(matches!(run(&mut session, None), Ok(Ok(()))), "{name}");
        built += u64::from(session.held_bytes() > 0);
        drop(session);
        assert_eq!(root.used(), baseline, "{name}");
        // The operation's own phase begins once that is built.
        for panic_in in [name, "host"] {
            let mut session = Session::new();
            assert!(run(&mut session, Some(panic_in)).is_err(), "{name}");
            assert_eq!(session.held_bytes(), 0, "{name} in {panic_in}");
            let left = session.ledger_bytes();
            assert_eq!(root.used(), baseline + left, "{name} in {panic_in}");
        }
    }
    assert_eq!(built, 3);
}

/// A result served from the graph file, and a result kept in it, with each reservation
/// refused in turn: the read fails with the memory error and the ledger back at its
/// start; a result that could not be kept leaves the file with no result, and
/// `verify --deep` accepts it.
#[test]
fn a_kept_result_whose_kth_reservation_is_refused_leaves_the_file_as_it_was() {
    let s = directed(40, 160, 3);
    let graph = s.file.graph_identity().unwrap();
    let mut failed = [0, 0];
    for op in [pagerank("full"), wcc(), kcore(), search(3, None, "out")] {
        let what = op.name();
        let plenty = Memory::unlimited();
        let plan = planner::plan(
            &op,
            &s.graph(),
            &machine(),
            &request(PLENTY, Force::default()),
        )
        .unwrap();
        let table = execute(
            &plan,
            &s.lists(false),
            &plenty,
            &mut Session::new(),
            &|_| {},
            None,
        )
        .unwrap();
        let expected = bits(&table);
        let before = s.file.source().as_slice().unwrap().to_vec();
        // Keeping the result.
        let mut kept = None;
        for k in 1.. {
            let budget = Arc::new(Budget::new(PLENTY));
            let failing = Failing::new(Arc::clone(&budget), k);
            let memory = failing.memory();
            let mut w = Writer::update(MemorySource::new(before.clone())).unwrap();
            let about = Provenance::default();
            let stored = run::store(&mut w, &op, (graph, true), &about, &table, &memory);
            assert_eq!(budget.used(), 0, "{what} at {k}");
            match stored {
                Ok(()) => {
                    assert!(!failing.hook.failed(), "{what}");
                    w.commit().unwrap();
                    kept = Some(w.into_sink().into_inner());
                    break;
                }
                Err(e) => {
                    // Only the refused reservation fails it: the loop ends.
                    assert!(failing.hook.failed(), "{what} at {k}: {e:?}");
                    // No plan counts it: the run is done.
                    let refused =
                        matches!(e, RunError::Kernel(Error::Memory(MemoryError::Budget(_))));
                    assert!(refused, "{what} at {k}: {e:?}");
                    // What was not committed is not in the file.
                    let bytes = w.into_sink().into_inner();
                    let file = Container::open(MemorySource::new(bytes.clone())).unwrap();
                    let found = run::kept(&file, &op, true, s.nodes()).unwrap();
                    assert!(found.is_none(), "{what} at {k}");
                    let report = verify(&MemorySource::new(bytes), Depth::Deep, &plenty).unwrap();
                    assert!(report.is_intact(), "{what} at {k}");
                    failed[0] += 1;
                }
            }
        }
        // Serving it.
        let kept = Stored {
            file: Container::open(MemorySource::new(kept.unwrap())).unwrap(),
            ..directed(40, 160, 3)
        };
        if !op
            .result(Shape {
                directed: true,
                ..Shape::default()
            })
            .stored
        {
            continue;
        }
        let root = process(PLENTY, kept.graph().held);
        let file = kept.file.source().as_slice().unwrap().to_vec();
        let mut k = 1;
        let got = loop {
            let mut session = Session::new();
            let at = (&root, &mut session);
            if let Some(bits) = run_failing(&kept, &op, Force::default(), at, k, what) {
                break bits;
            }
            k += 1;
        };
        failed[1] += k - 1;
        assert_eq!(got, expected, "{what}");
        unchanged(&kept, &file, what);
    }
    assert!(failed[0] > 0 && failed[1] > 0, "{failed:?}");
}

/// The hook of one of two calls that meet during their runs: the first time
/// `when` holds of its budget before a reservation, it calls `meet` once.
struct Meeting {
    when: Box<dyn Fn(&Budget) -> bool + Send + Sync>,
    meet: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Hook for Meeting {
    fn before(&self, run: &Budget, _: &'static str, _: u64) -> Result<(), InsufficientBudget> {
        if (self.when)(run) {
            let meet = self.meet.lock().unwrap().take();
            if let Some(meet) = meet {
                meet();
            }
        }
        Ok(())
    }
}

/// Two calls at once in one process, in a ledger that fits one of them (ADR 0031,
/// "The guarantee of memory"), on real runs that hold their memory at the same time. The first
/// call is admitted and makes its first reservation; there the second call is planned in what
/// the ledger has left and is refused before any work, naming its smallest budget, or
/// is admitted and runs until it holds half of what it holds alone; it keeps that while
/// the first call runs to its end, and then ends too. A call that was admitted
/// completes with the bits of the reference: none fails during its run. At the end the
/// ledger holds what it held before.
#[test]
fn two_calls_in_a_ledger_that_fits_one_never_fail_during_their_run() {
    use std::sync::mpsc::channel;

    let two = Machine {
        cores: threads(2),
        ..machine()
    };
    let s = path(400_000);
    let held = s.graph().held;
    let ops = [pagerank("full"), wcc(), search(7, None, "out")];
    let alone: Vec<(Vec<u64>, u64, u64)> = ops
        .iter()
        .map(|op| {
            let ask = request(PLENTY, Force::default());
            let plan = planner::plan(op, &s.graph(), &two, &ask).unwrap();
            let budget = Arc::new(Budget::new(PLENTY));
            let memory = Memory::from(Arc::clone(&budget));
            let lists = s.lists(false);
            let out = execute(&plan, &lists, &memory, &mut Session::new(), &|_| {}, None);
            (bits(&out.unwrap()), plan.peak_bytes(), budget.peak())
        })
        .collect();
    let (mut both, mut refused) = (0, 0);
    for a in 0..ops.len() {
        for b in 0..ops.len() {
            let own = held + PROCESS_RESERVE;
            // The ledger fits the larger call alone, or lacks one byte for both.
            let larger = alone[a].1.max(alone[b].1);
            for limit in [larger, alone[a].1 + alone[b].1 - own - 1] {
                let what = format!("{} then {} in {limit}", ops[a].name(), ops[b].name());
                let root = process(limit, held);
                let baseline = root.used();
                let (go, start) = channel::<()>();
                let (met, meets) = channel::<()>();
                let (done, ends) = channel::<()>();
                let admit = |op: &Call, session: &mut Session| {
                    let ask = Request::default().within(&root, held);
                    let plan = planner::plan(op, &s.graph(), &two, &ask).unwrap();
                    plan.admit(&root, session)
                };
                let run = |grant: &planner::Grant, meeting: Meeting, session: &mut Session| {
                    let memory = Hooked::new(Arc::clone(grant.budget()), meeting).memory();
                    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
                    execute(grant.plan(), &lists, &memory, session, &|_| {}, None)
                        .map(|table| bits(&table))
                };
                let (admit, run, ops, alone) = (&admit, &run, &ops, &alone);
                let second = move |met: std::sync::mpsc::Sender<()>| {
                    start.recv().unwrap();
                    let mut session = Session::new();
                    let grant = match admit(&ops[b], &mut session) {
                        Ok(grant) => grant,
                        Err(plan) => {
                            met.send(()).unwrap();
                            return Err(plan);
                        }
                    };
                    let half = alone[b].2 / 2;
                    let hold = met.clone();
                    let meeting = Meeting {
                        when: Box::new(move |run| run.used() >= half),
                        meet: Mutex::new(Some(Box::new(move || {
                            hold.send(()).unwrap();
                            ends.recv().unwrap();
                        }))),
                    };
                    let out = run(&grant, meeting, &mut session);
                    // The first call is over when the two have met already.
                    let _ = met.send(());
                    Ok(out)
                };
                let (first, second) = std::thread::scope(|scope| {
                    let second = scope.spawn(move || second(met));
                    let mut session = Session::new();
                    let grant = admit(&ops[a], &mut session).expect("it fits alone");
                    let wake = go.clone();
                    let meeting = Meeting {
                        when: Box::new(|_| true),
                        meet: Mutex::new(Some(Box::new(move || {
                            wake.send(()).unwrap();
                            meets.recv().unwrap();
                        }))),
                    };
                    let first = run(&grant, meeting, &mut session);
                    // The second call goes on, or starts if the first reserved nothing.
                    let _ = (go.send(()), done.send(()));
                    (first, second.join().unwrap())
                });
                let first = first.unwrap_or_else(|e| panic!("{what}: the first failed: {e}"));
                assert_eq!(first, alone[a].0, "{what}");
                match second {
                    Ok(out) => {
                        let out = out.unwrap_or_else(|e| panic!("{what}: the second failed: {e}"));
                        assert_eq!(out, alone[b].0, "{what}");
                        both += 1;
                    }
                    Err(plan) => {
                        let r = plan.refusal().unwrap();
                        assert_eq!(r.when, RefusedAt::Before, "{what}");
                        let shortfall = r.shortfall.as_ref().unwrap();
                        let others = shortfall.elsewhere_bytes.unwrap();
                        let named = shortfall.smallest_budget_bytes.unwrap();
                        assert!(named - others <= alone[b].1, "{what}: {r:?}");
                        refused += 1;
                    }
                }
                assert_eq!(root.used(), baseline, "{what}");
            }
        }
    }
    assert!(
        both > 0 && refused > 0,
        "{both} ran together, {refused} refused"
    );
}
