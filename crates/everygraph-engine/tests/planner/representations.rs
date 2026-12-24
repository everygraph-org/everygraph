use super::*;

/// The in-lists a directed file lacks are planned from its statistics: their size is
/// that of the in-adjacency the file would hold, below the bound that nodes and entries
/// give, so the plan that builds them needs less; and at the smallest budget it names,
/// the run fits within its peak.
#[test]
fn the_in_lists_a_file_lacks_are_planned_from_its_statistics() {
    for (n, m, seed) in [(40, 120, 1), (300, 900, 2), (3000, 40_000, 4)] {
        let mut s = directed(n, m, seed);
        let inn = s.inn.take().unwrap();
        assert_eq!(s.in_size, Some(size(&inn)));
        let counted = s.graph();
        let unknown = GraphFacts {
            in_size: None,
            ..s.graph()
        };
        let (got, bound) = (
            everygraph_engine::represent::in_lists_bound(&counted),
            everygraph_engine::represent::in_lists_bound(&unknown),
        );
        assert_eq!(got, size(&inn));
        assert!(got.data_bytes < bound.data_bytes && got.max_degree <= bound.max_degree);
        for op in [pagerank("full"), kcore()] {
            let smallest = |g: &GraphFacts| {
                planner::plan(&op, g, &machine(), &request(1, Force::default()))
                    .unwrap()
                    .refusal()
                    .unwrap()
                    .shortfall
                    .as_ref()
                    .unwrap()
                    .smallest_budget_bytes
                    .unwrap()
            };
            let budget = smallest(&counted);
            assert!(budget < smallest(&unknown), "{n} {}", op.name());
            let (plan, out, peak) = planned(&s, &op, budget, Force::default(), &mut Session::new());
            assert!(plan.fits() && out.is_ok(), "{n} {}: {plan:?}", op.name());
            assert!(peak + s.graph().held <= budget, "{n} {}", op.name());
        }
    }
}

/// Plans `op` on `g`, the graph of `s` as its file's statistics give it, at the smallest
/// budget the plan names, and runs it in the plan's ledger (the budget less the reserve
/// and the open graph). Returns the plan, the run, and its ledger's stages.
fn at_smallest(
    s: &Stored,
    g: &GraphFacts,
    op: &Call,
) -> (Plan, Result<Table, RunError>, Arc<Apart>) {
    let refused = planner::plan(op, g, &machine(), &request(1, Force::default())).unwrap();
    let smallest = refused
        .refusal()
        .unwrap()
        .shortfall
        .as_ref()
        .unwrap()
        .smallest_budget_bytes
        .unwrap();
    let plan = planner::plan(op, g, &machine(), &request(smallest, Force::default())).unwrap();
    assert!(plan.fits(), "{plan:?}");
    let accountant = Arc::new(Apart::new(Budget::new(plan.ledger() - g.held), &[]));
    let memory = Memory::from(Arc::clone(&accountant));
    let lists = s.lists(plan.regime() == Regime::Mapped);
    let begin = |p: &planner::Phase| accountant.begin(p.name);
    let out = execute(&plan, &lists, &memory, &mut Session::new(), &begin, None);
    (plan, out, accountant)
}

/// The build of the in-lists reserves what its plan counts from the statistics, stage by
/// stage, on a graph where their bound is far above their size (1.5 MB more on 100,000
/// nodes, above the slack of a block of out-lists): the run at the smallest budget fits
/// its ledger, also on 2,000,000 nodes.
fn in_lists_build_stays_within_its_plan(n: u32, smallest: Option<u64>) {
    let s = band(n);
    let g = s.graph();
    let bound = everygraph_engine::represent::in_lists_bound(&GraphFacts {
        in_size: None,
        ..g.clone()
    });
    assert!(g.in_size.unwrap().data_bytes + (1 << 20) < bound.data_bytes);
    in_lists_built_within_their_plan(&s, &format!("band {n}"), smallest);
}

/// At the smallest budget of each call that builds the in-lists of `s`, the run fits its
/// ledger, stage by stage; `smallest` is that of a ranking, when given.
fn in_lists_built_within_their_plan(s: &Stored, what: &str, smallest: Option<u64>) {
    let g = s.graph();
    for op in [pagerank("full"), kcore()] {
        let (plan, out, accountant) = at_smallest(s, &g, &op);
        assert!(plan.supply(Representation::InLists).is_some(), "{plan:?}");
        if let (Some(budget), "pagerank") = (smallest, op.name()) {
            assert_eq!(plan.budget(), budget);
        }
        out.unwrap_or_else(|e| panic!("{what} {}: {e}\n{plan:?}", op.name()));
        let what = format!("{what} {}", op.name());
        let counted = plan.peak_bytes() - plan.reserve() - g.held;
        assert!(accountant.budget.peak() <= counted, "{what}");
        check_stages(&plan, &accountant, g.held, &what);
    }
}

#[test]
fn the_in_lists_build_reserves_what_its_plan_counts() {
    in_lists_build_stays_within_its_plan(100_000, None);
}

/// The out-lists of an index block are decoded at once to be turned around: a block of
/// 64 nodes of 1,024 entries each, 2^16 entries, is held whole beside the in-lists.
#[test]
fn the_in_lists_build_reserves_a_block_of_the_most_entries() {
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..1_100_u32 {
        if v < 64 {
            targets.extend(64..1_088);
        }
        offsets.push(targets.len() as u64);
    }
    let s = Stored {
        inn: None,
        ..Stored::new(offsets, targets, true)
    };
    assert_eq!(s.out.index.entries(), 1 << 16);
    in_lists_built_within_their_plan(&s, "a full block", None);
}

#[test]
#[ignore = "2,000,000 nodes: run in a release build, under a memory limit"]
fn the_in_lists_build_reserves_what_its_plan_counts_on_two_million_nodes() {
    in_lists_build_stays_within_its_plan(2_000_000, Some(115_148_311));
}

/// Statistics that lie low (a longest list at the bottom of its bucket, in-lists at the
/// least size the record's rules allow) give a plan that fits a smaller budget than the
/// graph needs. The run reserves what the lists hold: it fits the ledger, or the ledger
/// refuses it with a typed error. It never holds more than the budget, nor panics.
#[test]
fn statistics_that_lie_low_give_a_typed_refusal_or_a_run_within_the_ledger() {
    // Lists of far nodes, so that the in-lists' words take 3 bytes, not the 1 byte the
    // least size gives them.
    let n = 100_000_u32;
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for v in 0..n {
        let mut list: Vec<u32> = (1..=5_u64)
            .map(|k| ((u64::from(v) * 7919 + k * 104_729) % u64::from(n)) as u32)
            .collect();
        list.sort_unstable();
        list.dedup();
        targets.extend(list);
        offsets.push(targets.len() as u64);
    }
    let mut s = Stored::new(offsets, targets, true);
    s.inn = None;
    let truth = s.graph();
    let entries = truth.entries;
    let lying = GraphFacts {
        // 5 lies in the bucket of 4 to 7.
        max_degree: truth.max_degree.min(4),
        in_size: Some(InLists {
            data_bytes: entries + entries.div_ceil(4),
            max_degree: u32::try_from(entries.div_ceil(u64::from(truth.nodes))).unwrap(),
        }),
        ..truth.clone()
    };
    let mut refused = 0;
    for op in operations(truth.nodes) {
        if op.needs(true).is_err() {
            continue;
        }
        let unbounded = planner::plan(&op, &lying, &machine(), &request(1, Force::default()))
            .unwrap()
            .unbounded()
            .is_some();
        if unbounded {
            continue;
        }
        let (plan, out, accountant) = at_smallest(&s, &lying, &op);
        let ledger = plan.ledger() - lying.held;
        assert!(accountant.budget.peak() <= ledger, "{}", op.name());
        match out {
            Ok(_) => {}
            Err(RunError::Kernel(everygraph_kernels::edge_map::Error::Memory(_))) => refused += 1,
            Err(e) => panic!("{}: {e}", op.name()),
        }
    }
    assert!(refused > 0, "the lie was never caught by the ledger");
}

/// The planner reads a graph file's statistics: the view of a file with its `.stats`
/// sections and of the same file without them has the same counts (the nodes and
/// entries, so the entries per node, and the longest lists), and every operation plans
/// the same on both, at every budget tried. Without its in-adjacency, a directed file's
/// statistics give the size of the in-lists to build; without them, the planner bounds
/// it from above.
#[test]
fn a_file_without_statistics_plans_the_same() {
    // A hub of out-lists, a hub of in-lists elsewhere, and a ring.
    let mut text: String = (1..200).map(|i| format!("0 {i}\n")).collect();
    text.extend((1..300).map(|i| format!("{i} 500\n")));
    text.extend((1..400).map(|i| format!("{i} {}\n", (i * 7) % 401 + 1)));
    for (directed, in_adjacency) in [(false, true), (true, true), (true, false)] {
        let [with, without] = built(&text, directed, in_adjacency);
        let memory = Memory::unlimited();
        let open = |bytes: &[u8]| {
            everygraph_ingest::graph::Graph::open(MemorySource::new(bytes.to_vec()), &memory)
                .unwrap()
        };
        let file = open(&with);
        // The file's length enters the plan; the sections removed shorten it.
        let (a, b) = (
            view(&file, with.len() as u64),
            view(&open(&without), with.len() as u64),
        );
        let stats = file.stats(&memory).unwrap();
        assert!(stats.lists.is_some(), "a .stats section");
        let d = &stats.profile;
        assert_eq!(
            (a.nodes, a.entries, a.max_degree),
            (d.nodes(), d.entries(), d.max_degree())
        );
        assert_eq!(a.max_degree, if directed { 199 } else { 299 });
        assert_eq!(
            (a.nodes, a.entries, a.max_degree),
            (b.nodes, b.entries, b.max_degree)
        );
        assert_eq!((a.inn, a.held), (b.inn, b.held));
        if directed {
            assert_eq!(a.inn.map(|i| i.max_degree), in_adjacency.then_some(299));
        }
        assert_eq!(b.in_size, None);
        let in_size = a.in_size.expect("version 2");
        let in_built = directed && !in_adjacency;
        let mut building = 0;
        for op in operations(a.nodes) {
            let plan = |g: &GraphFacts, budget| {
                planner::plan(&op, g, &machine(), &request(budget, Force::default())).unwrap()
            };
            for budget in [1, 1 << 16, 1 << 20, PLENTY] {
                let (pa, pb) = (plan(&a, budget), plan(&b, budget));
                if in_built && pb.supply(Representation::InLists).is_some() {
                    assert_eq!(in_size.max_degree, 299);
                    assert!(pa.peak_bytes() <= pb.peak_bytes(), "{}", op.name());
                    building += 1;
                } else {
                    assert_eq!(pa.to_json(), pb.to_json(), "{} at {budget}", op.name());
                }
            }
        }
        assert_eq!(building > 0, in_built);
    }
}

/// The planner's view takes its counts from the statistics it is given, never from the
/// index: with the statistics of another graph, the nodes, the entries (so the entries
/// per node) and the longest list are those statistics', the data bytes the index's, and
/// what the open file holds is the index and the statistics' entries per range
/// (`DegreeProfile::heap_bytes_for`). The plan document carries the view's nodes.
#[test]
fn the_view_takes_its_counts_from_the_statistics() {
    let (indexed, counted) = (star(300), path(200));
    let index = &indexed.out.index;
    let profile = DegreeProfile::of(&counted.out.index);
    let stats = (profile.nodes(), profile.entries(), profile.max_degree());
    assert_eq!(stats, (200, 398, 2));
    assert_eq!((index.nodes(), index.entries()), (300, 598));
    let view = GraphFacts::of(index, &profile, None, 0, 0);
    assert_eq!((view.nodes, view.entries, view.max_degree), stats);
    assert_eq!(view.data_bytes, index.data_bytes());
    let held = |nodes| (index.heap_bytes() + DegreeProfile::heap_bytes_for(nodes)) as u64;
    assert!(DegreeProfile::heap_bytes_for(200) > 0);
    assert_eq!(view.held, held(200));
    let both = view.clone().with_in(index, &profile);
    assert_eq!(both.held, 2 * held(200));
    assert_eq!(both.inn.map(|i| i.max_degree), Some(2));
    let plan = planner::plan(
        &wcc(),
        &view,
        &machine(),
        &request(PLENTY, Force::default()),
    );
    assert_eq!(json(&plan.unwrap().to_json())["graph"]["nodes"], 200);
}

/// A session that kept the raw copy of a directed file without in-lists does not read it
/// for a search that needs the in-lists or the projection: those are built on the
/// compressed lists, and the search runs. Nor for a search forced to stream: the copy is
/// in memory.
#[test]
fn a_kept_raw_copy_is_not_chosen_for_a_search_that_builds_in_lists() {
    let full = directed(300, 900, 6);
    let mut s = directed(300, 900, 6);
    s.inn = None;
    let raw = Force {
        tier: Some(Tier::Raw),
        threads: Some(threads(1)),
        ..Force::default()
    };
    let mut session = Session::new();
    let (plan, got, _) = planned(&s, &search(7, None, "out"), PLENTY, raw, &mut session);
    assert!(got.is_ok() && plan.builds(Representation::Raw), "{plan:?}");
    for direction in ["in", "both"] {
        let op = search(7, None, direction);
        let (plan, got, _) = planned(&s, &op, PLENTY, Force::default(), &mut session);
        assert_eq!(plan.tier(), Tier::Compressed, "{plan:?}");
        assert_eq!(
            got.unwrap(),
            bits(&full.in_memory(&op).unwrap()),
            "{direction}"
        );
    }
    let op = search(7, None, "out");
    let streamed = Force {
        regime: Some(Regime::Streamed),
        ..Force::default()
    };
    let (plan, got, _) = planned(&s, &op, PLENTY, streamed, &mut session);
    assert_eq!(
        (plan.tier(), plan.regime()),
        (Tier::Compressed, Regime::Streamed)
    );
    assert_eq!(got.unwrap(), bits(&s.in_memory(&op).unwrap()));
}

/// A directed graph's core numbers merge the projection in a phase of its own, which
/// the plan counts; strong components plan their per-node state and no pairs, which take
/// what the budget leaves, and name their smallest budget.
#[test]
fn a_directed_graph_plans_its_merge_and_its_strong_components() {
    let s = directed(300, 900, 4);
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let (plan, got, _) = planned(&s, &kcore(), PLENTY, one, &mut Session::new());
    let names: Vec<&str> = plan.phases().iter().map(|p| p.name).collect();
    assert_eq!(names, ["merging", "kcore"]);
    // The merge decodes both lists twice: it counts, then it fills.
    let g = s.graph();
    let both = g.data_bytes + g.inn.unwrap().data_bytes;
    assert_eq!(plan.phases()[0].bytes_read.unwrap().value, 2 * both);
    // Degrees read the union of both lists once; without in-lists, only the index.
    let read = |graph: &GraphFacts| {
        let plan = planner::plan(&degrees(), graph, &machine(), &request(PLENTY, one));
        plan.unwrap().phases()[0].bytes_read.unwrap().value
    };
    assert_eq!(read(&g), both);
    assert!(got.is_ok() && step(&plan, "merge both directions into memory").is_some());
    // The kernel on the merged lists is planned as on an undirected graph of the
    // projection's bound: both lists, every entry twice, at most 3 bytes a node more.
    let inn = g.inn.unwrap();
    let union = GraphFacts {
        entries: 2 * g.entries,
        data_bytes: g.data_bytes + inn.data_bytes + 3 * u64::from(g.nodes),
        max_degree: g.max_degree + inn.max_degree,
        directed: false,
        inn: None,
        in_size: None,
        ..g.clone()
    };
    let kernel = |graph: &GraphFacts| {
        let plan = planner::plan(&kcore(), graph, &machine(), &request(PLENTY, one)).unwrap();
        let last = plan.stages().last().unwrap().holders.clone();
        let apart = ["graph indexes", "memory outside the ledger"];
        let mut held: Vec<(&str, Option<u64>)> = last
            .iter()
            .filter(|h| !apart.contains(&h.name))
            .map(|h| (h.name, h.most))
            .collect();
        held.sort_unstable();
        held
    };
    let (merged, plain) = (kernel(&g), kernel(&union));
    assert!(!plain.is_empty());
    for h in &plain {
        assert!(merged.contains(h), "{h:?} of {plain:?} in {merged:?}");
    }
    let strong = strong();
    let plan = planner::plan(&strong, &s.graph(), &machine(), &request(10, one)).unwrap();
    assert!(plan.bounded());
    let stage = plan.stages().last().unwrap();
    let pairs = stage
        .holders
        .iter()
        .find(|h| h.name == "pairs found")
        .unwrap();
    assert!(pairs.elastic && pairs.least == 0, "{pairs:?}");
    assert_eq!(plan.scratch_bytes(), 0);
    let r = plan.refusal().unwrap();
    let smallest = r.shortfall.as_ref().unwrap().smallest_budget_bytes.unwrap();
    let fits = planner::plan(&strong, &s.graph(), &machine(), &request(smallest, one));
    assert!(fits.unwrap().fits());
    // Without its in-adjacency the file answers what the out-lists answer.
    let mut bare = s.graph();
    bare.inn = None;
    assert_eq!(read(&bare), 0);
    let plan = planner::plan(&kcore(), &bare, &machine(), &request(PLENTY, one)).unwrap();
    let names: Vec<&str> = plan.phases().iter().map(|p| p.name).collect();
    assert_eq!(names, ["transposing", "merging", "kcore"]);
    let plan = planner::plan(&degrees(), &bare, &machine(), &request(PLENTY, one)).unwrap();
    assert!(plan.fits());
}

/// A directed graph file without its in-adjacency: a call that needs the in-lists plans
/// their builder, `explain` shows it, the run gives the bits of a file that holds them
/// within the plan's peak, and a second call in the session reads what the first built.
/// The projection is built the same way, from the in-lists built first, and kept too;
/// the kernel's stage counts both.
#[test]
fn representations_a_file_lacks_are_built_shown_and_kept() {
    let mut s = directed(300, 900, 6);
    let full = directed(300, 900, 6);
    s.inn = None;
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let names = |plan: &Plan| plan.phases().iter().map(|p| p.name).collect::<Vec<_>>();
    let mut session = Session::new();
    for (op, built, rep) in [
        (
            pagerank("full"),
            "transpose the edges into memory",
            Representation::InLists,
        ),
        (
            kcore(),
            "merge both directions into memory",
            Representation::Projection,
        ),
    ] {
        let reference = bits(&full.in_memory(&op).unwrap());
        let (plan, got, peak) = planned(&s, &op, PLENTY, one, &mut session);
        assert_eq!(got.unwrap(), reference, "{}", op.name());
        assert!(peak + s.graph().held <= plan.peak_bytes(), "{plan:?}");
        assert_eq!(
            step(&plan, built),
            Some(json!({"code": "built", "for": "calls"})),
            "{plan:?}"
        );
        let first = names(&plan);
        assert!(
            first.len() > 1 && first.last() == Some(&op.name()),
            "{first:?}"
        );
        // Again in the same session: read from what the session kept.
        let (plan, got, _) = planned(&s, &op, PLENTY, one, &mut session);
        assert_eq!(got.unwrap(), reference, "{}", op.name());
        assert_eq!(names(&plan), [op.name()], "{plan:?}");
        assert_eq!(
            step(&plan, built),
            Some(json!({"code": "held", "for": "calls"})),
            "{plan:?}"
        );
        if rep == Representation::Projection {
            // The kept projection is all the call reads: no in-lists are supplied.
            assert_eq!(plan.supply(Representation::InLists), None, "{plan:?}");
        }
        let request = session.request(&s.lists(false), request(PLENTY, one));
        assert!(request.held.iter().any(|h| h.rep == rep && h.usable));
    }
    // A call that builds the in-lists, then the projection from them, holds both in its
    // kernel's stage, at least at what its session keeps of each once it is done.
    let mut fresh = Session::new();
    let (plan, got, _) = planned(&s, &kcore(), PLENTY, one, &mut fresh);
    assert_eq!(got.unwrap(), bits(&full.in_memory(&kcore()).unwrap()));
    let kernel = plan.stages().last().unwrap();
    assert_eq!(fresh.held().count(), 2);
    for (rep, bytes) in fresh.held() {
        let name = everygraph_engine::represent::derived(rep)
            .unwrap()
            .kept()
            .unwrap()
            .holds;
        let counted: u64 = kernel
            .holders
            .iter()
            .filter(|h| h.name == name)
            .map(planner::PlanHolder::planned)
            .sum();
        assert!(counted >= bytes, "{name}: {counted} counted, {bytes} held");
    }
    // A search in both directions reads the projection the session kept.
    let both = search(7, None, "both");
    let (plan, got, _) = planned(&s, &both, PLENTY, one, &mut session);
    assert_eq!(got.unwrap(), bits(&full.in_memory(&both).unwrap()));
    assert_eq!(
        plan.supply(Representation::Projection),
        Some(planner::Supply::Held)
    );
    // What does not fit beside a call is dropped first.
    let alone = planned(&s, &wcc(), PLENTY, one, &mut Session::new())
        .0
        .peak_bytes();
    let (plan, got, _) = planned(&s, &wcc(), alone, one, &mut session);
    assert!(
        got.is_ok()
            && plan.drops(Representation::Projection)
            && plan.drops(Representation::InLists),
        "{plan:?}"
    );
}

/// The projection built from in-lists the session keeps counts them, in its own stage, at
/// the bytes the session holds, as the run that reads them does: statistics that lie (a
/// quarter of the entries) do not change them.
#[test]
fn the_projection_built_from_kept_in_lists_counts_them_as_held() {
    let mut s = directed(300, 900, 6);
    s.inn = None;
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let mut session = Session::new();
    let (_, got, _) = planned(&s, &pagerank("full"), PLENTY, one, &mut session);
    got.unwrap();
    let ask = session.request(&s.lists(false), request(PLENTY, one));
    let kept = ask
        .held
        .iter()
        .find(|h| h.rep == Representation::InLists && h.usable);
    let kept = kept.expect("the in-lists kept").bytes;
    let lying = GraphFacts {
        entries: s.graph().entries / 4,
        ..s.graph()
    };
    let plan = planner::plan(&kcore(), &lying, &machine(), &ask).unwrap();
    let merging = plan.stages().iter().find(|st| st.name == "merging");
    let merging = merging.expect("the projection is built");
    let turned: Vec<u64> = merging
        .holders
        .iter()
        .filter(|h| h.name == "edges turned around")
        .map(|h| h.least)
        .collect();
    assert_eq!(turned, [kept], "{plan:?}");
}

/// The projection's data is at most both data parts and 3 bytes a node: here an even
/// node's out-list starts just above it and its in-list far below, so the first entry of
/// each union becomes a long gap. The plan's step holds the merged data and index.
#[test]
fn the_projection_bound_holds_where_first_entries_become_gaps() {
    let n: u32 = 1 << 19;
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for v in 0..n {
        let base = if v % 2 == 0 { v } else { v + (1 << 17) };
        targets.extend(
            [1, 3, 5, 7]
                .map(|d| base + d)
                .into_iter()
                .filter(|&t| t < n),
        );
        offsets.push(targets.len() as u64);
    }
    let s = Stored::new(offsets, targets, true);
    let inn = s.inn.as_ref().unwrap();
    let [out, back] = [&s.out, inn].map(|side| {
        everygraph_format::adjacency::Adjacency::new(&side.index, side.data.as_slice().unwrap())
            .unwrap()
    });
    let (merged, _) = merge(&out, &back, &Memory::unlimited()).unwrap();
    let both = s.out.index.data_bytes() + inn.index.data_bytes();
    assert!(
        merged.data.len() as u64 > both,
        "the graph must defeat the old bound"
    );
    assert!(merged.data.len() as u64 <= both + 3 * u64::from(n));
    let plan = planner::plan(
        &kcore(),
        &s.graph(),
        &machine(),
        &request(PLENTY, Force::default()),
    )
    .unwrap();
    let doc = json(&plan.to_json());
    let step = doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "merge both directions into memory")
        .unwrap();
    let held = (merged.data.len() + merged.index.len()) as u64;
    assert!(step["memory_bytes"].as_u64().unwrap() >= held);
}
