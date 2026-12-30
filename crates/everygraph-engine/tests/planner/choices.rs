use super::*;

/// The planner takes fewer threads before it refuses, since each holds a reader of a
/// hub's length (a star). The refused plan is the one on the threads it would choose:
/// its refusal says what that needs, on how many threads, and offers two budgets, the
/// one-thread budget and the budget for all those threads.
#[test]
fn the_smallest_budget_is_the_one_of_the_fewest_threads() {
    let s = star(200_001);
    let op = kcore();
    let at = |t| {
        let force = Force {
            threads: Some(threads(t)),
            ..Force::default()
        };
        planner::plan(&op, &s.graph(), &machine(), &request(PLENTY, force))
            .unwrap()
            .peak_bytes()
    };
    let (many, one) = (at(4), at(1));
    assert!(one < many);
    let ask =
        |b| planner::plan(&op, &s.graph(), &machine(), &request(b, Force::default())).unwrap();
    let chosen = ask(PLENTY).threads();
    assert!(chosen.get() > 1);
    let plan = ask(one);
    assert!(plan.fits() && plan.threads() == threads(1));
    let refused = ask(one - 1);
    assert_eq!(refused.threads(), chosen);
    let all = at(chosen.get());
    assert_eq!(refused.peak_bytes(), all);
    let r = refused.refusal().unwrap();
    let shortfall = r.shortfall.as_ref().unwrap();
    assert_eq!(shortfall.smallest_budget_bytes, Some(one));
    assert_eq!(shortfall.needs_bytes, all);
    assert_eq!(shortfall.threads, chosen.get());
    let ways: Vec<(Change, WayNote, Option<u64>)> = r
        .ways_forward
        .iter()
        .map(|w| (w.change.clone(), w.note, w.needs_bytes))
        .collect();
    let budget = |memory| Change::Budget {
        memory: Some(memory),
        threads: None,
    };
    let smallest = WayNote::Smallest {
        counted: false,
        threads: Some(1),
    };
    assert_eq!(
        ways,
        [
            (budget(one), smallest, Some(one)),
            (budget(all), WayNote::ForAll(chosen.get()), Some(all)),
        ]
    );
    assert_ne!(planner::rounded(one), planner::rounded(all));
    // Both round to the same budget: one way, the smallest.
    let forced = Force {
        threads: Some(chosen),
        ..Force::default()
    };
    let r = planner::plan(&op, &s.graph(), &machine(), &request(1, forced)).unwrap();
    let notes: Vec<WayNote> = r
        .refusal()
        .unwrap()
        .ways_forward
        .iter()
        .map(|w| w.note)
        .collect();
    let smallest = WayNote::Smallest {
        counted: false,
        threads: None,
    };
    assert_eq!(notes, [smallest]);
}

#[test]
fn threads_are_the_physical_cores_and_fewer_for_a_small_graph() {
    let s = small();
    let op = wcc();
    let plan = |r: Request| planner::plan(&op, &s.graph(), &machine(), &r).unwrap();
    assert_eq!(
        plan(request(PLENTY, Force::default())).threads(),
        threads(1)
    );
    let mut big = s.graph();
    big.entries = 1 << 40;
    let plan = |r: Request| planner::plan(&op, &big, &machine(), &r).unwrap();
    assert_eq!(plan(Request::default()).threads(), threads(16));
    let asked = Request {
        threads: Some((threads(4), Origin::Argument)),
        ..Request::default()
    };
    assert_eq!(plan(asked).threads(), threads(4));
}

/// How the edge map reads follows the regime and the access: a stream runs every
/// second scan backwards (the elevator order) in tasks of its window, a random reader
/// outside memory advises the pages ahead, and the rest read as by default.
#[test]
fn the_edge_map_settings_follow_the_regime_and_the_access() {
    let s = path(3_000);
    let g = s.graph();
    let settings = |op: &Call, regime| {
        let force = Force {
            regime: Some(regime),
            ..Force::default()
        };
        let plan = planner::plan(op, &g, &machine(), &request(PLENTY, force)).unwrap();
        assert!(plan.fits() && plan.regime() == regime);
        (plan.settings(), plan.window())
    };
    let search = search(0, None, "out");
    let ranking = pagerank("full");
    let default = Settings::default();
    let prefetch = Settings {
        prefetch: true,
        ..default
    };
    assert_eq!(settings(&search, Regime::InMemory), (default, 0));
    assert_eq!(settings(&search, Regime::Mapped), (prefetch, 0));
    assert_eq!(settings(&ranking, Regime::InMemory), (default, 0));
    assert_eq!(settings(&ranking, Regime::Mapped), (default, 0));
    let (streamed, window) = settings(&ranking, Regime::Streamed);
    assert!(window > 0);
    assert_eq!(
        streamed,
        everygraph_kernels::edge_map::Compressed::settings_for(g.entries, g.data_bytes, window)
    );
    assert!(streamed.alternate && !streamed.prefetch);
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]
    /// The advice of a phase (ADR 0011), for every regime and on each side of its room: a
    /// graph in memory is warmed, a stream reads in order, and a mapped phase is random
    /// only when it reads at random and its working set is above the room.
    #[test]
    fn advice_is_random_only_for_random_access_over_its_budget(
        random: bool,
        regime in prop_oneof![Just(Regime::InMemory), Just(Regime::Mapped), Just(Regime::Streamed)],
        room in prop_oneof![Just(0_u64), Just(u64::MAX - 1), any::<u64>()],
        apart in -2_i64..=2,
    ) {
        let working_set = room.saturating_add_signed(apart);
        let expected = match regime {
            Regime::InMemory => AccessHint::WillNeed,
            Regime::Streamed => AccessHint::Sequential,
            _ if random && working_set > room => AccessHint::Random,
            _ => AccessHint::Normal,
        };
        prop_assert_eq!(advice(random, regime, working_set, room), expected);
    }
}

/// A stream whose stages read no list has a window as any other: what its largest stage
/// leaves of the budget, so the least at its smallest budget. `degrees` reads the lengths of
/// the out-lists from their index.
#[test]
fn a_stream_that_reads_no_list_has_the_window_its_largest_stage_leaves() {
    let g = counted_graph(1 << 20, 1 << 24, 1000, true, false);
    let force = Force {
        threads: Some(threads(1)),
        regime: Some(Regime::Streamed),
        ..Force::default()
    };
    let plan = |b| planner::plan(&degrees(), &g, &machine(), &request(b, force)).unwrap();
    let shortfall = plan(1).refusal().unwrap().shortfall.clone().unwrap();
    let smallest = shortfall.smallest_budget_bytes.unwrap();
    let (least, more) = (plan(smallest), plan(smallest + (1 << 20)));
    let mut holders = least.stages().iter().flat_map(|s| &s.holders);
    assert!(holders.all(|h| h.name != "read buffers"));
    assert_eq!(least.window(), 4096);
    let left = more.ledger() - least.ledger();
    assert_eq!(more.window() as u64, left / 2 / 4096 * 4096);
}

/// Where the system gives no memory figure, the budget stands for the memory the page
/// cache could use: the edges are in memory when they fit beside the state.
#[test]
fn the_regime_follows_the_edges_beside_the_state() {
    let s = small();
    let op = degrees();
    let plan =
        |b| planner::plan(&op, &s.graph(), &machine(), &request(b, Force::default())).unwrap();
    let state = plan(PLENTY).peak_bytes();
    let edges = s.out.index.data_bytes();
    assert_eq!(plan(state + edges).regime(), Regime::InMemory);
    assert_eq!(plan(state + edges - 1).regime(), Regime::Mapped);
    assert!(plan(state).fits() && !plan(state - 1).fits());
}

/// The nodes of the path whose regime follows the page cache: its data part is several
/// times the readers' buffers on 16 threads, whatever the kernels' batch, so that a
/// stream fits where the edges do not.
const PATH_NODES: u32 = 2_000_000;

/// The obvious choice with the machine's figures (ADR 0031, step 2): in memory when the
/// holders fit and the data part S is within M, the memory the operating system could give
/// the page cache beside the run; otherwise a scan streams and a search reads the map as
/// needed. M = min(machine available, limit available) − what the process's ledger holds
/// elsewhere − the plan's peak, and each figure counts the page cache it can reclaim, the
/// cached bytes of the data part among them, once. A data part the page cache holds but
/// cannot keep beside the run's peak streams. A budget that leaves only a little of what
/// is available, as the default of P-11 does, still plans in memory a cold graph that the
/// page cache can keep. The threads are the same on both sides of the switch, and the plan
/// says why.
#[test]
fn the_regime_follows_the_page_cache_beside_the_run() {
    let s = path(PATH_NODES);
    let (rank, bfs) = (pagerank("full"), search(0, None, "out"));
    let data = s.out.index.data_bytes();
    let in_memory = Force {
        regime: Some(Regime::InMemory),
        ..Force::default()
    };
    let held = |op| planner::plan(op, &s.graph(), &machine(), &request(PLENTY, in_memory)).unwrap();
    let peak = |op| held(op).peak_bytes();
    // The edges do not fit beside the state in the budget: only the page cache can
    // keep them.
    let budget = peak(&rank) + data - 1;
    let plan_in =
        |op, budget, available: u64, limit: Option<u64>, cached: Option<u64>, elsewhere| {
            let memory = SystemMemory::new(1 << 40, available, limit.map(|_| 1 << 40), limit);
            let machine = Machine {
                memory: Some(memory),
                ..machine()
            };
            let graph = GraphFacts {
                in_memory: cached.is_none(),
                stored: cached.map(|cached| planner::Stored {
                    cached: Some(cached),
                    direct: Ok(()),
                }),
                ..s.graph()
            };
            let request = Request {
                elsewhere,
                ..request(budget, Force::default())
            };
            planner::plan(op, &graph, &machine, &request).unwrap()
        };
    let plan = |op, available, limit, cached, elsewhere| {
        plan_in(op, budget, available, limit, cached, elsewhere)
    };
    let (p, threads) = (peak(&rank), plan(&rank, 0, None, Some(0), 0).threads());
    assert!(threads.get() > 1);
    // Why, as `regime.because` says it, which `explain` words: what the page cache could
    // use beside the run, and for a regime below the budget, what the state leaves.
    let expect = |plan: Plan, regime, code: &str| {
        assert_eq!(plan.regime(), regime, "{plan:?}");
        assert_eq!(plan.threads(), threads, "{plan:?}");
        let doc = json(&plan.to_json());
        let because = &doc["regime"]["because"];
        assert_eq!(because["code"], code, "{doc}");
        let figure = ["cache_keeps", "ratio"].contains(&code);
        assert_eq!(because["bytes"].is_u64(), figure, "{doc}");
        because["bytes"].as_u64()
    };
    let (keeps, fits, below, cached) = ("cache_keeps", "fits", "ratio", "cached");
    expect(
        plan(&rank, p + data, None, Some(0), 0),
        Regime::InMemory,
        keeps,
    );
    expect(
        plan(&rank, p + data - 1, None, Some(0), 0),
        Regime::Streamed,
        below,
    );
    expect(
        plan(&rank, p + data + 7, None, Some(0), 8),
        Regime::Streamed,
        below,
    );
    // The available memory counts the cached bytes once: a data part the page cache
    // holds is in memory only while it can keep it beside the run's peak.
    expect(
        plan(&rank, p + data, None, Some(data), 0),
        Regime::InMemory,
        cached,
    );
    expect(
        plan(&rank, p + data - 1, None, Some(data), 0),
        Regime::Streamed,
        below,
    );
    // What a limit leaves counts the page cache charged to it as free, as the probe
    // reports it (its usage less the file pages): the cached bytes are not added again.
    // As under `MemoryMax=1G` with S = 600 MB of which 400 MB are cached in the group, a
    // peak of 400 MB and 100 MB used besides: the limit leaves 900 MB, M = 500 MB < S.
    let (two_thirds, plenty) = (data * 2 / 3, 1 << 39);
    let limited = |left, cached| plan(&rank, plenty, Some(left), Some(cached), 0);
    expect(limited(p + data, two_thirds), Regime::InMemory, keeps);
    expect(limited(p + data - 1, two_thirds), Regime::Streamed, below);
    // A container whose limit leaves S beside a run it cannot keep S beside: the first
    // call filled the page cache, charged to the limit; the second's peak would evict part
    // of S on every pass, so it streams, buffered from what the page cache holds.
    let second = limited(p + data - 1, data);
    expect(second.clone(), Regime::Streamed, below);
    assert_eq!(second.read_mode(), ReadMode::Buffered, "{second:?}");
    expect(limited(p + data, data), Regime::InMemory, cached);
    // A graph that was never written is in memory.
    expect(plan(&rank, 0, None, None, 0), Regime::InMemory, fits);
    // A search reads lists at random: it never streams by itself.
    let search = |available| plan(&bfs, available, None, Some(0), 0).regime();
    assert_eq!(search(peak(&bfs) + data), Regime::InMemory);
    assert_eq!(search(peak(&bfs) + data - 1), Regime::Mapped);
    // At the smallest budget the plan fits, the holders fit exactly and the plan is in
    // memory.
    let smallest = plan_in(&rank, p, plenty, None, Some(0), 0);
    let free = expect(smallest.clone(), Regime::InMemory, keeps).unwrap();
    assert_eq!((free + 500_000_000) / 1_000_000_000, 550);
    assert_eq!(smallest.peak_bytes(), p);
    // The edges fit the budget beside the holders exactly when the ledger leaves their
    // bytes; one byte less and only the page cache keeps them.
    let ledger = p - held(&rank).reserve();
    let file = FileBytes::mapped(s.graph().bytes);
    let edges_fit = ledger + data + reserve(threads.get(), file, ledger + data);
    let at = |b| plan_in(&rank, b, plenty, None, Some(0), 0);
    assert_eq!(at(edges_fit).ledger(), ledger + data);
    expect(at(edges_fit), Regime::InMemory, fits);
    expect(at(edges_fit - 1), Regime::InMemory, keeps);
    // All that is available but a little for the budget, as P-11's default leaves it.
    let available = 4 * (p + data);
    let machine = Machine {
        memory: Some(SystemMemory::new(1 << 40, available, None, None)),
        ..machine()
    };
    let near_all = request(available - (1 << 20), Force::default());
    let plan = planner::plan(&rank, &s.graph(), &machine, &near_all).unwrap();
    assert_eq!(plan.regime(), Regime::InMemory, "{plan:?}");
}

/// Where the system reports no memory figure (wasm32, a platform with no memory query),
/// the default budget is the smallest that fits the plan on its threads (P-11). The
/// budget stands for the memory the page cache could use and leaves it none, so a
/// written graph stays on disk, a graph never written is in memory, and the plan says
/// why its budget is no larger.
#[test]
fn without_a_memory_figure_the_default_budget_is_the_smallest_that_fits() {
    let s = path(200_000);
    let why = json!({"code": "no_figure"});
    for op in [pagerank("full"), search(0, None, "out")] {
        let plenty = planner::plan(
            &op,
            &s.graph(),
            &machine(),
            &request(PLENTY, Force::default()),
        );
        let plenty = plenty.unwrap();
        // What the ledger holds for other calls changes nothing: no figure is read.
        for elsewhere in [0, 1 << 30] {
            let default = Request {
                elsewhere,
                ..Request::default()
            };
            let plan = planner::plan(&op, &s.graph(), &machine(), &default).unwrap();
            assert!(plan.fits() && plan.regime() != Regime::InMemory, "{plan:?}");
            assert_eq!(plan.threads(), plenty.threads(), "{plan:?}");
            assert_eq!(plan.budget(), plan.peak_bytes(), "{plan:?}");
            let doc = json(&plan.to_json());
            check_schema("plan:1", &doc);
            assert_eq!(doc["budget"]["memory_from"], "default", "{doc}");
            assert_eq!(doc["regime"]["because"], why, "{doc}");
            assert!(doc["machine"].get("memory_bytes").is_none(), "{doc}");
            // The smallest: a byte less does not fit on those threads.
            let fixed = Force {
                threads: Some(plan.threads()),
                ..Force::default()
            };
            let below = request(plan.budget() - 1, fixed);
            let below = planner::plan(&op, &s.graph(), &machine(), &below).unwrap();
            assert!(!below.fits(), "{below:?}");
        }
        // The same graph, never written: in memory within the same kind of budget.
        let unwritten = GraphFacts {
            in_memory: true,
            stored: None,
            ..s.graph()
        };
        let plan = planner::plan(&op, &unwritten, &machine(), &Request::default()).unwrap();
        assert!(plan.fits() && plan.regime() == Regime::InMemory, "{plan:?}");
        assert_eq!(plan.budget(), plan.peak_bytes(), "{plan:?}");
        assert_eq!(
            json(&plan.to_json())["regime"]["because"],
            json!({"code": "fits"})
        );
        // A budget the caller gives stands for the memory, as before: the reason is the
        // budget's arithmetic.
        let given = planner::plan(
            &op,
            &s.graph(),
            &machine(),
            &request(PLENTY, Force::default()),
        );
        let given = json(&given.unwrap().to_json());
        assert_eq!(given["budget"]["memory_from"], "argument", "{given}");
        assert_ne!(given["regime"]["because"], why, "{given}");
    }
}

/// A graph whose compressed edges do not fit beside the state is streamed when the
/// stream's readers do: the plan fits, gives the bits of the in-memory run, and the
/// run reserves no more than the plan's peak. The edges of the path are not in the
/// budget; only the windows are. Without a forced thread count the planner takes the
/// most threads the plan fits on, and no fewer to hold the edges.
#[test]
fn edges_that_do_not_fit_are_streamed_within_the_planned_peak() {
    let s = path(200_000);
    let op = pagerank("full");
    let reference = bits(&s.in_memory(&op).unwrap());
    // On 4 threads: on fewer, the decode readers are smaller and the edges fit.
    let four = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    let in_memory = planner::plan(&op, &s.graph(), &machine(), &request(PLENTY, four)).unwrap();
    assert_eq!(in_memory.regime(), Regime::InMemory);
    let budget = in_memory.peak_bytes() + s.out.index.data_bytes() - 1;
    let (plan, got, peak) = planned(&s, &op, budget, four, &mut Session::new());
    assert_eq!(plan.regime(), Regime::Streamed, "{plan:?}");
    assert!(plan.fits() && plan.window() > 0, "{plan:?}");
    assert_eq!(got.unwrap(), reference);
    assert!(
        peak <= plan.peak_bytes() && plan.peak_bytes() <= budget,
        "reserved {peak}, planned {}, budget {budget}",
        plan.peak_bytes()
    );
    let free = planned(&s, &op, budget, Force::default(), &mut Session::new());
    assert_eq!(free.0.threads(), plan.threads(), "{:?}", free.0);
    assert!(free.0.fits() && free.2 <= free.0.peak_bytes());
    assert_eq!(free.1.unwrap(), reference);
}

/// The reserve of a plan counts what the plan holds of its graph file (P-21, ADR 0035):
/// the page tables of what it reads through the map, and the index of what it reads
/// through the page cache. That is the file on the map; on a stream, which reads the data
/// part by positional reads, the file less that part in the page tables, and in the index
/// too when the reads are direct. So where the data part's page tables are more than a
/// stream's readers, the smallest budget of a scan is its stream's, and a budget
/// between that and the smallest on the map, where no plan on the map runs, runs.
#[test]
fn a_stream_counts_no_page_tables_for_the_data_part_it_reads_apart() {
    let op = pagerank("full");
    let written = |nodes, entries| GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
        ..counted_graph(nodes, entries, 1000, false, false)
    };
    let g = written(1 << 20, 1 << 30);
    let forced = |regime, read_mode| Force {
        regime,
        read_mode,
        threads: Some(threads(1)),
        ..Force::default()
    };
    let at = |g: &GraphFacts, budget, force| {
        planner::plan(&op, g, &machine(), &request(budget, force)).unwrap()
    };
    let whole = FileBytes::mapped(g.bytes);
    let rest = FileBytes::mapped(g.bytes - g.data_bytes);
    let through_cache = FileBytes {
        cached: g.bytes,
        ..rest
    };
    for (regime, read_mode, files) in [
        (Regime::InMemory, None, whole),
        (Regime::Mapped, None, whole),
        (Regime::Streamed, Some(ReadMode::Mapped), whole),
        (Regime::Streamed, Some(ReadMode::Buffered), through_cache),
        (Regime::Streamed, Some(ReadMode::Direct), rest),
    ] {
        let plan = at(&g, PLENTY, forced(Some(regime), read_mode));
        let what = format!("{regime:?} {read_mode:?}");
        assert_eq!((plan.regime(), plan.files()), (regime, files), "{what}");
        let ledger = plan.peak_bytes() - plan.reserve();
        assert_eq!(plan.reserve(), reserve(1, files, ledger), "{what}");
        let within = everygraph_core::ledger_within(PLENTY, 1, files);
        assert_eq!(plan.ledger(), within, "{what}");
    }
    // A graph that was never written has no part to read apart, and is memory of the
    // process: page tables, and no index.
    let unwritten = GraphFacts {
        in_memory: true,
        stored: None,
        ..g.clone()
    };
    let memory = FileBytes { cached: 0, ..whole };
    let stream = forced(Some(Regime::Streamed), None);
    for force in [stream, forced(None, None)] {
        assert_eq!(at(&unwritten, PLENTY, force).files(), memory);
    }
    // A file whose caller offers no stream is read through its map, in both terms.
    let unstreamed = GraphFacts {
        stored: None,
        ..g.clone()
    };
    for force in [stream, forced(None, None)] {
        assert_eq!(at(&unstreamed, PLENTY, force).files(), whole);
    }
    // A kept result is served without the edges: the rest of the file, and the index of
    // the result's bytes (a rank of 8 bytes a node), which a file read again serves
    // through the page cache; in any regime and read mode. After a run of its session on
    // the map it counts what that run left.
    let kept = GraphFacts {
        kept: true,
        ..g.clone()
    };
    let served = FileBytes {
        cached: rest.cached + 8 * u64::from(g.nodes),
        ..rest
    };
    for force in [
        forced(None, None),
        forced(Some(Regime::Mapped), None),
        forced(Some(Regime::Streamed), Some(ReadMode::Buffered)),
    ] {
        let plan = at(&kept, PLENTY, force);
        assert!(plan.kept() && plan.fits());
        assert_eq!(plan.files(), served, "{force:?}");
        let ledger = plan.peak_bytes() - plan.reserve();
        assert_eq!(plan.reserve(), reserve(1, served, ledger), "{force:?}");
        let after = Request {
            left: whole,
            ..request(PLENTY, force)
        };
        let plan = planner::plan(&op, &kept, &machine(), &after).unwrap();
        assert_eq!(plan.files(), whole, "{force:?}");
    }

    let smallest = |g: &GraphFacts, force| {
        let refused = at(g, 1, force);
        let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
        shortfall.smallest_budget_bytes.unwrap()
    };
    let on_map = smallest(&g, forced(Some(Regime::Mapped), None));
    let buffered = smallest(&g, forced(Some(Regime::Streamed), Some(ReadMode::Buffered)));
    let tables = g.data_bytes / 511;
    assert!(
        buffered < on_map && on_map - buffered <= tables + 1,
        "{buffered} on a buffered stream, {on_map} on the map, {tables} of page tables"
    );
    let on_stream = smallest(&g, stream);
    let index = reserve(1, through_cache, 0) - reserve(1, rest, 0);
    assert_eq!(buffered - on_stream, index);
    assert!(index.abs_diff(g.data_bytes / 435) <= 1, "{index}");
    assert_eq!(smallest(&g, forced(None, None)), on_stream);
    let plan = at(&g, on_stream, forced(None, None));
    assert!(plan.fits() && plan.regime() == Regime::Streamed, "{plan:?}");
    assert_eq!(plan.peak_bytes(), on_stream);
    assert!(!at(&g, on_stream - 1, forced(None, None)).fits());
    let between = on_stream + (on_map - on_stream) / 2;
    let plan = at(&g, between, forced(None, None));
    assert!(plan.fits() && plan.regime() == Regime::Streamed, "{plan:?}");
    assert!(!at(&g, between, forced(Some(Regime::Mapped), None)).fits());
    // Where the plan on the map fits too, the stream is judged in its own ledger, which
    // its reserve leaves larger: at the smallest budget on the map the stream holds more
    // than the ledger of the plan on the map has, and is the plan.
    let on_the_map = at(&g, on_map, forced(Some(Regime::Mapped), None));
    let plan = at(&g, on_map, forced(None, None));
    let held = plan.peak_bytes() - plan.reserve();
    assert!(on_the_map.fits() && plan.regime() == Regime::Streamed);
    assert!(
        on_the_map.ledger() < held && held <= plan.ledger(),
        "{held} of {}, {} on the map",
        plan.ledger(),
        on_the_map.ledger()
    );
    // A reader's window is half of what the stream's own ledger leaves, in whole blocks
    // of 4 KiB. The ledger of a direct stream has the index more, less the page tables
    // of those bytes.
    let reading = |mode| {
        let plan = at(&g, on_map, forced(Some(Regime::Streamed), Some(mode)));
        (plan.window() as u64, plan.ledger())
    };
    let (through_cache, direct) = (reading(ReadMode::Buffered), reading(ReadMode::Direct));
    assert!((direct.1 - through_cache.1).abs_diff(index * 511 / 512) <= 1);
    assert!((direct.0 - through_cache.0).abs_diff((direct.1 - through_cache.1) / 2) < 4096);
    // The readers of a stream of a small data part are more than its page tables: the
    // smallest budget is the one on the map.
    let small = written(1000, 50_000);
    let on_map = smallest(&small, forced(Some(Regime::Mapped), None));
    assert!(on_map < smallest(&small, stream));
    assert_eq!(smallest(&small, forced(None, None)), on_map);
    assert_eq!(at(&small, 1, forced(None, None)).regime(), Regime::Mapped);
}

#[test]
fn a_budget_above_the_machine_is_a_usage_error_and_above_free_memory_is_honoured() {
    let s = small();
    let mut m = machine();
    m.memory = Some(SystemMemory::new(
        64_000_000_000,
        16_300_000_000,
        None,
        None,
    ));
    let op = kcore();
    let refused = planner::plan(
        &op,
        &s.graph(),
        &m,
        &request(80_000_000_000, Force::default()),
    )
    .unwrap_err();
    assert_eq!(refused.error, "UsageError");
    // What is free now, as a budget that can be typed and is never more than is free.
    assert_eq!(refused.ways_forward[0].note, WayNote::Free);
    assert_eq!(refused.ways_forward[0].needs_bytes, Some(16_000_000_000));
    check_schema("error:1", &json(&refused.to_json()));
    let plan = planner::plan(
        &op,
        &s.graph(),
        &m,
        &request(40_000_000_000, Force::default()),
    )
    .unwrap();
    assert!(plan.fits());
    assert_eq!(
        json(&plan.to_json())["budget"]["above_free"],
        Value::Bool(true)
    );
    // The default follows what is free, less the 1 GiB of the other processes (P-11): the
    // share of the machine is more.
    let default = planner::plan(&op, &s.graph(), &m, &Request::default()).unwrap();
    assert_eq!(default.threads(), plan.threads());
    assert_eq!(default.budget(), 16_300_000_000 - (1 << 30));
    assert_eq!(
        json(&default.to_json())["budget"]["memory_from"],
        Value::String("default".to_owned())
    );
    // On an idle machine it is the share of the memory the process may use: of the
    // limit, when one is set.
    for (limit, share) in [
        (None, 51_200_000_000),
        (Some(10_000_000_000), 8_000_000_000_u64),
    ] {
        m.memory = Some(SystemMemory::new(
            64_000_000_000,
            60_000_000_000,
            limit,
            limit,
        ));
        let idle = planner::plan(&op, &s.graph(), &m, &Request::default()).unwrap();
        assert_eq!(idle.budget(), share);
    }
    // Windows: the commit charge left bounds it.
    m.memory = Some(
        SystemMemory::new(64_000_000_000, 60_000_000_000, None, None).with_commit(4_000_000_000),
    );
    let committed = planner::plan(&op, &s.graph(), &m, &Request::default()).unwrap();
    assert_eq!(committed.budget(), 4_000_000_000 - (1 << 30));
}

/// Memory and free space the platform does not report are absent from the plan, never 0
/// (`docs/ux-contract.md` § 3.6); what it reports is written.
#[test]
fn memory_the_platform_does_not_report_is_absent_from_the_plan() {
    let s = small();
    let mut m = Machine {
        storage: None,
        ..machine()
    };
    let unknown = planner::plan(&kcore(), &s.graph(), &m, &Request::default()).unwrap();
    let doc = json(&unknown.to_json());
    check_schema("plan:1#/$defs/machine", &doc["machine"]);
    check_schema("plan:1#/properties/scratch", &doc["scratch"]);
    assert!(doc["machine"].get("memory_bytes").is_none(), "{doc}");
    assert!(doc["machine"].get("memory_free_bytes").is_none(), "{doc}");
    assert!(doc["scratch"].get("free_bytes").is_none(), "{doc}");
    m.memory = Some(SystemMemory::new(
        64_000_000_000,
        16_000_000_000,
        None,
        None,
    ));
    let known = planner::plan(&kcore(), &s.graph(), &m, &Request::default()).unwrap();
    let doc = json(&known.to_json());
    assert_eq!(doc["machine"]["memory_bytes"], 64_000_000_000_u64, "{doc}");
    assert_eq!(
        doc["machine"]["memory_free_bytes"], 16_000_000_000_u64,
        "{doc}"
    );
}

#[test]
fn a_refusal_offers_only_what_works() {
    let s = small();
    let full = pagerank("full");
    let low = pagerank("low");
    let plan = |op: &Call, b| {
        planner::plan(op, &s.graph(), &machine(), &request(b, Force::default())).unwrap()
    };
    let need_low = plan(&low, PLENTY).peak_bytes();
    let refused = plan(&full, need_low);
    let ways: Vec<Change> = refused
        .refusal()
        .unwrap()
        .ways_forward
        .iter()
        .map(|w| w.change.clone())
        .collect();
    assert_eq!(ways.len(), 2, "{ways:?}");
    assert!(matches!(
        ways[0],
        Change::Budget {
            memory: Some(_),
            ..
        }
    ));
    assert_eq!(
        ways[1],
        Change::Lighter(
            "precision",
            everygraph_kernels::operation::Literal::Choice("low"),
        )
    );
    let refused = plan(&full, need_low - 1);
    assert_eq!(refused.refusal().unwrap().ways_forward.len(), 1);
    // No budget on a machine smaller than the smallest: no `--memory` line (P-15), and
    // the smallest budget is still named (M-5).
    let mut m = machine();
    m.memory = Some(SystemMemory::new(100, 50, None, None));
    let p = planner::plan(&full, &s.graph(), &m, &request(10, Force::default())).unwrap();
    let r = p.refusal().unwrap();
    assert_eq!(
        r.shortfall.as_ref().unwrap().smallest_budget_bytes,
        Some(p.peak_bytes())
    );
    assert_eq!(r.ways_forward[0].change, Change::Machine(p.peak_bytes()));
}

#[test]
fn smallest_budgets_are_rounded_up_to_a_value_that_can_be_typed() {
    // Two significant digits at every size: at most a tenth above the bytes.
    assert_eq!(planner::rounded(5_598_053_768), 5_600_000_000);
    assert_eq!(planner::rounded(1_200_000_001), 1_300_000_000);
    assert_eq!(planner::rounded(100_700_000), 110_000_000);
    assert_eq!(planner::rounded(2_860_001), 2_900_000);
    assert_eq!(planner::rounded(64), 64);
    assert_eq!(planner::rounded(1_501), 1_600);
    assert_eq!(planner::rounded(99_000_001), 100_000_000);
    assert_eq!(planner::rounded(4_200_000_001), 4_300_000_000);
    assert_eq!(planner::rounded(10_080_079_760), 11_000_000_000);
    assert_eq!(planner::rounded(83_700_000_000), 84_000_000_000);
    for bytes in [
        1,
        9,
        10,
        99,
        101,
        1_501,
        99_999_999,
        100_000_001,
        4_000_000_001,
    ] {
        let up = planner::rounded(bytes);
        assert!(up >= bytes && (up - bytes) * 10 <= bytes, "{bytes} to {up}");
    }
    // What is there is rounded down to the same values, and never up.
    for (bytes, down) in [
        (8_100_000_000, 8_100_000_000),
        (3_999_999_999, 3_900_000_000),
        (1_200_000_001, 1_200_000_000),
        (999_999_999, 990_000_000),
        (115_713_561, 110_000_000),
        (99_999_999, 99_000_000),
        (18_874_368, 18_000_000),
        (1_501, 1_500),
        (64, 64),
        (0, 0),
    ] {
        assert_eq!(planner::rounded_down(bytes), down);
        assert_eq!(planner::rounded(down), down.max(1));
    }
    assert_eq!(planner::rounded(0), 1);
}

/// The plan counts the pages the ledger rounds each array to (`Pages::rounding`): with
/// pages of a forced size, every operation runs at the budget its own plan names, and
/// the ledger's peak stays within it; on the lists, and on a raw copy that the run decodes
/// first, whose two arrays are rounded while it is decoded, under the kernel and beside
/// the result. Once the run is done, what the ledger holds is within the plan's last stage
/// less the caller's rows. Without the rounding in the plan, a plan that fits is refused
/// during its run, or the caller's rows after it.
///
/// A plan sizes its arrays by the nodes, the entries, the threads and the representations
/// that a run builds: one graph for each way. A page is far larger than an array of the small
/// ones, so that one array that is not counted shows there: in the lists of a directed graph,
/// with its in-lists, without them and with the counts of its events; of an undirected one
/// of a few nodes, of some lists and of long lists; and of none or one node.
///
/// In the star the nodes and not the bytes bound the arrays, and two threads run. An array of
/// 4 bytes a node ends there 932 bytes above two pages: almost all that the plan counts for it
/// is held, and one more array that is not counted does not fit in what is left. With 40,001
/// nodes it does, and the missing array is not seen.
///
/// Every call runs on the graph of seven nodes and on the smaller ones: calls with one plan can
/// run in more iterations or fewer, as communities of high and of normal quality do. On a larger
/// graph one call of each plan runs.
#[test]
fn a_plan_counts_the_pages_its_arrays_are_rounded_to() {
    const ROWS: u64 = 8 << 20;
    fn forced() -> Rounding {
        Rounding {
            from: 1 << 10,
            page: 1 << 16,
        }
    }
    let pages = Pages::HEAP.with_rounding(forced);
    let m = Machine {
        pages: forced(),
        ..machine()
    };
    let mut lacking = directed(300, 900, 7);
    lacking.inn = None;
    let graphs = [
        ("directed", directed(300, 900, 7)),
        ("directed, no in-lists", lacking),
        (
            "counted",
            Stored::with_counts(&multigraph(200, 700, 5, true), true),
        ),
        ("no node", Stored::new(vec![0], Vec::new(), false)),
        ("one node", Stored::new(vec![0, 0], Vec::new(), false)),
        (
            "one node, directed",
            Stored::new(vec![0, 0], Vec::new(), true),
        ),
        ("small", small()),
        ("grid", grid(12)),
        ("dense", planted(1, 30, 30, 1)),
        ("star", star(33_001)),
    ];
    let (mut checked, mut on_a_copy) = (0, 0);
    for (name, s) in &graphs {
        let g = s.graph();
        let mut planned = BTreeSet::new();
        for (op, force) in operations(s.nodes())
            .into_iter()
            .flat_map(|op| [(op.clone(), Force::default()), (op, raw_tier())])
        {
            let ask = |budget, after| {
                let request = Request {
                    after,
                    ..request(budget, force)
                };
                planner::plan(&op, &g, &m, &request).unwrap()
            };
            let plenty = ask(PLENTY, 0);
            if plenty.refusal().is_some() || plenty.unbounded().is_some() {
                continue;
            }
            let named = plenty.peak_bytes();
            let plan = ask(named, 0);
            let what = format!("{name} {} {:?}", op.name(), plan.tier());
            let is_new = planned.insert(format!("{what} {:?}", plan.stages()));
            if !is_new && s.nodes() > small().nodes() {
                continue;
            }
            assert!(plan.fits(), "{what}: {plan:?}");
            // As Python does: the ledger gets the budget less the reserve and the open
            // graph.
            let ledger = plan.ledger() - g.held;
            let accountant = Arc::new(Apart::new(Budget::new(ledger).with_pages(pages), &[]));
            let memory = Memory::from(Arc::clone(&accountant));
            let lists = s.lists(plan.regime() == Regime::Mapped);
            let begin = |p: &planner::Phase| accountant.begin(p.name);
            let mut session = Session::new();
            let got = execute(&plan, &lists, &memory, &mut session, &begin, None);
            let table = got.unwrap_or_else(|e| panic!("{what}: {e}\n{plan:?}"));
            let counted = plan.peak_bytes() - plan.reserve() - g.held;
            assert!(accountant.budget.peak() <= counted, "{what}");
            check_stages(&plan, &accountant, g.held, &what);
            // The result and what the session keeps, beside the rows of a caller.
            let after = ask(PLENTY, ROWS);
            let (_, last) = after.stages().last().unwrap().holders.split_last().unwrap();
            let last: u64 = last.iter().map(planner::PlanHolder::planned).sum();
            let held = accountant.budget.used() + g.held;
            assert!(held + ROWS <= last, "{what}: {held} held, {last} planned");
            drop((table, session));
            checked += 1;
            on_a_copy += usize::from(plan.tier() == Tier::Raw);
        }
    }
    assert!(checked > 20 && on_a_copy > 10, "{checked}, {on_a_copy}");
}

/// The default budget of a plan (P-11) with stubbed figures of the operating system: four
/// fifths of the memory the process may use (a control group's limit, else the
/// machine's), but no more than what the limit leaves, nor than what the machine has
/// available (on Windows the commit charge left at most) less 1 GiB for the others, or
/// less half of it. It is 0 when less is free than the reserve of the 16 threads the call
/// takes, 16 MiB and 2 MiB a thread; on 4 threads that is less. Where the system reports
/// no figure, the default is the smallest budget that fits the plan on its threads: for a
/// graph in memory, the peak of its plan with no limit.
#[test]
fn the_default_budget_of_a_plan_follows_the_figures_of_the_system() {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    let g = GraphFacts {
        in_memory: true,
        ..counted_graph(1 << 20, 1 << 40, 1 << 10, false, false)
    };
    let op = wcc();
    let default = |memory: Option<SystemMemory>, request: Request| {
        let m = Machine {
            memory,
            ..machine()
        };
        let plan = planner::plan(&op, &g, &m, &request).unwrap();
        let doc = json(&plan.to_json());
        assert_eq!(doc["budget"]["memory_from"], "default", "{doc}");
        assert_eq!(doc["budget"]["memory_bytes"], plan.budget(), "{doc}");
        plan
    };
    let figures = SystemMemory::new;
    let cases = [
        // A control group's limit with all of it left: the share of the limit.
        (
            figures(64 * GIB, 60 * GIB, Some(10 * GIB), Some(10 * GIB)),
            8 * GIB,
        ),
        // A limit that leaves little: what it leaves.
        (
            figures(64 * GIB, 60 * GIB, Some(10 * GIB), Some(3 * GIB)),
            3 * GIB,
        ),
        // No limit, an idle machine: the share of the machine.
        (figures(64 * GIB, 60 * GIB, None, None), 54_975_581_388),
        // No limit, little available when the call starts.
        (figures(64 * GIB, 5 * GIB, None, None), 4 * GIB),
        // A commit charge left (Windows) below the share.
        (
            figures(64 * GIB, 60 * GIB, None, None).with_commit(7 * GIB),
            6 * GIB,
        ),
        // Less than the reserve is free.
        (figures(64 * GIB, 40 * MIB, None, None), 0),
    ];
    for (memory, expected) in cases {
        let plan = default(Some(memory), Request::default());
        assert_eq!(plan.budget(), expected, "{memory:?}");
    }
    let four = Request {
        threads: Some((threads(4), Origin::Argument)),
        ..Request::default()
    };
    let little = default(Some(figures(64 * GIB, 40 * MIB, None, None)), four);
    assert_eq!(little.budget(), 20 * MIB);
    // No figure: the peak of the plan with no limit, on its threads, and no byte less.
    let none = default(None, Request::default());
    let unlimited = planner::plan(&op, &g, &machine(), &request(PLENTY, Force::default()));
    let unlimited = unlimited.unwrap();
    assert_eq!(none.threads(), threads(16));
    assert_eq!((none.budget(), none.fits()), (unlimited.peak_bytes(), true));
    let fixed = Force {
        threads: Some(threads(16)),
        ..Force::default()
    };
    let below = planner::plan(&op, &g, &machine(), &request(none.budget() - 1, fixed));
    assert!(!below.unwrap().fits());
}

/// At the default budget on a loaded machine, a cold graph that the page cache can hold
/// is planned in memory, not streamed and direct (ADR 0031, step 2): the default takes
/// all that is available but the 1 GiB of the other processes, and M is what is available
/// less the plan's peak, not less the budget. On the same machine with a byte
/// less available than the peak and the data part, the plan streams, direct while
/// nothing of the data part is cached, and buffered once the page cache holds it.
#[test]
fn at_the_default_budget_a_cold_graph_the_page_cache_can_hold_is_in_memory() {
    let stored = |cached| {
        Some(planner::Stored {
            cached: Some(cached),
            direct: Ok(()),
        })
    };
    let g = counted_graph(1 << 24, 1 << 30, 1 << 10, false, false);
    let data = g.data_bytes;
    let op = pagerank("full");
    let default = |available: u64, cached: u64| {
        let m = Machine {
            memory: Some(SystemMemory::new(1 << 40, available, None, None)),
            ..machine()
        };
        let graph = GraphFacts {
            stored: stored(cached),
            ..g.clone()
        };
        let plan = planner::plan(&op, &graph, &m, &Request::default()).unwrap();
        assert_eq!(plan.budget(), available - (1 << 30), "{plan:?}");
        assert!(plan.fits() && plan.threads() == threads(16), "{plan:?}");
        plan
    };
    let peak = default(1 << 39, 0).peak_bytes();
    let held = default(peak + data, 0);
    assert!(data > held.budget() - peak && data > 1 << 30);
    assert_eq!(
        (held.regime(), held.read_mode()),
        (Regime::InMemory, ReadMode::Mapped)
    );
    let cold = default(peak + data - 1, 0);
    assert_eq!(
        (cold.regime(), cold.read_mode()),
        (Regime::Streamed, ReadMode::Direct)
    );
    let warm = default(peak + data - 1, data);
    assert_eq!(
        (warm.regime(), warm.read_mode()),
        (Regime::Streamed, ReadMode::Buffered)
    );
}

/// What a caller takes once the run is done (the rows a command prints) is a stage of
/// its own, `result`: the open graph's indexes, the result and those bytes, without the
/// run's working memory. Rows within what the run frees add nothing to the plan's peak;
/// larger ones raise it to that stage, by less than the same bytes held for the whole
/// call. The estimate of the run does not count them. At the smallest budget the call is
/// admitted into a ledger of that size and completes, and once its grant is dropped
/// the ledger has the rows' bytes. What the session keeps of the run stays beside the
/// result: the in-lists that the run built.
#[test]
fn what_a_caller_takes_after_the_run_is_a_stage_of_its_own() {
    let s = path(20_001);
    let op = pagerank("full");
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let held = s.graph().held;
    let plan = |after: u64, beside: u64, budget: u64| {
        let graph = GraphFacts {
            held: held + beside,
            ..s.graph()
        };
        let ask = Request {
            after,
            ..request(budget, one)
        };
        planner::plan(&op, &graph, &machine(), &ask).unwrap()
    };
    let ledger = |p: &Plan| p.peak_bytes() - p.reserve();
    let alone = plan(0, 0, PLENTY);
    let result = op.result(Shape::default()).bytes(s.nodes());
    let working = ledger(&alone) - held - result;
    assert!(working > 0 && alone.stages().iter().all(|s| s.name != "result"));
    let within = plan(working, 0, PLENTY);
    assert_eq!(within.peak_bytes(), alone.peak_bytes());
    let last = within.stages().last().unwrap();
    let holders: Vec<(&str, Option<u64>)> = last.holders.iter().map(|h| (h.name, h.most)).collect();
    let outside = reserve(1, within.files(), held + result + working);
    assert_eq!(last.name, "result");
    assert_eq!(
        holders,
        [
            ("graph indexes", Some(held)),
            ("result", Some(result)),
            ("rows", Some(working)),
            ("memory outside the ledger", Some(outside)),
        ]
    );
    check_schema("plan:1", &json(&within.to_json()));
    let rows = working + 4096;
    let after = plan(rows, 0, PLENTY);
    assert_eq!(ledger(&after), held + result + rows);
    assert_eq!(ledger(&plan(0, rows, PLENTY)), ledger(&alone) + rows);
    assert_eq!(after.run_bytes(), alone.run_bytes());
    assert_eq!(after.run_bytes(), ledger(&alone) - held);
    // The smallest budget runs, and leaves the rows their bytes once the run is done.
    // A byte less is refused with what the peak holds, the rows and the result, not the
    // state of the run.
    let smallest = after.peak_bytes();
    let refused = plan(rows, 0, smallest - 1);
    let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
    let Some(planner::Breakdown::Holders(parts)) = &shortfall.parts else {
        panic!("{shortfall:?}");
    };
    let parts: Vec<(&str, u64)> = parts.iter().map(|p| (p.name, p.bytes)).collect();
    assert_eq!(parts, [("rows", rows), ("result", result)]);
    assert_eq!(shortfall.smallest_budget_bytes, Some(smallest));
    let root = process(smallest, held);
    let ask = Request {
        after: rows,
        ..request(smallest, one)
    };
    let admitted = planner::plan(&op, &s.graph(), &machine(), &ask.within(&root, held)).unwrap();
    let mut session = Session::new();
    let grant = admitted.admit(&root, &mut session).unwrap();
    let lists = s.lists(grant.plan().regime() == Regime::Mapped);
    let table = execute(
        grant.plan(),
        &lists,
        &grant.memory(),
        &mut session,
        &|_| {},
        None,
    );
    let table = table.unwrap();
    assert_eq!(bits(&table), bits(&s.in_memory(&op).unwrap()));
    drop(grant);
    let memory = Memory::from(Arc::clone(&root));
    let printed = memory.reserve("rows", MemoryKind::Anonymous, rows).unwrap();
    drop((printed, table));
    let bare = Stored {
        inn: None,
        ..directed(300, 900, 6)
    };
    let ask = Request {
        after: 1 << 20,
        ..request(PLENTY, one)
    };
    let built = planner::plan(&op, &bare.graph(), &machine(), &ask).unwrap();
    let [.., run, last] = built.stages() else {
        panic!("{built:?}");
    };
    let names: Vec<&str> = last.holders.iter().map(|h| h.name).collect();
    let turned = "edges turned around";
    assert_eq!(
        names,
        [
            "graph indexes",
            "result",
            "rows",
            turned,
            "memory outside the ledger"
        ]
    );
    let bytes = |stage: &Stage| {
        let holder = stage.holders.iter().find(|h| h.name == turned);
        holder.map(planner::PlanHolder::planned)
    };
    assert!(bytes(last) == bytes(run) && bytes(last) > Some(0));
}

/// A kept result reads no raw copy: its plan is on the compressed tier, even beside a
/// usable copy that fits, and the copy is dropped first. (The plan was once on the copy's
/// tier and so said `in_memory` of a cold stored graph.)
#[test]
fn a_kept_result_reads_no_raw_copy() {
    let g = GraphFacts {
        kept: true,
        ..counted_graph(3000, 5998, 2, false, false)
    };
    let ask = Request {
        held: vec![planner::Held {
            rep: Representation::Raw,
            bytes: 48_000,
            usable: true,
        }],
        ..request(18_902_300, Force::default())
    };
    let p = planner::plan(&search(0, None, "out"), &g, &machine(), &ask).unwrap();
    assert_eq!(
        (p.tier(), p.drops(Representation::Raw)),
        (Tier::Compressed, true)
    );
}

/// A materialized view holds an offset of eight bytes for each node and one more, and
/// four bytes for each entry. Work that reads its lists more than once gets it when it
/// fits the room; other work gets a mask.
#[test]
fn a_view_is_materialized_for_more_than_one_pass_when_it_fits() {
    use everygraph_kernels::edge_map::ViewForm::{Mask, Materialized};
    assert_eq!(planner::materialized_bytes(3, 5), 8 * 4 + 4 * 5);
    let bytes = planner::materialized_bytes(1000, 4000);
    assert_eq!(planner::view_form(2, 1000, 4000, bytes), Materialized);
    assert_eq!(planner::view_form(2, 1000, 4000, bytes - 1), Mask);
    assert_eq!(planner::view_form(1, 1000, 4000, bytes), Mask);
}
