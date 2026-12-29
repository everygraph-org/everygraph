use super::*;

/// The plan's read mode and why, as the plan document gives them
/// (`regime.read_mode_because`).
fn read_mode_of(plan: &Plan) -> (ReadMode, Value) {
    let doc: Value = serde_json::from_str(&plan.to_json()).unwrap();
    check_schema("plan:1", &doc);
    let regime = &doc["regime"];
    assert_eq!(regime["read_mode"], plan.read_mode().name());
    (plan.read_mode(), regime["read_mode_because"].clone())
}

/// A streamed plan whose budget holds the stream that reads through the page cache reads
/// direct only when M, the memory the page cache could use beside
/// the run (what the page cache holds of the data part counted once), is less than its
/// bytes and the page cache does not hold them; it reads buffered otherwise, and where
/// direct reads are not possible, saying why. A plan that does not stream a graph file
/// reads in place. The machine's figures are given beside the plan's peak, which M
/// leaves out with what the process's ledger holds for other calls.
#[test]
fn a_stream_reads_direct_only_when_the_page_cache_can_neither_keep_nor_hold_the_edges() {
    let s = small();
    let op = pagerank("full");
    let data = s.out.index.data_bytes();
    let budget = 1 << 30;
    let streamed = Force {
        regime: Some(Regime::Streamed),
        ..Force::default()
    };
    // The plan's peak, which the machine's memory does not change.
    let peak = |graph: &GraphFacts, force| {
        planner::plan(&op, graph, &machine(), &request(budget, force))
            .unwrap()
            .peak_bytes()
    };
    let read_beside = |free: Option<u64>, stored: Option<planner::Stored>, force, elsewhere| {
        let graph = GraphFacts {
            in_memory: stored.is_none(),
            stored,
            ..s.graph()
        };
        let peak = peak(&graph, force);
        let machine = Machine {
            memory: free.map(|f| SystemMemory::new(1 << 40, peak + elsewhere + f, None, None)),
            ..machine()
        };
        let request = Request {
            elsewhere,
            ..request(budget, force)
        };
        read_mode_of(&planner::plan(&op, &graph, &machine, &request).unwrap())
    };
    let read = |free, stored, force| read_beside(free, stored, force, 0);
    let disk = |cached| {
        Some(planner::Stored {
            cached,
            direct: Ok(()),
        })
    };
    // `small` has fewer than 1,000 bytes of edges, which the plan writes in bytes.
    assert!(data < 1000);
    assert_eq!(
        read(Some(data - 1), disk(Some(0)), streamed),
        (
            ReadMode::Direct,
            json!({"code": "too_small", "bytes": data - 1})
        )
    );
    assert_eq!(read(Some(0), disk(None), streamed).0, ReadMode::Direct);
    assert_eq!(
        read(Some(data), disk(Some(0)), streamed),
        (ReadMode::Buffered, json!({"code": "fits", "bytes": data}))
    );
    // Each cached byte counts once. `MemAvailable` counts the page cache, these bytes
    // included: a 10 GB data part with 6 GB cached and 1 GB more available reads direct.
    let (six, one) = (data * 6 / 10, data / 10);
    assert_eq!(
        read(Some(six + one), disk(Some(six)), streamed),
        (
            ReadMode::Direct,
            json!({"code": "too_small", "bytes": six + one})
        )
    );
    assert_eq!(
        read(Some(data), disk(Some(six)), streamed),
        (ReadMode::Buffered, json!({"code": "cached", "bytes": six}))
    );
    // Room for the cached bytes and the whole data part beside them: it fits.
    assert_eq!(
        read(Some(data + six), disk(Some(six)), streamed),
        (
            ReadMode::Buffered,
            json!({"code": "fits", "bytes": data + six})
        )
    );
    // A few cached pages do not decide.
    assert_eq!(
        read(Some(data - 1), disk(Some(1)), streamed).0,
        ReadMode::Direct
    );
    // What the process's ledger holds for other calls is not the page cache's.
    assert_eq!(
        read_beside(Some(data), disk(Some(0)), streamed, 1 << 20).0,
        ReadMode::Buffered
    );
    // A data part that can be read direct, nothing of it cached: what the test's own
    // file offers a stream depends on the platform
    // (`a_stream_opens_the_read_mode_of_its_plan`).
    let cold = GraphFacts {
        stored: disk(Some(0)),
        ..s.graph()
    };
    let holds = peak(&cold, streamed) + data;
    let on = |available, elsewhere, resident| {
        let request = Request {
            elsewhere,
            ..request(budget, streamed)
        };
        let machine = Machine {
            memory: Some(SystemMemory::new(1 << 40, available, None, None).with_resident(resident)),
            ..machine()
        };
        planner::plan(&op, &cold, &machine, &request)
            .unwrap()
            .read_mode()
    };
    let beside = |elsewhere, resident| on(holds, elsewhere, resident);
    assert_eq!(beside(0, 0), ReadMode::Buffered);
    assert_eq!(beside(1, 0), ReadMode::Direct);
    // What the ledger holds in physical pages is out of the memory available already, and
    // counts once: the process, its open graph and its other calls. What the process holds
    // beyond its ledger makes no room.
    let own = PROCESS_RESERVE + cold.held;
    let others = 1 << 30;
    assert_eq!(beside(others, others), ReadMode::Buffered);
    assert_eq!(beside(others, others - 1), ReadMode::Direct);
    assert_eq!(beside(others + own, others + own), ReadMode::Buffered);
    assert_eq!(beside(others + own + 1, others + own), ReadMode::Direct);
    assert_eq!(on(holds - own, others, 1 << 40), ReadMode::Buffered);
    assert_eq!(on(holds - own - 1, others, 1 << 40), ReadMode::Direct);
    // A one-pass operation follows the same rule as one of many passes.
    let one_pass = |free: u64| {
        let force = streamed;
        let p = planner::plan(&degrees(), &cold, &machine(), &request(budget, force))
            .unwrap()
            .peak_bytes();
        let machine = Machine {
            memory: Some(SystemMemory::new(1 << 40, p + free, None, None)),
            ..machine()
        };
        planner::plan(&degrees(), &cold, &machine, &request(budget, force))
            .unwrap()
            .read_mode()
    };
    assert_eq!(one_pass(data - 1), ReadMode::Direct);
    assert_eq!(one_pass(data), ReadMode::Buffered);
    // What a control group's limit leaves counts the page cache charged to it as free
    // (the probe leaves the file pages out of `memory.current`), these bytes included:
    // they count once, as in `MemAvailable`. A limit that leaves 6 GB cached and 1 GB more
    // beside the run of a 10 GB data part reads direct.
    let limited = |left: u64, cached| {
        let graph = GraphFacts {
            stored: disk(Some(cached)),
            ..s.graph()
        };
        let peak = peak(&graph, streamed);
        let memory = SystemMemory::new(1 << 40, peak + (1 << 30), Some(1 << 35), Some(peak + left));
        let machine = Machine {
            memory: Some(memory),
            ..machine()
        };
        read_mode_of(&planner::plan(&op, &graph, &machine, &request(budget, streamed)).unwrap())
    };
    assert_eq!(
        limited(six + one, six),
        (
            ReadMode::Direct,
            json!({"code": "too_small", "bytes": six + one})
        )
    );
    assert_eq!(
        limited(data, six),
        (ReadMode::Buffered, json!({"code": "cached", "bytes": six}))
    );
    assert_eq!(
        limited(data, 0),
        (ReadMode::Buffered, json!({"code": "fits", "bytes": data}))
    );
    assert_eq!(
        read(Some(data), disk(Some(data)), streamed),
        (ReadMode::Buffered, json!({"code": "cached", "bytes": data}))
    );
    assert_eq!(
        read(None, disk(Some(data - 1)), streamed),
        (ReadMode::Buffered, json!({"code": "unknown"}))
    );
    assert_eq!(
        read(None, disk(Some(data)), streamed),
        (ReadMode::Buffered, json!({"code": "cached", "bytes": data}))
    );
    for (no, why) in [
        (NoDirect::Platform, "platform"),
        (NoDirect::MemoryBacked, "memory_backed"),
        (NoDirect::Refused, "refused"),
        (NoDirect::Unopened, "unopened"),
    ] {
        let refused = Some(planner::Stored {
            cached: Some(0),
            direct: Err(no),
        });
        assert_eq!(
            read(Some(0), refused, streamed),
            (ReadMode::Buffered, json!({"code": why}))
        );
        let forced = Force {
            read_mode: Some(ReadMode::Direct),
            ..streamed
        };
        assert_eq!(
            read(None, refused, forced),
            (ReadMode::Buffered, json!({"code": why}))
        );
    }
    let forced = Force {
        read_mode: Some(ReadMode::Buffered),
        ..streamed
    };
    assert_eq!(
        read(Some(0), disk(Some(0)), forced),
        (ReadMode::Buffered, json!({"code": "forced"}))
    );
    let in_memory = Force {
        regime: Some(Regime::InMemory),
        read_mode: Some(ReadMode::Direct),
        ..Force::default()
    };
    assert_eq!(
        read(Some(0), disk(Some(0)), in_memory),
        (ReadMode::Mapped, json!({"code": "map"}))
    );
    assert_eq!(
        read(Some(0), None, streamed),
        (ReadMode::Mapped, json!({"code": "memory"}))
    );
}

/// The smallest budget of a stream does not follow the memory free (ADR 0035, decision
/// 7). A stream reads direct when its budget does not hold the stream that reads through
/// the page cache, whose reserve counts the index of the data part (P-21), and says what
/// the budget lacks of that stream. So a machine whose page cache can keep the edges, one
/// whose page cache cannot and one that reports no figure name the same smallest budget
/// and run at it. A budget that holds the stream through the page cache reads so again.
/// Where direct reads are not possible, the stream reads buffered and its smallest budget
/// is larger by the index.
#[test]
fn the_smallest_budget_of_a_stream_is_the_same_whatever_memory_is_free() {
    let op = pagerank("full");
    let on_disk = |cached, direct| GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(cached),
            direct,
        }),
        ..counted_graph(1 << 20, 1 << 30, 1000, false, false)
    };
    let g = on_disk(0, Ok(()));
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let at = |memory: Option<SystemMemory>, g: &GraphFacts, budget, force| {
        let m = Machine {
            memory,
            ..machine()
        };
        planner::plan(&op, g, &m, &request(budget, force)).unwrap()
    };
    let smallest = |memory, g: &GraphFacts, force| {
        let refused = at(memory, g, 1, force);
        let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
        shortfall.smallest_budget_bytes.unwrap()
    };
    let stream = |mode| Force {
        regime: Some(Regime::Streamed),
        read_mode: Some(mode),
        ..one
    };
    let direct = smallest(None, &g, stream(ReadMode::Direct));
    let buffered = smallest(None, &g, stream(ReadMode::Buffered));
    let rest = FileBytes::mapped(g.bytes - g.data_bytes);
    let through_cache = FileBytes {
        cached: g.bytes,
        ..rest
    };
    let index = reserve(1, through_cache, 0) - reserve(1, rest, 0);
    assert_eq!(buffered - direct, index);

    let roomy = Some(SystemMemory::new(1 << 44, 1 << 43, None, None));
    let tight = Some(SystemMemory::new(1 << 44, g.data_bytes / 2, None, None));
    for (memory, why) in [(roomy, "budget"), (tight, "too_small"), (None, "budget")] {
        assert_eq!(smallest(memory, &g, one), direct, "{why}");
        let plan = at(memory, &g, direct, one);
        assert!(plan.fits() && plan.regime() == Regime::Streamed, "{plan:?}");
        assert_eq!((plan.peak_bytes(), plan.files()), (direct, rest), "{why}");
        let (mode, because) = read_mode_of(&plan);
        assert_eq!((mode, &because["code"]), (ReadMode::Direct, &json!(why)));
        if why == "too_small" {
            // M is asked beside the stream that reads through the page cache.
            let through_cache = at(memory, &g, direct, stream(ReadMode::Buffered));
            let m = g.data_bytes / 2 - through_cache.peak_bytes();
            assert_eq!(because["bytes"], json!(m));
        }
        let below = at(memory, &g, direct - 1, one);
        assert!(!below.fits(), "{below:?}");
        assert_eq!(below.read_mode(), ReadMode::Direct, "{why}");
    }
    // What the budget lacks is the way to the stream that reads through the page cache.
    let lacks = |budget, bytes| {
        assert_eq!(
            read_mode_of(&at(roomy, &g, budget, one)),
            (ReadMode::Direct, json!({"code": "budget", "bytes": bytes}))
        );
    };
    lacks(direct, index);
    lacks(buffered - 1, 1);
    let plan = at(roomy, &g, buffered, one);
    assert_eq!(read_mode_of(&plan).1["code"], "fits");
    assert_eq!(
        (plan.read_mode(), plan.peak_bytes(), plan.files()),
        (ReadMode::Buffered, buffered, through_cache)
    );
    assert_eq!(at(tight, &g, buffered, one).read_mode(), ReadMode::Direct);
    // Edges that the page cache holds are read around it too, below that budget.
    let warm = on_disk(g.data_bytes, Ok(()));
    assert_eq!(
        read_mode_of(&at(tight, &warm, direct, one)),
        (ReadMode::Direct, json!({"code": "budget", "bytes": index}))
    );
    assert_eq!(
        read_mode_of(&at(tight, &warm, buffered, one)).1["code"],
        "cached"
    );
    // A forced read mode is not changed: its plan is refused.
    let forced = at(roomy, &g, buffered - 1, stream(ReadMode::Buffered));
    assert!(!forced.fits(), "{forced:?}");
    assert_eq!(
        read_mode_of(&forced),
        (ReadMode::Buffered, json!({"code": "forced"}))
    );
    let apart = on_disk(0, Err(NoDirect::Platform));
    for memory in [roomy, tight, None] {
        assert_eq!(smallest(memory, &apart, one), buffered);
        let plan = at(memory, &apart, buffered, one);
        assert!(plan.fits() && plan.regime() == Regime::Streamed, "{plan:?}");
        assert_eq!(
            (plan.read_mode(), plan.files()),
            (ReadMode::Buffered, through_cache)
        );
        let below = at(memory, &apart, buffered - 1, one);
        assert!(!below.fits(), "{below:?}");
        assert_eq!(
            read_mode_of(&below),
            (ReadMode::Buffered, json!({"code": "platform"}))
        );
    }
}

/// Above the smallest budget of one thread through the page cache, a stream does not read
/// direct for its budget: threads fall first, as they do for a plan in memory, so a plan
/// with the page cache beside it keeps the threads and the read mode it would have with a
/// stream that reads through the page cache (ADR 0035, decision 7). On com-orkut's counts,
/// with 8.6 GB free and the edges cached: a budget between the direct and the buffered
/// stream's smallest on 4 threads, and every budget from 128 to 150 MB.
#[test]
fn threads_fall_before_a_stream_reads_direct_for_its_budget() {
    let op = pagerank("full");
    let (n, data) = (3_072_441, 480_892_478);
    let g = GraphFacts {
        bytes: data + 13 * n,
        edges: 117_185_083,
        data_bytes: data,
        held: 6 * n,
        opened: 23 * n,
        stored: Some(planner::Stored {
            cached: Some(data),
            direct: Ok(()),
        }),
        ..counted_graph(3_072_441, 234_370_166, 33_313, false, false)
    };
    let m = Machine {
        memory: Some(SystemMemory::new(1 << 36, 8_600_000_000, None, None)),
        ..machine()
    };
    let plan = |budget, cap, force| {
        let request = Request {
            threads: Some((threads(cap), Origin::Argument)),
            ..request(budget, force)
        };
        planner::plan(&op, &g, &m, &request).unwrap()
    };
    let buffered = |force: Force| Force {
        read_mode: Some(ReadMode::Buffered),
        ..force
    };
    // The plan a stream through the page cache gives: the same, but for why it reads so.
    let through_cache = |budget, cap| {
        let (p, q) = (
            plan(budget, cap, Force::default()),
            plan(budget, cap, buffered(Force::default())),
        );
        assert_ne!(read_mode_of(&p).1["code"], "budget", "{budget}: {p:?}");
        let what = |p: &Plan| {
            (
                p.fits(),
                p.threads(),
                p.regime(),
                p.read_mode(),
                p.peak_bytes(),
            )
        };
        assert_eq!(what(&p), what(&q), "{budget}");
        p
    };
    let smallest = |cap, mode| {
        let force = Force {
            regime: Some(Regime::Streamed),
            threads: Some(threads(cap)),
            read_mode: Some(mode),
            ..Force::default()
        };
        let refused = plan(1, cap, force);
        let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
        shortfall.smallest_budget_bytes.unwrap()
    };
    let (direct, four) = (
        smallest(4, ReadMode::Direct),
        smallest(4, ReadMode::Buffered),
    );
    let one = smallest(1, ReadMode::Buffered);
    assert!(one <= direct && direct < four, "{one} {direct} {four}");
    let p = through_cache(direct, 4);
    assert!(p.fits() && p.threads() < threads(4), "{p:?}");
    // Below the smallest budget of one thread through the page cache, a plan that fits
    // is on one thread and reads direct.
    let (mut above, mut direct_below) = (0, 0);
    for budget in (128..=150).map(|mb| mb * 1_000_000) {
        if budget >= one {
            above += 1;
            through_cache(budget, 16);
        } else {
            let p = plan(budget, 16, Force::default());
            if p.fits() {
                direct_below += 1;
                let (mode, because) = read_mode_of(&p);
                assert_eq!(p.threads(), threads(1), "{budget}");
                assert_eq!(
                    (mode, &because["code"]),
                    (ReadMode::Direct, &json!("budget"))
                );
            }
        }
    }
    assert!(above > 10 && direct_below > 0, "{one}");
}

/// Below the smallest budget of one thread through the page cache, a stream that reads
/// direct for its budget runs on one thread, also where it fits on more: on a data part
/// of 20 GB the index of the edges, 46 MB, is more than a thread costs. From that
/// smallest on the plan is the stream through the page cache, on one thread first
/// (threads fall before a stream reads direct), so a direct stream on more threads would
/// lose them to a larger budget. Threads never fall as the budget grows (ADR 0035,
/// decision 7). A refusal offers the lighter value of a parameter whose stream fits only
/// direct.
#[test]
fn a_stream_that_reads_direct_for_its_budget_runs_on_one_thread() {
    let g = GraphFacts {
        stored: Some(planner::Stored {
            cached: Some(0),
            direct: Ok(()),
        }),
        ..counted_graph(1 << 24, 10_000_000_000, 1000, false, false)
    };
    let m = Machine {
        memory: Some(SystemMemory::new(1 << 44, 1 << 43, None, None)),
        ..machine()
    };
    let plan =
        |op: &Call, budget| planner::plan(op, &g, &m, &request(budget, Force::default())).unwrap();
    let smallest = |op: &Call, t, mode| {
        let force = Force {
            regime: Some(Regime::Streamed),
            threads: Some(threads(t)),
            read_mode: Some(mode),
            ..Force::default()
        };
        let refused = planner::plan(op, &g, &m, &request(1, force)).unwrap();
        let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
        shortfall.smallest_budget_bytes.unwrap()
    };
    let op = pagerank("full");
    let through_cache: Vec<u64> = (1..=16)
        .map(|t| smallest(&op, t, ReadMode::Buffered))
        .collect();
    let direct: Vec<u64> = (1..=16)
        .map(|t| smallest(&op, t, ReadMode::Direct))
        .collect();
    let one = through_cache[0];
    let fit = direct.iter().filter(|&&d| d < one).count();
    assert!(fit > 1, "the index is no more than a thread costs");
    assert!(!plan(&op, direct[0] - 1).fits());
    for &budget in direct[..fit].iter().chain([&(one - 1)]) {
        let p = plan(&op, budget);
        assert!(p.fits() && p.threads() == threads(1), "{budget}: {p:?}");
        assert_eq!(
            read_mode_of(&p),
            (
                ReadMode::Direct,
                json!({"code": "budget", "bytes": one - budget})
            )
        );
    }
    for (t, &budget) in (1..).zip(&through_cache) {
        let p = plan(&op, budget);
        assert_eq!(
            (p.fits(), p.threads(), p.read_mode()),
            (true, threads(t), ReadMode::Buffered),
            "{budget}"
        );
    }

    // In a session whose stream through the page cache left the index of the whole file
    // charged, a direct stream counts it too and needs no less: on one thread, the plan
    // that no budget fits stays the stream through the page cache, and names its
    // smallest budget.
    let after = |budget, left| {
        let one_thread = Force {
            threads: Some(threads(1)),
            ..Force::default()
        };
        let request = Request {
            left,
            ..request(budget, one_thread)
        };
        planner::plan(&op, &g, &m, &request).unwrap()
    };
    let left = FileBytes {
        mapped: g.bytes - g.data_bytes,
        cached: g.bytes,
    };
    for (left, mode) in [
        (FileBytes::NONE, ReadMode::Direct),
        (left, ReadMode::Buffered),
    ] {
        let refused = after(direct[0] - 1, left);
        assert!(!refused.fits());
        assert_eq!(
            (refused.regime(), read_mode_of(&refused).0),
            (Regime::Streamed, mode)
        );
    }
    let refused = after(one - 1, left);
    let shortfall = refused.refusal().unwrap().shortfall.as_ref().unwrap();
    assert_eq!(shortfall.smallest_budget_bytes, Some(one));
    assert!(after(one, left).fits());

    let low = pagerank("low");
    let direct = smallest(&low, 1, ReadMode::Direct);
    assert!(direct < smallest(&op, 1, ReadMode::Direct));
    let lighter = |budget| {
        let refused = plan(&op, budget);
        let ways = &refused.refusal().unwrap().ways_forward;
        let way = ways.iter().find(|w| {
            w.change
                == Change::Lighter(
                    "precision",
                    everygraph_kernels::operation::Literal::Choice("low"),
                )
        });
        way.map(|w| w.needs_bytes)
    };
    assert_eq!(lighter(direct), Some(Some(direct)));
    assert_eq!(lighter(direct - 1), None);
}

/// A streamed run opens the read mode its plan gives, through the graph's file range:
/// direct on a Linux disk, and buffered from a file held in memory (tmpfs takes
/// `O_DIRECT`, but every byte there is cached), which the plan says. The bits and the
/// bytes read are the same in every read mode.
#[test]
fn a_stream_opens_the_read_mode_of_its_plan() {
    let s = Stored::of(&Projection::new(&entries(Corpus::Ci)[3].graph));
    let op = pagerank("full");
    let reference = bits(&s.in_memory(&op).unwrap());
    let shm = std::path::Path::new("/dev/shm").join(format!("planner-{}", std::process::id()));
    let held = cfg!(target_os = "linux").then(|| {
        std::fs::write(&shm, s.out.data.as_slice().unwrap()).unwrap();
        let file = std::fs::File::open(&shm).unwrap();
        FileRange::new(&file, 0..s.out.index.data_bytes()).unwrap()
    });
    let mut runs = vec![(
        &s.out.part,
        if cfg!(target_os = "linux") {
            ReadMode::Direct
        } else {
            ReadMode::Buffered
        },
    )];
    if let Some(part) = &held {
        runs.push((part, ReadMode::Buffered));
    }
    let mut read = Vec::new();
    for (part, expected) in runs {
        let force = Force {
            regime: Some(Regime::Streamed),
            read_mode: Some(ReadMode::Direct),
            threads: Some(threads(1)),
            ..Force::default()
        };
        let graph = GraphFacts {
            stored: Some(planner::Stored::of(part)),
            ..s.graph()
        };
        let plan = planner::plan(&op, &graph, &machine(), &request(PLENTY, force)).unwrap();
        let (mode, why) = read_mode_of(&plan);
        assert_eq!(mode, expected);
        if mode == ReadMode::Buffered {
            assert_ne!(why["code"], "forced");
        }
        let lists = FileAdjacency {
            stream: Some(part),
            ..s.lists(false)
        };
        let memory = Memory::unlimited();
        let table = execute(&plan, &lists, &memory, &mut Session::new(), &|_| {}, None).unwrap();
        assert_eq!(bits(&table), reference);
        assert_eq!(table.run.read_mode, Some(expected));
        read.push(table.run.bytes_read.unwrap());
    }
    if held.is_some() {
        std::fs::remove_file(&shm).unwrap();
        assert_eq!(read[0], read[1], "bytes read direct and buffered");
    }
    assert!(read[0] >= s.out.index.data_bytes());
}

/// A run records the regime and the threads of its plan, and the passes it made over
/// the lists, within the passes its plan counts, both lists' when it reads the
/// in-lists. A stream of a graph in memory reads it in place, as its plan says, though
/// its file could be streamed: no bytes are read.
#[test]
fn a_run_records_the_regime_threads_and_passes_of_its_plan() {
    let ranking = pagerank("full");
    let passes = |plan: &Plan| {
        let doc = json(&plan.to_json());
        let steps = doc["steps"].as_array().unwrap().clone();
        let how = steps.iter().find(|s| s["how"]["code"] == "passes").unwrap();
        (
            how["how"]["low"].as_u64().unwrap(),
            how["how"]["high"].as_u64().unwrap(),
        )
    };
    let run = |s: &Stored, graph: &GraphFacts, force: Force| {
        let plan = planner::plan(&ranking, graph, &machine(), &request(PLENTY, force)).unwrap();
        let memory = Memory::unlimited();
        let table = execute(
            &plan,
            &s.lists(false),
            &memory,
            &mut Session::new(),
            &|_| {},
            None,
        )
        .unwrap();
        assert_eq!(bits(&table), bits(&s.in_memory(&ranking).unwrap()));
        (plan, table.run)
    };
    let s = directed(300, 900, 7);
    for t in [1, 3] {
        let force = Force {
            regime: Some(Regime::InMemory),
            threads: Some(threads(t)),
            ..Force::default()
        };
        let (plan, facts) = run(&s, &s.graph(), force);
        assert_eq!(
            plan.supply(Representation::InLists),
            Some(planner::Supply::File)
        );
        assert_eq!(facts.regime, Some(Regime::InMemory));
        assert_eq!(facts.threads, Some(t as u32));
        let (low, high) = passes(&plan);
        let made = facts.passes.unwrap();
        assert!(low <= made && made <= high, "{low} <= {made} <= {high}");
    }
    let s = path(3_000);
    let in_memory = GraphFacts {
        in_memory: true,
        stored: None,
        ..s.graph()
    };
    let force = Force {
        regime: Some(Regime::Streamed),
        ..Force::default()
    };
    let (plan, facts) = run(&s, &in_memory, force);
    assert_eq!(plan.read_mode(), ReadMode::Mapped);
    assert_eq!(facts.regime, Some(Regime::Streamed));
    assert_eq!(
        (facts.read_mode, facts.bytes_read),
        (Some(ReadMode::Mapped), None)
    );
}

/// A graph file opened as Python and the bench open it, its data part evicted first:
/// reading the index through the map leaves a few pages of the data part in the page
/// cache (the kernel's read-around), and they do not decide. With less memory free beside
/// the run than the data part, the plan reads direct; with enough, buffered; once the
/// whole data part is cached, buffered whatever is free.
#[cfg(target_os = "linux")]
#[test]
fn a_graph_opened_cold_streams_direct_when_the_page_cache_cannot_keep_it() {
    use everygraph_core::ReadModes as _;

    let s = directed(50_000, 1_000_000, 7);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cold-open");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("g-{}.eg", std::process::id()));
    std::fs::write(&path, s.file.source().as_slice().unwrap()).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    // Written pages are dropped only once they are on the disk.
    file.sync_all().unwrap();
    rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed).unwrap();
    // The product's open: a probe of the header, a map of the committed part, the index
    // read through the map.
    let probe = everygraph_io::FileSource::from_file(file.try_clone().unwrap()).unwrap();
    let probe = Container::open(probe).unwrap();
    let map = MmapSource::from_file_range(&file, probe.stable_range()).unwrap();
    let container = probe.with_source(map).unwrap();
    let index = container.section("adjacency.out.index").unwrap();
    let index = AdjacencyIndex::parse(index.as_slice().unwrap()).unwrap();
    let data = container.section("adjacency.out.data").unwrap();
    let start = data.offset();
    let part = FileRange::new(&file, start..start + data.len()).unwrap();
    let bytes = index.data_bytes();
    let cold = planner::Stored::of(&part);
    // The read-around of the index brings in a few pages of the data part, never all
    // of it; how many depends on the kernel and the drive. With none, the case this test
    // is for (a rule that reads buffered once any byte is cached) does not arise.
    let cached = cold.cached.unwrap();
    assert!(cached < bytes / 4, "{cold:?} of {bytes} B");
    if cached == 0 {
        eprintln!("skipped: opening the graph read nothing of its data part ahead here");
        std::fs::remove_file(&path).unwrap();
        return;
    }
    let op = pagerank("full");
    let budget = 1 << 30;
    let plan = |stored, free| {
        let graph = GraphFacts {
            stored: Some(stored),
            ..GraphFacts::of(
                &index,
                &DegreeProfile::of(&index),
                Some(path.display().to_string()),
                0,
                index.entries(),
            )
        };
        let force = Force {
            regime: Some(Regime::Streamed),
            ..Force::default()
        };
        let peak = planner::plan(&op, &graph, &machine(), &request(budget, force))
            .unwrap()
            .peak_bytes();
        let machine = Machine {
            memory: Some(SystemMemory::new(1 << 40, peak + free, None, None)),
            ..machine()
        };
        read_mode_of(&planner::plan(&op, &graph, &machine, &request(budget, force)).unwrap()).0
    };
    assert_eq!(plan(cold, bytes / 2), ReadMode::Direct);
    assert_eq!(plan(cold, bytes), ReadMode::Buffered);
    let (stream, mode) = part.stream(ReadMode::Buffered);
    assert_eq!(mode, ReadMode::Buffered);
    let mut all = vec![0_u8; usize::try_from(bytes).unwrap()];
    stream.read_at(0, &mut all).unwrap();
    let warm = planner::Stored::of(&part);
    assert_eq!(warm.cached, Some(bytes));
    // Available memory counts the cached data part.
    assert_eq!(plan(warm, bytes), ReadMode::Buffered);
    drop((container, file));
    std::fs::remove_file(&path).unwrap();
}

/// A plan names the bytes that are missing and by how much another reading of the memory free may
/// be below its own, so that with these bytes free the next plan has nothing to say; and it is
/// never silent for a byte that is missing. The first two figures are those of k-core and of
/// `PageRank` under a limit on a runner of 4 processors: with the 41,731,815 and the 35,495,191
/// bytes that were missing, rounded up to a MiB, a second plan found 288,487 and 72,983 more
/// missing, and the edges were read once. The last has nothing free, on a machine of 256
/// processors with pages of 64 KiB, whose readings are as far apart as an estimate goes. The
/// threads that the process may use change nothing.
#[test]
fn with_the_memory_that_a_plan_names_free_the_next_one_finds_none_missing() {
    const FILE: u64 = 55_173_120;
    let edges = 46_398_684;
    let graph = GraphFacts {
        bytes: FILE,
        data_bytes: edges,
        ..counted_graph(1 << 16, 1 << 25, 2_000, false, false)
    };
    let force = Force {
        regime: Some(Regime::Mapped),
        ..Force::default()
    };
    let plan = |memory, hardware_threads| {
        let machine = Machine {
            hardware_threads: threads(hardware_threads),
            memory,
            ..machine()
        };
        planner::plan(&kcore(), &graph, &machine, &request(1 << 30, force)).unwrap()
    };
    let holds = plan(None, 1).peak_bytes();
    // What a plan names where a limit leaves `free`, read up to `apart` apart from another.
    let named = |free: u64, apart: u64| {
        let memory = SystemMemory::new(1 << 36, 1 << 35, Some(1 << 34), Some(free));
        let memory = memory.with_limit_apart(apart);
        let [one, all] = [1, 32].map(|threads| plan(Some(memory), threads).read_again());
        assert_eq!(one, all);
        let again = one?;
        assert_eq!((again.holds, again.edges), (holds, edges));
        assert_eq!(again.free, free.saturating_sub(holds));
        Some(again.missing)
    };
    const MIB: u64 = 1 << 20;
    let of_4 = 4 * (64 + 63 + 64 + 31) * 4096;
    for (missing, second, apart) in [
        (41_731_815_u64, 288_487, of_4),
        (35_495_191, 72_983, of_4),
        (holds + edges, 0, 16 * MIB),
    ] {
        let free = holds + edges - missing;
        let below = missing.next_multiple_of(MIB) - missing + second;
        assert!(below < apart, "{below}");
        let named_free = free + named(free, apart).expect("some is missing");
        assert!(named_free > holds + edges);
        assert_eq!(named(named_free - below, apart), None, "{missing}");
        // The file is in the page cache by then, and its index in what is used: a node of 592
        // bytes for each 64 pages, and the nodes above.
        assert_eq!(
            named(named_free - apart - FILE / 435, apart),
            None,
            "{missing}"
        );
    }
    // A byte that is missing is said; and it is all, where the system reads what is free alone.
    let least = holds + edges - 1;
    assert!(named(least, of_4) > Some(of_4));
    assert_eq!(named(least, 0), Some(1));
    let machine_alone = SystemMemory::new(1 << 36, least, Some(1 << 34), Some(1 << 33));
    let again = plan(Some(machine_alone.with_limit_apart(of_4)), 1).read_again();
    assert_eq!(again.map(|again| again.missing), Some(1));
}
