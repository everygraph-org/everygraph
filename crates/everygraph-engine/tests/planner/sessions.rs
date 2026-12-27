use super::*;

/// The raw copy is built only when a plan forces it; a later search of the whole graph
/// reads the copy the session holds while its plan fits the budget. Scans and a search
/// cut at a depth never read it.
#[test]
fn the_raw_copy_is_built_only_on_request_and_read_while_it_fits() {
    let s = small();
    let bfs = search(0, None, "out");
    let reference = bits(&s.in_memory(&bfs).unwrap());
    let force = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    let raw = Force {
        tier: Some(Tier::Raw),
        ..force
    };
    let mut session = Session::new();
    for _ in 0..8 {
        let (plan, got, _) = planned(&s, &bfs, PLENTY, force, &mut session);
        assert_eq!(got.unwrap(), reference);
        assert!(plan.tier() == Tier::Compressed && !plan.builds(Representation::Raw));
    }
    let (plan, got, _) = planned(&s, &bfs, PLENTY, raw, &mut session);
    assert_eq!(got.unwrap(), reference);
    assert!(plan.builds(Representation::Raw));
    let names: Vec<&str> = plan.phases().iter().map(|p| p.name).collect();
    assert_eq!(names, ["decoding", "bfs"]);
    let (plan, got, _) = planned(&s, &bfs, PLENTY, force, &mut session);
    assert_eq!(got.unwrap(), reference);
    assert!(plan.tier() == Tier::Raw && !plan.builds(Representation::Raw));
    let near = search(0, Some(1), "out");
    for op in [wcc(), near] {
        let (plan, got, _) = planned(&s, &op, PLENTY, force, &mut session);
        assert!(
            got.is_ok() && plan.tier() == Tier::Compressed && !plan.builds(Representation::Raw)
        );
    }
    // A held copy is read while the plan on it fits. A byte less fits neither the copy
    // nor the lists: the plan refused is the one that needs less, here the one on the
    // copy, and it names the smallest budget.
    let on_copy = planned(&s, &bfs, PLENTY, raw, &mut session).0;
    assert!(!on_copy.builds(Representation::Raw));
    let tight = on_copy.peak_bytes();
    let at = |budget, session: &mut Session| planned(&s, &bfs, budget, force, session).0;
    assert_eq!(at(tight, &mut session).tier(), Tier::Raw);
    let below = at(tight - 1, &mut session);
    let shortfall = below.refusal().and_then(|r| r.shortfall.as_ref());
    let named = shortfall.and_then(|s| s.smallest_budget_bytes);
    assert_eq!((below.tier(), named), (Tier::Raw, Some(tight)));
    // At that budget, on a graph whose arrays take many pages, each stage of the run on
    // the copy reserves no more than the plan counts.
    let s = path(200_000);
    let mut session = Session::new();
    planned(&s, &bfs, PLENTY, raw, &mut session).1.unwrap();
    let tight = planned(&s, &bfs, PLENTY, raw, &mut session).0.peak_bytes();
    let (plan, got, accountant) = planned_budget(&s, &bfs, tight, force, &mut session);
    assert!(
        plan.tier() == Tier::Raw && !plan.builds(Representation::Raw),
        "{plan:?}"
    );
    assert_eq!(got.unwrap(), bits(&s.in_memory(&bfs).unwrap()));
    check_stages(&plan, &accountant, s.graph().held, "bfs on a held copy");
}

/// A search builds the raw copy, then k-core runs in the same budget: the copy counts
/// in its plan, it does not fit beside k-core, so the plan drops it first and the run
/// fits. Beside an operation it fits with, the copy is kept and counted.
#[test]
fn a_held_copy_counts_in_every_plan_and_is_dropped_when_it_does_not_fit() {
    let s = path(20_001);
    let bfs = search(0, None, "out");
    let core = kcore();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let raw = Force {
        tier: Some(Tier::Raw),
        ..one
    };
    let ledger = |p: Plan| p.peak_bytes() - p.reserve();
    let with_raw = ledger(planned(&s, &bfs, PLENTY, raw, &mut Session::new()).0);
    let alone = ledger(planned(&s, &core, PLENTY, one, &mut Session::new()).0);
    let room = (with_raw * 10 / 9 + 1).max(alone);
    let budget = room + reserve(1, FileBytes::mapped(s.graph().bytes), room);
    let accountant = Arc::new(Budget::new(budget));
    let memory = Memory::from(Arc::clone(&accountant));
    let mut session = Session::new();
    let (plan, got) = planned_in(&s, &bfs, budget, raw, &mut session, &memory);
    assert!(got.is_ok() && plan.builds(Representation::Raw), "{plan:?}");
    let held = raw_bytes(&session).expect("the copy is built");
    assert!(
        alone + held > room,
        "the test needs a copy that does not fit beside"
    );
    let (plan, got) = planned_in(&s, &core, budget, one, &mut session, &memory);
    assert!(plan.fits() && plan.drops(Representation::Raw), "{plan:?}");
    assert_eq!(got.unwrap(), bits(&s.in_memory(&core).unwrap()));
    assert!(raw_bytes(&session).is_none());
    // Beside an operation that fits with it, the copy is kept and counted.
    let mut kept = Session::new();
    let _ = planned(&s, &bfs, PLENTY, raw, &mut kept);
    let held = raw_bytes(&kept).unwrap();
    let (plan, _, _) = planned(&s, &degrees(), PLENTY, one, &mut kept);
    let degrees = planned(&s, &degrees(), PLENTY, one, &mut Session::new()).0;
    let ledger = |p: &Plan| p.peak_bytes() - p.reserve();
    assert!(!plan.drops(Representation::Raw) && ledger(&plan) == ledger(&degrees) + held);
    assert!(raw_bytes(&kept).is_some());
}

/// A forced choice meets the checks of an automatic one: a forced raw tier that cannot
/// run is refused, and a held copy counts beside a kept result. A list of 2^32 − 1
/// entries has a raw copy where a segment holds it: on 64-bit targets (ADR 0002).
#[test]
fn a_forced_choice_is_checked_as_an_automatic_one() {
    let s = path(1000);
    let bfs = search(0, None, "out");
    let raw = Force {
        tier: Some(Tier::Raw),
        threads: Some(threads(1)),
        ..Force::default()
    };
    let streamed = Force {
        regime: Some(Regime::Streamed),
        ..raw
    };
    let plan = planner::plan(&bfs, &s.graph(), &machine(), &request(PLENTY, streamed)).unwrap();
    assert_eq!(plan.refusal().map(|r| r.error), Some("Unsupported"));
    let mut hub = s.graph();
    hub.max_degree = u32::MAX;
    let plan = planner::plan(&bfs, &hub, &machine(), &request(PLENTY, raw)).unwrap();
    let refused = plan.refusal().map(|r| r.error);
    let expected = cfg!(target_pointer_width = "32").then_some("Unsupported");
    assert_eq!(refused, expected, "{plan:?}");
    let held = planner::Held {
        rep: Representation::Raw,
        bytes: 1000,
        usable: true,
    };
    let mut kept = s.graph();
    kept.kept = true;
    let op = wcc();
    let at = |force, held: Option<planner::Held>| {
        let r = Request {
            held: held.into_iter().collect(),
            ..request(PLENTY, force)
        };
        let plan = planner::plan(&op, &kept, &machine(), &r).unwrap();
        // The ledger's part: the reserve grows with it by its page tables.
        plan.peak_bytes() - plan.reserve()
    };
    assert_eq!(at(raw, Some(held)), at(raw, None) + 1000);
    assert_eq!(
        at(Force::default(), Some(held)),
        at(Force::default(), None) + 1000
    );
}

/// A session that built the raw copy of a path, asked for a BFS on a star, drops the
/// path's copy and gives the star's distances.
#[test]
fn a_session_belongs_to_one_graph() {
    let (p, s) = (path(1000), star(1000));
    let bfs = search(0, None, "out");
    let force = Force {
        threads: Some(threads(2)),
        ..Force::default()
    };
    let raw = Force {
        tier: Some(Tier::Raw),
        ..force
    };
    let mut session = Session::new();
    let _ = planned(&p, &bfs, PLENTY, raw, &mut session);
    assert!(raw_bytes(&session).is_some());
    let (plan, got, _) = planned(&s, &bfs, PLENTY, force, &mut session);
    assert!(plan.drops(Representation::Raw) && plan.tier() == Tier::Compressed);
    assert_eq!(got.unwrap(), bits(&s.in_memory(&bfs).unwrap()));
    assert!(raw_bytes(&session).is_none());
}

/// A plan sized for serving a kept result serves it from the file, by the lookup it was
/// made with; a plan told of a result that the file does not keep is refused, with
/// nothing reserved.
#[test]
fn a_kept_result_is_served_by_the_lookup_the_plan_was_made_with() {
    let mut s = path(20_001);
    let op = wcc();
    let shape = Shape {
        directed: false,
        in_lists: false,
    };
    let reference = Table::new(op.result(shape), s.in_memory(&op).unwrap(), s.nodes()).unwrap();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    assert!(run::kept(&s.file, &op, false, s.nodes()).unwrap().is_none());
    s.file = graph_file(&s.out, Some((&op, &reference)));
    assert!(run::kept(&s.file, &op, false, s.nodes()).unwrap().is_some());
    assert!(
        run::kept(&s.file, &kcore(), false, s.nodes())
            .unwrap()
            .is_none()
    );
    let mut graph = s.graph();
    graph.kept = true;
    let heap = s.lists(false);
    let plan = planner::plan(&op, &graph, &machine(), &request(PLENTY, one)).unwrap();
    let served = plan.peak_bytes();
    let plan = planner::plan(&op, &graph, &machine(), &request(served, one)).unwrap();
    assert!(plan.fits() && plan.kept());
    let accountant = Arc::new(Budget::new(served));
    let memory = Memory::from(Arc::clone(&accountant));
    let got = execute(&plan, &heap, &memory, &mut Session::new(), &|_| {}, None).unwrap();
    assert_eq!(bits(&got), bits(&reference));
    // A kept result the file does not hold: refused before any reservation.
    let other = Stored::new(s.out.offsets.clone(), s.out.targets.clone(), false);
    let accountant = Arc::new(Budget::new(served));
    let memory = Memory::from(Arc::clone(&accountant));
    let lists = other.lists(false);
    let refused = execute(&plan, &lists, &memory, &mut Session::new(), &|_| {}, None);
    assert!(matches!(refused, Err(RunError::Refused(_))), "{refused:?}");
    assert_eq!(accountant.peak(), 0);
}

/// What a call left ([`admitted_in`]): the plan admitted or refused, the result's bits or
/// the refusal, and of a run, the estimate of its record and the peak of its budget.
struct Left {
    plan: Plan,
    out: Result<Vec<u64>, RunError>,
    figures: Option<(u64, u64)>,
}

/// Plans `op` on `s` under `budget` with `force` for `session` inside `root`, the
/// process's ledger, admits it and runs it in its grant.
fn admitted_in(
    s: &Stored,
    op: &Call,
    (budget, force): (u64, Force),
    session: &mut Session,
    root: &Arc<Budget>,
) -> Left {
    let heap = s.lists(false);
    let own = s.graph().held + session.ledger_bytes();
    let ask = session
        .request(&heap, request(budget, force))
        .within(root, own);
    let plan = planner::plan(op, &s.graph(), &machine(), &ask).unwrap();
    let grant = match plan.admit(root, session) {
        Ok(grant) => grant,
        Err(refused) => {
            let refusal = refused.refusal().unwrap().clone();
            return Left {
                plan: *refused,
                out: Err(RunError::Refused(Box::new(refusal))),
                figures: None,
            };
        }
    };
    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
    let out = execute(
        grant.plan(),
        &lists,
        &grant.memory(),
        session,
        &|_| {},
        None,
    );
    let figures = out
        .as_ref()
        .ok()
        .and_then(|o| Some((o.run.estimate?, grant.budget().peak())));
    Left {
        plan: grant.plan().clone(),
        out: out.map(|o| bits(&o)),
        figures,
    }
}

/// Sessions that keep a representation: a raw copy, in-lists built for a file without
/// them, and the projection merged from those. Each with the same graph as a file that
/// holds its in-lists, the call that builds the representation, and the choice forced
/// on that call.
fn keeping() -> Vec<(Stored, Stored, Call, Force)> {
    let bare = || Stored {
        inn: None,
        ..directed(300, 900, 6)
    };
    let full = || directed(300, 900, 6);
    vec![
        (path(3000), path(3000), search(0, None, "out"), raw_tier()),
        (bare(), full(), pagerank("full"), Force::default()),
        (bare(), full(), kcore(), Force::default()),
    ]
}

/// The bits of `op` on `s`, the same graph as `full` without its in-lists; `None` for a
/// call the graph cannot run. A call that gives more with in-lists is run on `s`.
fn reference(s: &Stored, full: &Stored, op: &Call) -> Option<Vec<u64>> {
    let gives_more = op
        .needs(s.directed)
        .is_ok_and(|n| n.get(Representation::InLists) == Usage::Reads);
    let out = if gives_more {
        s.in_memory(op)
    } else {
        full.in_memory(op)
    };
    out.ok().map(|o| bits(&o))
}

/// Beside what a session keeps, every refusal of a plan with a bound names a smallest
/// budget: at that budget the same call in the same session is admitted into the
/// process's ledger and completes with the bits of the in-memory run, within the ledger
/// its plan counts; a byte less than what admits it is refused with the same budget. The ledger ends at what
/// it held before the session.
#[test]
fn every_refusal_beside_what_a_session_keeps_names_a_budget_that_runs() {
    let mut ran = 0;
    for (s, full, primer, forced) in keeping() {
        let root = process(PLENTY, s.graph().held);
        let baseline = root.used();
        for op in operations(s.nodes()) {
            let Some(expected) = reference(&s, &full, &op) else {
                continue;
            };
            let what = format!("{} after {}", op.name(), primer.name());
            let mut session = Session::new();
            let primed = admitted_in(&s, &primer, (PLENTY, forced), &mut session, &root);
            assert!(primed.out.is_ok() && session.held_bytes() > 0, "{what}");
            let named = |session: &mut Session, budget| {
                let ask = (budget, Force::default());
                let Left { plan, out, .. } = admitted_in(&s, &op, ask, session, &root);
                assert!(
                    matches!(out, Err(RunError::Refused(_))),
                    "{what} at {budget}"
                );
                let shortfall = plan.refusal().and_then(|r| r.shortfall.clone());
                (plan, shortfall.and_then(|s| s.smallest_budget_bytes))
            };
            let (refused, smallest) = named(&mut session, 1);
            let bounded = refused.bounded();
            assert_eq!(bounded, smallest.is_some(), "{what}");
            let Some(smallest) = smallest else {
                continue;
            };
            let below = refused.counting_bytes() - 1;
            assert_eq!(named(&mut session, below).1, Some(smallest), "{what}");
            let ask = (smallest, Force::default());
            let Left { plan, out: got, .. } = admitted_in(&s, &op, ask, &mut session, &root);
            assert!(plan.fits(), "{what} at {smallest}: {plan:?}");
            let got = got.unwrap_or_else(|e| panic!("{what} at {smallest}: {e}"));
            assert!(
                got == expected || !op.deterministic(),
                "{what} at {smallest}"
            );
            drop(session);
            assert_eq!(root.used(), baseline, "{what}");
            ran += 1;
        }
    }
    assert!(ran > 30, "{ran}");
}

/// The estimate of a run's record counts the memory that the peak of the run's budget
/// measures (`docs/ux-contract.md` P-9): what the plan counts for the run's own budget,
/// without the open graph's indexes, what the session kept before the run and the memory
/// outside the ledger, which that budget never holds. So the measured peak is no more
/// than the estimate, and below it by no more than the room that the holders that are
/// not exact declare. The plan's peak is the estimate with the open graph's indexes, what
/// the session kept before the run and did not drop, and the memory outside the ledger
/// for all three. A run that counted at a checkpoint has the estimate of the plan of what
/// it counted, which is no more than its plan's.
#[test]
fn the_estimate_of_a_run_counts_what_the_peak_of_its_budget_measures() {
    let fresh = [small(), star(300), path(3000), directed(300, 900, 6)];
    let fresh = fresh.into_iter().map(|s| (s, None));
    let keeping = keeping()
        .into_iter()
        .map(|(s, _, primer, forced)| (s, Some((primer, forced))));
    let mut exact = 0;
    for (s, primer) in fresh.chain(keeping) {
        let graph = s.graph();
        let root = process(PLENTY, graph.held);
        for op in operations(s.nodes()) {
            let mut session = Session::new();
            if let Some((primer, forced)) = &primer {
                let _ = admitted_in(&s, primer, (PLENTY, *forced), &mut session, &root);
            }
            let kept = session.request(&s.lists(false), Request::default()).held;
            let ask = (PLENTY, Force::default());
            let Left { plan, figures, .. } = admitted_in(&s, &op, ask, &mut session, &root);
            let Some((estimate, measured)) = figures else {
                continue;
            };
            // What the plan counts for what the session kept and the run did not drop:
            // a holder of its phase, named as the representation.
            let names: Vec<&str> = kept
                .iter()
                .filter(|h| !plan.drops(h.rep))
                .map(|h| match h.rep {
                    Representation::Raw => "raw copy of the edges",
                    Representation::InLists => "edges turned around",
                    _ => "edges of both directions merged",
                })
                .collect();
            let phase = plan.stages().last().unwrap();
            let kept = phase.holders.iter().filter(|h| names.contains(&h.name));
            let kept: u64 = kept.map(planner::PlanHolder::planned).sum();
            let what = format!("{} on {} nodes", op.name(), s.nodes());
            let counted = op.entry().checkpoint.is_some();
            assert!(
                estimate == plan.run_bytes() || (counted && estimate < plan.run_bytes()),
                "{what}"
            );
            if !plan.bounded() {
                continue;
            }
            let room = |stage: &Stage| {
                let (_, ledger) = stage.holders.split_last().unwrap();
                ledger.iter().map(|h| h.planned() - h.least).sum::<u64>()
            };
            let room = plan.stages().iter().map(room).max().unwrap();
            assert!(
                measured <= estimate && estimate - measured <= room,
                "{what}: measured {measured}, estimated {estimate}, room {room}"
            );
            exact += usize::from(room * 10 < estimate);
            assert_eq!(kept > 0, primer.is_some(), "{what}");
            let ledger = plan.run_bytes() + graph.held + kept;
            let outside = reserve(plan.threads().get(), plan.files(), ledger);
            assert_eq!(plan.peak_bytes(), ledger + outside, "{what}");
        }
    }
    assert!(exact > 0, "no plan is exact within a tenth of its estimate");
}

/// The ledger holds what the runs of a session left held of its graph file (P-21) once,
/// from the session: beside two results of the graph that are alive, after they are
/// dropped, and until the session is. A call on the same graph does not count it as another
/// call's, and one on another graph does.
#[test]
fn the_ledger_holds_what_is_left_of_a_graph_file_once_until_its_session_ends() {
    let s = path(20_001);
    let g = s.graph();
    let root = process(PLENTY, g.held);
    let own = root.used();
    let left = reserve(0, FileBytes::mapped(g.bytes), 0) - PROCESS_RESERVE;
    let mut session = Session::new();
    let ask = |session: &Session| {
        let own = g.held + session.ledger_bytes();
        let request = session.request(&s.lists(false), Request::default());
        request.within(&root, own)
    };
    let mut results = Vec::new();
    for op in [pagerank("full"), wcc()] {
        let plan = planner::plan(&op, &g, &machine(), &ask(&session)).unwrap();
        let grant = plan.admit(&root, &mut session).unwrap();
        let lists = s.lists(grant.plan().regime() == Regime::Mapped);
        let memory = grant.memory();
        let out = execute(grant.plan(), &lists, &memory, &mut session, &|_| {}, None).unwrap();
        assert_eq!(grant.plan().files(), FileBytes::mapped(g.bytes));
        results.push((out, Arc::clone(grant.budget())));
    }
    let held = results.iter().map(|(_, run)| run.used()).sum::<u64>() - session.held_bytes();
    assert!(held > 0);
    assert_eq!(session.ledger_bytes(), session.held_bytes() + left);
    assert_eq!(root.used(), own + session.ledger_bytes() + held);
    assert_eq!(ask(&session).elsewhere, held);
    drop(results);
    assert_eq!(root.used(), own + session.ledger_bytes());
    assert_eq!(ask(&session).elsewhere, 0);
    let another = Request::default().within(&root, 0);
    assert_eq!(another.elsewhere, g.held + session.ledger_bytes());
    // An admission that the ledger refuses takes nothing for the file.
    let other = path(20_002);
    root.try_reserve("other calls", MemoryKind::Anonymous, PLENTY - root.used())
        .unwrap();
    let plan = planner::plan(
        &wcc(),
        &other.graph(),
        &machine(),
        &request(PLENTY, Force::default()),
    );
    let mut refused = Session::new();
    assert!(plan.unwrap().admit(&root, &mut refused).is_err());
    assert_eq!((refused.ledger_bytes(), root.used()), (0, PLENTY));
    drop(session);
    assert_eq!(root.used(), PLENTY - left);
}

/// A session counts what its earlier runs left held of the graph file through the system
/// (P-21): the page tables of what a run read through the map, which stay until the file
/// is unmapped, and the page cache's index of what it read through it, which stays
/// charged. So a direct stream counts the data part in neither term after a direct
/// stream, in the index after a stream through the page cache, and in both after a run
/// on the map, and its smallest budget grows by those terms. A plan that is refused
/// leaves nothing; a run refused at its checkpoint and a call planned again at its
/// admission keep what was left; a session on another graph counts only that graph.
#[test]
fn a_later_plan_counts_what_the_runs_of_its_session_left_of_the_graph_file() {
    let s = path(20_001);
    let op = pagerank("full");
    let g = GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
        ..s.graph()
    };
    let force = |regime, read_mode| Force {
        regime: Some(regime),
        read_mode,
        threads: Some(threads(1)),
        ..Force::default()
    };
    let direct = force(Regime::Streamed, Some(ReadMode::Direct));
    let plan = |session: &Session, budget, force| {
        let request = session.request(&s.lists(false), request(budget, force));
        planner::plan(&op, &g, &machine(), &request).unwrap()
    };
    let run = |session: &mut Session, budget, force| {
        let plan = plan(session, budget, force);
        let lists = s.lists(plan.regime() == Regime::Mapped);
        let memory = Memory::from(Arc::new(Budget::new(PLENTY)));
        execute(&plan, &lists, &memory, session, &|_| {}, None).map(|o| bits(&o))
    };
    let smallest = |session: &Session| {
        let refused = plan(session, 1, direct);
        let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
        (refused.files(), shortfall.smallest_budget_bytes.unwrap())
    };
    let whole = FileBytes::mapped(g.bytes);
    let rest = FileBytes::mapped(g.bytes - g.data_bytes);
    let through_cache = FileBytes {
        cached: g.bytes,
        ..rest
    };
    let fresh = |force| {
        let p = plan(&Session::new(), 1, force);
        let shortfall = p.refusal().unwrap().shortfall.as_ref().unwrap();
        shortfall.smallest_budget_bytes.unwrap()
    };
    let mut session = Session::new();
    let alone = smallest(&session);
    assert_eq!(alone, (rest, fresh(direct)));
    // A refused plan did no work.
    assert!(run(&mut session, 1, force(Regime::Mapped, None)).is_err());
    assert_eq!(smallest(&session), alone);
    let reference = run(&mut session, PLENTY, direct).unwrap();
    assert_eq!(smallest(&session), alone);

    let buffered = force(Regime::Streamed, Some(ReadMode::Buffered));
    assert_eq!(run(&mut session, PLENTY, buffered).unwrap(), reference);
    assert_eq!(smallest(&session), (through_cache, fresh(buffered)));
    // What was left stays: a direct stream gives none of it back.
    assert_eq!(run(&mut session, PLENTY, direct).unwrap(), reference);
    assert_eq!(smallest(&session).0, through_cache);

    let on_map = force(Regime::Mapped, None);
    assert_eq!(run(&mut session, PLENTY, on_map).unwrap(), reference);
    let after_map = smallest(&session);
    let terms = reserve(1, whole, 0) - reserve(1, rest, 0);
    assert_eq!(after_map.0, whole);
    assert!(
        (after_map.1 - alone.1).abs_diff(terms) <= 1,
        "{after_map:?}"
    );
    assert!(terms > 0);
    // A run that fails after it began has read the file all the same.
    let mut failed = Session::new();
    let tight = plan(&failed, PLENTY, on_map);
    let none = Memory::from(Arc::new(Budget::new(0)));
    assert!(execute(&tight, &s.lists(true), &none, &mut failed, &|_| {}, None).is_err());
    assert_eq!(smallest(&failed).0, whole);
    // A run refused at its checkpoint leaves the session what its earlier runs left.
    let counting = counting::COUNTING.call([]).unwrap();
    let ask = |budget| session.request(&s.lists(false), request(budget, on_map));
    let least = planner::plan(&counting, &g, &machine(), &ask(PLENTY)).unwrap();
    let decided = planner::plan(&counting, &g, &machine(), &ask(least.counting_bytes())).unwrap();
    assert_eq!(decided.band(), planner::Band::Checkpoint);
    let memory = Memory::from(Arc::new(Budget::new(PLENTY)));
    let refused = execute(
        &decided,
        &s.lists(true),
        &memory,
        &mut session,
        &|_| {},
        None,
    );
    let Err(RunError::Refused(refusal)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(refusal.when, planner::RefusedAt::Checkpoint);
    assert_eq!(smallest(&session), after_map);

    // A call planned again in what the ledger has left counts what its session's runs
    // left too: another call took all but the smallest budget of the direct stream.
    let budget = after_map.1 + (1 << 20);
    let root = process(budget, g.held);
    let ask = session.request(&s.lists(false), request(budget, direct));
    let first = planner::plan(&op, &g, &machine(), &ask.within(&root, g.held)).unwrap();
    assert!(first.fits() && first.peak_bytes() > after_map.1);
    root.try_reserve("another call", MemoryKind::Anonymous, budget - after_map.1)
        .unwrap();
    let grant = first.admit(&root, &mut session).unwrap();
    assert_eq!(
        (grant.plan().budget(), grant.plan().files()),
        (after_map.1, whole)
    );
    drop(grant);

    // The session is of one graph: on another it counts nothing of this one's file,
    // before its first run there and after it.
    let other = path(20_002);
    let elsewhere = GraphFacts {
        stored: g.stored,
        ..other.graph()
    };
    let apart = FileBytes::mapped(elsewhere.bytes - elsewhere.data_bytes);
    let there = |session: &Session, budget| {
        let request = session.request(&other.lists(false), request(budget, direct));
        planner::plan(&op, &elsewhere, &machine(), &request).unwrap()
    };
    assert_eq!(there(&session, 1).files(), apart);
    let p = there(&session, PLENTY);
    execute(
        &p,
        &other.lists(false),
        &memory,
        &mut session,
        &|_| {},
        None,
    )
    .unwrap();
    assert_eq!(there(&session, 1).files(), apart);
}

/// The in-lists that a session builds hold no events. Where the file lacks its in-lists and
/// some pair repeats, a call that weighs them is refused, whatever the session keeps: also
/// after a call that built them.
#[test]
fn in_lists_a_session_keeps_do_not_stand_in_for_weighted_ones() {
    let text = "0 1\n0 1\n0 1\n0 2\n1 2\n1 2\n2 0\n3 0\n3 0\n3 1\n";
    let memory = Memory::unlimited();
    let [file, _] = built(text, true, false);
    let length = file.len() as u64;
    let file = everygraph_ingest::graph::Graph::open(MemorySource::new(file), &memory).unwrap();
    let (graph, data) = (view(&file, length), file.data().unwrap());
    let events = file.events(&memory).unwrap().map(|(events, _)| events);
    assert!(graph.repeats && graph.inn.is_none() && events.is_some());
    let lists = FileAdjacency {
        file: file.container(),
        index: file.index(),
        data: &data,
        stream: None,
        inn: None,
        events: [events.as_ref(), None],
        pairs: None,
        directed: true,
    };
    let mut session = Session::new();
    let mut run = |op: &Call| {
        let ask = session.request(&lists, request(PLENTY, Force::default()));
        let plan = planner::plan(op, &graph, &machine(), &ask).unwrap();
        execute(&plan, &lists, &memory, &mut session, &|_| {}, None)
    };
    run(&strong()).unwrap();
    let weighted = call("pagerank", vec![("weight", Arg::Choice("edges"))]);
    let refused = run(&weighted);
    assert!(
        matches!(&refused, Err(RunError::Refused(r)) if r.error == "Unsupported"),
        "{refused:?}"
    );
    let kept: Vec<_> = session.held().map(|(rep, _)| rep).collect();
    assert_eq!(kept, [Representation::InLists]);
}
