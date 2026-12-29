use super::*;

/// A call whose memory another call took between its plan and its admission is planned
/// again in exactly what the ledger has left: it is granted that plan, on fewer threads,
/// down to the smallest budget of the call, and one byte below it is refused before any
/// work, naming that budget and the budget it had.
#[test]
fn a_call_whose_memory_another_took_is_planned_again_in_what_is_left() {
    let g = counted_graph(1 << 20, 1 << 27, 1 << 10, false, false);
    let op = pagerank("full");
    let ask = |root: &Budget| Request::default().within(root, g.held);
    let plan = |request: &Request| planner::plan(&op, &g, &machine(), request).unwrap();
    let alone = plan(&ask(&process(u64::MAX, g.held)));
    let peak = alone.peak_bytes();
    let smallest = plan(&request(1, Force::default()))
        .refusal()
        .and_then(|r| r.shortfall.as_ref())
        .and_then(|s| s.smallest_budget_bytes)
        .unwrap();
    assert!(alone.threads().get() > 1 && smallest < peak);
    let own = g.held + PROCESS_RESERVE;
    for taken in [
        0,
        1,
        (peak - smallest) / 2,
        peak - smallest,
        peak - smallest + 1,
    ] {
        // The ledger has room for the call alone, on all its threads.
        let root = process(peak, g.held);
        let first = plan(&ask(&root));
        assert_eq!((first.budget(), first.threads()), (peak, alone.threads()));
        root.try_reserve("another call", MemoryKind::Anonymous, taken)
            .unwrap();
        let left = peak - taken;
        match first.admit(&root, &mut Session::new()) {
            Ok(grant) => {
                let p = grant.plan();
                assert!(left >= smallest, "granted with {left} left");
                assert_eq!(p.budget(), left);
                assert_eq!(p.threads() < first.threads(), taken > 0);
                assert_eq!(root.used(), own + taken + p.peak_bytes() - own);
                assert!(p.peak_bytes() <= left);
            }
            Err(refused) => {
                assert_eq!(left, smallest - 1, "refused with {left} left");
                let refusal = refused.refusal().unwrap();
                let shortfall = refusal.shortfall.as_ref().unwrap();
                assert_eq!(shortfall.budget_bytes, left);
                // It has room for the other call too.
                assert_eq!(shortfall.elsewhere_bytes, Some(taken));
                assert_eq!(shortfall.smallest_budget_bytes, Some(smallest + taken));
                assert_eq!(refusal.when, planner::RefusedAt::Before);
                assert_eq!(root.used(), own + taken);
            }
        }
    }
}

/// A plan that drops what its session keeps is admitted after the drop: the ledger gets
/// the copy back first, and then holds the whole plan in one claim, also when it had no
/// room for the claim beside the copy.
#[test]
fn what_a_plan_drops_is_given_back_before_its_claim() {
    let s = path(20_001);
    let held = s.graph().held;
    let own = held + PROCESS_RESERVE;
    let root = process(PLENTY, held);
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let raw = Force {
        tier: Some(Tier::Raw),
        ..one
    };
    let mut session = Session::new();
    let plan = |op: &Call, budget: u64, force: Force, session: &Session| {
        let ask = session.request(&s.lists(false), request(budget, force));
        let ask = ask.within(&root, held + session.ledger_bytes());
        planner::plan(op, &s.graph(), &machine(), &ask).unwrap()
    };
    let run = |grant: &planner::Grant, session: &mut Session| {
        let lists = s.lists(grant.plan().regime() == Regime::Mapped);
        bits(
            &execute(
                grant.plan(),
                &lists,
                &grant.memory(),
                session,
                &|_| {},
                None,
            )
            .unwrap(),
        )
    };
    let first = plan(&search(0, None, "out"), PLENTY, raw, &session);
    let grant = first.admit(&root, &mut session).unwrap();
    run(&grant, &mut session);
    drop(grant);
    let copy = raw_bytes(&session).expect("the copy is built");
    let kept = session.ledger_bytes();
    assert!(kept > copy, "what the run left held of the graph file");
    assert_eq!(root.used(), own + kept);

    let core = kcore();
    let peak = plan(&core, PLENTY, one, &Session::new()).peak_bytes();
    // Other calls leave the ledger less than the plan claims, until the copy is dropped.
    let left = (peak - own).saturating_sub(kept);
    let others = PLENTY - root.used() - left;
    root.try_reserve("other calls", MemoryKind::Anonymous, others)
        .unwrap();
    let second = plan(&core, peak, one, &session);
    assert!(
        second.fits() && second.drops(Representation::Raw),
        "{second:?}"
    );
    assert_eq!(second.budget(), peak);
    let grant = second.admit(&root, &mut session).unwrap();
    assert!(raw_bytes(&session).is_none());
    assert_eq!(root.used(), others + peak);
    assert_eq!(
        run(&grant, &mut session),
        bits(&s.in_memory(&core).unwrap())
    );
}

/// A call planned again after its session dropped a copy is planned without the copy:
/// the plan that is granted neither drops it a second time nor counts it beside the run,
/// and its claim is what the plan counts.
#[test]
fn a_call_planned_again_does_not_count_what_its_session_dropped() {
    let g = counted_graph(1 << 20, 1 << 27, 1 << 10, false, false);
    let op = pagerank("full");
    let s = path(20_001);
    // A session keeps the raw copy of a small graph, built in `memory`.
    let build = |memory: &Memory, session: &mut Session| {
        let ask = request(PLENTY, raw_tier());
        let plan = planner::plan(&search(0, None, "out"), &s.graph(), &machine(), &ask).unwrap();
        execute(&plan, &s.lists(false), memory, session, &|_| {}, None).unwrap();
        raw_bytes(session).expect("the copy is built")
    };
    let copy = build(&Memory::unlimited(), &mut Session::new());
    let alone = planner::plan(&op, &g, &machine(), &Request::default()).unwrap();
    let (peak, own) = (alone.peak_bytes(), g.held + PROCESS_RESERVE);
    assert!(alone.threads().get() > 1);
    // The ledger has room for the call on all its threads, and not for the copy too.
    let root = process(peak + copy / 2, g.held);
    let mut session = Session::new();
    let inside = Arc::new(Budget::within(&root, u64::MAX, 0).unwrap());
    assert_eq!(build(&Memory::from(inside), &mut session), copy);
    assert_eq!(root.used(), own + copy);
    let ask = Request {
        held: vec![planner::Held {
            rep: Representation::Raw,
            bytes: copy,
            usable: true,
        }],
        ..Request::default()
    }
    .within(&root, g.held + copy);
    let first = planner::plan(&op, &g, &machine(), &ask).unwrap();
    assert!(
        first.fits() && first.drops(Representation::Raw),
        "{first:?}"
    );
    assert_eq!(
        (first.threads(), first.peak_bytes()),
        (alone.threads(), peak)
    );
    // Another call takes what the copy gives back, and more.
    root.try_reserve("another call", MemoryKind::Anonymous, copy)
        .unwrap();
    let grant = first.admit(&root, &mut session).unwrap();
    let p = grant.plan();
    assert!(raw_bytes(&session).is_none());
    assert!(
        p.threads() < first.threads() && !p.drops(Representation::Raw),
        "{p:?}"
    );
    assert_eq!(beside(p), Vec::<&str>::new(), "{p:?}");
    assert_eq!(root.used(), copy + p.peak_bytes());
}

/// Work that makes no choice, as the opening of a graph, beside another call: from its start the
/// ledger holds all that it takes, so that a second piece of work is refused for that, with a budget
/// that works beside it, and has the ledger once the first is done. What the first made stays in
/// the ledger until it is dropped. Kills work that is looked at and not claimed, a claim without its
/// reserve, and one that is never given back.
#[test]
fn work_of_a_known_size_takes_all_of_it_before_it_starts() {
    let bytes = 1 << 20;
    let work = |own| Fixed {
        operation: "open",
        holds: vec![("open graph", own), ("identifiers", bytes)],
        files: FileBytes::mapped(1 << 30),
        before: None,
    };
    let needs = work(0).smallest();
    assert!(needs > PROCESS_RESERVE + bytes + (2 << 20));
    let given = |budget| Some((budget, Origin::Argument));
    let root = process(needs, 0);
    let at_first = root.used();
    let hold = |budget: &Arc<Budget>| {
        let memory = Memory::from(Arc::clone(budget));
        memory
            .reserve("a part", MemoryKind::Anonymous, bytes / 2)
            .unwrap()
    };
    let made = work(0).within(given(needs), (&root, 0), None, |budget| {
        assert_eq!(root.used() - at_first, needs - PROCESS_RESERVE);
        let made = hold(budget);
        let twice = work(0)
            .within(given(needs), (&root, 0), None, |_| ())
            .unwrap_err();
        let shortfall = twice.shortfall.as_ref().unwrap();
        let others = needs - PROCESS_RESERVE;
        let (held, named) = (shortfall.elsewhere_bytes, shortfall.smallest_budget_bytes);
        assert_eq!((held, named), (Some(others), Some(needs + others)));
        assert_eq!(twice.ways_forward[0].change, Change::Later);
        assert_eq!(root.used() - at_first, others, "a refusal takes nothing");
        made
    });
    let made = made.unwrap();
    assert_eq!(root.used() - at_first, bytes / 2);

    // What the ledger holds already of the work is not taken again.
    let own = root.used() - at_first;
    let after = work(own).smallest();
    root.raise_to(after);
    let again = work(own).within(given(after), (&root, own), None, |_| root.used() - at_first);
    assert_eq!(again.unwrap(), after - PROCESS_RESERVE);
    drop(made);
    assert_eq!(root.used(), at_first);

    // A default is what the process has, and only a budget that is given raises that.
    let root = process(needs - 1, 0);
    let more = |from| work(0).within(Some((2 * needs, from)), (&root, 0), None, |_| root.limit());
    for asked in [None, Some((2 * needs, Origin::Default))] {
        let refused = work(0).within(asked, (&root, 0), None, |_| ()).unwrap_err();
        let shortfall = refused.shortfall.as_ref().unwrap();
        assert_eq!(shortfall.budget_bytes, needs - 1);
        assert_eq!(shortfall.smallest_budget_bytes, Some(needs));
        assert_eq!(root.limit(), needs - 1);
    }
    assert_eq!(more(Origin::Environment).unwrap(), 2 * needs);
}

/// What a kernel says it counted for a holder: nothing, little, or any count.
fn count() -> impl Strategy<Value = Option<u64>> {
    prop_oneof![
        Just(None),
        (0..4096_u64).prop_map(Some),
        (0..1_u64 << 44).prop_map(Some)
    ]
}

/// What a thread found of its call: its number, what went wrong, and for a call that was
/// refused the smallest budget its refusal names.
type Outcome = (usize, Result<(), String>, Option<Option<u64>>);

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    /// Calls admitted at once from several threads into one ledger (ADR 0031, "The guarantee
    /// of memory"), on synthetic counts: each plans in what the ledger has left, at its default
    /// or at a budget it asks for, and is granted or refused before any work. The grants
    /// together stay within the ledger: every call that was granted then reserves all
    /// that its plan counts, or its whole budget when it is decided at its checkpoint, at
    /// the same time as the others, and none is refused. A call
    /// that was refused names a smallest budget, at which it is admitted once the others
    /// have given their grants back. At the end the ledger holds what it held before.
    #[test]
    fn calls_admitted_at_once_are_never_granted_what_only_one_can_have(
        g in counts(),
        calls in prop::collection::vec((any::<prop::sample::Index>(), 0..5_u64), 2..7),
        share in 1..40_u64,
    ) {
        let ops = operations(g.nodes);
        let ask = |budget: Option<u64>, root: &Budget| Request {
            memory: budget.map(|b| (b, Origin::Argument)),
            ..Request::default()
        }
        .within(root, g.held);
        let plan = |op: &Call, request: &Request| planner::plan(op, &g, &machine(), request).unwrap();
        let unlimited = process(u64::MAX, g.held);
        let peaks: Vec<u64> = calls
            .iter()
            .map(|(pick, _)| plan(&ops[pick.index(ops.len())], &ask(None, &unlimited)).peak_bytes())
            .collect();
        // A ledger that holds from a tenth of the largest call to all of them.
        let all: u64 = peaks.iter().sum();
        let limit = (all / 10 * share / 4).max(PROCESS_RESERVE + g.held + 1);
        let root = process(limit, g.held);
        let baseline = root.used();
        let (start, hold) = (std::sync::Barrier::new(calls.len()), std::sync::Barrier::new(calls.len()));
        // A thread that panics between the barriers leaves the others waiting: each
        // returns what it found instead.
        let outcomes: Vec<Outcome> =
            std::thread::scope(|scope| {
                let threads: Vec<_> = calls
                    .iter()
                    .enumerate()
                    .map(|(i, (pick, part))| {
                        let (root, ops, peaks, start, hold) = (&root, &ops, &peaks, &start, &hold);
                        let (ask, plan) = (&ask, &plan);
                        scope.spawn(move || {
                            let op = &ops[pick.index(ops.len())];
                            // Its default, or a part of what it needs with all its threads.
                            let budget = (*part > 0).then(|| (peaks[i] / 4 * part).min(limit));
                            start.wait();
                            let admitted =
                                plan(op, &ask(budget, root)).admit(root, &mut Session::new());
                            let used = admitted.as_ref().map(|grant| {
                                let p = grant.plan();
                                let claim = p.peak_bytes().min(p.budget());
                                let ledger = (claim - p.reserve()).saturating_sub(g.held);
                                let run = grant.memory().reserve("its run", MemoryKind::Anonymous, ledger);
                                (p.fits() && p.counting_bytes() <= p.budget(), run)
                            });
                            hold.wait();
                            let found = match &used {
                                Ok((false, _)) => Err(format!("{}: granted a plan that does not fit", op.name())),
                                Ok((_, Err(e))) => Err(format!("{} was granted, then: {e}", op.name())),
                                _ if root.used() > root.limit() => Err("the ledger is past its limit".to_owned()),
                                _ => Ok(()),
                            };
                            drop(used);
                            let named = admitted
                                .err()
                                .map(|p| p.refusal().and_then(|r| r.shortfall.as_ref()?.smallest_budget_bytes));
                            (i, found, named)
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
        for (_, found, _) in &outcomes {
            prop_assert_eq!(found, &Ok(()));
        }
        let refused = outcomes.into_iter().filter_map(|(i, _, named)| Some((i, named?)));
        prop_assert_eq!(root.used(), baseline);
        for (i, named) in refused {
            let op = &ops[calls[i].0.index(ops.len())];
            // No budget is named for an operation that cannot run, or has no bound.
            let Some(smallest) = named else { continue };
            let grant = plan(op, &ask(Some(smallest), &root)).admit(&root, &mut Session::new());
            prop_assert!(grant.is_ok(), "{} at its smallest budget {smallest}", op.name());
            drop(grant);
            prop_assert_eq!(root.used(), baseline);
        }
    }

    /// The plan of a run with what it counted at its checkpoint, on synthetic counts,
    /// for the two operations made here, at budgets from below what the run holds until
    /// its checkpoint to above its peak, with a representation the session may keep, and
    /// whatever the kernel says it counted. It is the plan of the run as it runs, when that
    /// fits; else the run begins again on fewer threads or without what the session keeps,
    /// or is refused. It is no less than what the run holds until its checkpoint on its
    /// threads, so no run is refused before any work that would have fitted. It counts nothing that the session dropped when
    /// the run was admitted, and drops nothing more. A plan goes to its checkpoint
    /// exactly when it is admitted with its peak above the budget or without a bound, and
    /// one without a bound keeps nothing beside the run. With counts within the entry's
    /// bounds, the plan of what the run counted is within the plan; and the budget that a
    /// refusal there names is the smallest at which a run that counts the same ends.
    #[test]
    fn the_plan_of_what_a_run_counted_is_between_what_it_held_and_its_plan(
        g in counts(),
        pick in 0..8_usize,
        part in 0..48_u64,
        (kept, spare) in (count(), count()),
        held in prop::option::of((0..3_usize, 1..1_u64 << 30, any::<bool>())),
    ) {
        use counting::{COUNTING, GATHERING, KEPT};

        let mut ops = COUNTING.variants(0);
        ops.extend(GATHERING.variants(0));
        let (op, bound) = (&ops[pick], pick < 4);
        let held: Vec<planner::Held> = held
            .into_iter()
            .map(|(rep, bytes, usable)| planner::Held { rep: Representation::ALL[rep], bytes, usable })
            .collect();
        let ask = |budget: u64| Request { held: held.clone(), ..request(budget, Force::default()) };
        let wide = planner::plan(op, &g, &machine(), &ask(u64::MAX)).unwrap();
        let (low, high) = (wide.counting_bytes() / 2, wide.peak_bytes());
        let budget = low.saturating_add((high - low).saturating_mul(part) / 32);
        let p = planner::plan(op, &g, &machine(), &ask(budget)).unwrap();
        let ahead = p.fits() && (p.peak_bytes() > p.budget() || !p.bounded());
        prop_assert_eq!(p.band() == planner::Band::Checkpoint, ahead, "{:?}", p);
        prop_assert_eq!(p.bounded(), bound);
        prop_assert!(bound || beside(&p).is_empty(), "{:?}", p);

        let said: Vec<(&str, Holds)> = [(KEPT, kept), ("spare", spare)]
            .into_iter()
            .filter_map(|(name, bytes)| Some((name, Holds::exactly(bytes?))))
            .collect();
        let c = p.counted(&said);
        // Whether the counts are within the bounds the entry declares.
        let (n, m) = (u64::from(g.nodes), g.entries);
        let within = kept.is_none_or(|k| k <= 8 * (n + m)) && spare.is_none_or(|s| s <= 64 * n);
        prop_assert_eq!((c.regime(), c.tier()), (p.regime(), p.tier()));
        prop_assert_eq!(c.counting_bytes(), c.peak_bytes());
        prop_assert_eq!(c.bounded(), bound || kept.is_some());
        prop_assert_eq!(c.fits(), c.goes_on() || c.begins_again());
        if !c.goes_on() {
            // The run ends there: it begins again in strictly less, or what the refusal
            // names is more than the budget.
            let less = (c.threads(), c.window(), beside(&c).len());
            let was = (p.threads(), p.window(), beside(&p).len());
            prop_assert!(!c.fits() || (less != was && less.0 <= was.0), "{:?}\n{:?}", p, c);
            let named = c.refusal().and_then(|r| r.shortfall.as_ref());
            prop_assert!(named.is_none_or(|s| s.needs_bytes > budget), "{:?}", c);
            let named = named.and_then(|s| s.smallest_budget_bytes);
            if let Some(smallest) = named.filter(|_| within || !bound) {
                let ends = |budget| {
                    let p = planner::plan(op, &g, &machine(), &ask(budget)).unwrap();
                    p.fits() && p.counted(&said).fits()
                };
                prop_assert_eq!((ends(smallest - 1), ends(smallest)), (false, true), "{:?}", c);
            }
            return Ok(());
        }
        prop_assert_eq!((c.threads(), c.window()), (p.threads(), p.window()));
        // A run under way drops nothing, and holds what it held when it was admitted.
        prop_assert_eq!(beside(&c), beside(&p), "{:?}\n{:?}", p, c);
        prop_assert!(Representation::ALL.iter().all(|&rep| !c.drops(rep)), "{:?}", c);
        prop_assert!(c.peak_bytes() >= p.counting_bytes(), "{:?}\n{:?}", p, c);
        if bound && within {
            prop_assert!(c.peak_bytes() <= p.peak_bytes(), "{:?}\n{:?}", p, c);
        }
    }

    /// A call inside a ledger plans in the smaller of its budget and what the ledger
    /// leaves it; its default is the default of the system's figures now, so a later
    /// call is bounded by what is available when it starts, not when the process took its
    /// budget.
    #[test]
    fn a_call_inside_a_ledger_plans_in_what_the_ledger_and_the_system_leave(
        g in counts(),
        pick in any::<prop::sample::Index>(),
        (limit, elsewhere, available) in (0..1_u64 << 40, 0..1_u64 << 40, 0..1_u64 << 40),
        asked in prop::option::of(0..1_u64 << 40),
    ) {
        let ops = operations(g.nodes);
        let op = &ops[pick.index(ops.len())];
        let total = 1 << 41;
        let figures = SystemMemory::new(total, available, None, None);
        let m = Machine { memory: Some(figures), ..machine() };
        let limit = limit.max(PROCESS_RESERVE + g.held + elsewhere);
        let root = process(limit, g.held);
        root.try_reserve("other calls", MemoryKind::Anonymous, elsewhere).unwrap();
        let request = Request {
            memory: asked.map(|b| (b, Origin::Argument)),
            ..Request::default()
        }
        .within(&root, g.held);
        prop_assert_eq!(request.elsewhere, elsewhere);
        let p = planner::plan(op, &g, &m, &request).unwrap();
        let room = limit.max(asked.unwrap_or(0)) - elsewhere;
        // Alone, its default is the system's.
        let alone = planner::plan(op, &g, &m, &Request::default()).unwrap();
        let budget = asked.unwrap_or_else(|| alone.budget());
        prop_assert_eq!(p.budget(), budget.min(room));
    }
}

/// The blocks that a process keeps after it freed them leave room for the whole reserve
/// of a call, not for the process's part alone. With more freed blocks than its budget has
/// room for, every operation runs on one thread at its smallest budget, 1 MiB above it and
/// at twice it, on the file's map, in a stream and on the raw copy: after each reservation
/// the ledger, the blocks and the reserve are within the budget. So they are for a run that
/// holds more than its plan's peak counts, the strong components of a graph that has
/// many; and once the call has ended and its result is alive, for what the open file still
/// holds. Once the result is gone, the blocks have all the room that the ledger leaves.
#[test]
fn kept_blocks_leave_room_for_the_whole_reserve_of_a_call() {
    static FULL: Full = Full::new();
    let pages = Pages::new("full", &Global).keeping(&FULL);
    let (mut ran, mut grew) = (Vec::new(), 0);
    for s in [path(3_000), directed(300, 900, 6), cycles(2_000)] {
        let (g, heap) = (s.graph(), s.lists(false));
        for op in operations(s.nodes()) {
            for (regime, tier) in [
                (Regime::Mapped, None),
                (Regime::Mapped, Some(Tier::Raw)),
                (Regime::Streamed, None),
            ] {
                let force = Force {
                    regime: Some(regime),
                    tier,
                    threads: Some(threads(1)),
                    ..Force::default()
                };
                let plan = |budget| {
                    let ask = Session::new().request(&heap, request(budget, force));
                    planner::plan(&op, &g, &machine(), &ask).unwrap()
                };
                let shortfall = plan(1).refusal().and_then(|r| r.shortfall.clone());
                let Some(smallest) = shortfall.and_then(|s| s.smallest_budget_bytes) else {
                    continue;
                };
                for budget in [smallest, smallest + (1 << 20), 2 * smallest] {
                    let what = format!("{} at {budget}: {force:?}", op.name());
                    let root = planner::process_ledger(budget, pages).unwrap();
                    let graph = Memory::from(Arc::clone(&root));
                    let graph = graph
                        .reserve("a graph", MemoryKind::Anonymous, g.held)
                        .unwrap();
                    let mut session = Session::new();
                    let grant = plan(budget).admit(&root, &mut session).expect(&what);
                    let hook = WithinBudget {
                        budget,
                        pages: &FULL,
                        beside: g.held,
                        files: grant.plan().files(),
                        seen: AtomicU64::new(0),
                    };
                    hook.check(g.held, 1);
                    let run = Hooked::new(Arc::clone(grant.budget()), hook);
                    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
                    let out = execute(
                        grant.plan(),
                        &lists,
                        &run.memory(),
                        &mut session,
                        &|_| {},
                        None,
                    )
                    .expect(&what);
                    let counted = grant.plan().peak_bytes() - grant.plan().reserve();
                    grew += u64::from(grant.peak() > counted);
                    drop(grant);
                    let rows = Memory::from(Arc::new(Budget::within(&root, budget, 0).unwrap()));
                    let row = || rows.reserve("a row", MemoryKind::Anonymous, 1).unwrap();
                    let first = row();
                    let files = session.ledger_bytes() - session.held_bytes();
                    run.hook.check(root.used() - PROCESS_RESERVE - files, 0);
                    ran.push((regime, tier, run.hook.seen.load(Ordering::Relaxed)));
                    drop((out, run, session, first));
                    let last = row();
                    assert_eq!(FULL.left(), budget - root.used(), "{what}");
                    drop((last, graph));
                }
            }
        }
    }
    for regime in [
        (Regime::Mapped, None),
        (Regime::Mapped, Some(Tier::Raw)),
        (Regime::Streamed, None),
    ] {
        let of = ran.iter().filter(|(r, t, _)| (*r, *t) == regime);
        let reservations: u64 = of.map(|(_, _, seen)| seen).sum();
        assert!(reservations > 100, "{regime:?}: {reservations}");
    }
    assert!(grew > 0, "no run held more than its plan counts");
}

/// Each call alive on one ledger holds a reserve of its own there, and nothing else of its
/// claim before it reserves: the blocks that the process keeps have the rest. A call that
/// ends gives back the part of its threads.
#[test]
fn calls_alive_together_each_hold_their_whole_reserve() {
    static FULL: Full = Full::new();
    let pages = Pages::new("full", &Global).keeping(&FULL);
    let root = planner::process_ledger(PLENTY, pages).unwrap();
    let g = counted_graph(1 << 20, 1 << 27, 1 << 10, false, false);
    root.try_reserve("a graph", MemoryKind::Anonymous, g.held)
        .unwrap();
    let mut held = g.held + PROCESS_RESERVE;
    let (mut grants, mut sessions) = (Vec::new(), Vec::new());
    for (op, on) in [(pagerank("full"), 8), (wcc(), 3), (kcore(), 1)] {
        let force = Force {
            threads: Some(threads(on)),
            ..Force::default()
        };
        let plan = planner::plan(&op, &g, &machine(), &request(PLENTY, force)).unwrap();
        assert_eq!(plan.band(), Band::Run);
        let mut session = Session::new();
        let grant = plan.admit(&root, &mut session).unwrap();
        held += plan.reserve() - PROCESS_RESERVE;
        assert_eq!(FULL.left(), PLENTY - held, "{}", op.name());
        grants.push(grant);
        sessions.push(session);
    }
    let reserved = root.used();
    let first = grants.remove(0);
    let (plan, run) = (first.plan().clone(), Arc::clone(first.budget()));
    let result = Memory::from(run)
        .reserve("a result", MemoryKind::Anonymous, 1_000)
        .unwrap();
    drop(first);
    // The ledger has the whole claim back but the result and what its session holds of the
    // graph file, and holds no reserve of threads.
    let files = sessions[0].ledger_bytes();
    assert_eq!(files, reserve(0, plan.files(), 0) - PROCESS_RESERVE);
    assert_eq!(
        root.used(),
        reserved - (plan.peak_bytes() - PROCESS_RESERVE - g.held) + files + 1_000
    );
    held -= plan.reserve() - files - reserve(0, FileBytes::NONE, g.held + 1_000);
    root.try_reserve("a row", MemoryKind::Anonymous, 1).unwrap();
    assert_eq!(FULL.left(), PLENTY - held - 1_001);
    drop(result);
    drop((grants, sessions));
    assert_eq!(root.used(), g.held + PROCESS_RESERVE + 1);
}
