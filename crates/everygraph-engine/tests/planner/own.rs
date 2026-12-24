use super::*;

/// The representation that the entry of [`rating`] declares.
const LENGTHS: Representation = Representation::Own(&rating::LENGTHS);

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

/// The first call builds what its entry declares, in a stage of its own; the session
/// keeps it, and a second call reads it there: it has no build and reads no edge, also on
/// a stream. The document of each plan says so.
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
            (plan, out.run.bytes_read)
        };
        let (first, read) = run();
        assert_eq!(first.supply(LENGTHS), Some(planner::Supply::Build));
        assert_eq!(stages(&first).last_chunk(), Some(&["measuring", "rating"]));
        assert_eq!(
            step(&first, "measure each list"),
            Some(json!({"code": "built", "for": "calls"}))
        );
        let edges = s.graph().data_bytes;
        let stream = first.regime() == Regime::Streamed;
        assert_eq!(read, stream.then_some(edges));
        let (second, read) = run();
        assert_eq!(second.supply(LENGTHS), Some(planner::Supply::Held));
        assert_eq!(stages(&second), ["rating"]);
        assert_eq!(
            step(&second, "measure each list"),
            Some(json!({"code": "held", "for": "calls"}))
        );
        assert_eq!(read, stream.then_some(0));
        assert_eq!(second.phases()[0].bytes_read.map(|b| b.high), Some(0));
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
