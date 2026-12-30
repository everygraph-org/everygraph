use super::*;

// ---- Admission ------------------------------------------------------------------------

/// A plan decided after counting says in its document what it counts, the text of
/// `everygraph-host` draws from; and at the checkpoint, the refusal of what the run
/// counted, with one budget on the threads it was forced to.
#[test]
fn a_plan_decided_after_counting_says_what_it_counts() {
    use counting::KEPT;

    let op = counting::COUNTING.call([]).unwrap();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let g = counted_graph(1 << 20, 1 << 24, 1000, false, false);
    let plenty = planner::plan(&op, &g, &machine(), &request(PLENTY, one)).unwrap();
    let budget = plenty.counting_bytes().midpoint(plenty.peak_bytes());
    let p = planner::plan(&op, &g, &machine(), &request(budget, one)).unwrap();
    assert_eq!(p.band(), planner::Band::Checkpoint);
    let doc = json(&p.to_json());
    assert_eq!(doc["checkpoint"]["counts"], "the kept lists", "{doc}");
    // The run counts more than the budget holds: refused there, with what it counted,
    // and one budget on the thread it runs on.
    let refused = p.counted(&[(KEPT, Holds::exactly(8 << 24))]);
    let r = refused.refusal().unwrap();
    let s = r.shortfall.as_ref().unwrap();
    assert_eq!(
        (r.cause, r.when, &s.parts),
        (Cause::Budget, RefusedAt::Checkpoint, &None)
    );
    assert_eq!(s.smallest_budget_bytes, Some(s.needs_bytes));
    let ways: Vec<(Change, WayNote)> = r
        .ways_forward
        .iter()
        .map(|w| (w.change.clone(), w.note))
        .collect();
    let smallest = WayNote::Smallest {
        counted: true,
        threads: None,
    };
    assert_eq!(ways, [(memory(s.needs_bytes), smallest)]);
}

/// The change of a budget of `bytes`.
fn memory(bytes: u64) -> Change {
    Change::Budget {
        memory: Some(bytes),
        threads: None,
    }
}

/// A run admitted to its checkpoint on all the threads that the call takes, for what it
/// holds until there fits on them, and refused there: the sentence says what it counted on
/// the fewest threads, on which it could have gone on, and when the budget for all the
/// threads rounds above the smallest, the refusal offers both (P-14), as before any work.
#[test]
fn a_refusal_at_the_checkpoint_offers_the_budget_for_all_threads() {
    use counting::KEPT;

    let op = counting::TALLYING.call([]).unwrap();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let g = counted_graph(1 << 20, 1 << 24, 1000, false, false);
    let alone = planner::plan(&op, &g, &machine(), &request(PLENTY, one)).unwrap();
    let budget = alone.counting_bytes().midpoint(alone.peak_bytes());
    let p = planner::plan(&op, &g, &machine(), &request(budget, Force::default())).unwrap();
    assert_eq!(
        (p.band(), p.threads()),
        (planner::Band::Checkpoint, threads(16))
    );
    let counted = [(KEPT, Holds::exactly(8 << 24))];
    let refused = p.counted(&counted);
    let least = planner::plan(&op, &g, &machine(), &request(budget, one)).unwrap();
    let r = refused.refusal().unwrap();
    let s = r.shortfall.as_ref().unwrap();
    let needs = (r.when, s.needs_bytes, s.threads);
    let on_one = least.counted(&counted).peak_bytes();
    assert_eq!(needs, (RefusedAt::Checkpoint, on_one, 16));
    assert_eq!(s.smallest_budget_bytes, Some(on_one));
    let ways: Vec<(u64, WayNote)> = r
        .ways_forward
        .iter()
        .map(|w| (planner::rounded(w.needs_bytes.unwrap()), w.note))
        .collect();
    let smallest = WayNote::Smallest {
        counted: true,
        threads: Some(1),
    };
    assert_eq!(
        ways,
        [(250_000_000, smallest), (540_000_000, WayNote::ForAll(16))]
    );
}

/// The hook of a run. Each time the run gives back what it does not need, it notes what the
/// process's ledger holds for it beyond `before`, and another call takes all that the ledger
/// has left: from there on only the run's claim pays.
struct Watch {
    root: Arc<Budget>,
    before: u64,
    others: Mutex<Vec<everygraph_core::Reservation>>,
    claims: Mutex<Vec<u64>>,
}

impl Watch {
    /// Another call takes all that the ledger has left; what it holds for the run.
    fn takes_the_rest(&self) -> u64 {
        let (used, left) = (self.root.used(), self.root.limit() - self.root.used());
        let mut others = self.others.lock().unwrap();
        let held: u64 = others.iter().map(everygraph_core::Reservation::bytes).sum();
        let ledger = Memory::from(Arc::clone(&self.root));
        let other = ledger.reserve("another call", MemoryKind::Anonymous, left);
        others.push(other.unwrap());
        used - held - self.before
    }
}

impl Hook for Watch {
    fn counted(&self) {
        let claim = self.takes_the_rest();
        self.claims.lock().unwrap().push(claim);
    }
}

/// A clock whose wall stands still. The processor time of each thread moves on by 1 at each
/// reading of any of them: the time of a pool of n threads, read when its work begins and when
/// it ends, is n for each of its threads.
#[derive(Default)]
struct Readings(AtomicU64);

impl Clock for Readings {
    fn now_ns(&self) -> u64 {
        0
    }

    fn thread_cpu_ns(&self) -> Option<u64> {
        Some(self.0.fetch_add(1, Ordering::Relaxed))
    }
}

/// What a call left: the result's bits or the error of its run, the estimate and the threads
/// that its run recorded, the phases that began, the plans that it was told of at its
/// counts, each with the one that it followed, what the process's ledger held for it when it
/// was admitted and once it had given back what it does not need, and what its session keeps
/// once its grant was dropped.
struct Admitted {
    plan: Plan,
    out: Result<Vec<u64>, RunError>,
    estimate: Option<u64>,
    threads: Option<u32>,
    began: Vec<&'static str>,
    told: Vec<Plan>,
    claimed: u64,
    counted: Option<u64>,
    left: u64,
}

/// Plans `op` on `s` under `budget` with `force` inside `root`, admits it and runs it in
/// its grant; the refusal of a plan that is not admitted. As its first phase begins,
/// another call takes all that the ledger has left, and a later call does so again each time
/// the run gives some back ([`Watch`]): an admitted call has its claim, and needs no more.
/// When the call is over, the ledger holds for it what its session keeps, and its processor
/// time is that of every pool that it began on.
fn admitted(
    s: &Stored,
    op: &Call,
    (budget, force): (u64, Force),
    root: &Arc<Budget>,
) -> Result<Admitted, Box<Refusal>> {
    let mut session = Session::new();
    let ask = request(budget, force).within(root, s.graph().held);
    let plan = planner::plan(op, &s.graph(), &machine(), &ask).unwrap();
    let before = root.used();
    let grant = plan
        .admit(root, &mut session)
        .map_err(|refused| Box::new(refused.refusal().unwrap().clone()))?;
    let claimed = root.used() - before;
    let (began, told) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
    let watch = Hooked::new(
        Arc::clone(grant.budget()),
        Watch {
            root: Arc::clone(root),
            before,
            others: Mutex::default(),
            claims: Mutex::default(),
        },
    );
    let memory = watch.memory();
    let follow = Follow {
        stop: None,
        begin: &|p, _| {
            let mut began = began.lock().unwrap();
            if began.is_empty() {
                watch.hook.takes_the_rest();
            }
            began.push(p.name);
        },
        counted: &|was, p| {
            let mut told = told.lock().unwrap();
            let before = told.last().unwrap_or(grant.plan());
            let of = |p: &Plan| (p.counting_bytes(), p.peak_bytes(), p.threads());
            assert_eq!(of(was), of(before), "{}", op.name());
            told.push(p.clone());
        },
        clock: Some(&Readings::default()),
        watch: &Arc::default(),
    };
    let out = execute_then(grant.plan(), &lists, &memory, &mut session, &follow, Ok);
    let run = out.as_ref().ok().map(|o| o.run.clone());
    let out = out.map(|o| bits(&o));
    let (began, told) = (began.into_inner().unwrap(), told.into_inner().unwrap());
    if let Some(run) = &run {
        let pools = told.iter().filter(|p| p.begins_again());
        let squared = |p: &Plan| (p.threads().get() as u64).pow(2);
        let spent = squared(grant.plan()) + pools.map(squared).sum::<u64>();
        assert_eq!(run.cpu_ns, Some(spent), "{}", op.name());
    }
    assert!(grant.peak() <= grant.plan().budget(), "{}", op.name());
    // The peak of the grant is the peak of the run's budget and the open graph beside it.
    let beside = s.graph().held;
    assert_eq!(
        grant.peak(),
        grant.budget().peak() + beside,
        "{}",
        op.name()
    );
    let counted = watch.hook.claims.lock().unwrap().last().copied();
    watch.hook.others.lock().unwrap().clear();
    let plan = grant.plan().clone();
    drop((memory, grant));
    assert_eq!(
        root.used() - before,
        session.ledger_bytes(),
        "{}",
        op.name()
    );
    Ok(Admitted {
        plan,
        out,
        estimate: run.as_ref().and_then(|r| r.estimate),
        threads: run.as_ref().and_then(|r| r.threads),
        began,
        told,
        claimed,
        counted,
        left: session.held_bytes(),
    })
}

/// What a run on `s` whose record's estimate is `estimate` holds of the ledger beyond what
/// the ledger held before it, once it has counted: the estimate, which counts the run's
/// own budget, and the memory outside the ledger beside it and the open graph, without
/// the process's part.
fn claim_of(plan: &Plan, s: &Stored, estimate: u64) -> u64 {
    let graph = s.graph();
    let outside = reserve(plan.threads().get(), plan.files(), estimate + graph.held);
    estimate + outside - PROCESS_RESERVE
}

/// A directed graph whose file holds no in-lists: a run that needs them builds them.
fn one_way(n: u32, m: usize, seed: u64) -> Stored {
    Stored {
        inn: None,
        ..directed(n, m, seed)
    }
}

/// `op` with one iteration, which counts twice at the most: a later one counts again, and
/// `the_communities_of_the_corpus_end_at_what_their_counts_name` follows every count.
fn counted_twice(op: Call) -> Call {
    match op.name() {
        "communities" => op.with("quality", Arg::Choice("low")).unwrap(),
        _ => op,
    }
}

/// Admission in three bands (ADR 0031, step 1; ux-contract P-22), for every entry that
/// declares a checkpoint and has a bound, the registry's and two made here, on several
/// graphs, also on a raw copy and on in-lists that the run builds first. With `high` the
/// plan's peak and `least` what it holds until its checkpoint: a budget of `high` runs;
/// one below `least` is refused before any work, with both figures and no smallest budget;
/// one in between runs to the checkpoint, and there goes on, or is refused with `when:
/// "checkpoint"`. A run that counts at once is refused with the exact smallest budget S:
/// every budget below S is refused there naming S, and S runs, holding S of the ledger from
/// there on. One that counts twice is refused at the first count below X, the least that this
/// count is sure of, naming X and the most Y; from X on it goes on, and is refused at the
/// second below S, or runs. A call that is not deterministic is refused at the same budgets,
/// naming no smallest and `high` as the most. A grant holds the whole budget until the run is decided; a run
/// that counted holds the plan of what it counted, or from Y on the plan of Y, and the ledger
/// has the rest for other calls. A refusal at either point leaves the ledger at what it
/// held before the call, whatever the run built, and the graph file byte for byte,
/// which `verify --deep` accepts. Kills a second count that is refused with the figures of
/// the first, a run that goes on at the first without the room of X, and a run past Y that
/// is decided again.
#[test]
fn a_call_with_a_checkpoint_is_admitted_in_three_bands_and_refused_without_a_trace() {
    use everygraph_format::verify::{Depth, verify};

    let mut entries = everygraph_engine::operations();
    entries.extend([&counting::COUNTING, &counting::SPLITTING]);
    let mut decided = [0, 0, 0, 0];
    let mut reasons = 0;
    let graphs = [
        (small(), Force::default()),
        (star(300), Force::default()),
        (path(300), Force::default()),
        (band(2000), Force::default()),
        (path(3000), raw_tier()),
        (star(300), raw_tier()),
        (one_way(3000, 4000, 7), Force::default()),
    ];
    for (s, force) in graphs {
        let file = s.file.source().as_slice().unwrap().to_vec();
        let held = s.graph().held;
        let own = held + PROCESS_RESERVE;
        let calls = entries
            .iter()
            .filter(|e| e.checkpoint.is_some())
            .flat_map(|e| e.variants(s.nodes() / 2))
            .map(counted_twice);
        for op in calls {
            let what = format!(
                "{} {:?} on {} nodes, {:?}",
                op.name(),
                op.parameters(),
                s.nodes(),
                force.tier
            );
            let root = process(PLENTY, held);
            let baseline = root.used();
            let unchanged = |what: &str| {
                assert_eq!(root.used(), baseline, "{what}");
                assert_eq!(s.file.source().as_slice().unwrap(), &file[..], "{what}");
                let source = MemorySource::new(file.clone());
                let report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
                assert!(report.is_intact(), "{what}");
            };
            let wide = admitted(&s, &op, (PLENTY, force), &root).unwrap();
            let expected = wide.out.unwrap();
            let (least, high) = (wide.plan.counting_bytes(), wide.plan.peak_bytes());
            assert!(least < high, "{what}: nothing to count");
            assert_eq!(wide.plan.band(), planner::Band::Run, "{what}");
            let phases = wide.plan.phases().len();
            let builds = force.tier.is_some() || s.directed;
            assert_eq!(phases > 1, builds, "{what}");
            assert_eq!(wide.left > 0, builds, "{what}");

            // Within the budget: it runs, on a claim of its peak, lowered to the plan of
            // what it counted once it has.
            let fits = admitted(&s, &op, (high, force), &root).unwrap();
            assert_eq!(fits.plan.band(), planner::Band::Run, "{what}");
            assert_eq!(fits.claimed, high - own, "{what}");
            let claim = fits.estimate.map(|e| claim_of(&fits.plan, &s, e));
            assert_eq!(fits.counted, claim, "{what}");
            assert_eq!(fits.out.unwrap(), expected, "{what}");

            // The least above the budget: refused before any work.
            let refused = admitted(&s, &op, (least - 1, force), &root).err().unwrap();
            assert_eq!(refused.when, planner::RefusedAt::Before, "{what}");
            let s_ = refused.shortfall.as_ref().unwrap();
            let named = (s_.needs_bytes, s_.at_most_bytes, s_.smallest_budget_bytes);
            assert_eq!(named, (least, Some(high), None), "{what}");
            let ways: Vec<_> = (refused.ways_forward.iter())
                .map(|w| (w.needs_bytes, w.note))
                .take(2)
                .collect();
            let both = [
                (Some(high), WayNote::Enough(None)),
                (Some(least), WayNote::AtLeast(None)),
            ];
            let apart = planner::rounded(least) != planner::rounded(high);
            assert_eq!(ways[..], both[..1 + usize::from(apart)], "{what}");
            assert!(!refused.to_json().contains("\"when\""), "{what}");
            unchanged(&what);

            // In between: decided at the checkpoint, with the exact smallest budget.
            let (mut exact, mut smallest) = (None, None);
            let mut first = None;
            let step = ((high - least) / 16).max(1);
            let mut budgets: Vec<u64> = (least..high).step_by(step as usize).collect();
            budgets.push(high - 1);
            for b in budgets {
                let run = admitted(&s, &op, (b, force), &root).unwrap();
                assert_eq!(run.plan.band(), planner::Band::Checkpoint, "{what} at {b}");
                assert_eq!(run.claimed, b - own, "{what} at {b}");
                assert_eq!(run.began.len(), phases, "{what} at {b}");
                let doc = json(&run.plan.to_json());
                check_schema("plan:1", &doc);
                let peak = &doc["estimate"]["peak_memory_bytes"];
                assert_eq!(
                    (doc["fits"].as_bool(), peak["high"].as_u64()),
                    (Some(true), Some(b))
                );
                let counting = op.counting().unwrap();
                assert_eq!(doc["checkpoint"]["counts"], counting.first);
                assert_eq!(doc["checkpoint"]["then"].as_str(), counting.then);
                // The reason of a regime on disk says what the run holds until its
                // checkpoint leaves of the budget, not what its peak after would.
                if let Some(left) = doc["regime"]["because"]["bytes"].as_u64() {
                    let counting = run.plan.counting_bytes();
                    assert_eq!(left, run.plan.budget() - counting, "{what} at {b}");
                    reasons += u32::from(left > 0);
                }
                // What the first count is sure of, and the most that it leaves open: the
                // same at each budget that goes on past it.
                if let Some(told) = run.told.first() {
                    let counted = (told.counting_bytes(), told.peak_bytes());
                    assert_eq!(*first.get_or_insert(counted), counted, "{what} at {b}");
                    assert!(counted.0 <= b, "{what} at {b}: {counted:?}");
                    // A run past the most is not decided again.
                    let twice = counted.1 > b;
                    assert_eq!(
                        told.band() == planner::Band::Checkpoint,
                        twice,
                        "{what} at {b}"
                    );
                    assert!(run.told.len() == 1 || twice, "{what} at {b}");
                    decided[2] += u32::from(twice);
                }
                match run.out {
                    Ok(bits) => {
                        assert_eq!(bits, expected, "{what} at {b}");
                        assert!(
                            exact.is_none_or(|s| s <= b),
                            "{what}: ran at {b} below {exact:?}"
                        );
                        exact = exact.or(Some(b));
                        // A run that counted holds the peak of the plan of what it
                        // counted from there on, and its estimate is the part of it
                        // that the run's own budget holds.
                        let counted = run.counted.unwrap() + own;
                        assert!(counted <= b, "{what} at {b}: {counted}");
                        assert_eq!(counted, run.told.last().unwrap().peak_bytes());
                        let decided_at = first.map_or(counted, |(_, most)| most);
                        assert!(
                            b >= decided_at || smallest.is_none_or(|s| s == counted),
                            "{what} at {b}"
                        );
                        let claim = run.estimate.map(|e| claim_of(&run.plan, &s, e));
                        assert_eq!(run.counted, claim, "{what} at {b}");
                        decided[0] += 1;
                    }
                    Err(RunError::Refused(r)) => {
                        assert_eq!(r.when, planner::RefusedAt::Checkpoint, "{what} at {b}");
                        // The session keeps nothing the run built.
                        assert_eq!((run.left, run.counted), (0, None), "{what} at {b}");
                        let doc = json(&r.to_json());
                        check_schema("error:1", &doc);
                        assert_eq!(doc["when"], "checkpoint");
                        assert_eq!(doc["changed"], false);
                        let shortfall = r.shortfall.as_ref().unwrap();
                        assert_eq!(shortfall.budget_bytes, b);
                        assert!(exact.is_none(), "{what}: refused at {b} above {exact:?}");
                        let needs = shortfall.needs_bytes;
                        assert!(b < needs && needs <= high, "{what} at {b}: {needs}");
                        let refused_at = |budget: u64| {
                            let run = admitted(&s, &op, (budget, force), &root).unwrap();
                            let went_on = run.told.len();
                            match run.out {
                                Ok(bits) => {
                                    assert_eq!(bits, expected, "{what} at {budget}");
                                    None
                                }
                                Err(RunError::Refused(r)) => Some((went_on, r)),
                                Err(e) => panic!("{what} at {budget}: {e}"),
                            }
                        };
                        // One byte less than what it needs is refused at the same count.
                        let (went_on, below) = refused_at(needs - 1).unwrap();
                        assert_eq!(went_on, run.told.len(), "{what} below {needs}");
                        let below = below.shortfall.unwrap();
                        assert_eq!(below.needs_bytes, needs, "{what}");
                        let (named, most) = (&doc["cause"]["named"], shortfall.at_most_bytes);
                        if shortfall.counting.is_some() {
                            // At the first count: what it needs gets the run past it, and
                            // the most is enough.
                            assert!(doc["smallest_budget_bytes"].is_null(), "{doc}");
                            assert_eq!(run.told.len(), 0, "{what} at {b}");
                            assert!(op.counting().unwrap().then.is_some(), "{what}");
                            let at = refused_at(needs);
                            assert!(at.is_none_or(|(went_on, _)| went_on == 1), "{what}");
                            let most = most.unwrap();
                            assert!(refused_at(most).is_none(), "{what} at {most}");
                            let counted = first.unwrap_or((needs, most));
                            assert_eq!(counted.0, needs, "{what} at {b}");
                            if op.deterministic() {
                                assert_eq!((named, counted.1), (&json!("first_count"), most));
                                first = Some(counted);
                            }
                            decided[3] += 1;
                        } else {
                            // Nothing is left to count: the budget it names runs.
                            assert!(smallest.is_none_or(|s| s == needs), "{what} at {b}");
                            smallest = Some(needs);
                            assert!(refused_at(needs).is_none(), "{what} at {needs}");
                            let known = shortfall.smallest_budget_bytes;
                            assert_eq!(known, smallest.filter(|_| op.deterministic()), "{what}");
                            decided[1] += 1;
                        }
                        // What a call counts that is not deterministic is of one run: what
                        // is enough for any is what its plan said before any count.
                        if !op.deterministic() {
                            assert_eq!((named, most), (&json!("this_run"), Some(high)), "{what}");
                        }
                    }
                    Err(e) => panic!("{what} at {b}: {e}"),
                }
                unchanged(&what);
            }
        }
    }
    assert!(decided.iter().all(|&n| n > 0), "{decided:?}");
    assert!(reasons > 0, "no plan on disk said what it leaves");
}

/// A run whose budget holds what it counted, and not on the threads that it began on, begins
/// again on the most that fit, once: it gives the bits of the run on one thread, tells its
/// phases once and the plan that it begins again on, and holds that plan from there on. At
/// each budget from the smallest, S, to the one for all the threads; below S it is
/// refused, naming S. The table of each thread (16 MiB) sets the budgets apart. Kills a run
/// that is refused for its threads alone, one that begins again on one thread where more fit,
/// and one whose ledger stays that of the threads it began on.
#[test]
fn a_run_that_does_not_fit_on_its_threads_begins_again_on_fewer() {
    let op = counting::TALLYING.call([]).unwrap();
    for (s, force) in [
        (path(140_000), Force::default()),
        (one_way(20_000, 280_000, 7), Force::default()),
    ] {
        let graph = s.graph();
        let own = graph.held + PROCESS_RESERVE;
        let root = process(PLENTY, graph.held);
        let baseline = root.used();
        let peak = |threads: usize| {
            let on = Force {
                threads: NonZeroUsize::new(threads),
                ..force
            };
            let plan = planner::plan(&op, &graph, &machine(), &request(PLENTY, on));
            plan.unwrap().peak_bytes()
        };
        let wide = admitted(&s, &op, (PLENTY, force), &root).unwrap();
        let all = wide.plan.threads().get();
        assert!(all >= 4, "{all}");
        let expected = wide.out.unwrap();
        // It counts all that its entry bounds, so its peaks are those of the plans.
        for t in 1..all {
            for budget in [peak(t), peak(t) + (1 << 20), peak(t + 1) - 1] {
                let run = admitted(&s, &op, (budget, force), &root).unwrap();
                assert_eq!(run.plan.threads().get(), all, "at {budget}");
                assert_eq!(run.out.unwrap(), expected, "at {budget}");
                assert_eq!(run.threads, u32::try_from(t).ok(), "at {budget}");
                assert_eq!(run.began.len(), run.plan.phases().len(), "at {budget}");
                let told: Vec<_> = (run.told.iter())
                    .map(|p| (p.begins_again(), p.goes_on(), p.threads().get()))
                    .collect();
                assert_eq!(told, [(true, false, t), (false, true, t)], "at {budget}");
                assert_eq!(run.counted, Some(peak(t) - own), "at {budget}");
            }
        }
        let below = admitted(&s, &op, (peak(1) - 1, force), &root).unwrap();
        let Err(RunError::Refused(r)) = below.out else {
            panic!("ran below {}", peak(1));
        };
        let named = r.shortfall.as_ref().unwrap().smallest_budget_bytes;
        assert_eq!((named, below.told.len()), (Some(peak(1)), 0));
        assert_eq!(root.used(), baseline);
    }
}

/// A run that begins again at its second count counts again at both, and ends where what it
/// counted there says: here on 15 of its 16 threads, in the smallest budget for 15, which does
/// not hold the most that its first count leaves open. It gives the bits of the run in memory
/// and holds what it counted. Kills a run that is refused at the second count of its second
/// start, and one that begins again there for ever.
#[test]
fn a_run_that_begins_again_at_its_second_count_counts_twice_again() {
    let op = counting::DEALING.variants(0).remove(1);
    let s = path(1_000_000);
    let own = s.graph().held + PROCESS_RESERVE;
    let root = process(PLENTY, s.graph().held);
    let on = |threads| Force {
        threads: NonZeroUsize::new(threads),
        ..Force::default()
    };
    let wide = admitted(&s, &op, (PLENTY, on(15)), &root).unwrap();
    // The least that goes on past the first count is refused at the second, which names what
    // is enough.
    let least = wide.told[0].counting_bytes();
    let refused = admitted(&s, &op, (least, on(15)), &root).unwrap().out;
    let Err(RunError::Refused(r)) = refused else {
        panic!("ran in {least}");
    };
    let budget = r.shortfall.unwrap().smallest_budget_bytes.unwrap();
    let run = admitted(&s, &op, (budget, on(0)), &root).unwrap();
    assert_eq!(run.out.unwrap(), wide.out.unwrap());
    assert_eq!(run.counted, Some(budget - own));
    let told: Vec<_> = (run.told.iter())
        .map(|p| (p.begins_again(), p.open(), p.threads().get()))
        .collect();
    let (first, second) = ((false, true, 15), (false, false, 15));
    assert_eq!(told, [(false, true, 16), (true, false, 15), first, second]);
}

/// A call whose budget is what other calls leave it: of each entry with a checkpoint, the
/// registry's and two made here, about the budgets that a count decides in. Each refusal, before
/// any work or at a count, says what the others hold and offers to wait for them; and the
/// budgets that it names complete beside them. Kills a refusal at a count that names what the run
/// needs alone.
#[test]
fn a_call_beside_others_completes_at_the_budgets_that_its_counts_name() {
    const OTHERS: u64 = 10_000_000;
    let mut entries = everygraph_engine::operations();
    entries.extend([&counting::COUNTING, &counting::SPLITTING]);
    let mut at_a_count = 0;
    for s in [small(), band(2000), one_way(3000, 4000, 7)] {
        let held = s.graph().held;
        let counting = entries.iter().filter(|e| e.checkpoint.is_some());
        for op in counting.flat_map(|e| e.variants(s.nodes() / 2)) {
            let what = format!("{} {:?} on {} nodes", op.name(), op.parameters(), s.nodes());
            let wide =
                admitted(&s, &op, (PLENTY, Force::default()), &process(PLENTY, held)).unwrap();
            let (least, high) = (wide.plan.counting_bytes(), wide.plan.peak_bytes());
            let expected = wide.out.unwrap();
            for left in [least - 1, least, least.midpoint(high), high - 1] {
                let root = process(left + OTHERS, held + OTHERS);
                let (mut budget, mut tries) = (root.limit(), 0);
                loop {
                    let refused = match admitted(&s, &op, (budget, Force::default()), &root) {
                        Err(refused) => *refused,
                        Ok(run) => match run.out {
                            Ok(bits) => break assert_eq!(bits, expected, "{what} at {budget}"),
                            Err(RunError::Refused(refused)) => *refused,
                            Err(e) => panic!("{what} at {budget}: {e}"),
                        },
                    };
                    tries += 1;
                    // Two counts for each iteration, of which there are three.
                    assert!(tries < 8, "{what} at {budget}: {refused:?}");
                    at_a_count += u32::from(refused.when == planner::RefusedAt::Checkpoint);
                    let shortfall = refused.shortfall.as_ref().unwrap();
                    assert_eq!(
                        shortfall.elsewhere_bytes,
                        Some(OTHERS),
                        "{what} at {budget}"
                    );
                    let [later, ways @ ..] = &refused.ways_forward[..] else {
                        panic!("{what} at {budget}: no way forward")
                    };
                    assert_eq!(later.change, Change::Later, "{what} at {budget}");
                    let named = ways.iter().filter_map(|way| way.needs_bytes);
                    // The least of what a call that is not deterministic needed is of that run alone.
                    let next = match op.deterministic() {
                        true => named.min(),
                        false => named.max(),
                    };
                    assert!(next.unwrap() > budget, "{what} at {budget}: {refused:?}");
                    budget = next.unwrap();
                }
            }
        }
    }
    assert!(at_a_count > 5, "{at_a_count} were refused at a count");
}

/// A call with a checkpoint ahead and a holder of no bound is decided at its checkpoint
/// at every budget, on a claim of its whole budget: its peak counts that holder at
/// nothing, so a claim of the peak would leave what the run counts to whichever call
/// takes it first. Once it has counted, it holds the plan of what it counted. Below
/// what it holds until its checkpoint it is refused before any work, with no smallest
/// budget; from there to the exact smallest budget S it is refused at the checkpoint
/// naming S, the ledger at what it held before; from S on it runs, though another call
/// holds all that the ledger has left. A run that says nothing of that holder at its
/// checkpoint still has no bound, and keeps its whole claim.
#[test]
fn a_call_without_a_bound_holds_its_whole_budget_until_it_has_counted() {
    for (s, force) in [
        (small(), Force::default()),
        (star(300), Force::default()),
        (path(3000), raw_tier()),
        (one_way(3000, 4000, 7), Force::default()),
    ] {
        let held = s.graph().held;
        let own = held + PROCESS_RESERVE;
        for op in counting::GATHERING.variants(0) {
            let what = format!("{:?} on {} nodes", op.parameters(), s.nodes());
            let root = process(PLENTY, held);
            let baseline = root.used();
            let wide = admitted(&s, &op, (PLENTY, force), &root).unwrap();
            assert!(!wide.plan.bounded(), "{what}");
            assert_eq!(wide.plan.band(), planner::Band::Checkpoint, "{what}");
            assert_eq!(wide.claimed, PLENTY - own, "{what}");
            if op.parameters().contains(&("keep", "unsaid".to_owned())) {
                // The plan of what it counted has no bound either: the claim stays whole.
                assert_eq!(wide.counted, None, "{what}");
                assert_eq!(wide.estimate, Some(wide.plan.run_bytes()), "{what}");
                assert!(wide.out.is_ok(), "{what}");
                continue;
            }
            let (least, exact) = (wide.plan.counting_bytes(), wide.counted.unwrap() + own);
            assert!(
                least <= wide.plan.peak_bytes() && wide.plan.peak_bytes() < exact,
                "{what}"
            );
            let claim = wide.estimate.map(|e| claim_of(&wide.plan, &s, e));
            assert_eq!(wide.counted, claim, "{what}");
            let expected = wide.out.unwrap();

            let refused = admitted(&s, &op, (least - 1, force), &root).err().unwrap();
            assert_eq!(refused.when, planner::RefusedAt::Before, "{what}");
            assert_eq!(
                refused.shortfall.as_ref().unwrap().smallest_budget_bytes,
                None
            );
            for b in [least, least.midpoint(exact), exact - 1] {
                let run = admitted(&s, &op, (b, force), &root).unwrap();
                assert_eq!(run.plan.band(), planner::Band::Checkpoint, "{what} at {b}");
                assert_eq!(run.claimed, b - own, "{what} at {b}");
                let Err(RunError::Refused(r)) = run.out else {
                    panic!("{what}: ran at {b}, below {exact}");
                };
                assert_eq!(r.when, planner::RefusedAt::Checkpoint, "{what} at {b}");
                let named = r.shortfall.as_ref().unwrap().smallest_budget_bytes;
                assert_eq!(named, Some(exact), "{what} at {b}");
                assert_eq!((run.left, root.used()), (0, baseline), "{what} at {b}");
            }
            for b in [exact, exact + 1, 2 * exact] {
                let run = admitted(&s, &op, (b, force), &root).unwrap();
                assert_eq!(run.plan.band(), planner::Band::Checkpoint, "{what} at {b}");
                assert_eq!(run.claimed, b - own, "{what} at {b}");
                assert_eq!(run.counted, Some(exact - own), "{what} at {b}");
                assert_eq!(run.estimate, wide.estimate, "{what} at {b}");
                assert_eq!(run.out.unwrap(), expected, "{what} at {b}");
            }
            assert_eq!(root.used(), baseline, "{what}");
        }
    }
}

/// The plan of a run that counted is the plan of the run as it runs: on its threads, in
/// its regime, on its tier, in the read mode and with the read window of its stream, also
/// where the same call planned afresh with those counts would choose another regime, more
/// threads, a read through the page cache or a wider window. Here the page cache can keep
/// the edges beside what the run counted, and not beside its upper bound: the run
/// streams, and its plan at the checkpoint counts the stream. A count below a holder's
/// least counts as its least, so the plan of what a run counted is never below what the
/// run holds until its checkpoint.
#[test]
fn the_plan_of_a_run_that_counted_keeps_its_threads_regime_tier_read_mode_and_window() {
    use counting::KEPT;

    let op = counting::COUNTING.call([]).unwrap();
    let ask = request(PLENTY, Force::default());
    let same = |p: &Plan, counted: &Plan| {
        assert_eq!(
            (
                counted.threads(),
                counted.regime(),
                counted.tier(),
                counted.window()
            ),
            (p.threads(), p.regime(), p.tier(), p.window())
        );
        assert_eq!(
            (counted.read_mode(), counted.files()),
            (p.read_mode(), p.files())
        );
        assert_eq!(counted.counting_bytes(), counted.peak_bytes());
    };
    for (nodes, entries) in [(1000, 50_000), (1 << 20, 1 << 26)] {
        let mut g = counted_graph(nodes, entries, 1000, false, false);
        g.stored = Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        });
        let in_memory = planner::plan(&op, &g, &machine(), &ask).unwrap();
        assert_eq!(in_memory.regime(), Regime::InMemory);
        let available = in_memory.peak_bytes() + g.data_bytes - 1;
        let m = Machine {
            memory: Some(SystemMemory::new(1 << 50, available, None, None)),
            ..machine()
        };
        let p = planner::plan(&op, &g, &m, &ask).unwrap();
        assert_eq!(p.regime(), Regime::Streamed, "{p:?}");
        let counted = p.counted(&[(KEPT, Holds::exactly(0))]);
        same(&p, &counted);
        assert!(counted.fits() && counted.peak_bytes() + 8 * entries <= p.peak_bytes());
        // A run admitted to its checkpoint keeps the threads that what it holds until there
        // fits on.
        let one = Force {
            threads: Some(threads(1)),
            ..Force::default()
        };
        let high = planner::plan(&op, &g, &machine(), &request(1, one)).unwrap();
        let below = request(high.peak_bytes() - 1, Force::default());
        let p = planner::plan(&op, &g, &machine(), &below).unwrap();
        assert_eq!(
            (p.band(), p.threads()),
            (planner::Band::Checkpoint, in_memory.threads())
        );
        let counted = p.counted(&[(KEPT, Holds::exactly(0))]);
        same(&p, &counted);
        assert!(counted.fits());
        // The least of the kept entries is 8 bytes a node: a smaller count counts as it.
        let kept = |p: &Plan| {
            let phase = p.stages().last().unwrap();
            *phase.holders.iter().find(|h| h.name == KEPT).unwrap()
        };
        let least = 8 * u64::from(nodes);
        assert_eq!(
            (kept(&counted).least, kept(&counted).most),
            (least, Some(least))
        );
        let nothing = p.counted(&[(KEPT, Holds::exactly(0)), ("spare", Holds::exactly(0))]);
        assert_eq!(nothing.peak_bytes(), p.counting_bytes());
        // A stream admitted to its checkpoint reads through the smallest window, and
        // its readers keep it: the plan of what it counted counts no wider one, though
        // the budget then has room for it.
        let stream = Force {
            regime: Some(Regime::Streamed),
            ..one
        };
        let floor = planner::plan(&op, &g, &machine(), &request(1, stream)).unwrap();
        let below = request(floor.peak_bytes() - 1, stream);
        let p = planner::plan(&op, &g, &machine(), &below).unwrap();
        assert_eq!(
            (p.band(), p.regime()),
            (planner::Band::Checkpoint, Regime::Streamed)
        );
        let wider = planner::plan(&op, &g, &machine(), &request(PLENTY, stream)).unwrap();
        assert!(p.window() < wider.window());
        // Its budget does not hold the stream that reads through the page cache, and
        // the plan of what it counted would: the run reads direct, and goes on so.
        assert_eq!(
            (p.read_mode(), wider.read_mode()),
            (ReadMode::Direct, ReadMode::Buffered)
        );
        let counted = p.counted(&[(KEPT, Holds::exactly(0))]);
        same(&p, &counted);
        assert!(counted.fits());
        // It counts what the earlier runs of its session left of the file, as its plan
        // did.
        let left = FileBytes::mapped(g.bytes);
        let after = Request {
            left,
            ..request(PLENTY, stream)
        };
        let p = planner::plan(&op, &g, &machine(), &after).unwrap();
        assert_eq!(p.files(), left);
        same(&p, &p.counted(&[(KEPT, Holds::exactly(0))]));
    }
}

/// The communities of the graphs of the corpus, on one thread, at every budget that their
/// refusals name as the least: from what the run holds until its first count to the first
/// budget where it ends. Each refusal names more than the budget it refuses, one byte below
/// what it names is refused with the same figures, and no figure that is called enough ever
/// grows. Before the last count a refusal names no smallest budget; after it, that budget
/// ends the run. At it, and at each budget that was called enough, the run gives the bits of
/// the run in memory. Kills a least that is not what the run holds until its next count, and
/// a bound that a later count passes. Every third graph at `pr`.
#[test]
fn the_communities_of_the_corpus_end_at_what_their_counts_name() {
    let op = call("communities", vec![]);
    let force = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    // What it needs at the least, and what is enough: one figure at the last count.
    let figures = |r: &Refusal| {
        let shortfall = r.shortfall.as_ref().unwrap();
        let ways = &mut r.ways_forward.iter();
        let sure = ways.find(|w| matches!(w.note, WayNote::Enough(_)));
        let sure = sure.map(|w| w.needs_bytes.unwrap());
        let most = sure.or(shortfall.smallest_budget_bytes);
        (shortfall.needs_bytes, most.unwrap())
    };
    let (mut before_last, mut at_last) = (0, 0);
    for graph in corpus(tier().pick(3, 1, 1), false) {
        let s = Stored::of(&Projection::new(&graph));
        let name = &graph.name;
        let reference = bits(&s.in_memory(&op).unwrap());
        let run = |budget| planned(&s, &op, budget, force, &mut Session::new()).1;
        let refused = |budget| match run(budget) {
            Ok(got) => {
                assert_eq!(got, reference, "{name} at {budget}");
                None
            }
            Err(RunError::Refused(r)) => Some(r),
            Err(e) => panic!("{name} at {budget}: {e}"),
        };
        let mut sure = vec![];
        let (mut budget, mut counts) = (1, 0);
        while let Some(r) = refused(budget) {
            let smallest = r.shortfall.as_ref().unwrap().smallest_budget_bytes;
            assert_eq!(
                r.when == planner::RefusedAt::Checkpoint,
                counts > 0,
                "{name}"
            );
            let (least, most) = figures(&r);
            assert!(budget < least, "{name}: {least} at {budget}");
            let below = refused(least - 1).expect("less than the least");
            assert_eq!(figures(&below), (least, most), "{name} below {least}");
            sure.push(most);
            assert!(sure.is_sorted_by(|a, b| a >= b), "{name}: {sure:?}");
            (before_last, at_last) = match smallest {
                Some(smallest) => {
                    assert_eq!(smallest, least, "{name}");
                    (before_last, at_last + u32::from(counts > 0))
                }
                None => (before_last + 1, at_last),
            };
            (budget, counts) = (least, counts + 1);
        }
        for budget in sure {
            assert!(refused(budget).is_none(), "{name}: {budget} is not enough");
        }
    }
    assert!(before_last > 0 && at_last > 0, "{before_last}, {at_last}");
}

/// A call whose counts change from run to run ends at the budget that each refusal of it
/// names first, however often it runs there: the fast mode of `communities`, on four threads
/// and on those that its budget holds. That budget is the one that is enough before any
/// count, on the fewest threads; what a run counted is told as the least, and no budget as the
/// smallest. Kills a refusal that takes the counts of one run for those of the next, at the
/// first count, where it knows of what is enough, and at the last, where it knows of all.
#[test]
fn a_call_whose_counts_change_ends_at_every_budget_that_it_is_told() {
    use everygraph_oracle::generators::{Family, GraphSpec, generate};

    // Its second quotient graph is far smaller than its first, so that budgets between the
    // two are wide.
    let graph = generate(&GraphSpec {
        family: Family::Planted {
            blocks: 120,
            size: 100,
            p_in_permille: 60,
            p_out_permille: 1,
        },
        directed: false,
        ..everygraph_oracle::corpus::specs(Corpus::Ci).remove(0)
    });
    let s = Stored::of(&Projection::new(&graph));
    let fast = call("communities", vec![("deterministic", Arg::Bool(false))]);
    let fast = counted_twice(fast);
    let root = process(PLENTY, s.graph().held);
    let four = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    for force in [four, Force::default()] {
        let run = |budget| admitted(&s, &fast, (budget, force), &root);
        let before = run(1).err().expect("no plan in a byte");
        let told = |r: &Refusal| {
            let ways = r.ways_forward.iter();
            ways.map(|w| (w.needs_bytes.unwrap(), w.note))
                .collect::<Vec<_>>()
        };
        let [
            (enough, WayNote::Enough(None)),
            (least, WayNote::AtLeast(None)),
        ] = told(&before)[..]
        else {
            panic!("{before:?}");
        };
        let refused_at = |budget| {
            let Err(RunError::Refused(r)) = run(budget).unwrap().out else {
                panic!("ran at {budget}");
            };
            assert_eq!(r.when, planner::RefusedAt::Checkpoint);
            let doc = json(&r.to_json());
            check_schema("error:1", &doc);
            assert_eq!(doc["cause"]["named"], "this_run", "{doc}");
            let needs = r.shortfall.as_ref().unwrap().needs_bytes;
            assert_eq!(doc["smallest_budget_bytes"], Value::Null);
            assert_eq!(doc["cause"]["at_most_bytes"], enough);
            let ways = [
                (enough, WayNote::Enough(None)),
                (needs, WayNote::AtLeast(None)),
            ];
            assert_eq!(told(&r), ways);
            (needs, doc["cause"]["checkpoint"].is_object())
        };
        // A little above what one run needed to go on at its first count, each gets past it.
        let (goes_on, ahead) = refused_at(least);
        assert!(ahead, "refused at the first count, with one ahead");
        for _ in 0..8 {
            let (needs, ahead) = refused_at(goes_on + goes_on / 50);
            assert!(!ahead && needs < enough, "refused at the last count");
            let ran = run(enough).unwrap();
            assert!(ran.out.is_ok(), "{enough} is not enough: {:?}", ran.out);
        }
    }
}

/// A call whose counts change from run to run counts anew when it begins again, so its run
/// keeps its whole budget until then: another call never takes what the new count needs and
/// the old one did not. Here a run on fewer threads keeps more entries. At one byte less than
/// that it is refused, with what this run needed and what is enough for any. Kills a claim
/// that is lowered to the count of the run before.
#[test]
fn a_run_that_counts_anew_keeps_its_whole_budget() {
    let op = counting::DRIFTING.variants(0).remove(1);
    let s = path(140_000);
    let own = s.graph().held + PROCESS_RESERVE;
    let root = process(PLENTY, s.graph().held);
    let on = |threads| Force {
        threads: NonZeroUsize::new(threads),
        ..Force::default()
    };
    let wide = admitted(&s, &op, (PLENTY, on(0)), &root).unwrap();
    let all = wide.plan.threads().get();
    assert!(all >= 4, "{all}");
    for t in 1..all {
        let alone = admitted(&s, &op, (PLENTY, on(t)), &root).unwrap();
        let needs = alone.counted.unwrap() + own;
        let run = admitted(&s, &op, (needs, on(0)), &root).unwrap();
        assert_eq!(run.out.unwrap(), alone.out.unwrap(), "on {t}");
        let told: Vec<_> = (run.told.iter())
            .map(|p| (p.begins_again(), p.goes_on(), p.threads().get()))
            .collect();
        assert_eq!(told, [(true, false, t), (false, true, t)]);
        assert_eq!(run.counted, alone.counted, "on {t}");
        if t == 1 {
            let below = admitted(&s, &op, (needs - 1, on(0)), &root).unwrap();
            let Err(RunError::Refused(r)) = below.out else {
                panic!("ran below {needs}");
            };
            let shortfall = r.shortfall.as_ref().unwrap();
            let enough = alone.plan.peak_bytes();
            assert!(needs < enough, "{needs}, {enough}");
            assert_eq!(
                (shortfall.needs_bytes, shortfall.at_most_bytes),
                (needs, Some(enough))
            );
            assert_eq!(shortfall.smallest_budget_bytes, None);
        }
    }
}

/// A run that does not fit at its checkpoint beside a representation its session keeps and
/// the run does not read: the session drops that representation, and the run begins again
/// without it, when the run alone fits; else it is refused, the ledger holds what it held
/// before the session kept anything, and the refusal names the smallest budget of the run
/// alone, at which the same session then runs the call; one byte less is refused there with
/// the same budget. The run fits its plan beside the kept raw copy only because the
/// statistics lie (a quarter of the entries): its kernel counts more than the entry's
/// bound. The budget is swept from the least at which the plan keeps the copy beside the run
/// to above the first at which the run completes beside it. Kills a run refused where it
/// alone would fit, and one that begins again and keeps what it does not count.
#[test]
fn a_run_refused_at_its_checkpoint_drops_what_its_session_kept_beside_it() {
    // Every node beside the 10 before and after it: 20 entries a node, so that what the
    // kernel keeps is more than the raw copy of the lists. A quarter of the entries still fills
    // a reader's batch, so that the lie leaves what a reader holds as it is.
    let n = 1_700_u32;
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..n {
        let mut list: Vec<u32> = (1..=10)
            .flat_map(|d| [(v + d) % n, (v + n - d) % n])
            .collect();
        list.sort_unstable();
        targets.extend(list);
        offsets.push(targets.len() as u64);
    }
    let s = Stored::new(offsets, targets, false);
    let op = counting::COUNTING
        .variants(0)
        .into_iter()
        .find(|c| c.parameters().contains(&("keep", "all".to_owned())))
        .unwrap();
    let truth = s.graph();
    let lying = GraphFacts {
        entries: truth.entries / 4,
        ..truth.clone()
    };
    let root = process(PLENTY, truth.held);
    let baseline = root.used();
    // The call in `session` at `budget` with `force`, planned on the statistics that
    // lie: how the run ended, and what its plan kept beside it.
    let call_with = |session: &mut Session, budget: u64, force: Force| {
        let ask = session
            .request(&s.lists(false), request(budget, force))
            .within(&root, truth.held + session.ledger_bytes());
        let plan = planner::plan(&op, &lying, &machine(), &ask).unwrap();
        let grant = plan.admit(&root, session).expect("a plan that fits");
        assert_eq!(grant.plan().band(), planner::Band::Run, "at {budget}");
        let kept = beside(grant.plan());
        let lists = s.lists(grant.plan().regime() == Regime::Mapped);
        let out = execute(
            grant.plan(),
            &lists,
            &grant.memory(),
            session,
            &|_| {},
            None,
        );
        (out.map(|o| bits(&o)), kept)
    };
    let call = |session: &mut Session, budget: u64| call_with(session, budget, Force::default());
    // A session that keeps a raw copy, built by a search.
    let keeping = || {
        let mut session = Session::new();
        let ask = session
            .request(&s.lists(false), request(PLENTY, raw_tier()))
            .within(&root, truth.held);
        let plan = planner::plan(&search(0, None, "out"), &truth, &machine(), &ask).unwrap();
        let grant = plan.admit(&root, &mut session).unwrap();
        let lists = s.lists(false);
        execute(
            grant.plan(),
            &lists,
            &grant.memory(),
            &mut session,
            &|_| {},
            None,
        )
        .unwrap();
        session
    };
    let name = |r: &Refusal| {
        assert_eq!(r.when, planner::RefusedAt::Checkpoint);
        r.shortfall.as_ref().unwrap().smallest_budget_bytes.unwrap()
    };
    // The run alone: what it gives, and its exact smallest budget, which its own
    // checkpoint names in a session that keeps nothing.
    let mut alone = Session::new();
    let (expected, _) = call(&mut alone, PLENTY);
    let expected = expected.unwrap();
    let planned = planner::plan(&op, &lying, &machine(), &request(PLENTY, Force::default()))
        .unwrap()
        .peak_bytes();
    let (out, _) = call(&mut alone, planned);
    let Err(RunError::Refused(r)) = out else {
        panic!("the statistics do not lie enough");
    };
    let smallest = name(&r);
    assert!(planned < smallest);
    drop(alone);
    // At the default budget, the least the lying plan needs, the run is refused at its
    // checkpoint the same: it keeps the budget it was admitted in.
    let mut fresh = Session::new();
    let default = Request {
        memory: None,
        ..request(PLENTY, Force::default())
    };
    let ask = fresh
        .request(&s.lists(false), default)
        .within(&root, truth.held);
    let plan = planner::plan(&op, &lying, &machine(), &ask).unwrap();
    assert_eq!(plan.budget(), planned);
    let grant = plan.admit(&root, &mut fresh).expect("a plan that fits");
    let lists = s.lists(false);
    let out = execute(
        grant.plan(),
        &lists,
        &grant.memory(),
        &mut fresh,
        &|_| {},
        None,
    );
    let Err(RunError::Refused(r)) = out else {
        panic!("the run at its default budget: {out:?}");
    };
    assert_eq!(name(&r), smallest);
    drop((grant, fresh));
    assert_eq!(root.used(), baseline);

    let copy = raw_bytes(&keeping()).unwrap();
    assert_eq!(root.used(), baseline, "a session that ended holds nothing");
    // The copy is smaller than what the lie hides: some budget keeps it beside a plan
    // that fits, below the smallest budget of the run alone.
    assert!(planned + copy < smallest, "{planned} + {copy}, {smallest}");
    let (mut below, mut without, mut ran, mut keeps) = (0, 0, 0, false);
    let mut budgets: Vec<u64> = (planned..=smallest + 3 * copy)
        .step_by(((smallest + 3 * copy - planned) / 48) as usize)
        .collect();
    budgets.extend([smallest - 1, smallest, smallest + copy - 1]);
    budgets.sort_unstable();
    for budget in budgets {
        let mut session = keeping();
        let (out, kept) = call(&mut session, budget);
        if kept.is_empty() {
            // The plan dropped the copy before the run: the run is alone. No larger
            // budget does.
            assert!(!keeps, "at {budget}");
            assert_eq!(raw_bytes(&session), None, "at {budget}");
            continue;
        }
        keeps = true;
        match out {
            Ok(bits) => {
                assert!(budget >= smallest, "ran at {budget}");
                assert_eq!(bits, expected, "at {budget}");
                if raw_bytes(&session) == Some(copy) {
                    // The copy and its page tables fit beside the run.
                    assert!(budget >= smallest + copy, "at {budget}");
                    ran += 1;
                } else {
                    // The run began again without it. No larger budget does.
                    assert_eq!((raw_bytes(&session), ran), (None, 0), "at {budget}");
                    assert!(budget < smallest + 2 * copy, "at {budget}");
                    without += 1;
                }
            }
            Err(RunError::Refused(r)) => {
                assert!(budget < smallest, "refused at {budget}");
                assert_eq!(name(&r), smallest, "at {budget}");
                assert_eq!(r.ways_forward[0].needs_bytes, Some(smallest));
                below += 1;
                // The session dropped its copy, and holds what is held of the file.
                assert_eq!(session.held_bytes(), 0, "at {budget}");
                assert_eq!(
                    root.used(),
                    baseline + session.ledger_bytes(),
                    "at {budget}"
                );
                // The same session runs the call at the budget named, and not at this one.
                let (again, kept) = call(&mut session, smallest);
                assert_eq!((again.unwrap(), kept.len()), (expected.clone(), 0));
                let (Err(RunError::Refused(same)), _) = call(&mut session, budget) else {
                    panic!("ran the second time at {budget}");
                };
                assert_eq!(name(&same), smallest, "at {budget}");
            }
            Err(e) => panic!("at {budget}: {e}"),
        }
        drop(session);
        assert_eq!(root.used(), baseline, "at {budget}");
    }
    assert!(
        below > 0 && without > 0 && ran > 0,
        "{below} {without} {ran}"
    );

    // A copy that the run reads is not beside it: a run on the raw copy that is refused
    // at its checkpoint leaves the copy to its session, and the ledger holds it.
    let mut session = keeping();
    let on_copy = session
        .request(&s.lists(false), request(PLENTY, raw_tier()))
        .within(&root, truth.held + session.ledger_bytes());
    let planned = planner::plan(&op, &lying, &machine(), &on_copy).unwrap();
    assert!(planned.reads_kept(Representation::Raw) && beside(&planned).is_empty());
    let (out, _) = call_with(&mut session, planned.peak_bytes(), raw_tier());
    let Err(RunError::Refused(r)) = out else {
        panic!("the run on the copy fits its plan");
    };
    assert!(name(&r) > planned.peak_bytes());
    assert_eq!(raw_bytes(&session), Some(copy));
    assert_eq!(root.used(), baseline + session.ledger_bytes());
    // The plan counts the copy at what it holds, not at what the statistics say: the
    // same session runs on it at the budget named, and at every larger budget.
    let named = name(&r);
    for budget in (named..=2 * named)
        .step_by((named / 16) as usize)
        .chain([named + 1])
    {
        let (again, _) = call_with(&mut session, budget, raw_tier());
        assert_eq!(again.unwrap(), expected, "at {budget}");
        assert_eq!(raw_bytes(&session), Some(copy), "at {budget}");
    }
    drop(session);
    assert_eq!(root.used(), baseline);
}
