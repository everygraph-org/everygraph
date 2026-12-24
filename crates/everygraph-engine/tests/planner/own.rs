use std::ops::Range;

use everygraph_core::ReadError;

use super::*;

/// The representation that the entry of [`rating`] declares.
pub(super) const LENGTHS: Representation = Representation::Own(&rating::LENGTHS);

/// The forward lists that the entry of triangles declares.
pub(super) fn forward() -> Representation {
    let needs = call("triangles", Vec::new()).needs(false).unwrap();
    Representation::Own(needs.declared()[0])
}

const ONE: fn() -> Force = || Force {
    threads: Some(threads(1)),
    ..Force::default()
};

/// The ratings of the lists of `s`, from their offsets.
fn rates(s: &Stored) -> Vec<u64> {
    let lengths = s.out.offsets.windows(2).map(|w| (w[1] - w[0]) as f64);
    let longest = lengths.clone().fold(1.0, f64::max);
    lengths.map(|l| (l / longest).to_bits()).collect()
}

/// The names of the stages of `plan`.
fn stages(plan: &Plan) -> Vec<&'static str> {
    plan.stages().iter().map(|s| s.name).collect()
}

/// An entry that declares a representation is planned and run as any other, on every
/// tier, regime and read mode: the same bits, each stage within what the plan counts for
/// it, and the smallest budget a plan names is the least it runs in.
#[test]
fn a_declared_representation_is_built_within_its_plan_on_every_choice() {
    let op = rating::RATING.call([]).unwrap();
    for (name, s) in [
        ("small", small()),
        ("path", path(20_001)),
        ("star", star(20_001)),
        ("directed", directed(300, 900, 8)),
    ] {
        assert_eq!(bits(&s.in_memory(&op).unwrap())[2..], rates(&s), "{name}");
        assert_eq!(check_call(name, &s, &s, &op), 1);
    }
}

/// The first call builds what its entry declares in one pass, in a stage of its own; the
/// session keeps it, and a second call reads it there: it has no build and reads no edge,
/// also on a stream. The document of each plan says so, and the facts of each run.
#[test]
fn a_declared_representation_is_built_once_in_a_session() {
    let s = path(20_001);
    let op = rating::RATING.call([]).unwrap();
    let streamed = Force {
        regime: Some(Regime::Streamed),
        read_mode: Some(ReadMode::Buffered),
        ..ONE()
    };
    for (force, tier) in [(ONE(), None), (streamed, None), (ONE(), Some(Tier::Raw))] {
        let mut session = Session::new();
        let mut run = || {
            let heap = s.lists(false);
            let force = Force { tier, ..force };
            let ask = session.request(&heap, request(PLENTY, force));
            let plan = planner::plan(&op, &s.graph(), &machine(), &ask).unwrap();
            let memory = Memory::unlimited();
            let out = execute(&plan, &heap, &memory, &mut session, &|_| {}, None).unwrap();
            assert_eq!(bits(&out)[2..], rates(&s), "{plan:?}");
            let doc = json(&plan.to_json());
            check_schema("plan:1", &doc);
            (plan, doc, out.run)
        };
        let (first, _, ran) = run();
        assert_eq!(first.supply(LENGTHS), Some(planner::Supply::Build));
        assert!(stages(&first).ends_with(&["measuring", "comparing", "rating"]));
        assert_eq!(
            step(&first, "measure each list"),
            Some(json!({"code": "built", "for": "calls"}))
        );
        let edges = s.graph().data_bytes;
        let stream = first.regime() == Regime::Streamed;
        assert_eq!(
            (ran.bytes_read, ran.passes),
            (stream.then_some(edges), Some(1))
        );
        let (second, doc, ran) = run();
        assert_eq!(second.supply(LENGTHS), Some(planner::Supply::Held));
        assert_eq!(stages(&second), ["comparing", "rating"]);
        assert_eq!(
            step(&second, "measure each list"),
            Some(json!({"code": "held", "for": "calls"}))
        );
        assert_eq!((ran.bytes_read, ran.passes), (stream.then_some(0), Some(0)));
        assert_eq!(second.phases()[0].bytes_read.map(|b| b.high), Some(0));
        assert_eq!(doc["regime"]["working_bytes"], 0);
    }
}

/// What a session keeps for an entry is dropped by the rules of the engine's own
/// representations: before a call that does not fit beside it, and before a call on
/// another graph, which builds its own.
#[test]
fn a_kept_declared_representation_is_dropped_when_it_does_not_fit_or_is_of_another_graph() {
    let s = path(20_001);
    let op = rating::RATING.call([]).unwrap();
    let kept = |session: &Session| session.held().collect::<Vec<_>>();
    let mut session = Session::new();
    let (_, got, _) = planned(&s, &op, PLENTY, ONE(), &mut session);
    got.unwrap();
    assert_eq!(kept(&session), [(LENGTHS, 8 * 20_001)]);
    // Beside another call it is kept and counted, while both fit.
    let ledger = |p: &Plan| p.peak_bytes() - p.reserve();
    let alone = planned(&s, &wcc(), PLENTY, ONE(), &mut Session::new()).0;
    let (beside, got, _) = planned(&s, &wcc(), PLENTY, ONE(), &mut session);
    assert!(got.is_ok() && !beside.drops(LENGTHS), "{beside:?}");
    assert_eq!(ledger(&beside), ledger(&alone) + 8 * 20_001);
    let budget = alone.peak_bytes();
    let (tight, got, _) = planned(&s, &wcc(), budget, ONE(), &mut session);
    assert!(got.is_ok() && tight.drops(LENGTHS), "{tight:?}");
    assert_eq!(kept(&session), []);
    // Of another graph, it is not read.
    let (_, got, _) = planned(&s, &op, PLENTY, ONE(), &mut session);
    got.unwrap();
    let other = star(20_001);
    let (plan, got, _) = planned(&other, &op, PLENTY, ONE(), &mut session);
    assert_eq!(plan.supply(LENGTHS), Some(planner::Supply::Build));
    assert!(plan.drops(LENGTHS));
    assert_eq!(got.unwrap()[2..], rates(&other));
    assert_eq!(kept(&session).len(), 1);
}

/// A kernel whose work has two stages of different holders is planned at its larger stage,
/// not at their sum, and shows a step for each: a run that frees the first stage's state
/// completes at the smallest budget, and one that holds both at once does not, though its
/// plan is the same.
#[test]
fn a_work_of_two_stages_is_planned_at_the_larger() {
    const N: u32 = 20_001;
    let s = path(N);
    let n = u64::from(N);
    let of = |hoards| {
        rating::RATING
            .call([("hoards", Arg::Bool(hoards))])
            .unwrap()
    };
    let (op, hoarding) = (of(false), of(true));
    let force = Force {
        tier: Some(Tier::Compressed),
        ..ONE()
    };
    let reference = bits(&s.in_memory(&op).unwrap());
    let smallest = named_budget_runs("two stages", &s, &op, force, &reference);
    let plan = |op| planner::plan(op, &s.graph(), &machine(), &request(smallest, force)).unwrap();
    let two = plan(&op);
    let holders = |name| -> Vec<(&str, u64)> {
        let stage = two.stages().iter().find(|s| s.name == name).unwrap();
        let held = stage.holders.iter().filter(|h| h.most == Some(h.least));
        held.map(|h| (h.name, h.least))
            .filter(|(name, _)| *name != "graph indexes")
            .collect()
    };
    let kept = ("length of each list", 8 * n);
    assert_eq!(holders("comparing"), [("copies", 24 * n), kept]);
    assert_eq!(holders("rating"), [("rates", 8 * n), kept]);
    let steps = ["find the longest list", "rate the lists"];
    for name in steps {
        assert_eq!(
            step(&two, name),
            Some(json!({"code": "passes", "low": 0, "high": 0}))
        );
    }
    let state = json(&two.to_json())["steps"][0]["memory_bytes"].as_u64();
    assert!(state >= Some(24 * n), "{state:?}");
    assert_eq!(plan(&hoarding).peak_bytes(), smallest);
    let (_, got, _) = planned_budget(&s, &hoarding, smallest, force, &mut Session::new());
    assert!(matches!(got, Err(RunError::Kernel(_))), "{got:?}");
}

/// The forward lists of triangles on a directed graph whose file lacks its in-lists: the
/// first call builds the in-lists, the projection from them, and the forward lists from
/// it. A second call reads the forward lists alone: it builds nothing, supplies no list,
/// and completes in a budget that drops the others, whose bits are the same.
#[test]
fn a_second_count_of_triangles_reads_the_forward_lists_alone() {
    let full = directed(300, 6000, 6);
    let mut s = directed(300, 6000, 6);
    s.inn = None;
    let op = call("triangles", Vec::new());
    let forward = forward();
    let lists = [Representation::InLists, Representation::Projection];
    let reference = bits(&full.in_memory(&op).unwrap());
    let mut session = Session::new();
    let (first, got, _) = planned(&s, &op, PLENTY, ONE(), &mut session);
    assert_eq!(got.unwrap(), reference);
    let built = ["transposing", "merging", "orienting"];
    let counted = ["triangles", "clustering"];
    assert_eq!(stages(&first), [&built[..], &counted[..]].concat());
    assert!(first.builds(forward) && lists.iter().all(|&rep| first.builds(rep)));
    let held = |session: &Session| session.held().map(|(rep, _)| rep).collect::<Vec<_>>();
    assert_eq!(held(&session), [lists[0], lists[1], forward]);
    let beside = session.held_bytes() - session.held().last().unwrap().1;
    let mut again = |budget| {
        let (plan, got, _) = planned(&s, &op, budget, ONE(), &mut session);
        assert_eq!(got.unwrap(), reference);
        assert_eq!(stages(&plan), counted);
        assert_eq!(plan.supply(forward), Some(planner::Supply::Held));
        assert!(lists.iter().all(|&rep| plan.supply(rep).is_none()));
        (plan, held(&session))
    };
    let (second, kept) = again(PLENTY);
    assert_eq!(kept.len(), 3);
    let alone = second.peak_bytes() - beside;
    let (_, kept) = again(alone);
    assert_eq!(kept, [forward]);
}

/// The edges of both directions are read from the two lists of the file, or from the lists
/// that the session merged of them. The build of the forward lists counts both lists of
/// the file in its passes, and only the builds that read them there advise the system.
#[test]
fn a_build_from_the_merged_lists_counts_both_and_advises_neither() {
    /// A data part that keeps the advice it was given.
    struct Advised<'a>(&'a (dyn ByteSource + Sync), Mutex<Vec<AccessHint>>);
    impl ByteSource for Advised<'_> {
        fn len(&self) -> u64 {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            self.0.read_at(offset, buf)
        }
        fn as_slice(&self) -> Option<&[u8]> {
            self.0.as_slice()
        }
        fn advise(&self, _: Range<u64>, hint: AccessHint) {
            self.1.lock().unwrap().push(hint);
        }
    }

    let s = directed(300, 6000, 6);
    let op = call("triangles", Vec::new());
    let mut session = Session::new();
    let [out, inn] =
        [&s.out, s.inn.as_ref().unwrap()].map(|side| Advised(side.data(false), Mutex::default()));
    let lists = FileAdjacency {
        data: &out,
        inn: s.inn.as_ref().map(|i| (&i.index, &inn as _)),
        ..s.lists(false)
    };
    let ask = session.request(&lists, request(PLENTY, ONE()));
    let plan = planner::plan(&op, &s.graph(), &machine(), &ask).unwrap();
    let phases = plan.phases();
    assert_eq!(
        phases.iter().map(|p| p.name).collect::<Vec<_>>()[..2],
        ["merging", "orienting"]
    );
    let both = s.graph().data_bytes + s.graph().inn.unwrap().data_bytes;
    let reads = |k: usize| phases[k].bytes_read.map(|b| (b.low, b.high));
    assert_eq!(reads(1), Some((2 * both, 2 * both)));
    execute(
        &plan,
        &lists,
        &Memory::unlimited(),
        &mut session,
        &|_| {},
        None,
    )
    .unwrap();
    for side in [out, inn] {
        assert_eq!(
            side.1.into_inner().unwrap(),
            [phases[0].advice, AccessHint::Normal]
        );
    }
}

/// On a graph of 2^20 nodes and few edges or none, where a plan has no slack in its lists,
/// each call of triangles runs at the smallest budget it names, and at the one that keeps
/// the forward lists: each stage counts every array it holds, those of its edge maps
/// included.
#[test]
fn triangles_count_every_array_they_hold_on_a_sparse_graph() {
    const N: u32 = 1 << 20;
    let every = |step: u32, directed| {
        let mut offsets = vec![0];
        let mut targets = Vec::new();
        for v in 0..N {
            if v % step == 0 && v + 2 < N {
                targets.extend([v + 1, v + 2]);
            }
            offsets.push(targets.len() as u64);
        }
        Stored::new(offsets, targets, directed)
    };
    let none = |directed| Stored::new(vec![0; N as usize + 1], Vec::new(), directed);
    let graphs = [
        ("no edges", none(true)),
        ("few edges", every(2049, true)),
        ("no edges, undirected", none(false)),
    ];
    for (what, s) in &graphs {
        for op in everygraph_engine::operations() {
            if op.name != "triangles" || (op.flag.is_some() && !s.directed) {
                continue;
            }
            let op = op.variants(0).remove(0);
            let reference = bits(&s.in_memory(&op).unwrap());
            for t in [1, 4] {
                let force = Force {
                    threads: Some(threads(t)),
                    regime: Some(Regime::Mapped),
                    ..Force::default()
                };
                let what = format!("{what}, {:?}, {t} threads", op.entry().flag);
                named_budget_runs(&what, s, &op, force, &reference);
                for pages in [Pages::HEAP, WHOLE_PAGES] {
                    let ask = request(PLENTY, force);
                    let plan = planner::plan(&op, &s.graph(), &machine_of(pages), &ask).unwrap();
                    let keeps = plan.peak_bytes();
                    let session = &mut Session::new();
                    let (_, got, _) = planned_budget_of(pages, s, &op, keeps, force, session);
                    let got = got.unwrap_or_else(|e| panic!("{what} at {keeps}: {e}"));
                    assert_eq!(got, reference, "{what}");
                }
            }
        }
    }
}

/// Where a run cannot hold the forward lists to its end, it builds them for its call
/// alone and frees them once their triangles are counted: triangles then needs no more
/// than a run that never keeps them. The session loses those it kept, and keeps none until
/// a call that they fit to its end. The plan of the run under way decides the same.
#[test]
fn forward_lists_that_do_not_fit_to_the_end_are_freed_once_read() {
    let s = path(20_001);
    let n = 20_001;
    let op = call("triangles", Vec::new());
    let forward = forward();
    let force = Force {
        tier: Some(Tier::Compressed),
        regime: Some(Regime::Mapped),
        ..ONE()
    };
    let reference = bits(&s.in_memory(&op).unwrap());
    let holds = |plan: &Plan, name, holder| {
        let stage = plan.stages().iter().find(|s| s.name == name).unwrap();
        let held = stage.holders.iter().find(|h| h.name == holder);
        held.map(planner::PlanHolder::planned)
    };
    let lists = |plan: &Plan, name| holds(plan, name, "forward lists");
    let mut session = Session::new();
    let (keeps, got, _) = planned(&s, &op, PLENTY, force, &mut session);
    assert_eq!(got.unwrap(), reference);
    assert_eq!(keeps.supply(forward), Some(planner::Supply::Build));
    assert!(lists(&keeps, "triangles").is_some());
    assert_eq!(lists(&keeps, "clustering"), lists(&keeps, "triangles"));
    let enough = keeps.peak_bytes();
    // The result and the lists, 16 bytes a node and what the lists hold, against the
    // counters, 8 bytes a node, and the lists.
    let least = named_budget_runs("triangles", &s, &op, force, &reference);
    assert!(enough - least > 7 * n, "{enough} {least}");
    for (budget, kept) in [(enough - 1, None), (least, None), (enough, Some(forward))] {
        let (plan, got, _) = planned(&s, &op, budget, force, &mut session);
        assert_eq!(got.unwrap(), reference);
        let held: Vec<_> = session.held().map(|(rep, _)| rep).collect();
        assert_eq!(held, Vec::from_iter(kept), "{budget}");
        let alone = kept.is_none();
        let supply = if alone {
            planner::Supply::Alone
        } else {
            planner::Supply::Build
        };
        assert_eq!(plan.supply(forward), Some(supply));
        assert_eq!(lists(&plan, "triangles"), lists(&keeps, "triangles"));
        assert_eq!(lists(&plan, "clustering").is_none(), alone);
        let left = holds(&plan, "clustering", "neighbours");
        assert_eq!(left, alone.then_some(4 * n));
        let how = if alone {
            json!({"code": "passes", "low": 2, "high": 2})
        } else {
            json!({"code": "built", "for": "calls"})
        };
        assert_eq!(step(&plan, "orient the edges into memory"), Some(how));
        check_schema("plan:1", &json(&plan.to_json()));
        // Nor does a caller that then holds rows hold the lists beside them.
        let ask = Request {
            after: 1,
            ..request(budget, force)
        };
        let shown = planner::plan(&op, &s.graph(), &machine(), &ask).unwrap();
        assert_eq!(lists(&shown, "result").is_none(), alone, "{budget}");
        let under_way = plan.counted(counting::said(&[]));
        assert!(under_way.fits(), "{under_way:?}");
        assert_eq!(under_way.supply(forward), Some(supply));
    }
    // The session keeps them again: a call that they do not fit drops them first.
    let (plan, got, _) = planned(&s, &op, enough - 1, force, &mut session);
    assert_eq!(got.unwrap(), reference);
    assert!(plan.drops(forward) && session.held().next().is_none());
}

/// Keeping the forward lists never makes the call that builds them slower. Where the page
/// cache holds the edges beside a run that frees the lists, but not beside one that holds
/// them to its end, the first is planned, in memory, though both fit the budget; where it
/// holds them beside both, or beside neither, the session keeps the lists.
#[test]
fn forward_lists_are_kept_only_in_as_fast_a_regime() {
    let op = call("triangles", Vec::new());
    let g = GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
        ..counted_graph(100_000, 1_000_000, 1000, false, false)
    };
    let plan = |available, budget, force| {
        let m = Machine {
            memory: Some(SystemMemory::new(u64::MAX, available, None, None)),
            ..machine()
        };
        planner::plan(&op, &g, &m, &request(budget, force)).unwrap()
    };
    let in_memory = Force {
        regime: Some(Regime::InMemory),
        ..ONE()
    };
    let keeps = plan(PLENTY, PLENTY, in_memory).peak_bytes();
    let frees = plan(PLENTY, 1, in_memory).peak_bytes();
    assert!(frees < keeps, "{frees} {keeps}");
    let (build, alone) = (planner::Supply::Build, planner::Supply::Alone);
    for (beside, regime, supply) in [
        (keeps, Regime::InMemory, build),
        (keeps - 1, Regime::InMemory, alone),
        (frees, Regime::InMemory, alone),
        (frees - 1, Regime::Streamed, build),
    ] {
        let p = plan(g.data_bytes + beside, PLENTY, ONE());
        let got = (p.regime(), p.supply(forward()));
        assert_eq!(got, (regime, Some(supply)), "{beside}: {p:?}");
    }
}
